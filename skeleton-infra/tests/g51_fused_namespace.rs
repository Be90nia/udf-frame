#![cfg(feature = "compose")]
//! `combine_into!` 命名空间声明臂验收（#327 P1：fused 路径补齐 #163 同构编译期校验）。
//!
//! 判别力：本文件全部经 `skeleton_infra::combine_into!` 宏装配——tests crate 即
//! 外部 crate 形态（`$crate` 展开面与 consumer-sim 同构）：validator 恒 `Ok`、
//! 新臂漏转发 const 断言、`$crate::compose` 路径不可达，任一发生即编译失败；
//! overlap/inverted 的编译期拒绝由 `compose.rs` 宏文档的 `compile_fail` doctest
//! 钉。运行面证明声明区间内的 Run 确实穿过 fused 路径、Run/Cancel 共用区间。
//!
//! 分片在用例内具名构造（let 绑定直接接宏产物）：`impl Trait` 返回类型会遮蔽
//! auto-trait，SyncStore 根界要用具体类型的 Send/Sync。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use skeleton::{
    ActionSender, Effect, EffectId, EffectRuntime, EffectSink, EffectWriter, Fragment,
    FragmentInto, Reducer, Store as _,
};
use skeleton_infra::runtime::SyncStore;

#[derive(Clone, Debug, PartialEq)]
struct Parent {
    timer: u32,
    http: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum PAction {
    Timer(u32),
    Http(u32),
}

/// 子件：命中即产一条 `Run{id: n+1, op: n}`（id 由动作数决定），状态自增。
struct RunOnce;

impl FragmentInto for RunOnce {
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

/// 子件：产 `Run{id}` + `Cancel{id}` 同 id 各一条（Run/Cancel 共用一个声明区间）。
struct RunAndCancel;

impl FragmentInto for RunAndCancel {
    type State = u32;
    type Action = u32;
    type Op = u64;

    fn reduce_into<S: EffectSink<Effect<u32, u64>>>(&self, s: &u32, a: u32, out: &mut S) -> u32 {
        let id = EffectId::new(u64::from(a) + 1);
        out.push(Effect::Run {
            id,
            op: u64::from(a),
        });
        out.push(Effect::Cancel { id });
        s + a
    }
}

/// lift：子 `Run`/`Cancel` 原样重建为父效果（Run/Cancel 不携带 action，
/// 两层词表同形；Emit 到不了 lift——MapSink 先经 wrap 上浮）。
fn passthrough(e: Effect<u32, u64>) -> Vec<Effect<PAction, u64>> {
    match e {
        Effect::Run { id, op } => vec![Effect::Run { id, op }],
        Effect::Cancel { id } => vec![Effect::Cancel { id }],
        _ => Vec::new(),
    }
}

#[derive(Clone)]
struct CountingFx(Arc<AtomicU64>);

impl EffectRuntime<PAction, u64> for CountingFx {
    fn run(&mut self, _: Effect<PAction, u64>, _: &ActionSender<PAction>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// 根 Feature：逐条委托分片（产物只实现 Fragment——根由本层承担）。
struct DualRoot<T, H> {
    timer: T,
    http: H,
}

impl<T, H> Reducer for DualRoot<T, H>
where
    T: Fragment<State = Parent, Action = PAction, Op = u64>,
    H: Fragment<State = Parent, Action = PAction, Op = u64>,
{
    type State = Parent;
    type Action = PAction;
    type Op = u64;

    fn initial(&self) -> Parent {
        Parent { timer: 0, http: 0 }
    }

    fn reduce(&self, s: &Parent, a: PAction, out: &mut EffectWriter<PAction, u64>) -> Parent {
        let s1 = self.timer.reduce(s, a.clone(), out);
        self.http.reduce(&s1, a, out)
    }
}

#[test]
fn declared_disjoint_ranges_assemble_and_run() {
    // 新臂 1：变体短形态 + lift + namespaces。
    let timer = skeleton_infra::combine_into!(
        RunOnce,
        Parent.timer,
        PAction::Timer,
        lift: passthrough,
        namespaces: [("timer", 0, 999), ("http", 1000, 1999)],
    );
    // 新臂 2：显式形态 + lift + namespaces。
    let http = skeleton_infra::combine_into!(
        RunOnce,
        Parent.http,
        wrap: PAction::Http,
        unwrap: |p: &PAction| match p {
            PAction::Http(c) => Some(*c),
            _ => None,
        },
        lift: passthrough,
        namespaces: [("timer", 0, 999), ("http", 1000, 1999)],
    );

    let runs = Arc::new(AtomicU64::new(0));
    let store = SyncStore::new(DualRoot { timer, http }, CountingFx(Arc::clone(&runs)));
    store.dispatch(PAction::Timer(3)); // Run{id:4} 落在 timer 声明区间
    store.dispatch(PAction::Http(1002)); // Run{id:1003} 落在 http 声明区间
    assert_eq!(
        runs.load(Ordering::Relaxed),
        2,
        "两个声明子件的效果都穿过 fused 路径"
    );
    assert_eq!(
        *store.snapshot(),
        Parent {
            timer: 3,
            http: 1002
        }
    );
    store.close();
}

#[test]
fn adjacent_inclusive_bounds_are_not_an_overlap() {
    // 单点区间相邻（5..=5 与 6..=6）：含端点相邻不冲突（#163 判定语义在 fused 臂同构）。
    let lo = skeleton_infra::combine_into!(
        RunOnce,
        Parent.timer,
        PAction::Timer,
        lift: passthrough,
        namespaces: [("lo", 5, 5), ("hi", 6, 6)],
    );
    let hi = skeleton_infra::combine_into!(
        RunOnce,
        Parent.http,
        wrap: PAction::Http,
        unwrap: |p: &PAction| match p {
            PAction::Http(c) => Some(*c),
            _ => None,
        },
        lift: passthrough,
        namespaces: [("lo", 5, 5), ("hi", 6, 6)],
    );

    let runs = Arc::new(AtomicU64::new(0));
    let store = SyncStore::new(
        DualRoot {
            timer: lo,
            http: hi,
        },
        CountingFx(Arc::clone(&runs)),
    );
    store.dispatch(PAction::Timer(4)); // id 5（含端）
    store.dispatch(PAction::Http(5)); // id 6（含端）
    assert_eq!(runs.load(Ordering::Relaxed), 2);
    store.close();
}

#[test]
fn run_and_cancel_share_one_declared_namespace() {
    struct SoloRoot<F> {
        frag: F,
    }

    impl<F: Fragment<State = Parent, Action = PAction, Op = u64>> Reducer for SoloRoot<F> {
        type State = Parent;
        type Action = PAction;
        type Op = u64;

        fn initial(&self) -> Parent {
            Parent { timer: 0, http: 0 }
        }

        fn reduce(&self, s: &Parent, a: PAction, out: &mut EffectWriter<PAction, u64>) -> Parent {
            self.frag.reduce(s, a, out)
        }
    }

    let frag = skeleton_infra::combine_into!(
        RunAndCancel,
        Parent.timer,
        PAction::Timer,
        lift: passthrough,
        namespaces: [("child", 0, 999)],
    );

    let runs = Arc::new(AtomicU64::new(0));
    let store = SyncStore::new(SoloRoot { frag }, CountingFx(Arc::clone(&runs)));
    store.dispatch(PAction::Timer(7)); // Run{id:8} + Cancel{id:8} 同一区间
    assert_eq!(
        runs.load(Ordering::Relaxed),
        2,
        "Run 与 Cancel 都穿过同一声明区间（共用 id 空间）"
    );
    assert_eq!(store.snapshot().timer, 7);
    store.close();
}

#[test]
fn undeclared_forms_still_compile_unchanged() {
    // 旧写法一字不动：短形态 + lift / 显式形态 + lift，不写 namespaces:。
    let short_form = skeleton_infra::combine_into!(
        RunOnce,
        Parent.timer,
        PAction::Timer,
        lift: passthrough,
    );
    let explicit_form = skeleton_infra::combine_into!(
        RunOnce,
        Parent.http,
        wrap: PAction::Http,
        unwrap: |p: &PAction| match p {
            PAction::Http(c) => Some(*c),
            _ => None,
        },
        lift: passthrough,
    );

    let runs = Arc::new(AtomicU64::new(0));
    let store = SyncStore::new(
        DualRoot {
            timer: short_form,
            http: explicit_form,
        },
        CountingFx(Arc::clone(&runs)),
    );
    store.dispatch(PAction::Timer(1));
    store.dispatch(PAction::Http(1));
    assert_eq!(runs.load(Ordering::Relaxed), 2);
    store.close();
}
