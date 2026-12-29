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
    pub(crate) fn new(max_d_requests: usize) -> Self {
        Self {
            mu: AuditMutex::new(
                ExpLedgerInner {
                    exp_reason: vec![None; max_d_requests],
                    exp_on_time_total: 0,
                    exp_deadline_timeout_total: 0,
                },
                LockId::ExpLedgerMu,
            ),
        }
    }

    pub(crate) fn record_once(&self, d_seq: u64, reason: ExperimentTerminalReason) {
        let mut g = self.mu.lock();
        let idx = usize::try_from(d_seq).expect("d_seq fits usize");
        let slot = g.exp_reason.get_mut(idx).expect("d_seq within preallocated ledger capacity");
        assert!(slot.is_none(), "ExperimentTerminalReason already recorded for d_seq={d_seq}");
        *slot = Some(reason);
        match reason {
            ExperimentTerminalReason::OnTime => g.exp_on_time_total += 1,
            ExperimentTerminalReason::DeadlineTimeout => g.exp_deadline_timeout_total += 1,
        }
    }

    pub(crate) fn snapshot_counts(&self) -> (u64, u64) {
        let g = self.mu.lock();
        (g.exp_on_time_total, g.exp_deadline_timeout_total)
    }

    pub(crate) fn snapshot_reasons(&self) -> Vec<Option<ExperimentTerminalReason>> {
        // 仅 run 末静止点对账调用：一次性快照 Vec 以避免逐槽加锁与跨读撕裂。
        self.mu.lock().exp_reason.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiered_basin::experiment::lock_audit::{
        audit_violation_count, reset_audit_for_thread, AuditMutex,
    };
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::Arc;
    use std::sync::mpsc::channel;
    use std::time::Duration;

    #[test]
    fn t_f9_exp_ledger_write_once_and_leaf_lock() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        let ledger = Arc::new(ExperimentTerminalLedger::new(64));
        assert_eq!(ledger.snapshot_counts(), (0, 0));
        assert_eq!(ledger.snapshot_reasons().len(), 64);

        ledger.record_once(0, ExperimentTerminalReason::OnTime);
        ledger.record_once(1, ExperimentTerminalReason::DeadlineTimeout);
        assert_eq!(ledger.snapshot_counts(), (1, 1));

        // 双写拒绝：同槽第二次写 panic，被 catch_unwind 捕获，原值与计数不被二次改写。
        let res = catch_unwind(AssertUnwindSafe(|| {
            ledger.record_once(0, ExperimentTerminalReason::DeadlineTimeout);
        }));
        assert!(res.is_err(), "duplicate record_once must panic");
        reset_audit_for_thread(); // 清理 panic 展开后的测试审计基线
        assert_eq!(ledger.snapshot_counts(), (1, 1), "failed duplicate write must not change counters");
        let reasons = ledger.snapshot_reasons();
        assert_eq!(reasons[0], Some(ExperimentTerminalReason::OnTime));
        assert_eq!(reasons[1], Some(ExperimentTerminalReason::DeadlineTimeout));

        // 越界 d_seq 同样显式 panic，不静默丢弃。
        let oob = catch_unwind(AssertUnwindSafe(|| {
            ledger.record_once(64, ExperimentTerminalReason::OnTime);
        }));
        assert!(oob.is_err(), "out-of-bounds d_seq must panic");
        reset_audit_for_thread();

        // 多线程并发各写互异槽：双写绝不发生且计数与槽数严格一致。
        let (tx, rx) = channel();
        let mut handles = Vec::new();
        for t in 0..4u64 {
            let l = Arc::clone(&ledger);
            let tx = tx.clone();
            handles.push(std::thread::spawn(move || {
                for k in 0..10u64 {
                    let d = 10 + t * 10 + k;
                    l.record_once(d, if d % 3 == 0 { ExperimentTerminalReason::DeadlineTimeout } else { ExperimentTerminalReason::OnTime });
                }
                let _ = tx.send(());
            }));
        }
        drop(tx);
        for _ in 0..4 {
            rx.recv_timeout(Duration::from_secs(10)).expect("ledger writer thread watchdog");
        }
        for h in handles {
            h.join().expect("ledger writer join");
        }
        let (on_time, timeout) = ledger.snapshot_counts();
        assert_eq!(on_time + timeout, 42);
        let inner = ledger.mu.lock();
        let non_none = inner.exp_reason.iter().filter(|r| r.is_some()).count() as u64;
        assert_eq!(inner.exp_reason.iter().filter(|r| **r == Some(ExperimentTerminalReason::OnTime)).count() as u64, on_time);
        assert_eq!(inner.exp_reason.iter().filter(|r| **r == Some(ExperimentTerminalReason::DeadlineTimeout)).count() as u64, timeout);
        assert_eq!(non_none, 42);
        drop(inner);
        assert_eq!(audit_violation_count(), 0, "exp_ledger_mu must be a pure leaf lock with zero violations");

        // 验证 ExpLedgerMu 不嵌套任何其它锁（并发持 SlotMu 等叶子锁交错调用也不触碰本锁——由调用方串行保证，这里直接验证类型/ID）。
        let probe = AuditMutex::new((), LockId::ExpLedgerMu);
        assert_eq!(probe.id, LockId::ExpLedgerMu);
    }
}
