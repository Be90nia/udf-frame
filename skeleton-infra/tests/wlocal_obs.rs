#![cfg(feature = "wlocal-obs")]

//! worker-local 观测 PoC 公开 API 集成测试（真实 OS worker + 公开快照/summary 接口）。
//!
//! - 本文件内测试全部经进程级 `TEST_SERIAL` 串行执行，杜绝并发测试任务互相拖慢窗口
//!   或污染进程级测试钩子；每处外部等待均带超时（禁无限等）。
//! - `wlocal-obs-test-hooks` 开启时，测试钩子只接收线性化事件 `(is_pop, close_checked, now)`，
//!   绝不接收产品 `epoch`：测试侧用预注册窗口规则独立重放事件流推导闭窗序列与逐窗
//!   `pops`/`claim_empty` 真值，与产品闭窗样本按顺序逐窗 100% 精确对账。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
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
const EV_CLOSE_CHECK: u8 = 0;
#[cfg(feature = "wlocal-obs-test-hooks")]
const EV_POP: u8 = 1;
#[cfg(feature = "wlocal-obs-test-hooks")]
const EV_CLAIM_EMPTY: u8 = 2;

struct HookCtx {
    #[cfg(feature = "wlocal-obs-test-hooks")]
    events: Arc<Mutex<Vec<(u8, Instant)>>>,
}

impl HookCtx {
    fn install() -> Self {
        #[cfg(feature = "wlocal-obs-test-hooks")]
        {
            let events = Arc::new(Mutex::new(Vec::new()));
            let sink = Arc::clone(&events);
            Executor::set_worker_local_obs_test_hook(Some(Arc::new(move |kind, now| {
                sink.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((kind, now));
            })));
            Self { events }
        }
        #[cfg(not(feature = "wlocal-obs-test-hooks"))]
        {
            Self {}
        }
    }

    #[cfg(feature = "wlocal-obs-test-hooks")]
    fn events_snapshot(&self) -> Vec<(u8, Instant)> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

impl Drop for HookCtx {
    fn drop(&mut self) {
        #[cfg(feature = "wlocal-obs-test-hooks")]
        Executor::set_worker_local_obs_test_hook(None);
    }
}

#[cfg(feature = "wlocal-obs-test-hooks")]
#[derive(Debug)]
struct ModelWin {
    pops: u64,
    claim_empty: u64,
}

/// 独立按预注册 §2.1/§2.2 规则重放线性化事件流：CloseCheck 时刻决定到期闭窗（与产品
/// 共享同一闭窗检查时刻锚点，保证 due_at 精确同步），随后事件严格计入当前模型窗；
/// Pop 到达若未先经 CloseCheck 闭窗而自身时刻已越界，仍按「先闭后计」归入新窗（抓顺序变异）。
/// 从不读取产品 epoch。
#[cfg(feature = "wlocal-obs-test-hooks")]
fn run_independent_model(
    events: &[(u8, Instant)],
    window_ns: Duration,
    build_t0: Instant,
) -> Vec<ModelWin> {
    let mut closed = Vec::new();
    let mut due_at = build_t0 + window_ns;
    let mut cur_pops = 0u64;
    let mut cur_empty = 0u64;
    for &(kind, now) in events {
        if matches!(kind, EV_CLOSE_CHECK | EV_POP) && now >= due_at {
            closed.push(ModelWin {
                pops: cur_pops,
                claim_empty: cur_empty,
            });
            due_at = now + window_ns;
            cur_pops = 0;
            cur_empty = 0;
        }
        match kind {
            EV_POP => cur_pops += 1,
            EV_CLAIM_EMPTY => cur_empty += 1,
            _ => {}
        }
    }
    closed
}

/// 在 `close()` 之前调用（快照内仅自然闭窗、无 CloseFlush 强制收尾窗）：
/// 逐窗核对 epoch 顺序与 `pops`/`claim_empty` 精确相等，并核对环形未覆盖。
fn assert_model_match_natural(
    snap: &WorkerLocalObsSnapshot,
    ctx: &HookCtx,
    window_ns: Duration,
    build_t0: Instant,
) {
    assert_eq!(
        snap.kind_counts.iter().sum::<u64>(),
        snap.windows_closed,
        "六类计数之和必须等于累计闭窗总数"
    );
    assert_eq!(
        snap.samples.len() as u64,
        snap.windows_closed,
        "自然闭窗样本数必须等于闭窗总数（环形零覆盖）"
    );
    #[cfg(feature = "wlocal-obs-test-hooks")]
    {
        let model = run_independent_model(&ctx.events_snapshot(), window_ns, build_t0);
        assert_eq!(
            snap.windows_closed,
            model.len() as u64,
            "独立模型推导的自然闭窗数与产品不一致"
        );
        for (i, (s, m)) in snap.samples.iter().zip(model.iter()).enumerate() {
            assert_eq!(s.epoch, i as u64 + 1, "闭窗 epoch 必须从 1 连续递增");
            assert_eq!(
                (s.pops, s.claim_empty),
                (m.pops, m.claim_empty),
                "window index={i} 计数与独立事件流模型真值不符（非回声，零容忍）\nproduct={:?}\nmodel={:?}",
                snap.samples
                    .iter()
                    .map(|w| (w.pops, w.claim_empty))
                    .collect::<Vec<_>>(),
                model
                    .iter()
                    .map(|w| (w.pops, w.claim_empty))
                    .collect::<Vec<_>>()
            );
        }
    }
    #[cfg(not(feature = "wlocal-obs-test-hooks"))]
    {
        let _ = (ctx, window_ns, build_t0);
    }
}

#[cfg(feature = "wlocal-obs-test-hooks")]
fn assert_total_event_counts(snap: &WorkerLocalObsSnapshot, ctx: &HookCtx) {
    let ev = ctx.events_snapshot();
    let pops = ev.iter().filter(|e| e.0 == EV_POP).count() as u64;
    let empty = ev.iter().filter(|e| e.0 == EV_CLAIM_EMPTY).count() as u64;
    assert_eq!(
        snap.closed_pops_total, pops,
        "全部闭窗归档 pop 总数必须等于独立钩子记录的 pop 事件总数"
    );
    assert_eq!(snap.closed_claim_empty_total, empty);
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

    fn now_ms(&self) -> u64 {
        self.inner.nanos.load(Ordering::SeqCst) / 1_000_000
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

fn submit_n(ex: &Executor, n: usize, cancellable: bool) -> Vec<TaskHandle<u64>> {
    (0..n)
        .map(|i| submit_short(ex, (i % 4) as u32, cancellable))
        .collect()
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
    snap.samples.iter().filter(|s| s.kind == kind).count() as u64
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
    let t0 = clock.now();
    let mut ex = base_builder(2, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build obs");
    assert_eq!(ex.worker_local_obs_debug_summary(), (0, 0.0, 0, [0; 6]));

    let ctx = HookCtx::install();
    let handles = submit_n(&ex, 200, false);
    clock.advance_ms(60);
    let trigger = submit_n(&ex, 10, false);
    assert_handles_done(handles);
    assert_handles_done(trigger);
    let pre_close = ex.worker_local_obs_snapshot().expect("pre snapshot");
    assert_model_match_natural(&pre_close, &ctx, Duration::from_millis(50), t0);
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
    let non_exempt = snap.samples.iter().filter(|s| !is_exempt(s.kind)).count();
    let saturated = count_kind(&snap, WorkerObsWindowKind::BacklogSaturated);
    let ratio = saturated as f64 / non_exempt.max(1) as f64;
    println!(
        "[wlocal_obs saturation] windows_closed={} kind_counts={:?} non_exempt={} saturated={saturated} ratio={ratio:.4} closed_pops_total={}",
        snap.windows_closed, snap.kind_counts, non_exempt, snap.closed_pops_total
    );

    assert!(non_exempt >= 4, "必须积累至少 4 个非豁免窗");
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
    let _ = &ctx;
    #[cfg(feature = "wlocal-obs-test-hooks")]
    assert_total_event_counts(&snap, &ctx);
}

#[test]
fn wlocal_obs_pulse_supply_limited_recall_and_false_rate_gates() {
    let _serial = serial_lock();
    let ctx = HookCtx::install();

    // 5 个确定活跃窗（每窗 ≥800 pop → 期望 BacklogSaturated）+ 5 个确定停顿窗（期望 SupplyLimited），
    // 预关闭自然窗恰好 10 扇（<64 环形零覆盖）。
    const ACTIVE_N: usize = 5;
    const STALL_N: usize = 5;
    let clock = ManualClock::new();
    let t0 = clock.now();
    let mut ex = base_builder(4, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build");
    let mut total_submitted = 0u64;

    for _ in 0..ACTIVE_N {
        clock.advance_ms(10); // 远离 due（窗刚在上轮触发点开启，due = +50ms）
        let batch = submit_n(&ex, 800, false);
        total_submitted += 800;
        assert_handles_done(batch);
        clock.advance_ms(50); // 累计 +60ms：跨过 50ms due，且 elapsed 60ms < 100ms
        let trig = submit_n(&ex, 10, false);
        total_submitted += 10;
        assert_handles_done(trig);
    }
    let stall_boundary_ms = clock.now_ms();
    for _ in 0..STALL_N {
        clock.advance_ms(10);
        let probe = submit_n(&ex, 1, false);
        total_submitted += 1;
        assert_handles_done(probe);
        thread::sleep(Duration::from_millis(10)); // 空闲 worker 在窗内做真实空 claim
        clock.advance_ms(50); // 跨过 due 且 <100ms
        let trig = submit_n(&ex, 2, false);
        total_submitted += 2;
        assert_handles_done(trig);
    }

    let pre = ex.worker_local_obs_snapshot().expect("pre snapshot");
    assert_eq!(
        pre.windows_closed as usize,
        ACTIVE_N + STALL_N,
        "预关闭须恰好 10 个自然窗"
    );
    assert_eq!(pre.samples.len(), ACTIVE_N + STALL_N, "预关闭样本零覆盖");
    assert_model_match_natural(&pre, &ctx, Duration::from_millis(50), t0);

    // 相位标注来自测试已知的时刻表切片（前 5 扇闭于活跃相位、后 5 扇闭于停顿相位），
    // 绝不根据 kind 分类结果反推相位；并核对每扇窗时长均 <2×window_ns（无 Coalesced 混入）。
    assert_eq!(stall_boundary_ms % 10, 0);
    let active_samples = &pre.samples[..ACTIVE_N];
    let stall_samples = &pre.samples[ACTIVE_N..ACTIVE_N + STALL_N];
    for (i, s) in active_samples.iter().enumerate() {
        assert_eq!(s.epoch, i as u64 + 1);
        assert!(s.elapsed_ns < 100_000_000);
    }
    for (i, s) in stall_samples.iter().enumerate() {
        assert_eq!(s.epoch, (ACTIVE_N + i + 1) as u64);
        assert!(s.elapsed_ns < 100_000_000);
    }

    let stall_sl = stall_samples
        .iter()
        .filter(|s| s.kind == WorkerObsWindowKind::SupplyLimited)
        .count();
    let active_sl = active_samples
        .iter()
        .filter(|s| s.kind == WorkerObsWindowKind::SupplyLimited)
        .count();
    let stall_recall = stall_sl as f64 / stall_samples.len() as f64;
    let active_false_rate = active_sl as f64 / active_samples.len() as f64;
    println!(
        "[wlocal_obs pulse gate] stall SupplyLimited recall = {stall_sl}/{} = {stall_recall:.4} (>0.90); active false SupplyLimited rate = {active_sl}/{} = {active_false_rate:.4} (<0.05); pre kind_counts={:?}",
        stall_samples.len(),
        active_samples.len(),
        pre.kind_counts
    );
    assert!(
        stall_recall > 0.90,
        "停顿相位 SupplyLimited 召回率须 >0.90：{stall_sl}/{}；samples={:#?}",
        stall_samples.len(),
        stall_samples
    );
    assert!(
        active_false_rate < 0.05,
        "非停顿活跃相位误标 SupplyLimited 率须 <0.05：{active_sl}/{}；samples={:#?}",
        active_samples.len(),
        active_samples
    );

    close_and_settle(&mut ex, CloseMode::Drain);
    let snap = ex.worker_local_obs_snapshot().expect("snapshot");
    assert!(
        snap.windows_closed <= 64,
        "总闭窗数不超过环形容量，不丢样本"
    );
    assert_eq!(snap.samples.len() as u64, snap.windows_closed);
    assert_eq!(
        snap.closed_pops_total + snap.live_pops,
        total_submitted,
        "脉冲全程总计账不丢不重"
    );
    assert_eq!(snap.closed_pops_total, total_submitted);
    #[cfg(feature = "wlocal-obs-test-hooks")]
    assert_total_event_counts(&snap, &ctx);
}

#[test]
fn wlocal_obs_coalesced_window_class_and_explicit_counts() {
    let _serial = serial_lock();
    let ctx = HookCtx::install();
    let clock = ManualClock::new();
    let t0 = clock.now();
    let mut ex = base_builder(2, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build");

    clock.advance_ms(120); // >= 2×50ms
    let h = submit_n(&ex, 1, false);
    assert_handles_done(h);
    let pre = ex.worker_local_obs_snapshot().expect("pre snapshot");
    assert_model_match_natural(&pre, &ctx, Duration::from_millis(50), t0);
    close_and_settle(&mut ex, CloseMode::Drain);

    let snap = ex.worker_local_obs_snapshot().expect("snapshot");
    let counts: [u64; 6] = KIND_ORDER.map(|k| count_kind(&snap, k));
    println!(
        "[wlocal_obs coalesced] kind_counts[BacklogSaturated,SupplyLimited,Insufficient,Stale,Coalesced,CloseFlush]={counts:?}"
    );
    assert_eq!(snap.samples[0].kind, WorkerObsWindowKind::Coalesced);
    assert_eq!(snap.kind_counts[4], 1);
}

#[test]
fn wlocal_obs_long_blocking_task_300ms_claim_empty_and_no_recount() {
    let _serial = serial_lock();
    let ctx = HookCtx::install();

    let clock = ManualClock::new();
    let t0 = clock.now();
    let mut ex = base_builder(3, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build");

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

    let tail = submit_n(&ex, 500, false);
    total_submitted += 500;
    assert_handles_done(tail);
    let pre_close = ex.worker_local_obs_snapshot().expect("pre snapshot");
    assert_model_match_natural(&pre_close, &ctx, Duration::from_millis(50), t0);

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
    assert_eq!(snap.closed_pops_total, total_submitted);
    assert_eq!(snap.live_pops, 0);
    assert!(snap.closed_claim_empty_total > 0);
    assert!(
        snap.samples
            .iter()
            .any(|s| s.claim_empty > 0 && !is_exempt(s.kind))
    );
    #[cfg(feature = "wlocal-obs-test-hooks")]
    assert_total_event_counts(&snap, &ctx);
}

fn run_close_flush_case(mode: CloseMode) -> (u64, u64) {
    let ctx = HookCtx::install();
    let clock = ManualClock::new();
    let t0 = clock.now();
    let mut ex = base_builder(4, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build");

    let mut total_submitted = 0u64;
    for _ in 0..2 {
        let h = submit_n(&ex, 600, false);
        total_submitted += 600;
        assert_handles_done(h);
        clock.advance_ms(55);
        let trig = submit_n(&ex, 5, false);
        total_submitted += 5;
        assert_handles_done(trig);
    }
    let pre = ex.worker_local_obs_snapshot().expect("pre snapshot");
    assert!(pre.windows_closed >= 1);
    let pre_closed = pre.windows_closed as usize;
    assert!(pre_closed < 60);
    assert_model_match_natural(&pre, &ctx, Duration::from_millis(50), t0);
    for s in &pre.samples {
        assert_ne!(s.kind, WorkerObsWindowKind::CloseFlush);
    }

    let cancel_batch = submit_slow_n(&ex, 400, true);
    total_submitted += 400;
    assert!(ex.close(mode));
    let report = close_and_settle(&mut ex, CloseMode::Drain);
    drop(cancel_batch);

    let snap = ex.worker_local_obs_snapshot().expect("post snapshot");
    let kind_counts = snap.kind_counts;
    assert!(kind_counts[5] >= 1);
    assert_eq!(kind_counts[5], snap.windows_closed - pre.windows_closed);
    assert_eq!(&snap.samples[..pre_closed], &pre.samples[..pre_closed]);
    assert!(
        snap.samples[pre_closed..]
            .iter()
            .all(|s| s.kind == WorkerObsWindowKind::CloseFlush)
    );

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
    #[cfg(feature = "wlocal-obs-test-hooks")]
    assert_total_event_counts(&snap, &ctx);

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
fn wlocal_obs_task_panic_stales_only_panic_epoch_and_recovers_next_windows() {
    let _serial = serial_lock();
    let ctx = HookCtx::install();

    let clock = ManualClock::new();
    let t0 = clock.now();
    let mut ex = base_builder(3, Duration::from_millis(50))
        .with_clock(clock.clone())
        .build()
        .expect("build");
    let mut total_submitted = 0u64;

    // C-1② 场景：慢任务在 epoch 1 被 pop 后阻塞，epoch 1 先干净闭合；随后慢任务在 epoch 2 才 panic。
    let (tx, rx) = mpsc::channel::<()>();
    let cid = ex.class_id(0).expect("class 0");
    let slow_panic: TaskHandle<u64> = ex
        .submit(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid,
                cancellable: false,
            },
            handle: 0u64,
            job: move |_, _: u64| {
                let _ = rx.recv_timeout(Duration::from_secs(5));
                panic!("delayed worker-local obs panic test");
            },
        })
        .expect("submit slow panic task");
    total_submitted += 1;
    thread::sleep(Duration::from_millis(20)); // 确保慢任务已在 epoch 1 被 pop 并进入阻塞

    // epoch 1 正常负载（慢任务阻塞不占满其余 2 个 worker）：推进 60ms 触发 epoch 1 干净闭合。
    let ep1_batch = submit_n(&ex, 400, false);
    total_submitted += 400;
    clock.advance_ms(60);
    let ep1_trig = submit_n(&ex, 50, false);
    total_submitted += 50;
    assert_handles_done(ep1_batch);
    assert_handles_done(ep1_trig);

    // 在 epoch 2 内放行慢任务使其 panic（此时 ManualClock 冻结在当前窗口起点，远低于 due，不触发闭窗）。
    tx.send(()).expect("release slow task");
    assert_eq!(
        slow_panic.wait_timeout(Duration::from_secs(2)),
        WaitOutcome::Panicked
    );
    thread::sleep(Duration::from_millis(20)); // 有界等待 worker 锁内写 task_abnormal_epoch

    // epoch 2 后续正常任务 + 之后连续两扇全新正常窗（epoch 3、4）。
    let mut after_handles = Vec::new();
    after_handles.extend(submit_n(&ex, 200, false));
    total_submitted += 200;
    assert_handles_done(after_handles);

    for _ in 0..3 {
        clock.advance_ms(60);
        let more = submit_n(&ex, 300, false);
        total_submitted += 300;
        assert_handles_done(more);
    }
    let pre_close = ex.worker_local_obs_snapshot().expect("pre snapshot");
    assert_eq!(
        pre_close.windows_closed, 4,
        "预关闭应恰好自然闭合 epoch 1..=4"
    );
    assert_model_match_natural(&pre_close, &ctx, Duration::from_millis(50), t0);

    let report = close_and_settle(&mut ex, CloseMode::Drain);
    let snap = ex.worker_local_obs_snapshot().expect("snapshot");
    println!(
        "[wlocal_obs task-panic] pre kinds={:?} post kind_counts={:?} closed_pops_total={} submitted={total_submitted} completed={} panicked={}",
        pre_close.samples.iter().map(|s| s.kind).collect::<Vec<_>>(),
        snap.kind_counts,
        snap.closed_pops_total,
        report.completed_total,
        report.panicked_total
    );

    // ① epoch 1 干净闭合、慢任务尚未 panic → epoch 1 绝不标 Stale；
    // ② panic 发生在 epoch 2 → 仅 epoch 2 标 Stale；
    // ③ 后续 epoch 3、4 恢复正常分类（BacklogSaturated 非豁免窗）且计数精确（上面已逐窗核对）。
    assert_eq!(
        pre_close.samples[0].kind,
        WorkerObsWindowKind::BacklogSaturated,
        "epoch 1 在 panic 前干净闭合，必须正常入分母：{pre_close:#?}"
    );
    assert_eq!(
        pre_close.samples[1].kind,
        WorkerObsWindowKind::Stale,
        "覆盖任务 panic 线性化点的 epoch 2 必须标 Stale：{pre_close:#?}"
    );
    assert_eq!(
        pre_close.samples[2].kind,
        WorkerObsWindowKind::BacklogSaturated
    );
    assert_eq!(
        pre_close.samples[3].kind,
        WorkerObsWindowKind::BacklogSaturated
    );
    assert_eq!(
        pre_close
            .samples
            .iter()
            .filter(|s| s.kind == WorkerObsWindowKind::Stale)
            .count(),
        1,
        "仅 panic 所在窗口 Stale，不传染后续窗"
    );

    assert_eq!(report.panicked_total, 1);
    assert_eq!(
        report.completed_total + report.panicked_total,
        total_submitted
    );
    assert_eq!(snap.closed_pops_total, total_submitted);
    assert_eq!(snap.live_pops, 0);
    #[cfg(feature = "wlocal-obs-test-hooks")]
    assert_total_event_counts(&snap, &ctx);
}
