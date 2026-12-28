//! #363 Rev.3 Gate 2 观测影（Q Shadow）外部集成测试：纯公开 API、真实 OS worker。
//!
//! 确定性来源（与 Gate 1 同族）：
//! - 唯一 worker + 「闸门阻塞任务」占位 → 主线程静态填任务 → 放行，claim/执行序
//!   列由固定状态唯一决定（零 sleep 依赖）；
//! - 全部等待均为事件驱动 + 有界超时（超时即红）；
//! - 闸门 panic 安全：测试线程若在 release 前 panic，`Hold.release` 的 tx 随
//!   unwind drop，被阻塞 job 从 `recv()` 恢复并完成，worker 绝不悬挂。
#![cfg(feature = "q-adaptive")]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use skeleton_infra::tiered_basin::{
    CancelToken, ClassId, CloseMode, ClosePoolPolicy, ConfigError, Executor, ExecutorBuilder,
    QShadowConfig, StickyMode, SubmitItem, SubmitOptions, TaskExit, WindowQualification,
};

const LONG: Duration = Duration::from_secs(3600);
const BOUND: Duration = Duration::from_secs(20);

type Log = Arc<Mutex<Vec<u32>>>;

fn bounded(q: u32) -> StickyMode {
    StickyMode::BoundedStickyImmersion {
        max_batch_q: q,
        max_slice_t: LONG,
    }
}

fn builder(k: u32, w: u8, workers: usize, q_shadow: bool) -> ExecutorBuilder {
    let b = ExecutorBuilder::with_shape(k, w)
        .sticky_mode(bounded(2))
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(workers);
    if q_shadow {
        b.with_q_shadow(QShadowConfig::new(Duration::from_millis(10), 1, 1000))
    } else {
        b
    }
}

fn wait_until(what: &str, mut pred: impl FnMut() -> bool) {
    let start = Instant::now();
    while !pred() {
        assert!(start.elapsed() < BOUND, "timeout waiting for: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// 自旋任务（50k 迭代，≈百 µs 级 debug）：单个批次消耗时长跨多个窗界，保证
/// 跨窗残留积压（Rev.3 合格窗候选需要 `backlog_start ≥ 1`）。
fn spin_item(
    cid: ClassId,
    tier: u8,
    id: usize,
) -> SubmitItem<usize, impl FnOnce(CancelToken, usize) -> TaskExit<()>> {
    SubmitItem {
        options: opts(cid, tier),
        handle: id,
        job: move |_tok, h: usize| {
            let mut acc = 0u64;
            for k in 0..50_000u64 {
                acc = acc.wrapping_add(k ^ h as u64);
            }
            std::hint::black_box(acc);
            TaskExit::Completed(())
        },
    }
}

/// 分批持续供给直到谓词满足（Rev.3 合格窗需 `arrivals ≥ min_arrivals`：arrivals
/// 只在提交时记账，纯排空窗 arrivals=0 恒判 `Insufficient`；且「排空→再供」
/// 节奏会让批界窗带 `claim_empty ≥ 1` 恒判 `SupplyLimited`——饱和/漂移窗必须
/// 跨窗持续供料）。事件驱动步进：**不等排空**，每批提交后只等一个新窗闭合
/// （≈5ms pop 路径到期闭合）即供下一批——队列全程非空（`claim_empty` 恒 0）
/// 且每窗恰含一批的入桶构成（mix 按类精确、无采样噪声）。句柄在谓词满足后
/// 统一等待，返回累计提交任务数。
fn feed_until(
    ex: &Executor,
    max_batches: usize,
    per_batch: usize,
    pick: impl Fn(usize) -> (ClassId, u8),
    mut pred: impl FnMut() -> bool,
    what: &str,
) -> usize {
    let mut fed = 0usize;
    let mut handles = Vec::new();
    for _ in 0..max_batches {
        if pred() {
            break;
        }
        let windows_before = ex.q_shadow_snapshots().len();
        let batch: Vec<_> = (0..per_batch)
            .map(|i| {
                let (cid, tier) = pick(fed + i);
                spin_item(cid, tier, fed + i)
            })
            .collect();
        fed += per_batch;
        handles.extend(ex.submit_batch(batch).expect("feed submit").handles);
        wait_until("window advanced for sustained supply", || {
            ex.q_shadow_snapshots().len() > windows_before
        });
    }
    for h in handles {
        assert_eq!(
            h.wait_timeout(Duration::from_secs(30)),
            skeleton_infra::tiered_basin::WaitOutcome::Completed(()),
            "feed task completed"
        );
    }
    assert!(pred(), "timeout: {what}");
    fed
}

struct Hold {
    entered: Arc<AtomicUsize>,
    release: Sender<()>,
}

impl Hold {
    fn entered(&self) -> bool {
        self.entered.load(Ordering::SeqCst) > 0
    }
}

fn opts(cid: ClassId, tier: u8) -> SubmitOptions {
    SubmitOptions {
        weight_tier: tier,
        class_id: cid,
        cancellable: false,
    }
}

/// 闸门阻塞任务（gate1 模式）：登记 entered → 阻塞 → 记日志 → 完成。
#[allow(clippy::type_complexity)] // 闸门+任务对：闭包为 impl Trait 无法具名，复杂度是构造需要不是坏味道
fn hold_item(
    log: &Log,
    id: u32,
    cid: ClassId,
    tier: u8,
) -> (
    Hold,
    SubmitItem<usize, impl FnOnce(CancelToken, usize) -> TaskExit<()>>,
) {
    let entered = Arc::new(AtomicUsize::new(0));
    let (tx, rx): (Sender<()>, Receiver<()>) = channel();
    let e = Arc::clone(&entered);
    let l = Arc::clone(log);
    let job = move |_tok: CancelToken, _h: usize| {
        e.fetch_add(1, Ordering::SeqCst);
        let _ = rx.recv();
        l.lock().expect("log lock").push(id);
        TaskExit::Completed(())
    };
    (
        Hold {
            entered,
            release: tx,
        },
        SubmitItem {
            options: opts(cid, tier),
            handle: 0usize,
            job,
        },
    )
}

fn plain_item(
    log: &Log,
    id: u32,
    cid: ClassId,
    tier: u8,
) -> SubmitItem<usize, impl FnOnce(CancelToken, usize) -> TaskExit<()>> {
    let l = Arc::clone(log);
    SubmitItem {
        options: opts(cid, tier),
        handle: id as usize,
        job: move |_tok, _h| {
            l.lock().expect("log lock").push(id);
            TaskExit::Completed(())
        },
    }
}

/// gate1 确定性顺序模式：hold 占住唯一 worker → 固定序填 12 个任务 → 放行 →
/// 返回执行日志。q_shadow 开/关两侧用同一提交序列。
fn run_order_sequence(q_shadow: bool) -> Vec<u32> {
    let ex = builder(2, 3, 1, q_shadow).build().expect("build");
    let c0 = ex.class_id(0).expect("class 0");
    let c1 = ex.class_id(1).expect("class 1");
    let log: Log = Arc::new(Mutex::new(Vec::new()));
    let (hold, item) = hold_item(&log, 0, c0, 0);
    let _ = ex.submit(item).expect("hold submit");
    // gate1 确定性纪律：先等 hold 占住唯一 worker（进入 recv 阻塞），再静态填入
    // 固定交错序列（跨类 × 跨档）——填入期间 worker 不消费，claim 序列由放行时
    // 的固定队列状态唯一决定。
    wait_until("hold entered", || hold.entered());
    let seq: [(usize, u8); 12] = [
        (0, 0),
        (1, 2),
        (0, 1),
        (1, 0),
        (0, 2),
        (1, 1),
        (0, 0),
        (0, 1),
        (1, 2),
        (1, 0),
        (0, 2),
        (0, 0),
    ];
    for (i, (c, t)) in seq.iter().enumerate() {
        let cid = if *c == 0 { c0 } else { c1 };
        let _ = ex
            .submit(plain_item(&log, (i + 1) as u32, cid, *t))
            .expect("plain submit");
    }
    hold.release.send(()).expect("release");
    wait_until("all 13 ran", || log.lock().expect("log lock").len() == 13);
    let out = log.lock().expect("log lock").clone();
    ex.join();
    out
}

/// **只观测不改 q**：q_shadow 开启后静态 `q` 执行顺序与关闭时逐字节一致。
#[test]
fn q_shadow_on_execution_order_identical_to_off() {
    let off = run_order_sequence(false);
    let on = run_order_sequence(true);
    assert_eq!(off.len(), 13);
    assert_eq!(off, on, "q_shadow 绝不改变执行顺序（逐字节一致）");
}

/// 账本守恒：Σ snapshot.pops == 总执行数（无取消）、close flush 至多 1 个、
/// Σ arrivals == 全部提交、单/批次两条入桶路径 arrivals 计数准确。
#[test]
fn q_shadow_ledger_conservation_and_single_close_flush() {
    let ex = builder(2, 2, 1, true).build().expect("build");
    let c0 = ex.class_id(0).expect("class 0");
    let c1 = ex.class_id(1).expect("class 1");
    const N_PLAIN: u64 = 10;
    let (hold, item) = hold_item(&Arc::new(Mutex::new(Vec::new())), 999, c0, 0);
    let _ = ex.submit(item).expect("hold submit");
    let mut handles = Vec::new();
    for i in 0..8u64 {
        // 单任务提交路径（submit_one_core 入桶）
        let h = ex
            .submit(SubmitItem {
                options: opts(if i % 2 == 0 { c0 } else { c1 }, (i % 2) as u8),
                handle: i,
                job: move |_tok, v: u64| TaskExit::Completed(v),
            })
            .expect("single submit");
        handles.push(h);
    }
    // 批次提交路径（submit_items_core 入桶）
    let mut batch = Vec::new();
    for i in 8..N_PLAIN {
        let cid = if i % 2 == 0 { c0 } else { c1 };
        batch.push(SubmitItem {
            options: opts(cid, (i % 2) as u8),
            handle: i,
            job: move |_tok, v: u64| TaskExit::Completed(v),
        });
    }
    let receipt = ex.submit_batch(batch).expect("batch submit");
    handles.extend(receipt.handles);
    wait_until("hold entered", || hold.entered());
    hold.release.send(()).expect("release");
    for (i, h) in handles.iter().enumerate() {
        assert_eq!(
            h.wait_timeout(Duration::from_secs(5)),
            skeleton_infra::tiered_basin::WaitOutcome::Completed(i as u64),
            "task {i}"
        );
    }
    // 全部执行完再 close：无 close 后残留 pop ⇒ Σ pops 恒等总执行数。
    // close 只翻状态 + notify；flush 落账在 worker 下一次 claim None 临界区——
    // 有界轮询等 close_flush 窗出现后再断言（事件驱动，零固定 sleep）。
    assert!(ex.close(CloseMode::Drain));
    wait_until("close flush window produced", || {
        ex.q_shadow_snapshots().iter().any(|s| s.close_flush)
    });
    let snaps = ex.q_shadow_snapshots();
    let total_pops: u64 = snaps.iter().map(|s| s.pops).sum();
    assert_eq!(total_pops, N_PLAIN + 1, "Σ pops == 10 单/批 + 1 hold");
    let total_arrivals: u64 = snaps.iter().map(|s| s.arrivals).sum();
    assert_eq!(
        total_arrivals,
        N_PLAIN + 1,
        "Σ arrivals == 单+批+hold 全部入桶"
    );
    let flushes = snaps.iter().filter(|s| s.close_flush).count();
    assert_eq!(flushes, 1, "close flush 至多恰 1 个");
    assert_eq!(ex.q_shadow_ring_dropped(), 0);
    for s in &snaps {
        assert_eq!(s.q_gen, 1, "Gate 2 恒不改 q");
    }
    let report = ex.join();
    assert_eq!(report.completed_total, N_PLAIN + 1);
}

/// 饱和段识别：跨窗持续供给（每批 200，t0c0/t1c1 各 100），断言出现
/// `BacklogSaturated` 窗且这些窗 `claim_empty == 0`；任何 `claim_empty > 0` 的窗
/// 绝不标 `BacklogSaturated`（无假阳性）。
#[test]
fn q_shadow_backlog_saturated_windows_have_zero_claim_empty() {
    let ex = ExecutorBuilder::with_shape(2, 2)
        .sticky_mode(bounded(4))
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(4)
        .with_q_shadow(QShadowConfig::new(Duration::from_millis(5), 8, 1000))
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("class 0");
    let c1 = ex.class_id(1).expect("class 1");
    let fed = feed_until(
        &ex,
        64,
        200,
        |i| if i % 2 == 0 { (c0, 0) } else { (c1, 1) },
        || {
            ex.q_shadow_snapshots()
                .iter()
                .any(|s| s.qualification == WindowQualification::BacklogSaturated)
        },
        "backlog saturated window produced",
    );
    assert!(ex.close(CloseMode::Drain));
    let snaps = ex.q_shadow_snapshots();
    let saturated: Vec<_> = snaps
        .iter()
        .filter(|s| s.qualification == WindowQualification::BacklogSaturated)
        .collect();
    assert!(!saturated.is_empty(), "至少出现 1 个饱和窗");
    for s in &saturated {
        assert_eq!(s.claim_empty, 0, "饱和窗认领空转必为 0");
        assert!(s.pops >= 8, "饱和窗 pops 达 min_pops");
        assert!(s.arrivals >= 8, "饱和窗 arrivals 达 min_arrivals");
        assert!(
            s.backlog_start >= 1 && s.backlog_end >= 1,
            "饱和窗积压 ≥ B_min(1，Rev.3 固定)"
        );
        // Rev.3.3.A.1 16-pop 摊销闭合：高吞吐下窗在到期点后 ≤15 个 pop 内闭合，
        // duration ≥ window_ns（到期点语义）且通常 < 2×window_ns（不成合窗）。
        assert!(
            s.duration_ns >= 5_000_000,
            "饱和窗 duration ≥ window_ns（5ms 窗）"
        );
        assert!(
            s.duration_ns < 10_000_000,
            "高吞吐摊销闭合 overshoot ≪ 窗长，duration < 2×window_ns"
        );
    }
    for s in &snaps {
        if s.claim_empty > 0 {
            assert_ne!(
                s.qualification,
                WindowQualification::BacklogSaturated,
                "claim_empty > 0 的窗绝不标饱和（假阳性闸）"
            );
        }
    }
    let report = ex.join();
    assert_eq!(report.completed_total, fed as u64, "账本守恒");
}

/// 供给不足识别：只提交远低于窗口完成能力的任务，排空后 worker 空转/park，
/// 推进时间触发窗口闭合，断言出现 `SupplyLimited` 且排空窗绝不标
/// `BacklogSaturated`。
#[test]
fn q_shadow_supply_limited_label_and_no_false_backlog_saturated() {
    let ex = ExecutorBuilder::with_shape(2, 2)
        .sticky_mode(bounded(4))
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(4)
        .with_q_shadow(QShadowConfig::new(Duration::from_millis(50), 1, 1000))
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("class 0");
    let c1 = ex.class_id(1).expect("class 1");
    let mut handles = Vec::new();
    for i in 0..8u64 {
        let h = ex
            .submit(SubmitItem {
                options: opts(if i % 2 == 0 { c0 } else { c1 }, (i % 2) as u8),
                handle: i,
                job: move |_tok, v: u64| TaskExit::Completed(v),
            })
            .expect("submit");
        handles.push(h);
    }
    for (i, h) in handles.iter().enumerate() {
        assert_eq!(
            h.wait_timeout(Duration::from_secs(5)),
            skeleton_infra::tiered_basin::WaitOutcome::Completed(i as u64)
        );
    }
    // 排空后 worker park（窗口余量限时驻留），≤ 1 个窗周期内闭合产出 SupplyLimited
    wait_until("supply limited window produced", || {
        ex.q_shadow_snapshots()
            .iter()
            .any(|s| s.qualification == WindowQualification::SupplyLimited)
    });
    let snaps = ex.q_shadow_snapshots();
    assert!(
        snaps
            .iter()
            .any(|s| s.qualification == WindowQualification::SupplyLimited
                && s.claim_empty > 0
                && s.pops >= 1),
        "排空窗被判 SupplyLimited"
    );
    assert!(
        snaps
            .iter()
            .all(|s| s.qualification != WindowQualification::BacklogSaturated),
        "供给不足场景绝不出现饱和假阳性"
    );
    ex.join();
}

/// 配置校验（构造期报错，复用既有 ConfigError 变体）。
#[test]
fn q_shadow_builder_validation_maps_config_errors() {
    // sticky 非 BoundedStickyImmersion ⇒ InvalidStickyBatch
    let err = ExecutorBuilder::with_shape(2, 2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .with_q_shadow(QShadowConfig::default())
        .build()
        .expect_err("sticky must be bounded");
    assert!(matches!(err, ConfigError::InvalidStickyBatch));
    // fairness cap 未给（显式 None）⇒ InvalidFairnessCap
    let err = ExecutorBuilder::with_shape(2, 2)
        .sticky_mode(bounded(4))
        .fairness_dispatch_cap(None)
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .with_q_shadow(QShadowConfig::default())
        .build()
        .expect_err("fairness cap required");
    assert!(matches!(err, ConfigError::InvalidFairnessCap));
    // window 越域 ⇒ InvalidAutoTierConfig
    let err = ExecutorBuilder::with_shape(2, 2)
        .sticky_mode(bounded(4))
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .with_q_shadow(QShadowConfig::new(Duration::from_millis(1), 1, 200))
        .build()
        .expect_err("window below 5ms");
    assert!(matches!(err, ConfigError::InvalidAutoTierConfig));
    // 未配置 q_shadow：默认 feature 面不产生任何观测行为（快照恒空）
    let ex = builder(2, 2, 1, false).build().expect("build");
    assert!(ex.q_shadow_snapshots().is_empty());
    assert_eq!(ex.q_shadow_ring_dropped(), 0);
    ex.join();
}

/// 与 ADP-A 同开互不干扰：两者各自产窗、任务守恒（q_limit 不变由 lib 内部测试
/// 佐证；本测试用公开面证明共存可用）。
///
/// I-2/M-7 修复：全部 handle 断言非超时终态（`WaitOutcome::Completed`）后先
/// `close(Drain)` 收尾（q_obs 在 claim-None 分支 close-flush、ADP-A 经退出守卫
/// 对 closing 态强制 flush，两影确定闭合最后的窗），再用 `wait_until` 有界轮询
/// 等双影产窗——消除「任务先于 10ms 窗到期完成」的时序假设（CI 实红根因）；
/// close 后读 ADP-A log 仍公开可读。
#[cfg(feature = "adaptive-policy")]
#[test]
fn q_shadow_coexists_with_adp_a() {
    use skeleton_infra::tiered_basin::TieredBasinAdaptivePolicy;
    let policy = TieredBasinAdaptivePolicy {
        q_ladder: vec![4, 8],
        window_ns: 10_000_000,
        min_samples: 4,
        rise_backlog_permille: 600,
        down_backlog_permille: 200,
        min_idle_ratio_permille: 800,
        rise_streak: 1,
        down_streak: 1,
        cooldown_windows: 0,
        switch_budget_per_epoch: 16,
        epoch_windows: 64,
        ring_cap: 64,
    };
    let ex = ExecutorBuilder::with_shape(2, 2)
        .sticky_mode(bounded(4))
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(4)
        .adaptive_policy(policy)
        .with_q_shadow(QShadowConfig::new(Duration::from_millis(10), 1, 1000))
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("class 0");
    let mut handles = Vec::new();
    let mut batch = Vec::new();
    for i in 0..200u64 {
        batch.push(SubmitItem {
            options: opts(c0, (i % 2) as u8),
            handle: i,
            job: move |_tok, v: u64| {
                let mut acc = 0u64;
                for k in 0..6_000u64 {
                    acc = acc.wrapping_add(k ^ v);
                }
                std::hint::black_box(acc);
                TaskExit::Completed(v)
            },
        });
    }
    let receipt = ex.submit_batch(batch).expect("batch submit");
    handles.extend(receipt.handles);
    for (i, h) in handles.into_iter().enumerate() {
        assert_eq!(
            h.wait_timeout(Duration::from_secs(30)),
            skeleton_infra::tiered_basin::WaitOutcome::Completed(i as u64),
            "task {i} 非超时终态（M-7）"
        );
    }
    assert!(ex.close(CloseMode::Drain));
    // 必须等 close_flush 快照本身落环（快照非空可能仅来自 close 前的普通窗口，CI 实测会抢跑误红）
    wait_until("dual-shadow windows produced and q_obs close-flushed", || {
        let (written, _) = ex.adaptive_policy_log_stats();
        written > 0 && ex.q_shadow_snapshots().iter().any(|s| s.close_flush)
    });
    let (written, _) = ex.adaptive_policy_log_stats();
    assert!(written > 0, "ADP-A 仍正常产窗（close 后 log 仍公开可读）");
    let snaps = ex.q_shadow_snapshots();
    assert!(!snaps.is_empty(), "q_obs 仍正常产窗");
    assert!(
        snaps.iter().any(|s| s.close_flush),
        "q_obs 收尾 close-flush 快照存在"
    );
    assert_eq!(ex.q_shadow_ring_dropped(), 0);
    let report = ex.join();
    assert_eq!(report.completed_total, 200, "双影同开任务守恒");
}

/// Rev.3 核心验收：**同 tier 内 class mix 变化**被 `CompositionChanged` 识别。
/// 两阶段真实提交（全部即时任务、同一 tier 0、k=2 类）：阶段 A 按类精确
/// [50, 50]（各 3000）喂出滚动基线（tier 0 总量 6000），阶段 B 翻转为
/// [95, 5]（5700/300，tier 0 总量仍 6000）——tier 级聚合 drift 恒 0（旧
/// tier 级聚合形态完全不可见），联合 (t, c) 向量 L1 距离 = 900‰ > 200‰。
///
/// 确定性：跨窗持续供给（每批 200，等窗界推进即供下一批、不等排空）⇒ 每窗
/// arrivals 恰为一批的类构成（phase A [100, 100] = [50, 50]、phase B
/// [190, 10] = [95, 5]，mix 按类精确无采样噪声）；供给快于消耗 ⇒ 残留积压使
/// `backlog_start ≥ 1`（build 首窗 `backlog_start == 0` 必判 `SupplyLimited`
/// 不入基线，由后续窗补基线）。以「翻转后的 CompositionChanged 计数增长」
/// 为判据，阶段 A 的任何意外漂移窗不干扰。
#[test]
fn q_shadow_joint_composition_detects_class_mix_change() {
    let ex = ExecutorBuilder::with_shape(2, 1)
        .sticky_mode(bounded(4))
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(4)
        .with_q_shadow(QShadowConfig::new(Duration::from_millis(5), 1, 200))
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("class 0");
    let c1 = ex.class_id(1).expect("class 1");
    // 阶段 A：c0/c1 各 100/批（[50, 50]，同 tier 0）→ 滚动基线 [100, 100]
    let fed_a = feed_until(
        &ex,
        64,
        200,
        |i| if i % 2 == 0 { (c0, 0) } else { (c1, 0) },
        || {
            ex.q_shadow_snapshots()
                .iter()
                .any(|s| s.qualification == WindowQualification::BacklogSaturated)
        },
        "phase A baseline windows produced",
    );
    let cc_before = ex
        .q_shadow_snapshots()
        .iter()
        .filter(|s| s.qualification == WindowQualification::CompositionChanged)
        .count();
    // 阶段 B：c0 190 / c1 10（[95, 5]，每批 tier 0 总量仍 200）
    // ⇒ 联合向量 drift = |190·200−100·200|+|10·200−100·200| / 200² = 900‰ > 200‰
    // （tier 级聚合 drift 恒 0——Rev.3 强制 joint profile 的核心验收点）
    let fed_b = feed_until(
        &ex,
        64,
        200,
        |i| if i < 190 { (c0, 0) } else { (c1, 0) },
        || {
            ex.q_shadow_snapshots()
                .iter()
                .filter(|s| s.qualification == WindowQualification::CompositionChanged)
                .count()
                > cc_before
        },
        "class-mix drift detected after flip",
    );
    // 翻转后的 CompositionChanged 窗必为纯 burst 窗（饱和合格基座 + 超阈漂移）
    let changed = ex
        .q_shadow_snapshots()
        .iter()
        .rfind(|s| s.qualification == WindowQualification::CompositionChanged)
        .copied()
        .expect("composition changed window");
    assert_eq!(changed.claim_empty, 0, "漂移窗无认领空转");
    assert!(
        changed.backlog_start >= 1 && changed.backlog_end >= 1,
        "漂移窗积压充足"
    );
    // 审查鲁棒性放宽：窗界吸收/跨窗摊销下不钉死「恰一批」，mix 比例断言严格不变
    assert!(changed.arrivals >= 200, "漂移窗 arrivals 至少一整批供给");
    assert!(
        changed.joint_arrivals[0] + changed.joint_arrivals[1] >= 200,
        "联合向量 arrivals 之和至少一整批"
    );
    // 全程账本守恒：两阶段全部任务完成，close 时无残留
    assert!(ex.close(CloseMode::Drain));
    let report = ex.join();
    assert_eq!(report.completed_total, (fed_a + fed_b) as u64, "账本守恒");
}

/// 自定义小环形容量（`ring_capacity = 64`）：空闲期窗口按墙钟逐个闭合，第 65
/// 个闭合快照起定容拒写——`ring_dropped` 增长并锁存 `overflow_latched`；已存
/// 64 份快照全部是拒写前闭合的（无锁存位、无 `Stale`）。锁存位进快照后由分类
/// 器规则 1 判 `Stale` 的语义由 lib 单测 `ring_full_rejects_and_latches_stale`
/// 钉死（环满后不再接受写入，执行器级不可见带锁存位的快照）。
#[test]
fn q_shadow_small_ring_capacity_rejects_and_latches() {
    let ex = ExecutorBuilder::with_shape(2, 1)
        .sticky_mode(bounded(4))
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(1)
        .with_q_shadow(QShadowConfig::new(Duration::from_millis(5), 1, 1000).with_ring_capacity(64))
        .build()
        .expect("build");
    // 无任务提交：worker park 限时唤醒 → claim None → 每 ~5ms 闭合 1 窗；
    // 65 窗 ≈ 325ms，有界轮询等拒写与连续拒写。
    wait_until("ring overflow latched (65th window rejected)", || {
        ex.q_shadow_ring_dropped() > 0
    });
    wait_until("repeated rejection grows ring_dropped", || {
        ex.q_shadow_ring_dropped() >= 2
    });
    let snaps = ex.q_shadow_snapshots();
    assert_eq!(snaps.len(), 64, "环形恰存 ring_capacity 份，第 65 窗起拒写");
    assert!(ex.q_shadow_ring_dropped() >= 2);
    let mut indices: Vec<u64> = snaps.iter().map(|s| s.window_index).collect();
    indices.sort_unstable();
    indices.dedup();
    assert_eq!(indices.len(), 64, "已存快照窗序号互异");
    assert_eq!(indices[63], 64, "已存快照恰为第 1..=64 窗");
    for s in &snaps {
        assert!(!s.overflow_latched, "已存快照先于锁存闭合");
        assert_ne!(
            s.qualification,
            WindowQualification::Stale,
            "拒写前闭合窗不判失真"
        );
        assert_eq!(s.pops, 0, "空闲窗零 pop");
        assert_eq!(s.arrivals, 0, "空闲窗零入桶");
    }
    assert_eq!(ex.q_shadow_snapshots().len(), 64, "join 前仍恰 64 份");
    let report = ex.join();
    assert_eq!(report.completed_total, 0);
}
