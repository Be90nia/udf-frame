//! 迁移指引的可编译校验（#239 §4）：旧 `combine!` 与新 `combine_into!` +
//! `FragmentInto` 在等义输入下产生相同 state/effects；
//! `BufferedInto<F>` 作为旧子件进融合树的兼容桥（#279：强世界租约版
//! `Buffered` 经 `TreeRoot` 挂窄视图，本文件桥的是融合树位点）。
//! `docs/reference.md`「融合写入迁移」引用本文件。
#![cfg(feature = "compose")]

use std::convert::Infallible;

use skeleton::{BridgedInto, Effect, EffectBuf, EffectSink, EffectWriter, FragmentInto, Reducer};

#[derive(Clone, Debug, Default, PartialEq)]
struct Parent {
    total: u32,
    child: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum PAct {
    Child(u32),
    Touch,
}

/// 旧形态子件：产出一条 `Emit`（父词表经 `wrap` 自动上浮）。
struct Child;
impl Reducer for Child {
    type State = u32;
    type Action = u32;
    type Op = Infallible;
    fn initial(&self) -> u32 {
        0
    }
    fn reduce(&self, s: &u32, a: u32, out: &mut EffectWriter<u32, Infallible>) -> u32 {
        out.push(Effect::Emit(s + 1));
        s + a
    }
}

/// 新形态子件：原生实现 `FragmentInto`（效果直接写进泛型 sink，无中间缓冲）。
struct ChildInto;
impl FragmentInto for ChildInto {
    type State = u32;
    type Action = u32;
    type Op = Infallible;
    fn reduce_into<S>(&self, s: &u32, a: u32, out: &mut S) -> u32
    where
        S: EffectSink<Effect<u32, Infallible>>,
    {
        out.push(Effect::Emit(s + 1));
        s + a
    }
}

// ---- 旧写法：combine!（#279：缓冲组合产物挂强世界桥接 BridgedInto）----
fn old_form() -> impl BridgedInto<State = Parent, Action = PAct, Op = Infallible> {
    skeleton_infra::combine!(Child, Parent.child, PAct::Child)
}

// ---- 新写法：combine_into!（父 reduce 里把 `reduce_into` 直接写到同一个 out）----
fn new_form() -> impl FragmentInto<State = Parent, Action = PAct, Op = Infallible> {
    skeleton_infra::combine_into!(
        ChildInto,
        Parent.child,
        wrap: PAct::Child,
        unwrap: |p: &PAct| match p {
            PAct::Child(c) => Some(*c),
            PAct::Touch => None,
        },
        lift: |_e: Effect<u32, Infallible>| core::iter::empty()
    )
}

// ---- 兼容桥：子件只有旧 Fragment（不适合改写成 FragmentInto）时包 BufferedInto ----
fn bridge_form() -> impl FragmentInto<State = Parent, Action = PAct, Op = Infallible> {
    skeleton_infra::combine_into!(
        skeleton_infra::compose::BufferedInto::new(Child),
        Parent.child,
        wrap: PAct::Child,
        unwrap: |p: &PAct| match p {
            PAct::Child(c) => Some(*c),
            PAct::Touch => None,
        },
        lift: |_e: Effect<u32, Infallible>| core::iter::empty()
    )
}

/// `Effect` 不实现 `PartialEq`（跨 crate 词表），用 Debug 串比对形状。
fn drain(out: &mut EffectBuf<PAct, Infallible>) -> Vec<String> {
    let mut v = Vec::new();
    while let Some(e) = out.pop_front() {
        v.push(format!("{e:?}"));
    }
    v
}

fn run_old(p: &Parent, a: PAct) -> (Parent, Vec<String>) {
    let mut out = EffectBuf::new();
    let s = old_form().reduce_into(p, a, &mut out);
    (s, drain(&mut out))
}

fn run_new(p: &Parent, a: PAct) -> (Parent, Vec<String>) {
    let mut out = EffectBuf::new();
    let s = new_form().reduce_into(p, a, &mut out);
    (s, drain(&mut out))
}

fn run_bridge(p: &Parent, a: PAct) -> (Parent, Vec<String>) {
    let mut out = EffectBuf::new();
    let s = bridge_form().reduce_into(p, a, &mut out);
    (s, drain(&mut out))
}

#[test]
fn old_and_new_forms_are_equivalent() {
    let p = Parent {
        total: 100,
        child: 0,
    };
    // 命中：路由到子件。
    let (old_s, old_e) = run_old(&p, PAct::Child(2));
    let (new_s, new_e) = run_new(&p, PAct::Child(2));
    assert_eq!(old_s, new_s, "state 等价");
    assert_eq!(old_e, new_e, "effects 等价（Emit 经 wrap 上浮）");
    assert_eq!(
        old_e,
        vec![format!(
            "{:?}",
            Effect::<PAct, Infallible>::Emit(PAct::Child(1))
        )],
        "子件 Emit(1) 上浮为父词表 Emit(Child(1))"
    );

    // 未命中：不动子切片、零效果。
    let (old_s, old_e) = run_old(&p, PAct::Touch);
    let (new_s, new_e) = run_new(&p, PAct::Touch);
    assert_eq!(old_s, new_s);
    assert_eq!(old_e, new_e);
    assert!(old_e.is_empty());
}

#[test]
fn buffered_bridge_matches_fused_form() {
    let p = Parent {
        total: 100,
        child: 0,
    };
    for a in [PAct::Child(3), PAct::Touch] {
        assert_eq!(
            run_new(&p, a.clone()),
            run_bridge(&p, a),
            "Buffered 桥与融合形态等价"
        );
    }
}
