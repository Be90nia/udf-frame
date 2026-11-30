#![cfg(feature = "compose")]
//! 原地 reduce 语义门（ADR 0012 四项证明）：
//! ① 工作副本隔离（兄弟切片/父字段不可被越权改写，miss 不触达子件）
//! ② panic / 预算溢出 ⇒ 无部分提交
//! ③ 快照读者看不到中间态
//! ④ 旧 `combine`/`combine_into` 路径不受影响（等义钉见 `compose_matrix_equivalence`）

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use skeleton::{
    ActionSender, Effect, EffectBuf, EffectId, EffectRuntime, EffectSink, Reducer, Store as _,
};
use skeleton_infra::compose_mut::{BufferedMut, FragmentMut, combine_mut, transactional_reduce};
use skeleton_infra::runtime::SyncStore;

/// 全部用例共用的动作词表（`Run` 载荷即效果序号）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    A(u64),
    B(u64),
    Boom,
    Ok,
    Flood,
}

/// 夹具效果一律丢弃的运行时（`NoFx` 只接 `Op = Infallible`；这里 `Op = u64`）。
struct NoopFx;

impl EffectRuntime<Act, u64> for NoopFx {
    fn run(&mut self, _: Effect<Act, u64>, _: &ActionSender<Act>) {}
}

fn run_effect<A>(i: u64) -> Effect<A, u64> {
    Effect::Run {
        id: EffectId::new(i + 1),
        op: i,
    }
}

// ── ① 工作副本隔离 ──

/// 父状态：`total` 是父自有字段，`a`/`b` 是两条兄弟分片。
#[derive(Clone, Debug, PartialEq)]
struct Pair {
    total: u32,
    a: u32,
    b: u32,
}

/// A 分片：把动作数加进自己的切片，产一条 `Run`。
struct AddA;

impl Reducer for AddA {
    type State = u32;
    type Action = Act;
    type Op = u64;

    fn initial(&self) -> u32 {
        0
    }

    fn reduce(&self, s: &u32, a: Act, out: &mut EffectBuf<Act, u64>) -> u32 {
        let Act::A(n) = a else {
            panic!("A 分片收到非 A 动作: {a:?}");
        };
        out.push(run_effect(n));
        s + u32::try_from(n).expect("测试动作数 < u32::MAX")
    }
}

/// B 分片：把动作数加进自己的切片（与 A 镜像，用于「B 命中只改 b」）。
struct AddB;

impl Reducer for AddB {
    type State = u32;
    type Action = Act;
    type Op = u64;

    fn initial(&self) -> u32 {
        0
    }

    fn reduce(&self, s: &u32, a: Act, out: &mut EffectBuf<Act, u64>) -> u32 {
        let Act::B(n) = a else {
            panic!("B 分片收到非 B 动作: {a:?}");
        };
        out.push(run_effect(n));
        s + u32::try_from(n).expect("测试动作数 < u32::MAX")
    }
}

/// B 分片：**永不该被调用**（越权即红）。
struct NeverCalled;

impl Reducer for NeverCalled {
    type State = u32;
    type Action = Act;
    type Op = u64;

    fn initial(&self) -> u32 {
        0
    }

    fn reduce(&self, _: &u32, a: Act, _: &mut EffectBuf<Act, u64>) -> u32 {
        panic!("兄弟分片被错误调用: {a:?}");
    }
}

fn frag_a() -> impl FragmentMut<State = Pair, Action = Act, Op = u64> {
    combine_mut(
        |s: &mut Pair| &mut s.a,
        std::convert::identity,
        |a: &Act| matches!(a, Act::A(_)).then_some(*a),
        BufferedMut::new(AddA),
        std::iter::once,
    )
}

#[test]
fn working_copy_isolates_siblings_and_parent_fields() {
    let state = Pair {
        total: 7,
        a: 0,
        b: 0,
    };
    let frag = frag_a();
    let mut out: EffectBuf<Act, u64> = EffectBuf::new();

    // 只读已提交状态不可变：A 命中只改 `a`，父字段与兄弟切片原样。
    let next = transactional_reduce(&frag, &state, Act::A(5), &mut out);
    assert_eq!(
        next,
        Pair {
            total: 7,
            a: 5,
            b: 0
        },
        "A 命中：只允许改 a，兄弟 b 与父字段 total 不得变"
    );
    assert_eq!(state.a, 0, "已提交状态不得被原地改写");
    let effects: Vec<(EffectId, u64)> = {
        let mut v = Vec::new();
        while let Some(Effect::Run { id, op }) = out.pop_front() {
            v.push((id, op));
        }
        v
    };
    assert_eq!(
        effects,
        vec![(EffectId::new(6), 5)],
        "A 的效果只产一次（id = n+1）"
    );

    // 父自有字段在原地路径上直接改工作副本（无需 set 闭包）：
    let mut working = state.clone();
    frag.reduce_mut(&mut working, Act::A(2), &mut out);
    working.total += 1;
    out.clear();
    assert_eq!(
        working,
        Pair {
            total: 8,
            a: 2,
            b: 0
        },
        "父字段由父层直接原地改，子件看不到也写不到它"
    );

    // B 分片收到 A 动作 = miss：不触达子件（NeverCalled 不 panic）、状态原样。
    let frag_b = combine_mut(
        |s: &mut Pair| &mut s.b,
        std::convert::identity,
        |a: &Act| matches!(a, Act::B(_)).then_some(*a),
        BufferedMut::new(NeverCalled),
        std::iter::once,
    );
    let mut out_b: EffectBuf<Act, u64> = EffectBuf::new();
    let missed = transactional_reduce(&frag_b, &state, Act::A(9), &mut out_b);
    assert_eq!(missed, state, "miss 不动工作副本");
    assert_eq!(out_b.len(), 0, "miss 零效果");
    assert_eq!(frag_b.route_misses(), 1, "miss 须留痕（非静默吞掉）");

    // B 命中只改 b（对称面）。
    let frag_b_hit = combine_mut(
        |s: &mut Pair| &mut s.b,
        std::convert::identity,
        |a: &Act| matches!(a, Act::B(_)).then_some(*a),
        BufferedMut::new(AddB),
        std::iter::once,
    );
    let hit = transactional_reduce(&frag_b_hit, &state, Act::B(3), &mut out_b);
    assert_eq!(
        hit,
        Pair {
            total: 7,
            a: 0,
            b: 3
        },
        "B 命中：只允许改 b，父字段与兄弟 a 不得变"
    );
}

// ── ② 无部分提交：panic ──

/// 先改工作副本再 panic 的 fragment（模拟 reducer 中途失败）。
struct BoomFrag;

impl FragmentMut for BoomFrag {
    type State = u64;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S>(&self, state: &mut u64, action: Act, _out: &mut S)
    where
        S: EffectSink<Effect<Act, u64>>,
    {
        match action {
            Act::Boom => {
                *state = 999;
                panic!("测试注入：reduce_mut 中途爆炸");
            }
            Act::Ok => *state = 1,
            _ => {}
        }
    }
}

struct BoomRoot;

impl Reducer for BoomRoot {
    type State = u64;
    type Action = Act;
    type Op = u64;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, a: Act, out: &mut EffectBuf<Act, u64>) -> u64 {
        transactional_reduce(&BoomFrag, s, a, out)
    }
}

#[test]
fn panic_leaves_committed_state_intact_and_store_alive() {
    let store = SyncStore::new(BoomRoot, NoopFx);
    assert_eq!(*store.snapshot(), 0);

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store.dispatch(Act::Boom);
    }))
    .is_err();
    assert!(panicked, "reducer panic 须在 dispatch 调用点上浮");
    assert_eq!(
        *store.snapshot(),
        0,
        "panic 后工作副本 999 不得被发布（已提交状态不动）"
    );
    assert_eq!(store.reducer_panic_count(), 1);

    // panic 后 store 仍可用（无锁毒化、无残留工作副本）。
    store.dispatch(Act::Ok);
    assert_eq!(*store.snapshot(), 1);
    store.close();
}

// ── ② 无部分提交：预算溢出 ──

/// 每拍产 8 条 `Run` 的 fragment（预算 3 时必然溢出）。
struct FloodFrag;

impl FragmentMut for FloodFrag {
    type State = u64;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S>(&self, state: &mut u64, action: Act, out: &mut S)
    where
        S: EffectSink<Effect<Act, u64>>,
    {
        if action == Act::Flood {
            *state += 1;
            for i in 0..8 {
                out.push(run_effect(i));
            }
        }
    }
}

struct FloodRoot;

impl Reducer for FloodRoot {
    type State = u64;
    type Action = Act;
    type Op = u64;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, a: Act, out: &mut EffectBuf<Act, u64>) -> u64 {
        transactional_reduce(&FloodFrag, s, a, out)
    }
}

#[test]
fn budget_overflow_rejects_whole_transition() {
    let store = SyncStore::new(FloodRoot, NoopFx);
    store.set_segment_effect_budget(3);

    store.dispatch(Act::Flood);
    assert_eq!(
        *store.snapshot(),
        0,
        "溢出：工作副本已 +1 但整段拒绝，状态不得发布"
    );
    assert_eq!(store.segment_effect_overflow_count(), 1);

    // 放宽预算后同一动作可提交（证明确实是预算闸，不是动作本身失败）。
    store.set_segment_effect_budget(0);
    store.dispatch(Act::Flood);
    assert_eq!(*store.snapshot(), 1);
    store.close();
}

// ── ③ 快照读者看不到中间态 ──

/// 不变量 `n == mirror`：两次写入之间是可被外人观察的中间态窗口。
#[derive(Clone, Debug, PartialEq, Eq)]
struct Tick {
    n: u64,
    mirror: u64,
}

struct TickFrag;

impl FragmentMut for TickFrag {
    type State = Tick;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S>(&self, state: &mut Tick, _action: Act, _out: &mut S)
    where
        S: EffectSink<Effect<Act, u64>>,
    {
        state.n += 1;
        // 拉宽中间态窗口：n 已改、mirror 未改。
        for _ in 0..64 {
            std::hint::black_box(&state.n);
        }
        state.mirror = state.n;
    }
}

struct TickRoot;

impl Reducer for TickRoot {
    type State = Tick;
    type Action = Act;
    type Op = u64;

    fn initial(&self) -> Tick {
        Tick { n: 0, mirror: 0 }
    }

    fn reduce(&self, s: &Tick, a: Act, out: &mut EffectBuf<Act, u64>) -> Tick {
        transactional_reduce(&TickFrag, s, a, out)
    }
}

#[test]
fn snapshot_readers_never_see_intermediate_state() {
    const N: u64 = 2000;
    let store = Arc::new(SyncStore::new(TickRoot, NoopFx));
    let done = Arc::new(AtomicBool::new(false));

    let reader = {
        let store = Arc::clone(&store);
        let done = Arc::clone(&done);
        std::thread::spawn(move || {
            let mut distinct = 0u64;
            let mut seen = u64::MAX;
            while !done.load(Ordering::Relaxed) {
                let snap = store.snapshot();
                assert_eq!(
                    snap.n, snap.mirror,
                    "观察到中间态：n={} mirror={}",
                    snap.n, snap.mirror
                );
                if snap.n != seen {
                    seen = snap.n;
                    distinct += 1;
                }
                std::hint::spin_loop();
            }
            let snap = store.snapshot();
            assert_eq!(snap.n, snap.mirror, "终点读到的也必须是不变量成立的快照");
            distinct
        })
    };

    for _ in 0..N {
        store.dispatch(Act::Ok);
    }
    done.store(true, Ordering::Relaxed);
    let distinct = reader.join().expect("读者线程 join 失败");

    assert_eq!(store.snapshot().n, N, "全部转换都应提交");
    assert!(
        distinct >= 2,
        "读者必须真的观察到推进（distinct={distinct}），否则不变量断言可能平凡为真"
    );
    store.close();
}
