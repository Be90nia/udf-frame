//! 独立 Worker-Local 观测 PoC（feature `wlocal-obs`，opt-in，默认关闭）。
//!
//! 设计唯一权威：`reports/2026-12-28-worker-local-poc-design-and-prereg.md`。
//! - 每 worker 独占一条 64B 缓存行槽（`WorkerObsSlot`），全部写入发生在原已持有
//!   `sched_mu` 的线性化点内，零新增锁、零 `Atomic*`、零热路径堆分配；
//! - 惰性 epoch rollover：闭窗只扫描聚合，从不清别人的槽；各 worker 下次写本槽发现
//!   `slot.epoch != obs.epoch` 时才把自己的 `pops`/`claim_empty` 归零并更新 epoch；
//! - 自然闭窗检查点：复用 `pop_bucket_and_account_locked` 已有的 `clock.now()`，
//!   外加 `worker_main` 每 64 次 claim 一次 `clock.now()`；绝不定时唤醒睡眠 worker；
//! - 正式性能构建不含任何测试回调/ground-truth 采集（测试钩子单独 gated 于
//!   `wlocal-obs-test-hooks`）。

#[cfg(feature = "wlocal-obs-test-hooks")]
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// 预分配固定环形容量（窗），原地覆写零分配。
pub(crate) const RING_CAP: usize = 64;
/// 最小有效 pop 样本量（预注册冻结值 64）。
pub(crate) const MIN_POPS: u64 = 64;
/// 每 worker 局部 claim 检查摊销间隔（预注册冻结值 64）。
pub(crate) const CLAIM_CHECK_INTERVAL: u32 = 64;

const KIND_SLOTS: usize = 6;

#[cfg(feature = "wlocal-obs-test-hooks")]
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn duration_ns(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

/// 窗口样本分类（`kind_counts` 与 `[u64; 6]` 索引顺序严格固定）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerObsWindowKind {
    /// 高积压可分类有效窗（`agg_pops >= 64` 且无豁免）。
    BacklogSaturated,
    /// 低 pop 但 worker 观察到空桶或期末队列排空（供给受限）。
    SupplyLimited,
    /// 低 pop 且无空桶证据、期末队列非空（无法从 pop 判断供给）。
    Insufficient,
    /// 存在 `abnormal_exit != 0` 槽（排除出正式分类分母，计数仍入总账）。
    Stale,
    /// 迟到合并窗（真实 `elapsed >= 2 * window_ns`，中性排除）。
    Coalesced,
    /// 窗口横跨或晚于关闭开始时刻（排除出正式分类分母）。
    CloseFlush,
}

impl WorkerObsWindowKind {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::BacklogSaturated => 0,
            Self::SupplyLimited => 1,
            Self::Insufficient => 2,
            Self::Stale => 3,
            Self::Coalesced => 4,
            Self::CloseFlush => 5,
        }
    }
}

/// 单窗聚合样本（固定尺寸 POD，闭窗原地写入预分配环形）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkerObsWindowSample {
    /// 被闭合窗口的全局 epoch（从 1 开始递增）。
    pub epoch: u64,
    /// 样本分类。
    pub kind: WorkerObsWindowKind,
    /// 本窗成功 pop 总数。
    pub pops: u64,
    /// 本窗持锁进入 claim 前观察到 `tier_mask == 0` 的次数。
    pub claim_empty: u64,
    /// 开窗时全局 `pending_total`。
    pub backlog_start: u64,
    /// 闭窗时全局 `pending_total`。
    pub backlog_end: u64,
    /// 本窗真实经过时长（ns）。
    pub elapsed_ns: u64,
    /// 本次 O(N_workers) 槽扫描自身耗时（ns，仅诊断不参与分类）。
    pub scan_ns: u64,
}

impl WorkerObsWindowSample {
    const EMPTY: Self = Self {
        epoch: 0,
        kind: WorkerObsWindowKind::BacklogSaturated,
        pops: 0,
        claim_empty: 0,
        backlog_start: 0,
        backlog_end: 0,
        elapsed_ns: 0,
        scan_ns: 0,
    };
}

/// `Executor::worker_local_obs_snapshot` 只读快照：含累计守恒账与环形内最新样本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerLocalObsSnapshot {
    /// 累计已闭合窗口总数（含已被环形覆盖的旧窗）。
    pub windows_closed: u64,
    /// 累计各分类窗口数，顺序 `[BacklogSaturated, SupplyLimited, Insufficient, Stale, Coalesced, CloseFlush]`。
    pub kind_counts: [u64; 6],
    /// 全部已闭合窗口的 `pops` 累加总和（不随环形覆盖丢失，供总计账守恒核对）。
    pub closed_pops_total: u64,
    /// 全部已闭合窗口的 `claim_empty` 累加总和。
    pub closed_claim_empty_total: u64,
    /// 当前未闭合窗口的 epoch。
    pub live_epoch: u64,
    /// 当前未闭合 epoch 内各槽已累加但尚未归档的 `pops` 之和。
    pub live_pops: u64,
    /// 当前未闭合 epoch 内各槽已累加但尚未归档的 `claim_empty` 之和。
    pub live_claim_empty: u64,
    /// 环形内仍存活的最近样本（按 epoch 从老到新，最多 `RING_CAP` 条）。
    pub samples: Vec<WorkerObsWindowSample>,
}

/// 每 worker 独占的缓存行对齐计数槽（`sizeof == 64`）。
#[repr(C, align(64))]
pub(crate) struct WorkerObsSlot {
    /// 该槽当前计数所属的全局窗口 epoch（初始 0 = 尚未参与任何 epoch）。
    pub epoch: u64,
    /// 本 epoch 内成功 pop 数。
    pub pops: u64,
    /// 本 epoch 内全局 Ready 桶为空的 claim 次数。
    pub claim_empty: u64,
    /// 0=正常/运行中；1=worker 线程异常退出锁存（WorkerExitGuard 写，当前及后续窗口标 Stale）。
    pub abnormal_exit: u8,
    /// 当前 worker 生命代数（build 固定绑定为 1，防复用覆盖预留）。
    pub incarnation: u64,
    /// 用户任务 panic 发生的 epoch（仅 `task_abnormal_epoch == old_epoch` 的窗标 Stale，非持久传染）。
    pub task_abnormal_epoch: u64,
}

impl WorkerObsSlot {
    fn new() -> Self {
        Self {
            epoch: 0,
            pops: 0,
            claim_empty: 0,
            abnormal_exit: 0,
            incarnation: 1,
            task_abnormal_epoch: 0,
        }
    }
}

/// 在 `sched_mu` 下访问的 worker-local 观测状态（`build` 一次性预分配后热路径零分配）。
pub(crate) struct ObsCore {
    pub window_ns: Duration,
    pub epoch: u64,
    pub epoch_start: Instant,
    pub epoch_due_at: Instant,
    pub backlog_start: u64,
    pub slots: Vec<WorkerObsSlot>,
    pub ring: Vec<WorkerObsWindowSample>,
    pub ring_head: usize,
    pub windows_closed: u64,
    pub kind_counts: [u64; KIND_SLOTS],
    pub closed_pops_total: u64,
    pub closed_claim_empty_total: u64,
    pub total_scan_ns: u128,
    pub max_scan_ns: u64,
}

pub(crate) fn classify_window(
    close_open: bool,
    any_abnormal: bool,
    elapsed: Duration,
    window_ns: Duration,
    agg_pops: u64,
    agg_claim_empty: u64,
    backlog_end: u64,
) -> WorkerObsWindowKind {
    // 优先级严格按预注册：CloseFlush → Stale → Coalesced → SupplyLimited/Insufficient → BacklogSaturated
    if !close_open {
        WorkerObsWindowKind::CloseFlush
    } else if any_abnormal {
        WorkerObsWindowKind::Stale
    } else if elapsed >= window_ns.saturating_mul(2) {
        WorkerObsWindowKind::Coalesced
    } else if agg_pops < MIN_POPS {
        if agg_claim_empty > 0 || backlog_end == 0 {
            WorkerObsWindowKind::SupplyLimited
        } else {
            WorkerObsWindowKind::Insufficient
        }
    } else {
        WorkerObsWindowKind::BacklogSaturated
    }
}

impl ObsCore {
    pub(crate) fn new(now: Instant, window_ns: Duration, worker_count: usize) -> Self {
        Self {
            window_ns,
            epoch: 1,
            epoch_start: now,
            epoch_due_at: now + window_ns,
            backlog_start: 0,
            slots: (0..worker_count).map(|_| WorkerObsSlot::new()).collect(),
            ring: vec![WorkerObsWindowSample::EMPTY; RING_CAP],
            ring_head: 0,
            windows_closed: 0,
            kind_counts: [0; KIND_SLOTS],
            closed_pops_total: 0,
            closed_claim_empty_total: 0,
            total_scan_ns: 0,
            max_scan_ns: 0,
        }
    }

    pub(crate) fn snapshot(&self) -> WorkerLocalObsSnapshot {
        let n = usize::try_from(self.windows_closed)
            .unwrap_or(usize::MAX)
            .min(RING_CAP);
        let mut samples = Vec::with_capacity(n);
        if n > 0 {
            let start = (self.ring_head + RING_CAP - n) % RING_CAP;
            for i in 0..n {
                samples.push(self.ring[(start + i) % RING_CAP]);
            }
        }
        let mut live_pops = 0u64;
        let mut live_claim_empty = 0u64;
        for slot in &self.slots {
            if slot.epoch == self.epoch {
                live_pops = live_pops.saturating_add(slot.pops);
                live_claim_empty = live_claim_empty.saturating_add(slot.claim_empty);
            }
        }
        WorkerLocalObsSnapshot {
            windows_closed: self.windows_closed,
            kind_counts: self.kind_counts,
            closed_pops_total: self.closed_pops_total,
            closed_claim_empty_total: self.closed_claim_empty_total,
            live_epoch: self.epoch,
            live_pops,
            live_claim_empty,
            samples,
        }
    }

    /// 自然闭窗检查（到期才闭，未到期零扫描零写槽）。
    pub(crate) fn close_due_if_needed_locked(
        &mut self,
        clock: &dyn super::BasinClock,
        now: Instant,
        pending_total: usize,
        close_open: bool,
    ) {
        emit_test_event(TEST_EV_CLOSE_CHECK, now);
        if now >= self.epoch_due_at {
            self.close_epoch_locked(clock, now, pending_total, close_open);
        }
    }

    /// 在单次 `sched_mu` 临界区内聚合当前 epoch 并原地写环形，随后推进到新 epoch。
    pub(crate) fn close_epoch_locked(
        &mut self,
        clock: &dyn super::BasinClock,
        now: Instant,
        pending_total: usize,
        close_open: bool,
    ) {
        let old_epoch = self.epoch;
        let scan_t0 = clock.now();
        let mut agg_pops = 0u64;
        let mut agg_claim_empty = 0u64;
        let mut any_abnormal = false;
        // 闭窗扫描对全部 worker 槽严格只读（不碰槽字段、避免跨 worker 缓存行写脏）。
        for slot in &self.slots {
            if slot.epoch == old_epoch {
                agg_pops = agg_pops.saturating_add(slot.pops);
                agg_claim_empty = agg_claim_empty.saturating_add(slot.claim_empty);
            }
            if slot.abnormal_exit != 0 || slot.task_abnormal_epoch == old_epoch {
                any_abnormal = true;
            }
        }
        let scan_t1 = clock.now();
        let scan_ns = duration_ns(scan_t1.saturating_duration_since(scan_t0));
        let elapsed = now.saturating_duration_since(self.epoch_start);
        let backlog_end = u64::try_from(pending_total).unwrap_or(u64::MAX);

        let kind = classify_window(
            close_open,
            any_abnormal,
            elapsed,
            self.window_ns,
            agg_pops,
            agg_claim_empty,
            backlog_end,
        );

        // 原地覆写预分配环形槽，零堆分配。
        self.ring[self.ring_head] = WorkerObsWindowSample {
            epoch: old_epoch,
            kind,
            pops: agg_pops,
            claim_empty: agg_claim_empty,
            backlog_start: self.backlog_start,
            backlog_end,
            elapsed_ns: duration_ns(elapsed),
            scan_ns,
        };
        self.ring_head = (self.ring_head + 1) % RING_CAP;

        self.windows_closed = self.windows_closed.saturating_add(1);
        self.kind_counts[kind.index()] = self.kind_counts[kind.index()].saturating_add(1);
        self.closed_pops_total = self.closed_pops_total.saturating_add(agg_pops);
        self.closed_claim_empty_total = self
            .closed_claim_empty_total
            .saturating_add(agg_claim_empty);
        self.total_scan_ns += u128::from(scan_ns);
        if scan_ns > self.max_scan_ns {
            self.max_scan_ns = scan_ns;
        }

        self.epoch = old_epoch.saturating_add(1);
        self.epoch_start = now;
        self.epoch_due_at = now + self.window_ns;
        self.backlog_start = backlog_end;
    }
}

/// 热路径 pop 计数（已持 `sched_mu`；调用方已先做完到期闭窗检查，`now` 为本次 pop 读到的时刻）。
#[inline]
pub(crate) fn on_pop_locked(obs: &mut ObsCore, w: usize, now: Instant) {
    let epoch = obs.epoch;
    let slot = &mut obs.slots[w];
    if slot.epoch != epoch {
        slot.epoch = epoch;
        slot.pops = 0;
        slot.claim_empty = 0;
    }
    slot.pops = slot.pops.saturating_add(1);
    emit_test_event(TEST_EV_POP, now);
}

/// 热路径空 claim 钩子（已持 `sched_mu` 且已判 `s.tier_mask == 0`；非 test-hooks 面零读钟）。
#[inline]
pub(crate) fn on_claim_empty_locked(obs: &mut ObsCore, clock: &dyn super::BasinClock, w: usize) {
    let epoch = obs.epoch;
    let slot = &mut obs.slots[w];
    if slot.epoch != epoch {
        slot.epoch = epoch;
        slot.pops = 0;
        slot.claim_empty = 0;
    }
    slot.claim_empty = slot.claim_empty.saturating_add(1);
    emit_claim_empty_test_event(clock);
}

/// 测试钩子事件类型（只描述线性化事件类别与时钟时刻，绝不传产品内部 epoch 编号）。
const TEST_EV_CLOSE_CHECK: u8 = 0;
const TEST_EV_POP: u8 = 1;
#[cfg(feature = "wlocal-obs-test-hooks")]
const TEST_EV_CLAIM_EMPTY: u8 = 2;

#[cfg(feature = "wlocal-obs-test-hooks")]
pub(crate) type TestObsEventHook = Arc<dyn Fn(u8, Instant) + Send + Sync>;

#[cfg(feature = "wlocal-obs-test-hooks")]
static TEST_EVENT_HOOK: Mutex<Option<TestObsEventHook>> = Mutex::new(None);

#[cfg(feature = "wlocal-obs-test-hooks")]
pub(crate) fn set_test_event_hook(hook: Option<TestObsEventHook>) {
    *lock(&TEST_EVENT_HOOK) = hook;
}

#[cfg(feature = "wlocal-obs-test-hooks")]
#[inline]
fn emit_test_event(kind: u8, now: Instant) {
    let g = lock(&TEST_EVENT_HOOK);
    if let Some(cb) = g.as_ref() {
        cb(kind, now);
    }
}

#[cfg(not(feature = "wlocal-obs-test-hooks"))]
#[inline(always)]
fn emit_test_event(_kind: u8, _now: Instant) {}

#[cfg(feature = "wlocal-obs-test-hooks")]
#[inline]
fn emit_claim_empty_test_event(clock: &dyn super::BasinClock) {
    emit_test_event(TEST_EV_CLAIM_EMPTY, clock.now());
}

#[cfg(not(feature = "wlocal-obs-test-hooks"))]
#[inline(always)]
fn emit_claim_empty_test_event(_clock: &dyn super::BasinClock) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wlocal_obs_slot_layout_is_64b_aligned_and_strided() {
        use std::mem::{align_of, size_of};
        assert_eq!(size_of::<WorkerObsSlot>(), 64);
        assert_eq!(align_of::<WorkerObsSlot>(), 64);
        let now = Instant::now();
        let core = ObsCore::new(now, Duration::from_millis(50), 64);
        let base = core.slots.as_ptr() as usize;
        assert_eq!(base % 64, 0, "slots 基地址必须 64B 对齐");
        for i in 0..core.slots.len() {
            let addr = &core.slots[i] as *const WorkerObsSlot as usize;
            assert_eq!((addr - base) % 64, 0);
        }
        assert_eq!(
            &core.slots[1] as *const WorkerObsSlot as usize - base,
            64,
            "相邻槽步长恰好 64B，无伪共享"
        );
    }

    #[test]
    fn wlocal_obs_classification_priority_order_is_exact() {
        let win = Duration::from_millis(50);
        let ms = |ms: u64| Duration::from_millis(ms);
        // CloseFlush 优先于一切
        assert_eq!(
            classify_window(false, true, ms(500), win, 0, 0, 10),
            WorkerObsWindowKind::CloseFlush
        );
        // Stale 优先于 Coalesced / SupplyLimited
        assert_eq!(
            classify_window(true, true, ms(500), win, 0, 10, 0),
            WorkerObsWindowKind::Stale
        );
        // Coalesced 优先于低 pop 分类
        assert_eq!(
            classify_window(true, false, ms(100), win, 0, 10, 0),
            WorkerObsWindowKind::Coalesced
        );
        assert_eq!(
            classify_window(true, false, ms(99), win, 64, 0, 10),
            WorkerObsWindowKind::BacklogSaturated
        );
        assert_eq!(
            classify_window(true, false, ms(50), win, 63, 1, 10),
            WorkerObsWindowKind::SupplyLimited
        );
        assert_eq!(
            classify_window(true, false, ms(50), win, 10, 0, 0),
            WorkerObsWindowKind::SupplyLimited
        );
        assert_eq!(
            classify_window(true, false, ms(50), win, 10, 0, 5),
            WorkerObsWindowKind::Insufficient
        );
    }

    #[test]
    fn wlocal_obs_worker_exit_guard_thread_panic_marks_stale() {
        use crate::tiered_basin::{
            CloseMode, ClosePoolPolicy, Executor, JoinObservation, StickyMode, SubmitItem,
            SubmitOptions, TaskExit,
        };
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        // W=2：worker 0 在 catch_unwind 之外经测试钩子真实 unwind 退出，
        // WorkerExitGuard 锁内标 abnormal_exit=1；存活 worker 1 继续闭窗且 close_state 仍 Open。
        let mut ex = Executor::builder(2, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .worker_count(2)
            .with_worker_local_obs(Duration::from_millis(20))
            .build()
            .expect("build");
        let fired = Arc::new(AtomicBool::new(false));
        {
            let mut hooks = super::super::core::lock(&ex.core.test_hooks);
            let f = Arc::clone(&fired);
            hooks.after_claim_before_job = Some(Arc::new(move |_| {
                if !f.swap(true, Ordering::SeqCst) {
                    panic!("simulated worker thread panic outside catch_unwind");
                }
            }));
        }
        let mut handles = Vec::new();
        for i in 0..400u32 {
            let cid = ex.class_id(i % 2).expect("class");
            handles.push(
                ex.submit(SubmitItem {
                    options: SubmitOptions {
                        weight_tier: 0,
                        class_id: cid,
                        cancellable: false,
                    },
                    handle: 0u8,
                    job: |_, h: u8| TaskExit::Completed(h),
                })
                .expect("submit"),
            );
        }
        // 有界等待 WorkerExitGuard 完成（workers_alive 从 2 减到 1）。
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let alive = ex.metrics_snapshot().workers_alive;
            if alive == 1 {
                break;
            }
            assert!(Instant::now() < deadline, "WorkerExitGuard 未在超时内退出");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(fired.load(Ordering::SeqCst));
        // 存活 worker 继续跑 60ms 并有外部小批事件到达（触发自然检查点）使 panic 后闭窗。
        let mut extra_handles = Vec::new();
        for _ in 0..4 {
            for i in 0..50u32 {
                let cid = ex.class_id(i % 2).expect("class");
                extra_handles.push(
                    ex.submit(SubmitItem {
                        options: SubmitOptions {
                            weight_tier: 0,
                            class_id: cid,
                            cancellable: false,
                        },
                        handle: 0u8,
                        job: |_, h: u8| TaskExit::Completed(h),
                    })
                    .expect("submit followup"),
                );
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        let pre_close = ex.worker_local_obs_snapshot().expect("obs snapshot");
        ex.close(CloseMode::Drain);
        assert!(matches!(
            ex.join_timeout(Duration::from_secs(5)),
            JoinObservation::Converged
        ));
        drop(handles);

        assert!(
            pre_close
                .samples
                .iter()
                .any(|s| s.kind == WorkerObsWindowKind::Stale),
            "WorkerExitGuard 异常退出后的非关闭窗必须标 Stale: {pre_close:#?}"
        );
        assert!(
            pre_close.samples.iter().any(|s| s.pops > 0),
            "异常 worker 已 pop 计数保留在样本总账中"
        );
    }

    #[test]
    fn wlocal_obs_lazy_epoch_rollover_and_ring_wrap_conserve_totals() {
        use std::time::Duration;
        struct FixedClock(Instant);
        impl super::super::BasinClock for FixedClock {
            fn now(&self) -> Instant {
                self.0
            }
        }
        let t0 = Instant::now();
        let clock = FixedClock(t0);
        let mut obs = ObsCore::new(t0, Duration::from_millis(50), 2);
        // worker 0 在 epoch 1 pop 3 次、空 claim 2 次；worker 1 不触碰（懒惰保持 epoch=0）
        on_pop_locked(&mut obs, 0, t0);
        on_pop_locked(&mut obs, 0, t0);
        on_pop_locked(&mut obs, 0, t0);
        on_claim_empty_locked(&mut obs, &clock, 0);
        on_claim_empty_locked(&mut obs, &clock, 0);
        let mid = obs.snapshot();
        assert_eq!((mid.live_pops, mid.live_claim_empty), (3, 2));

        let t1 = t0 + Duration::from_millis(50);
        let clock1 = FixedClock(t1);
        // 到期检查发生在本次事件之前：本次 pop 落入新 epoch 2；backlog_end 为扣前 pending
        obs.close_due_if_needed_locked(&clock1, t1, 8, true);
        on_pop_locked(&mut obs, 1, t1);
        let s1 = obs.snapshot();
        assert_eq!(s1.windows_closed, 1);
        assert_eq!(s1.samples[0].epoch, 1);
        assert_eq!((s1.samples[0].pops, s1.samples[0].claim_empty), (3, 2));
        assert_eq!(
            s1.samples[0].backlog_end, 8,
            "闭窗 backlog_end 取扣前 pending_total"
        );
        assert_eq!((s1.live_pops, s1.live_claim_empty), (1, 0));
        assert_eq!(obs.slots[0].pops, 3, "闭窗绝不清别人的槽");

        // 覆盖环形 64 槽后再核对累计守恒账不丢不重
        let mut cur = t1;
        for _ in 0..100 {
            cur += Duration::from_millis(50);
            let c = FixedClock(cur);
            obs.close_due_if_needed_locked(&c, cur, 0, true);
            on_pop_locked(&mut obs, 0, cur);
        }
        let end = obs.snapshot();
        assert_eq!(end.windows_closed, 101);
        assert_eq!(end.samples.len(), RING_CAP);
        assert_eq!(end.samples.last().map(|s| s.epoch), Some(101));
        assert_eq!(
            end.closed_pops_total + end.live_pops,
            4 + 100,
            "closed + live pops 恒等于历史全部 pop 事件"
        );
    }

    #[test]
    fn wlocal_obs_task_abnormal_epoch_stales_only_exact_epoch() {
        struct FixedClock(Instant);
        impl super::super::BasinClock for FixedClock {
            fn now(&self) -> Instant {
                self.0
            }
        }
        let t0 = Instant::now();
        let clock = FixedClock(t0);
        let mut obs = ObsCore::new(t0, Duration::from_millis(50), 2);
        // epoch 1 有任务 pop 后打 task_abnormal_epoch = 1；epoch 2 正常运行不打标。
        on_pop_locked(&mut obs, 0, t0);
        obs.slots[0].task_abnormal_epoch = obs.epoch;
        // 惰性 slot 未滚到 epoch 2（slot.epoch 仍为 1），task_abnormal_epoch 仍须精确匹配 old_epoch。
        let t1 = t0 + Duration::from_millis(60);
        obs.close_due_if_needed_locked(&clock, t1, 5, true);
        assert_eq!(obs.ring[0].kind, WorkerObsWindowKind::Stale);
        assert_eq!(obs.ring[0].pops, 1);

        on_pop_locked(&mut obs, 1, t1);
        on_pop_locked(&mut obs, 1, t1);
        let t2 = t1 + Duration::from_millis(60);
        let clock2 = FixedClock(t2);
        obs.close_due_if_needed_locked(&clock2, t2, 5, true);
        assert_ne!(
            obs.ring[1].kind,
            WorkerObsWindowKind::Stale,
            "task_abnormal_epoch 精确匹配旧窗后，后续正常窗不得被传染 Stale"
        );
        assert_eq!(obs.ring[1].pops, 2);
    }
}
