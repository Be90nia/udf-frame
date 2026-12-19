#![cfg(feature = "compose")]
//! G52 A.8 缺口收口（#335 A.8：事务隔离边界 + 嵌套 panic 组合面）。
//!
//! 已覆盖面不重建：`g52_panic_layers.rs`（五层位 panic 矩阵，全部宽度 1）、
//! `g52_panic_oracle.rs`（深度 2 链叶 push-then-panic、根级 budget overflow、
//! 立即 sink 不回滚）、`compose_branch_budget.rs`（嵌套 overflow 沿父链传播、
//! 预算 panic 账目）、`compose_mut.rs`（顺序兄弟隔离、单件 panic）。
//!
//! 本文件补**宽度×深度组合面**：宽度 2（健康兄弟链深度 2、panic 前已产 2 条
//! 效果并已改状态）+ 兄弟 panic ⇒ 整拍丢弃——兄弟效果零执行（CountingFx
//! oracle，非「执行了没观察」）、兄弟状态变更不发布、panic 上浮、store 存活。
//! 判别力：杀「按分支逐个提交」「效果按分支冲刷」「部分发布」变异（现存全是
//! 宽度 1 链，抓不住跨分支半提交）。

use std::convert::identity;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use skeleton::{ActionSender, Effect, EffectId, EffectRuntime, EffectSink, Reducer, Store as _};
use skeleton_infra::compose_mut::{FragmentMut, combine_mut, transactional_reduce};
use skeleton_infra::runtime::SyncStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    /// 成功拍：健康链推 2 条 `Run` 并自增。
    Push,
    /// panic 注入拍：健康链先推 1 条 `Run` 并自增 +100，随后兄弟叶片爆炸。
    Boom,
}

#[derive(Clone, Debug, PartialEq)]
struct InnerA {
    pushy: u32,
}

#[derive(Clone, Debug, PartialEq)]
struct Sib {
    a: InnerA,
    b: u32,
}

fn run_effect(op: u64) -> Effect<Act, u64> {
    Effect::Run {
        id: EffectId::new(op + 1),
        op,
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

/// 健康链叶片（深度 2 的最深处，挂在 `pushy` 切片上）：Push 推 2 条 `Run` 后
/// 自增；Boom 推 1 条 `Run` 并自增 +100（panic 由兄弟注入——本叶片必须先完成
/// 「脏动作」才轮到兄弟炸，钉住「兄弟先提交」变异的判定面）。
struct PushyLeaf;

impl FragmentMut for PushyLeaf {
    type State = u32;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<Act, u64>>>(&self, s: &mut u32, a: Act, out: &mut S) {
        match a {
            Act::Push => {
                out.push(run_effect(1));
                out.push(run_effect(2));
                *s += 1;
            }
            Act::Boom => {
                out.push(run_effect(99));
                *s += 100;
            }
        }
    }
}

/// 兄弟叶片：Boom 拍爆炸（不改状态、不产效果——脏活全在健康链上）。
struct BoomLeaf;

impl FragmentMut for BoomLeaf {
    type State = u32;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<Act, u64>>>(&self, _: &mut u32, a: Act, _out: &mut S) {
        if a == Act::Boom {
            panic!("隔离边界注入：兄弟叶片爆炸");
        }
    }
}

/// 宽度 2 父件：先健康链后兄弟（顺序固定=确定性）。
struct Wide<A, B> {
    a: A,
    b: B,
}

impl<A, B> FragmentMut for Wide<A, B>
where
    A: FragmentMut<State = Sib, Action = Act, Op = u64>,
    B: FragmentMut<State = Sib, Action = Act, Op = u64>,
{
    type State = Sib;
    type Action = Act;
    type Op = u64;

    fn reduce_mut<S: EffectSink<Effect<Act, u64>>>(&self, s: &mut Sib, a: Act, out: &mut S) {
        self.a.reduce_mut(s, a, out);
        self.b.reduce_mut(s, a, out);
    }
}

struct Root<F> {
    frag: F,
}

impl<F> Reducer for Root<F>
where
    F: FragmentMut<State = Sib, Action = Act, Op = u64>,
{
    type State = Sib;
    type Action = Act;
    type Op = u64;

    fn initial(&self) -> Sib {
        Sib {
            a: InnerA { pushy: 0 },
            b: 0,
        }
    }

    fn reduce(&self, s: &Sib, a: Act, out: &mut skeleton::EffectWriter<Act, u64>) -> Sib {
        transactional_reduce(&self.frag, s, a, out)
    }
}

fn committed_after_push() -> Sib {
    Sib {
        a: InnerA { pushy: 1 },
        b: 0,
    }
}

#[test]
fn sibling_panic_discards_healthy_branch_effects_and_mutations() {
    // 链在用例内具名构造（let 绑定直接接宏产物）：`impl Trait` 返回类型会遮蔽
    // auto-trait，SyncStore 根界要用具体类型的 Send/Sync（g52_panic_layers 同款）。
    // 健康链：外层切 `a` → 内层切 `pushy` → PushyLeaf（深度 2 装配）。
    let leaf_a = combine_mut(
        |s: &mut InnerA| &mut s.pushy,
        identity,
        |a: &Act| Some(*a),
        PushyLeaf,
        std::iter::once,
    );
    let chain_a = combine_mut(
        |s: &mut Sib| &mut s.a,
        identity,
        |a: &Act| Some(*a),
        leaf_a,
        std::iter::once,
    );
    let chain_b = combine_mut(
        |s: &mut Sib| &mut s.b,
        identity,
        |a: &Act| Some(*a),
        BoomLeaf,
        std::iter::once,
    );

    let runs = Arc::new(AtomicU64::new(0));
    let store = SyncStore::new(
        Root {
            frag: Wide {
                a: chain_a,
                b: chain_b,
            },
        },
        CountingFx(Arc::clone(&runs)),
    );

    // 对照绿：成功拍两分支都干净提交，效果精确执行 2 条。
    store.dispatch(Act::Push);
    let committed = committed_after_push();
    assert_eq!(*store.snapshot(), committed, "先立对照：干净拍可提交");
    assert_eq!(runs.load(Ordering::Relaxed), 2, "成功拍效果精确执行");

    // Boom 拍：健康链先推 1 条 Run 并 +100，随后兄弟炸 ⇒ 整拍丢弃。
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store.dispatch(Act::Boom);
    }))
    .is_err();
    assert!(panicked, "panic 须在 dispatch 调用点上浮");
    assert_eq!(
        *store.snapshot(),
        committed,
        "健康分支的 +100 不得发布（整拍原子，非按分支提交）"
    );
    assert_eq!(
        runs.load(Ordering::Relaxed),
        2,
        "健康分支 panic 前已产的效果实际执行次数为零（非「执行了没观察」）"
    );
    assert_eq!(store.reducer_panic_count(), 1, "panic 收据精确");

    // store 存活：后续成功拍照常提交（fail-visible 后可恢复，非报废）。
    store.dispatch(Act::Push);
    assert_eq!(
        *store.snapshot(),
        Sib {
            a: InnerA { pushy: 2 },
            b: 0,
        },
    );
    assert_eq!(runs.load(Ordering::Relaxed), 4);
    store.close();
}
