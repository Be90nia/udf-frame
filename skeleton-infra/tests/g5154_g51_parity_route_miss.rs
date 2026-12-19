#![cfg(feature = "compose")]
//! G51 A.8 缺口收口（#335 A.8：fused namespace parity + route_misses 嵌套作用域）。
//!
//! 已覆盖面不重建：`effect_namespace.rs`（combine! validator 九项 + 零效果子件
//! 的状态级 parity）、`g51_fused_namespace.rs`（combine_into! 四形态独立运行）、
//! `g51_route_miss.rs`（平铺 hit/miss/累积/探测 N−1）。本文件补两缺口：
//!
//! ① **轨迹级 parity**：同 fixture 同动作序列下 combine!/combine_into! ×
//!    declared/undeclared 四装配的逐拍效果序列、终态、route_misses 全等——
//!    namespaces 声明只加编译期校验，不触运行时行为。判别力：杀「按声明区间
//!    过滤/重编号效果」「声明臂分叉路由语义」变异（四装配轨迹交叉比对，任一
//!    分叉即红）。
//! ② **嵌套装配的实例作用域计数**：combine_mut 链外层 miss 只记外层、内层
//!    miss 只记内层（外层命中才探测内层）。判别力：杀「计数器全局共享」「计数
//!    挪进命中路径」「外层 miss 误记内层」变异。

use std::convert::identity;
use std::sync::Arc;

use skeleton::{
    BridgedInto, Effect, EffectBuf, EffectId, EffectSink, EffectWriter, FragmentInto, Reducer,
};
use skeleton_infra::compose_mut::{FragmentMut, combine_mut, transactional_reduce};

// ── ① 轨迹级 parity fixture ─────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
struct Parent {
    timer: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum PAction {
    Timer(u32),
    Other,
}

/// 旧 Reducer 形子件：命中产 `Run{id: n+1, op: n}` 一条并自增。
struct RunOnceR;

impl Reducer for RunOnceR {
    type State = u32;
    type Action = u32;
    type Op = u64;

    fn initial(&self) -> u32 {
        0
    }

    fn reduce(&self, s: &u32, a: u32, out: &mut EffectWriter<u32, u64>) -> u32 {
        out.push(Effect::Run {
            id: EffectId::new(u64::from(a) + 1),
            op: u64::from(a),
        });
        s + a
    }
}

/// FragmentInto 形子件：与 RunOnceR 同轨迹形态（fused 直写 sink）。
struct RunOnceI;

impl FragmentInto for RunOnceI {
    type State = u32;
    type Action = u32;
    type Op = u64;

    fn reduce_into<S: EffectSink<Effect<u32, u64>>>(&self, s: &u32, a: u32, out: &mut S) -> u32 {
        out.push(Effect::Run {
            id: EffectId::new(u64::from(a) + 1),
            op: u64::from(a),
        });
        s + a
    }
}

/// combine_into! 的 lift（1 参返回 IntoIterator）：子 `Run` 原样重建为父效果。
fn passthrough(e: Effect<u32, u64>) -> Vec<Effect<PAction, u64>> {
    match e {
        Effect::Run { id, op } => vec![Effect::Run { id, op }],
        _ => Vec::new(),
    }
}

/// combine! 的 lift（2 参：效果 + 父 writer）：同映射，写法随入口形态。
fn passthrough_w(e: Effect<u32, u64>, out: &mut EffectWriter<PAction, u64>) {
    if let Effect::Run { id, op } = e {
        out.push(Effect::Run { id, op });
    }
}

fn unwrap_timer(p: &PAction) -> Option<u32> {
    match p {
        PAction::Timer(c) => Some(*c),
        PAction::Other => None,
    }
}

/// 一次装配的完整轨迹：逐拍效果 `(id, op)`、终态、route_misses。
#[derive(Debug, PartialEq)]
struct Trace {
    effects: Vec<(EffectId, u64)>,
    final_state: Parent,
    route_misses: u64,
}

/// 动作序列：命中、miss、命中、miss、**越界命中**（id 2001 落在声明区间
/// `[0,999]` 之外）⇒ 期望轨迹 `[(6,5),(8,7),(2001,2000)]`、终态 2012、miss 2。
/// 越界拍钉死「声明不得过滤区间外效果」——杀按声明区间过滤效果的变异。
const ACTIONS: [PAction; 5] = [
    PAction::Timer(5),
    PAction::Other,
    PAction::Timer(7),
    PAction::Other,
    PAction::Timer(2000),
];

/// 跑完动作序列，返回逐拍效果与终态（route_misses 是装配具体类型的固有读
/// 数， trait bound 上不可达——由调用方自行接进 [`Trace`]）。
/// 两个入口：combine! 产物走强世界 [`BridgedInto`]，combine_into! 产物走窄面
/// [`FragmentInto`]（各自唯一的公共入口形态）。
fn drive_bridged<B: BridgedInto<State = Parent, Action = PAction, Op = u64>>(
    frag: &B,
) -> (Vec<(EffectId, u64)>, Parent) {
    let mut state = Parent { timer: 0 };
    let mut effects = Vec::new();
    let mut out: EffectBuf<PAction, u64> = EffectBuf::new();
    for a in &ACTIONS {
        out.clear();
        state = BridgedInto::reduce_into(frag, &state, a.clone(), &mut out);
        while let Some(effect) = out.pop_front() {
            match effect {
                Effect::Run { id, op } => effects.push((id, op)),
                other => panic!("fixture 只产 Run，实为 {other:?}"),
            }
        }
    }
    (effects, state)
}

fn drive_into<B: FragmentInto<State = Parent, Action = PAction, Op = u64>>(
    frag: &B,
) -> (Vec<(EffectId, u64)>, Parent) {
    let mut state = Parent { timer: 0 };
    let mut effects = Vec::new();
    let mut out: EffectBuf<PAction, u64> = EffectBuf::new();
    for a in &ACTIONS {
        out.clear();
        state = FragmentInto::reduce_into(frag, &state, a.clone(), &mut out);
        while let Some(effect) = out.pop_front() {
            match effect {
                Effect::Run { id, op } => effects.push((id, op)),
                other => panic!("fixture 只产 Run，实为 {other:?}"),
            }
        }
    }
    (effects, state)
}

#[test]
fn declared_namespace_traces_identical_to_undeclared() {
    let undeclared_combine = skeleton_infra::combine!(
        RunOnceR,
        Parent.timer,
        wrap: PAction::Timer,
        unwrap: unwrap_timer,
        lift: passthrough_w,
    );
    let declared_combine = skeleton_infra::combine!(
        RunOnceR,
        Parent.timer,
        wrap: PAction::Timer,
        unwrap: unwrap_timer,
        lift: passthrough_w,
        namespaces: [("timer", 0, 999)],
    );
    let undeclared_into = skeleton_infra::combine_into!(
        RunOnceI,
        Parent.timer,
        wrap: PAction::Timer,
        unwrap: unwrap_timer,
        lift: passthrough,
    );
    let declared_into = skeleton_infra::combine_into!(
        RunOnceI,
        Parent.timer,
        wrap: PAction::Timer,
        unwrap: unwrap_timer,
        lift: passthrough,
        namespaces: [("timer", 0, 999)],
    );

    // 解析期望：命中产 Run{id: n+1, op: n}，miss 状态原样计数。
    let baseline = Trace {
        effects: vec![
            (EffectId::new(6), 5),
            (EffectId::new(8), 7),
            (EffectId::new(2001), 2000),
        ],
        final_state: Parent { timer: 2012 },
        route_misses: 2,
    };
    // 四装配彼此全等，且与解析期望全等——任一声明臂分叉运行时行为即在此红。
    let t0 = {
        let (effects, final_state) = drive_bridged(&undeclared_combine);
        Trace {
            effects,
            final_state,
            route_misses: undeclared_combine.route_misses(),
        }
    };
    let t1 = {
        let (effects, final_state) = drive_bridged(&declared_combine);
        Trace {
            effects,
            final_state,
            route_misses: declared_combine.route_misses(),
        }
    };
    let t2 = {
        let (effects, final_state) = drive_into(&undeclared_into);
        Trace {
            effects,
            final_state,
            route_misses: undeclared_into.route_misses(),
        }
    };
    let t3 = {
        let (effects, final_state) = drive_into(&declared_into);
        Trace {
            effects,
            final_state,
            route_misses: declared_into.route_misses(),
        }
    };
    let traces = [t0, t1, t2, t3];
    for (i, t) in traces.iter().enumerate() {
        assert_eq!(
            t, &baseline,
            "装配 {i} 偏离基准轨迹（声明臂不得分叉运行时行为）"
        );
    }
}

// ── ② 嵌套装配 route_misses 实例作用域 ─────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
struct InnerN {
    y: u32,
}

#[derive(Clone, Debug, PartialEq)]
struct Nest {
    total: u32,
    inner: InnerN,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum NAct {
    /// 外层 unwrap=None：外层 miss，内层不被探测。
    OuterOnly,
    /// 外层命中、内层 unwrap=None：内层 miss。
    InnerOther,
    /// 两层都命中：叶片 y 自增。
    InnerY,
}

/// 安静叶片：仅 InnerY 自增（零效果，计数语义验证不需要解释器）——挂在
/// `y` 切片上，切片类型 u32。
struct QuietY;

impl FragmentMut for QuietY {
    type State = u32;
    type Action = NAct;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<NAct, u64>>>(&self, s: &mut u32, a: NAct, _out: &mut S) {
        if a == NAct::InnerY {
            *s += 1;
        }
    }
}

/// `combine_mut` 的 child 按值收编——要在外层装好后继续读内层 `route_misses`，
/// 用 `Arc` 共享内层产物（委托型 FragmentMut 适配器）。
struct Shared<F>(Arc<F>);

impl<F: FragmentMut> FragmentMut for Shared<F> {
    type State = F::State;
    type Action = F::Action;
    type Op = F::Op;

    fn reduce_mut<S: EffectSink<Effect<F::Action, F::Op>>>(
        &self,
        state: &mut F::State,
        action: F::Action,
        out: &mut S,
    ) {
        self.0.reduce_mut(state, action, out);
    }
}

#[test]
fn nested_assembly_counts_misses_per_instance() {
    let inner_arc = Arc::new(combine_mut(
        |s: &mut InnerN| &mut s.y,
        identity,
        |a: &NAct| matches!(a, NAct::InnerY).then_some(*a),
        QuietY,
        std::iter::once,
    ));
    let outer = combine_mut(
        |s: &mut Nest| &mut s.inner,
        identity,
        |a: &NAct| matches!(a, NAct::InnerY | NAct::InnerOther).then_some(*a),
        Shared(Arc::clone(&inner_arc)),
        std::iter::once,
    );

    let s0 = Nest {
        total: 0,
        inner: InnerN { y: 0 },
    };
    let mut out: EffectBuf<NAct, u64> = EffectBuf::new();

    // 外层 unwrap=None：外层 +1，内层不被探测（内层计数恒 0）。
    let s1 = transactional_reduce(&outer, &s0, NAct::OuterOnly, &mut out);
    assert_eq!(s1, s0, "外层 miss 状态原样");
    assert_eq!(out.len(), 0, "miss 零效果");
    assert_eq!(outer.route_misses(), 1, "外层 miss 记外层");
    assert_eq!(inner_arc.route_misses(), 0, "外层 miss 不得误记内层");

    // 外层命中、内层 unwrap=None：内层 +1，外层不变。
    let s2 = transactional_reduce(&outer, &s1, NAct::InnerOther, &mut out);
    assert_eq!(s2, s0, "内层 miss 状态原样");
    assert_eq!(outer.route_misses(), 1, "外层命中不计数");
    assert_eq!(inner_arc.route_misses(), 1, "内层 miss 记内层");

    // 两层都命中：叶片 y 自增，两层计数均不动（计数只在 unwrap=None 路径）。
    let s3 = transactional_reduce(&outer, &s2, NAct::InnerY, &mut out);
    assert_eq!(
        s3,
        Nest {
            total: 0,
            inner: InnerN { y: 1 },
        },
        "命中拍状态迁移"
    );
    assert_eq!(outer.route_misses(), 1, "命中不计外层");
    assert_eq!(inner_arc.route_misses(), 1, "命中不计内层");
}
