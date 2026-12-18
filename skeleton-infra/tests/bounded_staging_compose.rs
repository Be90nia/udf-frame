#![cfg(all(feature = "runtime", feature = "testing", feature = "compose"))]
//! `combine!` 委托与 `TestStore` 路径的**同款边界**（ADR-0011 §2.2，issue#233 票①）。
//!
//! 钉两件事：
//!
//! 1. `combine!` 委托链产出的效果与父自己的输出共用**同一个**暂存位 ⇒ 上限按
//!    「整次转换的总条数」计，超界即整次被拒（不是按片段各计一份）。
//! 2. `TestStore` 走 legacy `dispatch` 路径 ⇒ 预算拒绝**不 panic**、状态不前进、
//!    无残留效果（测试面不得把被拒转换伪装成一次成功迁移）。

use skeleton::{
    BridgedInto, Effect, EffectId, EffectRuntime, EffectWriter, Fragment, Reducer, Store as _,
};
use skeleton_infra::runtime::{DispatchOutcome, SyncStore};
use skeleton_infra::testing::TestStore;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};

/// 默认 per-reducer 分段预算（`DEFAULT_SEGMENT_EFFECT_BUDGET` 是私有常量；
/// 测试面按 `docs/reference.md` §资源上限与默认值的公开口径钉 4096）。
const DEFAULT_SEGMENT_EFFECT_BUDGET: u32 = 4096;

#[derive(Clone, Debug, PartialEq)]
struct ChildState {
    count: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum ChildAction {
    /// 产 `n` 条 `Cancel` 效果（零 `op` 载荷 ⇒ `Op = Infallible` 可测）
    Cuts(u32),
}

struct ChildFeature;

impl Reducer for ChildFeature {
    type State = ChildState;
    type Action = ChildAction;
    type Op = Infallible;

    fn initial(&self) -> ChildState {
        ChildState { count: 0 }
    }

    fn reduce(
        &self,
        s: &ChildState,
        a: ChildAction,
        out: &mut EffectWriter<ChildAction, Infallible>,
    ) -> ChildState {
        match a {
            ChildAction::Cuts(n) => {
                for i in 0..n {
                    out.push(Effect::Cancel {
                        id: EffectId::new(u64::from(i) + 1),
                    });
                }
            }
        }
        ChildState { count: s.count + 1 }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ParentState {
    child: ChildState,
}

#[derive(Clone, Debug, PartialEq)]
enum ParentAction {
    Child(ChildAction),
}

/// 组合根：`combine!` 显式 `lift`（子效果上提到父词表）。
///
/// 短形态省略 `lift` 会走零效果闸（子效果被证明可丢）⇒ 本票要测「委托链输出
/// 计入同一暂存位」，必须显式上提。
fn parent_fragment() -> impl BridgedInto<State = ParentState, Action = ParentAction, Op = Infallible>
{
    skeleton_infra::combine!(
        ChildFeature,
        ParentState.child,
        ParentAction::Child,
        lift: |effect: Effect<ChildAction, Infallible>,
               out: &mut EffectWriter<ParentAction, Infallible>| {
            // 子词表只产 `Cancel`（`Op = Infallible` ⇒ 无 `Run`；本夹具无 `Emit`）。
            if let Effect::Cancel { id } = effect {
                out.push(Effect::Cancel { id });
            }
        }
    )
}

struct Parent;

impl Reducer for Parent {
    type State = ParentState;
    type Action = ParentAction;
    type Op = Infallible;

    fn initial(&self) -> ParentState {
        ParentState {
            child: ChildState { count: 0 },
        }
    }

    fn reduce(
        &self,
        s: &ParentState,
        a: ParentAction,
        out: &mut EffectWriter<ParentAction, Infallible>,
    ) -> ParentState {
        // 案乙挂载：缓冲组合树经框架根适配器进窄视图世界（#279）。
        skeleton_infra::compose::TreeRoot::new(parent_fragment()).reduce(s, a, out)
    }
}

/// 解释器：只记条数（`Cancel` 无 `op` 载荷）。
#[derive(Default)]
struct Counting {
    cancelled: Arc<Mutex<u32>>,
}

impl EffectRuntime<ParentAction, Infallible> for Counting {
    fn run(
        &mut self,
        effect: Effect<ParentAction, Infallible>,
        _back: &skeleton::ActionSender<ParentAction>,
    ) {
        if let Effect::Cancel { .. } = effect {
            *self.cancelled.lock().expect("cancelled 锁") += 1;
        }
    }
}

/// 委托链的输出按**整次转换**计上限：父 + 子合计 3 条 > 上限 2 ⇒ 整次被拒；
/// 恰在上限则照常提交。判别：按片段各计一份（3 条也过）即红。
#[test]
fn combined_reducer_output_is_bounded_as_one_transition() {
    let cancelled = Arc::new(Mutex::new(0));
    let store = SyncStore::new(
        Parent,
        Counting {
            cancelled: Arc::clone(&cancelled),
        },
    );
    store.set_segment_effect_budget(2);

    let over = store
        .dispatch_with_receipt(ParentAction::Child(ChildAction::Cuts(3)))
        .expect("准入");
    assert_eq!(over.wait(), DispatchOutcome::BudgetRejected { rejected: 1 });
    assert_eq!(
        store.snapshot().child.count,
        0,
        "被拒转换不发布 next state（含 combine! 写回的切片）"
    );
    assert_eq!(*cancelled.lock().expect("cancelled 锁"), 0, "效果零转发");

    let at = store
        .dispatch_with_receipt(ParentAction::Child(ChildAction::Cuts(2)))
        .expect("准入");
    assert_eq!(at.wait(), DispatchOutcome::Completed, "恰在上限：照常提交");
    assert_eq!(store.snapshot().child.count, 1);
    assert_eq!(*cancelled.lock().expect("cancelled 锁"), 2);
}

/// `TestStore` 路径（legacy `dispatch` + idle 快照）：默认上限下超量 ⇒ 不 panic、
/// 状态不前进、无残留效果。判别：预算拒绝走 panic 口径即红；状态被提交即红。
#[test]
fn teststore_path_rejects_over_default_cap_without_panic_or_state_change() {
    let mut ts = TestStore::new(Parent);
    ts.dispatch(ParentAction::Child(ChildAction::Cuts(
        DEFAULT_SEGMENT_EFFECT_BUDGET + 1,
    )));
    assert_eq!(
        ts.state().child.count,
        0,
        "被拒转换不发布 next state（TestStore 的 idle 快照 = 旧状态）"
    );
    ts.finish();

    // 恰在上限的转换照常过（片段真被调用、状态照常写回；效果进了脚本队列）。
    let mut at_cap = TestStore::new(Parent);
    at_cap.dispatch(ParentAction::Child(ChildAction::Cuts(2)));
    assert_eq!(at_cap.state().child.count, 1, "上限内：接受");
    assert_eq!(at_cap.pending_effects(), 2, "上限内：效果照常产出");
}

// ── 全链 live staging（#235 / ADR-0011 §2.2）：嵌套深度 2 的额度共享与溢出传播 ──

/// 叶子：reduce 停靠点记录它拿到的**暂存额度**（子缓冲上限），再按需产效果。
#[derive(Clone, Debug, PartialEq, Default)]
struct LeafState {
    n: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum LeafAction {
    Cuts(u32),
}

struct Leaf;

impl Reducer for Leaf {
    type State = LeafState;
    type Action = LeafAction;
    type Op = Infallible;

    fn initial(&self) -> LeafState {
        LeafState { n: 0 }
    }

    fn reduce(
        &self,
        s: &LeafState,
        a: LeafAction,
        out: &mut EffectWriter<LeafAction, Infallible>,
    ) -> LeafState {
        let LeafAction::Cuts(n) = a;
        for i in 0..n {
            out.push(Effect::Cancel {
                id: EffectId::new(u64::from(i) + 1),
            });
        }
        LeafState { n: s.n + 1 }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
struct MidState {
    leaf: LeafState,
}

#[derive(Clone, Debug, PartialEq)]
enum MidAction {
    Leaf(LeafAction),
}

struct Mid;

impl Reducer for Mid {
    type State = MidState;
    type Action = MidAction;
    type Op = Infallible;

    fn initial(&self) -> MidState {
        MidState::default()
    }

    fn reduce(
        &self,
        s: &MidState,
        a: MidAction,
        out: &mut EffectWriter<MidAction, Infallible>,
    ) -> MidState {
        // 自己先占一个槽 ⇒ 叶子的可用额度比根预算少 1（嵌套扣除祖先存活缓冲；
        // #279 共享判据落在 outcome 面：祖先已占槽位计入同一份根预算）。
        out.push(Effect::Cancel {
            id: EffectId::new(100),
        });
        // 案乙挂载：本层缓冲组合树经框架根适配器进窄视图世界（#279）。
        skeleton_infra::compose::TreeRoot::new(skeleton_infra::compose::combine(
            |s: &MidState| &s.leaf,
            |s: &mut MidState, c: LeafState| s.leaf = c,
            MidAction::Leaf,
            |pa: &MidAction| match pa {
                MidAction::Leaf(la) => Some(la.clone()),
            },
            Leaf,
            |effect: Effect<LeafAction, Infallible>,
             out: &mut EffectWriter<MidAction, Infallible>| {
                if let Effect::Cancel { id } = effect {
                    out.push(Effect::Cancel { id });
                }
            },
        ))
        .reduce(s, a, out)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
struct RootState {
    mid: MidState,
}

#[derive(Clone, Debug, PartialEq)]
enum RootAction {
    Mid(MidAction),
}

struct Root;

impl Reducer for Root {
    type State = RootState;
    type Action = RootAction;
    type Op = Infallible;

    fn initial(&self) -> RootState {
        RootState::default()
    }

    fn reduce(
        &self,
        s: &RootState,
        a: RootAction,
        out: &mut EffectWriter<RootAction, Infallible>,
    ) -> RootState {
        skeleton_infra::compose::TreeRoot::new(skeleton_infra::compose::combine(
            |s: &RootState| &s.mid,
            |s: &mut RootState, c: MidState| s.mid = c,
            RootAction::Mid,
            |pa: &RootAction| match pa {
                RootAction::Mid(ma) => Some(ma.clone()),
            },
            Mid,
            |effect: Effect<MidAction, Infallible>,
             out: &mut EffectWriter<RootAction, Infallible>| {
                if let Effect::Cancel { id } = effect {
                    out.push(Effect::Cancel { id });
                }
            },
        ))
        .reduce(s, a, out)
    }
}

/// 解释器：只记条数（根词表）。
#[derive(Default)]
struct RootCounting {
    cancelled: Arc<Mutex<u32>>,
}

impl EffectRuntime<RootAction, Infallible> for RootCounting {
    fn run(
        &mut self,
        effect: Effect<RootAction, Infallible>,
        _back: &skeleton::ActionSender<RootAction>,
    ) {
        if let Effect::Cancel { .. } = effect {
            *self.cancelled.lock().expect("cancelled 锁") += 1;
        }
    }
}

/// 嵌套组合链（深度 2）共用**同一份**暂存预算：祖先已占槽位计入同一份根预算
/// ⇒ 全链条数受同一预算约束；超出预算 ⇒ 整段原子拒绝（不静默截断、零转发）。
/// #279：叶子停靠点的额度读数随窄视图收窄消失，判据落在 outcome 面——
/// 边界逐条钉：叶子恰用满「根预算 − 祖先已占」则收，多一条即拒。
///
/// 判别：① 祖先槽位不计入共享预算 ⇒ 叶子恰界臂多收一条不拒即红；② 溢出回传
/// 断裂 ⇒ 截断后的前缀被当成功提交（`BudgetRejected` 变成 `Completed`）即红。
#[test]
fn nested_compose_chain_shares_one_staging_budget() {
    let cancelled = Arc::new(Mutex::new(0));
    let store = SyncStore::new(
        Root,
        RootCounting {
            cancelled: Arc::clone(&cancelled),
        },
    );
    store.set_segment_effect_budget(6);

    // 上限内：中间自己 1 + 叶子 2 = 3 ≤ 6 ⇒ 接受。
    let ok = store
        .dispatch_with_receipt(RootAction::Mid(MidAction::Leaf(LeafAction::Cuts(2))))
        .expect("准入");
    assert_eq!(ok.wait(), DispatchOutcome::Completed);
    assert_eq!(store.snapshot().mid.leaf.n, 1);
    assert_eq!(
        *cancelled.lock().expect("cancelled 锁"),
        3,
        "1 + 2 条照常转发"
    );
    // 恰界：中间已占 1 ⇒ 叶子恰 5 条 = 根预算 6−1 ⇒ 整段收（祖先槽位计入共享）。
    let at = store
        .dispatch_with_receipt(RootAction::Mid(MidAction::Leaf(LeafAction::Cuts(5))))
        .expect("准入");
    assert_eq!(
        at.wait(),
        DispatchOutcome::Completed,
        "恰用满共享额度：照常提交"
    );
    assert_eq!(store.snapshot().mid.leaf.n, 2);
    assert_eq!(
        *cancelled.lock().expect("cancelled 锁"),
        3 + 6,
        "祖先 1 条 + 叶子 5 条照常转发（累计 3 + 6 = 9）"
    );

    // 多一条：1 + 6 = 7 > 6 ⇒ 整段拒绝（零转发、状态不发布）。
    let over = store
        .dispatch_with_receipt(RootAction::Mid(MidAction::Leaf(LeafAction::Cuts(6))))
        .expect("准入");
    assert_eq!(over.wait(), DispatchOutcome::BudgetRejected { rejected: 1 });
    assert_eq!(store.snapshot().mid.leaf.n, 2, "被拒转换不发布 next state");
    assert_eq!(
        *cancelled.lock().expect("cancelled 锁"),
        9,
        "被拒转换零转发（截断前缀也不得外泄；恰界臂累计 9 不变）"
    );

    // 大超：1 + 9 条同样整段拒绝。
    let over9 = store
        .dispatch_with_receipt(RootAction::Mid(MidAction::Leaf(LeafAction::Cuts(9))))
        .expect("准入");
    assert_eq!(
        over9.wait(),
        DispatchOutcome::BudgetRejected { rejected: 1 }
    );
}
