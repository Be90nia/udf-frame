use std::ops::{Deref, DerefMut};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

#[cfg(test)]
thread_local! {
    static HELD_STACK: std::cell::RefCell<Vec<LockId>> = const { std::cell::RefCell::new(Vec::new()) };
    static RECENT_VIOLATIONS: std::cell::RefCell<Vec<(LockId, LockId)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
static AUDIT_VIOLATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
static GLOBAL_RECENT_PAIRS: std::sync::Mutex<Vec<(LockId, LockId)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(test)]
fn audit_record_lock(id: LockId) {
    HELD_STACK.with(|cell| {
        let mut stack = cell.borrow_mut();
        for &outer in stack.iter() {
            if outer == id || !is_allowed_edge(outer, id) {
                AUDIT_VIOLATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                {
                    let mut gp = GLOBAL_RECENT_PAIRS.lock().unwrap_or_else(PoisonError::into_inner);
                    if gp.len() < 256 {
                        gp.push((outer, id));
                    }
                }
                RECENT_VIOLATIONS.with(|rv| {
                    let mut v = rv.borrow_mut();
                    if v.len() < 64 {
                        v.push((outer, id));
                    }
                });
            }
        }
        stack.push(id);
    });
}

#[cfg(test)]
fn audit_record_unlock(id: LockId) {
    HELD_STACK.with(|cell| {
        if let Ok(mut stack) = cell.try_borrow_mut() {
            if stack.last() == Some(&id) {
                stack.pop();
            } else if let Some(pos) = stack.iter().rposition(|&x| x == id) {
                stack.remove(pos);
            }
        }
    });
}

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
        #[cfg(test)]
        audit_record_lock(self.id);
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
    fn drop(&mut self) {
        #[cfg(test)]
        audit_record_unlock(self.id);
        if let Some(g) = self.guard.take() { drop(g); }
    }
}

pub(crate) fn is_allowed_edge(outer: LockId, inner: LockId) -> bool {
    matches!(
        (outer, inner),
        (LockId::CommitMu, LockId::LeaseMu | LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_) | LockId::TestHooksMu)
            | (LockId::SchedMu, LockId::LeaseMu | LockId::TestHooksMu)
            | (LockId::ParkMu(_), LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_))
            | (LockId::ParkMu(0), LockId::SchedMu)
    )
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
pub(crate) fn audit_violation_count() -> usize {
    AUDIT_VIOLATIONS.load(std::sync::atomic::Ordering::Relaxed)
}

#[cfg(test)]
pub(crate) fn global_violation_pairs_for_test() -> Vec<(LockId, LockId)> {
    GLOBAL_RECENT_PAIRS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

#[cfg(test)]
pub(crate) fn reset_audit_for_thread() {
    HELD_STACK.with(|cell| {
        if let Ok(mut stack) = cell.try_borrow_mut() {
            stack.clear();
        }
    });
    RECENT_VIOLATIONS.with(|cell| {
        if let Ok(mut v) = cell.try_borrow_mut() {
            v.clear();
        }
    });
    {
        let mut gp = GLOBAL_RECENT_PAIRS.lock().unwrap_or_else(PoisonError::into_inner);
        gp.clear();
    }
    AUDIT_VIOLATIONS.store(0, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t_lock_audit_allowed_and_forbidden_tables_and_guard_passthrough() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let _edges = [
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

    fn all_representative_locks() -> Vec<LockId> {
        let mut v = vec![
            LockId::CommitMu,
            LockId::SchedMu,
            LockId::LeaseMu,
            LockId::SvcMu,
            LockId::SvcCapMu,
            LockId::ExpLedgerMu,
            LockId::SlotMu,
            LockId::TestHooksMu,
        ];
        for i in 0..4 {
            v.push(LockId::ShardSMu(i));
            v.push(LockId::OwnerMu(i));
            v.push(LockId::ShardHMu(i));
            v.push(LockId::ParkMu(i));
            v.push(LockId::CellMu(i));
        }
        v
    }

    #[test]
    fn t_f10_allowed_and_forbidden_edge_table_exhaustive() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let all = all_representative_locks();
        for &x in &all {
            assert!(!is_allowed_edge(x, x), "self edge {x:?}");
            assert!(!is_forbidden_pair(x, x), "self forbidden pair {x:?}");
            for &y in &all {
                let expected_allowed = matches!(
                    (x, y),
                    (
                        LockId::CommitMu,
                        LockId::LeaseMu
                            | LockId::ShardSMu(_)
                            | LockId::OwnerMu(_)
                            | LockId::ShardHMu(_)
                            | LockId::TestHooksMu,
                    ) | (LockId::SchedMu, LockId::LeaseMu | LockId::TestHooksMu)
                        | (
                            LockId::ParkMu(_),
                            LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_),
                        )
                        | (LockId::ParkMu(0), LockId::SchedMu)
                );
                assert_eq!(is_allowed_edge(x, y), expected_allowed, "allowed edge {x:?}->{y:?}");

                // Independent §5.2 symmetric forbidden-pair predicate.
                let is_group = |l| {
                    matches!(l, LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_))
                };
                let is_leaf = |l| {
                    matches!(
                        l,
                        LockId::SvcMu
                            | LockId::SvcCapMu
                            | LockId::CellMu(_)
                            | LockId::ExpLedgerMu
                            | LockId::SlotMu
                    )
                };
                let park_forbids = |p, other| {
                    matches!(p, LockId::ParkMu(_))
                        && matches!(
                            other,
                            LockId::ParkMu(_)
                                | LockId::CommitMu
                                | LockId::LeaseMu
                                | LockId::SvcMu
                                | LockId::SvcCapMu
                                | LockId::CellMu(_)
                                | LockId::ExpLedgerMu
                                | LockId::SlotMu
                                | LockId::TestHooksMu
                        )
                };
                let lease_forbids = |l, other| {
                    matches!(l, LockId::LeaseMu)
                        && matches!(
                            other,
                            LockId::ParkMu(_)
                                | LockId::ShardSMu(_)
                                | LockId::OwnerMu(_)
                                | LockId::ShardHMu(_)
                                | LockId::SvcMu
                                | LockId::SvcCapMu
                                | LockId::CellMu(_)
                                | LockId::ExpLedgerMu
                                | LockId::SlotMu
                                | LockId::TestHooksMu
                        )
                };
                let group_forbids = |g, other| {
                    is_group(g)
                        && matches!(
                            other,
                            LockId::LeaseMu
                                | LockId::SvcMu
                                | LockId::SvcCapMu
                                | LockId::CellMu(_)
                                | LockId::ExpLedgerMu
                                | LockId::TestHooksMu
                        )
                };
                let expected_forbidden = if x == y {
                    false
                } else {
                    (is_group(x) && is_group(y))
                        || (is_leaf(x) && is_leaf(y))
                        || park_forbids(x, y)
                        || park_forbids(y, x)
                        || lease_forbids(x, y)
                        || lease_forbids(y, x)
                        || group_forbids(x, y)
                        || group_forbids(y, x)
                        || (x == LockId::TestHooksMu
                            && !matches!(y, LockId::CommitMu | LockId::SchedMu))
                        || (y == LockId::TestHooksMu
                            && !matches!(x, LockId::CommitMu | LockId::SchedMu))
                };
                assert_eq!(
                    is_forbidden_pair(x, y),
                    expected_forbidden,
                    "forbidden pair {x:?},{y:?}"
                );
                assert_eq!(is_forbidden_pair(x, y), is_forbidden_pair(y, x));
                if expected_allowed {
                    assert!(!expected_forbidden, "allowed edge marked forbidden {x:?}->{y:?}");
                }
            }
        }
        assert!(is_allowed_edge(LockId::ParkMu(0), LockId::SchedMu));
        for s in 1..4 {
            assert!(!is_allowed_edge(LockId::ParkMu(s), LockId::SchedMu));
        }
        assert!(is_allowed_edge(LockId::CommitMu, LockId::LeaseMu));
        assert!(is_allowed_edge(LockId::SchedMu, LockId::LeaseMu));
        assert!(!is_allowed_edge(LockId::LeaseMu, LockId::CommitMu));
        assert!(!is_allowed_edge(LockId::ShardSMu(0), LockId::CommitMu));
        assert!(!is_allowed_edge(LockId::ShardSMu(0), LockId::ParkMu(0)));
        assert!(is_forbidden_pair(LockId::ParkMu(0), LockId::ParkMu(1)));
        assert!(is_forbidden_pair(LockId::SvcMu, LockId::SvcCapMu));
        assert!(is_forbidden_pair(LockId::CellMu(0), LockId::CellMu(1)));
    }

    #[test]
    fn t_f10_graph_dag_and_max_role_depth() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let nodes = all_representative_locks();
        let n = nodes.len();
        let layer = |l: LockId| match l {
            LockId::ParkMu(_) => 0usize,
            LockId::CommitMu | LockId::SchedMu => 1,
            LockId::LeaseMu => 2,
            LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_) => 3,
            LockId::SvcMu
            | LockId::SvcCapMu
            | LockId::CellMu(_)
            | LockId::ExpLedgerMu
            | LockId::SlotMu
            | LockId::TestHooksMu => 4,
        };
        let mut indeg = vec![0usize; n];
        let mut adj = vec![Vec::new(); n];
        for i in 0..n {
            for j in 0..n {
                if i != j && is_allowed_edge(nodes[i], nodes[j]) {
                    adj[i].push(j);
                    indeg[j] += 1;
                    assert!(layer(nodes[i]) < layer(nodes[j]), "non-strict layer edge");
                }
            }
        }
        // Kahn topological sort: all nodes must be emitted (acyclic).
        let mut queue: std::collections::VecDeque<usize> =
            (0..n).filter(|&i| indeg[i] == 0).collect();
        let mut topo = Vec::with_capacity(n);
        while let Some(u) = queue.pop_front() {
            topo.push(u);
            for &v in &adj[u] {
                indeg[v] -= 1;
                if indeg[v] == 0 {
                    queue.push_back(v);
                }
            }
        }
        assert_eq!(topo.len(), n, "F10 directed graph must be a DAG");

        // L2b group locks never co-hold even from different edges of same parent.
        for i in 0..n {
            for j in 0..n {
                if is_group_node(nodes[i]) && is_group_node(nodes[j]) && i != j {
                    assert!(is_forbidden_pair(nodes[i], nodes[j]));
                    assert!(!is_allowed_edge(nodes[i], nodes[j]));
                }
            }
        }

        // Role max co-hold depth核算 (each inner acquisition checked against outer stack).
        let check_chain = |chain: &[LockId], max_depth: usize| {
            assert!(chain.len() <= max_depth);
            for inner_idx in 0..chain.len() {
                for &outer in &chain[..inner_idx] {
                    assert!(is_allowed_edge(outer, chain[inner_idx]), "chain edge {outer:?}->{:?}", chain[inner_idx]);
                    assert!(!is_forbidden_pair(outer, chain[inner_idx]));
                }
            }
        };
        check_chain(&[LockId::CommitMu, LockId::LeaseMu], 2);
        check_chain(&[LockId::CommitMu, LockId::ShardSMu(0)], 2);
        check_chain(&[LockId::SchedMu, LockId::LeaseMu], 2);
        check_chain(&[LockId::ParkMu(0), LockId::SchedMu], 2);
        check_chain(&[LockId::ParkMu(2), LockId::OwnerMu(1)], 2);
        check_chain(&[LockId::CommitMu, LockId::TestHooksMu], 2);
        // Single-lock leaf / lease-drop roles: no outgoing nesting edges at all.
        for leaf in [
            LockId::LeaseMu, LockId::SvcMu, LockId::SvcCapMu, LockId::CellMu(0),
            LockId::ExpLedgerMu, LockId::SlotMu, LockId::ShardSMu(0), LockId::TestHooksMu,
        ] {
            assert!(!nodes.iter().any(|&inner| is_allowed_edge(leaf, inner)));
        }
        // park_pred must never acquire a second group lock while holding the first.
        assert!(!is_allowed_edge(LockId::ShardSMu(0), LockId::ShardSMu(1)));
        assert!(!is_forbidden_pair(LockId::ParkMu(1), LockId::ShardSMu(0)));
        assert!(is_forbidden_pair(LockId::ParkMu(0), LockId::LeaseMu));
    }

    fn is_group_node(l: LockId) -> bool {
        matches!(l, LockId::ShardSMu(_) | LockId::OwnerMu(_) | LockId::ShardHMu(_))
    }

    #[test]
    fn t_f10_tls_stack_audit_detects_violations_and_cv_wait_and_threads() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();

        // Allowed nesting: CommitMu -> LeaseMu and ParkMu(0) -> ShardSMu(0) -> (drop) zero violations.
        let commit = AuditMutex::new((), LockId::CommitMu);
        let lease = AuditMutex::new((), LockId::LeaseMu);
        let park0 = AuditMutex::new((), LockId::ParkMu(0));
        let shard0 = AuditMutex::new((), LockId::ShardSMu(0));
        {
            let _c = commit.lock();
            let _l = lease.lock();
        }
        assert_eq!(audit_violation_count(), 0);
        {
            let _p = park0.lock();
            let _s = shard0.lock();
        }
        assert_eq!(audit_violation_count(), 0);

        // Forbidden nesting: ShardSMu(0) -> CommitMu reverse edge; ParkMu(0) -> ParkMu(1); two group locks.
        let shard1 = AuditMutex::new((), LockId::ShardSMu(1));
        let park1 = AuditMutex::new((), LockId::ParkMu(1));
        {
            let _s = shard0.lock();
            let _c = commit.lock();
        }
        assert_eq!(audit_violation_count(), 1);
        {
            let _p0 = park0.lock();
            let _p1 = park1.lock();
        }
        assert_eq!(audit_violation_count(), 2);
        {
            let _s0 = shard0.lock();
            let _s1 = shard1.lock();
        }
        assert_eq!(audit_violation_count(), 3);

        // Non-reentrancy on distinct mutex instances sharing the same LockId.
        let lease2 = AuditMutex::new((), LockId::LeaseMu);
        {
            let _l1 = lease.lock();
            let _l2 = lease2.lock();
        }
        assert_eq!(audit_violation_count(), 4);

        // 全局诊断缓冲精确记录预期违规有向对（在 reset 后累计、无子线程干扰）。
        let pairs = global_violation_pairs_for_test();
        assert_eq!(pairs.len(), 4, "unexpected pairs: {pairs:?}");
        assert!(pairs.contains(&(LockId::ShardSMu(0), LockId::CommitMu)), "{pairs:?}");
        assert!(pairs.contains(&(LockId::ParkMu(0), LockId::ParkMu(1))), "{pairs:?}");
        assert!(pairs.contains(&(LockId::ShardSMu(0), LockId::ShardSMu(1))), "{pairs:?}");
        assert!(pairs.contains(&(LockId::LeaseMu, LockId::LeaseMu)), "{pairs:?}");
        assert!(!pairs.contains(&(LockId::CommitMu, LockId::LeaseMu)));

        // cv_wait_timeout keeps logical stack consistent and never panics.
        reset_audit_for_thread();
        let cv = Condvar::new();
        {
            let g = commit.lock();
            let g = g.cv_wait_timeout(&cv, Duration::from_millis(1));
            drop(g);
        }
        {
            // After commit guard dropped, holding ParkMu alone is clean.
            let _p = park0.lock();
        }
        assert_eq!(audit_violation_count(), 0);

        // Thread-local stack isolation: two threads holding different group locks do not violate.
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let s0_arc = std::sync::Arc::new(shard0);
        let s1_arc = std::sync::Arc::new(shard1);
        reset_audit_for_thread();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut thread_handles = Vec::new();
        for shard in [s0_arc, s1_arc] {
            let b = barrier.clone();
            let tx = tx.clone();
            thread_handles.push(std::thread::spawn(move || {
                let cnt = {
                    let _g = shard.lock();
                    b.wait();
                    b.wait();
                    audit_violation_count()
                }; // _g 在发送前已释放，子线程发送后不再持任何 AuditMutex
                tx.send(cnt).unwrap();
            }));
        }
        let mut thread_sums = 0usize;
        for _ in 0..2 {
            thread_sums += rx
                .recv_timeout(Duration::from_secs(5))
                .expect("worker audit count recv_timeout");
        }
        for h in thread_handles {
            h.join().expect("worker thread joined before releasing serial guard");
        }
        assert_eq!(thread_sums, 0);
        assert_eq!(audit_violation_count(), 0, "pairs: {:?}", global_violation_pairs_for_test());
        reset_audit_for_thread();
    }
}
