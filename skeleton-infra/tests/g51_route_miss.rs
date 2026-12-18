#![cfg(feature = "compose")]
//! route_misses 读数语义验收（#327 §3：`unwrap=None` 未命中尝试数，不是确认 bug 数）。
//!
//! 判别力：miss 计数删掉 → miss 断言红；计数误挪进命中路径 → hit 断言红；
//! 实例计数改成全局 → 新实例清零断言红；probe 用例钉 N−1 正常 miss 口径
//! （父层探测式路由下非目标分支的正常未命中同样计入）。

use skeleton::{
    BridgedInto, Effect, EffectBuf, EffectSink, EffectWriter, Fragment, FragmentInto, Infallible,
    Reducer,
};

#[derive(Clone, Debug, PartialEq)]
struct Parent {
    child: u32,
    sibling: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum PAction {
    Child(u32),
    Other,
}

/// `combine!`/`combine` 函数的子件（旧 Reducer 形）。
struct AddOne;

impl Reducer for AddOne {
    type State = u32;
    type Action = u32;
    type Op = Infallible;

    fn initial(&self) -> u32 {
        0
    }

    fn reduce(&self, s: &u32, a: u32, _out: &mut EffectWriter<u32, Infallible>) -> u32 {
        s + a
    }
}

/// `combine_into!` 的子件（FragmentInto 形）。
struct AddOneInto;

impl FragmentInto for AddOneInto {
    type State = u32;
    type Action = u32;
    type Op = Infallible;

    fn reduce_into<S: EffectSink<Effect<u32, Infallible>>>(
        &self,
        s: &u32,
        a: u32,
        _out: &mut S,
    ) -> u32 {
        s + a
    }
}

#[test]
fn combine_hit_does_not_count_and_miss_counts_once() {
    let frag = skeleton_infra::combine!(
        AddOne,
        Parent.child,
        wrap: PAction::Child,
        unwrap: |p: &PAction| match p {
            PAction::Child(c) => Some(*c),
            _ => None,
        },
        lift: |_, _| {},
    );
    let mut out: EffectBuf<PAction, Infallible> = EffectBuf::new();

    // 命中：不计数；状态迁移。
    let next = BridgedInto::reduce_into(
        &frag,
        &Parent {
            child: 0,
            sibling: 0,
        },
        PAction::Child(5),
        &mut out,
    );
    assert_eq!(frag.route_misses(), 0, "命中不得计数");
    assert_eq!(next.child, 5);

    // 预期 miss：恰 +1；状态原样、零效果。
    let missed = BridgedInto::reduce_into(&frag, &next, PAction::Other, &mut out);
    assert_eq!(frag.route_misses(), 1, "unwrap=None 恰计一次");
    assert_eq!(
        missed,
        Parent {
            child: 5,
            sibling: 0
        },
        "miss 状态原样"
    );
    assert_eq!(out.len(), 0, "miss 零效果");

    // 同实例累积：再来两次 miss → 3。
    BridgedInto::reduce_into(&frag, &missed, PAction::Other, &mut out);
    BridgedInto::reduce_into(&frag, &missed, PAction::Other, &mut out);
    assert_eq!(frag.route_misses(), 3, "多次未命中累积");
}

#[test]
fn combine_new_instance_starts_at_zero() {
    let first = skeleton_infra::combine!(AddOne, Parent.child, PAction::Child);
    BridgedInto::reduce_into(
        &first,
        &Parent {
            child: 0,
            sibling: 0,
        },
        PAction::Other,
        &mut EffectBuf::<PAction, Infallible>::new(),
    );
    assert_eq!(first.route_misses(), 1);

    // 宏产物重建 = 新实例，计数从零开始（命中一次锚住类型并证明命中不计数）。
    let second = skeleton_infra::combine!(AddOne, Parent.child, PAction::Child);
    BridgedInto::reduce_into(
        &second,
        &Parent {
            child: 0,
            sibling: 0,
        },
        PAction::Child(1),
        &mut EffectBuf::<PAction, Infallible>::new(),
    );
    assert_eq!(
        second.route_misses(),
        0,
        "重建产物不继承旧实例计数（命中亦不计数）"
    );
}

#[test]
fn combine_into_hit_miss_and_accumulation() {
    let frag =
        skeleton_infra::combine_into!(AddOneInto, Parent.child, PAction::Child, discard_effects,);
    let mut out: EffectBuf<PAction, Infallible> = EffectBuf::new();

    // 命中（fused 入口）：不计数。
    let next = FragmentInto::reduce_into(
        &frag,
        &Parent {
            child: 0,
            sibling: 0,
        },
        PAction::Child(5),
        &mut out,
    );
    assert_eq!(frag.route_misses(), 0, "命中不计数（fused 路径同口径）");
    assert_eq!(next.child, 5);

    let missed = FragmentInto::reduce_into(&frag, &next, PAction::Other, &mut out);
    assert_eq!(frag.route_misses(), 1);
    assert_eq!(missed.child, 5, "miss 状态原样");
    assert_eq!(out.len(), 0, "miss 零效果");

    // 旧 Fragment 入口与 fused 入口共用同一实例计数。
    let again = Fragment::reduce(
        &frag,
        &missed,
        PAction::Other,
        &mut EffectWriter::from(&mut out),
    );
    assert_eq!(frag.route_misses(), 2, "两个入口共用同一 miss 计数");
    assert_eq!(again.child, 5);
}

#[test]
fn combine_into_new_instance_starts_at_zero() {
    let first =
        skeleton_infra::combine_into!(AddOneInto, Parent.child, PAction::Child, discard_effects,);
    FragmentInto::reduce_into(
        &first,
        &Parent {
            child: 0,
            sibling: 0,
        },
        PAction::Other,
        &mut EffectBuf::<PAction, Infallible>::new(),
    );
    assert_eq!(first.route_misses(), 1);

    let second =
        skeleton_infra::combine_into!(AddOneInto, Parent.child, PAction::Child, discard_effects,);
    // 命中一次锚住类型并证明新实例不继承旧计数（命中亦不计数）。
    FragmentInto::reduce_into(
        &second,
        &Parent {
            child: 0,
            sibling: 0,
        },
        PAction::Child(1),
        &mut EffectBuf::<PAction, Infallible>::new(),
    );
    assert_eq!(
        second.route_misses(),
        0,
        "重建产物不继承旧实例计数（命中亦不计数）"
    );
}

/// #327 §3：父层探测式把同一 action 送进 N 个子分片是正常路由流程——非目标
/// 分支的正常未命中同样计入（每拍至多 N−1 次正常 miss），计数不是确认 bug 数。
#[test]
fn probing_two_branches_counts_normal_misses() {
    // a 只认 Child；b 只认 Other。
    let a = skeleton_infra::combine!(AddOne, Parent.child, PAction::Child);
    let b = skeleton_infra::combine!(
        AddOne,
        Parent.sibling,
        wrap: |_c: u32| PAction::Other,
        unwrap: |p: &PAction| match p {
            PAction::Other => Some(1u32),
            _ => None,
        },
        lift: |_, _| {},
    );

    let s0 = Parent {
        child: 0,
        sibling: 0,
    };
    let mut out: EffectBuf<PAction, Infallible> = EffectBuf::new();
    // 每个动作探测式送进两个分片：目标分支命中，另一分支记一次正常 miss。
    let s1 = BridgedInto::reduce_into(&a, &s0, PAction::Child(5), &mut out);
    let s2 = BridgedInto::reduce_into(&b, &s1, PAction::Child(5), &mut out);
    let s3 = BridgedInto::reduce_into(&a, &s2, PAction::Other, &mut out);
    let s4 = BridgedInto::reduce_into(&b, &s3, PAction::Other, &mut out);
    let s5 = BridgedInto::reduce_into(&a, &s4, PAction::Child(6), &mut out);
    let s6 = BridgedInto::reduce_into(&b, &s5, PAction::Child(6), &mut out);
    let s7 = BridgedInto::reduce_into(&a, &s6, PAction::Other, &mut out);
    let s8 = BridgedInto::reduce_into(&b, &s7, PAction::Other, &mut out);

    assert_eq!(
        a.route_misses(),
        2,
        "a 的两次未命中是 b 分支探测的正常 miss"
    );
    assert_eq!(
        b.route_misses(),
        2,
        "b 的两次未命中是 a 分支探测的正常 miss"
    );
    assert_eq!(s8.sibling, 2, "两次 Other 都被 b 处理");
    assert_eq!(s8.child, 11, "两次 Child 都被 a 处理");
}
