use super::lock_audit::{AuditMutex, LockId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExperimentTerminalReason { OnTime, DeadlineTimeout }

pub(crate) struct ExpLedgerInner {
    pub exp_reason: Vec<Option<ExperimentTerminalReason>>,
    pub exp_on_time_total: u64,
    pub exp_deadline_timeout_total: u64,
}

/// 严格 pub(crate)，绝不 pub use（F9 外部负编译断言不可见）。
pub(crate) struct ExperimentTerminalLedger {
    pub mu: AuditMutex<ExpLedgerInner>,
}

impl ExperimentTerminalLedger {
    pub(crate) fn new(max_d_requests: usize) -> Self { todo!() }
    pub(crate) fn record_once(&self, d_seq: u64, reason: ExperimentTerminalReason) { todo!() }
    pub(crate) fn snapshot_counts(&self) -> (u64, u64) { todo!() }
    pub(crate) fn snapshot_reasons(&self) -> Vec<Option<ExperimentTerminalReason>> { todo!() } // 仅 run 末静止点对账调用
}
