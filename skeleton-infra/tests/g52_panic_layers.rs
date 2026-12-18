#![cfg(feature = "compose")]
//! G52 panic 注入层位矩阵（#328 §4：每个会 unwind 的用户回调边界至少一条测试）。
//!
//! 深层 `BufferedMut` 叶片 panic 已由 `tests/compose_mut.rs`
//! `nested_chain_deep_panic_discards_whole_transition` 钉住；本文件补
//! 根 unwrap / 根 get_mut / 中间子 FragmentMut / wrap / lift 五个边界。
//! 每条判定五项：panic 上浮、载荷含层位标签（store 经 `resume_unwind` 原样
//! 重抛原始载荷）、已提交状态不动、效果零执行、store panic 收据。
//!
//! 链在用例内具名构造（let 绑定直接接宏产物）：`impl Trait` 返回类型会遮蔽
//! auto-trait，SyncStore 根界要用具体类型的 Send/Sync。

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use skeleton::{
    ActionSender, Effect, EffectId, EffectRuntime, EffectSink, EffectWriter, Reducer, Store as _,
};
use skeleton_infra::compose_mut::{FragmentMut, combine_mut, transactional_reduce};
use skeleton_infra::runtime::SyncStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Boom,
    Ok,
}

#[derive(Clone, Debug, PartialEq)]
struct Mid {
    x: u32,
    y: u32,
}

#[derive(Clone, Debug, PartialEq)]
struct Top {
    total: u32,
    mid: Mid,
}

fn run_effect(i: u64) -> Effect<Act, u64> {
    Effect::Run {
        id: EffectId::new(i + 1),
        op: i,
    }
}
#[derive(Clone)]
struct CountingFx(Arc<AtomicU64>);

impl EffectRuntime<Act, u64> for CountingFx {
    fn run(&mut self, _: Effect<Act, u64>, _: &ActionSender<Act>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// 安静叶片：Hit/Ok 各 +1，Hit 产一条 Run；Boom 无操作（panic 由上层注入）。
struct QuietLeaf;

impl FragmentMut for QuietLeaf {
    type State = u32;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<Act, u64>>>(&self, s: &mut u32, a: Act, _out: &mut S) {
        match a {
            Act::Ok => *s += 1,
            Act::Boom => {}
        }
    }
}

struct RootWrap<F> {
    frag: F,
}

impl<F> Reducer for RootWrap<F>
where
    F: FragmentMut<State = Top, Action = Act, Op = u64>,
{
    type State = Top;
    type Action = Act;
    type Op = u64;

    fn initial(&self) -> Top {
        Top {
            total: 3,
            mid: Mid { x: 1, y: 2 },
        }
    }

    fn reduce(&self, s: &Top, a: Act, out: &mut EffectWriter<Act, u64>) -> Top {
        transactional_reduce(&self.frag, s, a, out)
    }
}

/// 正常 Ok 拍提交后的基准（initial + 叶片 +1）。
fn committed_after_ok() -> Top {
    Top {
        total: 3,
        mid: Mid { x: 1, y: 3 },
    }
}

fn store_with<F>(frag: F) -> (SyncStore<Top, Act, u64>, Arc<AtomicU64>)
where
    F: FragmentMut<State = Top, Action = Act, Op = u64> + Send + Sync + 'static,
{
    let runs = Arc::new(AtomicU64::new(0));
    (
        SyncStore::new(RootWrap { frag }, CountingFx(Arc::clone(&runs))),
        runs,
    )
}

fn payload_text(payload: Box<dyn Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = payload.downcast_ref::<&'static str>() {
        (*s).to_string()
    } else {
        "<非文本载荷>".to_string()
    }
}

/// 通用判定：dispatch(Boom) panic 上浮 + 载荷层位标签 + 状态不动 + 效果零执行
/// + panic 收据精确。`expected` = Ok 对照拍提交后的基准。
fn assert_boom_boundary(
    store: &SyncStore<Top, Act, u64>,
    runs: &Arc<AtomicU64>,
    expected: &Top,
    tag: &str,
) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store.dispatch(Act::Boom);
    }));
    let payload = result
        .err()
        .unwrap_or_else(|| panic!("{tag}: dispatch 须 panic 上浮"));
    let text = payload_text(payload);
    assert!(text.contains(tag), "{tag}: 载荷须含层位标签，实际: {text}");
    assert_eq!(*store.snapshot(), *expected, "{tag}: 已提交状态不动");
    assert_eq!(runs.load(Ordering::Relaxed), 0, "{tag}: 本拍效果零执行");
    assert_eq!(store.reducer_panic_count(), 1, "{tag}: panic 收据精确");
}

// ── 层位 1：根层 unwrap 闭包 panic ───────────────────────────────────────

#[test]
fn root_unwrap_panic_is_fail_visible() {
    let leaf = combine_mut(
        |m: &mut Mid| &mut m.y,
        std::convert::identity,
        |a: &Act| matches!(a, Act::Ok).then_some(*a),
        QuietLeaf,
        std::iter::once,
    );
    let chain = combine_mut(
        |t: &mut Top| &mut t.mid,
        std::convert::identity,
        |a: &Act| match a {
            Act::Boom => panic!("layer=unwrap: 测试注入"),
            other => matches!(other, Act::Ok).then_some(*other),
        },
        leaf,
        std::iter::once,
    );
    let (store, runs) = store_with(chain);

    store.dispatch(Act::Ok);
    let expected = committed_after_ok();
    assert_eq!(*store.snapshot(), expected, "先立对照绿：正常拍可提交");
    assert_boom_boundary(&store, &runs, &expected, "layer=unwrap");
    store.close();
}

// ── 层位 2：根层 get_mut 闭包 panic（借出切片边界） ───────────────────────

#[test]
fn root_get_mut_panic_is_fail_visible() {
    let calls = Arc::new(AtomicU64::new(0));
    let gate = Arc::clone(&calls);
    let leaf = combine_mut(
        |m: &mut Mid| &mut m.y,
        std::convert::identity,
        |a: &Act| matches!(a, Act::Ok | Act::Boom).then_some(*a),
        QuietLeaf,
        std::iter::once,
    );
    let chain = combine_mut(
        move |t: &mut Top| {
            // 第 1 次调用（Ok 拍）放行，第 2 次（Boom 拍）在借出切片前爆炸。
            if gate.fetch_add(1, Ordering::Relaxed) == 1 {
                panic!("layer=get_mut: 测试注入");
            }
            &mut t.mid
        },
        std::convert::identity,
        |a: &Act| matches!(a, Act::Ok | Act::Boom).then_some(*a),
        leaf,
        std::iter::once,
    );
    let (store, runs) = store_with(chain);

    store.dispatch(Act::Ok);
    let expected = committed_after_ok();
    assert_eq!(*store.snapshot(), expected);
    assert_boom_boundary(&store, &runs, &expected, "layer=get_mut");
    store.close();
}

// ── 层位 3：中间子 FragmentMut panic（改完切片再爆） ──────────────────────

/// 中间层 child 是普通 FragmentMut（非 BufferedMut 叶）：改完 x 再爆。
struct MidBoom;

impl FragmentMut for MidBoom {
    type State = Mid;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<Act, u64>>>(&self, s: &mut Mid, a: Act, _out: &mut S) {
        match a {
            Act::Boom => {
                s.x = 999;
                panic!("layer=mid-fragment: 测试注入");
            }
            Act::Ok => s.x += 1,
        }
    }
}

#[test]
fn intermediate_fragment_mut_panic_is_fail_visible() {
    let chain = combine_mut(
        |t: &mut Top| &mut t.mid,
        std::convert::identity,
        |a: &Act| matches!(a, Act::Ok | Act::Boom).then_some(*a),
        MidBoom,
        std::iter::once,
    );
    let (store, runs) = store_with(chain);

    store.dispatch(Act::Ok);
    let expected = Top {
        total: 3,
        mid: Mid { x: 2, y: 2 },
    };
    assert_eq!(*store.snapshot(), expected);
    assert_boom_boundary(&store, &runs, &expected, "layer=mid-fragment");
    store.close();
}

// ── 层位 4：wrap 闭包 panic（Emit 映射点，子件本身不炸） ──────────────────

/// Emit 型叶片：Boom 拍 push `Emit(Act::Boom)`——wrap 在映射点爆炸。
struct EmitLeaf;

impl FragmentMut for EmitLeaf {
    type State = u32;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<Act, u64>>>(&self, s: &mut u32, a: Act, out: &mut S) {
        match a {
            Act::Boom => out.push(Effect::Emit(Act::Boom)),
            Act::Ok => *s += 1,
        }
    }
}

#[test]
fn wrap_panic_is_fail_visible() {
    let leaf = combine_mut(
        |m: &mut Mid| &mut m.y,
        |a: Act| match a {
            Act::Boom => panic!("layer=wrap: 测试注入"),
            other => other,
        },
        |a: &Act| matches!(a, Act::Ok | Act::Boom).then_some(*a),
        EmitLeaf,
        std::iter::once,
    );
    let chain = combine_mut(
        |t: &mut Top| &mut t.mid,
        std::convert::identity,
        |a: &Act| matches!(a, Act::Ok | Act::Boom).then_some(*a),
        leaf,
        std::iter::once,
    );
    let (store, runs) = store_with(chain);

    store.dispatch(Act::Ok);
    let expected = committed_after_ok();
    assert_eq!(*store.snapshot(), expected);
    assert_boom_boundary(&store, &runs, &expected, "layer=wrap");
    store.close();
}

// ── 层位 5：lift 闭包 panic（Run/Cancel 映射点，子件本身不炸） ────────────

/// Run 型叶片：Boom 拍 push `Run{op:42}`——lift 在映射点爆炸。
struct RunLeaf;

impl FragmentMut for RunLeaf {
    type State = u32;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<Act, u64>>>(&self, s: &mut u32, a: Act, out: &mut S) {
        match a {
            Act::Boom => out.push(run_effect(42)),
            Act::Ok => *s += 1,
        }
    }
}

#[test]
fn lift_panic_is_fail_visible() {
    let leaf = combine_mut(
        |m: &mut Mid| &mut m.y,
        std::convert::identity,
        |a: &Act| matches!(a, Act::Ok | Act::Boom).then_some(*a),
        RunLeaf,
        |e: Effect<Act, u64>| match e {
            Effect::Run { op: 42, .. } => panic!("layer=lift: 测试注入"),
            other => std::iter::once(other),
        },
    );
    let chain = combine_mut(
        |t: &mut Top| &mut t.mid,
        std::convert::identity,
        |a: &Act| matches!(a, Act::Ok | Act::Boom).then_some(*a),
        leaf,
        std::iter::once,
    );
    let (store, runs) = store_with(chain);

    store.dispatch(Act::Ok);
    let expected = committed_after_ok();
    assert_eq!(*store.snapshot(), expected);
    assert_boom_boundary(&store, &runs, &expected, "layer=lift");
    store.close();
}
