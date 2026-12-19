//! B2 G28 retry 用户代码 panic 与自定义 jitter 边界（#335 B.2 正典）——
//! 现状锚，零产品码。
//!
//! 正典：「Retry 的 deadline/cancel 证明」。deadline 两道闸（睡前投影 #251
//! tests/retry.rs:290 + 醒后实测复检 #304 :314，sync/async 四面）与 cancel
//! （drop 即全停 :694）既有测试钉死，本文件不重建；补的是**用户代码进入
//! 编排环**的病态面：
//!
//! 1. **判定器 panic**（`retry_if`/`retry_if_async` 的 `retryable`）——
//!    rustdoc「panic 非 error」条款只钉了 op 面（:404），判定器面同语义：
//!    原样传播、不计次、零睡眠；
//! 2. **自定义 jitter panic / 膨胀输出**（`RetryPolicy::with_jitter`）——
//!    jitter 输出直接成为实际睡眠与预算投影入参（max_delay 在 jitter
//!    **之前**截平，jitter 输出无二次截平）；审计重裁问句「max_delay 是
//!    jitter 前还是后必须明确」的可判别现状锚。

use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant, SystemTime};

use skeleton::clock::{Clock, MockClock};
use std_ext::retry::{
    AsyncSleeper, RetryError, RetryPolicy, Sleeper, retry, retry_if, retry_if_async,
};

const BASE: Duration = Duration::from_millis(100);
const CAP: Duration = Duration::from_secs(10);

/// 恒等抖动源（确定性回放口径）。
fn identity(d: Duration) -> Duration {
    d
}

/// 膨胀抖动源：输出 = 输入 × 2（现状锚——输出无二次截平，直接成为睡眠）。
fn double(d: Duration) -> Duration {
    d * 2
}

/// 爆炸抖动源：进入编排环即 panic（验证 panic 原样传播且零副作用）。
fn jitter_boom(_d: Duration) -> Duration {
    panic!("jitter 爆");
}

/// panic payload 的可读化（格式化 panic = String，字面 panic = &str）。
fn panic_msg(err: Box<dyn std::any::Any + Send>) -> String {
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_default()
}

/// 计数睡眠口（同步面）：睡眠计次 + 委托 MockClock 虚拟推进（零真睡）。
struct CountingSleeper {
    clock: MockClock,
    sleeps: AtomicU32,
}

impl CountingSleeper {
    fn new() -> Self {
        Self {
            clock: MockClock::new(),
            sleeps: AtomicU32::new(0),
        }
    }
    fn sleeps(&self) -> u32 {
        self.sleeps.load(Ordering::Relaxed)
    }
}

impl Clock for CountingSleeper {
    fn now_instant(&self) -> Instant {
        self.clock.now_instant()
    }
    fn now_system(&self) -> SystemTime {
        self.clock.now_system()
    }
}

impl Sleeper for CountingSleeper {
    fn sleep(&self, d: Duration) {
        self.sleeps.fetch_add(1, Ordering::Relaxed);
        self.clock.advance(d);
    }
}

/// 记录型异步睡眠口：调用即记下请求时长、即刻就绪（tests/retry.rs 同款）。
#[derive(Clone, Default)]
struct RecordingSleeper(Arc<Mutex<Vec<Duration>>>);

impl AsyncSleeper for RecordingSleeper {
    fn sleep(&self, d: Duration) -> impl Future<Output = ()> + Send {
        self.0.lock().expect("记录锁未毒化").push(d);
        std::future::ready(())
    }
}

impl RecordingSleeper {
    fn delays(&self) -> Vec<Duration> {
        self.0.lock().expect("记录锁未毒化").clone()
    }
}

/// 确定性驱动：sleeper 即刻就绪，整个 future 应单次 poll 完成——Pending =
/// 实现引入了非确定挂起面（测试即红）。tests/retry.rs 同款。
fn run_to_ready<F: Future>(fut: F) -> F::Output {
    let mut fut = std::pin::pin!(fut);
    match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("确定性 mock（sleeper 即刻就绪）下不得 Pending"),
    }
}

/// 脚本化同步 op：按序吐结果并计数；脚本耗尽 = retry 越权多调（测试即红）。
fn scripted_sync(
    outcomes: Vec<Result<u32, &'static str>>,
) -> (impl FnMut() -> Result<u32, &'static str>, Arc<AtomicU32>) {
    let calls = Arc::new(AtomicU32::new(0));
    let calls_in = Arc::clone(&calls);
    let mut script = outcomes.into_iter();
    (
        move || {
            calls_in.fetch_add(1, Ordering::Relaxed);
            script.next().expect("脚本耗尽：retry 越权多调 op")
        },
        calls,
    )
}

/// 脚本化异步 op：与同步面同约（op 收 attempt 序号）。
fn scripted_async(
    outcomes: Vec<Result<u32, &'static str>>,
) -> (
    impl FnMut(u32) -> std::future::Ready<Result<u32, &'static str>>,
    Arc<AtomicU32>,
) {
    let calls = Arc::new(AtomicU32::new(0));
    let calls_in = Arc::clone(&calls);
    let mut script = outcomes.into_iter();
    (
        move |_attempt| {
            calls_in.fetch_add(1, Ordering::Relaxed);
            std::future::ready(script.next().expect("脚本耗尽：retry_async 越权多调 op"))
        },
        calls,
    )
}

fn calls_of(calls: &Arc<AtomicU32>) -> u32 {
    calls.load(Ordering::Relaxed)
}

// ── 判定器 panic（retryable 用户代码）──

/// 同步判定器 panic：原样传播、不计次（op 只跑 1 次）、零睡眠零钟面位移。
#[test]
fn sync_retry_if_predicate_panic_propagates_not_counted_no_sleep() {
    let sleeper = CountingSleeper::new();
    let (op, calls) = scripted_sync(vec![Err("e"); 3]);
    let policy = RetryPolicy::new(5, BASE, CAP).with_jitter(identity);

    let res = catch_unwind(AssertUnwindSafe(|| {
        retry_if(op, &policy, &sleeper, |_e: &&str| panic!("判定器爆"))
    }));

    let payload = res.expect_err("判定器 panic 必须原样传播，不得转 Err/吞掉");
    assert_eq!(panic_msg(payload), "判定器爆");
    assert_eq!(
        calls_of(&calls),
        1,
        "判定器 panic 不计次（op 只执行首试一次）"
    );
    assert_eq!(sleeper.sleeps(), 0, "判定器 panic 路径零睡眠");
    assert_eq!(sleeper.clock.unix_offset(), Duration::ZERO, "钟面零位移");
}

/// 异步判定器 panic：原样传播、不计次、零睡眠记录（单 poll 内即炸）。
#[test]
fn async_retry_if_predicate_panic_propagates_no_sleep() {
    let rec = RecordingSleeper::default();
    let (op, calls) = scripted_async(vec![Err("e"); 3]);
    let policy = RetryPolicy::new(5, BASE, CAP).with_jitter(identity);

    let res = catch_unwind(AssertUnwindSafe(|| {
        run_to_ready(retry_if_async(&policy, op, rec.clone(), |_e: &&str| {
            panic!("判定器爆")
        }))
    }));

    let payload = res.expect_err("异步判定器 panic 必须原样传播");
    assert_eq!(panic_msg(payload), "判定器爆");
    assert_eq!(calls_of(&calls), 1);
    assert!(rec.delays().is_empty(), "异步判定器 panic 零睡眠记录");
}

// ── 自定义 jitter：panic 与输出边界 ──

/// 自定义 jitter panic：发生在退避计算之后、预算投影与睡眠之前——原样
/// 传播，op 不计次、零睡眠。
#[test]
fn sync_jitter_panic_propagates_before_any_sleep() {
    let sleeper = CountingSleeper::new();
    let (op, calls) = scripted_sync(vec![Err("e"); 3]);
    let policy = RetryPolicy::new(5, BASE, CAP).with_jitter(jitter_boom);

    let res = catch_unwind(AssertUnwindSafe(|| retry(op, &policy, &sleeper)));

    let payload = res.expect_err("自定义 jitter panic 必须原样传播");
    assert_eq!(panic_msg(payload), "jitter 爆");
    assert_eq!(calls_of(&calls), 1);
    assert_eq!(sleeper.sleeps(), 0, "jitter panic 在睡眠之前 ⇒ 零睡眠");
    assert_eq!(sleeper.clock.unix_offset(), Duration::ZERO);
}

/// 自定义 jitter 输出边界现状锚（双臂）：
/// - 无预算臂：jitter 输出 = 实际睡眠，无二次截平（max_delay 在 jitter 前）；
/// - 预算臂：膨胀后的输出进入预算投影（0 + 20ms ≥ 15ms ⇒ 不白睡直接停）。
#[test]
fn sync_custom_jitter_output_is_sleep_and_enters_budget_projection() {
    // 臂 a：无预算——输出 20ms 就是睡眠 20ms（膨胀被尊重、不截平到 max_delay）
    let sleeper = CountingSleeper::new();
    let (op, calls) = scripted_sync(vec![Err("e"), Ok(7u32)]);
    let policy =
        RetryPolicy::new(3, Duration::from_millis(10), Duration::from_secs(1)).with_jitter(double);
    assert_eq!(retry(op, &policy, &sleeper).unwrap(), 7);
    assert_eq!(calls_of(&calls), 2);
    assert_eq!(sleeper.sleeps(), 1);
    assert_eq!(
        sleeper.clock.unix_offset(),
        Duration::from_millis(20),
        "jitter 输出（10ms×2）即实际睡眠：输出无二次截平"
    );

    // 臂 b：预算 15ms——投影消费膨胀值 20ms ⇒ 睡前即停（不白睡一觉）
    let sleeper = CountingSleeper::new();
    let (op, calls) = scripted_sync(vec![Err("e"); 3]);
    let policy = RetryPolicy::new(5, Duration::from_millis(10), Duration::from_secs(1))
        .with_jitter(double)
        .with_budget(Duration::from_millis(15));
    match retry(op, &policy, &sleeper) {
        Err(RetryError::OutOfBudget {
            attempts: 1,
            last,
            elapsed,
        }) => {
            assert_eq!(last, "e");
            assert_eq!(elapsed, Duration::ZERO, "停判时刻尚未睡眠，elapsed=0");
        }
        other => panic!("预期 OutOfBudget{{attempts:1}}，实得 {other:?}"),
    }
    assert_eq!(calls_of(&calls), 1);
    assert_eq!(
        sleeper.sleeps(),
        0,
        "膨胀投影越线 ⇒ 睡前停：jitter 输出必须进入预算投影"
    );
}

/// 异步面同锚：自定义 jitter 膨胀输出 = 实际 await 的睡眠时长。
#[test]
fn async_custom_jitter_output_respected() {
    let rec = RecordingSleeper::default();
    let (op, calls) = scripted_async(vec![Err("e"), Ok(7u32)]);
    let policy =
        RetryPolicy::new(3, Duration::from_millis(10), Duration::from_secs(1)).with_jitter(double);

    let v = run_to_ready(retry_if_async(&policy, op, rec.clone(), |_| true)).unwrap();
    assert_eq!(v, 7);
    assert_eq!(calls_of(&calls), 2);
    assert_eq!(
        rec.delays(),
        vec![Duration::from_millis(20)],
        "膨胀值原样落睡眠"
    );
}
