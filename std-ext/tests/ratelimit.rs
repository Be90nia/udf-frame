//! ratelimit 域集成测试：坑面 armor 逐条钉死。
//!
//! 时间线全部经 [`MockClock`] 虚拟推进（Sleeper 注入，实现=advance）：
//! 若阻塞版误走真实 `thread::sleep`，虚拟钟不前进，逐毫秒断言即红——
//! 确定性不等式是 sleep 通路的证伪器。锁空闲面使用 BlockingSleeper + MockClock
//! 显式控制睡眠窗口；仅并发活性测试保留 SystemClock 短时长真实等待。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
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
/// 「容量 + 速率 × 实测窗长 + 派生容差」——记账多发的实现（并发重排下倒退
/// last 或重复入账）会显著越界，本测试即红。真实时钟短窗（500ms）。
///
/// 容差推导（G27-D2：固定 100ms 已删）：观测起点先于桶构造（满桶锚落在窗内），
/// 全部结算样本都在线程 join 前提交，单调钟保证样本值 ≤ 窗终点，无需窗口级
/// 宽容差；剩余容差只有两项——Instant 分辨率 armor（保守 1ms，主流单调钟
/// 分辨率 ≤1µs 量级）与结算 f64 舍入累计上界（每次结算 ~2ulp×容量 × 总操作数）。
#[test]
fn concurrent_refill_consume_conserves_tokens() {
    const CAPACITY: f64 = 100.0;
    const RATE: f64 = 1000.0; // 个/秒
    const THREADS: usize = 4;
    const OPS_PER_THREAD: usize = 2_000;

    let start = Instant::now();
    let bucket = Arc::new(TokenBucket::new(Arc::new(SystemClock), CAPACITY, RATE));
    let ok = Arc::new(AtomicU32::new(0));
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
    // 派生容差：时钟分辨率 armor（1ms ⇒ 本速率下至多 1 个 token）+ 结算浮点
    // 累计（总操作数 × 2ulp × 容量，~1e-9 token 量级）。
    let ops = (THREADS * OPS_PER_THREAD) as f64;
    let clock_slop = RATE * 0.001;
    let float_slack = ops * 2.0 * f64::EPSILON * CAPACITY;
    let bound = CAPACITY + RATE * elapsed.as_secs_f64() + clock_slop + float_slack;
    assert!(
        f64::from(issued) <= bound,
        "记账守恒：发放 {issued} 超过派生上界 {bound}（capacity+rate×窗长+分辨率/浮点容差）⇒ 并发多发/倒退 last"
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
// ═══ G27 Wave2-B 追加面：守恒精确面 / 浮点误差界 / 有限 waiter 确定性调度 / 事件一致性 ═══

/// fake-clock 受控顺序守恒：全局互斥把每个 worker 的「时钟推进 → 取样 → 提交」
/// 钉成原子（G27-D2 的 sample/lock 提交顺序控制面），且全局每迭代恰推进一次
/// 1ms ⇒ 回填总量与调度交错无关，守恒恒等式可在零时钟容差下断言（容差只剩
/// 结算浮点舍入）。预排水 + 低速率保证全程远离封顶（满桶期封顶丢弃依赖消费
/// 时点，会破坏总量确定性）。
#[test]
fn fake_clock_serialized_order_conserves_exactly() {
    const CAPACITY: f64 = 100.0;
    const RATE: f64 = 10.0; // 个/秒
    const THREADS: usize = 4;
    const ITERS_PER_THREAD: usize = 500;

    let clock = Arc::new(MockClock::new());
    let bucket = Arc::new(TokenBucket::new(clock.clone(), CAPACITY, RATE));
    bucket
        .try_acquire(CAPACITY as u32)
        .expect("预排水：实测窗从空桶起算");

    let order = Arc::new(Mutex::new(()));
    let ok = Arc::new(AtomicU32::new(0));
    thread::scope(|s| {
        for _ in 0..THREADS {
            let bucket = Arc::clone(&bucket);
            let clock = Arc::clone(&clock);
            let order = Arc::clone(&order);
            let ok = Arc::clone(&ok);
            s.spawn(move || {
                for _ in 0..ITERS_PER_THREAD {
                    let _gate = order.lock().expect("顺序闸");
                    clock.advance(Duration::from_millis(1));
                    if bucket.try_acquire(1).is_ok() {
                        ok.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });

    let issued = ok.load(Ordering::Relaxed);
    // 尾差读数用 probe=2：总回填 20 ⇒ 余量 <2 恒成立，probe 永不成功（不消费）。
    let final_available = match bucket.try_acquire(2) {
        Err(TryAcquireError::Insufficient { available, .. }) => available,
        other => panic!("尾差读数须为 Insufficient（余量 <2），实得 {other:?}"),
    };
    let total_refill = (THREADS * ITERS_PER_THREAD) as f64 * 0.001 * RATE;
    let slack =
        ((THREADS * ITERS_PER_THREAD) as f64 * 4.0 * f64::EPSILON * CAPACITY.max(total_refill))
            .max(1e-9);
    let identity = f64::from(issued) + final_available;
    assert!(
        (identity - total_refill).abs() <= slack,
        "守恒恒等式：issued({issued}) + 余量({final_available}) = {identity} ≠ 总回填 {total_refill}"
    );
    assert!(
        f64::from(issued) <= total_refill + slack,
        "守恒上界：发放 {issued} 超过总回填 {total_refill}"
    );
    assert!(
        issued >= 15,
        "下界锚（防恒真）：2000ms×10/s 供给下发放不应接近零，实得 {issued}"
    );
}

// ---- G27-D1 浮点回填误差界：对照真实回填参考量化（有界误差契约，非「零误差」）----

/// xorshift64*：确定性乱数源（零三方依赖；种子固定 ⇒ 失败样本可复现）。
struct Xorshift(u64);

impl Xorshift {
    fn below(&mut self, n: u64) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D) % n
    }
}

/// 回填信用误差界 property：结算链每步浮点误差 ≤ 步增量×~2ulp + 结果
/// tokens×0.5ulp，N 步累计 ≤ 参考回填×4eps + N×0.5ulp(cap)（+ 次正规绝对项）。
/// tokens 停在 0.5/1/2/2^k 附近、rate 覆盖 normal/极小/次正规/极大、elapsed
/// 覆盖 1ns..1s 连续短采样（前 200 步逐纳秒），对照「单次舍入的真实回填」
/// 断言双向偏差 ≤ 派生界——证明漂移有界不发散，也不虚标「零跨步误差」。
/// 用例构造保证全程 tokens < probe（probe 恒 Insufficient ⇒ 零消费，读数即
/// 纯回填面；补偿累加 Kahan/定点归预注册配对批次，不在此实现）。
#[test]
fn refill_credit_error_bounded_against_true_refill_reference() {
    // (cap, drain, rate, steps, max_step_ns, probe)：probe > start+最大回填 且 ≤ cap。
    let cases = [
        (1.0, 1u32, 1.0f64, 400usize, 500_000u64, 1u32), // 起点 0.0：从零累加面
        (1.5, 1, 1.0, 400, 500_000, 1),                  // 起点 0.5
        (2.0, 1, 1.0, 400, 500_000, 2),                  // 起点 1.0
        (4.0, 2, 1e-4, 1500, 1_000_000_000, 3),          // 起点 2.0，1s 级长步
        (1024.0, 1022, 1e-4, 1500, 1_000_000_000, 3),    // 起点 2.0 @ 2^10 容量
        (1024.0, 1020, 2f64.powi(-40), 1500, 1_000_000_000, 5), // 起点 4.0，极小速率
        (2.0, 2, 1e6, 400, 1, 1), // 起点 0.0，极大速率：总预算 400ns×1e-3=0.4 < probe
        (1.0, 1, 1e6, 400, 1, 1), // 起点 0.0，极大速率：同上
        (4.0, 2, f64::MIN_POSITIVE, 1500, 1_000_000_000, 3), // 次正规速率：增量全丢面
        (4.0, 2, 5e-324, 1500, 1_000_000_000, 3), // 真次正规：同上
    ];
    for (case, &(cap, drain, rate, steps, max_step_ns, probe)) in cases.iter().enumerate() {
        let start_tokens = cap - f64::from(drain);
        let sleeper = Arc::new(CountingSleeper::new());
        let bucket = TokenBucket::new(sleeper.clone(), cap, rate);
        bucket.try_acquire(drain).expect("预排水到目标起点");
        assert_eq!(sleeper.sleep_count(), 0, "预排水零睡眠");

        let mut rng = Xorshift(0x9E37_79B9_7F4A_7C15 ^ (case as u64).wrapping_mul(0x9E37));
        let mut total_ns: u64 = 0;
        for step in 0..steps {
            let ns = if step < 200 {
                1 // 连续短采样面：前 200 步逐纳秒
            } else {
                1 + rng.below(max_step_ns)
            };
            sleeper.clock.advance(Duration::from_nanos(ns));
            total_ns += ns;
            match bucket.try_acquire(probe) {
                Err(TryAcquireError::Insufficient { .. }) => {}
                other => panic!("用例 {case}：probe={probe} 意外成功（消费面混入）：{other:?}"),
            }
        }

        // 参考回填 = 真实时间总量 × rate（单次舍入）；实现回填自尾差反解
        //（零消费 ⇒ final = start + credited_impl）。
        let final_tokens = match bucket.try_acquire(probe) {
            Err(TryAcquireError::Insufficient { available, .. }) => available,
            other => panic!("用例 {case}：尾差读数异常：{other:?}"),
        };
        let true_credit = (total_ns as f64) * rate / 1e9;
        let credited_impl = final_tokens - start_tokens;
        // 派生界：参考自身 ~2ulp + 每步 tokens 加法 0.5ulp(cap)×N + 次正规绝对项。
        let ulp_cap = cap * f64::EPSILON;
        let bound = true_credit.abs() * 4.0 * f64::EPSILON
            + ((steps + 2) as f64) * 0.5 * ulp_cap
            + 16.0 * f64::MIN_POSITIVE;
        let diff = (credited_impl - true_credit).abs();
        assert!(
            diff <= bound,
            "用例 {case}（cap={cap} rate={rate:e} steps={steps}）：回填误差 {diff:e} 超派生界 {bound:e}"
        );
        assert!(credited_impl >= 0.0, "用例 {case}：回填不得为负（单调面）");
        // 增量低于半 ULP 的全丢面：次正规速率 + 大余额起点下整个运行精确停在起点
        //（只少发不多发——跨步丢失的真实边界，G27-D1）。
        if rate < 1e-300 {
            assert_eq!(
                final_tokens, start_tokens,
                "用例 {case}：次正规增量应全部低于半 ULP 被舍入丢弃"
            );
        }
        assert_eq!(sleeper.sleep_count(), 0, "纯快路径零睡眠");
    }
}

/// 巨大速率下的封顶面：任意大步回填封顶在 capacity，绝不越界多发；精确可
/// 表示时单轮即足额（零睡眠）——与「轮数不保证恒 1」的文档契约互补。
#[test]
fn refill_caps_at_capacity_under_huge_rate() {
    for rate in [1e6, 1e300] {
        let sleeper = Arc::new(CountingSleeper::new());
        let bucket = TokenBucket::new(sleeper.clone(), 1024.0, rate);
        bucket.try_acquire(4).expect("预排水到 1020");
        // 1ms：1e6/s 回填 1000 个、1e300/s 回填 1e297 个——两档都越过封顶。
        sleeper.clock.advance(Duration::from_millis(1));
        bucket
            .try_acquire(1024)
            .expect("封顶后恰满 capacity：1ms×巨大速率足以回满且不越界");
        assert_eq!(sleeper.sleep_count(), 0, "精确可表示 + 无竞争 ⇒ 单轮足额");
        assert!(
            bucket.try_acquire(1).is_err(),
            "扣减后余量为零（封顶未虚增）"
        );
    }
}

// ---- G27-D3 有限 waiter 确定性调度：2/4/8 waiter、不同 permit、同 wake/抢占顺序 ----

/// 闸门 Sleeper：`sleep` 只登记请求并停在闸上，时钟推进与放行由测试线程
/// 显式驱动——同 wake = 一次推进后整批放行；批次划分 = 受控抢占分组。全程
/// 零真实 sleep，供给完全确定。
struct GatedSleeper {
    clock: MockClock,
    inner: Mutex<GatedInner>,
    signal: Condvar,
}

struct GatedInner {
    entries: Vec<GatedEntry>,
    next_id: u64,
    total_sleeps: u64,
}

struct GatedEntry {
    id: u64,
    requested: Duration,
    released: bool,
}

impl Clock for GatedSleeper {
    fn now_instant(&self) -> Instant {
        self.clock.now_instant()
    }

    fn now_system(&self) -> SystemTime {
        self.clock.now_system()
    }
}

impl Sleeper for GatedSleeper {
    fn sleep(&self, d: Duration) {
        let id = {
            let mut g = self.inner.lock().expect("闸表锁");
            g.total_sleeps += 1;
            let id = g.next_id;
            g.next_id += 1;
            g.entries.push(GatedEntry {
                id,
                requested: d,
                released: false,
            });
            id
        };
        self.signal.notify_all();
        let mut g = self.inner.lock().expect("闸表锁");
        while g.entries.iter().any(|e| e.id == id && !e.released) {
            g = self.signal.wait(g).expect("闸表锁");
        }
        g.entries.retain(|e| e.id != id);
    }
}

impl GatedSleeper {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            clock: MockClock::new(),
            inner: Mutex::new(GatedInner {
                entries: Vec::new(),
                next_id: 0,
                total_sleeps: 0,
            }),
            signal: Condvar::new(),
        })
    }

    /// `budget` 内等到至少 `min` 个**未放行**的 waiter 停在闸上，并在**同一
    /// 锁区间**内快照这些条目返回（等待与快照合并，消除「观察有闸⇒快照已空」
    /// 的调度窗口；醒后直接成功的 waiter 不再入闸，超时返回 None，调用方先
    /// 收割结果再重试）。已放行未醒的条目不算闸上请求：CI 下 waiter 醒来前
    /// 条目残留闸内，若照常快照会令驱动线程对同一批条目空转 double-advance，
    /// 把轮数帽烧穿成假 liveness 断裂。
    fn wait_for_entries_snapshot(
        &self,
        budget: Duration,
        min: usize,
    ) -> Option<Vec<(u64, Duration)>> {
        let deadline = Instant::now() + budget;
        let mut g = self.inner.lock().expect("闸表锁");
        let fresh_count = |g: &GatedInner| g.entries.iter().filter(|e| !e.released).count();
        while fresh_count(&g) < min {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            let (next, _) = self.signal.wait_timeout(g, left).expect("闸表锁");
            g = next;
        }
        Some(
            g.entries
                .iter()
                .filter(|e| !e.released)
                .map(|e| (e.id, e.requested))
                .collect(),
        )
    }

    fn advance_clock(&self, d: Duration) {
        self.clock.advance(d);
    }

    /// 整批放行（持同一把锁内按序标记 ⇒ 放行集合与顺序受控；批内实际判定
    /// 序归调度器——非 FIFO 面，本测试不声称批内顺序）。
    fn release_all(&self, ids: &[u64]) {
        let mut g = self.inner.lock().expect("闸表锁");
        for id in ids {
            if let Some(entry) = g.entries.iter_mut().find(|e| e.id == *id) {
                entry.released = true;
            }
        }
        drop(g);
        self.signal.notify_all();
    }

    fn total_sleeps(&self) -> u64 {
        self.inner.lock().expect("闸表锁").total_sleeps
    }
}

/// 确定性 liveness 驱动：预排水让全部 waiter 走等待路径；每轮「一次推进
/// 覆盖本批缺口请求 → 整批放行（逆登记序 = 抢占分组）」，有限集合最终
/// 全成功（有限总需求论证的调度面），且睡眠轮数有界（无忙转/发散）。
fn run_gated_liveness(permits: &[u32]) {
    const CAPACITY: f64 = 10.0;
    const RATE: f64 = 100.0; // 个/秒
    let n = permits.len();
    let sleeper = GatedSleeper::new();
    let bucket = Arc::new(TokenBucket::new(sleeper.clone(), CAPACITY, RATE));
    bucket
        .try_acquire(CAPACITY as u32)
        .expect("预排水：全部 waiter 必须走等待路径");

    let (tx, rx) = mpsc::channel();
    let waiters: Vec<_> = permits
        .iter()
        .map(|&p| {
            let bucket = Arc::clone(&bucket);
            let tx = tx.clone();
            thread::spawn(move || {
                let outcome = bucket.acquire(p).map(|()| p);
                tx.send(outcome).expect("测试线程仍在收割结果");
            })
        })
        .collect();
    drop(tx);

    let harvest = |rx: &mpsc::Receiver<Result<u32, ExceedsCapacity>>, sink: &mut Vec<u32>| {
        for outcome in rx.try_iter() {
            sink.push(outcome.expect("有限 waiter 集合内 acquire 必须最终成功"));
        }
    };
    let mut succeeded: Vec<u32> = Vec::new();
    // CI 负载下 waiter 线程慢启动会烧墙钟：停滞界给足余量，轮询窗取短
    // （见下 wait_for_entries_snapshot），确定性推进逻辑不受影响。
    let stall_deadline = Instant::now() + Duration::from_secs(120);
    // 轮数帽只锚定「无收割进度的连续轮数」：快照只取未放行条目后，每轮放行
    // 批次的推进覆盖其最大缺口 ⇒ 首个醒来者必足额消费，进度应逐轮到账；
    // waiter 醒来前的闸空窗由墙钟界兜底，不计入本帽——否则 CI 调度延迟会
    // 把放行机会误判成 liveness 断裂（run 50429050959：4001 轮烧穿实证）。
    let mut stalled_rounds = 0u32;
    let mut last_progress = 0usize;
    while succeeded.len() < n {
        assert!(
            Instant::now() < stall_deadline,
            "活性停滞：连续 {stalled_rounds} 轮无收割进度，仍有 {} 个 waiter 未成功",
            n - succeeded.len()
        );
        harvest(&rx, &mut succeeded);
        if succeeded.len() >= n {
            break;
        }
        if succeeded.len() > last_progress {
            last_progress = succeeded.len();
            stalled_rounds = 0;
        }
        stalled_rounds += 1;
        assert!(
            stalled_rounds <= 4000,
            "活性循环数超界：连续 {stalled_rounds} 轮无收割进度（liveness 断裂）"
        );
        let Some(pending) = sleeper.wait_for_entries_snapshot(Duration::from_millis(50), 1) else {
            // waiter 正在醒/判定的窗口（闸空或仅剩已放行未醒条目）：回顶重试收割。
            continue;
        };
        harvest(&rx, &mut succeeded);
        if succeeded.len() >= n {
            break;
        }
        // 同 wake：一次推进覆盖本批全部缺口请求，再整批放行。
        let max_requested = pending
            .iter()
            .map(|(_, d)| *d)
            .max()
            .expect("闸内条目必带请求时长");
        sleeper.advance_clock(max_requested);
        let ids: Vec<u64> = pending.iter().rev().map(|(id, _)| *id).collect();
        sleeper.release_all(&ids);
        harvest(&rx, &mut succeeded);
    }
    for waiter in waiters {
        waiter.join().expect("waiter 线程正常收尾");
    }

    let demand: u32 = permits.iter().sum();
    let served: u32 = succeeded.iter().sum();
    assert_eq!(served, demand, "有限 waiter 集合全成功且按各自请求足额供给");
    let sleeps = sleeper.total_sleeps();
    assert!(
        sleeps >= 1,
        "至少观测到一轮真实 park（供给早到时迟到的 waiter 可首轮直接成功，\
         无需等待——{sleeps} 次睡眠 / {n} waiter）"
    );
    assert!(
        sleeps <= 400 * n as u64,
        "入闸睡眠总轮数有界（无忙转、无发散）：{sleeps} 次 / {n} waiter"
    );
}

#[test]
fn gated_liveness_two_waiters_finite_demand_all_succeed() {
    run_gated_liveness(&[10, 1]);
}

#[test]
fn gated_liveness_four_waiters_mixed_permits_all_succeed() {
    run_gated_liveness(&[10, 5, 1, 1]);
}

#[test]
fn gated_liveness_eight_waiters_same_wake_preempted_all_succeed() {
    run_gated_liveness(&[10, 5, 1, 1, 10, 5, 1, 1]);
}

// ── log-embed 事件-结果一致性（G27-D8 本文件切片；全域字段红绿面在 tests/log_embed.rs）──

#[cfg(feature = "log-embed")]
#[path = "common/log_capture.rs"]
mod log_capture;

#[cfg(feature = "log-embed")]
mod event_consistency {
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;
    use log_capture::{Capture, only};
    use tracing::Level;

    /// panic 订阅者：event() 即 panic——embed_event! 边界必须吞掉且不改结果。
    struct PanickingSubscriber;

    impl tracing::Subscriber for PanickingSubscriber {
        fn enabled(&self, _metadata: &tracing::Metadata<'_>) -> bool {
            true
        }

        fn new_span(&self, _attrs: &tracing::span::Attributes<'_>) -> tracing::Id {
            tracing::Id::from_u64(1)
        }

        fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

        fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

        fn event(&self, _event: &tracing::Event<'_>) {
            panic!("subscriber boom");
        }

        fn enter(&self, _span: &tracing::span::Id) {}

        fn exit(&self, _span: &tracing::span::Id) {}
    }

    /// try_acquire 的 warn 字段与返回的 TryAcquireError 载荷逐值一致（G27-D8）。
    #[test]
    fn try_acquire_warn_fields_match_returned_error() {
        let capture = Capture::new();
        let clock = Arc::new(MockClock::new());
        let bucket = TokenBucket::new(clock.clone(), 5.0, 2.0);
        bucket.try_acquire(5).expect("清空满桶");
        clock.advance(Duration::from_millis(250)); // 回填 0.5（二进制精确面）
        tracing::subscriber::with_default(capture.subscriber(), || {
            let err = bucket.try_acquire(3).expect_err("0.5 < 3 必拒");
            let (available, wait) = match err {
                TryAcquireError::Insufficient { available, wait } => (available, wait),
                other => panic!("预期 Insufficient，实得 {other:?}"),
            };
            assert_eq!(available, 0.5, "250ms×2/s 恰为 0.5");
            assert_eq!(wait, Duration::from_millis(1250), "缺口 2.5 ÷ 2/s = 1.25s");
            let event = only(&capture, "skeleton::ratelimit::try_acquire");
            assert_eq!(event.level, Level::WARN);
            assert_eq!(event.field("permits"), Some("3"));
            assert_eq!(event.field("available"), Some("0.5"), "字段与返回载荷一致");
            assert_eq!(
                event.field("wait_ns"),
                Some("1250000000"),
                "wait_ns 与 err.wait() 一致"
            );
            assert_eq!(event.field("reason"), Some("insufficient"));
        });
    }

    /// 非整纳秒等待换算的多轮重检：round/wait_ns 与实际睡眠时间线逐值一致
    ///（G27-D5：精确 200ms 用例不能外推「恒一轮」）。
    #[test]
    fn acquire_debug_rounds_match_actual_wait_timeline() {
        let capture = Capture::new();
        let clock = Arc::new(MockClock::new());
        let bucket = TokenBucket::new(clock.clone(), 1.0, 3.0);
        bucket.try_acquire(1).expect("清空满桶");
        tracing::subscriber::with_default(capture.subscriber(), || {
            bucket.acquire(1).expect("阻塞版最终足额");
        });
        assert_eq!(
            clock.unix_offset(),
            Duration::from_nanos(333_333_334),
            "1/3s 非整纳秒：首轮睡 333333333ns 仍差 ~1e-9 ⇒ 次轮补 1ns"
        );
        let events: Vec<_> = capture
            .events()
            .into_iter()
            .filter(|e| e.target == "skeleton::ratelimit::acquire")
            .collect();
        assert_eq!(events.len(), 2, "恰两轮等待分段事件（成功扣减零额外事件）");
        assert_eq!(events[0].level, Level::DEBUG);
        assert_eq!(events[0].field("round"), Some("1"));
        assert_eq!(events[0].field("wait_ns"), Some("333333333"));
        assert_eq!(events[0].field("deficit"), Some("1.0"));
        assert_eq!(events[1].level, Level::DEBUG);
        assert_eq!(events[1].field("round"), Some("2"));
        assert_eq!(
            events[1].field("wait_ns"),
            Some("1"),
            "残余缺口 <1ns ⇒ 1ns 下限"
        );
    }

    /// 订阅者 panic 不改结果（issue#205 端到端面）：typed 结果逐值不变、
    /// 等待时间线照常推进、panic 计数上升。
    #[test]
    fn subscriber_panic_does_not_change_results() {
        let clock = Arc::new(MockClock::new());
        let bucket = TokenBucket::new(clock.clone(), 2.0, 1.0);
        bucket.try_acquire(2).expect("清空满桶");
        let before = std_ext::embedded_event_panic_count();
        tracing::subscriber::with_default(PanickingSubscriber, || {
            let err = bucket.try_acquire(1).expect_err("空桶必拒");
            assert_eq!(
                err,
                TryAcquireError::Insufficient {
                    available: 0.0,
                    wait: Duration::from_secs(1)
                }
            );
            bucket.acquire(1).expect("订阅者 panic 不得改写等待结果");
        });
        assert_eq!(
            clock.unix_offset(),
            Duration::from_secs(1),
            "等待时间线不受订阅者 panic 影响"
        );
        let after = std_ext::embedded_event_panic_count();
        assert!(
            after > before,
            "订阅者 panic 应被计数（{before} → {after}）"
        );
    }
}
