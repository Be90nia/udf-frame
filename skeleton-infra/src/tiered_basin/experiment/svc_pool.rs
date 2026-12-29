use std::collections::VecDeque;
use std::sync::{Arc, Condvar};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::tiered_basin::TaskOutcome;

use super::exp_ledger::ExperimentTerminalLedger;
use super::ext_cap::ExtCapPool;
use super::lock_audit::{AuditMutex, LockId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SimOutcome { OnTime, Expired }

pub(crate) type SvcOutcome = SimOutcome;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotState { Free, Queued, Serving, Completed, Expired }

pub(crate) struct CompletionCell {
    pub mu: AuditMutex<Option<SimOutcome>>,
    pub cv: Condvar, // 写 cell 后先放 cell.mu guard 再 cell.cv.notify_one()
}

pub(crate) struct SvcSlot {
    pub state: SlotState,
    pub slot_gen: u64,
    pub d_seq: u64,
    pub enqueued_at: Instant,
    pub t_cap_acq: Option<Instant>,
    pub t_svc_commit: Option<Instant>,
    pub t_svc_end: Option<Instant>,
    pub cell: CompletionCell,
}

pub(crate) struct SvcQueueState {
    pub q: VecDeque<(usize, u64)>,
    pub free_list: Vec<usize>,
    pub next_d_seq: u64,
    pub svc_close_flag: bool,
    pub svc_to_serving_total: u64,
    pub svc_completed_total: u64,
    pub svc_expired_total: u64,
    pub good_d_on_time_in_window: u64,
    pub t_barrier: Option<Instant>,
    pub t_meas: Duration,
    pub rt_min_win_ns: Option<u64>,
    pub comp_completed_in_win: u64,
    pub svc_outcome_log: Vec<u8>,          // 1=Completed, 2=Expired，初值 0，锁内写一次断言原值 0
    pub d_seq_for_submit_idx: Vec<u64>,    // 长度 max_d_requests + 余量由构造配置 max_d_requests 定，初值 u64::MAX
}

pub(crate) const CAP_SVC_SLOTS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvcPoolConfig {
    pub service_threads: usize,      // 正式冻结 32（校验 1..=32，正式调用恒 32）
    pub initial_target_cap: u32,     // 初始 W_svc，1..=32
    pub t_q_deadline_ms: u64,        // T_q_deadline（数值 PREREG 冻结值）
    pub h_target_us: u64,            // 纯服务 sleep 标称微秒（calibrate 冻结）
    pub max_d_requests: usize,       // 预分配 exp_reason / svc_outcome_log / d_seq_for_submit_idx 长度
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SvcPoolMetrics {
    pub svc_to_serving_total: u64,
    pub svc_completed_total: u64,
    pub svc_expired_total: u64,
    pub good_d_on_time_in_window: u64,
    pub svc_q_len: usize,
    pub free_slots: usize,
    pub busy_slots: usize,
    pub ext_cap_target: u32,
    pub ext_cap_in_use: u32,
    pub exp_on_time_total: u64,
    pub exp_deadline_timeout_total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DLedgerAuditReport {
    pub next_d_seq: u64,
    pub admitted_d_from_handles: usize,
    pub exp_on_time_total: u64,
    pub exp_deadline_timeout_total: u64,
    pub d_cancelled_before_start_total: u64,
    pub d_other_abnormal_total: u64,
    pub d_abnormal_public_terminal: u64,
    pub svc_completed_total: u64,
    pub svc_expired_total: u64,
    pub free_list_len: usize,
    pub busy_slots: usize,
    pub svc_q_len: usize,
    pub three_way_mismatch_count: u64,
    pub conservation_ok: bool,
}

pub(crate) struct SvcShared {
    pub mu: AuditMutex<SvcQueueState>,
    pub svc_timeout_cv: Condvar,
    pub slots: Box<[SvcSlot]>,               // 固定 CAP_SVC_SLOTS=64，Box 地址恒定
    pub ext_cap: Arc<ExtCapPool>,
    pub ledger: ExperimentTerminalLedger,
}

/// 异常 unwind 兜底 RAII：声明在闭包内（LeasePermit 内层作用域，先于闭包外 LeasePermit 析构）。
pub(crate) struct SlotLeaseGuard {
    pub(crate) shared: Arc<SvcShared>,
    pub(crate) slot_idx: usize,
    pub(crate) slot_gen: u64,
    pub(crate) armed: bool,
}

impl SlotLeaseGuard {
    pub(crate) fn disarm(&mut self) { self.armed = false; }
}

impl Drop for SlotLeaseGuard {
    fn drop(&mut self) { let _ = (self.armed, self.slot_idx, self.slot_gen); } // W0 non-panicking safe Drop; W1-D fills slot release.
}

/// 纯状态机辅助（F8/T8 确定性测试可直接驱动，无需 sleep 等待）：
/// 在已持 `svc_mu` 下尝试对 `svc_q` 队首执行 `Queued→Serving`（需调用方已持有 `ExtCapPermit` 且传 `now_commit`），
/// 返回 `Some((slot_idx, slot_gen, d_seq))` 或 `None`；另由 `expire_due_prefix_locked` 执行 `Queued→Expired`。
/// 由于锁 guard 跨函数传递繁琐，纯判定拆成下面两个纯函数：
pub(crate) fn is_deadline_expired(enqueued_at: Instant, t_q_deadline: Duration, now: Instant) -> bool {
    now >= enqueued_at.checked_add(t_q_deadline).unwrap_or(now)
}

pub(crate) fn can_transition_queued_to_serving(slot_state: SlotState, enqueued_at: Instant, t_q_deadline: Duration, now_commit: Instant) -> bool {
    slot_state == SlotState::Queued && !is_deadline_expired(enqueued_at, t_q_deadline, now_commit)
}

pub struct SvcPool {
    pub(crate) shared: Arc<SvcShared>,
    pub(crate) cfg_threads: usize,
    pub(crate) cfg_t_q_deadline: Duration,
    pub(crate) cfg_h_target: Duration,
    pub(crate) threads: AuditMutex<Vec<JoinHandle<()>>>,
}

impl SvcPool {
    pub fn new(config: SvcPoolConfig) -> Result<Arc<Self>, super::ExperimentBuildError> { todo!() }

    /// 外部 harness 标准 D 闭包入口：闭包捕获自己的 `d_submit_idx` 调用它，返回 `true`(OnTime)/`false`(Expired) 作为 `TaskExit::Completed(bool)`。
    pub fn submit_d_and_wait(&self, d_submit_idx: u64) -> bool { todo!() }

    pub(crate) fn submit_d_and_wait_internal(&self, d_submit_idx: u64) -> SimOutcome { todo!() }
    pub(crate) fn submit_anon_and_wait_internal(&self) -> SimOutcome { todo!() } // crate 内测试无 d_submit_idx 映射

    pub fn set_external_capacity(&self, target_cap: u32) { todo!() }
    pub fn align_measurement_window(&self, t_barrier: Instant, t_meas: Duration) { todo!() }
    pub(crate) fn drain_window_service_stats(&self) -> (u64, Option<u64>) { todo!() }
    pub fn metrics_snapshot(&self) -> SvcPoolMetrics { todo!() }

    /// 三方逐 req_id 对账（§10.1-2 / §13.5 F14）：`handle_outcomes` 每项为 `(d_submit_idx, handle.outcome())`。
    pub fn audit_d_ledgers(&self, handle_outcomes: &[(u64, Option<TaskOutcome>, Option<bool>)]) -> DLedgerAuditReport { todo!() }

    /// 严格顺序：先锁 svc_mu 置 svc_close_flag=true + 锁内 svc_timeout_cv.notify_all() → 放 svc_mu →
    /// 再单独锁 svc_cap_mu 置 closed=true + 锁内 svc_cap_cv.notify_all() → 放锁 → join 全部服务线程与超时线程；幂等。
    pub fn close_and_join(&self) { todo!() }
}
