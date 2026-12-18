#![cfg(feature = "compose")]
//! G52 panic/效果 oracle 验收（#328 §4：NoopFx 把「执行了但无可观察副作用」与
//! 「从未执行」混为一谈——本文件全部用 CountingFx 钉「效果实际执行次数」）。
//!
//! 判别力：panic 后效果照跑（store 误发布）→ run_count 红；溢出整段拒绝失效
//! → run_count 红；直接调用 helper 误称可回滚 → immediate-sink 计数红；
//! 溢出发布闸挪进 helper → 返回值断言红。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use skeleton::{
    ActionSender, Effect, EffectBuf, EffectId, EffectRuntime, EffectSink, EffectWriter, Reducer,
    Store as _,
};
use skeleton_infra::compose::TreeRoot;
use skeleton_infra::compose_mut::{BufferedMut, FragmentMut, combine_mut, transactional_reduce};
use skeleton_infra::runtime::SyncStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// 成功拍：叶片 +1 并产一条 `Run{id: n+1}`。
    A(u64),
    /// panic 注入拍。
    Boom,
    /// 预算溢出拍（8 条 `Run`）。
    Flood,
}

fn run_effect(i: u64) -> Effect<Act, u64> {
    Effect::Run {
        id: EffectId::new(i + 1),
        op: i,
    }
}

/// 可观察解释器：每条解释器可见效果（Run/Cancel）计数一次。
#[derive(Clone)]
struct CountingFx(Arc<AtomicU64>);

impl EffectRuntime<Act, u64> for CountingFx {
    fn run(&mut self, _: Effect<Act, u64>, _: &ActionSender<Act>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

// ── nested leaf push-then-panic：效果零执行 ──────────────────────────────

#[derive(Clone, Debug, PartialEq)]
struct Inner {
    x: u32,
    y: u32,
}

#[derive(Clone, Debug, PartialEq)]
struct Nest {
    total: u32,
    inner: Inner,
}

/// 最深叶片（BufferedMut 包旧 Reducer 形）：命中 Boom 先 push 一条 Run 再 panic。
struct DeepBoom;

impl Reducer for DeepBoom {
    type State = u32;
    type Action = Act;
    type Op = u64;

    fn initial(&self) -> u32 {
        0
    }

    fn reduce(&self, s: &u32, a: Act, out: &mut EffectWriter<Act, u64>) -> u32 {
        match a {
            Act::Boom => {
                out.push(run_effect(42));
                panic!("oracle 注入：最深叶片产 Run 后爆炸");
            }
            Act::A(n) => {
                out.push(run_effect(n));
                s + 1
            }
            _ => *s,
        }
    }
}

fn nest_chain() -> impl FragmentMut<State = Nest, Action = Act, Op = u64> {
    let leaf = combine_mut(
        |s: &mut Inner| &mut s.y,
        std::convert::identity,
        |a: &Act| matches!(a, Act::A(_) | Act::Boom | Act::Flood).then_some(*a),
        TreeRoot::new(BufferedMut::new(DeepBoom)),
        std::iter::once,
    );
    combine_mut(
        |s: &mut Nest| &mut s.inner,
        std::convert::identity,
        |a: &Act| matches!(a, Act::A(_) | Act::Boom | Act::Flood).then_some(*a),
        leaf,
        std::iter::once,
    )
}

struct NestRoot;

impl Reducer for NestRoot {
    type State = Nest;
    type Action = Act;
    type Op = u64;

    fn initial(&self) -> Nest {
        Nest {
            total: 0,
            inner: Inner { x: 0, y: 0 },
        }
    }

    fn reduce(&self, s: &Nest, a: Act, out: &mut EffectWriter<Act, u64>) -> Nest {
        transactional_reduce(&nest_chain(), s, a, out)
    }
}

#[test]
fn nested_leaf_push_then_panic_effects_never_run() {
    let runs = Arc::new(AtomicU64::new(0));
    let store = SyncStore::new(NestRoot, CountingFx(Arc::clone(&runs)));

    store.dispatch(Act::A(1));
    assert_eq!(
        runs.load(Ordering::Relaxed),
        1,
        "先立对照：成功拍的效果确实经解释器执行（fx 已接线）"
    );
    assert_eq!(store.snapshot().inner.y, 1);

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store.dispatch(Act::Boom);
    }))
    .is_err();
    assert!(panicked, "panic 须在 dispatch 调用点上浮");
    assert_eq!(
        runs.load(Ordering::Relaxed),
        1,
        "panic 前已 push 的 Run 实际执行次数为零（整拍丢弃，不是「执行了没观察」）"
    );
    assert_eq!(
        *store.snapshot(),
        Nest {
            total: 0,
            inner: Inner { x: 0, y: 1 },
        },
        "panic 拍状态不发布"
    );
    assert_eq!(store.reducer_panic_count(), 1);

    store.dispatch(Act::A(2));
    assert_eq!(
        runs.load(Ordering::Relaxed),
        2,
        "panic 后成功拍计数精确增长"
    );
    assert_eq!(store.snapshot().inner.y, 2);
    store.close();
}

// ── budget overflow：被拒效果零执行 ──────────────────────────────────────

/// 每拍产 8 条 `Run` 的 fragment（预算 3 时必然溢出）。
struct FloodFrag;

impl FragmentMut for FloodFrag {
    type State = u64;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<Act, u64>>>(
        &self,
        state: &mut u64,
        action: Act,
        out: &mut S,
    ) {
        if action == Act::Flood {
            *state += 1;
            for i in 0..8u64 {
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

    fn reduce(&self, s: &u64, a: Act, out: &mut EffectWriter<Act, u64>) -> u64 {
        transactional_reduce(&FloodFrag, s, a, out)
    }
}

#[test]
fn overflow_rejected_transition_runs_zero_effects() {
    let runs = Arc::new(AtomicU64::new(0));
    let store = SyncStore::new(FloodRoot, CountingFx(Arc::clone(&runs)));
    store.set_segment_effect_budget(3);

    store.dispatch(Act::Flood);
    assert_eq!(*store.snapshot(), 0, "溢出整段拒绝，状态不发布");
    assert_eq!(store.segment_effect_overflow_count(), 1);
    assert_eq!(
        runs.load(Ordering::Relaxed),
        0,
        "被拒的 8 条已暂存效果一条都不执行"
    );

    // 放开预算后同一动作可提交：效果精确执行 8 条（闸确实在预算，不是动作失败）。
    store.set_segment_effect_budget(0);
    store.dispatch(Act::Flood);
    assert_eq!(*store.snapshot(), 1);
    assert_eq!(runs.load(Ordering::Relaxed), 8, "成功拍效果精确执行");
    store.close();
}

// ── 直接调用 helper：立即 sink 不回滚（P1 API 边界） ─────────────────────

/// 立即执行型 sink：push 即计外部副作用（无暂存、无回滚能力）。
struct ImmediateSink(Arc<AtomicU64>);

/// #279 收窄后用户自实现 sink 只落只写面（push）；控制面四方法随 trait 移除
/// ——立即 sink 本就无暂存预算，语义不变。
impl EffectSink<Effect<Act, u64>> for ImmediateSink {
    fn push(&mut self, _: Effect<Act, u64>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// push 两条效果后 panic 的 fragment（外部副作用已发生的形态）。
struct BoomTwice;

impl FragmentMut for BoomTwice {
    type State = u64;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<Act, u64>>>(
        &self,
        state: &mut u64,
        action: Act,
        out: &mut S,
    ) {
        match action {
            Act::Boom => {
                *state = 999;
                out.push(run_effect(1));
                out.push(run_effect(2));
                panic!("oracle 注入：push 两条后爆炸");
            }
            Act::A(_) => *state += 1,
            Act::Flood => {}
        }
    }
}

#[test]
fn immediate_sink_effects_are_not_rolled_back_by_helper() {
    let externals = Arc::new(AtomicU64::new(0));
    let committed = 7u64;

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut sink = ImmediateSink(Arc::clone(&externals));
        let _never = transactional_reduce(&BoomTwice, &committed, Act::Boom, &mut sink);
    }))
    .is_err();
    assert!(panicked);
    assert_eq!(
        externals.load(Ordering::Relaxed),
        2,
        "helper 不回滚效果：立即 sink 的外部副作用已发生（状态事务 ≠ 效果事务）"
    );
    assert_eq!(committed, 7, "已提交实参未被 &mut 借用，原样");

    // 成功拍：无效果，外部计数不动。
    let mut sink = ImmediateSink(Arc::clone(&externals));
    let ok = transactional_reduce(&BoomTwice, &committed, Act::A(1), &mut sink);
    assert_eq!(ok, 8);
    assert_eq!(externals.load(Ordering::Relaxed), 2);
}

// ── 直接调用 helper：staged sink 的溢出发布闸是调用方责任 ────────────────

/// 每拍产 3 条 `Run` 的 fragment。
struct FloodThree;

impl FragmentMut for FloodThree {
    type State = u64;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<Act, u64>>>(&self, state: &mut u64, _: Act, out: &mut S) {
        *state += 1;
        for i in 0..3u64 {
            out.push(run_effect(i));
        }
    }
}

#[test]
fn staged_sink_overflow_gate_is_caller_duty() {
    let committed = 10u64;

    // 溢出拍：helper 照常返回工作副本——「不可发布」由调用方查 overflowed 裁决。
    let mut buf: EffectBuf<Act, u64> = EffectBuf::new();
    buf.set_staging_cap(Some(2));
    let working = transactional_reduce(&FloodThree, &committed, Act::A(0), &mut buf);
    assert_eq!(
        working, 11,
        "helper 不拒收：溢出时也返回工作副本（不返回 Result）"
    );
    assert!(buf.overflowed(), "第 3 条被拒，溢出标志置位");
    assert_eq!(buf.len(), 2, "条数界不破：超界条不入缓冲");
    assert_eq!(committed, 10, "溢出拍调用方裁决不发布：已提交状态原样");

    // 干净拍：无溢出才提交 + 转交效果。
    let mut buf2: EffectBuf<Act, u64> = EffectBuf::new();
    let working2 = transactional_reduce(&FloodThree, &committed, Act::A(0), &mut buf2);
    assert!(!buf2.overflowed());
    assert_eq!(working2, 11, "干净拍才发布");
    let mut forwarded = 0usize;
    while buf2.pop_front().is_some() {
        forwarded += 1;
    }
    assert_eq!(forwarded, 3);
}
