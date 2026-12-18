#![cfg(all(feature = "runtime", feature = "testing", feature = "compose"))]
//! 融合写入（ADR-0011 §2.2 / issue#235 二段）的公共面验收。
//!
//! 钉四件事：
//!
//! 1. 全链共用**一份**暂存预算：子层在 `reduce_into` 停靠点观测到的额度 = 父层
//!    预算 − 祖先已写条数（`Some(0)` = 精确零，不是「不限」）。
//! 2. 溢出**沿链传播**且整段原子拒绝（不静默截断、零转发、状态不前进）。
//! 3. `lift` 的 0/1/多输出都成立（无临时 Vec 的形态由调用点自选）。
//! 4. 旧 `Fragment` 经 `BufferedInto` 适配器可进融合树（保留旧回调时点）。
//!
//! #279 观测面注记：预算共享在融合路径由根 cap 逐条 push **live** 兜底
//! （每条 push 直达根缓冲，超界即 latch）——叶子停靠点的额度读数随窄视图
//! 收窄消失（能力隔离），等义判据落在 outcome 面（超界整段拒绝、恰界精确
//! 条数转发）。

use skeleton::{
    Effect, EffectId, EffectRuntime, EffectSink, EffectWriter, Fragment, FragmentInto, Infallible,
    Reducer, Store as _,
};
use skeleton_infra::runtime::{DispatchOutcome, SyncStore};
use std::sync::{Arc, Mutex};

/// 叶子：融合写法——效果**直接写 sink**（无中间缓冲）。
/// #279：停靠点额度读数随窄视图收窄消失；预算判据落在 outcome 面。
struct Leaf;

impl FragmentInto for Leaf {
    type State = u32;
    type Action = u32;
    type Op = Infallible;

    fn reduce_into<S>(&self, s: &u32, a: u32, out: &mut S) -> u32
    where
        S: EffectSink<Effect<u32, Infallible>>,
    {
        for i in 0..a {
            out.push(Effect::Cancel {
                id: EffectId::new(u64::from(i) + 1),
            });
        }
        s + 1
    }
}

/// 旧写法叶子（只实现 `Fragment`），用于验证 `Buffered` 适配器互操作。
struct OldLeaf;

impl Reducer for OldLeaf {
    type State = u32;
    type Action = u32;
    type Op = Infallible;

    fn initial(&self) -> u32 {
        0
    }

    fn reduce(&self, s: &u32, a: u32, out: &mut EffectWriter<u32, Infallible>) -> u32 {
        for i in 0..a {
            out.push(Effect::Cancel {
                id: EffectId::new(u64::from(i) + 1),
            });
        }
        s + 1
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
struct MidState {
    leaf: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum MidAction {
    Leaf(u32),
}

struct Mid;

impl FragmentInto for Mid {
    type State = MidState;
    type Action = MidAction;
    type Op = Infallible;

    fn reduce_into<S>(&self, s: &MidState, a: MidAction, out: &mut S) -> MidState
    where
        S: EffectSink<Effect<MidAction, Infallible>>,
    {
        // 自己先占一个槽：同一份根预算被扣掉（融合路径 push 直达根缓冲）。
        out.push(Effect::Cancel {
            id: EffectId::new(100),
        });
        skeleton_infra::combine_into!(
            Leaf,
            MidState.leaf,
            MidAction::Leaf,
            lift: |e: Effect<u32, Infallible>| match e {
                // 1 → 2 条：fan-out > 1 也受同一预算约束。
                Effect::Cancel { id } => vec![Effect::Cancel { id }, Effect::Cancel { id }],
                _ => Vec::new(),
            }
        )
        .reduce_into(s, a, out)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
struct RootState {
    mid: MidState,
    old: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum RootAction {
    Mid(MidAction),
    /// 走旧 `Fragment` + `BufferedInto` 适配器（互操作臂）。
    Old(u32),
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
        match a {
            RootAction::Mid(a) => skeleton_infra::combine_into!(
                Mid,
                RootState.mid,
                RootAction::Mid,
                lift: |e: Effect<MidAction, Infallible>| match e {
                    // 根层 1:1（放大只发生在叶子层，便于逐项验算）。
                    Effect::Cancel { id } => vec![Effect::Cancel { id }],
                    _ => Vec::new(),
                }
            )
            .reduce(s, RootAction::Mid(a), out),
            RootAction::Old(n) => skeleton_infra::combine_into!(
                skeleton_infra::compose::BufferedInto::new(OldLeaf),
                RootState.old,
                RootAction::Old,
                lift: |e: Effect<u32, Infallible>| match e {
                    Effect::Cancel { id } => vec![Effect::Cancel { id }],
                    _ => Vec::new(),
                }
            )
            .reduce(s, RootAction::Old(n), out),
        }
    }
}

#[derive(Default)]
struct Counting {
    cancelled: Arc<Mutex<u32>>,
}

impl EffectRuntime<RootAction, Infallible> for Counting {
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

fn store(cancelled: &Arc<Mutex<u32>>, budget: usize) -> SyncStore<RootState, RootAction> {
    let s = SyncStore::new(
        Root,
        Counting {
            cancelled: Arc::clone(cancelled),
        },
    );
    s.set_segment_effect_budget(budget);
    s
}

/// 融合链共用一份预算：祖先已写条数与叶子 fan-out 全部计入**同一次转换**的根
/// 预算（超界整段拒绝）。#279：额度读数观测改为 outcome 面等义判据。
#[test]
fn fused_chain_shares_one_budget_across_levels() {
    let cancelled = Arc::new(Mutex::new(0));
    // 预算 6：中间自己先写 1 条，叶子每条 ×2（中间层 lift）。
    let s = store(&cancelled, 6);

    // 超界：1（中间）+ 3×2（叶子 ×2 fan-out）= 7 > 6 ⇒ 整段拒绝、零转发。
    let over = s
        .dispatch_with_receipt(RootAction::Mid(MidAction::Leaf(3)))
        .expect("准入");
    assert_eq!(over.wait(), DispatchOutcome::BudgetRejected { rejected: 1 });
    assert_eq!(s.snapshot().mid.leaf, 0, "被拒转换不发布 next state");
    assert_eq!(*cancelled.lock().expect("cancelled 锁"), 0, "零转发");

    // 上限内：1 + 2×2 = 5 ≤ 6 ⇒ 接受。
    let ok = s
        .dispatch_with_receipt(RootAction::Mid(MidAction::Leaf(2)))
        .expect("准入");
    assert_eq!(ok.wait(), DispatchOutcome::Completed);
    assert_eq!(s.snapshot().mid.leaf, 1);
    assert_eq!(
        *cancelled.lock().expect("cancelled 锁"),
        5,
        "1 + 2×2 条转发（祖先 1 条计入同一份预算）"
    );
}

/// 预算用满：后续任何 push 都被根缓冲拒绝并把溢出 latch 留在根（整段拒绝）。
#[test]
fn fused_chain_with_exhausted_budget_is_rejected_atomically() {
    let cancelled = Arc::new(Mutex::new(0));
    let s = store(&cancelled, 1);
    // 中间自己写 1 条就把预算用满 ⇒ 叶子的任何 push 都触发根 latch。
    let over = s
        .dispatch_with_receipt(RootAction::Mid(MidAction::Leaf(1)))
        .expect("准入");
    assert_eq!(over.wait(), DispatchOutcome::BudgetRejected { rejected: 1 });
    assert_eq!(
        *cancelled.lock().expect("cancelled 锁"),
        0,
        "用满后越界 push 不得静默放行（整段拒绝、零转发）"
    );
}

/// 旧 `Fragment` 经 `BufferedInto` 适配器进融合树：效果照常产出、预算照常约束
/// （#279：适配器子缓冲不借父额度，整段转交由根 cap 兜底——超界同样整段拒绝）。
#[test]
fn buffered_adapter_keeps_old_fragment_usable_in_fused_tree() {
    let cancelled = Arc::new(Mutex::new(0));
    let s = store(&cancelled, 4);

    let ok = s.dispatch_with_receipt(RootAction::Old(3)).expect("准入");
    assert_eq!(ok.wait(), DispatchOutcome::Completed);
    assert_eq!(
        *cancelled.lock().expect("cancelled 锁"),
        3,
        "旧路径 3 条照常转发"
    );

    // 超界仍整段拒绝（转交在根缓冲超界 ⇒ latch ⇒ 零转发）。
    let over = s.dispatch_with_receipt(RootAction::Old(9)).expect("准入");
    assert_eq!(over.wait(), DispatchOutcome::BudgetRejected { rejected: 1 });
    assert_eq!(*cancelled.lock().expect("cancelled 锁"), 3, "被拒零转发");
}
