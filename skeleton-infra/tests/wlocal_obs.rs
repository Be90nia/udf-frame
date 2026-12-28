#![cfg(feature = "wlocal-obs")]

//! worker-local 观测 PoC 公开 API 集成测试（真实 OS worker + 公开快照/summary 接口）。
//!
//! - 本文件内测试全部经进程级 `TEST_SERIAL` 串行执行，杜绝并发测试任务互相拖慢窗口
//!   或污染进程级测试钩子；每处外部等待均带超时（禁无限等）。
//! - `wlocal-obs-test-hooks` 开启时，用线性化事件钩子记录独立真值，对样本（含全部非豁免窗）
//!   逐窗做 `pops` / `claim_empty` 100% 精确相等断言（零百分比容忍）。

#[cfg(feature = "wlocal-obs-test-hooks")]
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use skeleton_infra::tiered_basin::{
    BasinClock, CloseMode, ClosePoolPolicy, ConfigError, Executor, ExecutorBuilder,
    ExecutorMetrics, JoinObservation, StickyMode, SubmitItem, SubmitOptions, TaskExit, TaskHandle,
    WaitOutcome, WorkerLocalObsSnapshot, WorkerObsWindowKind,
};

const KIND_ORDER: [WorkerObsWindowKind; 6] = [
    WorkerObsWindowKind::BacklogSaturated,
    WorkerObsWindowKind::SupplyLimited,
    WorkerObsWindowKind::Insufficient,
    WorkerObsWindowKind::Stale,
    WorkerObsWindowKind::Coalesced,
    WorkerObsWindowKind::CloseFlush,
];

static TEST_SERIAL: Mutex<()> = Mutex::new(());

fn serial_lock() -> MutexGuard<'static, ()> {
    TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(feature = "wlocal-obs-test-hooks")]
#[derive(Default, Debug)]
struct TruthData {
    per_epoch: HashMap<u64, (u64, u64)>,
    total_pops: u64,
    total_empty: u64,
}

struct HookCtx {
    #[cfg(feature = "wlocal-obs-test-hooks")]
    data: Arc<Mutex<TruthData>>,
}

impl HookCtx {
    fn install() -> Self {
        #[cfg(feature = "wlocal-obs-test-hooks")]
        {
            let data = Arc::new(Mutex::new(TruthData::default()));
            let sink = Arc::clone(&data);
            Executor::set_worker_local_obs_test_hook(Some(Arc::new(move |epoch, is_pop| {
                let mut g = sink.lock().unwrap_or_else(|e| e.into_inner());
                let entry = g.per_epoch.entry(epoch).or_insert((0, 0));
                if is_pop {
                    entry.0 += 1;
                    g.total_pops += 1;
                } else {
                    entry.1 += 1;
                    g.total_empty += 1;
                }
            })));
            Self { data }
        }
        #[cfg(not(feature = "wlocal-obs-test-hooks"))]
        {
            Self {}
        }
    }

    #[cfg(feature = "wlocal-obs-test-hooks")]
    fn snapshot(&self) -> TruthData {
        let g = self.data.lock().unwrap_or_else(|e| e.into_inner());
        TruthData {
            per_epoch: g.per_epoch.clone(),
            total_pops: g.total_pops,
            total_empty: g.total_empty,
        }
    }
}

impl Drop for HookCtx {
    fn drop(&mut self) {
        #[cfg(feature = "wlocal-obs-test-hooks")]
        Executor::set_worker_local_obs_test_hook(None);
    }
}

fn assert_all_samples_match_truth(snap: &WorkerLocalObsSnapshot, ctx: &HookCtx) -> usize {
    assert_eq!(
        snap.kind_counts.iter().sum::<u64>(),
        snap.windows_closed,
        "六类计数之和必须等于累计闭窗总数"
    );
    #[cfg(feature = "wlocal-obs-test-hooks")]
    {
        let t = ctx.snapshot();
        let mut non_exempt_checked = 0usize;
        for s in &snap.samples {
            let expected = t.per_epoch.get(&s.epoch).copied().unwrap_or((0, 0));
            if !is_exempt(s.kind) {
                non_exempt_checked += 1;
            }
            assert_eq!(
                (s.pops, s.claim_empty),
                expected,
                "window epoch={} kind={:?} 计数与独立线性化真值不符（非豁免窗零容忍）",
                s.epoch,
                s.kind
            );
        }
        non_exempt_checked
    }
    #[cfg(not(feature = "wlocal-obs-test-hooks"))]
    {
        let _ = ctx;
        snap.samples.iter().filter(|s| !is_exempt(s.kind)).count()
    }
}

#[derive(Clone)]
struct ManualClock {
    inner: Arc<ManualClockInner>,
}

struct ManualClockInner {
    base: Instant,
    nanos: AtomicU64,
}

impl ManualClock {
    fn new() -> Self {
        Self {
            inner: Arc::new(ManualClockInner {
                base: Instant::now(),
                nanos: AtomicU64::new(0),
            }),
        }
    }

    fn advance_ms(&self, ms: u64) {
        self.inner
            .nanos
            .fetch_add(ms.saturating_mul(1_000_000), Ordering::SeqCst);
    }
}

impl BasinClock for ManualClock {
    fn now(&self) -> Instant {
        self.inner.base + Duration::from_nanos(self.inner.nanos.load(Ordering::SeqCst))
    }
}

fn close_and_settle(ex: &mut Executor, mode: CloseMode) -> ExecutorMetrics {
    ex.close(mode);
    let start = Instant::now();
    // 收敛判据含 quiescent（workers 可能尚未走完 WorkerExitGuard 末窗归档），
    // 故额外有界等待 workers_alive == 0，确保末个退出守卫的强制闭窗已落账。
    loop {
        let m = ex.metrics_snapshot();
        if m.workers_alive == 0 {
            assert!(
                matches!(
                    ex.join_timeout(Duration::from_secs(5)),
                    JoinObservation::Converged
                ),
                "workers 全退后 join_timeout 必收敛"
            );
            return m;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "执行器退出超时");
        thread::sleep(Duration::from_millis(1));
    }
}

fn base_builder(workers: usize, window_ns: Duration) -> ExecutorBuilder {
    Executor::builder(4, 2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(workers)
        .with_worker_local_obs(window_ns)
}

fn submit_short(ex: &Executor, class_slot: u32, cancellable: bool) -> TaskHandle<u64> {
    let cid = ex.class_id(class_slot).expect("class slot valid");
    ex.submit(SubmitItem {
        options: SubmitOptions {
            weight_tier: 0,
            class_id: cid,
            cancellable,
        },
        handle: 0u64,
        job: |_, h: u64| {
            let mut acc = h;
            for i in 0..120u64 {
                acc = acc.wrapping_add(i.wrapping_mul(0x9E37_79B9));
            }
            TaskExit::Completed(std::hint::black_box(acc))
        },
    })
    .expect("submit accepted")
}

fn submit_slow_n(ex: &Executor, n: usize, cancellable: bool) -> Vec<TaskHandle<u64>> {
    let cid = ex.class_id(0).expect("class 0");
    (0..n)
        .map(|_| {
            ex.submit(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable,
                },
                handle: 0u64,
                job: |_, h: u64| {
                    let mut acc = h;
                    for i in 0..300_000u64 {
                        acc = acc.wrapping_add(i.wrapping_mul(0x9E37_79B9));
                    }
                    TaskExit::Completed(std::hint::black_box(acc))
                },
            })
            .expect("submit accepted")
        })
        .collect()
}

fn submit_n(ex: &Executor, n: usize, cancellable: bool) -> Vec<TaskHandle<u64>> {
    (0..n)
        .map(|i| submit_short(ex, (i % 4) as u32, cancellable))
        .collect()
}

fn assert_handles_done(handles: Vec<TaskHandle<u64>>) {
    for h in handles {
        assert!(
            matches!(
                h.wait_timeout(Duration::from_secs(5)),
                WaitOutcome::Completed(_)
            ),
            "任务必须在超时内完成"
        );
    }
}

fn is_exempt(kind: WorkerObsWindowKind) -> bool {
    matches!(
        kind,
        WorkerObsWindowKind::Stale
            | WorkerObsWindowKind::Coalesced
            | WorkerObsWindowKind::CloseFlush
    )
}

fn count_kind(snap: &WorkerLocalObsSnapshot, kind: WorkerObsWindowKind) -> u64 {
    kind_counts_index(kind);
    snap.samples.iter().filter(|s| s.kind == kind).count() as u64
}

fn kind_counts_index(kind: WorkerObsWindowKind) -> usize {
    KIND_ORDER
        .iter()
        .position(|&k| k == kind)
        .expect("kind in fixed table")
}

#[test]
fn wlocal_obs_default_off_and_debug_summary_shape() {
    let _serial = serial_lock();

    let mut off = Executor::builder(4, 2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(2)
        .build()
        .expect("build without obs");
    assert!(off.worker_local_obs_snapshot().is_none());
    assert_eq!(off.worker_local_obs_debug_summary(), (0, 0.0, 0, [0; 6]));
    close_and_settle(&mut off, CloseMode::Drain);

    let zero_err = base_builder(2, Duration::ZERO)
        .build()
        .expect_err("window_ns=0 必须拒绝");
    assert_eq!(zero_err, ConfigError::InvalidAutoTierConfig);

    let clock = ManualClock::new();
    let mut ex = base_builder(2, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build obs");
    assert_eq!(ex.worker_local_obs_debug_summary(), (0, 0.0, 0, [0; 6]));

    let handles = submit_n(&ex, 200, false);
    clock.advance_ms(60);
    let trigger = submit_n(&ex, 10, false);
    assert_handles_done(handles);
    assert_handles_done(trigger);
    close_and_settle(&mut ex, CloseMode::Drain);

    let snap = ex.worker_local_obs_snapshot().expect("snapshot");
    let (windows_closed, avg_scan_ns, max_scan_ns, kind_counts) =
        ex.worker_local_obs_debug_summary();
    assert_eq!(windows_closed, snap.windows_closed);
    assert!(avg_scan_ns.is_finite() && avg_scan_ns >= 0.0);
    if snap.windows_closed <= 64 {
        assert_eq!(
            max_scan_ns,
            snap.samples.iter().map(|s| s.scan_ns).max().unwrap_or(0)
        );
        for (i, &c) in kind_counts.iter().enumerate() {
            assert_eq!(c, count_kind(&snap, KIND_ORDER[i]));
        }
    }
    assert!(windows_closed >= 1, "至少闭合一扇窗口");
}

#[test]
fn wlocal_obs_steady_saturation_exact_per_window_and_conservation() {
    let _serial = serial_lock();
    let ctx = HookCtx::install();

    let mut ex = base_builder(4, Duration::from_millis(25))
        .build()
        .expect("build");
    let stop = Arc::new(AtomicBool::new(false));
    let ex_ref = &ex;
    thread::scope(|s| {
        let producer_stop = Arc::clone(&stop);
        s.spawn(move || {
            while !producer_stop.load(Ordering::Relaxed) {
                let handles = submit_n(ex_ref, 200, false);
                assert_handles_done(handles);
            }
        });
        thread::sleep(Duration::from_millis(350));
        stop.store(true, Ordering::Relaxed);
    });
    let report = close_and_settle(&mut ex, CloseMode::Drain);

    let snap = ex.worker_local_obs_snapshot().expect("snapshot");
    let non_exempt: Vec<_> = snap.samples.iter().filter(|s| !is_exempt(s.kind)).collect();
    let saturated = count_kind(&snap, WorkerObsWindowKind::BacklogSaturated);
    let ratio = saturated as f64 / non_exempt.len().max(1) as f64;
    println!(
        "[wlocal_obs saturation] windows_closed={} kind_counts={:?} non_exempt={} saturated={saturated} ratio={ratio:.4} closed_pops_total={}",
        snap.windows_closed,
        snap.kind_counts,
        non_exempt.len(),
        snap.closed_pops_total
    );

    assert!(non_exempt.len() >= 4, "必须积累至少 4 个非豁免窗");
    assert!(
        ratio > 0.90,
        "饱和段 BacklogSaturated 占比须 >90%，实测 {ratio:.4} kind_counts={:?}",
        snap.kind_counts
    );
    assert_eq!(
        snap.closed_pops_total, report.completed_total,
        "全部已闭合窗 pop 总和（末窗已由末 worker 退出强制归档）必须等于完成任务数"
    );
    assert_eq!(
        snap.closed_pops_total,
        report.completed_total + report.panicked_total
    );
    assert_eq!(snap.live_pops, 0);

    #[cfg(feature = "wlocal-obs-test-hooks")]
    {
        let t = ctx.snapshot();
        assert_eq!(
            snap.closed_pops_total, t.total_pops,
            "闭窗总 pop 与独立线性化真值总计账必须 100% 精确相等"
        );
        assert_eq!(snap.closed_claim_empty_total, t.total_empty);
        assert_eq!(t.total_pops, report.completed_total);
    }
    let checked = assert_all_samples_match_truth(&snap, &ctx);
    assert!(checked >= non_exempt.len());
}

#[test]
fn wlocal_obs_pulse_supply_limited_during_stall_and_explicit_denominator() {
    let _serial = serial_lock();
    let ctx = HookCtx::install();

    let clock = ManualClock::new();
    let mut ex = base_builder(4, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build");

    let mut total_submitted = 0u64;
    // 平静相位：纯空桶推进 60ms 后投 1 个探针触发闭窗，再推进 60ms 投 4 个触发下一窗。
    clock.advance_ms(60);
    let p0 = submit_n(&ex, 1, false);
    total_submitted += 1;
    assert_handles_done(p0);
    clock.advance_ms(60);
    let p0b = submit_n(&ex, 4, false);
    total_submitted += 4;
    assert_handles_done(p0b);

    // 洪峰相位：连续 3 段各推进 60ms（< 2×50ms），队列持续有积压。
    let mut hs = Vec::new();
    for _ in 0..3 {
        hs.extend(submit_n(&ex, 800, false));
        clock.advance_ms(30);
        hs.extend(submit_n(&ex, 100, false));
        clock.advance_ms(30);
        hs.extend(submit_n(&ex, 50, false));
    }
    total_submitted += 2850;
    assert_handles_done(hs);

    // 停顿相位：队列已排空，安静推进 60ms 后少量探针触发闭窗（窗口时长 < 2×window_ns）。
    clock.advance_ms(60);
    let stall_probe = submit_n(&ex, 2, false);
    total_submitted += 2;
    assert_handles_done(stall_probe);
    clock.advance_ms(60);
    let stall_probe2 = submit_n(&ex, 2, false);
    total_submitted += 2;
    assert_handles_done(stall_probe2);

    close_and_settle(&mut ex, CloseMode::Drain);
    let snap = ex.worker_local_obs_snapshot().expect("snapshot");

    let supply_limited = count_kind(&snap, WorkerObsWindowKind::SupplyLimited);
    let non_exempt: Vec<_> = snap.samples.iter().filter(|s| !is_exempt(s.kind)).collect();
    let explicit_denominator = non_exempt.iter().filter(|s| s.pops >= 64).count();
    println!(
        "[wlocal_obs pulse] windows_closed={} kind_counts={:?} supply_limited={supply_limited} non_exempt_denominator={} non_exempt_with_min_pops={explicit_denominator}",
        snap.windows_closed,
        snap.kind_counts,
        non_exempt.len()
    );

    assert!(
        supply_limited >= 2,
        "停顿相位必须真实触发 SupplyLimited，实测 kind_counts={:?} samples={:#?}",
        snap.kind_counts,
        snap.samples
    );
    assert!(non_exempt.len() >= 4, "非豁免分类分母必须显式且非平凡");
    assert_eq!(
        snap.closed_pops_total + snap.live_pops,
        total_submitted,
        "脉冲全程总计账不丢不重"
    );
    assert_all_samples_match_truth(&snap, &ctx);
    #[cfg(feature = "wlocal-obs-test-hooks")]
    {
        let t = ctx.snapshot();
        assert_eq!(snap.closed_pops_total, t.total_pops);
        assert_eq!(t.total_pops, total_submitted);
    }
}

#[test]
fn wlocal_obs_coalesced_window_class_and_explicit_counts() {
    let _serial = serial_lock();
    let ctx = HookCtx::install();
    let clock = ManualClock::new();
    let mut ex = base_builder(2, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build");

    // 静默 120ms（>= 2×50ms）无 worker 活动 → 迟到合并窗 Coalesced，即使队列空也不冒充 SupplyLimited。
    clock.advance_ms(120);
    let h = submit_n(&ex, 1, false);
    assert_handles_done(h);
    close_and_settle(&mut ex, CloseMode::Drain);

    let snap = ex.worker_local_obs_snapshot().expect("snapshot");
    let counts: [u64; 6] = KIND_ORDER.map(|k| count_kind(&snap, k));
    println!(
        "[wlocal_obs coalesced] kind_counts[BacklogSaturated,SupplyLimited,Insufficient,Stale,Coalesced,CloseFlush]={counts:?}"
    );
    assert_eq!(snap.samples[0].kind, WorkerObsWindowKind::Coalesced);
    assert_eq!(snap.kind_counts[4], 1);
    assert_all_samples_match_truth(&snap, &ctx);
}

#[test]
fn wlocal_obs_long_blocking_task_300ms_claim_empty_and_no_recount() {
    let _serial = serial_lock();
    let ctx = HookCtx::install();

    let clock = ManualClock::new();
    let mut ex = base_builder(3, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build");

    // 超长阻塞任务：真实 sleep 300ms；期间测试推进 ManualClock（每步 35ms < 50ms）并投零星小任务，
    // 让其余 worker 反复空 claim 触发自然闭窗检查点，同时绝不让窗口达到 100ms Coalesced。
    let cid0 = ex.class_id(0).expect("class 0");
    let long_handle = ex
        .submit(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid0,
                cancellable: false,
            },
            handle: 0u64,
            job: |_, _: u64| {
                thread::sleep(Duration::from_millis(300));
                TaskExit::Completed(99u64)
            },
        })
        .expect("submit long task");
    let mut total_submitted = 1u64;

    let block_real_start = Instant::now();
    let mut trickle = Vec::new();
    while block_real_start.elapsed() < Duration::from_millis(340) {
        clock.advance_ms(35);
        trickle.extend(submit_n(&ex, 3, false));
        total_submitted += 3;
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        long_handle.wait_timeout(Duration::from_secs(2)),
        WaitOutcome::Completed(99)
    );
    assert_handles_done(trickle);

    // 唤醒后继续大批量 pop，验证长任务后的 pop 只记一次。
    let tail = submit_n(&ex, 500, false);
    total_submitted += 500;
    assert_handles_done(tail);
    let report = close_and_settle(&mut ex, CloseMode::Drain);

    let snap = ex.worker_local_obs_snapshot().expect("snapshot");
    println!(
        "[wlocal_obs 300ms-block] kind_counts={:?} claim_empty_total={} closed_pops_total={} completed={}",
        snap.kind_counts,
        snap.closed_claim_empty_total,
        snap.closed_pops_total,
        report.completed_total
    );

    assert!(report.completed_total == total_submitted);
    assert_eq!(report.panicked_total, 0);
    assert_eq!(
        snap.closed_pops_total, total_submitted,
        "300ms 跨窗长任务及其余任务 pop 在全局总账中恰好各计一次"
    );
    assert_eq!(snap.live_pops, 0);
    assert!(
        snap.closed_claim_empty_total > 0,
        "长阻塞期间其它 worker 的空 claim 必须记入对应窗口"
    );
    assert!(
        snap.samples
            .iter()
            .any(|s| s.claim_empty > 0 && !is_exempt(s.kind)),
        "至少一个非豁免窗同时含有真实 claim_empty 计数"
    );
    assert_all_samples_match_truth(&snap, &ctx);
}

fn run_close_flush_case(mode: CloseMode) -> (u64, u64) {
    let ctx = HookCtx::install();
    let clock = ManualClock::new();
    let mut ex = base_builder(4, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build");

    let mut total_submitted = 0u64;
    // 关闭前确定性跑出两扇正常窗口（每段推进 55ms < 100ms，无 Coalesced）。
    for step in 0..2 {
        let h = submit_n(&ex, 600, false);
        total_submitted += 600;
        assert_handles_done(h);
        clock.advance_ms(55);
        let trig = submit_n(&ex, 5, false);
        total_submitted += 5;
        assert_handles_done(trig);
        if step == 0 {
            clock.advance_ms(0);
        }
    }
    let pre = ex.worker_local_obs_snapshot().expect("pre snapshot");
    assert!(
        pre.windows_closed >= 1,
        "关闭前须至少闭合一扇正常窗：{pre:#?}"
    );
    let pre_closed = pre.windows_closed as usize;
    assert!(pre_closed < 60, "样本须全部留在 64 槽环形内");
    assert!(pre.samples[..pre_closed].iter().any(|s| !is_exempt(s.kind)));
    for s in &pre.samples {
        assert_ne!(
            s.kind,
            WorkerObsWindowKind::CloseFlush,
            "关闭前闭合的窗口不得标 CloseFlush"
        );
    }

    // 关闭后不推进 ManualClock：pre.live_epoch 在开新窗前不会自然到期，任何新闭窗必发生在 close_core 之后。
    let cancel_batch = submit_slow_n(&ex, 400, true);
    total_submitted += 400;
    assert!(ex.close(mode));
    let report = close_and_settle(&mut ex, CloseMode::Drain);
    drop(cancel_batch);

    let snap = ex.worker_local_obs_snapshot().expect("post snapshot");
    let kind_counts = snap.kind_counts;
    assert!(kind_counts[5] >= 1, "关闭收尾窗必须归 CloseFlush");
    assert_eq!(
        kind_counts[5],
        snap.windows_closed - pre.windows_closed,
        "关闭开始后闭合的所有窗口必须全部归 CloseFlush，关闭前窗口保持原类别"
    );
    assert_eq!(
        &snap.samples[..pre_closed],
        &pre.samples[..pre_closed],
        "关闭前已闭合样本逐字节保持不变"
    );
    assert!(
        snap.samples[pre_closed..]
            .iter()
            .all(|s| s.kind == WorkerObsWindowKind::CloseFlush)
    );

    // 总账守恒：Drain 时全量 pop；Cancel 时被取消未开始的任务不 pop，恰等于 cancelled_before_start_total。
    assert_eq!(
        snap.closed_pops_total + report.cancelled_before_start_total,
        total_submitted,
        "mode={mode:?} 总 pop + 关闭前取消数 必须精确等于提交接受总数"
    );
    assert_eq!(
        snap.closed_pops_total,
        report.completed_total + report.panicked_total
    );
    assert_eq!(snap.live_pops, 0);

    assert_all_samples_match_truth(&snap, &ctx);
    #[cfg(feature = "wlocal-obs-test-hooks")]
    {
        let t = ctx.snapshot();
        assert_eq!(snap.closed_pops_total, t.total_pops);
        assert_eq!(snap.closed_claim_empty_total, t.total_empty);
    }

    println!(
        "[wlocal_obs close {mode:?}] pre_closed={pre_closed} kind_counts={kind_counts:?} total_submitted={total_submitted} closed_pops={} cancelled_before_start={}",
        snap.closed_pops_total, report.cancelled_before_start_total
    );
    (snap.closed_pops_total, report.cancelled_before_start_total)
}

#[test]
fn wlocal_obs_close_drain_and_close_cancel_all_post_close_closeflush() {
    let _serial = serial_lock();
    let (_drain_pops, drain_cancelled) = run_close_flush_case(CloseMode::Drain);
    assert_eq!(drain_cancelled, 0, "Drain 不取消任何任务");
    let (cancel_pops, cancel_cancelled) = run_close_flush_case(CloseMode::Cancel);
    assert!(
        cancel_cancelled > 0,
        "Cancel 应真实取消一批未开始任务：pops={cancel_pops} cancelled={cancel_cancelled}"
    );
}

#[test]
fn wlocal_obs_worker_task_panic_stale_windows_and_exact_total() {
    let _serial = serial_lock();
    let ctx = HookCtx::install();

    let clock = ManualClock::new();
    let mut ex = base_builder(3, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build");
    let mut total_submitted = 0u64;

    // 前导正常段：闭一扇非 Stale 窗。
    let pre = submit_n(&ex, 1000, false);
    total_submitted += 1000;
    clock.advance_ms(60);
    let pre2 = submit_n(&ex, 100, false);
    total_submitted += 100;
    assert_handles_done(pre);
    assert_handles_done(pre2);

    // 触发一次用户任务 panic（被产品 catch_unwind 截停 → TaskOutcome::Panicked）。
    let cid = ex.class_id(0).expect("class 0");
    let p_handle = ex
        .submit(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid,
                cancellable: false,
            },
            handle: 0u64,
            job: |_, _: u64| -> TaskExit<u64> {
                panic!("intentional worker-local obs panic test");
            },
        })
        .expect("submit panic task");
    total_submitted += 1;
    assert_eq!(
        p_handle.wait_timeout(Duration::from_secs(2)),
        WaitOutcome::Panicked
    );
    // 效果可见与 WorkerExitGuard 后续簿记非原子：有界等待 worker 锁内标记 abnormal_exit 落账。
    thread::sleep(Duration::from_millis(20));

    // panic 当前覆盖 epoch + 后续至少 2 个 epoch（均手动闭于 close 之前）。
    for _ in 0..3 {
        clock.advance_ms(55);
        let more = submit_n(&ex, 200, false);
        total_submitted += 200;
        assert_handles_done(more);
    }
    let before_close = ex.worker_local_obs_snapshot().expect("snapshot");
    let report = close_and_settle(&mut ex, CloseMode::Drain);

    let snap = ex.worker_local_obs_snapshot().expect("snapshot");
    println!(
        "[wlocal_obs panic] kind_counts={:?} closed_pops_total={} submitted={total_submitted} completed={} panicked={}",
        snap.kind_counts, snap.closed_pops_total, report.completed_total, report.panicked_total
    );

    assert_eq!(report.panicked_total, 1, "恰好 1 个任务 panic");
    assert_eq!(
        report.completed_total + report.panicked_total,
        total_submitted,
        "每个已 pop 任务终态恰好一次"
    );
    assert!(
        count_kind(&snap, WorkerObsWindowKind::Stale) >= 3,
        "panic 本窗及后续窗必须标 Stale：kind_counts={:?} before_close_samples={:#?}",
        snap.kind_counts,
        before_close.samples
    );
    let first_stale = snap
        .samples
        .iter()
        .position(|s| s.kind == WorkerObsWindowKind::Stale)
        .expect("存在 Stale 窗");
    assert!(
        snap.samples[..first_stale]
            .iter()
            .all(|s| s.kind != WorkerObsWindowKind::Stale),
        "panic 之前窗口不得标 Stale"
    );
    assert!(
        snap.samples[first_stale..]
            .iter()
            .take_while(|s| s.kind != WorkerObsWindowKind::CloseFlush)
            .all(|s| s.kind == WorkerObsWindowKind::Stale),
        "自首个 Stale 起、CloseFlush 之前所有窗口必须持续 Stale"
    );
    assert_eq!(
        snap.closed_pops_total, total_submitted,
        "异常 worker 本 epoch 已累加 pop 保留不清零，全局总账精确等于提交成功数且无二次计入"
    );
    assert_eq!(snap.live_pops, 0);
    assert_all_samples_match_truth(&snap, &ctx);

    #[cfg(feature = "wlocal-obs-test-hooks")]
    {
        let t = ctx.snapshot();
        assert_eq!(snap.closed_pops_total, t.total_pops);
        assert_eq!(t.total_pops, total_submitted);
    }
}
