//! 调度核心：单全局调度锁 `sched_mu`、桶矩阵与派生位图、B0/B1 原子批次提交、
//! 粘滞/浸没认领、worker 主循环、`WorkerExitGuard` 与两阶段关闭。
//!
//! # 锁纪律（契约 §3.5）
//!
//! 任何时刻单线程至多持有一把锁：持 `sched_mu` 时绝不获取 `slot.mu`、绝不析构
//! 任何 `Arc<TaskSlot>`/`Envelope`/闭包/用户 `R`（`Option::take()` 或 `Vec` 先移到
//! 栈局部变量，释放 `sched_mu` 之后再析构）；写读终态只锁 `slot.mu`，释放后再碰调度锁。

use std::any::Any;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
#[cfg(feature = "tokio")]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

#[cfg(feature = "adaptive-policy")]
use super::adaptive::{
    AdaptiveState, DecisionRecord, FallbackReason, NetTrend, WindowInputs, WindowStatus,
    checked_add_window_count, evaluate_window, latch_fallback_from_signals,
};
#[cfg(feature = "adaptive-policy")]
use super::adpb::{AdpQRuntime, AdpQWindowInput, evaluate_q_window};
#[cfg(feature = "tokio")]
use super::task_notify;

use super::auto_tier::{
    LegacyAutoState, class_depth_locked, class_depths_locked, eval_all_fall_and_hygiene_locked,
    eval_class_rise_only_locked,
};
use super::{
    BasinClock, CancelToken, CloseMode, ExecutorMetrics, ExecutorMode, K_MAX, MAX_FLOOR_GROUPS,
    SLOT_META_OVERHEAD_BYTES, StickyMode, SubmitErrorKind, SubmitErrorOf, SubmitItem, TaskExit,
    TaskHandle, TaskOutcome, W_MAX,
};
use crate::tiered_basin::handle::PoolPolicyShared;

pub(crate) const MAX_WORKERS: usize = 1024;
pub(crate) const ORPHAN_CHUNK: usize = 64;
/// base-fix 几何扩容的最小目标槽位：B0 预留目标 = `max(2×cap, len+n_c, 16)`，
/// 以「剩余预算可容槽位数」封顶后仍是单调增长的确定性行为（不依赖 std 内部策略）。
const MIN_RESERVE_TARGET_SLOTS: usize = 16;
const TIER_EVAL_POP_INTERVAL: u32 = 32;
const STICKY_CLOCK_CHECK_POPS: u32 = 16;

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn live_charge<F>() -> usize {
    std::mem::size_of::<F>().saturating_add(SLOT_META_OVERHEAD_BYTES)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotPhase {
    Queued,
    Running,
    Done(TaskOutcome),
}

impl SlotPhase {
    pub(crate) fn is_terminal(self) -> bool {
        matches!(self, SlotPhase::Done(_))
    }
}

pub(crate) struct SlotInner {
    pub(crate) phase: SlotPhase,
    pub(crate) result: Option<Box<dyn Any + Send>>,
    pub(crate) timed_out: bool,
    /// 预算账激活标志（base-fix 候选 B）：锁外预构建、未入账的骨架槽位为 `false`，
    /// `Drop` 时零预算副作用；仅当对应 `live_bytes_used` 入账已发生（B1 预扣点）
    /// 才置 `true`，保证「一扣一退」严格配对——未入队对象绝不退未扣过的账。
    /// 置位点在 Arc 仍独占时经 `Arc::get_mut` 零锁完成；独占是「一扣一退」预算对称
    /// 的前提，`Arc::get_mut` 失败即 panic 暴露（绝不静默漏退）。
    pub(crate) budget_charged: bool,
    pub(crate) wait_deadline: Option<Instant>,
    pub(crate) terminal_at: Option<Instant>,
}

pub(crate) struct TaskSlot {
    pub(crate) mu: Mutex<SlotInner>,
    pub(crate) cv: Condvar,
    pub(crate) meta_charge: usize,
    pub(crate) core: Weak<SharedCore>,
    pub(crate) cancel_token: CancelToken,
    /// FP-1 预冻结槽位字段（V4.0 §2.5.3）：异步事件唤醒注册点，由 Wave 2A 注册
    /// 路径 `set()`；PR-A 仅在终态写成的锁外位置消费（`wake_registered`）。
    #[cfg(feature = "tokio")]
    pub(crate) async_notify: OnceLock<Arc<task_notify::TaskNotifyInner>>,
}

impl TaskSlot {
    pub(crate) fn new(
        meta_charge: usize,
        core: Weak<SharedCore>,
        cancel_token: CancelToken,
    ) -> Self {
        Self {
            mu: Mutex::new(SlotInner {
                phase: SlotPhase::Queued,
                result: None,
                timed_out: false,
                budget_charged: false,
                wait_deadline: None,
                terminal_at: None,
            }),
            cv: Condvar::new(),
            meta_charge,
            core,
            cancel_token,
            #[cfg(feature = "tokio")]
            async_notify: OnceLock::new(),
        }
    }

    pub(crate) fn outcome(&self) -> Option<TaskOutcome> {
        match lock(&self.mu).phase {
            SlotPhase::Done(o) => Some(o),
            SlotPhase::Queued | SlotPhase::Running => None,
        }
    }
}

impl Drop for TaskSlot {
    fn drop(&mut self) {
        let inner = self.mu.get_mut().unwrap_or_else(PoisonError::into_inner);
        if let Some(core) = self.core.upgrade() {
            // base-fix：仅对已入账槽位退账（预算「一扣一退」配对；未激活骨架槽位
            // 的 drop 绝不触碰 `live_bytes_used`，防止拒绝路径下溢/多退）。
            if inner.budget_charged {
                core.live_bytes_used
                    .fetch_sub(self.meta_charge, Ordering::Relaxed);
            }
            if inner.result.is_some() {
                core.result_unobserved.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

/// 唯一终态写入入口（契约 §2.1）：吸收态检查、写 phase/result、解锁后 `notify_all`。
/// 绝不触碰预算账，绝不持有 `sched_mu` 调用。返回 `true` 表示本次完成了首次落终态。
pub(crate) fn write_terminal_once(
    slot: &Arc<TaskSlot>,
    outcome: TaskOutcome,
    result: Option<Box<dyn Any + Send>>,
) -> bool {
    {
        let mut inner = lock(&slot.mu);
        if inner.phase.is_terminal() {
            drop(inner);
            drop(result);
            return false;
        }
        let now = Instant::now();
        let was_timed_out = inner.timed_out || inner.wait_deadline.is_some_and(|d| now >= d);
        inner.phase = SlotPhase::Done(outcome);
        inner.terminal_at = Some(now);
        inner.result = result;
        drop(inner);
        record_terminal_counter(slot, outcome, was_timed_out);
    }
    slot.cv.notify_all();
    // FP-1（V4.0 §2.5.3）：终态写成返回 true 前的同一锁外位置唤醒已注册 async
    // waker（slot.mu 已释放、sched_mu 未持有——四锁零嵌套）。
    #[cfg(feature = "tokio")]
    task_notify::wake_registered(&slot.async_notify);
    true
}

fn record_terminal_counter(slot: &Arc<TaskSlot>, outcome: TaskOutcome, was_timed_out: bool) {
    if let Some(core) = slot.core.upgrade() {
        match outcome {
            TaskOutcome::Completed => {
                core.completed_total.fetch_add(1, Ordering::Relaxed);
                if was_timed_out {
                    core.completed_after_timeout.fetch_add(1, Ordering::Relaxed);
                }
            }
            TaskOutcome::CancelledBeforeStart => {
                core.cancelled_before_start_total
                    .fetch_add(1, Ordering::Relaxed);
            }
            TaskOutcome::CancelledCooperative => {
                core.cancelled_coop_total.fetch_add(1, Ordering::Relaxed);
            }
            TaskOutcome::Panicked => {
                core.panicked_total.fetch_add(1, Ordering::Relaxed);
            }
            TaskOutcome::WorkerExit => {
                core.worker_exit_total.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

fn mark_running(slot: &Arc<TaskSlot>) {
    let mut inner = lock(&slot.mu);
    if inner.phase == SlotPhase::Queued {
        inner.phase = SlotPhase::Running;
    }
}

pub(crate) type JobRun =
    Box<dyn FnOnce(CancelToken) -> (TaskOutcome, Option<Box<dyn Any + Send>>) + Send + 'static>;

pub(crate) struct Envelope {
    pub(crate) task_id: u64,
    pub(crate) enqueue_seq: u64,
    pub(crate) cancellable: bool,
    pub(crate) cancel_token: CancelToken,
    pub(crate) slot: Arc<TaskSlot>,
    pub(crate) run: Option<JobRun>,
}

pub(crate) struct InflightRecord {
    pub(crate) task_id: u64,
    pub(crate) slot: Arc<TaskSlot>,
    pub(crate) started_at: Instant,
    /// 认领时一次性写入的保底组号（`floor` 关闭时恒 0 且从不读；结算路径据此递减
    /// `active_by_group`，避免结算时再反查 `group_of_class`）。
    pub(crate) floor_group: u8,
}

/// 缓存行隔离单元：多 worker 每任务读写的共享热字段独占一条缓存行，消除与相邻
/// 字段的伪共享乒乓（W=16 微任务下实测为吞吐主导瓶颈之一）。
#[repr(align(64))]
pub(crate) struct CacheLine<T>(pub(crate) T);

/// 每 worker 独占的 inflight 槽位：相邻 worker 的记录不再共享缓存行。
pub(crate) type InflightCell = CacheLine<Option<InflightRecord>>;

/// 认领热路径计数器：每次 claim 都写这些字段，集中装箱独占一条缓存行，
/// 把「每任务 4 条脏行」压成 1 条（`rr_cursor` 为重选平局轮转游标）。
#[derive(Clone, Copy)]
pub(crate) struct ClaimHot {
    pub(crate) since_last_floor_pop: u64,
    pub(crate) basin_switches: u64,
    pub(crate) pops_since_tier_eval: u32,
    pub(crate) rr_cursor: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseState {
    Open,
    Closing(CloseMode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct StickyParams {
    pub(crate) q_limit: u32,
    pub(crate) t_limit: Duration,
}

impl From<StickyMode> for StickyParams {
    fn from(mode: StickyMode) -> Self {
        match mode {
            StickyMode::StickyFIFO => Self {
                q_limit: u32::MAX,
                t_limit: Duration::MAX,
            },
            StickyMode::BoundedStickyImmersion {
                max_batch_q,
                max_slice_t,
            } => Self {
                q_limit: max_batch_q,
                t_limit: max_slice_t,
            },
        }
    }
}

pub(crate) struct WorkerLocal {
    pub(crate) cur_basin: Option<(usize, usize)>,
    pub(crate) consumed_in_sticky: u32,
    pub(crate) sticky_started_at: Instant,
    pub(crate) pops_since_clock: u32,
}

/// Min-Active Floor 保底状态（opt-in；`ExecutorBuilder::min_active_floor` 开启才
/// `Some`，整体堆装箱——关闭时 `SchedState` 只多一个空指针字段，热路径零触碰）。
/// 仅在 `sched_mu` 锁内读写，全部计数用普通整数（不用原子）。
pub(crate) struct FloorState {
    /// 类下标 `c` → 保底组号 `g` 的映射表（长度恒等于 `k`，build 期校验）。
    pub(crate) group_of_class: Box<[u8]>,
    /// 映射中出现的最大组号 + 1（`1..=MAX_FLOOR_GROUPS`）。
    pub(crate) n_groups: usize,
    /// 各组当前在途任务数（认领 +1 / 结算 -1，与 `running_total` 同生命周期；
    /// debug 断言 `sum(active_by_group[..n_groups]) == running_total`）。
    pub(crate) active_by_group: [u32; MAX_FLOOR_GROUPS],
    /// 累计通过保底分支认领的次数（步骤 0 公平抽样的认领不计入）。
    pub(crate) floor_claims: u64,
}

pub(crate) struct SchedState {
    pub(crate) k: usize,
    pub(crate) w: usize,
    pub(crate) mode: ExecutorMode,
    pub(crate) sticky: StickyParams,
    pub(crate) fairness_cap: Option<u64>,
    pub(crate) queues: Vec<Vec<VecDeque<Envelope>>>,
    pub(crate) tag_len: Vec<Vec<u32>>,
    pub(crate) tag_mask: Vec<u64>,
    pub(crate) tier_mask: u64,
    pub(crate) accounted_capacity: Vec<Vec<usize>>,
    pub(crate) capacity_bytes_used: usize,
    pub(crate) base_metadata_bytes: usize,
    pub(crate) initial_queue_capacity_bytes: usize,
    pub(crate) metadata_budget: usize,
    pub(crate) max_pending_tasks: usize,
    pub(crate) pending_total: usize,
    pub(crate) running_total: usize,
    pub(crate) settling_cancelled: usize,
    pub(crate) close_state: CloseState,
    pub(crate) inflight: Vec<InflightCell>,
    pub(crate) workers_alive: usize,
    pub(crate) crashed_workers: u64,
    /// 认领热路径计数器（含 rr_cursor 轮转游标），单缓存行隔离。
    pub(crate) hot: CacheLine<ClaimHot>,
    pub(crate) next_enqueue_seq: u64,
    pub(crate) registry_tag: u64,
    /// Legacy 动态档插件装箱状态（V4.0 §2.1，gh-346 隔离）：原内联 `auto`（约
    /// 4.2KB）与 `class_queue_depth`（512B）合计约 4.7KB 移出热路径内联字段。
    /// 仅 `ExecutorMode::DynamicTierPlugin` 时 `Some`，静态模式恒 `None`。
    pub(crate) legacy_auto: Option<Box<LegacyAutoState>>,
    /// Min-Active Floor 保底状态（opt-in；`None` = 关闭，热路径零开销直通）。
    pub(crate) floor: Option<Box<FloorState>>,
    /// ADP-A shadow 状态（V4.0 §5.2）：未开 feature 零字节增量；开了但未配策略恒 `None`。
    #[cfg(feature = "adaptive-policy")]
    pub(crate) adp: Option<Box<AdaptiveState>>,
    /// 是否同时开启 ADP-A shadow 求值与写环（仅开 ADP-B 时为 false，`s.adp` 仍 Some 以复用窗口时钟）。
    #[cfg(feature = "adaptive-policy")]
    pub(crate) adp_a_enabled: bool,
    /// ADP-B 主动粘滞调节运行态（opt-in；未配置恒 `None`）。
    #[cfg(feature = "adaptive-policy")]
    pub(crate) adpb: Option<Box<AdpQRuntime>>,
}

impl SchedState {
    fn total_capacity_bytes(&self) -> usize {
        let mut sum = 0usize;
        for row in &self.queues {
            for q in row {
                sum = sum
                    .saturating_add(q.capacity().saturating_mul(std::mem::size_of::<Envelope>()));
            }
        }
        sum
    }

    fn sync_accounted_capacities(&mut self) {
        let (w, k) = (self.w, self.k);
        for (row_acc, row_q) in self
            .accounted_capacity
            .iter_mut()
            .zip(self.queues.iter())
            .take(w)
        {
            for (acc, q) in row_acc.iter_mut().zip(row_q.iter()).take(k) {
                *acc = q.capacity();
            }
        }
    }
}

pub(crate) struct SharedCore {
    pub(crate) sched_mu: Mutex<SchedState>,
    pub(crate) cv_sched: Condvar,
    pub(crate) pool_policy: Arc<PoolPolicyShared>,
    pub(crate) clock: Arc<dyn BasinClock>,
    pub(crate) live_bytes_used: AtomicUsize,
    pub(crate) completed_total: AtomicU64,
    pub(crate) completed_after_timeout: AtomicU64,
    pub(crate) result_unobserved: AtomicU64,
    pub(crate) cancelled_before_start_total: AtomicU64,
    pub(crate) cancelled_coop_total: AtomicU64,
    pub(crate) panicked_total: AtomicU64,
    pub(crate) worker_exit_total: AtomicU64,
    #[cfg(test)]
    pub(crate) test_hooks: Mutex<TestHooks>,
}

#[cfg(test)]
pub(crate) struct ParkGate {
    pub(crate) mu: Mutex<bool>,
    pub(crate) cv: Condvar,
}

#[cfg(test)]
impl ParkGate {
    pub(crate) fn new_closed() -> Self {
        Self {
            mu: Mutex::new(false),
            cv: Condvar::new(),
        }
    }

    pub(crate) fn open(&self) {
        *lock(&self.mu) = true;
        self.cv.notify_all();
    }

    fn wait_open(&self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut g = lock(&self.mu);
        while !*g {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return;
            }
            let (g2, _) = self
                .cv
                .wait_timeout(g, remaining.min(Duration::from_millis(50)))
                .unwrap_or_else(PoisonError::into_inner);
            g = g2;
        }
    }
}

#[cfg(test)]
pub(crate) type ClaimEventHook = Arc<dyn Fn(usize, usize, u64) + Send + Sync>;

#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestHooks {
    pub(crate) worker_start_gate: Option<Arc<ParkGate>>,
    pub(crate) after_phase_a: Option<Arc<dyn Fn(usize) + Send + Sync>>,
    pub(crate) before_cv_wait: Option<Arc<dyn Fn() + Send + Sync>>,
    pub(crate) after_claim_before_job: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    pub(crate) on_enqueue_event: Option<Arc<dyn Fn(u64, usize) + Send + Sync>>,
    pub(crate) on_claim_event: Option<ClaimEventHook>,
}

fn refresh_masks_locked(s: &mut SchedState, t: usize, c: usize) {
    debug_assert_eq!(s.tag_len[t][c] as usize, s.queues[t][c].len());
    if s.tag_len[t][c] == 0 {
        s.tag_mask[t] &= !(1u64 << c);
    } else {
        s.tag_mask[t] |= 1u64 << c;
    }
    if s.tag_mask[t] == 0 {
        s.tier_mask &= !(1u64 << t);
    } else {
        s.tier_mask |= 1u64 << t;
    }
}

/// Legacy 动态档插件求值门（V4.0 §2.1）：仅装箱态 `Some` 且 enabled 时执行；
/// `None`（静态模式）零开销直通——热路径不再触碰任何 legacy 内联状态。
fn eval_legacy_auto_all_locked(s: &mut SchedState, now: Instant) {
    if s.legacy_auto.is_none() {
        return; // 静态模式零开销直通（不触碰 tag_len 求和）
    }
    let k = s.k;
    let depths = class_depths_locked(s);
    if let Some(la) = s.legacy_auto.as_mut() {
        if la.state.enabled {
            eval_all_fall_and_hygiene_locked(&mut la.state, k, &depths, now);
        }
    }
}

/// 单类 legacy 升档求值门（submit 路径挂点；深度由 `tag_len` 现算，恒等于旧
/// `class_queue_depth[c]`）。
fn eval_legacy_auto_class_locked(s: &mut SchedState, c: usize, now: Instant) {
    if s.legacy_auto.is_none() {
        return; // 静态模式零开销直通（不触碰 tag_len 求和）
    }
    let depth = class_depth_locked(s, c);
    if let Some(la) = s.legacy_auto.as_mut() {
        if la.state.enabled {
            eval_class_rise_only_locked(&mut la.state, c, depth, now);
        }
    }
}

fn highest_nonempty_tier_locked(s: &SchedState) -> Option<usize> {
    if s.tier_mask == 0 {
        None
    } else {
        Some((63 - s.tier_mask.leading_zeros()) as usize)
    }
}

fn global_min_seq_bucket_locked(s: &SchedState) -> Option<(usize, usize)> {
    let mut best: Option<(u64, usize, usize)> = None;
    for t in 0..s.w {
        for c in 0..s.k {
            if s.tag_len[t][c] > 0 {
                if let Some(front) = s.queues[t][c].front() {
                    let better = match best {
                        None => true,
                        Some((bseq, bt, bc)) => {
                            front.enqueue_seq < bseq
                                || (front.enqueue_seq == bseq && (t, c) < (bt, bc))
                        }
                    };
                    if better {
                        best = Some((front.enqueue_seq, t, c));
                    }
                }
            }
        }
    }
    best.map(|(_, t, c)| (t, c))
}

/// floor 认领记账（唯一加计点，`pop_bucket_and_account_locked` 成功 pop 后调用）：
/// `floor` 关闭零开销直通。返回该任务的保底组号供 `InflightRecord.floor_group` 存档。
#[inline]
pub(crate) fn note_floor_claim_locked(s: &mut SchedState, c: usize) -> u8 {
    match s.floor.as_mut() {
        None => 0,
        Some(f) => {
            let g = f.group_of_class[c];
            let cell = &mut f.active_by_group[g as usize];
            *cell = cell.saturating_add(1);
            g
        }
    }
}

/// floor 结算记账（唯一减计点；worker 正常结算与 `WorkerExitGuard::drop` 兜底两条
/// 路径共用）：`floor` 关闭零开销直通；`saturating_sub` 防御性防下溢。
#[inline]
pub(crate) fn note_floor_release_locked(s: &mut SchedState, floor_group: u8) {
    if let Some(f) = s.floor.as_mut() {
        let cell = &mut f.active_by_group[floor_group as usize];
        *cell = cell.saturating_sub(1);
    }
}

/// debug 不变式：floor 开启时各组在途之和必须恒等于 `running_total`（认领与结算
/// 增减点一一配对、全部在 `sched_mu` 同锁内完成）；release 零开销直通。
#[inline]
pub(crate) fn debug_floor_invariant_locked(s: &SchedState) {
    #[cfg(debug_assertions)]
    {
        if let Some(f) = s.floor.as_ref() {
            let sum: usize = f.active_by_group[..f.n_groups]
                .iter()
                .map(|&x| x as usize)
                .sum();
            debug_assert_eq!(
                sum, s.running_total,
                "floor active_by_group 之和必须守恒于 running_total"
            );
        }
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = s;
    }
}

fn pop_bucket_and_account_locked(
    core: &SharedCore,
    s: &mut SchedState,
    w: usize,
    t: usize,
    c: usize,
) -> Option<Envelope> {
    debug_assert!(s.inflight[w].0.is_none());
    if s.tag_len[t][c] == 0 {
        refresh_masks_locked(s, t, c);
        return None;
    }
    let env = s.queues[t][c].pop_front()?;
    s.tag_len[t][c] -= 1;
    s.pending_total -= 1;
    refresh_masks_locked(s, t, c);
    let now = core.clock.now();
    #[cfg(feature = "adaptive-policy")]
    if s.adp.is_some() {
        if s.adp_a_enabled {
            let workers_alive = s.workers_alive;
            let busy = busy_workers_locked(s);
            if let Some(a) = s.adp.as_mut() {
                // 认领写入 inflight 前先结算旧区间积分（复用本次 now，零额外读钟）
                let _ = a.ledger.settle(now, workers_alive, busy);
                checked_add_window_count(&mut a.controller, &mut a.win_pops, 1);
                a.pops_since_window_check = a.pops_since_window_check.saturating_add(1);
            }
            if let Some(b) = s.adpb.as_mut() {
                b.tag_pops[c] = b.tag_pops[c].saturating_add(1);
            }
        } else if let Some(a) = s.adp.as_mut() {
            // ADP-B-only：只做三次锁内普通内存加，不碰积分账本 / controller / 额外读钟
            a.win_pops = a.win_pops.saturating_add(1);
            a.pops_since_window_check = a.pops_since_window_check.saturating_add(1);
            if let Some(b) = s.adpb.as_mut() {
                b.tag_pops[c] = b.tag_pops[c].saturating_add(1);
            }
        }
    }
    s.running_total += 1;
    let floor_group = note_floor_claim_locked(s, c);
    s.inflight[w] = CacheLine(Some(InflightRecord {
        task_id: env.task_id,
        slot: Arc::clone(&env.slot),
        started_at: now,
        floor_group,
    }));
    Some(env)
}

fn update_sticky_after_pop(
    local: &mut WorkerLocal,
    new_coord: (usize, usize),
    did_reselect: bool,
    prev: Option<(usize, usize)>,
    now: Option<Instant>,
) {
    local.cur_basin = Some(new_coord);
    if did_reselect || prev != Some(new_coord) {
        local.consumed_in_sticky = 1;
        if let Some(n) = now {
            local.sticky_started_at = n;
        }
        local.pops_since_clock = 0;
    } else {
        local.consumed_in_sticky = local.consumed_in_sticky.saturating_add(1);
    }
}

fn after_successful_claim(core: &SharedCore, s: &mut SchedState, t: usize, c: usize, seq: u64) {
    let _ = (t, c, seq);
    s.hot.0.pops_since_tier_eval += 1;
    if s.hot.0.pops_since_tier_eval >= TIER_EVAL_POP_INTERVAL {
        s.hot.0.pops_since_tier_eval = 0;
        eval_legacy_auto_all_locked(s, core.clock.now());
    }
    #[cfg(test)]
    let cb = lock(&core.test_hooks).on_claim_event.clone();
    #[cfg(test)]
    if let Some(cb) = cb {
        cb(t, c, seq);
    }
    #[cfg(feature = "adaptive-policy")]
    if s.adp
        .as_ref()
        .is_some_and(|a| a.pops_since_window_check >= 16)
    {
        if let Some(a) = s.adp.as_mut() {
            a.pops_since_window_check = 0;
        }
        let now = core.clock.now();
        adp_check_window_locked(s, now);
    }
}

#[cfg(feature = "adaptive-policy")]
fn busy_workers_locked(s: &SchedState) -> usize {
    // running_total 与 inflight 占用在本锁内严格同步（+= 1 已移至 inflight 写入处），
    // 避免每次 pop O(W) 扫缓存行干扰 shadow 观测。
    s.running_total
}

#[cfg(feature = "adaptive-policy")]
fn settle_adp_now(s: &mut SchedState, now: Instant) {
    if !s.adp_a_enabled || s.adp.is_none() {
        return;
    }
    let workers_alive = s.workers_alive;
    let busy = busy_workers_locked(s);
    if let Some(a) = s.adp.as_mut() {
        let _ = a.ledger.settle(now, workers_alive, busy);
    }
}

/// 窗口到期或进入关闭态时在同一 `sched_mu` 临界区闭合；返回是否写入了一条记录。
#[cfg(feature = "adaptive-policy")]
fn adp_check_window_locked(s: &mut SchedState, now: Instant) -> bool {
    let Some(a) = s.adp.as_ref() else {
        return false;
    };
    if s.close_state != CloseState::Open {
        if a.close_flushed {
            return false;
        }
        adp_close_window_locked(s, now, true);
        return true;
    }
    let window_ns = u128::from(a.policy.window_ns);
    let due = now
        .checked_duration_since(a.win_open_at)
        .is_none_or(|d| d.as_nanos() >= window_ns);
    if due {
        adp_close_window_locked(s, now, false);
        true
    } else {
        false
    }
}

/// 窗口闭合严格五步（`now` 由调用方在同一 `sched_mu` 临界区只读一次传入）。
#[cfg(feature = "adaptive-policy")]
fn adp_close_window_locked(s: &mut SchedState, now: Instant, close_flush: bool) {
    if s.adp.is_none() {
        return;
    }
    let backlog_now = s.pending_total as u64;
    let queue_ref = s.max_pending_tasks.max(s.pending_total).max(1) as u64;
    #[cfg(debug_assertions)]
    {
        let tag_len_sum: usize = s
            .tag_len
            .iter()
            .flat_map(|row| row.iter())
            .map(|&v| v as usize)
            .sum();
        debug_assert_eq!(
            s.pending_total, tag_len_sum,
            "pending_total == sum(tag_len)"
        );
    }

    let busy_for_a = if s.adp_a_enabled {
        busy_workers_locked(s)
    } else {
        0
    };
    let Some(a) = s.adp.as_mut() else {
        return;
    };
    if s.adp_a_enabled {
        let workers_alive = s.workers_alive;
        let busy = busy_for_a;
        let next_seq = s.next_enqueue_seq;
        // ② 积分结算（锁内只读一次 now 并复用）
        let clock_rollback = now
            .checked_duration_since(a.ledger.last_settle_at)
            .is_none()
            || now.checked_duration_since(a.win_open_at).is_none();
        let _ = a.ledger.settle(now, workers_alive, busy);
        let util_opt = a.ledger.util_permille();
        let util_invalid = a.ledger.util_invalid;

        // ③ 计算利用率与指标，先正确归类 WindowStatus 再求值写环
        let elapsed_ns = now
            .checked_duration_since(a.win_open_at)
            .map_or(0, |d| d.as_nanos());
        let window_ns = u128::from(a.policy.window_ns);
        let status = if clock_rollback || util_invalid {
            WindowStatus::Stale
        } else if elapsed_ns >= window_ns.saturating_mul(2) {
            WindowStatus::Coalesced
        } else if util_opt.is_none() {
            WindowStatus::Stale
        } else if a.win_pops >= u64::from(a.policy.min_samples) {
            WindowStatus::Valid
        } else {
            WindowStatus::Sparse
        };
        let backlog_level_permille = match backlog_now
            .checked_mul(1000)
            .and_then(|v| v.checked_div(queue_ref))
        {
            Some(p) => p.min(1000) as u32,
            None => {
                a.controller.enter_fallback(FallbackReason::CounterOverflow);
                0
            }
        };
        let net = i128::from(a.win_arrivals) - i128::from(a.win_pops);
        let denom = i128::from(a.win_arrivals.max(a.win_pops).max(1));
        let net_trend = if net > 0 {
            NetTrend::Growing {
                permille: ((net * 1000) / denom).min(1000) as u32,
            }
        } else if net < 0 {
            NetTrend::Shrinking {
                permille: ((-net * 1000) / denom).min(1000) as u32,
            }
        } else {
            NetTrend::Flat
        };
        let enqueue_seq_lag = a
            .win_first_seq
            .map_or(0, |first| a.win_last_seq.saturating_sub(first));
        if !close_flush {
            debug_assert_eq!(
                i128::from(backlog_now),
                i128::from(a.win_start_backlog) + i128::from(a.win_arrivals)
                    - i128::from(a.win_pops),
                "Open window backlog conservation: backlog_now == backlog_start + arrivals - pops"
            );
        }
        latch_fallback_from_signals(&mut a.controller, next_seq, false, false);
        let input = WindowInputs {
            status,
            win_pops: a.win_pops,
            win_arrivals: a.win_arrivals,
            backlog_now,
            backlog_level_permille,
            net_trend,
            util_permille: util_opt,
            close_flush,
            clock_rollback,
            util_invalid,
            enqueue_seq_lag,
        };
        let decision = evaluate_window(&input, &mut a.controller, &a.policy);
        let rec = DecisionRecord::from_window(0, a.win_index, &input, &decision, &a.controller);
        a.ring.push(rec);
        if a.ring.overflow_latched {
            a.controller.enter_fallback(FallbackReason::CounterOverflow);
        }
        // ④ 滚动积分基线（仅 ADP-A 维护积分账本）
        a.ledger.roll_window_baseline();
    }

    // ADP-B：在清零窗口计数前用当前窗口 tag_pops / basin_switches 差值求值并写 q_limit
    if let Some(b) = s.adpb.as_mut() {
        let fairness_cap_before = s.fairness_cap;
        let t_limit_before = s.sticky.t_limit;
        // 栈上定长数组（K_MAX=64 已在构建期校验 k <= K_MAX）避免堆分配与重复扫描 tag_len
        let mut backlogs = [0u64; K_MAX];
        let mut active_tags = 0u32;
        for (c, slot) in backlogs.iter_mut().enumerate().take(s.k) {
            for t in 0..s.w {
                *slot = slot.saturating_add(u64::from(s.tag_len[t][c]));
            }
            if b.tag_pops[c] > 0 || *slot > 0 {
                active_tags += 1;
            }
        }
        let mut zero_service_class = false;
        let mut under_served = false;
        if active_tags >= 2 {
            for (c, &backlog_c) in backlogs.iter().enumerate().take(s.k) {
                let pops_c = b.tag_pops[c];
                // 必须窗口起点就已有积压（剔除窗末刚到未轮到服务的伪影）且窗末仍有积压
                let had_wait_at_start = b.tag_backlog_start[c] > 0 && backlog_c > 0;
                if had_wait_at_start && pops_c == 0 {
                    zero_service_class = true;
                }
                if had_wait_at_start
                    && u128::from(pops_c) * u128::from(active_tags) * 1000
                        < u128::from(a.win_pops) * u128::from(b.cfg.pressure_fair_ratio_permille)
                {
                    under_served = true;
                }
            }
        }
        let win_switches = s
            .hot
            .0
            .basin_switches
            .saturating_sub(b.win_start_basin_switches);
        // ADP-B 不使用积分利用率（ledger 在 ADP-B-only 下不 settle），时钟回拨仅看窗口起点
        let clock_rollback_q = now.checked_duration_since(a.win_open_at).is_none();
        let elapsed_ns_q = now
            .checked_duration_since(a.win_open_at)
            .map_or(0, |d| d.as_nanos());
        // 双开时实际闭窗周期取 ADP-A 的 window_ns，避免用 ADP-B 参数误判 Coalesced
        let actual_win_ns = if s.adp_a_enabled {
            a.policy.window_ns
        } else {
            b.cfg.window_ns
        };
        let q_window_ns = u128::from(actual_win_ns);
        let q_status = if clock_rollback_q {
            WindowStatus::Stale
        } else if elapsed_ns_q >= q_window_ns.saturating_mul(2) {
            WindowStatus::Coalesced
        } else if a.win_pops >= u64::from(b.cfg.min_samples) {
            WindowStatus::Valid
        } else {
            WindowStatus::Sparse
        };
        let target_q = evaluate_q_window(
            &mut b.state,
            AdpQWindowInput {
                status: q_status,
                win_pops: a.win_pops,
                win_switches,
                active_tags,
                under_served,
                zero_service_class,
                close_flush,
                clock_rollback: clock_rollback_q,
            },
            &b.cfg,
        );
        s.sticky.q_limit = target_q;
        debug_assert_eq!(
            s.sticky.t_limit, t_limit_before,
            "ADP-B must never modify sticky.t_limit"
        );
        debug_assert_eq!(
            s.fairness_cap, fairness_cap_before,
            "ADP-B must never modify fairness_cap"
        );
        b.tag_pops.fill(0);
        b.tag_backlog_start[..s.k].copy_from_slice(&backlogs[..s.k]);
        b.win_start_basin_switches = s.hot.0.basin_switches;
    }

    // ⑤ 清零窗口计数、置窗口起点（CloseFlush 不开启新窗）
    a.win_arrivals = 0;
    a.win_pops = 0;
    a.win_first_seq = None;
    a.win_last_seq = 0;
    a.pops_since_window_check = 0;
    a.win_start_backlog = backlog_now;
    a.win_open_at = now;
    if close_flush {
        a.close_flushed = true;
    } else {
        a.win_index = a.win_index.saturating_add(1);
    }
}

#[cfg(feature = "adaptive-policy")]
fn adp_window_rem(s: &SchedState, now: Instant) -> Duration {
    let Some(a) = s.adp.as_ref() else {
        return Duration::from_millis(1);
    };
    let elapsed_ns = now
        .checked_duration_since(a.win_open_at)
        .map_or(0, |d| d.as_nanos());
    let rem_ns = u128::from(a.policy.window_ns)
        .saturating_sub(elapsed_ns)
        .min(u128::from(u64::MAX)) as u64;
    Duration::from_nanos(rem_ns.max(1))
}

/// 环形轮转选桶（锁内调用）：从 `rr_cursor` 起环形扫描 tier `t` 内长度最大的桶
/// （平局取轮转序首个遇到的），可排除某桶下标。每次调用推进 `rr_cursor`，
/// 破除「多空闲 worker 平局同算同一 `best_c`、恒挤最小索引桶」的羊群效应；
/// 长度严格更大的桶仍优先（work-conserving 最长优先不变）。
fn rotated_best_bucket_locked(
    s: &mut SchedState,
    t: usize,
    exclude: Option<usize>,
) -> Option<usize> {
    let k = s.k;
    let start = (s.hot.0.rr_cursor as usize) % k;
    s.hot.0.rr_cursor = s.hot.0.rr_cursor.wrapping_add(1);
    let mut best: Option<usize> = None;
    let mut best_len = 0u32;
    for off in 0..k {
        let c = (start + off) % k;
        if Some(c) == exclude {
            continue;
        }
        let len = s.tag_len[t][c];
        if len > best_len {
            best_len = len;
            best = Some(c);
        }
    }
    best
}

/// floor 保底选桶（仅 floor 开启时调用，O(W·K) 单遍扫描）：返回 `(t, c)`。
///
/// 判据（PR #358 审查 C-1 修正）：候选桶 = `active_by_group[group_of_class[c]] == 0`
/// （该组零在途）且 `tag_len[t][c] > 0` 的桶；**组间与组内统一按「队首 `enqueue_seq`
/// 最小（最老未派发任务）」选桶，选与弹同一个桶**——被选组弹出的就是贡献该组最小
/// seq 的桶，每次 pop 后该组队首 seq 严格递增（`enqueue_seq` 全局唯一单调），组间
/// 最小序号严格递增 ⇒ 必然轮流服务，绝不出现「小桶贡献 min_seq 却弹大桶」的钉死。
/// 平局（seq 相同不可能，仅防御）取最小 `(t, c)`。无候选组返回 `None`，调用方回落
/// 原认领路径——work-conserving：挨饿组队列已空或各组在途均非零时绝不空睡。
fn floor_pick_bucket_locked(s: &SchedState) -> Option<(usize, usize)> {
    let f = s.floor.as_ref()?;
    let mut best: Option<(u64, usize, usize)> = None;
    for t in 0..s.w {
        let row_mask = s.tag_mask[t];
        if row_mask == 0 {
            continue;
        }
        for c in 0..s.k {
            if row_mask & (1u64 << c) == 0 {
                continue;
            }
            if f.active_by_group[f.group_of_class[c] as usize] != 0 {
                continue;
            }
            let seq = s.queues[t][c]
                .front()
                .map_or(u64::MAX, |env: &Envelope| env.enqueue_seq);
            if best.is_none_or(|(bseq, _, _)| seq < bseq) {
                best = Some((seq, t, c));
            }
        }
    }
    best.filter(|(seq, _, _)| *seq != u64::MAX)
        .map(|(_, t, c)| (t, c))
}

/// 锁内选盆认领（契约 §3.3）：调用方必须持有 `sched_mu` 且 `inflight[w]` 为 `None`。
/// 返回 `None` 表示当前无可服务任务（若开启动态插件，顺带触发降档摊销评估）。
///
/// 重选动因分账：`limit_hit` = 因 `q_limit`/`t_limit` 耗尽触发的重选（`cur_basin` 存在）。
/// 此时优先切换到「非旧 tag」的非空桶（最高非空档内优先，该档只有旧 tag 非空再试其它
/// 非空档），阻断有界粘滞把旧盆重新吸回导致单盆连跑；全局只有旧 tag 有活（或全空）时
/// 落回自然选择（含旧盆），保证 work-conserving 不空睡。`StickyFIFO`（两上限均为 MAX）
/// 实际恒不触发 `limit_hit`，「当前盆吃空才换」语义不变。自然重选与平局扫描走
/// `rr_cursor` 环形轮转破平局，多空闲 worker 落到不同非空 tag 并行消费。
pub(crate) fn claim_locked(
    core: &SharedCore,
    s: &mut SchedState,
    w: usize,
    local: &mut WorkerLocal,
) -> Option<Envelope> {
    debug_assert!(s.inflight[w].0.is_none());
    let mode = s.sticky;

    // 步骤 0：全局最老 Ready 公平兜底（严格服务机会上界 M）
    if let Some(cap) = s.fairness_cap {
        if s.hot.0.since_last_floor_pop >= cap {
            if let Some((t, c)) = global_min_seq_bucket_locked(s) {
                let prev = local.cur_basin;
                if let Some(task) = pop_bucket_and_account_locked(core, s, w, t, c) {
                    s.hot.0.since_last_floor_pop = 0;
                    if prev != Some((t, c)) {
                        s.hot.0.basin_switches = s.hot.0.basin_switches.saturating_add(1);
                    }
                    update_sticky_after_pop(local, (t, c), true, prev, Some(core.clock.now()));
                    after_successful_claim(core, s, t, c, task.enqueue_seq);
                    debug_floor_invariant_locked(s);
                    return Some(task);
                }
            }
        }
    }

    // 步骤 0.5：Min-Active Floor 保底认领（opt-in；`floor == None` 整块直通零开销）。
    // 放在公平抽样之后、粘滞重选之前：优先于粘滞 q_limit 与重量层高低，又不挡住
    // 步骤 0 每 M 次一次的全局最老抽样（本分支按普通 dispatch 递增
    // `since_last_floor_pop`，M 服务机会界对全局最老任务仍然成立）。
    if s.floor.is_some() {
        if let Some((t, c)) = floor_pick_bucket_locked(s) {
            let prev = local.cur_basin;
            if let Some(task) = pop_bucket_and_account_locked(core, s, w, t, c) {
                if let Some(f) = s.floor.as_mut() {
                    f.floor_claims = f.floor_claims.saturating_add(1);
                }
                if prev != Some((t, c)) {
                    s.hot.0.basin_switches = s.hot.0.basin_switches.saturating_add(1);
                }
                update_sticky_after_pop(local, (t, c), true, prev, Some(core.clock.now()));
                s.hot.0.since_last_floor_pop = s.hot.0.since_last_floor_pop.saturating_add(1);
                after_successful_claim(core, s, t, c, task.enqueue_seq);
                debug_floor_invariant_locked(s);
                return Some(task);
            }
        }
    }

    // 步骤 1：判断是否重选（Q 每次精确判；T 每 16 次 pop 摊销读时钟）
    let mut reselect = local.cur_basin.is_none() || local.consumed_in_sticky >= mode.q_limit;
    let mut limit_hit = reselect && local.cur_basin.is_some();
    if !reselect && mode.t_limit != Duration::MAX {
        local.pops_since_clock += 1;
        if local.pops_since_clock >= STICKY_CLOCK_CHECK_POPS {
            local.pops_since_clock = 0;
            let now = core.clock.now();
            if now.saturating_duration_since(local.sticky_started_at) >= mode.t_limit {
                reselect = true;
                limit_hit = true;
            }
        }
    }

    // 步骤 2：选目标坐标 (t, c)
    let prev_coord = local.cur_basin;
    let mut chosen: Option<(usize, usize)> = None;
    let mut did_reselect = reselect;
    if !reselect {
        if let Some((t, c)) = prev_coord {
            if t < s.w && c < s.k && s.tag_len[t][c] > 0 {
                chosen = Some((t, c));
            } else {
                did_reselect = true;
            }
        }
    }

    if chosen.is_none() {
        let Some(t) = highest_nonempty_tier_locked(s) else {
            eval_legacy_auto_all_locked(s, core.clock.now());
            debug_floor_invariant_locked(s);
            return None;
        };
        let cur_c = prev_coord.map(|(_, c)| c);
        if limit_hit {
            // 上限耗尽重选：先在最高非空档找「非旧 tag」的最长非空桶；该档只有旧 tag
            // 非空则按层号降序尝试其它非空档；全局只有旧 tag 有活时 chosen 保持 None，
            // 落到下方自然选择（旧盆仍在则粘住旧盆），work-conserving 不空睡。
            if let Some(c) = rotated_best_bucket_locked(s, t, cur_c) {
                chosen = Some((t, c));
            } else {
                let mut mask = s.tier_mask & !(1u64 << t);
                while mask != 0 {
                    let ti = (63 - mask.leading_zeros()) as usize;
                    mask &= !(1u64 << ti);
                    if let Some(c) = rotated_best_bucket_locked(s, ti, cur_c) {
                        chosen = Some((ti, c));
                        break;
                    }
                }
            }
        }
        if chosen.is_none() {
            if let Some(cur_c) = cur_c {
                if cur_c < s.k && s.tag_len[t][cur_c] > 0 {
                    chosen = Some((t, cur_c));
                }
            }
        }
        if chosen.is_none() {
            if let Some(c) = rotated_best_bucket_locked(s, t, None) {
                chosen = Some((t, c));
            }
        }
        if chosen.is_some() {
            did_reselect = true;
        }
    }

    let (t, c) = chosen?;
    let task = pop_bucket_and_account_locked(core, s, w, t, c)?;
    if prev_coord != Some((t, c)) {
        s.hot.0.basin_switches = s.hot.0.basin_switches.saturating_add(1);
    }
    let now_opt = if did_reselect || prev_coord != Some((t, c)) {
        Some(core.clock.now())
    } else {
        None
    };
    update_sticky_after_pop(local, (t, c), did_reselect, prev_coord, now_opt);
    s.hot.0.since_last_floor_pop = s.hot.0.since_last_floor_pop.saturating_add(1);
    after_successful_claim(core, s, t, c, task.enqueue_seq);
    debug_floor_invariant_locked(s);
    Some(task)
}

/// 原子提交核心（单任务与批次共用，契约 §3.4）：阶段 A 纯标量检查 → 阶段 B0
/// 预算配额封顶的几何预留（两遍法，见 B0 注释）与真实 `capacity()` 预算复核 →
/// 阶段 B1 纯装箱 push。
pub(crate) type BatchSubmitCoreResult<H, F, R> =
    Result<Vec<TaskHandle<R>>, SubmitErrorOf<Vec<SubmitItem<H, F>>>>;

pub(crate) fn submit_items_core<H, F, R>(
    core: &Arc<SharedCore>,
    items: Vec<SubmitItem<H, F>>,
) -> BatchSubmitCoreResult<H, F, R>
where
    H: 'static + Send + Sync,
    R: Send + 'static,
    F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
{
    let n = items.len();
    let mut handles: Vec<TaskHandle<R>> = Vec::with_capacity(n);
    // 锁外预构建槽位骨架（base-fix 候选 B）：TaskSlot 与 CancelToken 的堆分配全部
    // 移出 `sched_mu`。铁律 1：此处绝不触碰 `items` 内的 job 闭包——拒绝路径必须
    // 能把泛型 `F` 原封退回，闭包装箱只发生在 B1 确定入队的最后一步。
    // 声明先于 `g`：任何提前 Err 返回（含 panic unwind）时 `g` 先析构，
    // 延续「持 `sched_mu` 不析构 TaskSlot」锁纪律（契约 §3.5）。
    let core_weak = Arc::downgrade(core);
    let meta_charge = live_charge::<F>();
    let mut prebuilt: Vec<Arc<TaskSlot>> = Vec::with_capacity(n);
    for _ in 0..n {
        let ct = CancelToken::new();
        prebuilt.push(Arc::new(TaskSlot::new(meta_charge, core_weak.clone(), ct)));
    }
    let mut g = lock(&core.sched_mu);

    // 阶段 A：纯标量只读检查（不消费 items、不装箱、不分配用户对象）
    if g.close_state != CloseState::Open {
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::Closed,
            item: items,
        });
    }
    if n == 0 {
        drop(g);
        return Ok(handles);
    }
    for item in &items {
        if item.options.class_id.registry_tag != g.registry_tag {
            drop(g);
            return Err(SubmitErrorOf {
                kind: SubmitErrorKind::ForeignClassRegistry,
                item: items,
            });
        }
        if item.options.class_id.slot >= g.k as u32 {
            let got = item.options.class_id.slot;
            let max_k = g.k as u32;
            drop(g);
            return Err(SubmitErrorOf {
                kind: SubmitErrorKind::InvalidClass { got, max_k },
                item: items,
            });
        }
        #[allow(deprecated)] // legacy 变体校验臂（gh-346，语句级最小豁免）
        let tier_ok = match g.mode {
            ExecutorMode::StaticWeightTier => item.options.weight_tier < g.w as u8,
            ExecutorMode::DynamicTierPlugin { .. } => item.options.weight_tier == 0,
        };
        if !tier_ok {
            let got = item.options.weight_tier;
            #[allow(deprecated)]
            let max_w = match g.mode {
                ExecutorMode::StaticWeightTier => g.w as u8,
                ExecutorMode::DynamicTierPlugin { .. } => 1,
            };
            drop(g);
            return Err(SubmitErrorOf {
                kind: SubmitErrorKind::InvalidTier { got, max_w },
                item: items,
            });
        }
    }
    if g.pending_total.saturating_add(n) > g.max_pending_tasks {
        let cap = g.max_pending_tasks;
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::QueueSoftCapExceeded { cap },
            item: items,
        });
    }

    let mut cnt = [[0usize; K_MAX]; W_MAX];
    let mut est_extra_cap_bytes = 0usize;
    for item in &items {
        #[allow(deprecated)]
        let (t, c) = match g.mode {
            ExecutorMode::StaticWeightTier => (
                item.options.weight_tier as usize,
                item.options.class_id.slot as usize,
            ),
            ExecutorMode::DynamicTierPlugin { .. } => {
                let la = g
                    .legacy_auto
                    .as_ref()
                    .expect("DynamicTierPlugin 模式必须装箱 legacy_auto");
                (
                    la.state.next_enqueue_tier[item.options.class_id.slot as usize] as usize,
                    item.options.class_id.slot as usize,
                )
            }
        };
        cnt[t][c] += 1;
    }
    for (t, row) in cnt.iter().enumerate().take(g.w) {
        for (c, &n_c) in row.iter().enumerate().take(g.k) {
            if n_c > 0 {
                let len = g.queues[t][c].len();
                let acc = g.accounted_capacity[t][c];
                let need_slots = (len.saturating_add(n_c)).saturating_sub(acc);
                est_extra_cap_bytes = est_extra_cap_bytes
                    .saturating_add(need_slots.saturating_mul(std::mem::size_of::<Envelope>()));
            }
        }
    }
    let meta_cost = n.saturating_mul(meta_charge);
    let used_now = g
        .capacity_bytes_used
        .saturating_add(core.live_bytes_used.load(Ordering::Relaxed));
    if used_now
        .saturating_add(est_extra_cap_bytes)
        .saturating_add(meta_cost)
        > g.metadata_budget
    {
        let avail = g.metadata_budget.saturating_sub(used_now);
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::MetadataBudgetExhausted {
                need: est_extra_cap_bytes.saturating_add(meta_cost),
                avail,
            },
            item: items,
        });
    }

    #[cfg(test)]
    let after_phase_a_cb = lock(&core.test_hooks).after_phase_a.clone();
    #[cfg(test)]
    if let Some(cb) = after_phase_a_cb {
        cb(n);
    }

    // 阶段 B0：预算配额封顶的几何容量预留（两遍法）+ 按真实 capacity() 预算复核
    // （仍不消费 items）。
    // 预注册策略：每桶几何目标 = `need + min(2×cap − need, 剩余配额槽位)`（且 ≥
    // `MIN_RESERVE_TARGET_SLOTS` 语义由 want 承载），本批全部增长桶共享同一笔增长
    // 配额 `growth_quota = budget − live − meta_cost − capacity_bytes_used`（增长桶
    // 旧容量字节已含在该账内）。C-1 修复（审查 2026-12-26）：两遍法消除多桶互相
    // 透支——第一遍纯只读模拟（不动队列、不改容量账），按确定性顺序（t,c 升序）
    // 分配配额并求出各桶 target；预算不足在此直接拒绝，物理队列零扩容残留；
    // 第二遍对已定 target 统一执行真实 `try_reserve_exact`（OOM 走既有 AllocFailed
    // 路径，账面按物理真实容量对齐）；尾部按真实 `capacity()` 全矩阵复核（多退少补）
    // 仍是最终账实闸。`Σ target_i` 恒 ≤ 配额 ⟹ 尾部复核对预算恒通过。
    let env_bytes = std::mem::size_of::<Envelope>();
    let growth_quota = g
        .metadata_budget
        .saturating_sub(core.live_bytes_used.load(Ordering::Relaxed))
        .saturating_sub(meta_cost)
        .saturating_sub(g.capacity_bytes_used);
    // 第一遍（纯只读）：先累加全部增长桶的最小增长需求（need − cap），Phase A 已
    // 证明其 ≤ 配额；此处防御性兜底（不变量漂移时零残留拒绝）。
    let mut total_min_growth = 0usize;
    for (t, row) in cnt.iter().enumerate().take(g.w) {
        for (c, &n_c) in row.iter().enumerate().take(g.k) {
            if n_c == 0 {
                continue;
            }
            let q_cap = g.queues[t][c].capacity();
            let need = g.queues[t][c].len().saturating_add(n_c);
            if need <= q_cap {
                continue;
            }
            total_min_growth =
                total_min_growth.saturating_add((need - q_cap).saturating_mul(env_bytes));
        }
    }
    if total_min_growth > growth_quota {
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::MetadataBudgetExhausted {
                need: total_min_growth,
                avail: growth_quota,
            },
            item: items,
        });
    }
    // 第一遍（纯只读）：按确定性顺序给各桶分配几何冗余（先到先得、受剩余配额封顶），
    // target 恒 ≥ need（最小增长已在配额内预留），全部落在栈上定长表，零堆分配。
    let mut targets = [0usize; W_MAX * K_MAX];
    let mut leftover_slots = (growth_quota - total_min_growth) / env_bytes;
    for (t, row) in cnt.iter().enumerate().take(g.w) {
        for (c, &n_c) in row.iter().enumerate().take(g.k) {
            if n_c == 0 {
                continue;
            }
            let q_cap = g.queues[t][c].capacity();
            let need = g.queues[t][c].len().saturating_add(n_c);
            if need <= q_cap {
                continue;
            }
            let want_cap = q_cap
                .saturating_mul(2)
                .max(need)
                .max(MIN_RESERVE_TARGET_SLOTS);
            let extra = want_cap.saturating_sub(need).min(leftover_slots);
            leftover_slots -= extra;
            targets[t * K_MAX + c] = need + extra;
        }
    }
    // 第二遍：统一执行真实预留（此刻才允许物理扩容；此前拒绝路径零残留）。
    let mut alloc_failed = false;
    for (t, row) in cnt.iter().enumerate().take(g.w) {
        for (c, &n_c) in row.iter().enumerate().take(g.k) {
            if n_c == 0 {
                continue;
            }
            let q_cap = g.queues[t][c].capacity();
            let need = g.queues[t][c].len().saturating_add(n_c);
            if need <= q_cap {
                continue;
            }
            let target_cap = targets[t * K_MAX + c];
            debug_assert!(target_cap >= need, "模拟分配的 target 不得低于 need");
            let q = &mut g.queues[t][c];
            if q.try_reserve_exact(target_cap.saturating_sub(q.len()))
                .is_err()
            {
                alloc_failed = true;
            }
        }
    }
    let mut real_delta_bytes = 0usize;
    for (row_acc, row_q) in g.accounted_capacity.iter().zip(g.queues.iter()).take(g.w) {
        for (&acc, q) in row_acc.iter().zip(row_q.iter()).take(g.k) {
            let cap = q.capacity();
            if cap > acc {
                real_delta_bytes = real_delta_bytes
                    .saturating_add((cap - acc).saturating_mul(std::mem::size_of::<Envelope>()));
            }
        }
    }
    let used_before_b0 = g
        .capacity_bytes_used
        .saturating_add(core.live_bytes_used.load(Ordering::Relaxed));
    if alloc_failed
        || used_before_b0
            .saturating_add(real_delta_bytes)
            .saturating_add(meta_cost)
            > g.metadata_budget
    {
        g.sync_accounted_capacities();
        g.capacity_bytes_used = g.total_capacity_bytes();
        let avail = g.metadata_budget.saturating_sub(used_before_b0);
        let kind = if alloc_failed {
            SubmitErrorKind::AllocFailed
        } else {
            SubmitErrorKind::MetadataBudgetExhausted {
                need: real_delta_bytes.saturating_add(meta_cost),
                avail,
            }
        };
        drop(g);
        return Err(SubmitErrorOf { kind, item: items });
    }
    g.sync_accounted_capacities();
    g.capacity_bytes_used = g.total_capacity_bytes();

    // 阶段 B1：零分配 push（容量已由 B0 保证），全部 push 完才 notify_all，释放锁即原子发布。
    // 铁律 2 预扣激活：先给全部预构建槽位零锁置位退账标志（此刻每个 Arc 仍独占、
    // 无 Weak——独占是「一扣一退」预算对称的前提，`Arc::get_mut` 失败即 panic 暴露，
    // 绝不静默漏退），再按批一次 `fetch_add(meta_cost)`——此后任何路径（含 panic
    // unwind）drop 槽位都精确退回，账面与「逐任务入账」严格等价。本点之后 B1 无
    // 失败路径（容量已预留，push 不分配）；锁内共享原子 RMW 由每任务 1 次 → 每批 1 次。
    for slot in prebuilt.iter_mut() {
        let s = Arc::get_mut(slot)
            .expect("prebuilt TaskSlot Arc must be uniquely owned before enqueue");
        s.mu.get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .budget_charged = true;
    }
    core.live_bytes_used.fetch_add(meta_cost, Ordering::Relaxed);
    let mut touched_classes = [false; K_MAX];
    #[cfg(test)]
    let batch_first_seq = g.next_enqueue_seq;
    for (item, slot) in items.into_iter().zip(prebuilt) {
        let SubmitItem {
            options,
            handle: h,
            job: job_fn,
        } = item;
        #[allow(deprecated)]
        let (t, c) = match g.mode {
            ExecutorMode::StaticWeightTier => {
                (options.weight_tier as usize, options.class_id.slot as usize)
            }
            ExecutorMode::DynamicTierPlugin { .. } => {
                let la = g
                    .legacy_auto
                    .as_ref()
                    .expect("DynamicTierPlugin 模式必须装箱 legacy_auto");
                (
                    la.state.next_enqueue_tier[options.class_id.slot as usize] as usize,
                    options.class_id.slot as usize,
                )
            }
        };
        // 单一单调计数器派生：task_id 与 enqueue_seq 恒等，去掉双轨冗余计数器
        let enqueue_seq = g.next_enqueue_seq;
        g.next_enqueue_seq = g.next_enqueue_seq.saturating_add(1);
        let task_id = enqueue_seq;
        let cancel_token = slot.cancel_token.clone();
        let run: JobRun = Box::new(move |token: CancelToken| match job_fn(token, h) {
            TaskExit::Completed(v) => (
                TaskOutcome::Completed,
                Some(Box::new(v) as Box<dyn Any + Send>),
            ),
            TaskExit::Cancelled => (TaskOutcome::CancelledCooperative, None),
        });
        g.queues[t][c].push_back(Envelope {
            task_id,
            enqueue_seq,
            cancellable: options.cancellable,
            cancel_token,
            slot: Arc::clone(&slot),
            run: Some(run),
        });
        g.tag_len[t][c] += 1;
        g.pending_total += 1;
        #[cfg(feature = "adaptive-policy")]
        if g.adp_a_enabled {
            if let Some(a) = g.adp.as_mut() {
                if a.win_first_seq.is_none() {
                    a.win_first_seq = Some(enqueue_seq);
                }
                a.win_last_seq = enqueue_seq;
            }
        }
        refresh_masks_locked(&mut g, t, c);
        handles.push(TaskHandle::new(task_id, slot, options.cancellable));
        touched_classes[c] = true;
    }

    #[cfg(feature = "adaptive-policy")]
    if g.adp_a_enabled {
        let next_seq = g.next_enqueue_seq;
        if let Some(a) = g.adp.as_mut() {
            checked_add_window_count(&mut a.controller, &mut a.win_arrivals, n as u64);
            latch_fallback_from_signals(&mut a.controller, next_seq, false, false);
        }
    }

    if g.legacy_auto.is_some() {
        let now = core.clock.now();
        for (c, &touched) in touched_classes.iter().enumerate().take(g.k) {
            if touched {
                eval_legacy_auto_class_locked(&mut g, c, now);
            }
        }
    }

    #[cfg(test)]
    let on_enq_cb = lock(&core.test_hooks).on_enqueue_event.clone();
    #[cfg(test)]
    if let Some(cb) = on_enq_cb {
        cb(batch_first_seq, n);
    }

    core.cv_sched.notify_all();
    drop(g);
    Ok(handles)
}

/// 单任务专用提交核心（`Executor::submit` 热路径）：不经 `Vec<SubmitItem>` /
/// `Vec<TaskHandle>` 中间堆分配，A/B0/B1 语义与 [`submit_items_core`] 的 n=1 形态逐分支
/// 等价——要么全部接受要么把原 `SubmitItem` 原封退回（单元素天然原子）。
pub(crate) fn submit_one_core<H, F, R>(
    core: &Arc<SharedCore>,
    item: SubmitItem<H, F>,
) -> Result<TaskHandle<R>, SubmitErrorOf<SubmitItem<H, F>>>
where
    H: 'static + Send + Sync,
    R: Send + 'static,
    F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
{
    // 锁外预构建槽位骨架（base-fix 候选 B 单任务形态）：TaskSlot 与 CancelToken 的
    // 堆分配移出 `sched_mu`；拒绝时骨架零预算副作用，job 闭包不被触碰（铁律 1）。
    // 声明先于 `g`：提前 Err 返回时 `g` 先析构（锁纪律 §3.5）。
    let meta_cost = live_charge::<F>();
    let core_weak = Arc::downgrade(core);
    let ct = CancelToken::new();
    let mut prebuilt_slot = Arc::new(TaskSlot::new(meta_cost, core_weak, ct));
    let mut g = lock(&core.sched_mu);

    // 阶段 A：纯标量只读检查（不消费 item、不装箱、不分配用户对象）
    if g.close_state != CloseState::Open {
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::Closed,
            item,
        });
    }
    if item.options.class_id.registry_tag != g.registry_tag {
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::ForeignClassRegistry,
            item,
        });
    }
    if item.options.class_id.slot >= g.k as u32 {
        let got = item.options.class_id.slot;
        let max_k = g.k as u32;
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::InvalidClass { got, max_k },
            item,
        });
    }
    #[allow(deprecated)] // legacy 变体校验臂（gh-346，语句级最小豁免）
    let tier_ok = match g.mode {
        ExecutorMode::StaticWeightTier => item.options.weight_tier < g.w as u8,
        ExecutorMode::DynamicTierPlugin { .. } => item.options.weight_tier == 0,
    };
    if !tier_ok {
        let got = item.options.weight_tier;
        #[allow(deprecated)]
        let max_w = match g.mode {
            ExecutorMode::StaticWeightTier => g.w as u8,
            ExecutorMode::DynamicTierPlugin { .. } => 1,
        };
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::InvalidTier { got, max_w },
            item,
        });
    }
    if g.pending_total.saturating_add(1) > g.max_pending_tasks {
        let cap = g.max_pending_tasks;
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::QueueSoftCapExceeded { cap },
            item,
        });
    }
    #[allow(deprecated)]
    let (t, c) = match g.mode {
        ExecutorMode::StaticWeightTier => (
            item.options.weight_tier as usize,
            item.options.class_id.slot as usize,
        ),
        ExecutorMode::DynamicTierPlugin { .. } => {
            let la = g
                .legacy_auto
                .as_ref()
                .expect("DynamicTierPlugin 模式必须装箱 legacy_auto");
            (
                la.state.next_enqueue_tier[item.options.class_id.slot as usize] as usize,
                item.options.class_id.slot as usize,
            )
        }
    };
    let env_bytes = std::mem::size_of::<Envelope>();
    let est_extra_cap_bytes = g.queues[t][c]
        .len()
        .saturating_add(1)
        .saturating_sub(g.accounted_capacity[t][c])
        .saturating_mul(env_bytes);
    let used_now = g
        .capacity_bytes_used
        .saturating_add(core.live_bytes_used.load(Ordering::Relaxed));
    if used_now
        .saturating_add(est_extra_cap_bytes)
        .saturating_add(meta_cost)
        > g.metadata_budget
    {
        let avail = g.metadata_budget.saturating_sub(used_now);
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::MetadataBudgetExhausted {
                need: est_extra_cap_bytes.saturating_add(meta_cost),
                avail,
            },
            item,
        });
    }

    #[cfg(test)]
    {
        let cb = lock(&core.test_hooks).after_phase_a.clone();
        if let Some(cb) = cb {
            cb(1);
        }
    }

    // 阶段 B0：单桶预算封顶几何预留 + 预算复核（其余桶账目在持锁临界区内恒同步，
    // 只需对本次触碰的桶做增量复核，不必全 W×K 重扫）。预注册策略与批次路径一致：
    // target = `max(2×cap, len+1, 16)` 以剩余预算封顶，随后真实 capacity() 复核兜底。
    let mut alloc_failed = false;
    {
        let q_cap = g.queues[t][c].capacity();
        let q_len = g.queues[t][c].len();
        if q_len.saturating_add(1) > q_cap {
            let this_q_bytes = q_cap.saturating_mul(env_bytes);
            let other_used = g
                .capacity_bytes_used
                .saturating_add(core.live_bytes_used.load(Ordering::Relaxed))
                .saturating_sub(this_q_bytes);
            let avail_for_q = g
                .metadata_budget
                .saturating_sub(other_used)
                .saturating_sub(meta_cost);
            let budget_max_cap = avail_for_q / env_bytes;
            let need = q_len.saturating_add(1);
            let want_cap = q_cap
                .saturating_mul(2)
                .max(need)
                .max(MIN_RESERVE_TARGET_SLOTS);
            let target_cap = want_cap.min(budget_max_cap).max(need);
            let q = &mut g.queues[t][c];
            if q.try_reserve_exact(target_cap.saturating_sub(q.len()))
                .is_err()
            {
                alloc_failed = true;
            }
        }
    }
    if alloc_failed {
        g.sync_accounted_capacities();
        g.capacity_bytes_used = g.total_capacity_bytes();
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::AllocFailed,
            item,
        });
    }
    let new_cap = g.queues[t][c].capacity();
    let real_delta_bytes = new_cap
        .saturating_sub(g.accounted_capacity[t][c])
        .saturating_mul(env_bytes);
    let used_before_b0 = g
        .capacity_bytes_used
        .saturating_add(core.live_bytes_used.load(Ordering::Relaxed));
    if used_before_b0
        .saturating_add(real_delta_bytes)
        .saturating_add(meta_cost)
        > g.metadata_budget
    {
        g.sync_accounted_capacities();
        g.capacity_bytes_used = g.total_capacity_bytes();
        let avail = g.metadata_budget.saturating_sub(used_before_b0);
        drop(g);
        return Err(SubmitErrorOf {
            kind: SubmitErrorKind::MetadataBudgetExhausted {
                need: real_delta_bytes.saturating_add(meta_cost),
                avail,
            },
            item,
        });
    }
    g.accounted_capacity[t][c] = new_cap;
    g.capacity_bytes_used = g.capacity_bytes_used.saturating_add(real_delta_bytes);

    // 阶段 B1：单元素零分配 push（容量已由 B0 保证），notify 后原子发布。
    // 铁律 2 预扣激活：Arc 此刻仍独占（独占是「一扣一退」预算对称的前提，
    // `Arc::get_mut` 失败即 panic 暴露，绝不静默漏退），零锁置位退账标志后一次入账；
    // 本点之后无失败路径（容量已预留，push 不分配）。
    let s = Arc::get_mut(&mut prebuilt_slot)
        .expect("prebuilt TaskSlot Arc must be uniquely owned before enqueue");
    s.mu.get_mut()
        .unwrap_or_else(PoisonError::into_inner)
        .budget_charged = true;
    core.live_bytes_used.fetch_add(meta_cost, Ordering::Relaxed);
    let SubmitItem {
        options,
        handle: h,
        job: job_fn,
    } = item;
    let enqueue_seq = g.next_enqueue_seq;
    g.next_enqueue_seq = g.next_enqueue_seq.saturating_add(1);
    let task_id = enqueue_seq;
    let cancel_token = prebuilt_slot.cancel_token.clone();
    let run: JobRun = Box::new(move |token: CancelToken| match job_fn(token, h) {
        TaskExit::Completed(v) => (
            TaskOutcome::Completed,
            Some(Box::new(v) as Box<dyn Any + Send>),
        ),
        TaskExit::Cancelled => (TaskOutcome::CancelledCooperative, None),
    });
    g.queues[t][c].push_back(Envelope {
        task_id,
        enqueue_seq,
        cancellable: options.cancellable,
        cancel_token,
        slot: Arc::clone(&prebuilt_slot),
        run: Some(run),
    });
    g.tag_len[t][c] += 1;
    g.pending_total += 1;
    #[cfg(feature = "adaptive-policy")]
    if g.adp_a_enabled {
        let next_seq = g.next_enqueue_seq;
        if let Some(a) = g.adp.as_mut() {
            if a.win_first_seq.is_none() {
                a.win_first_seq = Some(enqueue_seq);
            }
            a.win_last_seq = enqueue_seq;
            checked_add_window_count(&mut a.controller, &mut a.win_arrivals, 1);
            latch_fallback_from_signals(&mut a.controller, next_seq, false, false);
        }
    }
    refresh_masks_locked(&mut g, t, c);
    let handle = TaskHandle::new(task_id, prebuilt_slot, options.cancellable);
    if g.legacy_auto.is_some() {
        let now = core.clock.now();
        eval_legacy_auto_class_locked(&mut g, c, now);
    }

    #[cfg(test)]
    {
        let cb = lock(&core.test_hooks).on_enqueue_event.clone();
        if let Some(cb) = cb {
            cb(enqueue_seq, 1);
        }
    }

    core.cv_sched.notify_all();
    drop(g);
    Ok(handle)
}

pub(crate) fn should_worker_exit_locked(s: &SchedState) -> bool {
    matches!(s.close_state, CloseState::Closing(_))
        && s.pending_total == 0
        && s.running_total == 0
        && s.settling_cancelled == 0
}

pub(crate) fn quiescent_locked(s: &SchedState) -> bool {
    s.pending_total == 0 && s.running_total == 0 && s.settling_cancelled == 0
}

fn maybe_notify_all_done(core: &SharedCore, s: &SchedState) {
    if quiescent_locked(s) || matches!(s.close_state, CloseState::Closing(_)) {
        core.cv_sched.notify_all();
    }
}

fn run_claimed_outside_lock(core: &SharedCore, mut claimed: Envelope) {
    #[cfg(not(test))]
    let _ = core;
    if claimed.cancellable && claimed.cancel_token.is_cancelled() {
        if let Some(run) = claimed.run.take() {
            drop(run);
        }
        write_terminal_once(&claimed.slot, TaskOutcome::CancelledBeforeStart, None);
        return;
    }

    mark_running(&claimed.slot);

    #[cfg(test)]
    let after_claim_cb = lock(&core.test_hooks).after_claim_before_job.clone();
    #[cfg(test)]
    if let Some(cb) = after_claim_cb {
        cb(claimed.task_id);
    }

    if let Some(run_fn) = claimed.run.take() {
        let token = claimed.cancel_token.clone();
        match catch_unwind(AssertUnwindSafe(|| run_fn(token))) {
            Ok((outcome, result)) => {
                write_terminal_once(&claimed.slot, outcome, result);
            }
            Err(payload) => {
                drop(payload);
                write_terminal_once(&claimed.slot, TaskOutcome::Panicked, None);
            }
        }
    }
    // claimed（含其持有的 slot Arc）在本函数返回栈帧时于锁外析构；此后若 TaskHandle 已 drop，
    // inflight[w] 中的 Arc 即末个强引用，外层清理段负责在锁外释放它。
}

pub(crate) fn worker_main(w: usize, core: Arc<SharedCore>) {
    #[cfg(test)]
    let start_gate = lock(&core.test_hooks).worker_start_gate.clone();
    #[cfg(test)]
    if let Some(gate) = start_gate {
        gate.wait_open();
    }

    // 声明顺序铁律：exit_guard 先于 g 声明（或放在内层块外），保证 g 先于 guard 析构
    let exit_guard = WorkerExitGuard {
        w,
        core: Arc::clone(&core),
    };
    {
        let mut local = WorkerLocal {
            cur_basin: None,
            consumed_in_sticky: 0,
            sticky_started_at: core.clock.now(),
            pops_since_clock: 0,
        };
        // 上一任务的 inflight 记录（已 take 出簿记、已扣 running_total），只在锁外析构（MUT-19）。
        // 声明必须先于 g：局部变量逆序 drop ⇒ unwind 路径上 g（sched_mu）先释放、
        // 记录（含用户结果 R）在锁外析构，绝不在持锁状态下析构用户数据。
        let mut prev_done: Option<InflightRecord> = None;
        let mut g = lock(&core.sched_mu);
        // 不变式：进入每轮循环体时 g 必须在持（park 返回路径保证）
        loop {
            let claimed = claim_locked(&core, &mut g, w, &mut local);
            if let Some(env) = claimed {
                drop(g);
                drop(prev_done.take());
                run_claimed_outside_lock(&core, env);
                g = lock(&core.sched_mu);
                // 结算本次任务：take 到栈局部并立即扣账，析构推迟到下一轮锁外（热路径
                // 「结算上一任务 + 认领下一任务」合并为单次持锁临界区）
                #[cfg(feature = "adaptive-policy")]
                if g.adp_a_enabled {
                    let now = core.clock.now();
                    settle_adp_now(&mut g, now);
                    adp_check_window_locked(&mut g, now);
                }
                prev_done = g.inflight[w].0.take();
                if let Some(rec) = prev_done.as_ref() {
                    note_floor_release_locked(&mut g, rec.floor_group);
                }
                g.running_total = g.running_total.saturating_sub(1);
                maybe_notify_all_done(&core, &g);
                continue;
            }
            if should_worker_exit_locked(&g) {
                drop(g);
                drop(prev_done);
                break;
            }
            // 冷路径：空闲驻留前归还已完成任务的槽位——否则结果 R 与元数据预算
            // （live_bytes_used 在 TaskSlot::drop 才减账）在整个 cv_sched.wait 睡眠
            // 期被钉住，紧预算下执行器明明空闲却拒收新任务。take 只搬走所有权，
            // 析构必须在锁外（先 drop(g) 再 drop(d)）；释放后重拿锁并 continue 回
            // 循环顶重查入队/关闭谓词，防丢唤醒与关闭滞留。
            if prev_done.is_some() {
                let d = prev_done.take();
                drop(g);
                drop(d);
                g = lock(&core.sched_mu);
                continue;
            }
            #[cfg(test)]
            let before_wait_cb = lock(&core.test_hooks).before_cv_wait.clone();
            #[cfg(test)]
            if let Some(cb) = before_wait_cb {
                cb();
            }
            #[cfg(feature = "adaptive-policy")]
            if g.adp.is_some() {
                let now = core.clock.now();
                if adp_check_window_locked(&mut g, now) {
                    continue;
                }
                let rem = adp_window_rem(&g, now);
                let (g2, _) = core
                    .cv_sched
                    .wait_timeout(g, rem)
                    .unwrap_or_else(PoisonError::into_inner);
                g = g2;
                // 醒来后无论是否 timeout 都先检查窗口闭合；未到期则回循环顶重查谓词
                let now_after = core.clock.now();
                adp_check_window_locked(&mut g, now_after);
                continue;
            }
            // MUT-02-ANCHOR: cv_sched.wait 必须与上面的判空检查在同一次持锁内原子衔接
            g = core
                .cv_sched
                .wait(g)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
    drop(exit_guard);
}

struct WorkerExitGuard {
    w: usize,
    core: Arc<SharedCore>,
}

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        let mut need_orphan_drain = false;
        let taken_rec = {
            let mut s = lock(&self.core.sched_mu);
            #[cfg(feature = "adaptive-policy")]
            if s.adp_a_enabled {
                // 统一退出结算：改 inflight / workers_alive 前先积分当前持有区间
                let now = self.core.clock.now();
                settle_adp_now(&mut s, now);
            }
            let rec = s.inflight[self.w].0.take();
            if let Some(rec) = rec.as_ref() {
                note_floor_release_locked(&mut s, rec.floor_group);
            }
            if rec.is_some() {
                s.running_total = s.running_total.saturating_sub(1);
            }
            if rec.is_some() || std::thread::panicking() {
                s.crashed_workers = s.crashed_workers.saturating_add(1);
            }
            // Drop 内绝不 panic：若外部发生 workers_alive 双扣/异常扣减，记 crashed_workers 留痕而非二次 panic。
            if s.workers_alive == 0 {
                s.crashed_workers = s.crashed_workers.saturating_add(1);
            } else {
                s.workers_alive -= 1;
            }
            if s.workers_alive == 0 {
                if s.close_state == CloseState::Open {
                    s.close_state = CloseState::Closing(CloseMode::Drain);
                }
                self.core
                    .pool_policy
                    .pool_open
                    .store(false, Ordering::Release);
                if s.pending_total > 0 {
                    need_orphan_drain = true;
                }
            }
            #[cfg(feature = "adaptive-policy")]
            if s.adp.is_some() {
                let now = self.core.clock.now();
                adp_check_window_locked(&mut s, now);
            }
            self.core.cv_sched.notify_all();
            rec
        };

        if let Some(rec) = taken_rec {
            write_terminal_once(&rec.slot, TaskOutcome::WorkerExit, None);
            drop(rec);
        }

        if need_orphan_drain {
            loop {
                let mut batch: [Option<Envelope>; ORPHAN_CHUNK] = [const { None }; ORPHAN_CHUNK];
                let n_taken = {
                    let mut s = lock(&self.core.sched_mu);
                    let mut k = 0usize;
                    'outer: for t in 0..s.w {
                        for c in 0..s.k {
                            while s.tag_len[t][c] > 0 && k < ORPHAN_CHUNK {
                                match s.queues[t][c].pop_front() {
                                    Some(env) => {
                                        batch[k] = Some(env);
                                        k += 1;
                                        s.tag_len[t][c] -= 1;
                                        s.pending_total -= 1;
                                    }
                                    None => break,
                                }
                            }
                            refresh_masks_locked(&mut s, t, c);
                            if k == ORPHAN_CHUNK {
                                break 'outer;
                            }
                        }
                    }
                    self.core.cv_sched.notify_all();
                    k
                };
                for slot in batch.iter_mut().take(n_taken) {
                    if let Some(env) = slot.take() {
                        write_terminal_once(&env.slot, TaskOutcome::WorkerExit, None);
                        drop(env);
                    }
                }
                if n_taken < ORPHAN_CHUNK {
                    break;
                }
            }
        }
    }
}

pub(crate) fn close_core(core: &Arc<SharedCore>, mode: CloseMode) -> bool {
    let mut removed: Vec<Envelope> = Vec::new();
    let n_removed;
    {
        let mut g = lock(&core.sched_mu);
        if g.close_state != CloseState::Open {
            core.cv_sched.notify_all();
            return false;
        }
        g.close_state = CloseState::Closing(mode);
        #[cfg(feature = "adaptive-policy")]
        if g.adp.is_some() {
            // 关闭态立即产出唯一一条收尾观测窗，随后不再开启新窗
            let now = core.clock.now();
            adp_check_window_locked(&mut g, now);
        }
        core.pool_policy.pool_open.store(false, Ordering::Release);

        if mode == CloseMode::Cancel {
            for t in 0..g.w {
                for c in 0..g.k {
                    let mut i = 0usize;
                    while i < g.queues[t][c].len() {
                        if g.queues[t][c][i].cancellable {
                            if let Some(env) = g.queues[t][c].remove(i) {
                                removed.push(env);
                                g.tag_len[t][c] -= 1;
                                g.pending_total -= 1;
                            }
                        } else {
                            i += 1;
                        }
                    }
                    refresh_masks_locked(&mut g, t, c);
                }
            }
            n_removed = removed.len();
            // MUT-18-ANCHOR: 必须累加 settling_cancelled，否则退出谓词在锁外结算完成前成立
            g.settling_cancelled += n_removed;
        } else {
            n_removed = 0;
        }
        core.cv_sched.notify_all();
    } // sched_mu 在此释放；removed 存于栈局部在锁外处理

    if n_removed > 0 {
        for env in removed {
            write_terminal_once(&env.slot, TaskOutcome::CancelledBeforeStart, None);
            drop(env);
        }
        let mut g = lock(&core.sched_mu);
        g.settling_cancelled = g.settling_cancelled.saturating_sub(n_removed);
        core.cv_sched.notify_all();
    }
    true
}

pub(crate) fn metrics_snapshot_locked(core: &SharedCore, s: &SchedState) -> ExecutorMetrics {
    let mut inflight_count = 0usize;
    for rec in &s.inflight {
        if rec.0.is_some() {
            inflight_count += 1;
        }
    }
    let capacity_bytes_used = s.capacity_bytes_used;
    let live_bytes_used = core.live_bytes_used.load(Ordering::Relaxed);
    ExecutorMetrics {
        pending_total: s.pending_total,
        running_total: s.running_total,
        inflight_count,
        workers_alive: s.workers_alive,
        crashed_workers: s.crashed_workers,
        since_last_floor_pop: s.hot.0.since_last_floor_pop,
        basin_switches: s.hot.0.basin_switches,
        completed_total: core.completed_total.load(Ordering::Relaxed),
        completed_after_timeout: core.completed_after_timeout.load(Ordering::Relaxed),
        result_unobserved: core.result_unobserved.load(Ordering::Relaxed),
        cancelled_before_start_total: core.cancelled_before_start_total.load(Ordering::Relaxed),
        cancelled_coop_total: core.cancelled_coop_total.load(Ordering::Relaxed),
        panicked_total: core.panicked_total.load(Ordering::Relaxed),
        worker_exit_total: core.worker_exit_total.load(Ordering::Relaxed),
        capacity_bytes_used,
        live_bytes_used,
        metadata_used_total: capacity_bytes_used.saturating_add(live_bytes_used),
        metadata_budget: s.metadata_budget,
        base_metadata_bytes: s.base_metadata_bytes,
        initial_queue_capacity_bytes: s.initial_queue_capacity_bytes,
        max_pending_tasks: s.max_pending_tasks,
        class_queue_depth: {
            // V4.0 §2.1：公开指标改由 Σ_w tag_len 在快照时锁内 O(k*w) 现算（与旧
            // 内联数组恒等：旧增减点与 tag_len 增减点一一对应），不在任何
            // submit/pop 热路径维护。
            let mut class_queue_depth = vec![0usize; s.k];
            for row in s.tag_len.iter().take(s.w) {
                for (c, &len) in row.iter().take(s.k).enumerate() {
                    class_queue_depth[c] += len as usize;
                }
            }
            class_queue_depth
        },
    }
}

#[cfg(test)]
mod pr_a_tests {
    use super::*;
    use crate::tiered_basin::{
        CancelKind, CloseMode, ClosePoolPolicy, Executor, SubmitOptions, WaitOutcome,
    };

    /// T-03：`try_extract` 非终态 None；Completed/Cancelled/Panicked/WorkerExit 四种
    /// 终态均 Some 且映射正确；`R` 仅交付一次（重复观察 Panicked 哨兵）；
    /// `wait_deadline` 绝不被改动。
    #[test]
    fn task_handle_try_extract_terminal_and_repeat_semantics() {
        // 非终态 → None
        let slot = Arc::new(TaskSlot::new(8, Weak::new(), CancelToken::new()));
        let handle = TaskHandle::<u32>::new(1, Arc::clone(&slot), true);
        assert!(handle.try_extract().is_none(), "非终态必须 None");
        {
            let mut inner = lock(&slot.mu);
            inner.wait_deadline = Some(Instant::now() + Duration::from_secs(3600));
        }

        // Completed：R 恰好交付一次；重复观察 Panicked 哨兵不改真实终态
        write_terminal_once(&slot, TaskOutcome::Completed, Some(Box::new(42u32)));
        assert_eq!(handle.try_extract(), Some(WaitOutcome::Completed(42)));
        assert_eq!(handle.try_extract(), Some(WaitOutcome::Panicked));
        assert_eq!(handle.outcome(), Some(TaskOutcome::Completed));
        assert!(lock(&slot.mu).wait_deadline.is_some(), "deadline 不被清除");

        // 其余三种终态：幂等 Some 且映射正确，wait_deadline 不动
        let cases = [
            (
                TaskOutcome::CancelledBeforeStart,
                WaitOutcome::<u32>::Cancelled(CancelKind::BeforeStart),
            ),
            (
                TaskOutcome::CancelledCooperative,
                WaitOutcome::<u32>::Cancelled(CancelKind::Cooperative),
            ),
            (TaskOutcome::Panicked, WaitOutcome::<u32>::Panicked),
            (TaskOutcome::WorkerExit, WaitOutcome::<u32>::WorkerExit),
        ];
        for (outcome, expected) in cases {
            let slot = Arc::new(TaskSlot::new(8, Weak::new(), CancelToken::new()));
            {
                let mut inner = lock(&slot.mu);
                inner.wait_deadline = Some(Instant::now() + Duration::from_secs(60));
            }
            let handle = TaskHandle::<u32>::new(2, slot.clone(), false);
            assert!(write_terminal_once(&slot, outcome, None));
            assert_eq!(handle.try_extract(), Some(expected.clone()));
            assert_eq!(
                handle.try_extract(),
                Some(expected),
                "非 Completed 终态幂等"
            );
            assert!(
                lock(&slot.mu).wait_deadline.is_some(),
                "try_extract 绝不改动 wait_deadline"
            );
        }
    }

    /// T-04：装箱后随机 submit/cancel/pop/close 下 `metrics_snapshot().class_queue_depth`
    /// 与 `Σ_w tag_len` 恒等；静态模式 `legacy_auto` 为 None、legacy 模式为 Some。
    #[test]
    #[allow(deprecated)] // legacy 模式装箱断言触及 deprecated 变体（gh-346 最小豁免）
    fn legacy_class_queue_depth_matches_tag_len_sum() {
        // 静态模式：装箱恒 None
        {
            let ex = mk_exec(1);
            let g = ex
                .core
                .sched_mu
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(g.legacy_auto.is_none(), "静态模式 legacy_auto 必须为 None");
            drop(g);
            ex.join();
        }
        // legacy 模式：装箱 Some（原 4.7KB 内联字段已移出 SchedState）
        {
            let ex = Executor::builder(2, 4)
                .mode(ExecutorMode::DynamicTierPlugin {
                    cfg: Default::default(),
                })
                .sticky_mode(StickyMode::BoundedStickyImmersion {
                    max_batch_q: 8,
                    max_slice_t: Duration::from_secs(60),
                })
                .fairness_dispatch_cap(Some(8))
                .close_pool_policy(ClosePoolPolicy::RetainIdle)
                .worker_count(1)
                .build()
                .expect("legacy config valid");
            let g = ex
                .core
                .sched_mu
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            assert!(g.legacy_auto.is_some(), "legacy 模式必须装箱 Some");
            drop(g);
            ex.join();
        }

        // 随机 submit/cancel/pop/close：同一锁区间内双视图恒等
        let ex = mk_exec(2);
        let assert_eq_locked = |ex: &Executor, i: u64| {
            let g = ex
                .core
                .sched_mu
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let m = metrics_snapshot_locked(&ex.core, &g);
            let mut manual = vec![0usize; g.k];
            for row in g.tag_len.iter().take(g.w) {
                for (c, &len) in row.iter().enumerate() {
                    manual[c] += len as usize;
                }
            }
            assert_eq!(m.class_queue_depth, manual, "双视图恒等（round {i}）");
        };
        let mut handles: Vec<TaskHandle<()>> = Vec::new();
        let mut rng: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        for i in 0..1000u64 {
            match next() % 5 {
                0..=2 => {
                    let class = (next() % 2) as u32;
                    let tier = (next() % 2) as u8;
                    let cancellable = next() % 2 == 0;
                    if let Ok(h) = ex.submit(SubmitItem {
                        options: SubmitOptions {
                            weight_tier: tier,
                            class_id: ex.class_id(class).expect("slot"),
                            cancellable,
                        },
                        handle: (),
                        job: |_, _| TaskExit::Completed(()),
                    }) {
                        handles.push(h);
                    }
                }
                3 if !handles.is_empty() => {
                    let idx = (next() as usize) % handles.len();
                    handles[idx].request_cancel();
                }
                _ => {} // pop 由 worker 并发完成，round 末校验恒等
            }
            if i % 10 == 0 {
                assert_eq_locked(&ex, i);
            }
        }
        assert_eq_locked(&ex, 1000);
        // close(Cancel) 摘除在队可取消任务后恒等保持
        assert!(ex.close(CloseMode::Cancel));
        assert_eq_locked(&ex, 1001);
        let core = Arc::clone(&ex.core); // join 消费外壳，先留 SharedCore 引用做收敛断言
        ex.join();
        // 收敛后归零
        let g = core.sched_mu.lock().unwrap_or_else(PoisonError::into_inner);
        let m = metrics_snapshot_locked(&core, &g);
        assert!(m.class_queue_depth.iter().all(|&d| d == 0));
        assert_eq!(m.pending_total, 0);
        assert_eq!(m.running_total, 0);
    }

    fn mk_exec(workers: usize) -> Executor {
        Executor::builder(2, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .worker_count(workers)
            .build()
            .expect("config valid")
    }
}

#[cfg(all(test, feature = "adaptive-policy"))]
mod adp_wiring_tests {
    use super::super::tests::ManualClock;
    use super::*;
    use crate::tiered_basin::{
        AdaptiveConfigError, AdaptiveModeState, BasinClock, ClassId, ClosePoolPolicy, ConfigError,
        DecisionReason, Executor, ExecutorBuilder, FallbackReason, StickyMode, SubmitItem,
        SubmitOptions, SuggestedAction, TieredBasinAdaptivePolicy, WaitOutcome,
    };

    struct ClockProxy(Arc<ManualClock>);

    impl BasinClock for ClockProxy {
        fn now(&self) -> Instant {
            self.0.current()
        }
    }

    fn policy(q_base: u32) -> TieredBasinAdaptivePolicy {
        TieredBasinAdaptivePolicy {
            q_ladder: vec![q_base, q_base * 2, q_base * 4],
            window_ns: 50_000_000,
            min_samples: 4,
            rise_backlog_permille: 600,
            down_backlog_permille: 200,
            min_idle_ratio_permille: 800,
            rise_streak: 1,
            down_streak: 1,
            cooldown_windows: 0,
            switch_budget_per_epoch: 4,
            epoch_windows: 16,
            ring_cap: 128,
        }
    }

    fn bounded_builder(workers: usize, q_base: u32) -> ExecutorBuilder {
        Executor::builder(2, 3)
            .sticky_mode(StickyMode::BoundedStickyImmersion {
                max_batch_q: q_base,
                max_slice_t: Duration::from_secs(60),
            })
            .fairness_dispatch_cap(Some(16))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .worker_count(workers)
    }

    fn unit_item(
        c: ClassId,
        tier: u8,
        job_id: u64,
    ) -> SubmitItem<(), impl FnOnce(CancelToken, ()) -> TaskExit<u64>> {
        SubmitItem {
            options: SubmitOptions {
                weight_tier: tier,
                class_id: c,
                cancellable: true,
            },
            handle: (),
            job: move |_, _| TaskExit::Completed(job_id),
        }
    }

    fn poll_until(what: &str, mut cond: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !cond() {
            assert!(Instant::now() < deadline, "bounded poll timed out: {what}");
            std::thread::yield_now();
        }
    }

    fn assert_open_window_conservation(records: &[crate::tiered_basin::DecisionRecord]) {
        let mut prev_backlog = 0i128;
        let mut non_flush = 0usize;
        for rec in records.iter().filter(|r| !r.close_flush) {
            non_flush += 1;
            let expected = prev_backlog + i128::from(rec.win_arrivals) - i128::from(rec.win_pops);
            assert_eq!(
                i128::from(rec.backlog_now),
                expected,
                "T-32 conservation failed at seq {}: backlog_end == backlog_start + arrivals - pops",
                rec.seq
            );
            assert!(rec.backlog_now as i128 >= 0);
            prev_backlog = expected;
        }
        assert!(non_flush > 0, "expected at least one closed Open window");
    }

    // T-39
    #[test]
    fn prb_builder_rejects_adaptive_with_legacy_or_bad_cap() {
        let p = policy(4);
        assert_eq!(p.validate(4, false, true, Some(16)), Ok(()));
        assert_eq!(
            p.validate(4, true, true, Some(16)),
            Err(AdaptiveConfigError::ConflictWithLegacy)
        );
        assert_eq!(
            p.validate(4, false, false, Some(16)),
            Err(AdaptiveConfigError::RequiresBoundedSticky)
        );
        assert_eq!(
            p.validate(4, false, true, None),
            Err(AdaptiveConfigError::RequiresFairnessCap)
        );

        // 正面对照：合法配置可 build
        let ok = bounded_builder(1, 4)
            .adaptive_policy(p.clone())
            .build()
            .expect("valid adaptive policy must build");
        ok.join();

        // legacy DynamicTierPlugin 冲突 -> InvalidAutoTierConfig
        #[allow(deprecated)]
        let legacy = Executor::builder(2, 4)
            .mode(ExecutorMode::DynamicTierPlugin {
                cfg: crate::tiered_basin::AutoTierConfig::default(),
            })
            .sticky_mode(StickyMode::BoundedStickyImmersion {
                max_batch_q: 4,
                max_slice_t: Duration::from_secs(60),
            })
            .fairness_dispatch_cap(Some(16))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .worker_count(1)
            .adaptive_policy(p.clone())
            .build()
            .unwrap_err();
        assert_eq!(legacy, ConfigError::InvalidAutoTierConfig);

        // 非 BoundedStickyImmersion -> InvalidStickyBatch
        let non_sticky = bounded_builder(1, 4)
            .sticky_mode(StickyMode::StickyFIFO)
            .adaptive_policy(p.clone())
            .build()
            .unwrap_err();
        assert_eq!(non_sticky, ConfigError::InvalidStickyBatch);

        // fairness cap None / Some(0) -> InvalidFairnessCap
        let no_cap = bounded_builder(1, 4)
            .fairness_dispatch_cap(None)
            .adaptive_policy(p.clone())
            .build()
            .unwrap_err();
        assert_eq!(no_cap, ConfigError::InvalidFairnessCap);
        let zero_cap = bounded_builder(1, 4)
            .fairness_dispatch_cap(Some(0))
            .adaptive_policy(p.clone())
            .build()
            .unwrap_err();
        assert_eq!(zero_cap, ConfigError::InvalidFairnessCap);

        // 阶梯非法（首项 != q_base、非严格递增、超 q_base*64）-> InvalidStickyBatch
        for ladder in [
            vec![8, 16],
            vec![4, 4, 8],
            vec![4, 16, 8],
            vec![4, 4 * 64 + 1],
        ] {
            let mut bad = p.clone();
            bad.q_ladder = ladder;
            assert!(matches!(
                bad.validate(4, false, true, Some(16)),
                Err(AdaptiveConfigError::Invalid(msg)) if !msg.is_empty()
            ));
            let err = bounded_builder(1, 4)
                .adaptive_policy(bad)
                .build()
                .unwrap_err();
            assert_eq!(err, ConfigError::InvalidStickyBatch);
        }

        // 其它数值域非法 -> InvalidAutoTierConfig
        let mut bad_window = p.clone();
        bad_window.window_ns = 0;
        assert!(matches!(
            bad_window.validate(4, false, true, Some(16)),
            Err(AdaptiveConfigError::Invalid(_))
        ));
        let err = bounded_builder(1, 4)
            .adaptive_policy(bad_window)
            .build()
            .unwrap_err();
        assert_eq!(err, ConfigError::InvalidAutoTierConfig);

        let mut bad_permille = p;
        bad_permille.down_backlog_permille = 600;
        bad_permille.rise_backlog_permille = 600;
        assert_eq!(
            bounded_builder(1, 4)
                .adaptive_policy(bad_permille)
                .build()
                .unwrap_err(),
            ConfigError::InvalidAutoTierConfig
        );
    }

    // T-40
    #[test]
    fn shadow_w1_deterministic_trace_identical_sequence_outcome_and_budget() {
        type MetricSummary = (
            usize,
            usize,
            usize,
            u64,
            u64,
            u64,
            u64,
            u64,
            usize,
            u64,
            u64,
            Vec<usize>,
        );
        struct RunOut {
            order: Vec<u64>,
            outcomes: Vec<Option<TaskOutcome>>,
            metrics_tuple: MetricSummary,
            sticky: (u32, Duration, Option<u64>),
            shadow_q_suggestions_seen: bool,
        }

        let run = |with_shadow: bool| -> RunOut {
            let gate = Arc::new((Mutex::new(false), Condvar::new()));
            let gate_job = Arc::clone(&gate);
            let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
            let order = Arc::new(Mutex::new(Vec::<u64>::new()));
            let order_job = Arc::clone(&order);

            let mut builder = bounded_builder(1, 4).fairness_dispatch_cap(Some(8));
            if with_shadow {
                let mut p = policy(4);
                p.window_ns = 2_000_000; // 2ms：让 shadow 在跑批期间真实闭合多个窗口
                p.ring_cap = 512;
                builder = builder.adaptive_policy(p);
            }
            let ex = builder.build().expect("build");
            let c0 = ex.class_id(0).expect("class 0");
            let c1 = ex.class_id(1).expect("class 1");
            let classes = [c0, c1];

            // 先导阻塞任务：占住唯一 worker 的 inflight，直到外部 Condvar 闸门放行
            let blocker = ex
                .submit(SubmitItem {
                    options: SubmitOptions {
                        weight_tier: 0,
                        class_id: c0,
                        cancellable: false,
                    },
                    handle: 0u64,
                    job: move |_, id: u64| {
                        started_tx.send(()).ok();
                        let (m, cv) = &*gate_job;
                        let mut g = m.lock().unwrap_or_else(PoisonError::into_inner);
                        let deadline = Instant::now() + Duration::from_secs(5);
                        while !*g {
                            let (g2, _) = cv
                                .wait_timeout(g, Duration::from_millis(50))
                                .unwrap_or_else(PoisonError::into_inner);
                            g = g2;
                            assert!(Instant::now() < deadline, "lead gate timeout");
                        }
                        TaskExit::Completed(id)
                    },
                })
                .expect("submit blocker");
            started_rx
                .recv_timeout(Duration::from_secs(3))
                .expect("blocker claimed by worker");

            let mut handles = vec![blocker];
            for i in 1..=40u64 {
                let c = classes[(i as usize * 5) % 2];
                let tier = ((i * 7) % 3) as u8;
                let order_iter = Arc::clone(&order_job);
                let h = ex
                    .submit(SubmitItem {
                        options: SubmitOptions {
                            weight_tier: tier,
                            class_id: c,
                            cancellable: true,
                        },
                        handle: i,
                        job: move |_, id: u64| {
                            order_iter
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .push(id);
                            TaskExit::Completed(id)
                        },
                    })
                    .expect("submit trace item");
                handles.push(h);
            }
            // 确定性取消其中 3 个未开始任务（终态与完成序列更有区分度）
            for idx in [3usize, 17, 29] {
                assert!(handles[idx].request_cancel());
            }
            // 闸门未开前队列积压必须恰为 40（shadow 未干扰入队）
            assert_eq!(ex.metrics_snapshot().pending_total, 40);
            assert_eq!(ex.metrics_snapshot().inflight_count, 1);

            let mid_sticky = {
                let g = lock(&ex.core.sched_mu);
                (g.sticky.q_limit, g.sticky.t_limit, g.fairness_cap)
            };
            assert_eq!(mid_sticky, (4, Duration::from_secs(60), Some(8)));

            // 放开先导 Condvar 闸门
            {
                let mut g = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
                *g = true;
                gate.1.notify_all();
            }

            // 有界等待调度账本静止（终态可见 ≠ running_total 已扣）
            {
                let mut g = lock(&ex.core.sched_mu);
                let deadline = Instant::now() + Duration::from_secs(5);
                while !quiescent_locked(&g) {
                    let rem = deadline.saturating_duration_since(Instant::now());
                    assert!(!rem.is_zero(), "quiescence timeout");
                    let (g2, _) = ex
                        .core
                        .cv_sched
                        .wait_timeout(g, rem)
                        .unwrap_or_else(PoisonError::into_inner);
                    g = g2;
                }
            }

            let metrics_tuple = {
                let m = ex.metrics_snapshot();
                (
                    m.pending_total,
                    m.running_total,
                    m.inflight_count,
                    m.completed_total,
                    m.completed_after_timeout,
                    m.cancelled_before_start_total,
                    m.cancelled_coop_total,
                    m.panicked_total,
                    m.capacity_bytes_used,
                    m.basin_switches,
                    m.since_last_floor_pop,
                    m.class_queue_depth.clone(),
                )
            };
            let end_sticky = {
                let g = lock(&ex.core.sched_mu);
                (g.sticky.q_limit, g.sticky.t_limit, g.fairness_cap)
            };
            assert_eq!(end_sticky, (4, Duration::from_secs(60), Some(8)));

            let outcomes: Vec<Option<TaskOutcome>> = handles.iter().map(|h| h.outcome()).collect();
            // 先 close 保证 close_flush 落账再取日志
            assert!(ex.close(CloseMode::Drain));
            let shadow_q_suggestions_seen = ex.adaptive_policy_log_stats().0 > 0;
            if with_shadow {
                let snap = ex.adaptive_policy_snapshot();
                assert!(
                    [4, 8, 16].contains(&snap.q_suggested),
                    "shadow 建议档位仍基于 q_ladder"
                );
            } else {
                assert_eq!(ex.adaptive_policy_snapshot().q_suggested, 0);
                assert_eq!(ex.adaptive_policy_log_stats(), (0, 0));
            }
            let report = ex.join();
            assert_eq!(report.panicked_total, 0);
            assert_eq!(report.worker_exit_total, 0);

            // 用 handles 的 task_id 与 closure 记录对照（blocker 的 order 单独记录验证）
            let mut full_order = Vec::new();
            full_order.push(0u64);
            full_order.extend_from_slice(&order.lock().unwrap_or_else(PoisonError::into_inner));
            assert_eq!(
                full_order.len(),
                38,
                "1 blocker + 37 non-cancelled trace tasks"
            );
            let mut sorted = full_order.clone();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), 38, "零丢零重");

            // 从 slot outcome 复核 handle outcome 未丢（handles 未消费，outcome 仍为 Completed）
            assert_eq!(
                outcomes
                    .iter()
                    .filter(|o| **o == Some(TaskOutcome::Completed))
                    .count(),
                38
            );
            assert_eq!(
                outcomes
                    .iter()
                    .filter(|o| **o == Some(TaskOutcome::CancelledBeforeStart))
                    .count(),
                3
            );

            RunOut {
                order: full_order,
                outcomes,
                metrics_tuple,
                sticky: end_sticky,
                shadow_q_suggestions_seen,
            }
        };

        let static_out = run(false);
        let shadow_out = run(true);
        assert_eq!(static_out.sticky, shadow_out.sticky);
        assert_eq!(
            static_out.order, shadow_out.order,
            "W=1 选中 task_id 顺序必须逐项相等"
        );
        assert_eq!(
            static_out.outcomes, shadow_out.outcomes,
            "outcome() 序列必须逐项相等"
        );
        assert_eq!(
            static_out.metrics_tuple, shadow_out.metrics_tuple,
            "预算/统计账本必须逐项相等"
        );
        assert!(shadow_out.shadow_q_suggestions_seen);
        assert!(!static_out.shadow_q_suggestions_seen);
    }

    // T-44
    #[test]
    fn shadow_counter_saturation_and_overflow_enter_latched_fallback() {
        let clock = ManualClock::new();
        let mut p = policy(4);
        p.window_ns = 1_000_000_000; // 1s 手动时钟控制
        p.ring_cap = 32;
        let ex = bounded_builder(1, 4)
            .with_clock(ClockProxy(Arc::clone(&clock)))
            .adaptive_policy(p)
            .build()
            .expect("build");
        let c0 = ex.class_id(0).expect("class 0");

        assert_eq!(
            ex.adaptive_policy_snapshot().mode_state,
            AdaptiveModeState::Observing
        );
        {
            let mut g = lock(&ex.core.sched_mu);
            g.next_enqueue_seq = u64::MAX;
        }
        let h = ex
            .submit(unit_item(c0, 0, 1))
            .expect("submit at saturation boundary");
        let snap = ex.adaptive_policy_snapshot();
        assert_eq!(snap.mode_state, AdaptiveModeState::FallbackLatched);
        assert_eq!(
            snap.first_fallback_reason,
            Some(FallbackReason::SeqSaturated)
        );

        // 后续多窗推进：全部 Hold/FallbackLatched，首因不变、计数器不推进、序号不回绕
        for i in 0..3u32 {
            clock.advance(Duration::from_secs(1));
            let _extra = ex
                .submit(unit_item(c0, 0, 100 + u64::from(i)))
                .expect("submit");
            let expected_total = u64::from(i + 1);
            poll_until("window closes after fallback", || {
                ex.adaptive_policy_log_stats().0 >= expected_total
            });
            let recs = ex.adaptive_policy_decisions(32);
            let non_flush: Vec<_> = recs.iter().filter(|r| !r.close_flush).collect();
            assert_eq!(non_flush.len() as u64, expected_total.min(32));
            for r in &non_flush {
                assert_eq!(r.action, SuggestedAction::Hold);
                assert_eq!(r.reason, DecisionReason::FallbackLatched);
                assert_eq!(r.cur_idx, 0);
                assert_eq!(r.q_suggested, 4);
            }
            let s = ex.adaptive_policy_snapshot();
            assert_eq!(s.mode_state, AdaptiveModeState::FallbackLatched);
            assert_eq!(s.first_fallback_reason, Some(FallbackReason::SeqSaturated));
            assert_eq!(s.cur_idx, 0);
        }
        {
            let g = lock(&ex.core.sched_mu);
            assert_eq!(g.next_enqueue_seq, u64::MAX, "序号饱和不得回绕");
            assert!(g.adp.as_ref().is_some());
        }
        let _ = h.wait_timeout(Duration::from_secs(3));
        ex.join();

        // 窗口计数 checked_add 溢出独立触发 CounterOverflow 首因
        let clock2 = ManualClock::new();
        let mut p2 = policy(4);
        p2.window_ns = 60_000_000_000;
        let ex2 = bounded_builder(1, 4)
            .with_clock(ClockProxy(Arc::clone(&clock2)))
            .adaptive_policy(p2)
            .build()
            .expect("build 2");
        {
            let mut g = lock(&ex2.core.sched_mu);
            g.adp.as_mut().expect("adp configured").win_arrivals = u64::MAX;
        }
        let c0_2 = ex2.class_id(0).expect("class 0");
        let _h2 = ex2.submit(unit_item(c0_2, 0, 1)).expect("submit overflow");
        let s2 = ex2.adaptive_policy_snapshot();
        assert_eq!(s2.mode_state, AdaptiveModeState::FallbackLatched);
        assert_eq!(
            s2.first_fallback_reason,
            Some(FallbackReason::CounterOverflow)
        );
        ex2.join();
    }

    // T-32 真实积压守恒补强 + sticky.q_limit 运行期恒不变（内部字段显式断言）
    #[test]
    fn shadow_sticky_q_limit_invariant_and_real_backlog_conservation() {
        let clock = ManualClock::new();
        let mut p = policy(4);
        p.window_ns = 20_000_000; // 20ms
        p.ring_cap = 256;
        p.q_ladder = vec![4, 8, 16];
        let ex = bounded_builder(4, 4)
            .max_pending_tasks(128)
            .with_clock(ClockProxy(Arc::clone(&clock)))
            .adaptive_policy(p)
            .build()
            .expect("build");
        let c0 = ex.class_id(0).expect("class 0");
        let c1 = ex.class_id(1).expect("class 1");
        let classes = [c0, c1];
        let mut handles = Vec::new();

        for round in 0..12u64 {
            clock.advance(Duration::from_millis(20));
            for j in 0..12u64 {
                let i = round * 12 + j;
                let h = ex
                    .submit(SubmitItem {
                        options: SubmitOptions {
                            weight_tier: ((i % 3) as u8),
                            class_id: classes[(i % 2) as usize],
                            cancellable: false,
                        },
                        handle: i,
                        job: |_, v: u64| {
                            std::thread::sleep(Duration::from_micros(200));
                            TaskExit::Completed(v * 3)
                        },
                    })
                    .expect("submit load");
                handles.push(h);
            }
            // 每次推进后让 worker 有机会闭合窗口，同时核对内部 sticky 不变
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                {
                    let g = lock(&ex.core.sched_mu);
                    assert_eq!(g.sticky.q_limit, 4, "shadow 绝不改 sticky.q_limit");
                    assert_eq!(g.sticky.t_limit, Duration::from_secs(60));
                    assert_eq!(g.fairness_cap, Some(16));
                    assert!(g.adp.is_some());
                }
                if ex.adaptive_policy_log_stats().0 > round {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "window did not close in round {round}"
                );
                std::thread::yield_now();
            }
        }
        for (idx, h) in handles.into_iter().enumerate() {
            assert_eq!(
                h.wait_timeout(Duration::from_secs(5)),
                WaitOutcome::Completed(idx as u64 * 3)
            );
        }
        // 等待积分/窗口收尾：关闭前再推进 20ms 使最后一个窗口也在 Open 态闭合
        clock.advance(Duration::from_millis(20));
        poll_until("open windows closed", || {
            ex.adaptive_policy_log_stats().0 >= 12
        });
        {
            let g = lock(&ex.core.sched_mu);
            assert_eq!(g.sticky.q_limit, 4);
            assert_eq!(g.sticky.t_limit, Duration::from_secs(60));
        }
        let recs = ex.adaptive_policy_decisions(256);
        assert_open_window_conservation(&recs);
        ex.join();
    }

    // T-43 内部精确账本佐证：WorkerExitGuard 在改 inflight/workers_alive 前积分（含 panic unwind）
    #[test]
    fn shadow_worker_exit_guard_panic_unwind_settles_before_ledger_drop() {
        let clock = ManualClock::new();
        let mut p = policy(4);
        p.window_ns = 10_000_000_000; // 10s：测试期间不自动闭窗，纯看积分账本
        p.q_ladder = vec![4];
        let init_parks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hook_gate = Arc::new((Mutex::new(false), Condvar::new()));
        let hook_gate_inner = Arc::clone(&hook_gate);
        let (hook_hit_tx, hook_hit_rx) = std::sync::mpsc::channel::<u64>();

        let ex = bounded_builder(2, 4)
            .with_clock(ClockProxy(Arc::clone(&clock)))
            .adaptive_policy(p)
            .build()
            .expect("build");
        {
            let mut hooks = lock(&ex.core.test_hooks);
            let cnt = Arc::clone(&init_parks);
            hooks.before_cv_wait = Some(Arc::new(move || {
                cnt.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }));
            hooks.after_claim_before_job = Some(Arc::new(move |task_id| {
                // 只对首任务在 inflight 已写入后触发 worker 级 unwind（非闭包内 catch_unwind）
                if task_id == 1 {
                    hook_hit_tx.send(task_id).ok();
                    let (m, cv) = &*hook_gate_inner;
                    let mut g = m.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*g {
                        let (g2, _) = cv
                            .wait_timeout(g, Duration::from_millis(50))
                            .unwrap_or_else(PoisonError::into_inner);
                        g = g2;
                    }
                    panic!("inject worker_main unwind for WorkerExitGuard");
                }
            }));
        }

        // 等两个 worker 都进入过 cv 等待区（账本在 t0 已结算过一次）
        // worker 在 build() 时已启动，可能在本测试后装的 before_cv_wait hook 生效前
        // 就已睡进 cv；周期 cv_sched.notify_all() 唤醒它们在空队列下回环顶再进 cv
        // （clock 为手动时钟未推进，dt=0 不改变窗口与账本），使其必然调到 hook。
        {
            let start = Instant::now();
            while init_parks.load(std::sync::atomic::Ordering::SeqCst) < 2 {
                assert!(
                    start.elapsed() < Duration::from_secs(20),
                    "two workers parked at t0 timed out"
                );
                ex.core.cv_sched.notify_all();
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        assert_eq!(ex.metrics_snapshot().workers_alive, 2);

        let c0 = ex.class_id(0).expect("class 0");
        let h = ex.submit(unit_item(c0, 0, 1)).expect("submit target task");
        assert_eq!(
            hook_hit_rx
                .recv_timeout(Duration::from_secs(3))
                .expect("hook reached on task 1"),
            1
        );

        // 手动时钟推进 400ms：worker 0 仍持 inflight（busy 含它、workers_alive 仍含它）
        clock.advance(Duration::from_millis(400));
        {
            let mut g = hook_gate.0.lock().unwrap_or_else(PoisonError::into_inner);
            *g = true;
            hook_gate.1.notify_all();
        }

        // 等 worker 0 完成 WorkerExitGuard 退出且账本扣减完成
        poll_until("worker 0 exit guard completed", || {
            let m = ex.metrics_snapshot();
            m.workers_alive == 1 && m.crashed_workers >= 1 && m.inflight_count == 0
        });
        assert_eq!(h.outcome(), Some(TaskOutcome::WorkerExit));
        {
            let g = lock(&ex.core.sched_mu);
            let a = g.adp.as_ref().expect("adp");
            assert!(
                !a.ledger.util_invalid,
                "busy/live 账本必须一致（先结算后改账本）"
            );
            assert_eq!(
                a.ledger.live_ns_total, 800_000_000,
                "dt=0.4s × workers_alive(2)：退出 worker 在本次退出积分窗口内仍计 live"
            );
            assert_eq!(
                a.ledger.busy_ns_total, 400_000_000,
                "dt=0.4s × busy(1)：退出前仍持有 inflight 的 worker 计 busy"
            );
        }

        // 再推进 100ms 后正常 Drain 关闭：余下 1 个 worker 经 WorkerExitGuard 正常退出结算
        clock.advance(Duration::from_millis(100));
        ex.close(CloseMode::Drain);
        let core_ref = Arc::clone(&ex.core);
        ex.join();
        let g_guard = lock(&core_ref.sched_mu);
        let a = g_guard.adp.as_ref().expect("adp");
        assert_eq!(g_guard.workers_alive, 0);
        assert_eq!(
            a.ledger.live_ns_total, 900_000_000,
            "第二段 dt=0.1s × workers_alive(1)，绝无退出后虚增 live"
        );
        assert_eq!(a.ledger.busy_ns_total, 400_000_000);
        assert!(!a.ledger.util_invalid);
    }
}
/// base-fix（候选 A+B：几何扩容 + 锁外预构建槽位）的内部不变量测试。
/// 集成测试只能看公开 metrics；这里在 `sched_mu` 锁内直接核对账本与物理队列。
#[cfg(test)]
mod basefix_tests {
    use super::*;
    use crate::tiered_basin::{ClosePoolPolicy, Executor, SubmitOptions, WaitOutcome};

    fn basin_builder(w: u8, k: u32, workers: usize) -> crate::tiered_basin::ExecutorBuilder {
        Executor::builder(k, w)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(None)
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .worker_count(workers)
            .initial_queue_capacity_per_bucket(16)
            .metadata_budget(8 * 1024 * 1024)
    }

    /// 账实相符 invariant：tag_len == 物理 len、accounted == 真实 capacity、
    /// capacity_bytes_used == Σ capacity×env（多退少补恒等）、空行 mask 必须清零。
    fn assert_queue_invariants_locked(s: &SchedState) {
        let env_bytes = std::mem::size_of::<Envelope>();
        let mut total_cap_bytes = 0usize;
        for t in 0..s.w {
            for c in 0..s.k {
                assert_eq!(
                    s.tag_len[t][c] as usize,
                    s.queues[t][c].len(),
                    "tag_len 必须与队列物理 len() 恒等"
                );
                total_cap_bytes = total_cap_bytes
                    .saturating_add(s.queues[t][c].capacity().saturating_mul(env_bytes));
                assert_eq!(
                    s.accounted_capacity[t][c],
                    s.queues[t][c].capacity(),
                    "accounted 必须与真实 capacity() 同步"
                );
            }
            if s.tag_len[t].iter().take(s.k).all(|&l| l == 0) {
                assert_eq!(s.tag_mask[t], 0, "空行 tag_mask 必须清零");
            }
        }
        assert_eq!(
            s.capacity_bytes_used, total_cap_bytes,
            "capacity_bytes_used 必须等于真实物理容量字节（账实相符）"
        );
        if s.tier_mask == 0 {
            assert!(
                s.tag_mask.iter().all(|&m| m == 0),
                "tier_mask==0 时所有行 tag_mask 必须为零"
            );
        } else {
            for t in 0..s.w {
                if s.tag_mask[t] != 0 {
                    assert!(
                        s.tier_mask & (1u64 << t) != 0,
                        "行非空则 tier_mask 位必置位"
                    );
                }
            }
        }
    }

    fn wait_all_completed<R: 'static + std::fmt::Debug>(handles: Vec<TaskHandle<R>>) -> usize {
        let mut done = 0usize;
        for h in handles {
            match h.wait_timeout(Duration::from_secs(10)) {
                WaitOutcome::Completed(_) => done += 1,
                other => panic!("任务未按预期完成: {other:?}"),
            }
        }
        done
    }

    /// 终态可见 ≠ 调度账本已落账（bf04 同款末窗，6d49590 预注册修法）：worker 写
    /// 终态（wait 返回 Completed）后仍可能在锁外短暂持有末个槽位，live 账要等
    /// `TaskSlot::drop` 才退——紧跟 wait 的立即断言在负载下假红（实测 144 = 1 个
    /// ZST 槽位残留）。用有界轮询替代，与 `tests/tiered_basin_basefix.rs` 的
    /// `wait_live_zero` 同一窗口语义。
    fn wait_live_zero(ex: &crate::tiered_basin::Executor) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while ex.metrics_snapshot().live_bytes_used != 0 {
            assert!(
                std::time::Instant::now() < deadline,
                "live 账未在 5s 内归零（预算泄漏）"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn make_item(
        c0: crate::tiered_basin::ClassId,
        handle: usize,
    ) -> SubmitItem<usize, impl FnOnce(CancelToken, usize) -> TaskExit<usize> + Send + 'static>
    {
        SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: c0,
                cancellable: true,
            },
            handle,
            job: |_tok: CancelToken, v: usize| TaskExit::Completed(v),
        }
    }

    #[test]
    fn basefix_queue_invariants_across_geometric_growth() {
        let ex = basin_builder(1, 1, 1).build().expect("build");
        let c0 = ex.class_id(0).expect("slot 0");
        let mut prev_cap = 0usize;
        let mut cum_completed = 0usize;
        for round in 1..=4usize {
            let n = 64 * round;
            let items: Vec<_> = (0..n).map(|i| make_item(c0, i)).collect();
            let receipt = ex.submit_batch(items).expect("batch must be admitted");
            assert_eq!(receipt.len(), n);
            // 中途观察点：几何预留绝不冲破 metadata_budget
            let m_mid = ex.metrics_snapshot();
            assert!(m_mid.metadata_used_total <= m_mid.metadata_budget);
            assert_eq!(wait_all_completed(receipt.handles), n);
            // 终态可见 ≠ 调度账本已落账（bf04 同款末窗）：worker 写终态后仍可能在
            // 锁外短暂持有末个槽位，live 账在 TaskSlot::drop 才退——立即断言在负载
            // 下假红（实测 144 = 1 个 ZST 槽位残留），改有界轮询与 bf04 对齐。
            wait_live_zero(&ex);
            let m = ex.metrics_snapshot();
            assert_eq!(m.live_bytes_used, 0, "live 账必须全额退回");
            assert_eq!(m.pending_total, 0);
            cum_completed += n;
            assert_eq!(m.completed_total as usize, cum_completed);
            {
                let g = lock(&ex.core.sched_mu);
                assert_queue_invariants_locked(&g);
                let cap = g.queues[0][0].capacity();
                assert!(cap >= 16);
                assert!(cap >= prev_cap, "容量只增不减");
                if round == 1 {
                    assert!(cap >= 64, "首批 64 > 初始 16 必须触发几何扩容");
                }
                prev_cap = cap;
            }
        }
        let _ = ex.join();
    }

    #[test]
    fn basefix_single_submit_growth_path_invariants() {
        let ex = basin_builder(1, 1, 1).build().expect("build");
        let c0 = ex.class_id(0).expect("slot 0");
        // 先用闸门闭包卡住唯一的 worker（worker=1），确保后续 20 个单任务全部真实排队
        // 而不会被 worker 抢先消费导致 len 达不到 16（Linux 快 worker 曾偶发此测试假红）。
        let gate = Arc::new((std::sync::Mutex::new(false), std::sync::Condvar::new()));
        let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gate_job = Arc::clone(&gate);
        let started_job = Arc::clone(&started);
        let mut handles = Vec::new();
        handles.push(
            ex.submit(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: c0,
                    cancellable: true,
                },
                handle: 0usize,
                job: move |_tok: CancelToken, _v: usize| {
                    started_job.store(true, std::sync::atomic::Ordering::Release);
                    let mut g = gate_job.0.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*g {
                        let (ng, timeout) = gate_job
                            .1
                            .wait_timeout(g, Duration::from_millis(200))
                            .unwrap_or_else(PoisonError::into_inner);
                        g = ng;
                        if timeout.timed_out() {
                            break;
                        }
                    }
                    TaskExit::Completed(0usize)
                },
            })
            .expect("submit gate task"),
        );
        let start_wait = Instant::now();
        while !started.load(std::sync::atomic::Ordering::Acquire) {
            assert!(
                start_wait.elapsed() < Duration::from_secs(5),
                "gate task did not start"
            );
            std::thread::yield_now();
        }
        // worker 已被闸门卡住：20 个单任务不等待压入，len 必达 21 > 16 → 单任务路径几何扩容
        for i in 0..20usize {
            handles.push(ex.submit(make_item(c0, i)).expect("single submit"));
        }
        let m_mid = ex.metrics_snapshot();
        assert!(m_mid.metadata_used_total <= m_mid.metadata_budget);
        {
            let g = lock(&ex.core.sched_mu);
            assert_queue_invariants_locked(&g);
            assert_eq!(g.queues[0][0].len(), 20);
            assert!(g.queues[0][0].capacity() >= 20, "单任务路径必须几何扩容");
        }
        {
            let mut guard = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
            *guard = true;
            gate.1.notify_all();
        }
        assert_eq!(wait_all_completed(handles), 21);
        let start_live = Instant::now();
        while ex.metrics_snapshot().live_bytes_used != 0 {
            assert!(
                start_live.elapsed() < Duration::from_secs(5),
                "live_bytes_used did not drain to 0"
            );
            std::thread::yield_now();
        }
        let _ = ex.join();
    }

    #[test]
    fn basefix_single_reject_leaves_budget_account_untouched() {
        let env_bytes = std::mem::size_of::<Envelope>();
        let init_cap_bytes = 16usize * env_bytes;
        // 恰好只容初始容量（零 live 余量）→ 任何提交都应被 Phase A 拒绝
        let ex = basin_builder(1, 1, 1)
            .metadata_budget(init_cap_bytes)
            .build()
            .expect("build");
        let c0 = ex.class_id(0).expect("slot 0");
        let err = ex
            .submit(make_item(c0, 7))
            .expect_err("zero live headroom must reject");
        assert!(matches!(
            err.kind(),
            SubmitErrorKind::MetadataBudgetExhausted { .. }
        ));
        let item = err.into_item();
        assert_eq!(item.handle, 7, "拒绝必须原封退回原始 item");
        drop(item);
        let m = ex.metrics_snapshot();
        assert_eq!(
            m.live_bytes_used, 0,
            "拒绝路径预构建骨架 drop 不得动预算账（budget_charged=false）"
        );
        assert_eq!(m.capacity_bytes_used, init_cap_bytes, "拒绝不得改容量账");
        assert_eq!(m.pending_total, 0);
        {
            let g = lock(&ex.core.sched_mu);
            assert_queue_invariants_locked(&g);
        }
        let _ = ex.join();
    }

    /// C-1 回归（审查 2026-12-26）：多桶（k=2）同时几何扩容不得互相透支同一笔剩余
    /// 预算。零基线容量 + 紧预算（meta_cost + 8×env）：Phase A 证明 2 任务批次真实
    /// 需求（2env + meta_cost）可容，修复前 buggy 版本两桶各自按未扣除前桶增量的
    /// 陈旧 `capacity_bytes_used` 计算几何目标，双桶 8+8 槽叠加超出 8 槽配额，
    /// 尾部复核误拒 `MetadataBudgetExhausted` 且拒绝后 `metadata_used_total > budget`；
    /// 修复后两遍法按总配额分配（7+1 槽），批次必须被接纳。
    #[test]
    fn basefix_multibucket_geometric_no_false_reject() {
        let env_bytes = std::mem::size_of::<Envelope>();
        let job = |_tok: CancelToken, v: usize| TaskExit::Completed(v);
        let charge = std::mem::size_of_val(&job) + SLOT_META_OVERHEAD_BYTES;
        let meta_cost = 2 * charge;
        let budget = meta_cost + 8 * env_bytes;
        let ex = basin_builder(1, 2, 1)
            .initial_queue_capacity_per_bucket(0)
            .metadata_budget(budget)
            .build()
            .expect("build");
        let c0 = ex.class_id(0).expect("c0");
        let c1 = ex.class_id(1).expect("c1");
        let items = vec![
            SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: c0,
                    cancellable: true,
                },
                handle: 0usize,
                job,
            },
            SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: c1,
                    cancellable: true,
                },
                handle: 1usize,
                job,
            },
        ];
        let receipt = ex
            .submit_batch(items)
            .expect("多桶小批次必须被接纳（C-1 误拒回归：真实需求在预算内）");
        assert_eq!(receipt.len(), 2);
        assert_eq!(wait_all_completed(receipt.handles), 2);
        // 终态可观察 ≠ 结算落账：与兄弟测试同款有界轮询（CI flake，PR #357 同族）。
        wait_live_zero(&ex);
        let m = ex.metrics_snapshot();
        assert_eq!(m.live_bytes_used, 0, "live 账必须全额退回");
        assert!(m.metadata_used_total <= m.metadata_budget, "账面不得超预算");
        {
            let g = lock(&ex.core.sched_mu);
            assert_queue_invariants_locked(&g);
            // 总几何增长被本批配额精确约束：两桶目标 7+1 = 8 槽（预算允许的全部配额）
            assert_eq!(
                g.capacity_bytes_used,
                8 * env_bytes,
                "两桶几何目标之和必须恰好等于预算配额，不得互相透支"
            );
        }
        let _ = ex.join();
    }

    /// C-1 配套：真实需求确实超预算的多桶批次必须被拒，且拒绝后（零物理扩容残留）
    /// 公开指标不得超预算、账实相符、后续小额提交仍正常。
    #[test]
    fn basefix_multibucket_true_over_budget_reject_clean_state() {
        let env_bytes = std::mem::size_of::<Envelope>();
        let job = |_tok: CancelToken, v: usize| TaskExit::Completed(v);
        let charge = std::mem::size_of_val(&job) + SLOT_META_OVERHEAD_BYTES;
        // 预算恰差 1 字节装不下真实需求（est=2env + meta=2charge）→ Phase A 确定性拒绝
        let budget = 2 * charge + 2 * env_bytes - 1;
        let ex = basin_builder(1, 2, 1)
            .initial_queue_capacity_per_bucket(0)
            .metadata_budget(budget)
            .build()
            .expect("build");
        let c0 = ex.class_id(0).expect("c0");
        let c1 = ex.class_id(1).expect("c1");
        let items = vec![
            SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: c0,
                    cancellable: true,
                },
                handle: 0usize,
                job,
            },
            SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: c1,
                    cancellable: true,
                },
                handle: 1usize,
                job,
            },
        ];
        let err = ex.submit_batch(items).expect_err("真实需求超预算必须拒绝");
        assert!(matches!(
            err.kind(),
            SubmitErrorKind::MetadataBudgetExhausted { .. }
        ));
        drop(err);
        let m = ex.metrics_snapshot();
        assert_eq!(m.live_bytes_used, 0);
        assert_eq!(m.capacity_bytes_used, 0, "拒绝不得留下任何物理扩容残留");
        assert!(
            m.metadata_used_total <= m.metadata_budget,
            "拒绝后公开指标不得超预算（C-1 第二症状）"
        );
        {
            let g = lock(&ex.core.sched_mu);
            assert_queue_invariants_locked(&g);
        }
        // 后续小额提交仍正常（est=env + meta=charge < budget）
        let one = SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: c0,
                cancellable: true,
            },
            handle: 9usize,
            job,
        };
        let h = ex.submit(one).expect("小额提交必须成功");
        assert!(matches!(
            h.wait_timeout(Duration::from_secs(5)),
            WaitOutcome::Completed(9)
        ));
        drop(h);
        wait_live_zero(&ex);
        assert_eq!(
            ex.metrics_snapshot().live_bytes_used,
            0,
            "live 账必须全额退回"
        );
        let _ = ex.join();
    }
}
