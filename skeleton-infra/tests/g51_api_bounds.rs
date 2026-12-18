#![cfg(feature = "compose")]
//! 组合产物类型边界验收（#327 §Observability/API/concurrency：真实 SyncStore
//! 可持有的组合面 + lift 0/1/many 显形 + Emit wrap 恰一次）。
//!
//! 判别力：Emit 双 wrap / 漏 wrap → child 切片终值 ≠ 42 红；lift 输出被框架
//! 截断或复制 → fx 计数 ≠ 4 红；根界（Send+Sync）不满足时本文件整体编译失败
//! （auto-trait 由泛型成员决定——compile-fail 侧由 compose.rs 的并发边界
//! doctest 钉）。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use skeleton::{
    ActionSender, Effect, EffectId, EffectRuntime, EffectSink, EffectWriter, Fragment,
    FragmentInto, Reducer, Store as _,
};
use skeleton_infra::runtime::SyncStore;

#[derive(Clone, Debug, PartialEq)]
struct Parent {
    child: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum PAction {
    Child(CAct),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CAct {
    /// 状态迁移 + `Emit(Add(1))` 回灌——Emit wrap 链路探针。
    Inc(u32),
    /// 纯状态迁移（Emit 回灌的落点）。
    Add(u32),
    /// 效果扇出探针：产一条 `Run{id:n+1, op:n}`，lift 按 op 决定 0/1/3 输出。
    Op(u8),
}

struct ChildFrag;

impl FragmentInto for ChildFrag {
    type State = u32;
    type Action = CAct;
    type Op = u64;

    fn reduce_into<S: EffectSink<Effect<CAct, u64>>>(&self, s: &u32, a: CAct, out: &mut S) -> u32 {
        match a {
            CAct::Inc(n) => {
                out.push(Effect::Emit(CAct::Add(1)));
                s + n
            }
            CAct::Add(n) => s + n,
            CAct::Op(n) => {
                out.push(Effect::Run {
                    id: EffectId::new(u64::from(n) + 1),
                    op: u64::from(n),
                });
                *s
            }
        }
    }
}

/// lift 扇出：op=0 → 0 条（调用方闭包显式决定丢弃该条 Run）、op=1 → 1 条、
/// op=2 → 3 条。测试用 Vec 承载扇出类型统一；生产指引是惰性 iterator/map
/// （compose.rs CombineInto 文档：caller-owned 临时对象不受 sink cap 约束）。
fn lift(e: Effect<CAct, u64>) -> Vec<Effect<PAction, u64>> {
    match e {
        Effect::Run { id, op } => match op {
            0 => Vec::new(),
            1 => vec![Effect::Run { id, op }],
            2 => vec![
                Effect::Run { id, op },
                Effect::Run { id, op },
                Effect::Run { id, op },
            ],
            _ => vec![Effect::Run { id, op }],
        },
        Effect::Cancel { id } => vec![Effect::Cancel { id }],
        // Emit 到不了 lift（MapSink 先经 wrap 上浮）；词表演进臂。
        _ => Vec::new(),
    }
}

/// 根 Feature：委托分片（产物只实现 Fragment——根由本层承担，闭包全无捕获
/// ⇒ Send+Sync 成立，SyncStore 根界由装配点证明）。
struct Root<F> {
    frag: F,
}

impl<F> Reducer for Root<F>
where
    F: Fragment<State = Parent, Action = PAction, Op = u64>,
{
    type State = Parent;
    type Action = PAction;
    type Op = u64;

    fn initial(&self) -> Parent {
        Parent { child: 0 }
    }

    fn reduce(&self, s: &Parent, a: PAction, out: &mut EffectWriter<PAction, u64>) -> Parent {
        self.frag.reduce(s, a, out)
    }
}

#[derive(Clone)]
struct CountingFx(Arc<AtomicU64>);

impl EffectRuntime<PAction, u64> for CountingFx {
    fn run(&mut self, _: Effect<PAction, u64>, _: &ActionSender<PAction>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn syncstore_holds_fused_fragment_with_lift_fanout_and_emit_wrap() {
    let runs = Arc::new(AtomicU64::new(0));
    let frag = skeleton_infra::combine_into!(
        ChildFrag,
        Parent.child,
        PAction::Child,
        lift: lift,
    );
    let store = SyncStore::new(Root { frag }, CountingFx(Arc::clone(&runs)));

    // Emit 自动 wrap 恰一次：Inc(41) → Emit(Add(1)) → wrap → Child(Add(1)) 回灌
    // → child 切片 = 41 + 1 = 42（不 wrap 得不到回灌，双 wrap 会是 43）。
    store.dispatch(PAction::Child(CAct::Inc(41)));
    assert_eq!(
        store.snapshot().child,
        42,
        "Emit 恰 wrap 一次（多/少一次回灌都得不到 42）"
    );

    // lift 0/1/many：0 = 调用方闭包显式决定丢弃（框架不截断也不复制）。
    store.dispatch(PAction::Child(CAct::Op(0)));
    store.dispatch(PAction::Child(CAct::Op(1)));
    store.dispatch(PAction::Child(CAct::Op(2)));
    assert_eq!(
        runs.load(Ordering::Relaxed),
        4,
        "0+1+3 条 Run 全部经解释器（框架不静默丢弃 lift 输出）"
    );
    assert_eq!(store.snapshot().child, 42, "Op 拍不迁移状态");
    store.close();
}
