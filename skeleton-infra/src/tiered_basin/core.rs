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

#[cfg(feature = "tokio")]
use super::task_notify;

use super::auto_tier::{
    LegacyAutoState, class_depth_locked, class_depths_locked, eval_all_fall_and_hygiene_locked,
    eval_class_rise_only_locked,
};
use super::{
    BasinClock, CancelToken, CloseMode, ExecutorMetrics, ExecutorMode, K_MAX,
    SLOT_META_OVERHEAD_BYTES, StickyMode, SubmitErrorKind, SubmitErrorOf, SubmitItem, TaskExit,
    TaskHandle, TaskOutcome, W_MAX,
};
use crate::tiered_basin::handle::PoolPolicyShared;

pub(crate) const MAX_WORKERS: usize = 1024;
pub(crate) const ORPHAN_CHUNK: usize = 64;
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
            core.live_bytes_used
                .fetch_sub(self.meta_charge, Ordering::Relaxed);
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
    s.running_total += 1;
    refresh_masks_locked(s, t, c);
    s.inflight[w] = CacheLine(Some(InflightRecord {
        task_id: env.task_id,
        slot: Arc::clone(&env.slot),
        started_at: core.clock.now(),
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
                    return Some(task);
                }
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
    Some(task)
}

/// 原子提交核心（单任务与批次共用，契约 §3.4）：阶段 A 纯标量检查 → 阶段 B0
/// `try_reserve_exact(cnt)` 预留与真实 `capacity()` 预算复核 → 阶段 B1 纯装箱 push。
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
    let meta_cost = n.saturating_mul(live_charge::<F>());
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

    // 阶段 B0：可失败容量预留 + 按真实 capacity() 预算复核（仍不消费 items）
    let mut alloc_failed = false;
    for (t, row) in cnt.iter().enumerate().take(g.w) {
        for (c, &n_c) in row.iter().enumerate().take(g.k) {
            let q = &mut g.queues[t][c];
            if q.len().saturating_add(n_c) > q.capacity() && q.try_reserve_exact(n_c).is_err() {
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

    // 阶段 B1：零分配 push（容量已由 B0 保证），全部 push 完才 notify_all，释放锁即原子发布
    let meta_charge = live_charge::<F>();
    let core_weak = Arc::downgrade(core);
    let mut touched_classes = [false; K_MAX];
    #[cfg(test)]
    let batch_first_seq = g.next_enqueue_seq;
    for item in items {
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
        let cancel_token = CancelToken::new();
        let slot = Arc::new(TaskSlot::new(
            meta_charge,
            core_weak.clone(),
            cancel_token.clone(),
        ));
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
        refresh_masks_locked(&mut g, t, c);
        core.live_bytes_used
            .fetch_add(meta_charge, Ordering::Relaxed);
        handles.push(TaskHandle::new(task_id, slot, options.cancellable));
        touched_classes[c] = true;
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
    let meta_cost = live_charge::<F>();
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

    // 阶段 B0：单桶 try_reserve_exact + 预算复核（其余桶账目在持锁临界区内恒同步，
    // 只需对本次触碰的桶做增量复核，不必全 W×K 重扫）
    let mut alloc_failed = false;
    {
        let q = &mut g.queues[t][c];
        if q.len().saturating_add(1) > q.capacity() && q.try_reserve_exact(1).is_err() {
            alloc_failed = true;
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

    // 阶段 B1：单元素零分配 push（容量已由 B0 保证），notify 后原子发布
    let SubmitItem {
        options,
        handle: h,
        job: job_fn,
    } = item;
    let enqueue_seq = g.next_enqueue_seq;
    g.next_enqueue_seq = g.next_enqueue_seq.saturating_add(1);
    let task_id = enqueue_seq;
    let cancel_token = CancelToken::new();
    let slot = Arc::new(TaskSlot::new(
        meta_cost,
        Arc::downgrade(core),
        cancel_token.clone(),
    ));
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
    refresh_masks_locked(&mut g, t, c);
    core.live_bytes_used.fetch_add(meta_cost, Ordering::Relaxed);
    let handle = TaskHandle::new(task_id, slot, options.cancellable);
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
                prev_done = g.inflight[w].0.take();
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
            let rec = s.inflight[self.w].0.take();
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
