//! G05 typed dispatch outcome 契约回归（issue#281）。
//!
//! 契约层 conformance：最小玩具 store 逐条兑现 [`DispatchOutcomeStore`]
//! 语义契约——四型终局、拒绝零提交、闭门闸位、停放回执不变量、下游
//! 通配臂纪律。本文件即下游 crate 视角（`skeleton` 为外部依赖）。

use skeleton::dispatch_outcome::{
    DeferredReceipt, DispatchOutcome, DispatchOutcomeStore, DispatchRejection,
};
use skeleton::{ActionSender, Infallible, Store, Subscription};
use std::cell::Cell;
use std::sync::Arc;

/// 有界玩具 store：预算闸 + 容量闸 + 闭门闸 + 停放标记（每闸独立，互不代理）。
struct BoundedStore {
    state: Cell<u64>,
    committed: Cell<usize>,
    budget: u64,
    capacity: usize,
    used: Cell<usize>,
    closed: Cell<bool>,
}

impl BoundedStore {
    fn new(budget: u64, capacity: usize) -> Self {
        Self {
            state: Cell::new(0),
            committed: Cell::new(0),
            budget,
            capacity,
            used: Cell::new(0),
            closed: Cell::new(false),
        }
    }
}

impl Store for BoundedStore {
    type State = u64;
    type Action = u64;
    type Op = Infallible;
    fn dispatch(&self, action: u64) {
        let _ = self.dispatch_outcome(action); // legacy void 面：只丢弃结局
    }
    fn snapshot(&self) -> Arc<u64> {
        Arc::new(self.state.get())
    }
    fn subscribe(&self, _: impl FnMut(&u64) + Send + 'static) -> Subscription<u64> {
        Subscription::new(|| {})
    }
    fn sender(&self) -> ActionSender<u64> {
        ActionSender::new(|_| false)
    }
    fn close(&self) {
        self.closed.set(true);
    }
    fn is_closed(&self) -> bool {
        self.closed.get()
    }
}

/// 停放标记值：根照常提交，但回执携带停放计数（Deferred 的最小可复现形状）。
const PARK_MARK: u64 = u64::MAX;

impl DispatchOutcomeStore for BoundedStore {
    fn dispatch_outcome(&self, action: u64) -> DispatchOutcome {
        if self.closed.get() {
            return DispatchOutcome::Closed;
        }
        if action > self.budget {
            // 预算拒绝 = 零提交（契约③）：不触碰 state/committed/used。
            return DispatchOutcome::Rejected(DispatchRejection::Budget);
        }
        if self.used.get() >= self.capacity {
            // 准入容量拒绝 = 未入队（契约③）。
            return DispatchOutcome::Rejected(DispatchRejection::Capacity);
        }
        self.used.set(self.used.get() + 1);
        self.state.set(self.state.get().wrapping_add(action % 16));
        self.committed.set(self.committed.get() + 1);
        if action == PARK_MARK {
            return DispatchOutcome::Deferred(DeferredReceipt::new(1, 0));
        }
        DispatchOutcome::Committed
    }
}

#[test]
fn committed_outcome_reports_full_completion() {
    let store = BoundedStore::new(10, 4);
    assert_eq!(store.dispatch_outcome(4), DispatchOutcome::Committed);
    assert_eq!(*store.snapshot(), 4);
    assert_eq!(store.committed.get(), 1);
}

#[test]
fn budget_rejection_commits_nothing() {
    let store = BoundedStore::new(10, 4);
    store.dispatch_outcome(3);
    let before = *store.snapshot();
    let committed_before = store.committed.get();
    assert_eq!(
        store.dispatch_outcome(11),
        DispatchOutcome::Rejected(DispatchRejection::Budget)
    );
    assert_eq!(*store.snapshot(), before, "预算拒绝不得发布 next state");
    assert_eq!(store.committed.get(), committed_before, "零提交");
}

#[test]
fn capacity_rejection_leaves_action_unqueued() {
    let store = BoundedStore::new(64, 2);
    assert_eq!(store.dispatch_outcome(1), DispatchOutcome::Committed);
    assert_eq!(store.dispatch_outcome(2), DispatchOutcome::Committed);
    // 容量满：未入队、零提交（与预算拒绝的处置差异只在上层，契约面同为零提交）。
    assert_eq!(
        store.dispatch_outcome(3),
        DispatchOutcome::Rejected(DispatchRejection::Capacity)
    );
    assert_eq!(store.used.get(), 2);
    assert_eq!(*store.snapshot(), 3);
}

#[test]
fn closed_gate_reports_closed_with_zero_commit() {
    let store = BoundedStore::new(10, 4);
    store.close();
    assert_eq!(store.dispatch_outcome(1), DispatchOutcome::Closed);
    assert_eq!(*store.snapshot(), 0);
    assert_eq!(store.committed.get(), 0);
}

#[test]
fn deferred_receipt_distinguishes_local_terminal_from_full_completion() {
    // 预算放开到 u64::MAX：PARK_MARK 不先撞预算闸（本测试只考 Deferred 闸）。
    let store = BoundedStore::new(u64::MAX, 4);
    let outcome = store.dispatch_outcome(PARK_MARK);
    match outcome {
        DispatchOutcome::Deferred(receipt) => {
            assert_eq!(receipt.retained, 1, "留存停放的因果后代记录数");
            assert_eq!(receipt.unparked, 0, "无被容量拒收的记录");
        }
        other => panic!("期望局部终局 Deferred，得到 {other:?}"),
    }
    // 局部终局 ≠ 全因果完成：根已提交（state 可见），但子树未跑由回执承载。
    assert_eq!(*store.snapshot(), PARK_MARK % 16);
    assert_eq!(store.committed.get(), 1);
}

#[test]
fn deferred_receipt_with_unparked_reports_partial_retention() {
    // 全停放/部分被拒收在同一 Deferred 族内按 unparked 分流（词表映射冻结点）。
    let receipt = DeferredReceipt::new(2, 3);
    assert_eq!(receipt.retained, 2);
    assert_eq!(receipt.unparked, 3);
}

#[test]
#[should_panic(expected = "DeferredReceipt")]
fn zero_park_receipt_is_program_error() {
    let _ = DeferredReceipt::new(0, 0);
}

#[test]
fn downstream_match_routes_all_known_variants_with_wildcard() {
    // 本测试文件是下游 crate：#[non_exhaustive] 强制通配臂（编译期纪律的运行侧对偶）。
    let describe = |o: DispatchOutcome| match o {
        DispatchOutcome::Committed => "committed",
        DispatchOutcome::Rejected(DispatchRejection::Budget) => "budget",
        DispatchOutcome::Rejected(DispatchRejection::Capacity) => "capacity",
        DispatchOutcome::Deferred(_) => "deferred",
        DispatchOutcome::Closed => "closed",
        _ => "future variant",
    };
    let store = BoundedStore::new(10, 1);
    assert_eq!(describe(store.dispatch_outcome(1)), "committed");
    assert_eq!(describe(store.dispatch_outcome(1)), "capacity");
    assert_eq!(describe(store.dispatch_outcome(99)), "budget");
    store.close();
    assert_eq!(describe(store.dispatch_outcome(1)), "closed");
    assert_eq!(
        describe(DispatchOutcome::Deferred(DeferredReceipt::new(1, 0))),
        "deferred"
    );
}

#[test]
fn rejected_transition_does_not_poison_later_commits() {
    // 拒绝是资源保护不是失败：同一 store 后续合法转换照常提交（契约③推论）。
    let store = BoundedStore::new(10, 8);
    assert_eq!(
        store.dispatch_outcome(11),
        DispatchOutcome::Rejected(DispatchRejection::Budget)
    );
    assert_eq!(store.dispatch_outcome(2), DispatchOutcome::Committed);
    assert_eq!(*store.snapshot(), 2);
}
