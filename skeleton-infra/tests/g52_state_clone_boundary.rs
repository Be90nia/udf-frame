#![cfg(feature = "compose")]
//! G52 状态 clone 边界验收（#328 §1：clone 保证限定在正确层级）。
//!
//! 判别力：根 clone 挪到每层 → root delta > 1 红；miss 触发额外 clone → delta 红；
//! 嵌套误要求 Clone → 非 Clone 状态链编译失败（本文件的类型层证明）；根缺 Clone
//! → compose_mut.rs `transactional_reduce` 文档 compile_fail doctest 钉；
//! BufferedMut 旧 Reducer 自身的 clone 被框架消除 → legacy delta 红。

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use skeleton::{
    ActionSender, Effect, EffectBuf, EffectRuntime, EffectSink, EffectWriter, Reducer, Store as _,
};
use skeleton_infra::compose::TreeRoot;
use skeleton_infra::compose_mut::{BufferedMut, FragmentMut, combine_mut, transactional_reduce};
use skeleton_infra::runtime::SyncStore;

static ROOT_CLONES: AtomicU64 = AtomicU64::new(0);
static CHILD_CLONES: AtomicU64 = AtomicU64::new(0);

fn reset_counters() {
    ROOT_CLONES.store(0, Ordering::Relaxed);
    CHILD_CLONES.store(0, Ordering::Relaxed);
}

/// miss 拍的已提交基准（initial 确定性构造，不经 clone 计数器）。
fn committed_root() -> Root {
    Root {
        total: 0,
        mid: Mid { child: 0 },
    }
}

/// 可观察解释器（fx 接线对照）。
#[derive(Clone)]
struct CountingFx;

impl EffectRuntime<u32, u64> for CountingFx {
    fn run(&mut self, _: Effect<u32, u64>, _: &ActionSender<u32>) {}
}

/// 全局 clone 计数器按测试二进制共享——同文件测试并行跑会互相污染计数，
/// 用静态互斥锁串行化（惯例同 compose_branch_budget::serial）。
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().expect("clone 计数互斥锁中毒")
}

/// 路由闸：动作 0 = 命中，非 0 = miss（mut 路径的 miss 不需要任何 clone）。
fn route_zero(a: &u32) -> Option<u32> {
    (a == &0).then_some(*a)
}

// ── ① 根事务一次 clone；嵌套层/叶片零 clone ─────────────────────────────

#[derive(Debug, PartialEq)]
struct Mid {
    child: u32,
}

/// 根状态：手动 Clone 计数（快照成本可观察）。
#[derive(Debug, PartialEq)]
struct Root {
    total: u32,
    mid: Mid,
}

impl Clone for Root {
    fn clone(&self) -> Self {
        ROOT_CLONES.fetch_add(1, Ordering::Relaxed);
        Root {
            total: self.total,
            mid: Mid {
                child: self.mid.child,
            },
        }
    }
}

/// 纯 mut 叶片：框架层除根快照外零 clone。
struct MutLeaf;

impl FragmentMut for MutLeaf {
    type State = u32;
    type Action = u32;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<u32, u64>>>(&self, s: &mut u32, _a: u32, _out: &mut S) {
        *s += 1; // 命中即 +1（动作值只当路由闸用）
    }
}

struct RootReducer<F> {
    frag: F,
}

impl<F: FragmentMut<State = Root, Action = u32, Op = u64>> Reducer for RootReducer<F> {
    type State = Root;
    type Action = u32;
    type Op = u64;

    fn initial(&self) -> Root {
        Root {
            total: 0,
            mid: Mid { child: 0 },
        }
    }

    fn reduce(&self, s: &Root, a: u32, out: &mut EffectWriter<u32, u64>) -> Root {
        transactional_reduce(&self.frag, s, a, out)
    }
}

#[test]
fn hit_clones_root_exactly_once() {
    let _guard = serial();
    reset_counters();
    // 具名构造：`impl Trait` 返回会遮蔽 auto-trait，SyncStore 根界要用具体类型。
    let leaf = combine_mut(
        |m: &mut Mid| &mut m.child,
        std::convert::identity,
        route_zero,
        MutLeaf,
        std::iter::once,
    );
    let chain = combine_mut(
        |r: &mut Root| &mut r.mid,
        std::convert::identity,
        route_zero,
        leaf,
        std::iter::once,
    );
    let store = SyncStore::new(RootReducer { frag: chain }, CountingFx);
    store.dispatch(0); // 命中拍：MutLeaf 对 child +1
    assert_eq!(
        *store.snapshot(),
        Root {
            total: 0,
            mid: Mid { child: 1 },
        }
    );
    assert_eq!(
        ROOT_CLONES.load(Ordering::Relaxed),
        1,
        "整拍框架层只有根快照这一次 clone（嵌套层/叶片零 clone）"
    );
    assert_eq!(CHILD_CLONES.load(Ordering::Relaxed), 0);
    store.close();
}

#[test]
fn miss_costs_only_the_root_snapshot() {
    let _guard = serial();
    reset_counters();
    // 直接 reduce_mut 驱动（不经根事务）：miss 完全零 clone（动作 5 被 route_zero 拒）。
    let leaf = combine_mut(
        |m: &mut Mid| &mut m.child,
        std::convert::identity,
        route_zero,
        MutLeaf,
        std::iter::once,
    );
    let chain = combine_mut(
        |r: &mut Root| &mut r.mid,
        std::convert::identity,
        route_zero,
        leaf,
        std::iter::once,
    );
    let mut top = Root {
        total: 7,
        mid: Mid { child: 0 },
    };
    let mut out: EffectBuf<u32, u64> = EffectBuf::new();
    chain.reduce_mut(&mut top, 5, &mut out);
    assert_eq!(
        top,
        Root {
            total: 7,
            mid: Mid { child: 0 },
        },
        "miss 不动工作副本"
    );
    assert_eq!(ROOT_CLONES.load(Ordering::Relaxed), 0, "miss 零 clone");
    assert_eq!(chain.route_misses(), 1);

    // 命中不计（#328：miss 计一次、hit 不计）；随后再来一次 miss ⇒ 同实例累积。
    chain.reduce_mut(&mut top, 0, &mut out);
    assert_eq!(chain.route_misses(), 1, "hit 不计");
    assert_eq!(top.mid.child, 1, "命中拍叶子 +1");
    chain.reduce_mut(&mut top, 7, &mut out);
    assert_eq!(chain.route_misses(), 2, "同实例累积");

    // 经 transactional_reduce：根快照恰一次（快照先于路由），无进一步 clone——
    // 旧路径 miss 在 Fragment::reduce 里还要 state.clone()，本路径 miss 省的就是那份。
    let leaf = combine_mut(
        |m: &mut Mid| &mut m.child,
        std::convert::identity,
        route_zero,
        MutLeaf,
        std::iter::once,
    );
    let chain = combine_mut(
        |r: &mut Root| &mut r.mid,
        std::convert::identity,
        route_zero,
        leaf,
        std::iter::once,
    );
    let store = SyncStore::new(RootReducer { frag: chain }, CountingFx);
    let initial = committed_root();
    store.dispatch(5);
    assert_eq!(*store.snapshot(), initial, "miss 状态不发布变化");
    assert_eq!(
        ROOT_CLONES.load(Ordering::Relaxed),
        1,
        "miss 拍只剩根边界那一次事务快照"
    );
    store.close();
}

// ── ② BufferedMut 旧 Reducer 自身 clone 单独计入 ─────────────────────────

/// 旧契约子件状态：Clone 计数。
#[derive(Debug, PartialEq)]
struct LegacyState(u32);

impl Clone for LegacyState {
    fn clone(&self) -> Self {
        CHILD_CLONES.fetch_add(1, Ordering::Relaxed);
        LegacyState(self.0)
    }
}

/// 旧契约子件：reduce 内自行产新状态（旧 `&CS -> CS` 契约的那份 clone）。
struct LegacyChild;

impl Reducer for LegacyChild {
    type State = LegacyState;
    type Action = u32;
    type Op = u64;

    fn initial(&self) -> LegacyState {
        LegacyState(0)
    }

    fn reduce(&self, s: &LegacyState, _a: u32, _out: &mut EffectWriter<u32, u64>) -> LegacyState {
        let mut next = s.clone(); // 旧契约自己的 clone（框架不消除）
        next.0 += 1;
        next
    }
}

#[derive(Debug, PartialEq)]
struct Root2 {
    total: u32,
    child: LegacyState,
}

impl Clone for Root2 {
    fn clone(&self) -> Self {
        ROOT_CLONES.fetch_add(1, Ordering::Relaxed);
        Root2 {
            total: self.total,
            child: self.child.clone(), // 根快照传递性经过 child 状态
        }
    }
}

#[test]
fn buffered_mut_legacy_clone_is_counted_separately() {
    let _guard = serial();
    reset_counters();
    let frag = combine_mut(
        |r: &mut Root2| &mut r.child,
        std::convert::identity,
        route_zero,
        TreeRoot::new(BufferedMut::new(LegacyChild)),
        std::iter::once,
    );
    let mut out: EffectBuf<u32, u64> = EffectBuf::new();
    let next = transactional_reduce(
        &frag,
        &Root2 {
            total: 1,
            child: LegacyState(0),
        },
        0,
        &mut out,
    );

    assert_eq!(
        next,
        Root2 {
            total: 1,
            child: LegacyState(1)
        }
    );
    assert_eq!(ROOT_CLONES.load(Ordering::Relaxed), 1, "根快照恰一次");
    assert_eq!(
        CHILD_CLONES.load(Ordering::Relaxed),
        2,
        "child 计数 = 根快照传递 1 次 + 旧 Reducer 自产新状态 1 次（框架不消除旧契约 clone）"
    );
}

// ── ③ 嵌套层契约不要求 Clone（类型层证明） ──────────────────────────────

/// 故意不实现 Clone 的嵌套状态——FragmentMut/CombineMut 契约不带 Clone 界
/// （Debug/PartialEq 与 Clone 正交，保留它们不影响「非 Clone」证明）。
#[derive(Debug, PartialEq)]
struct NoClone(u32);

struct NoCloneLeaf;

impl FragmentMut for NoCloneLeaf {
    type State = NoClone;
    type Action = u32;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<u32, u64>>>(&self, s: &mut NoClone, a: u32, _out: &mut S) {
        s.0 += a;
    }
}

#[derive(Debug, PartialEq)]
struct NoCloneMid {
    inner: NoClone,
}

#[derive(Debug, PartialEq)]
struct NoCloneTop {
    mid: NoCloneMid,
}

#[test]
fn nested_fragment_mut_states_need_no_clone() {
    let leaf = combine_mut(
        |m: &mut NoCloneMid| &mut m.inner,
        std::convert::identity,
        |a: &u32| Some(*a),
        NoCloneLeaf,
        std::iter::once,
    );
    let chain = combine_mut(
        |t: &mut NoCloneTop| &mut t.mid,
        std::convert::identity,
        |a: &u32| Some(*a),
        leaf,
        std::iter::once,
    );

    // 直接 reduce_mut 驱动：根 Clone 只在 transactional_reduce 边界要求，
    // 嵌套层（FragmentMut 契约）不带 Clone 界——本函数能编译即类型层证明。
    let mut top = NoCloneTop {
        mid: NoCloneMid { inner: NoClone(0) },
    };
    let mut out: EffectBuf<u32, u64> = EffectBuf::new();
    chain.reduce_mut(&mut top, 5, &mut out);
    assert_eq!(top.mid.inner.0, 5);
    chain.reduce_mut(&mut top, 2, &mut out);
    assert_eq!(top.mid.inner.0, 7);
}
