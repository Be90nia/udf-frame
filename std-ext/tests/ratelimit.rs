//! ratelimit 域集成测试：坑面 armor 逐条钉死。
//!
//! 时间线全部经 [`MockClock`] 虚拟推进（Sleeper 注入，实现=advance）：
//! 若阻塞版误走真实 `thread::sleep`，虚拟钟不前进，逐毫秒断言即红——
//! 确定性不等式是 sleep 通路的证伪器。锁空闲面使用 BlockingSleeper + MockClock
//! 显式控制睡眠窗口；仅并发活性测试保留 SystemClock 短时长真实等待。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use skeleton::clock::{Clock, MockClock, SystemClock};
use std_ext::ratelimit::{ExceedsCapacity, TokenBucket, TryAcquireError};
use std_ext::retry::Sleeper;

/// 计数次 sleeper：包装 MockClock，每次 sleep 计数后虚拟推进——
/// 轮次可数是「零自旋/轮次有界」断言的观测面。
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

    fn sleep_count(&self) -> u32 {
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

fn offset_of(clock: &CountingSleeper) -> Duration {
    clock.clock.unix_offset()
}

/// 顺序时钟：按序吐出预置的 `Instant` 样本（耗尽后停在最后一个）。
/// 时钟回拨（now < last）与跨步前进都可用它确定性构造（MockClock 类型层
/// 禁后退 ⇒ 注入自定义 Clock 是唯一通路）。
struct ScriptedClock {
    samples: Mutex<Vec<Instant>>,
}

impl ScriptedClock {
    fn new(samples: Vec<Instant>) -> Arc<Self> {
        Arc::new(Self {
            samples: Mutex::new(samples),
        })
    }
}

impl Clock for ScriptedClock {
    fn now_instant(&self) -> Instant {
        let mut s = self.samples.lock().expect("脚本钟锁未毒化");
        match s.len() {
            0 => Instant::now(),
            // 耗尽后停在最后一个样本（后续结算恒同一时刻，elapsed=0）。
            1 => s[0],
            _ => {
                let t = s[0];
                s.remove(0);
                t
            }
        }
    }

    fn now_system(&self) -> SystemTime {
        SystemTime::UNIX_EPOCH
    }
}

impl Sleeper for ScriptedClock {
    fn sleep(&self, _d: Duration) {}
}

// ═══ issue#251（D-251-5）：并发记账守恒 + 时钟回拨 ═══

/// 并发 refill/consume 记账守恒压测：多线程快路径抽数，成功总数必须 ≤
/// 「容量 + 速率 × 实测窗长 + 采样容差」——记账多发的实现（并发重排下倒退
/// last 或重复入账）会显著越界，本测试即红。真实时钟短窗（500ms）。
#[test]
fn concurrent_refill_consume_conserves_tokens() {
    const CAPACITY: f64 = 100.0;
    const RATE: f64 = 1000.0; // 个/秒
    const THREADS: usize = 4;
    const OPS_PER_THREAD: usize = 2_000;

    let bucket = Arc::new(TokenBucket::new(Arc::new(SystemClock), CAPACITY, RATE));
    let ok = Arc::new(AtomicU32::new(0));
    let start = Instant::now();
    thread::scope(|s| {
        for _ in 0..THREADS {
            let bucket = bucket.clone();
            let ok = ok.clone();
            s.spawn(move || {
                for _ in 0..OPS_PER_THREAD {
                    if bucket.try_acquire(1).is_ok() {
                        ok.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    let elapsed = start.elapsed();

    let issued = ok.load(Ordering::Relaxed);
    // 守恒上界：桶启动满 + 结算窗内按速率回填。采样容差 100ms 吸收「样本略晚
    // 于窗口终点」的重排面（settle 在锁外取样，issue#101——保守方向是少发）。
    let bound = CAPACITY + RATE * (elapsed.as_secs_f64() + 0.1);
    assert!(
        f64::from(issued) <= bound,
        "记账守恒：发放 {issued} 超过上界 {bound}（capacity+rate×窗长）⇒ 并发多发/倒退 last"
    );
    // 下界锚（防恒真）：满桶 100 + 窗内回填远大于单线程消费速率 ⇒ 必有发放。
    assert!(
        issued > 0,
        "满桶启动 + 高速率下零发放 ⇒ 测试失效（恒真断言）"
    );
}

/// 时钟回拨（now < last）：并发重排下旧样本晚提交——本轮 elapsed 记 0、
/// **不倒退 `last`**、不重复入账。脚本钟依次给 [T0, T0-1s, T0+1.5s]：
/// 回拨样本零入账；后续前进样本从 `last=T0` 起算 1.5s ⇒ 1.5 个令牌
///（若实现把 last 倒退到 T0-1s，则入账 2.5 ⇒ 封顶 2 ⇒ try_acquire(2) 会成功，
/// 本测试红）。
#[test]
fn clock_sample_regression_never_rewinds_or_overissues() {
    let t0 = Instant::now();
    let clock = ScriptedClock::new(vec![
        t0,
        t0 - Duration::from_secs(1),
        t0 + Duration::from_millis(1500),
    ]);
    let bucket = TokenBucket::new(clock.clone() as Arc<dyn Sleeper>, 2.0, 1.0);

    // 样本 2 = T0-1s（回拨）：elapsed 记 0，桶保持满，取 2 成功。
    bucket.try_acquire(2).expect("回拨样本不得影响满桶");
    // 样本 3 = T0+1.5s：从 last=T0 入账 1.5 ⇒ 1.5 < 2 → 拒绝并报缺 0.5s。
    match bucket.try_acquire(2) {
        Err(TryAcquireError::Insufficient { available, wait }) => {
            assert!(
                (available - 1.5).abs() < 1e-9,
                "入账必须恰为 last=T0 起的 1.5s×1/s：实际 {available}"
            );
            assert_eq!(wait, Duration::from_millis(500), "缺口 0.5s ÷ 1/s");
        }
        other => panic!("回拨不得多入账（last 倒退会让 try_acquire(2) 意外成功）：{other:?}"),
    }
}

/// 可控阻塞的虚拟 Sleeper：进入 sleep 后通知测试线程，等待显式放行再推进 MockClock。
/// 用于确定性验证锁外等待，不依赖真实 50ms 时间窗口。
struct BlockingSleeper {
    clock: MockClock,
    entered: mpsc::Sender<Duration>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl Clock for BlockingSleeper {
    fn now_instant(&self) -> Instant {
        self.clock.now_instant()
    }

    fn now_system(&self) -> SystemTime {
        self.clock.now_system()
    }
}

impl Sleeper for BlockingSleeper {
    fn sleep(&self, d: Duration) {
        self.entered.send(d).expect("测试线程仍在观察 sleep 入口");
        self.release
            .lock()
            .unwrap()
            .recv()
            .expect("测试线程必须显式放行虚拟 sleep");
        self.clock.advance(d);
    }
}

// ---- 构造不变量（fail-closed 纪律，RetryPolicy 同款）----

#[test]
fn invalid_constructor_args_panic() {
    let clock: Arc<dyn Sleeper> = Arc::new(SystemClock);
    for bad_cap in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let r = catch_unwind(AssertUnwindSafe(|| {
            TokenBucket::new(Arc::clone(&clock), bad_cap, 1.0)
        }));
        assert!(r.is_err(), "capacity={bad_cap} 必须构造期拒绝");
    }
    for bad_rate in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        let r = catch_unwind(AssertUnwindSafe(|| {
            TokenBucket::new(Arc::clone(&clock), 2.0, bad_rate)
        }));
        assert!(r.is_err(), "refill_rate={bad_rate} 必须构造期拒绝");
    }
}

// ---- 坑面「首桶不满/首票免费」：满桶启动，capacity=突发预算 ----

#[test]
fn initial_bucket_is_full_up_to_capacity() {
    let clock = Arc::new(MockClock::new());
    let bucket = TokenBucket::new(clock, 2.0, 1.0);
    bucket.try_acquire(2).expect("构造即满桶：突发预算立即可取");
    // 满桶清空后零时间流逝，再取任何正数立即拒（Insufficient 而非等回填）。
    let err = bucket.try_acquire(1).unwrap_err();
    assert_eq!(
        err,
        TryAcquireError::Insufficient {
            available: 0.0,
            wait: Duration::from_secs(1)
        }
    );
}

#[test]
fn fractional_capacity_accommodates_integer_requests() {
    let clock = Arc::new(MockClock::new());
    let bucket = TokenBucket::new(clock, 2.5, 1.0);
    bucket.try_acquire(2).expect("2.5 容量容纳 2 个整数请求");
    assert!(bucket.try_acquire(1).is_err(), "剩 0.5 不足 1");
}

// ---- 坑面「acquire(0) 阻塞」：恒成功 no-op，零等待零消耗 ----

#[test]
fn acquire_zero_is_noop() {
    let sleeper = Arc::new(CountingSleeper::new());
    let bucket = TokenBucket::new(sleeper.clone(), 1.0, 1.0);
    bucket.try_acquire(0).expect("try_acquire(0) 恒成功");
    bucket.acquire(0).expect("acquire(0) 恒成功");
    bucket.try_acquire(1).unwrap(); // 清桶
    bucket
        .try_acquire(0)
        .expect("空桶上 try_acquire(0) 仍恒成功");
    bucket
        .acquire(0)
        .expect("空桶上 acquire(0) 仍恒成功、零阻塞");
    assert_eq!(sleeper.sleep_count(), 0, "零请求零睡眠");
    assert_eq!(offset_of(&sleeper), Duration::ZERO, "零请求零时间流逝");
}

// ---- 坑面「acquire(n>cap) 无限等」：立即拒绝，fail-visible ----

#[test]
fn acquire_above_capacity_rejects_immediately() {
    let sleeper = Arc::new(CountingSleeper::new());
    let bucket = TokenBucket::new(sleeper.clone(), 3.0, 1.0);
    let expected = ExceedsCapacity {
        requested: 4,
        capacity: 3.0,
    };
    assert_eq!(
        bucket.try_acquire(4),
        Err(TryAcquireError::ExceedsCapacity(expected))
    );
    assert_eq!(bucket.acquire(4), Err(expected), "阻塞版同判");
    assert_eq!(sleeper.sleep_count(), 0, "不可满足请求禁进入等待循环");
    assert_eq!(offset_of(&sleeper), Duration::ZERO);
}

// ---- MockClock 确定性令牌时间线：阻塞版自动推进虚拟钟，零真实 sleep ----

#[test]
fn acquire_sleeps_exactly_until_tokens_sufficient() {
    let sleeper = Arc::new(CountingSleeper::new());
    let bucket = TokenBucket::new(sleeper.clone(), 2.0, 1.0);
    bucket.try_acquire(2).unwrap(); // 清空
    bucket.acquire(1).expect("第一个：睡到回填 1 个");
    assert_eq!(offset_of(&sleeper), Duration::from_secs(1));
    bucket.acquire(1).expect("第二个：再睡 1s");
    assert_eq!(
        offset_of(&sleeper),
        Duration::from_secs(2),
        "时间线逐秒可断言"
    );
}

#[test]
fn try_and_block_share_one_ledger() {
    let sleeper = Arc::new(CountingSleeper::new());
    let bucket = TokenBucket::new(sleeper.clone(), 2.0, 1.0);
    bucket.try_acquire(2).unwrap(); // try 清空
    bucket.acquire(1).unwrap(); // 阻塞版在回填面上续接
    assert_eq!(offset_of(&sleeper), Duration::from_secs(1));
    // 刚睡满的 1 个已被取走，回填从睡醒时刻起算：零流逝再取 1 不足额。
    assert!(matches!(
        bucket.try_acquire(1),
        Err(TryAcquireError::Insufficient { available, .. }) if (available - 0.0).abs() < 1e-9
    ));
    // 半秒后回填 0.5 仍不足；整秒足额（同桶账本，两入口零漂移）。
    assert_eq!(
        bucket.try_acquire(1).unwrap_err().wait(),
        Duration::from_secs(1)
    );
}

// ---- 坑面「回填精度积累」：fractional 结转精确，误差不跨步积累 ----

#[test]
fn fractional_refill_accumulates_exactly() {
    let sleeper = Arc::new(CountingSleeper::new());
    let bucket = TokenBucket::new(sleeper.clone(), 2.0, 1.0);
    bucket.try_acquire(2).unwrap(); // 清空
    bucket.acquire(1).unwrap(); // 睡 1s，账本归零+1-1=0
    // 两个半秒各回填 0.5：try 之间无整秒，fractional 结转必须精确积累。
    sleeper.clock.advance(Duration::from_millis(500));
    assert!(bucket.try_acquire(1).is_err(), "0.5 不足 1");
    sleeper.clock.advance(Duration::from_millis(500));
    bucket.try_acquire(1).expect("0.5+0.5=1.0：结转后足额");
    assert_eq!(offset_of(&sleeper), Duration::from_secs(2));
}

// ---- 坑面「巨步回填溢出/爆桶」：封顶 min 吸收任意大步 ----

#[test]
fn huge_advance_saturates_at_capacity() {
    let sleeper = Arc::new(CountingSleeper::new());
    let bucket = TokenBucket::new(sleeper.clone(), 2.0, 1.0);
    bucket.try_acquire(2).unwrap(); // 清空
    sleeper.clock.advance(Duration::from_secs(10_000)); // 巨步
    bucket.try_acquire(2).expect("回填封顶：恰满桶不爆");
    assert!(bucket.try_acquire(1).is_err(), "封顶后不超 capacity");
}

// ---- try_acquire 的 Insufficient 载荷：available + 可满足时刻 ----

#[test]
fn insufficient_reports_available_and_wait() {
    let clock = Arc::new(MockClock::new());
    let bucket = TokenBucket::new(clock.clone(), 5.0, 2.0); // rate=2/s
    bucket.try_acquire(5).unwrap(); // 清空
    clock.advance(Duration::from_millis(500)); // 回填 1.0
    let err = bucket.try_acquire(3).unwrap_err();
    match err {
        TryAcquireError::Insufficient { available, wait } => {
            assert!(
                (available - 1.0).abs() < 1e-9,
                "回填 0.5s×2/s=1.0，得 {available}"
            );
            assert_eq!(wait, Duration::from_secs(1), "缺口 2 ÷ 2/s = 1s");
        }
        other => panic!("预期 Insufficient，实得 {other:?}"),
    }
}

// ---- 坑面「等待时长换算 panic」（issue#115/#148）：极端但合法的参数面 ----

// 构造函数只要求正有限；缺口 1 个 ÷ 1e-30 个/秒 = 1e30 秒，远超 Duration
// 表示范围 —— 旧实现的 from_secs_f64 在「令牌不足」这条 fail-visible 结果
// 路径上 panic，把「暂不足」变成崩溃。
#[test]
fn try_acquire_saturates_unrepresentable_wait() {
    let clock = Arc::new(MockClock::new());
    let bucket = TokenBucket::new(clock, 1.0, 1e-30);
    bucket.try_acquire(1).expect("构造即满桶");
    let err = bucket.try_acquire(1).expect_err("空桶必拒，且不得 panic");
    assert_eq!(
        err.wait(),
        Duration::MAX,
        "超出 Duration 表示范围 ⇒ 饱和，不 panic 不回绕"
    );
    assert!(
        matches!(err, TryAcquireError::Insufficient { available, .. } if available == 0.0),
        "仍是 Insufficient 载荷（available 原样），实得 {err:?}"
    );
}

// 阻塞版同一换算：饱和等待下不可能在可测时间内醒来 ⇒ 只验第一轮请求的步长。
// 探针把 sleep 入参照样作 panic 载荷抛出（旧实现在 wait_for 里就 panic，载荷
// 是字符串 ⇒ downcast 失败即红）。
#[test]
fn acquire_asks_for_saturated_wait_without_panicking() {
    struct SaturatingProbe(Instant);

    impl Clock for SaturatingProbe {
        fn now_instant(&self) -> Instant {
            self.0
        }
        fn now_system(&self) -> SystemTime {
            SystemTime::now()
        }
    }

    impl Sleeper for SaturatingProbe {
        fn sleep(&self, d: Duration) {
            std::panic::panic_any(d)
        }
    }

    let bucket = TokenBucket::new(Arc::new(SaturatingProbe(Instant::now())), 1.0, 1e-30);
    bucket.try_acquire(1).expect("清空满桶");
    let payload = catch_unwind(AssertUnwindSafe(|| bucket.acquire(1))).unwrap_err();
    let slept = *payload
        .downcast_ref::<Duration>()
        .expect("acquire 必须走到 sleep（旧实现更早 panic，载荷为字符串）");
    assert_eq!(
        slept,
        Duration::MAX,
        "acquire 每轮步长 = 饱和后的实际缺口时长（不虚报更短）"
    );
}

// ---- 坑面「醒后忙转」：轮次有界——睡满缺口一次到位，零自旋 ----

#[test]
fn acquire_recheck_rounds_are_bounded() {
    let sleeper = Arc::new(CountingSleeper::new());
    let bucket = TokenBucket::new(sleeper.clone(), 10.0, 5.0);
    bucket.try_acquire(10).unwrap(); // 清空
    for _ in 0..3 {
        bucket.acquire(1).unwrap();
    }
    assert_eq!(offset_of(&sleeper), Duration::from_millis(600));
    assert_eq!(
        sleeper.sleep_count(),
        3,
        "每次 acquire 恰一轮睡眠（睡满缺口一次到位，忙转=轮数暴涨）"
    );
}

// ---- 坑面「睡眠持锁」：acquire 睡眠期间锁必须空闲（可控虚拟 sleep）----

#[test]
fn blocked_acquire_does_not_hold_lock() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let sleeper = Arc::new(BlockingSleeper {
        clock: MockClock::new(),
        entered: entered_tx,
        release: Mutex::new(release_rx),
    });
    let bucket = Arc::new(TokenBucket::new(sleeper, 1.0, 20.0)); // 50ms/token（虚拟时间）
    bucket.try_acquire(1).unwrap(); // 清桶
    let b2 = Arc::clone(&bucket);
    let waiter = thread::spawn(move || b2.acquire(1).expect("回填后成功"));

    assert_eq!(
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("waiter 应进入 sleep"),
        Duration::from_millis(50)
    );

    // Sleeper 已停在显式闸门上。此时若 acquire 持锁睡眠，checker 无法在期限内取得锁；
    // MockClock 未推进，所以正确实现下 try_acquire 必须快速返回 Insufficient，不会消费令牌。
    let b3 = Arc::clone(&bucket);
    let (checker_started_tx, checker_started_rx) = mpsc::channel();
    let (checked_tx, checked_rx) = mpsc::channel();
    let checker = thread::spawn(move || {
        checker_started_tx.send(()).unwrap();
        let _ = checked_tx.send(b3.try_acquire(1));
    });
    checker_started_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("checker 线程应先完成启动握手");
    let lock_free = checked_rx.recv_timeout(Duration::from_secs(2)).is_ok();

    // 无论断言结果如何都放行足够的虚拟时间，保证 waiter/checker 可收尾，不留下挂死线程。
    for _ in 0..3 {
        release_tx.send(()).unwrap();
    }
    waiter.join().unwrap();
    checker.join().unwrap();

    assert!(
        lock_free,
        "acquire 睡眠期间锁必须空闲；try_acquire 未能在 2s 内取得锁"
    );
}

// ---- 并发活性：有限 acquirer 集合内无永久饥饿（真睡，短时长）----

#[test]
fn concurrent_acquire_all_succeed() {
    // 突发 10 + 100/s 回填：4 线程 × 5 = 20 个，理论供给 100ms。
    let bucket = Arc::new(TokenBucket::new(Arc::new(SystemClock), 10.0, 100.0));
    let t0 = Instant::now();
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let b = Arc::clone(&bucket);
            thread::spawn(move || b.acquire(5).expect("活性：令牌持续供给必达成"))
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let elapsed = t0.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "20 个令牌（10 突发 + 100ms 回填）2s 内必清账，实耗 {elapsed:?}"
    );
}
