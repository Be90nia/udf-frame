#[cfg(test)]
use std::cell::RefCell;
use std::mem::MaybeUninit;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, Weak};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::tiered_basin::core::{self as tb_core, Envelope, JobRun, SlotPhase, TaskSlot, WorkerLocal};
use crate::tiered_basin::{
    CancelToken, ClassId, ClassIdError, ClassRegistry, CloseMode, SubmitErrorKind, SubmitErrorOf, SubmitItem,
    TaskExit, TaskOutcome, TaskHandle,
};

use super::builder::{ExperimentPolicyConfig, TopologyKind};
use super::controller_c::{
    spawn_c_controller, CController, CControllerThread, ControllerParams, QdReader,
};
use super::cursor::{
    apply_cursor_action, decide_cursor_action, policy_key_of, rollback_pops_on_failure, select_bucket_p_indexed,
    BucketCandidate, CursorAction, PolicyImpl, PolicyKey, PolicySpec, SelectOutcome, SelectionInput,
};
use super::gcst::{
    gcst_claim, is_floor_due, pick_oldest_candidate, GcstClaimEventHook, GcstCommitter,
};
use super::lease_gate::{mono_now_ms, mono_now_ns, GateStats, LeasePermit, WindowGate};
use super::metrics::{compute_delta_h_fixed_bytes, ExperimentMetrics};
use super::park_hub::{
    compute_park_layout, stripe_of, EnqueueNotifyResult, ParkHub, ParkLayout, PredDiagMode, PredGroupRef,
    StripePredInline, TopologyConfigError, WorkerParkState,
};
use super::topology_g::GQueues;
use super::topology_h::{HControlSlot, HQueues, PolicySnapshot};
use super::topology_o::OQueues;
use super::topology_s::SQueues;
use super::types::{
    make_slot_for_experiment, ExpBudgetLedger, ExperimentMemoryReport, ExperimentTaskHandle, GroupShardData,
    TopologyQueues,
};
use super::types::ClaimedTask;

const CLOSE_OPEN: u8 = 0;
const CLOSE_DRAIN: u8 = 1;
const CLOSE_CANCEL: u8 = 2;
const MAX_G_CANDS: usize = 512;
const FIXED_H_LIMIT: usize = 65_536;
const DEFAULT_METADATA_BUDGET: usize = 64 * 1024 * 1024;

static ALWAYS_LEASE_OK: AtomicBool = AtomicBool::new(true);

#[cfg(test)]
pub(crate) static EXP_CLOCK_READS: AtomicUsize = AtomicUsize::new(0);

#[cfg(test)]
pub(crate) static BUILD_THREAD_SPAWNS: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn read_pop_now() -> Instant {
    #[cfg(test)]
    EXP_CLOCK_READS.fetch_add(1, Ordering::Relaxed);
    Instant::now()
}

#[cfg(test)]
thread_local! {
    static NEXT_BUILD_HELPER_GEN: RefCell<Option<Vec<u64>>> = const { RefCell::new(None) };
    static NEXT_BUILD_HOOKS: RefCell<Option<super::builder::ExperimentTestHooks>> = const { RefCell::new(None) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExperimentJoinReport {
    pub workers_joined: usize,
    pub admitted_total: u64,
    pub completed_total: u64,
    pub cancelled_before_start_total: u64,
    pub cancelled_cooperative_total: u64,
    pub panicked_total: u64,
    pub worker_exit_total: u64,
}

impl ExperimentJoinReport {
    pub fn five_outcome_sum(&self) -> u64 {
        self.completed_total + self.cancelled_before_start_total + self.cancelled_cooperative_total
            + self.panicked_total + self.worker_exit_total
    }
}

pub(crate) struct GSharedState {
    pub(crate) on_claim_event: Option<GcstClaimEventHook>,
}

pub(crate) struct HandlesState {
    worker_handles: Vec<JoinHandle<()>>,
    housekeeper: Option<JoinHandle<()>>,
    c_thread: Option<CControllerThread>,
    prejoined_workers: usize,
}

pub(crate) struct ExperimentExecutorCore {
    pub(crate) k: usize,
    pub(crate) w: usize,
    pub(crate) topology: TopologyKind,
    pub(crate) policy: ExperimentPolicyConfig,
    pub(crate) worker_count: usize,
    pub(crate) registry: ClassRegistry,
    pub(crate) registry_tag: u64,
    pub(crate) tables: TopologyQueues,
    pub(crate) budget: Arc<ExpBudgetLedger>,
    pub(crate) capacity_bytes: AtomicUsize,
    pub(crate) peak_queue_watermark: AtomicUsize,
    pub(crate) park_hub: Arc<ParkHub>,
    pub(crate) window_gate: Option<Arc<WindowGate>>,
    pub(crate) gcst_committer: GcstCommitter,
    pub(crate) floor_heads: Arc<[AtomicU64]>,
    pub(crate) requires_downstream: Vec<bool>,
    pub(crate) has_downstream_classes: bool,
    pub(crate) close_state: AtomicU8,
    pub(crate) cached_mono_ms: AtomicU64,
    pub(crate) next_enqueue_seq: AtomicU64,
    pub(crate) seq_exhausted_events: AtomicU64,
    pub(crate) admitted_total: AtomicU64,
    pub(crate) submit_rejected_total: AtomicU64,
    pub(crate) completed_total: AtomicU64,
    pub(crate) cancelled_before_start_total: AtomicU64,
    pub(crate) cancelled_coop_total: AtomicU64,
    pub(crate) panicked_total: AtomicU64,
    pub(crate) worker_exit_total: AtomicU64,
    pub(crate) running_total: AtomicUsize,
    pub(crate) workers_alive: AtomicUsize,
    pub(crate) g_since_last_floor_pop: AtomicU64,
    pub(crate) g_basin_switches: AtomicU64,
    pub(crate) g_committed_total: AtomicU64,
    pub(crate) g_tier_rr_cursor: AtomicU32,
    pub(crate) g_c_rr_cursor: [AtomicU32; 8],
    pub(crate) g_cv: Condvar,
    pub(crate) g_has_hook: AtomicBool,
    pub(crate) g_shared: Mutex<GSharedState>,
    /// 真实公平帽 M 违例计数：非 floor 提交使 `since_last_floor_pop` 越过 M 时 +1（正确实现恒 0）。
    pub(crate) m_violation_total: Arc<AtomicU64>,
    pub(crate) handles_state: Mutex<HandlesState>,
    pub(crate) hk_stop: Arc<AtomicBool>,
    pub(crate) joined: AtomicBool,
    #[cfg(test)]
    pub(crate) test_hooks: Option<super::builder::ExperimentTestHooks>,
}

impl ExperimentExecutorCore {
    fn five_outcomes_sum(&self) -> u64 {
        self.completed_total.load(Ordering::Acquire)
            + self.cancelled_before_start_total.load(Ordering::Acquire)
            + self.cancelled_coop_total.load(Ordering::Acquire)
            + self.panicked_total.load(Ordering::Acquire)
            + self.worker_exit_total.load(Ordering::Acquire)
    }

    fn h_ctrl_slot(&self) -> Option<&HControlSlot> {
        match &self.tables {
            TopologyQueues::H(q) => Some(&q.ctrl_slot),
            _ => None,
        }
    }

    fn note_watermark(&self) {
        let cur = self.budget.live_bytes().saturating_add(self.capacity_bytes.load(Ordering::Relaxed));
        let prev = self.peak_queue_watermark.load(Ordering::Relaxed);
        if cur > prev {
            self.peak_queue_watermark.fetch_max(cur, Ordering::Relaxed);
        }
    }
}

fn lock_plain<'a, T>(m: &'a Mutex<T>) -> std::sync::MutexGuard<'a, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn record_terminal(
    core: &ExperimentExecutorCore,
    slot: &Arc<TaskSlot>,
    outcome: TaskOutcome,
    result: Option<Box<dyn std::any::Any + Send>>,
) {
    if tb_core::write_terminal_once(slot, outcome, result) {
        match outcome {
            TaskOutcome::Completed => &core.completed_total,
            TaskOutcome::CancelledBeforeStart => &core.cancelled_before_start_total,
            TaskOutcome::CancelledCooperative => &core.cancelled_coop_total,
            TaskOutcome::Panicked => &core.panicked_total,
            TaskOutcome::WorkerExit => &core.worker_exit_total,
        }
        .fetch_add(1, Ordering::Relaxed);
    }
}

#[inline]
fn outcome_index(outcome: TaskOutcome) -> usize {
    match outcome {
        TaskOutcome::Completed => 0,
        TaskOutcome::CancelledBeforeStart => 1,
        TaskOutcome::CancelledCooperative => 2,
        TaskOutcome::Panicked => 3,
        TaskOutcome::WorkerExit => 4,
    }
}

fn record_terminal_local(
    local_outcomes: &mut [u64; 5],
    slot: &Arc<TaskSlot>,
    outcome: TaskOutcome,
    result: Option<Box<dyn std::any::Any + Send>>,
) {
    if tb_core::write_terminal_once(slot, outcome, result) {
        local_outcomes[outcome_index(outcome)] += 1;
    }
}

fn flush_worker_local_counters(core: &ExperimentExecutorCore, counts: &mut [u64; 5]) {
    let targets = [
        &core.completed_total,
        &core.cancelled_before_start_total,
        &core.cancelled_coop_total,
        &core.panicked_total,
        &core.worker_exit_total,
    ];
    for (target, count) in targets.into_iter().zip(counts.iter()) {
        if *count != 0 {
            target.fetch_add(*count, Ordering::Relaxed);
        }
    }
    *counts = [0; 5];
}

fn bucket_local_pos(gd: &GroupShardData, t: usize, c: usize, k: usize) -> Option<usize> {
    if let Some(&p) = gd.pos_of.get(t * k + c) {
        if p != u32::MAX && (p as usize) < gd.buckets.len() {
            return Some(p as usize);
        }
    }
    gd.buckets.iter().position(|b| b.t as usize == t && b.c as usize == c)
}

fn push_envelope_locked(
    gd: &mut GroupShardData,
    t: usize,
    c: usize,
    k: usize,
    env: Envelope,
    capacity_bytes: &AtomicUsize,
    floor_heads: &[AtomicU64],
) {
    if let Some(pos) = bucket_local_pos(gd, t, c, k) {
        let b = &mut gd.buckets[pos];
        let was_empty = b.tag_len == 0;
        let pushed_seq = env.enqueue_seq;
        let old_cap = b.q.capacity();
        b.q.push_back(env);
        let new_cap = b.q.capacity();
        if new_cap != old_cap {
            capacity_bytes.fetch_add((new_cap - old_cap) * std::mem::size_of::<Envelope>(), Ordering::Relaxed);
        }
        b.tag_len += 1;
        gd.pending_in_group += 1;
        if pos < 64 {
            gd.non_empty_hint |= 1u64 << pos;
        }
        if was_empty {
            if let Some(bidx) = t.checked_mul(k).and_then(|v| v.checked_add(c)) {
                if bidx < floor_heads.len() {
                    floor_heads[bidx].store(pushed_seq, Ordering::Release);
                }
            }
        }
    }
}

fn pop_bucket_at_locked(
    gd: &mut GroupShardData,
    t: usize,
    c: usize,
    k: usize,
    floor_heads: &[AtomicU64],
) -> Option<Envelope> {
    let pos = bucket_local_pos(gd, t, c, k)?;
    let (env, tag_left, next_seq) = {
        let b = &mut gd.buckets[pos];
        let e = b.q.pop_front()?;
        b.tag_len = b.tag_len.saturating_sub(1);
        let next_seq = b.q.front().map_or(u64::MAX, |next| next.enqueue_seq);
        (e, b.tag_len, next_seq)
    };
    gd.pending_in_group = gd.pending_in_group.saturating_sub(1);
    if pos < 64 {
        if tag_left == 0 {
            gd.non_empty_hint &= !(1u64 << pos);
        } else {
            gd.non_empty_hint |= 1u64 << pos;
        }
    }
    if let Some(bidx) = t.checked_mul(k).and_then(|v| v.checked_add(c)) {
        if bidx < floor_heads.len() {
            floor_heads[bidx].store(next_seq, Ordering::Release);
        }
    }
    Some(env)
}

fn remove_cancellable_from_shard(
    gd: &mut GroupShardData,
    removed: &mut Vec<Envelope>,
    k: usize,
    floor_heads: &[AtomicU64],
) {
    let mut i = 0usize;
    while i < gd.buckets.len() {
        let mut j = 0usize;
        while j < gd.buckets[i].q.len() {
            if gd.buckets[i].q[j].cancellable {
                if let Some(env) = gd.buckets[i].q.remove(j) {
                    removed.push(env);
                    gd.buckets[i].tag_len = gd.buckets[i].tag_len.saturating_sub(1);
                    gd.pending_in_group = gd.pending_in_group.saturating_sub(1);
                }
            } else {
                j += 1;
            }
        }
        if gd.buckets[i].tag_len == 0 && i < 64 {
            gd.non_empty_hint &= !(1u64 << i);
        }
        let b = &gd.buckets[i];
        let bidx = (b.t as usize).checked_mul(k).and_then(|v| v.checked_add(b.c as usize));
        if let Some(bidx) = bidx {
            if bidx < floor_heads.len() {
                let next_seq = b.q.front().map_or(u64::MAX, |next| next.enqueue_seq);
                floor_heads[bidx].store(next_seq, Ordering::Release);
            }
        }
        i += 1;
    }
}

fn close_core_mode(core: &Arc<ExperimentExecutorCore>, mode: CloseMode) -> bool {
    let target_u8 = if mode == CloseMode::Cancel { CLOSE_CANCEL } else { CLOSE_DRAIN };
    if core
        .close_state
        .compare_exchange(CLOSE_OPEN, target_u8, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        core.park_hub.notify_all_lifecycle();
        return false;
    }

    if mode == CloseMode::Cancel {
        let mut removed: Vec<Envelope> = Vec::new();
        if matches!(core.topology, TopologyKind::GPoc | TopologyKind::GWin) {
            core.tables.with_group(0, |gd| {
                remove_cancellable_from_shard(gd, &mut removed, core.k, &core.floor_heads)
            });
        } else {
            core.gcst_committer.with_commit(|_| {
                for g in 0..core.tables.group_count() {
                    core.tables.with_group(g, |gd| {
                        remove_cancellable_from_shard(gd, &mut removed, core.k, &core.floor_heads)
                    });
                }
            });
        }
        // 全部队列锁与 commit_mu 已释放：终态写入与用户闭包/Drop 均在零锁外执行。
        for mut env in removed {
            let run = env.run.take();
            record_terminal(core, &env.slot, TaskOutcome::CancelledBeforeStart, None);
            let _ = catch_unwind(AssertUnwindSafe(|| drop(run)));
        }
    }

    // 停止后台控制线程（C 控制器内部 stop + join，最多一个采样周期），唤醒全部停车 worker。
    let c_thread = {
        let mut hs = lock_plain(&core.handles_state);
        hs.c_thread.take()
    };
    core.hk_stop.store(true, Ordering::Release);
    drop(c_thread);
    if uses_direct_g_park(core) {
        core.tables.with_group(0, |_| core.g_cv.notify_all());
    }
    core.park_hub.notify_all_lifecycle();
    true
}

struct ExecutorQdReader {
    core: Weak<ExperimentExecutorCore>,
}

impl QdReader for ExecutorQdReader {
    fn read_qd_ns(&self) -> (u64, u64, u64) {
        let t0 = mono_now_ns();
        let mut q_d = 0u64;
        if let Some(core) = self.core.upgrade() {
            for g in 0..core.tables.group_count() {
                q_d = q_d.saturating_add(core.tables.with_group(g, |gd| {
                    gd.buckets
                        .iter()
                        .filter(|b| core.requires_downstream.get(b.c as usize).copied().unwrap_or(false))
                        .map(|b| b.tag_len as u64)
                        .sum::<u64>()
                }));
            }
        }
        let t1 = mono_now_ns();
        (q_d, t0, t1)
    }
}

fn build_join_report(core: &ExperimentExecutorCore, workers_joined: usize) -> ExperimentJoinReport {
    ExperimentJoinReport {
        workers_joined,
        admitted_total: core.admitted_total.load(Ordering::Acquire),
        completed_total: core.completed_total.load(Ordering::Acquire),
        cancelled_before_start_total: core.cancelled_before_start_total.load(Ordering::Acquire),
        cancelled_cooperative_total: core.cancelled_coop_total.load(Ordering::Acquire),
        panicked_total: core.panicked_total.load(Ordering::Acquire),
        worker_exit_total: core.worker_exit_total.load(Ordering::Acquire),
    }
}

fn execute_claimed(core: &Arc<ExperimentExecutorCore>, claimed: ClaimedTask, local_outcomes: &mut [u64; 5]) {
    let ClaimedTask { mut env, lease_permit, .. } = claimed;
    let close_u8 = core.close_state.load(Ordering::Acquire);
    let cancelled_before_start = env.cancellable
        && (env.cancel_token.is_cancelled() || close_u8 == CLOSE_CANCEL);

    if cancelled_before_start {
        let run = env.run.take();
        drop(lease_permit);
        record_terminal_local(local_outcomes, &env.slot, TaskOutcome::CancelledBeforeStart, None);
        let _ = catch_unwind(AssertUnwindSafe(|| drop(run)));
        drop(env);
    } else {
        {
            let mut inner = env.slot.mu.lock().unwrap_or_else(PoisonError::into_inner);
            if inner.phase == SlotPhase::Queued {
                inner.phase = SlotPhase::Running;
            }
        }
        #[cfg(test)]
        if lease_permit.is_some() {
            let pause = core.test_hooks.as_ref().and_then(|h| h.svc_permit_acquired_pause.clone());
            if let Some(b) = pause {
                b.wait();
            }
        }
        let outcome_pair = match env.run.take() {
            Some(run_fn) => {
                let token = env.cancel_token.clone();
                match catch_unwind(AssertUnwindSafe(|| run_fn(token))) {
                    Ok(pair) => pair,
                    Err(payload) => {
                        let _ = catch_unwind(AssertUnwindSafe(|| drop(payload)));
                        (TaskOutcome::Panicked, None)
                    }
                }
            }
            None => (TaskOutcome::WorkerExit, None),
        };
        let (outcome, result) = outcome_pair;
        if let Some(mut permit) = lease_permit {
            if outcome == TaskOutcome::Completed {
                let on_time = result
                    .as_deref()
                    .and_then(|r| r.downcast_ref::<bool>())
                    .copied()
                    .unwrap_or(true);
                if on_time {
                    permit.mark_on_time();
                }
            }
            drop(permit); // LeaseMu + ParkMu 通知均在零其它锁持有下完成
        }
        record_terminal_local(local_outcomes, &env.slot, outcome, result);
        drop(env);
    }

    if core.close_state.load(Ordering::Acquire) != CLOSE_OPEN {
        core.park_hub.notify_all_lifecycle();
    }
}

fn g_claim_p<P: PolicySpec>(
    core: &Arc<ExperimentExecutorCore>,
    local: &mut WorkerLocal,
    cached_mono_ms: u64,
) -> Option<ClaimedTask> {
    let saved_pops = local.pops_since_clock;
    let gate_opt = if core.has_downstream_classes { core.window_gate.as_ref() } else { None };
    let mut leftover_permit: Option<LeasePermit> = None;
    let policy = core.policy;
    let k = core.k;
    let fallback_now = local.sticky_started_at;

    // 时钟摊销（W1-A 游标约定）：仅在 16-pop 检查点读钟一次，且在进入分组锁之前读；
    // 非摊销 pop 复用缓存值（fallback_now）或完全不读钟。
    let amort_due = !P::NONSTICKY
        && policy.t_limit != Duration::MAX
        && policy.clock_check_interval > 0
        && local.pops_since_clock.saturating_add(1) >= policy.clock_check_interval;
    let mut now_opt: Option<Instant> = None;

    let result = core.tables.with_group(0, |gd| {
        let d_lease_ok = match gate_opt {
            Some(g) => g.lease_ok_snapshot(),
            None => true,
        };

        // L3 粘性直通预检（O(1)）：与 select_bucket_p 的 KeepCurrent 分支同条件，
        // 并用 bucket_local_pos（与 pop_bucket_at_locked 同一桶定位）确认目标桶非空且租约可用。
        let fast_coord = if P::NONSTICKY || (policy.sticky_q_bounded && local.consumed_in_sticky >= policy.q_limit) {
            None
        } else {
            local.cur_basin.filter(|&(t, c)| {
                t < core.w
                    && c < core.k
                    && bucket_local_pos(gd, t, c, k).map_or(false, |pos| {
                        let b = &gd.buckets[pos];
                        let is_d = core.requires_downstream.get(c).copied().unwrap_or(false);
                        is_floor_eligible(b.tag_len, is_d, d_lease_ok)
                    })
            })
        };

        let mut fast_sel = None;
        if let Some(coord) = fast_coord {
            if amort_due {
                now_opt = Some(read_pop_now());
            }
            let floor_due = is_floor_due(core.g_since_last_floor_pop.load(Ordering::Relaxed), policy.fairness_cap);
            let t_expired_now = match now_opt {
                // 仅摊销检查点判定 t_limit 超时；未读钟的 pop 不做超时检查（缓存语义）。
                Some(now) => now.saturating_duration_since(local.sticky_started_at) >= policy.t_limit,
                None => false,
            };
            if !floor_due && !t_expired_now {
                fast_sel = Some(SelectOutcome::KeepCurrent { coord });
            }
        }

        let slow_sel = if fast_sel.is_none() {
            // 候选数组按需写入（MaybeUninit 免 512 项整片初始化）；读侧仅访问 [0, n_cands) 已写区间。
            // 安全性：下标 < n_cands 的槽位在 slice_assume_init_ref 之前已逐项 write，且期间无 &mut 别名。
            let mut cands = [MaybeUninit::uninit(); MAX_G_CANDS];
            let mut n_cands = 0usize;
            if gd.buckets.len() <= 64 {
                // non_empty_hint 对 pos<64 恒等于 (tag_len > 0)：按位直查非空桶，跳过空桶线性扫。
                let mut bits = gd.non_empty_hint;
                while bits != 0 && n_cands < MAX_G_CANDS {
                    let i = bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    let b = &gd.buckets[i];
                    let t = b.t as usize;
                    let c = b.c as usize;
                    let is_d = core.requires_downstream.get(c).copied().unwrap_or(false);
                    if is_floor_eligible(b.tag_len, is_d, d_lease_ok) {
                        cands[n_cands].write(BucketCandidate {
                            t,
                            c,
                            head_seq: b.q.front().map_or(u64::MAX, |e| e.enqueue_seq),
                            tag_len: b.tag_len,
                            is_d_bucket: is_d,
                        });
                        n_cands += 1;
                    }
                }
            } else {
                // >64 桶时提示位图不完整，保持全量线性扫（冻结几何 W_MAX*K_MAX = 512 恰为上限）。
                for b in &gd.buckets {
                    if n_cands >= MAX_G_CANDS {
                        break;
                    }
                    let t = b.t as usize;
                    let c = b.c as usize;
                    let is_d = core.requires_downstream.get(c).copied().unwrap_or(false);
                    if is_floor_eligible(b.tag_len, is_d, d_lease_ok) {
                        cands[n_cands].write(BucketCandidate {
                            t,
                            c,
                            head_seq: b.q.front().map_or(u64::MAX, |e| e.enqueue_seq),
                            tag_len: b.tag_len,
                            is_d_bucket: is_d,
                        });
                        n_cands += 1;
                    }
                }
            }
            if n_cands == 0 {
                // 空组快速路径：无候选时不写提交计数，交尾部统一回滚 local.pops_since_clock。
                return None;
            }
            let cands_slice: &[BucketCandidate] =
                // 1.96 移除了 MaybeUninit::slice_assume_init_ref 关联函数，改用等价的 from_raw_parts 惯用法。
                unsafe { std::slice::from_raw_parts(cands.as_ptr() as *const BucketCandidate, n_cands) };

            // 确有候选才读钟：空组快速路径零读钟；摊销检查点的读钟仅在确有候选时发生。
            if amort_due && now_opt.is_none() {
                now_opt = Some(read_pop_now());
            }
            let floor_due = is_floor_due(core.g_since_last_floor_pop.load(Ordering::Relaxed), policy.fairness_cap);
            if floor_due {
                let cand = match pick_oldest_candidate(cands_slice) {
                    Some(cand) => cand,
                    None => return None,
                };
                Some((SelectOutcome::KeepCurrent { coord: (cand.t, cand.c) }, true))
            } else {
                let t_expired_now = match now_opt {
                    // 仅摊销检查点判定 t_limit 超时；未读钟的 pop 不做超时检查（缓存语义）。
                    Some(now) => now.saturating_duration_since(local.sticky_started_at) >= policy.t_limit,
                    None => false,
                };
                let input = SelectionInput {
                    // select_bucket_p 不消费 input.now（纯位图轮转），摊销点外的值仅作占位。
                    candidates: cands_slice,
                    local,
                    sticky_q_bounded: policy.sticky_q_bounded,
                    q_limit: policy.q_limit,
                    t_limit: policy.t_limit,
                    now: now_opt.unwrap_or(fallback_now),
                    tier_rr_cursor: core.g_tier_rr_cursor.load(Ordering::Relaxed),
                    c_rr_cursor: std::array::from_fn(|i| core.g_c_rr_cursor[i].load(Ordering::Relaxed)),
                };
                let sel = select_bucket_p_indexed::<P>(&input, t_expired_now, core.w as u32, core.k as u32);
                if matches!(sel, SelectOutcome::Empty) {
                    return None;
                }
                Some((sel, false))
            }
        } else {
            None
        };

        let (sel, is_floor) = match (fast_sel, slow_sel) {
            (Some(sel), _) => (sel, false),
            (None, Some(pair)) => pair,
            (None, None) => return None,
        };

        let coord = match sel {
            SelectOutcome::Empty => return None,
            SelectOutcome::KeepCurrent { coord } | SelectOutcome::Reselect { coord, .. } => coord,
        };
        let coord_is_d = core.requires_downstream.get(coord.1).copied().unwrap_or(false);
        let permit = match gate_opt {
            Some(g) if coord_is_d => match g.try_acquire(cached_mono_ms) {
                Some(p) => Some(p),
                None => return None,
            },
            _ => None,
        };

        let Some(env) = pop_bucket_at_locked(gd, coord.0, coord.1, k, &core.floor_heads) else {
            leftover_permit = permit;
            return None;
        };

        core.g_committed_total.store(core.g_committed_total.load(Ordering::Relaxed).saturating_add(1), Ordering::Relaxed);
        if local.cur_basin != Some(coord) {
            core.g_basin_switches.store(core.g_basin_switches.load(Ordering::Relaxed).saturating_add(1), Ordering::Relaxed);
        }
        if is_floor {
            core.g_since_last_floor_pop.store(0, Ordering::Relaxed);
        } else {
            let next_since = core.g_since_last_floor_pop.load(Ordering::Relaxed).saturating_add(1);
            core.g_since_last_floor_pop.store(next_since, Ordering::Relaxed);
            // 真实公平帽 M 违例审计：正确实现里 floor 在 since>=M 即触发，非 floor 提交后 since 不可能越 M。
            if let Some(m) = policy.fairness_cap {
                if next_since > m {
                    core.m_violation_total.fetch_add(1, Ordering::Relaxed);
                }
            }
            if let SelectOutcome::Reselect { next_tier_rr, next_c_rr, .. } = sel {
                core.g_tier_rr_cursor.store(next_tier_rr, Ordering::Relaxed);
                for (i, &v) in next_c_rr.iter().enumerate() {
                    core.g_c_rr_cursor[i].store(v, Ordering::Relaxed);
                }
            }
        }
        let action = decide_cursor_action::<P>(&sel, is_floor)
            .unwrap_or(CursorAction::AdoptSlice { basin: coord });
        // 读钟摊销：仅 AdoptSlice 需要真实时间戳；ContinueSlice/PreserveCursor 复用缓存值不读钟。
        let pop_now = match action {
            CursorAction::AdoptSlice { .. } => *now_opt.get_or_insert_with(read_pop_now),
            _ => now_opt.unwrap_or(fallback_now),
        };
        apply_cursor_action(&action, local, pop_now, policy.clock_check_interval.max(1));
        if core.g_has_hook.load(Ordering::Acquire) {
            let g = lock_plain(&core.g_shared);
            if let Some(hook) = &g.on_claim_event {
                hook(coord.0, coord.1, env.enqueue_seq);
            }
        }
        Some(ClaimedTask { env, pop_now, lease_permit: permit })
    });

    drop(leftover_permit);
    if result.is_none() {
        rollback_pops_on_failure(local, saved_pops);
    }
    result
}

#[inline]
fn is_floor_eligible(tag_len: usize, is_d: bool, d_lease_ok: bool) -> bool {
    tag_len > 0 && (!is_d || d_lease_ok)
}

macro_rules! with_policy_spec {
    ($policy:expr, $f:ident, $($arg:expr),* $(,)?) => {{
        match policy_key_of($policy.sticky, $policy.tier_highest, $policy.preserve_on_floor) {
            PolicyKey::A1B1D0 => $f::<PolicyImpl<false, false, false>>($($arg),*),
            PolicyKey::A1B1D1 => $f::<PolicyImpl<false, false, true>>($($arg),*),
            PolicyKey::A1B0D0 => $f::<PolicyImpl<false, true, false>>($($arg),*),
            PolicyKey::A1B0D1 => $f::<PolicyImpl<false, true, true>>($($arg),*),
            PolicyKey::A0B1D0 => $f::<PolicyImpl<true, false, false>>($($arg),*),
            PolicyKey::A0B1D1 => $f::<PolicyImpl<true, false, true>>($($arg),*),
            PolicyKey::A0B0D0 => $f::<PolicyImpl<true, true, false>>($($arg),*),
            PolicyKey::A0B0D1 => $f::<PolicyImpl<true, true, true>>($($arg),*),
        }
    }};
}

fn claim_once(
    core: &Arc<ExperimentExecutorCore>,
    worker_id: usize,
    local: &mut WorkerLocal,
    wp: &mut WorkerParkState,
) -> Option<ClaimedTask> {
    let cached = core.cached_mono_ms.load(Ordering::Relaxed);
    if matches!(core.topology, TopologyKind::GPoc | TopologyKind::GWin) {
        with_policy_spec!(&core.policy, g_claim_p, core, local, cached)
    } else {
        with_policy_spec!(
            &core.policy,
            gcst_claim,
            &core.gcst_committer,
            &core.park_hub,
            &core.tables,
            if core.has_downstream_classes { core.window_gate.as_ref() } else { None },
            worker_id,
            local,
            wp,
            core.policy.q_limit,
            core.policy.t_limit,
            core.policy.clock_check_interval,
            core.policy.fairness_cap,
            cached
        )
    }
}

/// 纯 CPU 单全局锁 G（无下游 D 类租约依赖）启用单锁 Condvar 停车，避免 ParkHub 双锁群醒车队。
#[inline]
fn uses_direct_g_park(core: &ExperimentExecutorCore) -> bool {
    core.topology == TopologyKind::GPoc && !core.has_downstream_classes
}

/// 谓词与唤醒共用同一把 `sched_mu`：谓词为假才 `cv_wait` 原子释放并等待，Mesa 无丢唤醒。
fn wait_g_direct(core: &ExperimentExecutorCore) {
    let sched_mu = match &core.tables {
        TopologyQueues::G(q) => &q.sched_mu,
        _ => unreachable!("wait_g_direct only valid for G topology"),
    };
    let mut guard = sched_mu.lock();
    loop {
        let work_ready = guard.pending_in_group > 0;
        let closed = core.close_state.load(Ordering::Acquire) != CLOSE_OPEN;
        let fatal = core.park_hub.fatal_reason.load(Ordering::Acquire) != 0 || core.park_hub.helper_exhausted();
        if work_ready || closed || fatal {
            drop(guard);
            return;
        }
        guard = guard.cv_wait(&core.g_cv);
    }
}

fn worker_loop(core: Arc<ExperimentExecutorCore>, worker_id: usize) {
    let now0 = Instant::now();
    let mut local = WorkerLocal {
        cur_basin: None,
        consumed_in_sticky: 0,
        sticky_started_at: now0,
        pops_since_clock: 0,
    };
    let p_park = core.park_hub.layout.p_park.max(1);
    let mut wp = WorkerParkState {
        tls_seen_gen: vec![0; p_park],
        help_hint_wakes_local: 0,
        help_hint_claims_local: 0,
        parks_local: 0,
    };
    #[cfg(test)]
    core.park_hub.init_worker_seen_for_test(&mut wp);

    let s = worker_id % p_park;
    let d_lease_atomic = core
        .window_gate
        .as_ref()
        .map_or(&ALWAYS_LEASE_OK, |g| &g.d_lease_avail.0);
    let mut h_snap = PolicySnapshot { epoch: 0, expires_at_ms: 0, policy_mirror: 0, flags: 0 };
    let mut h_tick = 0u32;
    let mut local_outcomes = [0u64; 5usize];
    let mut counted_running = false;

    loop {
        let claimed = claim_once(&core, worker_id, &mut local, &mut wp);
        if core.topology == TopologyKind::H && claimed.is_some() {
            h_tick = h_tick.wrapping_add(1);
            if h_tick % 16 == 0 {
                if let Some(slot) = core.h_ctrl_slot() {
                    let _ = slot.read_into(&mut h_snap);
                }
            }
        }

        if let Some(c) = claimed {
            if !counted_running {
                core.running_total.fetch_add(1, Ordering::Relaxed);
                counted_running = true;
            }
            execute_claimed(&core, c, &mut local_outcomes);
            continue;
        }

        // 顺序铁律：先合并本地终态计数再扣 running_total，杜绝关闭判定看到「running 已清零但终态未落账」的假完成窗口。
        flush_worker_local_counters(&core, &mut local_outcomes);
        if counted_running {
            core.running_total.fetch_sub(1, Ordering::Relaxed);
            counted_running = false;
        }

        let close_u8 = core.close_state.load(Ordering::Acquire);
        if close_u8 != CLOSE_OPEN {
            if core.tables.total_pending_items() == 0
                && core.running_total.load(Ordering::Acquire) == 0
                && core.five_outcomes_sum() >= core.admitted_total.load(Ordering::Acquire)
            {
                break;
            }
            std::thread::yield_now();
            continue;
        }

        if core.park_hub.helper_exhausted() || core.park_hub.fatal_reason.load(Ordering::Acquire) != 0 {
            close_core_mode(&core, CloseMode::Cancel);
            continue;
        }

        #[cfg(test)]
        {
            let hook = core.test_hooks.as_ref().and_then(|h| h.before_park_enter.clone());
            if let Some(cb) = hook {
                cb(worker_id);
            }
        }

        if uses_direct_g_park(&core) {
            wait_g_direct(&core);
        } else {
            core.park_hub
                .wait_until_work(s, &core.tables, d_lease_atomic, &mut wp, &core.close_state);
        }
    }
}

fn single_group_fallback_layout(
    n_workers: usize,
    k: usize,
    _w: usize,
    group0_coords: &[(usize, usize)],
    is_d_class: &[bool],
) -> ParkLayout {
    let mut flat = Vec::with_capacity(group0_coords.len());
    for (local_idx, &(_, c)) in group0_coords.iter().enumerate() {
        let is_d = is_d_class.get(c).copied().unwrap_or(false);
        flat.push((local_idx as u32) | ((is_d as u32) << 16));
    }
    let has_d = is_d_class.iter().any(|&d| d);
    ParkLayout {
        n_workers,
        g_cnt: 1,
        k,
        p_park: 1,
        p_resp: 1,
        is_single_group: true,
        d_s: vec![vec![0]],
        s_d: if has_d { vec![0] } else { Vec::new() },
        w_d: vec![0],
        help_targets: vec![Vec::new()],
        helper_source_set: vec![Vec::new()],
        helper_candidate_groups: vec![Vec::new()],
        c_cand: vec![0],
        c_cand_max: 0,
        l_pred_max: 1,
        d_s_max: 1,
        b_reads_max: group0_coords.len(),
        pred_inline: vec![StripePredInline {
            entries: [
                PredGroupRef { group_id: 0, entry_start: 0, entry_len: group0_coords.len() as u32 },
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
                PredGroupRef::default(),
            ],
            count: 1,
            own_len: 1,
        }],
        pred_flat: flat.into_boxed_slice(),
        d_group_set: if has_d { vec![0] } else { Vec::new() },
        bucket_group_set: vec![0],
    }
}

#[cfg(test)]
pub(crate) fn set_next_build_helper_gen_init(vals: Vec<u64>) {
    NEXT_BUILD_HELPER_GEN.with(|c| *c.borrow_mut() = Some(vals));
}

#[cfg(test)]
pub(crate) fn set_next_build_test_hooks(hooks: super::builder::ExperimentTestHooks) {
    NEXT_BUILD_HOOKS.with(|c| *c.borrow_mut() = Some(hooks));
}

pub struct ExperimentExecutor {
    pub(crate) inner: Arc<ExperimentExecutorCore>,
}

impl ExperimentExecutor {
    pub fn builder(k: u32, w: u8) -> super::ExperimentBuilder { super::ExperimentBuilder::new(k, w) }

    pub(crate) fn from_config(
        k: u32,
        w: u8,
        topology: TopologyKind,
        policy: ExperimentPolicyConfig,
        worker_count: usize,
        metadata_budget: usize,
        max_pending_tasks: usize,
        initial_bucket_cap: usize,
        p_park: usize,
        requires_downstream: Vec<bool>,
    ) -> Result<Self, TopologyConfigError> {
        #[cfg(test)]
        let test_hooks = NEXT_BUILD_HOOKS.with(|c| c.borrow_mut().take());
        #[cfg(test)]
        let helper_init = NEXT_BUILD_HELPER_GEN.with(|c| c.borrow_mut().take());
        #[cfg(not(test))]
        let helper_init: Option<Vec<u64>> = None;

        let k_us = k as usize;
        let w_us = w as usize;
        let Some(_p_nz) = std::num::NonZeroUsize::new(p_park) else {
            return Err(TopologyConfigError::InvalidGeometry);
        };
        if !(1..=crate::tiered_basin::K_MAX as u32).contains(&k)
            || !(1..=crate::tiered_basin::W_MAX as u8).contains(&w)
            || worker_count == 0
            || worker_count > tb_core::MAX_WORKERS
            || requires_downstream.len() != k_us
            || policy.clock_check_interval != 16
            || (policy.sticky && policy.sticky_q_bounded && policy.q_limit == 0)
        {
            return Err(TopologyConfigError::InvalidGeometry);
        }

        let registry = ClassRegistry::new(k).map_err(|_| TopologyConfigError::InvalidGeometry)?;
        let registry_tag = registry.id(0).map(|id| id.registry_tag).unwrap_or(0);
        let is_g = matches!(topology, TopologyKind::GPoc | TopologyKind::GWin);
        let tables = match topology {
            TopologyKind::GPoc | TopologyKind::GWin => GQueues::new_g(w_us, k_us, initial_bucket_cap).into_topology_queues(),
            TopologyKind::S => SQueues::new_s(worker_count, w_us, k_us, initial_bucket_cap).into_topology_queues(),
            TopologyKind::O => OQueues::new_o(worker_count, w_us, k_us, initial_bucket_cap).into_topology_queues(),
            TopologyKind::H => HQueues::new_h(w_us, k_us, initial_bucket_cap).into_topology_queues(),
        };

        let g_cnt = tables.group_count();
        let group_to_buckets: Vec<Vec<(usize, usize)>> = (0..g_cnt)
            .map(|g| {
                tables.with_group(g, |gd| {
                    gd.buckets.iter().map(|b| (b.t as usize, b.c as usize)).collect::<Vec<_>>()
                })
            })
            .collect();
        let layout_p = if is_g { 1 } else { p_park };
        let layout_nz = std::num::NonZeroUsize::new(layout_p).ok_or(TopologyConfigError::InvalidGeometry)?;
        let layout = match compute_park_layout(
            worker_count,
            g_cnt,
            k_us,
            layout_nz,
            is_g,
            &group_to_buckets,
            &requires_downstream,
        ) {
            Ok(l) => l,
            Err(TopologyConfigError::PredicateFanoutExceeded { .. }) if is_g => {
                single_group_fallback_layout(worker_count, k_us, w_us, &group_to_buckets[0], &requires_downstream)
            }
            Err(e) => return Err(e),
        };

        let park_hub = ParkHub::new(layout, helper_init.as_deref(), PredDiagMode::Clean);
        let has_d = requires_downstream.iter().any(|&d| d);
        let window_gate = if has_d || policy.c_enabled {
            let n_static = if policy.static_window_n == 0 { worker_count as u64 } else { policy.static_window_n as u64 };
            Some(WindowGate::new(n_static, Arc::clone(&park_hub)))
        } else {
            None
        };
        if topology == TopologyKind::H {
            if let TopologyQueues::H(q) = &tables {
                q.ctrl_slot.publish(PolicySnapshot {
                    epoch: 1,
                    expires_at_ms: mono_now_ms().saturating_add(100),
                    policy_mirror: policy_mirror_of(&policy),
                    flags: 0,
                });
            }
        }

        let floor_heads: Arc<[AtomicU64]> = Arc::from(
            (0..w_us * k_us)
                .map(|_| AtomicU64::new(u64::MAX))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let mut gcst_committer = GcstCommitter::new(park_hub.layout.p_park);
        gcst_committer.configure_gcst(requires_downstream.clone(), policy.sticky_q_bounded);
        gcst_committer.configure_floor_heads(Arc::clone(&floor_heads));
        let m_violation_total = Arc::new(AtomicU64::new(0));
        gcst_committer.m_violation = Some(Arc::clone(&m_violation_total));

        let mut initial_cap_bytes = 0usize;
        for g in 0..g_cnt {
            initial_cap_bytes = initial_cap_bytes.saturating_add(tables.with_group(g, |gd| {
                gd.buckets.iter().map(|b| b.q.capacity() * std::mem::size_of::<Envelope>()).sum::<usize>()
            }));
        }
        let budget = Arc::new(ExpBudgetLedger::new(metadata_budget, max_pending_tasks));
        let peak_init = initial_cap_bytes;
        let core = Arc::new(ExperimentExecutorCore {
            k: k_us,
            w: w_us,
            topology,
            policy,
            worker_count,
            registry,
            registry_tag,
            tables,
            budget,
            capacity_bytes: AtomicUsize::new(initial_cap_bytes),
            peak_queue_watermark: AtomicUsize::new(peak_init),
            park_hub,
            window_gate,
            gcst_committer,
            floor_heads,
            requires_downstream,
            has_downstream_classes: has_d,
            close_state: AtomicU8::new(CLOSE_OPEN),
            cached_mono_ms: AtomicU64::new(mono_now_ms()),
            next_enqueue_seq: AtomicU64::new(0),
            seq_exhausted_events: AtomicU64::new(0),
            admitted_total: AtomicU64::new(0),
            submit_rejected_total: AtomicU64::new(0),
            completed_total: AtomicU64::new(0),
            cancelled_before_start_total: AtomicU64::new(0),
            cancelled_coop_total: AtomicU64::new(0),
            panicked_total: AtomicU64::new(0),
            worker_exit_total: AtomicU64::new(0),
            running_total: AtomicUsize::new(0),
            workers_alive: AtomicUsize::new(worker_count),
            g_since_last_floor_pop: AtomicU64::new(0),
            g_basin_switches: AtomicU64::new(0),
            g_committed_total: AtomicU64::new(0),
            g_tier_rr_cursor: AtomicU32::new(0),
            g_c_rr_cursor: std::array::from_fn(|_| AtomicU32::new(0)),
            g_cv: Condvar::new(),
            g_has_hook: AtomicBool::new(false),
            g_shared: Mutex::new(GSharedState {
                on_claim_event: None,
            }),
            m_violation_total: Arc::clone(&m_violation_total),
            handles_state: Mutex::new(HandlesState {
                worker_handles: Vec::with_capacity(worker_count),
                housekeeper: None,
                c_thread: None,
                prejoined_workers: 0,
            }),
            hk_stop: Arc::new(AtomicBool::new(false)),
            joined: AtomicBool::new(false),
            #[cfg(test)]
            test_hooks,
        });

        let mut spawned_handles = Vec::with_capacity(worker_count);
        for worker_id in 0..worker_count {
            let cw = Arc::clone(&core);
            match std::thread::Builder::new().name(format!("exp-exec-{worker_id}")).spawn(move || {
                let _ = catch_unwind(AssertUnwindSafe(|| worker_loop(cw.clone(), worker_id)));
                cw.workers_alive.fetch_sub(1, Ordering::AcqRel);
                if uses_direct_g_park(&cw) {
                    cw.tables.with_group(0, |_| cw.g_cv.notify_all());
                }
                cw.park_hub.notify_all_lifecycle();
            }) {
                Ok(h) => {
                    #[cfg(test)]
                    BUILD_THREAD_SPAWNS.fetch_add(1, Ordering::Relaxed);
                    spawned_handles.push(h)
                }
                Err(_) => {
                    core.workers_alive.store(spawned_handles.len(), Ordering::Release);
                    close_core_mode(&core, CloseMode::Cancel);
                    for h in spawned_handles {
                        let _ = h.join();
                    }
                    return Err(TopologyConfigError::InvalidGeometry);
                }
            }
        }

        lock_plain(&core.handles_state).worker_handles = spawned_handles;

        if policy.c_enabled || topology == TopologyKind::H {
            let weak: Weak<ExperimentExecutorCore> = Arc::downgrade(&core);
            let hk_stop = Arc::clone(&core.hk_stop);
            let is_h = topology == TopologyKind::H;
            let p_mirror = policy_mirror_of(&policy);
            let hk_handle = std::thread::Builder::new()
                .name("exp-housekeeper".to_string())
                .spawn(move || {
                    let mut epoch = 1u64;
                    while !hk_stop.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(2));
                        if hk_stop.load(Ordering::Acquire) {
                            break;
                        }
                        let Some(c) = weak.upgrade() else { break };
                        let now_ms = mono_now_ms();
                        c.cached_mono_ms.store(now_ms, Ordering::Relaxed);
                        if is_h {
                            if let Some(slot) = c.h_ctrl_slot() {
                                epoch = epoch.wrapping_add(1);
                                slot.publish(PolicySnapshot {
                                    epoch,
                                    expires_at_ms: now_ms.saturating_add(100),
                                    policy_mirror: p_mirror,
                                    flags: 0,
                                });
                            }
                        }
                    }
                });
            if let Ok(h) = hk_handle {
                #[cfg(test)]
                BUILD_THREAD_SPAWNS.fetch_add(1, Ordering::Relaxed);
                lock_plain(&core.handles_state).housekeeper = Some(h);
            }
        }

        if policy.c_enabled {
            if let Some(gate) = core.window_gate.as_ref() {
                let n_static = policy.static_window_n.max(1).min(worker_count as u32);
                let n_w = worker_count as u32;
                let ctrl = CController::new(n_w, n_static, 0.02, ControllerParams::formal_defaults());
                let reader = Arc::new(ExecutorQdReader { core: Arc::downgrade(&core) });
                let last_comp = AtomicU64::new(0);
                let gate_c = Arc::clone(gate);
                let comp_reader = move || {
                    let cur = gate_c.stats().comp_total_on_time;
                    let prev = last_comp.swap(cur, Ordering::Relaxed);
                    (cur.saturating_sub(prev), Some(20_000_000u64))
                };
                let c_thread = spawn_c_controller(ctrl, Arc::clone(gate), reader, Arc::new(comp_reader));
                #[cfg(test)]
                BUILD_THREAD_SPAWNS.fetch_add(1, Ordering::Relaxed);
                lock_plain(&core.handles_state).c_thread = Some(c_thread);
            }
        }

        Ok(Self { inner: core })
    }

    pub fn topology(&self) -> TopologyKind { self.inner.topology }
    pub fn policy_config(&self) -> ExperimentPolicyConfig { self.inner.policy }
    pub fn worker_count(&self) -> usize { self.inner.worker_count }
    pub fn class_registry(&self) -> &ClassRegistry { &self.inner.registry }
    pub fn class_id(&self, slot_index: u32) -> Result<ClassId, ClassIdError> { self.inner.registry.id(slot_index) }

    pub fn submit<H, F, R>(&self, item: SubmitItem<H, F>) -> Result<ExperimentTaskHandle<R>, SubmitErrorOf<SubmitItem<H, F>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
    {
        let core = &self.inner;
        if core.close_state.load(Ordering::Acquire) != CLOSE_OPEN || core.park_hub.helper_exhausted() {
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            if core.park_hub.helper_exhausted() {
                close_core_mode(core, CloseMode::Cancel);
            }
            return Err(SubmitErrorOf { kind: SubmitErrorKind::Closed, item });
        }
        if item.options.class_id.registry_tag != core.registry_tag {
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            return Err(SubmitErrorOf { kind: SubmitErrorKind::ForeignClassRegistry, item });
        }
        if item.options.class_id.slot() >= core.k as u32 {
            let got = item.options.class_id.slot();
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            return Err(SubmitErrorOf { kind: SubmitErrorKind::InvalidClass { got, max_k: core.k as u32 }, item });
        }
        if usize::from(item.options.weight_tier) >= core.w {
            let got = item.options.weight_tier;
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            return Err(SubmitErrorOf { kind: SubmitErrorKind::InvalidTier { got, max_w: core.w as u8 }, item });
        }

        let charge = tb_core::live_charge::<F>();
        if core.budget.pending_queued.load(Ordering::Acquire).saturating_add(1) > core.budget.max_pending_tasks {
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            return Err(SubmitErrorOf {
                kind: SubmitErrorKind::QueueSoftCapExceeded { cap: core.budget.max_pending_tasks },
                item,
            });
        }
        if !core.budget.try_reserve_batch(charge, 1) {
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            let avail = core.budget.metadata_budget.saturating_sub(core.budget.live_bytes());
            return Err(SubmitErrorOf {
                kind: SubmitErrorKind::MetadataBudgetExhausted { need: charge, avail },
                item,
            });
        }

        let t = usize::from(item.options.weight_tier);
        let c = item.options.class_id.slot() as usize;
        let g = core.tables.group_of(t, c);
        let ct = CancelToken::new();
        let slot = make_slot_for_experiment(charge, ct);
        let mut item_opt = Some(item);
        let mut rejected = false;
        let mut seq_exhausted = false;
        let mut out_handle: Option<TaskHandle<R>> = None;

        // 发号移入分组锁内：同桶提交的 seq 序 == push 序（每桶物理队列顺序与 enqueue_seq 严格一致），
        // 且消除 seq_mu 全局串行——单点提交全程只取 1 次目标分组锁。
        let gsel = if matches!(core.topology, TopologyKind::GPoc | TopologyKind::GWin) { 0 } else { g };
        core.tables.with_group(gsel, |gd| {
            if core.close_state.load(Ordering::Acquire) != CLOSE_OPEN || core.park_hub.helper_exhausted() {
                rejected = true;
                return;
            }
            let Ok(seq) = core
                .next_enqueue_seq
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| cur.checked_add(1))
            else {
                seq_exhausted = true;
                return;
            };
            let it = item_opt.take().expect("item taken once after admission pass");
            let cancellable = it.options.cancellable;
            core.admitted_total.fetch_add(1, Ordering::Relaxed);
            push_envelope_locked(
                gd,
                t,
                c,
                core.k,
                build_envelope::<H, F, R>(it, &slot, seq),
                &core.capacity_bytes,
                &core.floor_heads,
            );
            if uses_direct_g_park(core) {
                core.g_cv.notify_all();
            }
            out_handle = Some(TaskHandle::new(seq, Arc::clone(&slot), cancellable));
        });

        if seq_exhausted {
            core.budget.release_one(charge);
            core.seq_exhausted_events.fetch_add(1, Ordering::Relaxed);
            close_core_mode(core, CloseMode::Drain);
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            let original = item_opt.take().expect("rejected item still owned");
            return Err(SubmitErrorOf { kind: SubmitErrorKind::Closed, item: original });
        }

        if rejected {
            core.budget.release_one(charge);
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            if core.park_hub.helper_exhausted() {
                close_core_mode(core, CloseMode::Cancel);
            }
            let original = item_opt.take().expect("rejected item still owned");
            return Err(SubmitErrorOf { kind: SubmitErrorKind::Closed, item: original });
        }

        core.note_watermark();
        let target = [if core.park_hub.layout.is_single_group {
            0
        } else {
            stripe_of(g, core.park_hub.layout.p_resp.max(1))
        }];
        if !uses_direct_g_park(core)
            && matches!(core.park_hub.publish_enqueue_and_notify(&target[..]), EnqueueNotifyResult::HelperGenExhausted)
        {
            close_core_mode(core, CloseMode::Cancel);
        }

        Ok(ExperimentTaskHandle::new(
            out_handle.expect("admitted single handle present"),
            Arc::clone(&core.budget),
            charge,
        ))
    }

    pub fn submit_batch<H, F, R>(&self, items: Vec<SubmitItem<H, F>>) -> Result<Vec<ExperimentTaskHandle<R>>, SubmitErrorOf<Vec<SubmitItem<H, F>>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
    {
        let core = &self.inner;
        let n = items.len();
        if core.close_state.load(Ordering::Acquire) != CLOSE_OPEN || core.park_hub.helper_exhausted() {
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            if core.park_hub.helper_exhausted() {
                close_core_mode(core, CloseMode::Cancel);
            }
            return Err(SubmitErrorOf { kind: SubmitErrorKind::Closed, item: items });
        }
        for item in &items {
            if item.options.class_id.registry_tag != core.registry_tag {
                core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
                return Err(SubmitErrorOf { kind: SubmitErrorKind::ForeignClassRegistry, item: items });
            }
            if item.options.class_id.slot() >= core.k as u32 {
                let got = item.options.class_id.slot();
                core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
                return Err(SubmitErrorOf { kind: SubmitErrorKind::InvalidClass { got, max_k: core.k as u32 }, item: items });
            }
            if usize::from(item.options.weight_tier) >= core.w {
                let got = item.options.weight_tier;
                core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
                return Err(SubmitErrorOf { kind: SubmitErrorKind::InvalidTier { got, max_w: core.w as u8 }, item: items });
            }
        }
        if n == 0 {
            return Ok(Vec::new());
        }

        let charge = tb_core::live_charge::<F>();
        let total_charge = charge.saturating_mul(n);
        let cur_p = core.budget.pending_queued.load(Ordering::Acquire);
        let would_cap = cur_p.saturating_add(n) > core.budget.max_pending_tasks;
        if would_cap {
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            return Err(SubmitErrorOf {
                kind: SubmitErrorKind::QueueSoftCapExceeded { cap: core.budget.max_pending_tasks },
                item: items,
            });
        }
        if !core.budget.try_reserve_batch(total_charge, n) {
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            let avail = core.budget.metadata_budget.saturating_sub(core.budget.live_bytes());
            return Err(SubmitErrorOf {
                kind: SubmitErrorKind::MetadataBudgetExhausted { need: total_charge, avail },
                item: items,
            });
        }

        let rollback_budget = || {
            for _ in 0..n {
                core.budget.release_one(charge);
            }
        };

        // 序号整批原子预领：u64 溢出时整批原样拒绝并进入 Drain 关闭门（已入队任务正常排空）。
        // fetch_update 替代 seq_mu：发号区间只剩一次 CAS，无全局互斥串行。
        let n_u64 = u64::try_from(n).unwrap_or(u64::MAX);
        let seq_start = match core.next_enqueue_seq.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| cur.checked_add(n_u64)) {
            Ok(start) => start,
            Err(_) => {
                core.seq_exhausted_events.fetch_add(1, Ordering::Relaxed);
                rollback_budget();
                close_core_mode(core, CloseMode::Drain);
                core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
                return Err(SubmitErrorOf { kind: SubmitErrorKind::Closed, item: items });
            }
        };

        // 锁外预构建槽位（不消费 items 闭包；若入队闸拒绝可零副作用释放）。
        let mut prebuilt: Vec<(Arc<TaskSlot>, usize, usize)> = Vec::with_capacity(n);
        for item in &items {
            let t = usize::from(item.options.weight_tier);
            let c = item.options.class_id.slot() as usize;
            let ct = CancelToken::new();
            prebuilt.push((make_slot_for_experiment(charge, ct), t, c));
        }

        let is_g = matches!(core.topology, TopologyKind::GPoc | TopologyKind::GWin);
        let mut items_opt = Some(items);
        let mut rejected_closed = false;
        let mut target_stripes: Vec<usize> = Vec::new();
        let mut out_handles: Vec<TaskHandle<R>> = Vec::with_capacity(n);

        if is_g {
            core.tables.with_group(0, |gd| {
                if core.close_state.load(Ordering::Acquire) != CLOSE_OPEN || core.park_hub.helper_exhausted() {
                    rejected_closed = true;
                    return;
                }
                let owned_items = items_opt.take().expect("batch taken once").into_iter();
                core.admitted_total.fetch_add(n as u64, Ordering::Relaxed);
                let mut seq = seq_start;
                for ((slot, t, c), item_box) in prebuilt.iter().zip(owned_items) {
                    let cancellable = item_box.options.cancellable;
                    let env = build_envelope::<H, F, R>(item_box, slot, seq);
                    push_envelope_locked(gd, *t, *c, core.k, env, &core.capacity_bytes, &core.floor_heads);
                    out_handles.push(TaskHandle::new(seq, Arc::clone(slot), cancellable));
                    seq += 1;
                }
                if uses_direct_g_park(core) {
                    core.g_cv.notify_all();
                }
            });
            target_stripes.push(0);
        } else {
            // 按目标分组稳定归集（稳定排序保持同组内原始顺序 ⇒ 同桶 seq 序 == push 序），
            // commit_mu 内每非空组只取放一次分组锁（替代逐任务 128 次锁操作）。
            let mut order: Vec<u32> = (0..n as u32).collect();
            order.sort_by_key(|&i| {
                let (t, c) = (prebuilt[i as usize].1, prebuilt[i as usize].2);
                core.tables.group_of(t, c)
            });
            let mut runs: Vec<(usize, usize, usize)> = Vec::new();
            let mut idx = 0usize;
            while idx < order.len() {
                let (t0, c0) = (prebuilt[order[idx] as usize].1, prebuilt[order[idx] as usize].2);
                let g0 = core.tables.group_of(t0, c0);
                let mut end = idx + 1;
                while end < order.len() {
                    let (t, c) = (prebuilt[order[end] as usize].1, prebuilt[order[end] as usize].2);
                    if core.tables.group_of(t, c) != g0 {
                        break;
                    }
                    end += 1;
                }
                runs.push((g0, idx, end));
                idx = end;
            }
            core.gcst_committer.with_commit(|_| {
                if core.close_state.load(Ordering::Acquire) != CLOSE_OPEN || core.park_hub.helper_exhausted() {
                    rejected_closed = true;
                    return;
                }
                core.admitted_total.fetch_add(n as u64, Ordering::Relaxed);
                // 批内任务按原始下标 O(1) 移动消费（Vec<Option<_>> 槽位，零逐元素 clone）。
                let mut slots: Vec<Option<SubmitItem<H, F>>> =
                    items_opt.take().expect("batch taken once").into_iter().map(Some).collect();
                let mut handles_by_pos: Vec<Option<TaskHandle<R>>> = (0..n).map(|_| None).collect();
                for &(g, s0, s1) in &runs {
                    core.tables.with_group(g, |gd| {
                        for &i in &order[s0..s1] {
                            let i = i as usize;
                            let (slot_i, t_i, c_i) = (&prebuilt[i].0, prebuilt[i].1, prebuilt[i].2);
                            let it = slots[i].take().expect("item consumed exactly once");
                            let cancellable = it.options.cancellable;
                            let seq_i = seq_start + i as u64;
                            let env = build_envelope::<H, F, R>(it, slot_i, seq_i);
                            push_envelope_locked(
                                gd,
                                t_i,
                                c_i,
                                core.k,
                                env,
                                &core.capacity_bytes,
                                &core.floor_heads,
                            );
                            handles_by_pos[i] = Some(TaskHandle::new(seq_i, Arc::clone(slot_i), cancellable));
                        }
                        let stripe = stripe_of(g, core.park_hub.layout.p_resp.max(1));
                        if !target_stripes.contains(&stripe) {
                            target_stripes.push(stripe);
                        }
                    });
                }
                out_handles.extend(handles_by_pos.into_iter().map(|h| h.expect("admitted item produced handle")));
            });
        }

        if rejected_closed {
            rollback_budget();
            core.submit_rejected_total.fetch_add(1, Ordering::Relaxed);
            if core.park_hub.helper_exhausted() {
                close_core_mode(core, CloseMode::Cancel);
            }
            let original = items_opt.take().expect("rejected batch still owned");
            return Err(SubmitErrorOf { kind: SubmitErrorKind::Closed, item: original });
        }
        core.note_watermark();
        if is_g {
            target_stripes.push(0);
        }
        target_stripes.sort_unstable();
        target_stripes.dedup();
        if !uses_direct_g_park(core)
            && matches!(core.park_hub.publish_enqueue_and_notify(&target_stripes), EnqueueNotifyResult::HelperGenExhausted)
        {
            close_core_mode(core, CloseMode::Cancel);
        }

        Ok(out_handles
            .into_iter()
            .map(|h| ExperimentTaskHandle::new(h, Arc::clone(&core.budget), charge))
            .collect())
    }

    pub fn window_gate_stats(&self) -> Option<GateStats> { self.inner.window_gate.as_ref().map(|g| g.stats()) }

    /// 本实例自启动以来违反公平帽 M 的真实次数（`fairness_cap == None` 恒 0；正确实现恒 0）。
    /// 计数点：G 的分组锁提交域与 GCST 的 commit_mu 提交域中，非 floor 提交使
    /// `since_last_floor_pop` 越过 M 的时刻（`fetch_add` 一次一个机器字，热路径零额外扫描）。
    pub fn m_violation_count(&self) -> u64 { self.inner.m_violation_total.load(Ordering::Relaxed) }

    #[cfg(test)]
    pub(crate) fn force_m_violation_tick_for_test(&self) {
        self.inner.m_violation_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn close(&self, mode: CloseMode) -> bool { close_core_mode(&self.inner, mode) }

    pub fn join(self) -> ExperimentJoinReport {
        self.close(CloseMode::Drain);
        let out = self.join_all_workers();
        self.inner.joined.store(true, Ordering::Release);
        out
    }

    pub fn join_timeout(&mut self, dur: Duration) -> Option<ExperimentJoinReport> {
        let start = Instant::now();
        loop {
            if self.inner.workers_alive.load(Ordering::Acquire) == 0 {
                let mut hs = lock_plain(&self.inner.handles_state);
                let handles = std::mem::take(&mut hs.worker_handles);
                let mut still = Vec::new();
                for h in handles {
                    if h.is_finished() {
                        let _ = h.join();
                        hs.prejoined_workers += 1;
                    } else {
                        still.push(h);
                    }
                }
                hs.worker_handles = still;
                if hs.worker_handles.is_empty() {
                    let joined_n = hs.prejoined_workers;
                    drop(hs);
                    self.inner.joined.store(true, Ordering::Release);
                    return Some(build_join_report(&self.inner, joined_n));
                }
            }
            let elapsed = start.elapsed();
            if elapsed >= dur {
                return None;
            }
            std::thread::sleep((dur - elapsed).min(Duration::from_millis(2)));
        }
    }

    pub fn metrics_snapshot(&self) -> ExperimentMetrics {
        let core = &self.inner;
        let mut depths = [0usize; 64];
        let mut pending_total = 0usize;
        let mut cap_bytes = 0usize;
        for g in 0..core.tables.group_count() {
            let (pend, cap) = core.tables.with_group(g, |gd| {
                for b in &gd.buckets {
                    let idx = b.c as usize;
                    if idx < depths.len() {
                        depths[idx] += b.tag_len;
                    }
                }
                (gd.pending_in_group as usize, gd.buckets.iter().map(|b| b.q.capacity() * std::mem::size_of::<Envelope>()).sum::<usize>())
            });
            pending_total = pending_total.saturating_add(pend);
            cap_bytes = cap_bytes.saturating_add(cap);
        }
        core.capacity_bytes.store(cap_bytes, Ordering::Relaxed);
        core.note_watermark();

        let (since_last_floor_pop, basin_switches, committed_total) = if matches!(core.topology, TopologyKind::GPoc | TopologyKind::GWin) {
            (
                core.g_since_last_floor_pop.load(Ordering::Relaxed),
                core.g_basin_switches.load(Ordering::Relaxed),
                core.g_committed_total.load(Ordering::Relaxed),
            )
        } else {
            core.gcst_committer.with_commit(|s| (s.since_last_floor_pop, s.basin_switches, s.committed_total))
        };
        let live_bytes_used = core.budget.live_bytes();
        ExperimentMetrics {
            pending_total,
            running_total: core.running_total.load(Ordering::Acquire),
            inflight_count: core.running_total.load(Ordering::Acquire),
            workers_alive: core.workers_alive.load(Ordering::Acquire),
            since_last_floor_pop,
            basin_switches,
            committed_total,
            admitted_total: core.admitted_total.load(Ordering::Acquire),
            completed_total: core.completed_total.load(Ordering::Acquire),
            cancelled_before_start_total: core.cancelled_before_start_total.load(Ordering::Acquire),
            cancelled_coop_total: core.cancelled_coop_total.load(Ordering::Acquire),
            panicked_total: core.panicked_total.load(Ordering::Acquire),
            worker_exit_total: core.worker_exit_total.load(Ordering::Acquire),
            result_unobserved: 0,
            submit_rejected_total: core.submit_rejected_total.load(Ordering::Acquire),
            seq_exhausted_events: core.seq_exhausted_events.load(Ordering::Acquire),
            capacity_bytes_used: cap_bytes,
            live_bytes_used,
            metadata_used_total: cap_bytes.saturating_add(live_bytes_used),
            metadata_budget: core.budget.metadata_budget,
            max_pending_tasks: core.budget.max_pending_tasks,
            peak_high_watermark: core.peak_queue_watermark.load(Ordering::Acquire).max(core.budget.peak_high_watermark.load(Ordering::Acquire)),
            class_queue_depth: depths[..core.k.min(64)].to_vec(),
            helper_exhausted: core.park_hub.helper_exhausted(),
        }
    }

    pub fn memory_report(&self) -> ExperimentMemoryReport {
        let core = &self.inner;
        let m = self.metrics_snapshot();
        let p_eff = core.park_hub.layout.p_park;
        make_memory_report(
            core.topology,
            core.tables.group_count(),
            core.worker_count,
            core.w,
            core.k,
            p_eff,
            m.capacity_bytes_used,
            m.live_bytes_used,
            m.peak_high_watermark,
            core.budget.metadata_budget,
        )
    }

    pub fn abi_size_report(topology: TopologyKind, n_groups: usize, n_workers: usize, w: usize, k: usize, p_park: usize) -> ExperimentMemoryReport {
        make_memory_report(topology, n_groups, n_workers, w, k, p_park, 0, 0, 0, DEFAULT_METADATA_BUDGET)
    }

    #[cfg(test)]
    pub(crate) fn next_enqueue_seq_value(&self) -> u64 { self.inner.next_enqueue_seq.load(Ordering::Acquire) }
    #[cfg(test)]
    pub(crate) fn set_next_enqueue_seq_for_test(&self, v: u64) { self.inner.next_enqueue_seq.store(v, Ordering::Release); }
    #[cfg(test)]
    pub(crate) fn fatal_reason_code(&self) -> u8 { self.inner.park_hub.fatal_reason.load(Ordering::Acquire) }

    fn join_all_workers(&self) -> ExperimentJoinReport {
        let (handles, hk, c_thread, prejoined) = {
            let mut hs = lock_plain(&self.inner.handles_state);
            (
                std::mem::take(&mut hs.worker_handles),
                hs.housekeeper.take(),
                hs.c_thread.take(),
                hs.prejoined_workers,
            )
        };
        drop(c_thread);
        if let Some(h) = hk {
            let _ = h.join();
        }
        let mut joined_now = 0usize;
        for h in handles {
            let _ = h.join();
            joined_now += 1;
        }
        self.inner.joined.store(true, Ordering::Release);
        build_join_report(&self.inner, prejoined + joined_now)
    }
}

impl Drop for ExperimentExecutor {
    fn drop(&mut self) {
        if !self.inner.joined.load(Ordering::Acquire) {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                if self.inner.close_state.load(Ordering::Acquire) == CLOSE_OPEN {
                    close_core_mode(&self.inner, CloseMode::Cancel);
                }
                self.join_all_workers();
            }));
        }
    }
}

fn policy_mirror_of(policy: &ExperimentPolicyConfig) -> u32 {
    (u32::from(policy.sticky)) | (u32::from(policy.tier_highest) << 1) | (u32::from(policy.c_enabled) << 2)
}

fn build_envelope<H, F, R>(item: SubmitItem<H, F>, slot: &Arc<TaskSlot>, seq: u64) -> Envelope
where
    H: 'static + Send + Sync,
    R: Send + 'static,
    F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
{
    let SubmitItem { options, handle, job } = item;
    let cancel_token = slot.cancel_token.clone();
    let run: JobRun = Box::new(move |token: CancelToken| match job(token, handle) {
        TaskExit::Completed(v) => (TaskOutcome::Completed, Some(Box::new(v) as Box<dyn std::any::Any + Send>)),
        TaskExit::Cancelled => (TaskOutcome::CancelledCooperative, None),
    });
    Envelope {
        task_id: seq,
        enqueue_seq: seq,
        cancellable: options.cancellable,
        cancel_token,
        slot: Arc::clone(slot),
        run: Some(run),
    }
}

fn make_memory_report(
    topology: TopologyKind,
    n_groups: usize,
    n_workers: usize,
    w: usize,
    k: usize,
    p_park: usize,
    cap_now: usize,
    live_now: usize,
    peak: usize,
    budget: usize,
) -> ExperimentMemoryReport {
    let delta = compute_delta_h_fixed_bytes(topology, n_groups, n_workers, w, k, p_park);
    ExperimentMemoryReport {
        delta_h_fixed_bytes: delta,
        delta_h_fixed_limit_bytes: FIXED_H_LIMIT,
        h_fixed_gate_ok: delta <= FIXED_H_LIMIT,
        capacity_bytes_used_now: cap_now,
        live_bytes_used_now: live_now,
        topology_queue_budget_now: cap_now.saturating_add(live_now),
        peak_high_watermark: peak.max(cap_now.saturating_add(live_now)),
        metadata_budget: budget,
        budget_gate_ok: peak.max(cap_now.saturating_add(live_now)) <= budget,
        size_of_local_bucket: std::mem::size_of::<super::types::LocalBucket>(),
        size_of_envelope: std::mem::size_of::<Envelope>(),
        size_of_mutex_unit: std::mem::size_of::<super::lock_audit::AuditMutex<GroupShardData>>(),
        size_of_condvar: std::mem::size_of::<Condvar>(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiered_basin::{SubmitOptions, WaitOutcome};
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    fn submit_opts(cid: ClassId, tier: u8) -> SubmitOptions {
        SubmitOptions { weight_tier: tier, class_id: cid, cancellable: true }
    }

    #[test]
    fn t_executor_public_outcome_five_variants_and_join_conservation() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let exec = ExperimentExecutor::builder(4, 4).worker_count(4).build().expect("valid");
        let c0 = exec.class_id(0).unwrap();

        let h_done = exec.submit(SubmitItem {
            options: submit_opts(c0, 0),
            handle: 10usize,
            job: |_ct, x| TaskExit::Completed(x + 32),
        }).unwrap();
        let h_coop = exec.submit(SubmitItem {
            options: submit_opts(c0, 1),
            handle: 0u32,
            job: |_ct, _| -> TaskExit<u32> { TaskExit::Cancelled },
        }).unwrap();
        let h_panic = exec.submit(SubmitItem {
            options: submit_opts(c0, 2),
            handle: (),
            job: |_ct, _| -> TaskExit<()> { panic!("injected user panic") },
        }).unwrap();

        exec.close(CloseMode::Drain);
        assert_eq!(h_done.wait_timeout(Duration::from_secs(5)), WaitOutcome::Completed(42));
        assert_eq!(h_coop.wait_timeout(Duration::from_secs(5)), WaitOutcome::Cancelled(crate::tiered_basin::CancelKind::Cooperative));
        assert_eq!(h_panic.wait_timeout(Duration::from_secs(5)), WaitOutcome::Panicked);
        assert_eq!(h_done.outcome(), Some(TaskOutcome::Completed));
        assert_eq!(h_coop.outcome(), Some(TaskOutcome::CancelledCooperative));
        assert_eq!(h_panic.outcome(), Some(TaskOutcome::Panicked));
        drop((h_done, h_coop, h_panic));
        let rep1 = exec.join();
        assert_eq!(rep1.five_outcome_sum(), 3);
        assert_eq!(rep1.workers_joined, 4);

        let exec2 = ExperimentExecutor::builder(4, 4).worker_count(1).build().expect("valid");
        let c0b = exec2.class_id(0).unwrap();
        let (tx, rx) = mpsc::channel::<()>();
        let first = exec2.submit(SubmitItem {
            options: submit_opts(c0b, 0),
            handle: (),
            job: move |_ct, _| {
                let _ = rx.recv_timeout(Duration::from_secs(5));
                TaskExit::Completed(())
            },
        }).unwrap();
        let queued = exec2.submit(SubmitItem {
            options: submit_opts(c0b, 0),
            handle: (),
            job: |_ct, _| TaskExit::Completed(()),
        }).unwrap();
        let t0 = Instant::now();
        while exec2.metrics_snapshot().running_total == 0 && t0.elapsed() < Duration::from_secs(2) {
            std::thread::yield_now();
        }
        exec2.close(CloseMode::Cancel);
        tx.send(()).unwrap();
        assert_eq!(first.wait_timeout(Duration::from_secs(5)), WaitOutcome::Completed(()));
        assert_eq!(queued.wait_timeout(Duration::from_secs(5)), WaitOutcome::Cancelled(crate::tiered_basin::CancelKind::BeforeStart));
        assert_eq!(queued.outcome(), Some(TaskOutcome::CancelledBeforeStart));
        drop((first, queued));
        let rep = exec2.join();
        assert_eq!(rep.workers_joined, 1);
        assert_eq!(rep.admitted_total, 2);
        assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
        assert_eq!(rep.completed_total, 1);
        assert_eq!(rep.cancelled_before_start_total, 1);

        let ct = CancelToken::new();
        let slot = make_slot_for_experiment(128, ct);
        assert!(tb_core::write_terminal_once(&slot, TaskOutcome::WorkerExit, None));
        assert!(!tb_core::write_terminal_once(&slot, TaskOutcome::Completed, None));
        assert_eq!(slot.outcome(), Some(TaskOutcome::WorkerExit));
        let rep_w = ExperimentJoinReport {
            workers_joined: 1,
            admitted_total: 1,
            completed_total: 0,
            cancelled_before_start_total: 0,
            cancelled_cooperative_total: 0,
            panicked_total: 0,
            worker_exit_total: 1,
        };
        assert_eq!(rep_w.five_outcome_sum(), rep_w.admitted_total);
    }

    struct PanicOnDropHandle(Arc<AtomicUsize>);
    impl Drop for PanicOnDropHandle {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
            panic!("user handle Drop panic");
        }
    }

    #[test]
    fn t_executor_close_cancel_drop_panic_safety_unit() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let exec = ExperimentExecutor::builder(4, 4).worker_count(1).build().expect("valid");
        let cid = exec.class_id(0).unwrap();
        let (tx, rx) = mpsc::channel::<()>();
        let running = exec.submit(SubmitItem {
            options: submit_opts(cid, 0),
            handle: (),
            job: move |_ct, _| {
                let _ = rx.recv_timeout(Duration::from_secs(5));
                TaskExit::Completed(())
            },
        }).unwrap();
        let t0 = Instant::now();
        while exec.metrics_snapshot().running_total == 0 && t0.elapsed() < Duration::from_secs(2) {
            std::thread::yield_now();
        }
        let drops = Arc::new(AtomicUsize::new(0));
        let mut queued_handles = Vec::new();
        for _ in 0..4 {
            let d = Arc::clone(&drops);
            queued_handles.push(exec.submit(SubmitItem {
                options: submit_opts(cid, 0),
                handle: PanicOnDropHandle(d),
                job: |_ct, h| {
                    drop(h);
                    TaskExit::Completed(())
                },
            }).unwrap());
        }
        assert!(exec.close(CloseMode::Cancel));
        assert!(!exec.close(CloseMode::Cancel), "close must be idempotent");
        tx.send(()).unwrap();
        assert_eq!(running.wait_timeout(Duration::from_secs(5)), WaitOutcome::Completed(()));
        for h in &queued_handles {
            assert_eq!(h.wait_timeout(Duration::from_secs(5)), WaitOutcome::Cancelled(crate::tiered_basin::CancelKind::BeforeStart));
        }
        assert_eq!(drops.load(Ordering::SeqCst), 4, "all 4 cancelled closure handles dropped");
        drop((running, queued_handles));
        let rep = exec.join();
        assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
        assert_eq!(rep.cancelled_before_start_total, 4);
        assert_eq!(rep.completed_total, 1);
    }

    #[test]
    fn t_executor_admission_retry_kinds_and_open_rejection_counter() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let exec = ExperimentExecutor::builder(2, 2)
            .worker_count(2)
            .max_pending_tasks(3)
            .build()
            .expect("valid");
        let cid = exec.class_id(0).unwrap();
        let mk = || SubmitItem {
            options: submit_opts(cid, 0),
            handle: 7u32,
            job: |_ct: CancelToken, v: u32| TaskExit::Completed(v),
        };
        let h1 = exec.submit(mk()).expect("1 admitted");
        let h2 = exec.submit(mk()).expect("2 admitted");
        let h3 = exec.submit(mk()).expect("3 admitted");
        let err = exec.submit(mk()).err().expect("4th rejected by soft cap");
        assert_eq!(err.kind(), &SubmitErrorKind::QueueSoftCapExceeded { cap: 3 });
        assert_eq!(err.item_ref().handle, 7);
        let retry_item = err.into_item();
        drop((h1, h2, h3));
        let h4 = exec.submit(retry_item).expect("retry after handle drop succeeds");
        drop(h4);
        assert!(exec.metrics_snapshot().submit_rejected_total >= 1);
        exec.close(CloseMode::Drain);
        let closed_err = exec.submit(mk()).err().expect("closed rejects");
        assert_eq!(closed_err.kind(), &SubmitErrorKind::Closed);
        let rep = exec.join();
        assert_eq!(rep.five_outcome_sum(), rep.admitted_total);

        let small = ExperimentExecutor::builder(2, 2)
            .worker_count(2)
            .metadata_budget(512)
            .max_pending_tasks(10_000)
            .build()
            .expect("valid small budget");
        let scid = small.class_id(0).unwrap();
        let smk = || SubmitItem {
            options: submit_opts(scid, 0),
            handle: 7u32,
            job: |_ct: CancelToken, v: u32| TaskExit::Completed(v),
        };
        let mut kept = Vec::new();
        let mut got_budget_err = false;
        for _ in 0..20 {
            match small.submit(smk()) {
                Ok(h) => kept.push(h),
                Err(e) => {
                    assert!(matches!(e.kind(), SubmitErrorKind::MetadataBudgetExhausted { .. }), "unexpected kind: {:?}", e.kind());
                    got_budget_err = true;
                    break;
                }
            }
        }
        assert!(got_budget_err, "tight budget must produce MetadataBudgetExhausted");
        drop(kept);
        small.close(CloseMode::Cancel);
        let _ = small.join();
    }

    // 原慢路径参考实现（直通改动前算法原样保留于测试）：用于逐 pop 对拍验证 L3 直通等价性。
    fn g_claim_p_slow_ref<P: PolicySpec>(
        core: &Arc<ExperimentExecutorCore>,
        local: &mut WorkerLocal,
        cached_mono_ms: u64,
    ) -> Option<ClaimedTask> {
        let saved_pops = local.pops_since_clock;
        let gate_opt = if core.has_downstream_classes { core.window_gate.as_ref() } else { None };
        let mut leftover_permit: Option<LeasePermit> = None;
        let policy = core.policy;
        let k = core.k;
        let fallback_now = local.sticky_started_at;
        let amort_due = !P::NONSTICKY
            && policy.t_limit != Duration::MAX
            && policy.clock_check_interval > 0
            && local.pops_since_clock.saturating_add(1) >= policy.clock_check_interval;
        let mut now_opt: Option<Instant> = None;

        let result = core.tables.with_group(0, |gd| {
            let d_lease_ok = match gate_opt {
                Some(g) => g.lease_ok_snapshot(),
                None => true,
            };
            let mut cands = [MaybeUninit::uninit(); MAX_G_CANDS];
            let mut n_cands = 0usize;
            for b in &gd.buckets {
                if n_cands >= MAX_G_CANDS {
                    break;
                }
                let t = b.t as usize;
                let c = b.c as usize;
                let is_d = core.requires_downstream.get(c).copied().unwrap_or(false);
                if is_floor_eligible(b.tag_len, is_d, d_lease_ok) {
                    cands[n_cands].write(BucketCandidate {
                        t,
                        c,
                        head_seq: b.q.front().map_or(u64::MAX, |e| e.enqueue_seq),
                        tag_len: b.tag_len,
                        is_d_bucket: is_d,
                    });
                    n_cands += 1;
                }
            }
            if n_cands == 0 {
                return None;
            }
            let cands_slice: &[BucketCandidate] =
                unsafe { std::slice::from_raw_parts(cands.as_ptr() as *const BucketCandidate, n_cands) };
            if amort_due {
                now_opt = Some(read_pop_now());
            }
            let floor_due = is_floor_due(core.g_since_last_floor_pop.load(Ordering::Relaxed), policy.fairness_cap);
            let (sel, is_floor) = if floor_due {
                let cand = pick_oldest_candidate(cands_slice)?;
                (SelectOutcome::KeepCurrent { coord: (cand.t, cand.c) }, true)
            } else {
                let t_expired_now = match now_opt {
                    Some(now) => now.saturating_duration_since(local.sticky_started_at) >= policy.t_limit,
                    None => false,
                };
                let input = SelectionInput {
                    candidates: cands_slice,
                    local,
                    sticky_q_bounded: policy.sticky_q_bounded,
                    q_limit: policy.q_limit,
                    t_limit: policy.t_limit,
                    now: now_opt.unwrap_or(fallback_now),
                    tier_rr_cursor: core.g_tier_rr_cursor.load(Ordering::Relaxed),
                    c_rr_cursor: std::array::from_fn(|i| core.g_c_rr_cursor[i].load(Ordering::Relaxed)),
                };
                let sel = select_bucket_p_indexed::<P>(&input, t_expired_now, core.w as u32, core.k as u32);
                if matches!(sel, SelectOutcome::Empty) {
                    return None;
                }
                (sel, false)
            };
            let coord = match sel {
                SelectOutcome::Empty => return None,
                SelectOutcome::KeepCurrent { coord } | SelectOutcome::Reselect { coord, .. } => coord,
            };
            let coord_is_d = core.requires_downstream.get(coord.1).copied().unwrap_or(false);
            let permit = match gate_opt {
                Some(g) if coord_is_d => match g.try_acquire(cached_mono_ms) {
                    Some(p) => Some(p),
                    None => return None,
                },
                _ => None,
            };
            let Some(env) = pop_bucket_at_locked(gd, coord.0, coord.1, k, &core.floor_heads) else {
                leftover_permit = permit;
                return None;
            };
            core.g_committed_total.store(core.g_committed_total.load(Ordering::Relaxed).saturating_add(1), Ordering::Relaxed);
            if local.cur_basin != Some(coord) {
                core.g_basin_switches.store(core.g_basin_switches.load(Ordering::Relaxed).saturating_add(1), Ordering::Relaxed);
            }
            if is_floor {
                core.g_since_last_floor_pop.store(0, Ordering::Relaxed);
            } else {
                let next_since = core.g_since_last_floor_pop.load(Ordering::Relaxed).saturating_add(1);
                core.g_since_last_floor_pop.store(next_since, Ordering::Relaxed);
                if let Some(m) = policy.fairness_cap {
                    if next_since > m {
                        core.m_violation_total.fetch_add(1, Ordering::Relaxed);
                    }
                }
                if let SelectOutcome::Reselect { next_tier_rr, next_c_rr, .. } = sel {
                    core.g_tier_rr_cursor.store(next_tier_rr, Ordering::Relaxed);
                    for (i, &v) in next_c_rr.iter().enumerate() {
                        core.g_c_rr_cursor[i].store(v, Ordering::Relaxed);
                    }
                }
            }
            let action = decide_cursor_action::<P>(&sel, is_floor)
                .unwrap_or(CursorAction::AdoptSlice { basin: coord });
            let pop_now = match action {
                CursorAction::AdoptSlice { .. } => *now_opt.get_or_insert_with(read_pop_now),
                _ => now_opt.unwrap_or(fallback_now),
            };
            apply_cursor_action(&action, local, pop_now, policy.clock_check_interval.max(1));
            if core.g_has_hook.load(Ordering::Acquire) {
                let g = lock_plain(&core.g_shared);
                if let Some(hook) = &g.on_claim_event {
                    hook(coord.0, coord.1, env.enqueue_seq);
                }
            }
            Some(ClaimedTask { env, pop_now, lease_permit: permit })
        });
        drop(leftover_permit);
        if result.is_none() {
            rollback_pops_on_failure(local, saved_pops);
        }
        result
    }

    #[test]
    fn t_g_claim_l3_sticky_fastpath_64_pops_match_slow_reference() {
        type StickyP = PolicyImpl<false, false, false>;
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let mut policy = ExperimentPolicyConfig::stage_a();
        policy.q_limit = 128;
        policy.t_limit = Duration::from_secs(60);

        // 先用 blocker 占住唯一 worker，再向 4 个不同桶装不同负载；目标桶选 (t=1, c=1)，
        // 一旦游标重选 HighestNonEmpty 就会漂到 t=0 桶，从而对漂移具鉴别力。
        let make_case = || {
            let exec = ExperimentExecutor::builder(4, 2)
                .topology(TopologyKind::GPoc)
                .worker_count(1)
                .policy(policy)
                .build()
                .expect("valid G executor");
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let (entered_tx, entered_rx) = mpsc::channel::<()>();
            let cid = exec.class_id(0).unwrap();
            let blocker = exec.submit(SubmitItem {
                options: submit_opts(cid, 0),
                handle: (),
                job: move |_ct, _| {
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv_timeout(Duration::from_secs(15));
                    TaskExit::Completed(())
                },
            }).unwrap();
            entered_rx.recv_timeout(Duration::from_secs(5)).expect("blocker running");

            let mut seq = 100u64;
            for (t, c, count) in [(0usize, 0usize, 80usize), (1, 1, 96), (0, 2, 40), (1, 3, 30)] {
                exec.inner.tables.with_group(0, |gd| {
                    for _ in 0..count {
                        seq += 1;
                        let env = Envelope {
                            task_id: seq,
                            enqueue_seq: seq,
                            cancellable: true,
                            cancel_token: CancelToken::new(),
                            slot: make_slot_for_experiment(64, CancelToken::new()),
                            run: None,
                        };
                        push_envelope_locked(
                            gd,
                            t,
                            c,
                            exec.inner.k,
                            env,
                            &exec.inner.capacity_bytes,
                            &exec.inner.floor_heads,
                        );
                    }
                });
            }

            let events = Arc::new(std::sync::Mutex::new(Vec::new()));
            let events_h = Arc::clone(&events);
            {
                exec.inner.g_since_last_floor_pop.store(0, Ordering::Relaxed); // 清零 blocker 预填已消耗的 floor 计数，使 64 次连续直通起点严格为 0
                exec.inner.g_basin_switches.store(0, Ordering::Relaxed);
                let mut gex = lock_plain(&exec.inner.g_shared);
                gex.on_claim_event = Some(Arc::new(move |t, c, seq| {
                    events_h.lock().unwrap_or_else(PoisonError::into_inner).push((t, c, seq));
                }));
                exec.inner.g_has_hook.store(true, Ordering::Release);
            }
            (exec, release_tx, blocker, events)
        };

        let run_case = |use_fast: bool| {
            let (exec, release_tx, blocker, events) = make_case();
            let t0 = Instant::now();
            let mut local = WorkerLocal {
                cur_basin: Some((1, 1)),
                consumed_in_sticky: 0,
                sticky_started_at: t0,
                pops_since_clock: 0,
            };
            for step in 0..64u32 {
                let claimed = if use_fast {
                    g_claim_p::<StickyP>(&exec.inner, &mut local, 0)
                } else {
                    g_claim_p_slow_ref::<StickyP>(&exec.inner, &mut local, 0)
                }
                .expect("sticky bucket non-empty for 64 pops");
                assert_eq!(local.cur_basin, Some((1, 1)), "cur_basin drifted at step {step} (fast={use_fast})");
                assert_eq!(claimed.env.enqueue_seq, 181 + u64::from(step), "FIFO seq mismatch at step {step}");
                drop(claimed);
            }
            assert_eq!(local.consumed_in_sticky, 64);
            assert_eq!(local.sticky_started_at, t0, "ContinueSlice must not reset sticky_started_at");
            let pops_clock = local.pops_since_clock;
            assert_eq!(exec.inner.g_basin_switches.load(Ordering::Relaxed), 0);
            assert_eq!(exec.inner.g_since_last_floor_pop.load(Ordering::Relaxed), 64, "all 64 pops must be non-floor");
            assert_eq!(exec.inner.m_violation_total.load(Ordering::Relaxed), 0);
            let logged = events.lock().unwrap_or_else(PoisonError::into_inner).clone();
            assert_eq!(logged.len(), 64);
            assert!(logged.iter().all(|&(t, c, _)| (t, c) == (1, 1)));

            exec.close(CloseMode::Cancel);
            let _ = release_tx.send(());
            let _ = blocker.wait_timeout(Duration::from_secs(5));
            drop((release_tx, blocker));
            let _ = exec.join();
            (logged, pops_clock)
        };

        let (fast_log, fast_pops_clock) = run_case(true);
        let (slow_log, slow_pops_clock) = run_case(false);
        assert_eq!(fast_log, slow_log, "L3 fast path sequence must match slow-path reference");
        assert_eq!(fast_pops_clock, slow_pops_clock, "clock-amortization cursor must match");
    }

    #[test]
    fn t_executor_l6_local_outcome_flush_and_running_conservation() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let exec = ExperimentExecutor::builder(4, 4).worker_count(4).build().expect("valid");
        let cid = exec.class_id(0).unwrap();
        let mut handles = Vec::new();
        for i in 0..500u32 {
            handles.push(exec.submit(SubmitItem {
                options: submit_opts(cid, (i % 4) as u8),
                handle: i,
                job: |_ct, v: u32| {
                    for _ in 0..2_000 {
                        std::hint::spin_loop();
                    }
                    TaskExit::Completed(v)
                },
            }).unwrap());
        }
        for (i, h) in handles.iter().enumerate() {
            assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(i as u32));
        }
        let t0 = Instant::now();
        while exec.metrics_snapshot().running_total != 0 && t0.elapsed() < Duration::from_secs(5) {
            std::thread::yield_now();
        }
        let m = exec.metrics_snapshot();
        assert_eq!(m.running_total, 0);
        assert_eq!(m.admitted_total, 500);
        drop(handles);
        exec.close(CloseMode::Drain);
        let rep = exec.join();
        assert_eq!(rep.completed_total, 500);
        assert_eq!(rep.admitted_total, 500);
        assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
    }

    #[test]
    fn t_executor_gpoc_direct_park_repeated_park_wake_conservation() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let (tx, rx) = mpsc::channel();
        let test_thread = std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(AssertUnwindSafe(|| {
                let mut policy = ExperimentPolicyConfig::stage_a();
                policy.sticky = true;
                policy.fairness_cap = None;
                let exec = ExperimentExecutor::builder(4, 4)
                    .topology(TopologyKind::GPoc)
                    .worker_count(16)
                    .policy(policy)
                    .build()
                    .expect("valid GPoc direct-park executor");
                let mut total_submitted = 0u64;
                for _round in 0..30usize {
                    let mut handles = Vec::with_capacity(256);
                    for i in 0..256u32 {
                        let cid = exec.class_id(i % 4).unwrap();
                        let handle_val = total_submitted + u64::from(i);
                        let h = exec.submit(SubmitItem {
                            options: submit_opts(cid, (i % 2) as u8),
                            handle: handle_val,
                            job: |_ct, x: u64| TaskExit::Completed(x + 1),
                        }).expect("admitted");
                        handles.push((handle_val + 1, h));
                    }
                    total_submitted += 256;
                    for (expected, h) in handles {
                        assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(expected));
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
                exec.close(CloseMode::Drain);
                let rep = exec.join();
                assert_eq!(rep.workers_joined, 16);
                assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
                assert_eq!(rep.completed_total, 30 * 256);
            }));
            let result = outcome.map_err(|e| {
                e.downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_string()))
                    .unwrap_or_else(|| "unknown panic".to_string())
            });
            let _ = tx.send(result);
        });
        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(Ok(())) => {}
            Ok(Err(msg)) => panic!("direct-park conservation body failed: {msg}"),
            Err(e) => panic!("direct-park conservation test timed out or disconnected: {e}"),
        }
        test_thread.join().expect("test body thread join");
    }

    #[test]
    fn t_executor_gpoc_direct_park_idle_close_join_fast() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let mut policy = ExperimentPolicyConfig::stage_a();
        policy.sticky = true;
        policy.fairness_cap = None;
        let exec = ExperimentExecutor::builder(4, 4)
            .topology(TopologyKind::GPoc)
            .worker_count(16)
            .policy(policy)
            .build()
            .expect("valid GPoc direct-park executor");
        std::thread::sleep(Duration::from_millis(100));

        let (tx, rx) = mpsc::channel();
        let closer = std::thread::spawn(move || {
            exec.close(CloseMode::Drain);
            let rep = exec.join();
            let _ = tx.send((rep.workers_joined, rep.completed_total, rep.five_outcome_sum(), rep.admitted_total));
        });
        let (joined, completed, five_sum, admitted) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("idle GPoc close+join must finish within 5s");
        assert_eq!(joined, 16);
        assert_eq!(completed, 0);
        assert_eq!(five_sum, admitted);
        closer.join().expect("closer thread join");
    }

    #[test]
    fn t_floor_heads_mirror_tracks_push_pop_cancel_across_s_o_g() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();

        fn assert_mirror_matches(core: &ExperimentExecutorCore) {
            assert!(Arc::ptr_eq(&core.floor_heads, &core.gcst_committer.floor_heads));
            assert_eq!(core.floor_heads.len(), core.w * core.k);
            for t in 0..core.w {
                for c in 0..core.k {
                    let expected = core.tables.with_group(core.tables.group_of(t, c), |gd| {
                        let pos = bucket_local_pos(gd, t, c, core.k).expect("bucket exists");
                        gd.buckets[pos].q.front().map_or(u64::MAX, |env| env.enqueue_seq)
                    });
                    assert_eq!(
                        core.floor_heads[t * core.k + c].load(Ordering::Acquire),
                        expected,
                        "mirror mismatch at topology={:?} bucket=({t},{c})",
                        core.topology,
                    );
                }
            }
        }

        for topology in [TopologyKind::S, TopologyKind::O, TopologyKind::GPoc] {
            let exec = ExperimentExecutor::builder(4, 4)
                .topology(topology)
                .worker_count(1)
                .p_park(4)
                .build()
                .expect("valid executor");
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let (entered_tx, entered_rx) = mpsc::channel::<()>();
            let mut blocker_opts = submit_opts(exec.class_id(0).unwrap(), 0);
            blocker_opts.cancellable = false;
            let blocker = exec.submit(SubmitItem {
                options: blocker_opts,
                handle: (),
                job: move |_ct, _| {
                    let _ = entered_tx.send(());
                    let _ = release_rx.recv_timeout(Duration::from_secs(15));
                    TaskExit::Completed(())
                },
            }).unwrap();
            entered_rx.recv_timeout(Duration::from_secs(5)).expect("blocker entered");
            assert_mirror_matches(&exec.inner);

            let job = |_ct: CancelToken, _v: usize| TaskExit::Completed(());
            let mut handles = Vec::new();
            for batch in 0..3usize {
                for i in 0..16usize {
                    let t = (i / 4 + batch) % 4;
                    let c = (i + batch * 3) % 4;
                    let opts = SubmitOptions {
                        weight_tier: t as u8,
                        class_id: exec.class_id(c as u32).unwrap(),
                        cancellable: (i + batch) % 2 == 0,
                    };
                    handles.push(exec.submit(SubmitItem { options: opts, handle: i, job }).unwrap());
                }
                assert_mirror_matches(&exec.inner);
            }

            assert!(exec.close(CloseMode::Cancel));
            assert_mirror_matches(&exec.inner);

            let mut local = WorkerLocal {
                cur_basin: None,
                consumed_in_sticky: 0,
                sticky_started_at: Instant::now(),
                pops_since_clock: 0,
            };
            let mut wp = WorkerParkState {
                tls_seen_gen: vec![0; exec.inner.park_hub.layout.p_park.max(1)],
                help_hint_wakes_local: 0,
                help_hint_claims_local: 0,
                parks_local: 0,
            };
            let mut local_outcomes = [0u64; 5];
            for _ in 0..6 {
                if matches!(topology, TopologyKind::GPoc) {
                    exec.inner.g_since_last_floor_pop.store(64, Ordering::Relaxed);
                } else {
                    exec.inner.gcst_committer.with_commit(|st| st.since_last_floor_pop = 64);
                }
                let mut oldest: Option<(u64, usize)> = None;
                for t in 0..4usize {
                    for c in 0..4usize {
                        let seq = exec.inner.tables.with_group(exec.inner.tables.group_of(t, c), |gd| {
                            let pos = bucket_local_pos(gd, t, c, 4).unwrap();
                            gd.buckets[pos].q.front().map_or(u64::MAX, |env| env.enqueue_seq)
                        });
                        if seq != u64::MAX && oldest.map_or(true, |(oseq, oidx)| (seq, t * 4 + c) < (oseq, oidx)) {
                            oldest = Some((seq, t * 4 + c));
                        }
                    }
                }
                let claimed = claim_once(&exec.inner, 0, &mut local, &mut wp).expect("non-cancellable work remains");
                assert_eq!(Some(claimed.env.enqueue_seq), oldest.map(|(seq, _)| seq));
                execute_claimed(&exec.inner, claimed, &mut local_outcomes);
                assert_mirror_matches(&exec.inner);
            }
            flush_worker_local_counters(&exec.inner, &mut local_outcomes);

            release_tx.send(()).unwrap();
            assert_eq!(blocker.wait_timeout(Duration::from_secs(5)), WaitOutcome::Completed(()));
            let core_for_final_check = Arc::clone(&exec.inner);
            let rep = exec.join();
            assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
            assert_mirror_matches(&core_for_final_check);
            drop((handles, blocker, release_tx));
        }
    }
}
