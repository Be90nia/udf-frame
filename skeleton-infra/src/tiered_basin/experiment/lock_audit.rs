use std::ops::{Deref, DerefMut};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum LockId {
    CommitMu,
    SchedMu,
    LeaseMu,
    ShardSMu(usize),
    OwnerMu(usize),
    ShardHMu(usize),
    ParkMu(usize),
    SvcMu,
    SvcCapMu,
    CellMu(usize),
    ExpLedgerMu,
    SlotMu,       // TaskSlot.mu（write_terminal_once 内部持有），纯叶子
    TestHooksMu,  // 测试 hook 锁（仅测试构建）
}

pub(crate) struct AuditMutex<T> {
    pub(crate) inner: Mutex<T>,
    pub(crate) id: LockId,
}

impl<T> AuditMutex<T> {
    pub(crate) fn new(value: T, id: LockId) -> Self {
        Self { inner: Mutex::new(value), id }
    }
}

impl<T> AuditMutex<T> {
    pub(crate) fn lock(&self) -> AuditedGuard<'_, T> {
        let g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        AuditedGuard::new(g, self.id)
    }
}

pub(crate) struct AuditedGuard<'a, T: ?Sized> {
    pub(crate) guard: Option<MutexGuard<'a, T>>,
    pub(crate) id: LockId,
}

impl<'a, T> AuditedGuard<'a, T> {
    fn new(g: MutexGuard<'a, T>, id: LockId) -> Self {
        Self { guard: Some(g), id }
    }
    /// 与 `Condvar::wait` 原生兼容：TLS 记账不弹出（线程在逻辑上仍持有该锁，只是物理 wait 期间让出互斥）。
    pub(crate) fn cv_wait(mut self, cv: &Condvar) -> AuditedGuard<'a, T> {
        let raw = self.guard.take().expect("audited guard held");
        let next = cv.wait(raw).unwrap_or_else(PoisonError::into_inner);
        self.guard = Some(next);
        self
    }
    pub(crate) fn cv_wait_timeout(mut self, cv: &Condvar, dur: Duration) -> AuditedGuard<'a, T> {
        let raw = self.guard.take().expect("audited guard held");
        let (next, _timeout) = cv.wait_timeout(raw, dur).unwrap_or_else(PoisonError::into_inner);
        self.guard = Some(next);
        self
    }
}

impl<T: ?Sized> Deref for AuditedGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T { self.guard.as_deref().expect("guard always Some until drop") }
}

impl<T: ?Sized> DerefMut for AuditedGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T { self.guard.as_deref_mut().expect("guard always Some until drop") }
}

impl<T: ?Sized> Drop for AuditedGuard<'_, T> {
    fn drop(&mut self) { if let Some(g) = self.guard.take() { drop(g); } } // 非 panic 安全体：W0 直接照此写（禁写 todo!()）；W1-C 接手后在 `#[cfg(test)]` 下追加 TLS 持锁栈弹栈审计钩子
}

pub(crate) fn is_allowed_edge(outer: LockId, inner: LockId) -> bool {
    match (outer, inner) {
        (LockId::CommitMu, LockId::LeaseMu | LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_) | LockId::TestHooksMu) => true,
        (LockId::SchedMu, LockId::LeaseMu | LockId::TestHooksMu) => true,
        (LockId::ParkMu(_), LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_)) => true,
        (LockId::ParkMu(0), LockId::SchedMu) => true,
        _ => false,
    }
}
pub(crate) fn is_forbidden_pair(a: LockId, b: LockId) -> bool {
    // Symmetric predicate for two distinct held guards; self-reentrancy is rejected by is_allowed_edge(x, x) == false.
    if a == b {
        return false;
    }
    fn is_group(l: LockId) -> bool {
        matches!(l, LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_))
    }
    fn is_leaf(l: LockId) -> bool {
        matches!(l, LockId::SvcMu | LockId::SvcCapMu | LockId::CellMu(_) | LockId::ExpLedgerMu | LockId::SlotMu)
    }
    fn park_forbids(p: LockId, other: LockId) -> bool {
        matches!(p, LockId::ParkMu(_))
            && matches!(
                other,
                LockId::ParkMu(_) | LockId::CommitMu | LockId::LeaseMu | LockId::SvcMu
                    | LockId::SvcCapMu | LockId::CellMu(_) | LockId::ExpLedgerMu
                    | LockId::SlotMu | LockId::TestHooksMu
            )
    }
    fn lease_forbids(l: LockId, other: LockId) -> bool {
        matches!(l, LockId::LeaseMu)
            && matches!(
                other,
                LockId::ParkMu(_) | LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_)
                    | LockId::SvcMu | LockId::SvcCapMu | LockId::CellMu(_) | LockId::ExpLedgerMu
                    | LockId::SlotMu | LockId::TestHooksMu
            )
    }
    fn group_forbids(g: LockId, other: LockId) -> bool {
        is_group(g)
            && matches!(
                other,
                LockId::LeaseMu | LockId::SvcMu | LockId::SvcCapMu | LockId::CellMu(_)
                    | LockId::ExpLedgerMu | LockId::TestHooksMu
            )
    }
    if (is_group(a) && is_group(b)) || is_leaf(a) && is_leaf(b) {
        return true;
    }
    if park_forbids(a, b) || park_forbids(b, a) || lease_forbids(a, b) || lease_forbids(b, a) {
        return true;
    }
    if group_forbids(a, b) || group_forbids(b, a) {
        return true;
    }
    // TestHooksMu may only co-hold under CommitMu or SchedMu (§5.1/§5.2 note).
    if matches!(a, LockId::TestHooksMu) && !matches!(b, LockId::CommitMu | LockId::SchedMu) {
        return true;
    }
    if matches!(b, LockId::TestHooksMu) && !matches!(a, LockId::CommitMu | LockId::SchedMu) {
        return true;
    }
    false
}

#[cfg(test)]
pub(crate) fn audit_violation_count() -> usize { 0 } // W1-C replaces with full TLS stack counter.

#[cfg(test)]
pub(crate) fn reset_audit_for_thread() {} // W1-C replaces with TLS stack reset.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t_lock_audit_allowed_and_forbidden_tables_and_guard_passthrough() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let edges = [
            (LockId::CommitMu, LockId::LeaseMu),
            (LockId::CommitMu, LockId::ShardSMu(0)),
            (LockId::CommitMu, LockId::OwnerMu(1)),
            (LockId::CommitMu, LockId::ShardHMu(2)),
            (LockId::CommitMu, LockId::TestHooksMu),
            (LockId::SchedMu, LockId::LeaseMu),
            (LockId::SchedMu, LockId::TestHooksMu),
            (LockId::ParkMu(0), LockId::ShardSMu(1)),
            (LockId::ParkMu(2), LockId::OwnerMu(0)),
            (LockId::ParkMu(3), LockId::ShardHMu(0)),
            (LockId::ParkMu(0), LockId::SchedMu),
        ];
        let all_locks = [
            LockId::CommitMu, LockId::SchedMu, LockId::LeaseMu,
            LockId::ShardSMu(0), LockId::ShardSMu(1), LockId::OwnerMu(0), LockId::ShardHMu(0),
            LockId::ParkMu(0), LockId::ParkMu(1), LockId::SvcMu, LockId::SvcCapMu,
            LockId::CellMu(0), LockId::ExpLedgerMu, LockId::SlotMu, LockId::TestHooksMu,
        ];
        for x in all_locks {
            assert!(!is_allowed_edge(x, x));
            assert!(!is_forbidden_pair(x, x));
            for y in all_locks {
                let expected = matches!(
                    (x, y),
                    (LockId::CommitMu, LockId::LeaseMu | LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_) | LockId::TestHooksMu)
                        | (LockId::SchedMu, LockId::LeaseMu | LockId::TestHooksMu)
                        | (LockId::ParkMu(_), LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_))
                        | (LockId::ParkMu(0), LockId::SchedMu)
                );
                assert_eq!(is_allowed_edge(x, y), expected, "edge {x:?}->{y:?}");
                assert_eq!(is_forbidden_pair(x, y), is_forbidden_pair(y, x), "symmetry {x:?},{y:?}");
                if expected {
                    assert!(!is_forbidden_pair(x, y), "allowed edge forbidden {x:?}->{y:?}");
                }
            }
        }
        assert!(!is_allowed_edge(LockId::ParkMu(1), LockId::SchedMu));
        assert!(is_forbidden_pair(LockId::ParkMu(0), LockId::CommitMu));
        assert!(is_forbidden_pair(LockId::ParkMu(0), LockId::ParkMu(1)));
        assert!(!is_forbidden_pair(LockId::ParkMu(0), LockId::ShardSMu(0)));
        assert!(!is_forbidden_pair(LockId::ParkMu(0), LockId::SchedMu));
        assert!(is_forbidden_pair(LockId::LeaseMu, LockId::TestHooksMu));
        assert!(!is_forbidden_pair(LockId::LeaseMu, LockId::CommitMu));
        assert!(!is_forbidden_pair(LockId::LeaseMu, LockId::SchedMu));
        assert!(is_forbidden_pair(LockId::SvcMu, LockId::SvcCapMu));
        assert!(is_forbidden_pair(LockId::ShardSMu(0), LockId::ShardSMu(1)));

        // Direct guard / cv_wait passthrough.
        let m = AuditMutex::new(1u32, LockId::SlotMu);
        let cv = Condvar::new();
        {
            let mut g = m.lock();
            *g += 1;
            assert_eq!(*g, 2);
            let g2 = g.cv_wait_timeout(&cv, Duration::from_millis(1));
            assert_eq!(*g2, 2);
        }
        assert_eq!(audit_violation_count(), 0);
        reset_audit_for_thread();
    }
}
