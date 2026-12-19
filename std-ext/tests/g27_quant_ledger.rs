//! G27 RateLimit 量化缺口补面（#335 A.5 / #303 关闭时余项）：与
//! tests/ratelimit.rs 既有覆盖互补，不重建——
//! - 浮点误差：既有 10 用例（`refill_credit_error_bounded_against_true_refill_reference`，
//!   最长 1500 步）之外补**长程/高频增长曲线**（20 万步确定性步长表，checkpoint
//!   采样误差 vs 派生界包络，量化两臂：舍入游走 + 次半 ULP 跨步丢失）；
//! - 并发守恒：既有 fake-clock 串行恒等式（try 面）之外补**阻塞 waiter 多线程
//!   真实交错面**的守恒恒等式（交错不变式：任何唤醒序下 issued+余量=总回填）；
//! - 有限 waiter 活性：`gated_liveness_{two,four,eight}_waiters` 已覆盖，不重建；
//! - telemetry 一致性：既有字段红绿面（event_consistency + tests/log_embed.rs）
//!   之外补**事件读数 ↔ 真实账本变动逐笔对账**（probe 非消耗读数为真值锚）。

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use skeleton::clock::{Clock, MockClock};
use std_ext::ratelimit::{TokenBucket, TryAcquireError};
use std_ext::retry::Sleeper;

/// 计数次 sleeper（tests/ratelimit.rs 同款自足实现）：sleep 计数 + 虚拟推进，
/// 阻塞 acquire 的等待由虚拟钟即时兑付，全程零真实睡眠。
struct AdvanceSleeper {
    clock: MockClock,
    sleeps: AtomicU32,
}

impl AdvanceSleeper {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            clock: MockClock::new(),
            sleeps: AtomicU32::new(0),
        })
    }

    fn sleep_count(&self) -> u32 {
        self.sleeps.load(Ordering::Relaxed)
    }
}

impl Clock for AdvanceSleeper {
    fn now_instant(&self) -> Instant {
        self.clock.now_instant()
    }

    fn now_system(&self) -> SystemTime {
        self.clock.now_system()
    }
}

impl Sleeper for AdvanceSleeper {
    fn sleep(&self, d: Duration) {
        self.sleeps.fetch_add(1, Ordering::Relaxed);
        self.clock.advance(d);
    }
}

/// 非消耗读数：probe 由构造保证恒大于真实余量 ⇒ 恒 Insufficient、零消费；
/// 读数时的结算 elapsed=0 不推进 last，读数即账本真值。
fn probe_available(bucket: &TokenBucket, probe: u32) -> f64 {
    match bucket.try_acquire(probe) {
        Err(TryAcquireError::Insufficient { available, .. }) => available,
        other => panic!("probe={probe} 应恒 Insufficient（读数面），实得 {other:?}"),
    }
}

/// 长程/高频 refill 误差增长曲线（#335 A.5 量化 1）：确定性步长表（无随机，
/// 每第 10 步 1ms 长步、其余 1ns 高频步），20 万步两臂——
/// - 舍入游走臂（rate=1.0）：每步增量远超半 ULP 落账，误差来自逐步 f64 加法
///   舍入，界内=漂移不发散；
/// - 跨步丢失臂（rate=1e-15）：每步增量 << 半 ULP 被舍入丢弃（last 照常推进，
///   只少发不多发），误差=真实回填本身随 N 线性增长，仍被派生界包住。
///
/// 每 2.5 万步 checkpoint 断言 |实现回填−真实回填| ≤ 派生界（口径同
/// `refill_credit_error_bounded_against_true_refill_reference`：参考 ~2ulp +
/// N×0.5ulp(cap) + 次正规项）；曲线数据 println 供量化台账采集（--nocapture）。
#[test]
fn refill_error_growth_curve_long_run_bounded() {
    // (cap, drain, rate, probe, 标签)：probe > 起点+最大回填 且 ≤ cap。
    let arms = [
        (1024.0f64, 1022u32, 1.0f64, 23u32, "rounding-walk"), // 起点 2.0，终 ~22.0 < 23
        (4.0, 2, 1e-15, 3, "sub-half-ulp-loss"),              // 起点 2.0，增量全丢
    ];
    for (arm, &(cap, drain, rate, probe, label)) in arms.iter().enumerate() {
        let sleeper = AdvanceSleeper::new();
        let bucket = TokenBucket::new(sleeper.clone(), cap, rate);
        bucket.try_acquire(drain).expect("预排水到目标起点");
        assert_eq!(sleeper.sleep_count(), 0, "预排水零睡眠");
        let start_tokens = cap - f64::from(drain);

        const STEPS: usize = 200_000;
        const CHECKPOINT: usize = 25_000;
        let mut total_ns: u64 = 0;
        for step in 0..STEPS {
            let ns: u64 = if step % 10 == 9 { 1_000_000 } else { 1 };
            sleeper.clock.advance(Duration::from_nanos(ns));
            total_ns += ns;
            match bucket.try_acquire(probe) {
                Err(TryAcquireError::Insufficient { .. }) => {}
                other => {
                    panic!("臂 {arm}（{label}）：probe={probe} 意外成功（消费面混入）：{other:?}")
                }
            }
            if (step + 1) % CHECKPOINT == 0 || step + 1 == STEPS {
                let n = (step + 1) as f64;
                let final_tokens = probe_available(&bucket, probe);
                let true_credit = (total_ns as f64) * rate / 1e9;
                let credited = final_tokens - start_tokens;
                let diff = (credited - true_credit).abs();
                let bound = true_credit.abs() * 4.0 * f64::EPSILON
                    + n * 0.5 * (cap * f64::EPSILON)
                    + 16.0 * f64::MIN_POSITIVE;
                assert!(
                    diff <= bound,
                    "臂 {arm}（{label}）@ N={}: 误差 {diff:e} 超派生界 {bound:e}（漂移发散）",
                    step + 1
                );
                assert!(credited >= 0.0, "臂 {arm}（{label}）：回填不得为负");
                println!(
                    "g27-growth arm={arm}({label}) N={:>6} diff={diff:.3e} bound={bound:.3e} ratio={:.2e}",
                    step + 1,
                    diff / bound
                );
            }
        }

        let final_tokens = probe_available(&bucket, probe);
        assert_eq!(sleeper.sleep_count(), 0, "纯快路径零睡眠");
        if rate < 1e-12 {
            assert_eq!(
                final_tokens, start_tokens,
                "臂 {arm}（{label}）：次半 ULP 增量长程（{STEPS} 步）应全部被舍入丢弃（只少发）"
            );
        }
    }
}

/// 阻塞 waiter 多线程守恒恒等式（#335 A.5 量化 2 阻塞面）：8 个阻塞 acquire
///（混合 permit）在共享 sleeper 上真实交错，每次 sleep 恰推进其请求时长
///（虚拟兑付）。守恒恒等式是**交错不变式**——任何唤醒/提交序下
/// issued + 终余量 = 总回填（全程时钟推进 × rate）：
/// - 每次 sleep 才有推进 ⇒ 回填总量 = sleep 总推进量 × rate（末次 probe 读数
///   时 elapsed=0，全部推进已提交）；
/// - 每次成功恰扣 permit、余量单调 ⇒ issued + 终余量 = 回填总量。
///
/// 超发（stale 样本倒退 last / 重复入账）或丢账（回填未提交 last）都打破
/// 恒等式即红。零封顶由构造论证：全程 tokens ≤ 总需求 52 + 回填数百
/// << 容量 1e6；rate=64、permit 全取 2 的幂/整数 ⇒ wait=deficit/64、推进、
/// 回填全部二进制精确，恒等式容差只剩结算舍入 armor。
#[test]
fn blocking_waiters_interleaved_refill_conserves_exactly() {
    const CAPACITY: f64 = 1_000_000.0;
    const RATE: f64 = 64.0;
    const PROBE: u32 = 1_000_000;
    let permits = [16u32, 8, 1, 1, 16, 8, 1, 1];
    let demand: u32 = permits.iter().sum();

    let sleeper = AdvanceSleeper::new();
    let bucket = Arc::new(TokenBucket::new(sleeper.clone(), CAPACITY, RATE));
    bucket
        .try_acquire(PROBE)
        .expect("预排水：总需求从零供给起算");
    assert_eq!(sleeper.sleep_count(), 0, "预排水零睡眠");
    let offset_before = sleeper.clock.unix_offset();

    let handles: Vec<_> = permits
        .iter()
        .map(|&p| {
            let bucket = Arc::clone(&bucket);
            thread::spawn(move || bucket.acquire(p))
        })
        .collect();
    for handle in handles {
        handle
            .join()
            .expect("waiter 线程正常收尾")
            .expect("有限 waiter 集合必全部成功（活性：有限总需求 + 正 refill）");
    }

    let final_tokens = probe_available(&bucket, PROBE);
    let advanced = sleeper
        .clock
        .unix_offset()
        .saturating_sub(offset_before)
        .as_secs_f64();
    let refill_true = advanced * RATE;
    let scale = refill_true.max(f64::from(demand));
    let slack = ((sleeper.sleep_count() + 2) as f64 * 4.0 * f64::EPSILON * scale).max(1e-9);
    let identity = f64::from(demand) + final_tokens - refill_true;
    assert!(
        identity.abs() <= slack,
        "守恒恒等式：issued({demand}) + 余量({final_tokens}) − 回填({refill_true}) = {identity} \
         超容差 {slack:e} ⇒ 并发超发/丢账"
    );
    assert!(final_tokens >= 0.0, "余量不得为负");
    assert!(
        sleeper.sleep_count() >= 1,
        "预排水后零睡眠即成功 ⇒ 测试失效（恒真断言）；实际 {} 次睡眠",
        sleeper.sleep_count()
    );
}

// ── log-embed 事件-账本逐笔对账（#335 A.5 量化 4）──
// 既有字段红绿面之外，把每条事件的读数对到「账本真值」：probe 非消耗读数为
// 真值锚，逐笔核对 warn.available / debug.deficit / wait_ns 与账本变动；
// 成功零事件；拒绝/等待事件笔数与操作笔数相等（无幻影事件）；全程账本守恒。

#[cfg(feature = "log-embed")]
#[path = "common/log_capture.rs"]
mod log_capture;

#[cfg(feature = "log-embed")]
mod event_ledger_reconciliation {
    use super::*;
    use crate::log_capture::{Capture, only};
    use tracing::Level;

    #[test]
    fn telemetry_events_reconcile_with_ledger_per_op() {
        let sleeper = AdvanceSleeper::new();
        let bucket = TokenBucket::new(sleeper.clone(), 100.0, 2.0);
        bucket.try_acquire(100).expect("清空满桶：账本从 0 起算");
        let probe = |b: &TokenBucket| probe_available(b, 100);

        // op1 拒绝：warn.available/wait_ns ↔ 账本真值（1.0 / 缺口 1.0 ÷ 2/s=0.5s）。
        sleeper.clock.advance(Duration::from_millis(500)); // 回填 1.0（二进制精确）
        assert_eq!(probe(&bucket), 1.0, "等待前账本真值锚");
        let cap = Capture::new();
        tracing::subscriber::with_default(cap.subscriber(), || {
            let err = bucket.try_acquire(2).expect_err("1.0 < 2 必拒");
            let (available, wait) = match err {
                TryAcquireError::Insufficient { available, wait } => (available, wait),
                other => panic!("预期 Insufficient，实得 {other:?}"),
            };
            let event = only(&cap, "skeleton::ratelimit::try_acquire");
            assert_eq!(event.level, Level::WARN);
            assert_eq!(event.field("permits"), Some("2"));
            assert_eq!(available, 1.0);
            assert_eq!(
                event.field("available"),
                Some("1.0"),
                "事件读数=返回载荷=账本真值"
            );
            assert_eq!(wait, Duration::from_millis(500));
            assert_eq!(event.field("wait_ns"), Some("500000000"));
            assert_eq!(event.field("reason"), Some("insufficient"));
        });
        assert_eq!(probe(&bucket), 1.0, "拒绝不改账本（事件读数=账本真值）");

        // op2 成功：零事件 + 账本恰减 permit（1.0→0.0）。
        let cap = Capture::new();
        tracing::subscriber::with_default(cap.subscriber(), || {
            bucket.try_acquire(1).expect("1.0 ≥ 1 成功");
        });
        assert_eq!(cap.events().len(), 0, "成功路径零事件");
        assert_eq!(probe(&bucket), 0.0, "账本恰减 1");

        // op3 阻塞等待：debug round/deficit/wait_ns ↔ 等待前后账本真值与实际推进。
        sleeper.clock.advance(Duration::from_millis(250)); // 回填 0.5
        assert_eq!(probe(&bucket), 0.5, "等待前账本真值锚");
        let offset_before = sleeper.clock.unix_offset();
        let cap = Capture::new();
        tracing::subscriber::with_default(cap.subscriber(), || {
            bucket.acquire(3).expect("缺口 2.5 一轮睡足");
        });
        let actual_wait = sleeper.clock.unix_offset().saturating_sub(offset_before);
        let events = cap.events();
        assert_eq!(events.len(), 1, "恰一轮等待分段事件（成功零额外事件）");
        assert_eq!(events[0].target, "skeleton::ratelimit::acquire");
        assert_eq!(events[0].level, Level::DEBUG);
        assert_eq!(events[0].field("round"), Some("1"));
        assert_eq!(
            events[0].field("deficit"),
            Some("2.5"),
            "事件缺口=请求 3−账本真值 0.5"
        );
        assert_eq!(events[0].field("wait_ns"), Some("1250000000"));
        assert_eq!(
            actual_wait,
            Duration::from_millis(1250),
            "事件 wait_ns=实际睡眠推进（虚拟兑付）"
        );
        assert_eq!(sleeper.sleep_count(), 1, "事件轮数=实际睡眠轮数");
        assert_eq!(probe(&bucket), 0.0, "账本 0.5+2.5−3=0（逐笔守恒）");

        // op4 空桶拒绝：warn.available=0 与账本真值一致。
        let cap = Capture::new();
        tracing::subscriber::with_default(cap.subscriber(), || {
            let err = bucket.try_acquire(4).expect_err("0 < 4 必拒");
            assert!(matches!(err, TryAcquireError::Insufficient { .. }));
            let event = only(&cap, "skeleton::ratelimit::try_acquire");
            assert_eq!(event.field("available"), Some("0.0"));
            assert_eq!(event.field("wait_ns"), Some("2000000000"));
        });
        assert_eq!(probe(&bucket), 0.0, "拒绝不改账本");

        // op5 超容量：warn 无账本读数（available 缺位=诚实面），账本不动。
        let cap = Capture::new();
        tracing::subscriber::with_default(cap.subscriber(), || {
            let err = bucket.try_acquire(200).expect_err("200 > capacity 必拒");
            assert!(matches!(err, TryAcquireError::ExceedsCapacity(_)));
            let event = only(&cap, "skeleton::ratelimit::try_acquire");
            assert_eq!(event.field("permits"), Some("200"));
            assert_eq!(event.field("reason"), Some("exceeds_capacity"));
            assert_eq!(event.field("available"), None, "超容量无账本读数可对");
        });
        assert_eq!(probe(&bucket), 0.0, "超容量不改账本");

        // 全程守恒：回填 (0.5+0.25+1.25)s×2/s = 4.0 = 消费 1+3 + 终余量 0。
        let refill = Duration::from_millis(2000).as_secs_f64() * 2.0;
        assert!(
            (refill - (4.0 + probe(&bucket))).abs() <= 1e-9,
            "全程账本守恒：回填 {refill} ≠ 消费 4 + 终余量 {}",
            probe(&bucket)
        );
    }
}
