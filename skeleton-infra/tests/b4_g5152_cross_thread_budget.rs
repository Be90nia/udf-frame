#![cfg(all(feature = "compose", feature = "runtime", feature = "memgov"))]
//! #335 B.4（G43–G54 Infra tail）：预算压力与事务边界的**多来源**并发面。
//!
//! 矩阵缺口（docs/audit/phase2/G43-G54-infra-tail.md）：
//! - G51 Conc 7→8 / 缺口 #9：「多线程组合写入面测试（现状=单写者模型依赖
//!   store 侧）」——既有 branch budget 测试全部单线程 serial；
//! - G52 Conc 7→8：「跨线程事务边界测试（现状单写者模型）」——既有
//!   compose_mut/等价矩阵全部单线程直调。
//!
//! 语义依据：SyncStore 单写者串行化 ⇒ 预算租借/事务提交在组合层永不出现在
//! 并发临界区，但**多来源 dispatch 流经预算化装配/事务根后记账必须精确**。
//!
//! 判别力：
//! - 预算租借不逐 dispatch 归还（跨拍泄漏）⇒ 后续 at-cap 拍被误拒 ⇒
//!   效果/状态总数偏短红；
//! - 效果按拍冲刷或部分转发变异 ⇒ 总数红；
//! - 事务工作副本跨拍串味（快照未逐拍重置）⇒ 状态求和漂移红；
//! - 部分提交变异（工作副本中途发布）⇒ 终态 ≠ 各拍增量之和红。
//!
//! 确定性纪律：barrier 对齐起跑 + join happens-before；无 sleep；断言全精确等值。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

use skeleton::{Effect, EffectId, EffectRuntime, EffectWriter, Fragment, Reducer, Store as _};
use skeleton_infra::compose::{TreeRoot, combine};
use skeleton_infra::compose_mut::{BufferedMut, FragmentMut, combine_mut, transactional_reduce};
use skeleton_infra::runtime::SyncStore;

// ── 共用：Run 效果计数 runtime ──────────────────────────────────────────────

#[derive(Default)]
struct CountRun {
    runs: Arc<Mutex<Vec<u64>>>,
}

impl EffectRuntime<u64, u64> for CountRun {
    fn run(&mut self, effect: Effect<u64, u64>, _back: &skeleton::ActionSender<u64>) {
        if let Effect::Run { op, .. } = effect {
            self.runs.lock().expect("runs 锁").push(op);
        }
    }
}

// ── G51：预算化装配（宽度预算 cap=4）多来源 dispatch ────────────────────────

/// 叶片：每拍产 `a` 条 `Run`（action 即条数）。
#[derive(Clone)]
struct Leaf;

impl Reducer for Leaf {
    type State = u64;
    type Action = u64;
    type Op = u64;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, a: u64, out: &mut EffectWriter<u64, u64>) -> u64 {
        for i in 1..=a {
            out.push(Effect::Run {
                id: EffectId::new(i),
                op: i,
            });
        }
        s + 1
    }
}

/// cap=4 预算化单层组合根（案乙挂载：预算在树世界生效，经 TreeRoot 进窄视图；
/// combine 的子件位走 FragmentInto 面——compose_branch_budget 同形）。
#[derive(Clone)]
struct BudgetedParent;

impl Reducer for BudgetedParent {
    type State = u64;
    type Action = u64;
    type Op = u64;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, a: u64, out: &mut EffectWriter<u64, u64>) -> u64 {
        let frag = combine(
            |s: &u64| s,
            |s: &mut u64, c: u64| *s = c,
            std::convert::identity,
            |a: &u64| Some(*a),
            Leaf,
            |effect: Effect<u64, u64>, out: &mut EffectWriter<u64, u64>| out.push(effect),
        );
        let frag = frag.with_branch_budget(4);
        TreeRoot::new(frag).reduce(s, a, out)
    }
}

const SOURCES: usize = 3;
const ROUNDS: usize = 40;

/// 每线程 [4,1,3] × ROUNDS 轮（每轮 3 个 action，全部 ≤ cap 4 ⇒ 全收）。
/// 三线程并发 dispatch，join 后：状态 = SOURCES×ROUNDS×3（每 action 恰 +1）、
/// 效果 = SOURCES×ROUNDS×8（4+1+3 条/action）全数转发，两者**精确等值**。
/// 预算租借跨拍泄漏 ⇒ at-cap（4 条）拍被误拒 ⇒ 总数偏短红。
#[test]
fn budgeted_assembly_multi_source_accounting_is_exact() {
    let runs = Arc::new(Mutex::new(Vec::new()));
    let store = Arc::new(SyncStore::new(
        BudgetedParent,
        CountRun {
            runs: Arc::clone(&runs),
        },
    ));
    // 店面分段预算放大到不参与（本测只钉组合分支轴，与 compose_branch_budget 同口径）。
    store.set_segment_effect_budget(1024);

    let barrier = Arc::new(Barrier::new(SOURCES));
    thread::scope(|scope| {
        for _ in 0..SOURCES {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            scope.spawn(move || {
                barrier.wait();
                for _ in 0..ROUNDS {
                    for a in [4u64, 1, 3] {
                        store.dispatch(a);
                    }
                }
            });
        }
    });

    assert_eq!(
        *store.snapshot(),
        (SOURCES * ROUNDS * 3) as u64,
        "每 action 恰提交一次：状态漂移即红（部分提交/双计）"
    );
    let total_runs = runs.lock().expect("runs 锁").len();
    assert_eq!(
        total_runs,
        SOURCES * ROUNDS * 8,
        "每拍 4+1+3=8 条效果全数转发：预算误拒/冲刷丢失即红"
    );
    store.close();
}

// ── G52：事务根（BufferedMut 桥接叶片）多来源 dispatch ─────────────────────

#[derive(Debug, PartialEq, Clone)]
struct TxState {
    counter: u32,
}

/// 旧 Reducer 形叶片（经 BufferedMut 桥接进 mut 世界）：命中即 counter += a。
struct AddLeaf;

impl Reducer for AddLeaf {
    type State = TxState;
    type Action = u32;
    type Op = u64;

    fn initial(&self) -> TxState {
        TxState { counter: 0 }
    }

    fn reduce(&self, s: &TxState, a: u32, out: &mut EffectWriter<u32, u64>) -> TxState {
        out.push(Effect::Run {
            id: EffectId::new(1),
            op: a as u64,
        });
        TxState {
            counter: s.counter.wrapping_add(a),
        }
    }
}

/// 事务根适配器（g52_state_clone_boundary 同形）：dispatch 进单写者排空后
/// 走 transactional_reduce（根快照 → reduce_mut → 整体发布）。
struct TxRoot<F> {
    frag: F,
}

impl<F: FragmentMut<State = TxState, Action = u32, Op = u64>> Reducer for TxRoot<F> {
    type State = TxState;
    type Action = u32;
    type Op = u64;

    fn initial(&self) -> TxState {
        TxState { counter: 0 }
    }

    fn reduce(&self, s: &TxState, a: u32, out: &mut EffectWriter<u32, u64>) -> TxState {
        transactional_reduce(&self.frag, s, a, out)
    }
}

#[derive(Default)]
struct CountOps {
    ops: Arc<AtomicUsize>,
}

impl EffectRuntime<u32, u64> for CountOps {
    fn run(&mut self, _effect: Effect<u32, u64>, _back: &skeleton::ActionSender<u32>) {
        self.ops.fetch_add(1, Ordering::Relaxed);
    }
}

/// 事务边界跨线程精确性：三线程各 60 拍（动作 7），每拍 +7 全有或全无；
/// BufferedMut 桥接叶片同时出效果（每拍 1 条）。join 后终态 = 7×180、
/// 效果数 = 180，两者精确。工作副本跨拍串味/部分提交 ⇒ 终态漂移红。
#[test]
fn transactional_root_multi_source_commits_are_exact() {
    // 具名构造（impl Trait 返回会遮蔽 auto-trait，SyncStore 根界要用具体类型）；
    // 子件位 = TreeRoot 包 BufferedMut（compose_mut.rs 同形）。
    let leaf = combine_mut(
        |s: &mut TxState| s,
        std::convert::identity,
        |a: &u32| Some(*a),
        TreeRoot::new(BufferedMut::new(AddLeaf)),
        std::iter::once,
    );
    let ops = Arc::new(AtomicUsize::new(0));
    let store = Arc::new(SyncStore::new(
        TxRoot { frag: leaf },
        CountOps {
            ops: Arc::clone(&ops),
        },
    ));

    const TX_SOURCES: usize = 3;
    const TX_ROUNDS: usize = 60;
    const AMOUNT: u32 = 7;

    let barrier = Arc::new(Barrier::new(TX_SOURCES));
    thread::scope(|scope| {
        for _ in 0..TX_SOURCES {
            let store = Arc::clone(&store);
            let barrier = Arc::clone(&barrier);
            scope.spawn(move || {
                barrier.wait();
                for _ in 0..TX_ROUNDS {
                    store.dispatch(AMOUNT);
                }
            });
        }
    });

    let expected = (TX_SOURCES * TX_ROUNDS * AMOUNT as usize) as u32;
    assert_eq!(
        store.snapshot().counter,
        expected,
        "每拍恰 +{AMOUNT}（全有或全无）：工作副本串味/部分提交即红"
    );
    assert_eq!(
        ops.load(Ordering::Relaxed),
        TX_SOURCES * TX_ROUNDS,
        "每拍恰 1 条效果经 BufferedMut 转发：丢/重即红"
    );
    store.close();
}
