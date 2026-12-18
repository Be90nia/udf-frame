#![cfg(all(feature = "compose", feature = "runtime", feature = "memgov"))]
//! 宽度预算（issue#250 / D-250-1）：三个有缓冲组合位点（`Combine` / `Buffered` /
//! `BufferedMut`）的分支暂存上限——子缓冲只从父级借出 min(剩余, cap)，本分支在
//! 父级转交决策前最多累积 `cap` 条；超界 = 溢出标志沿父链传回 ⇒ store 全有或
//! 全无拒绝（**拒绝语义**：不静默截断、不停放）。
//!
//! 面板：
//! ① 宽度预算三态（超界拒 / 恰界收 / 界内收）+ 无预算装配点 = 现状（opt-in 隔离）；
//! ② panic 矩阵（子件填充 / 父路由决策 / merge 转交中途）——无半构建泄漏、
//!    预算账目归零（借出 credit 由 RAII 租约归还）、store 不报废；
//! ③ 溢出沿父链传播（嵌套 cap 收敛到根）；
//! ④ 宽度×深度矩阵内存峰值（memgov 计量）：预算上界 + 无预算行不回退。

use skeleton::{
    BridgedInto, BridgedMut, Effect, EffectBuf, EffectId, EffectRuntime, EffectSink, EffectWriter,
    Fragment, FragmentInto, Reducer, Store as _,
};
use skeleton_infra::compose::combine;
use skeleton_infra::compose_mut::BufferedMut;
use skeleton_infra::memgov::CountingAllocator;
use skeleton_infra::runtime::{DispatchOutcome, SyncStore};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator;

/// 探测期静默 panic 钩子守卫：默认钩子往 stderr 写（一次性分配会污染 live
/// 读数），布防期间换成静默钩子；Drop 恢复原钩子（探测 panic 全部被
/// `catch_unwind` 收容 ⇒ 测试体不会越过守卫展开，恢复必达）。
struct SilentHook {
    prev: Box<dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync>,
}

impl SilentHook {
    fn arm() -> Self {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        Self { prev }
    }
}

impl Drop for SilentHook {
    fn drop(&mut self) {
        let _silent = std::panic::take_hook();
        let prev = std::mem::replace(
            &mut self.prev,
            Box::new(|_: &std::panic::PanicHookInfo<'_>| {}),
        );
        std::panic::set_hook(prev);
    }
}

/// 文件内串行闸：[`CountingAllocator`] 计数器全局共享（仅串行上下文有效）——
/// 本文件所有测试共享一把锁，进程内并行测试互不污染计量窗口。测试线程被闸
/// 序列化 = 本文件测量面即单线程语义；跨文件（独立测试二进制 = 独立进程）
/// 互不影响。
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ── 夹具 ─────────────────────────────────────────────────────────────────────

/// 叶子：每拍产 `a` 条 `Run`（action 即条数）；布防时第 `boom_at` 条之后 panic。
#[derive(Clone)]
struct Leaf {
    boom_at: usize,
    armed: Arc<AtomicBool>,
}

impl Leaf {
    fn plain() -> Self {
        Self {
            boom_at: usize::MAX,
            armed: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl Reducer for Leaf {
    type State = u64;
    type Action = u64;
    type Op = u64;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, a: u64, out: &mut EffectWriter<u64, u64>) -> u64 {
        for i in 1..=a {
            if self.armed.load(Ordering::Relaxed) && i as usize > self.boom_at {
                panic!("leaf boom at {i}");
            }
            out.push(Effect::Run {
                id: EffectId::new(i),
                op: i,
            });
        }
        s + 1
    }
}

impl FragmentInto for Leaf {
    type State = u64;
    type Action = u64;
    type Op = u64;

    fn reduce_into<S>(&self, s: &u64, a: u64, out: &mut S) -> u64
    where
        S: EffectSink<Effect<u64, u64>>,
    {
        for i in 1..=a {
            if self.armed.load(Ordering::Relaxed) && i as usize > self.boom_at {
                panic!("leaf boom at {i}");
            }
            out.push(Effect::Run {
                id: EffectId::new(i),
                op: i,
            });
        }
        s + 1
    }
}

/// f=1 透传 lift 两形（旧路径写 out / 融合路径返 0..1 迭代器）。
fn lift_out(effect: Effect<u64, u64>, out: &mut EffectWriter<u64, u64>) {
    if let Effect::Run { id, op } = effect {
        out.push(Effect::Run { id, op });
    }
}

/// 单层组合根：`combine` + 可选宽度预算（`None` = 现状）。
#[derive(Clone)]
struct BudgetParent {
    child: Leaf,
    cap: Option<usize>,
    /// unwrap 布防（父路由决策 panic 注入位）。
    unwrap_armed: Arc<AtomicBool>,
    /// lift 布防点：非 0 时转交到第 `lift_boom_op` 条 panic（merge panic 注入位）。
    lift_boom_op: u64,
    lift_armed: Arc<AtomicBool>,
}

impl Reducer for BudgetParent {
    type State = u64;
    type Action = u64;
    type Op = u64;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, a: u64, out: &mut EffectWriter<u64, u64>) -> u64 {
        let unwrap_armed = Arc::clone(&self.unwrap_armed);
        let lift_boom_op = self.lift_boom_op;
        let lift_armed = Arc::clone(&self.lift_armed);
        let frag = combine(
            |s: &u64| s,
            |s: &mut u64, c: u64| *s = c,
            std::convert::identity,
            move |a: &u64| -> Option<u64> {
                assert!(!unwrap_armed.load(Ordering::Relaxed), "unwrap boom（布防）");
                Some(*a)
            },
            self.child.clone(),
            move |effect: Effect<u64, u64>, out: &mut EffectWriter<u64, u64>| {
                if let Effect::Run { op, .. } = &effect {
                    if *op == lift_boom_op && lift_armed.load(Ordering::Relaxed) {
                        panic!("lift boom at op={op}");
                    }
                }
                lift_out(effect, out);
            },
        );
        // 案乙挂载：宽度预算在树世界生效（强世界租约协议），先设预算再经框架
        // 根适配器进窄视图世界；树世界 latch 溢出在适配器边界 panic 显形（#279）。
        let frag = match self.cap {
            Some(cap) => frag.with_branch_budget(cap),
            None => frag,
        };
        skeleton_infra::compose::TreeRoot::new(frag).reduce(s, a, out)
    }
}

/// 计数 runtime（`NoFx` 只接 `Infallible`，这里 `Op = u64`）。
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

type StoreHarness = (SyncStore<u64, u64, u64>, Arc<Mutex<Vec<u64>>>);

fn store_with<P: Reducer<Action = u64, Op = u64, State = u64> + Send + Sync + 'static>(
    parent: P,
) -> StoreHarness {
    let runs = Arc::new(Mutex::new(Vec::new()));
    let store = SyncStore::new(
        parent,
        CountRun {
            runs: Arc::clone(&runs),
        },
    );
    // 店面分段预算放大到不参与（本票只测组合分支轴）。
    store.set_segment_effect_budget(1024);
    (store, runs)
}

// ── ① 宽度预算三态 + opt-in 隔离 ─────────────────────────────────────────────

/// 超界拒：子件产 5 条 > cap 4 ⇒ 整次拒绝，状态不动、效果零转发；
/// 恰界收：4 条 = cap ⇒ 照常提交；界内收：3 条 < cap ⇒ 照常提交；
/// cap 0 = 精确零额度：产 1 条即拒；无预算装配点 = 现状（5 条照收）。
#[test]
fn branch_budget_rejects_over_accepts_at_and_below() {
    let _serial = serial();
    // 三态（cap = 4）
    let (store, runs) = store_with(BudgetParent {
        child: Leaf::plain(),
        cap: Some(4),
        unwrap_armed: Arc::new(AtomicBool::new(false)),
        lift_boom_op: 0,
        lift_armed: Arc::new(AtomicBool::new(false)),
    });
    // #279 案乙：树世界溢出 latch 在 TreeRoot 边界 fail-visible panic 显形
    // （窄视图无传回通道）；store 的 reducer panic 路径收口 ⇒ 状态不发布、
    // 零转发（与 BudgetRejected 同一可观察性质，结果面标签不同）。
    let over = catch_unwind(AssertUnwindSafe(|| {
        store.dispatch_with_receipt(5).expect("准入").wait()
    }));
    assert!(over.is_err(), "5 > cap 4 ⇒ 适配器边界显形");
    assert_eq!(*store.snapshot(), 0, "被拒转换不发布状态");
    assert!(
        runs.lock().expect("runs 锁").is_empty(),
        "被拒转换效果零转发"
    );

    let at = store.dispatch_with_receipt(4).expect("准入").wait();
    assert_eq!(at, DispatchOutcome::Completed, "4 = cap 4 ⇒ 照常提交");
    assert_eq!(*store.snapshot(), 1);
    assert_eq!(runs.lock().expect("runs 锁").len(), 4, "恰界效果照常转发");

    let below = store.dispatch_with_receipt(3).expect("准入").wait();
    assert_eq!(below, DispatchOutcome::Completed, "3 < cap 4 ⇒ 照常提交");
    assert_eq!(runs.lock().expect("runs 锁").len(), 7);
    store.close();

    // cap 0 = 精确零额度
    let (store, runs) = store_with(BudgetParent {
        child: Leaf::plain(),
        cap: Some(0),
        unwrap_armed: Arc::new(AtomicBool::new(false)),
        lift_boom_op: 0,
        lift_armed: Arc::new(AtomicBool::new(false)),
    });
    let zero = catch_unwind(AssertUnwindSafe(|| {
        store.dispatch_with_receipt(1).expect("准入").wait()
    }));
    assert!(zero.is_err(), "cap 0 ⇒ 产 1 条即拒（边界显形）");
    assert_eq!(*store.snapshot(), 0);
    assert!(runs.lock().expect("runs 锁").is_empty());
    store.close();

    // opt-in 隔离：不设预算的装配点 = 现状（同一形状 5 条照收）
    let (store, runs) = store_with(BudgetParent {
        child: Leaf::plain(),
        cap: None,
        unwrap_armed: Arc::new(AtomicBool::new(false)),
        lift_boom_op: 0,
        lift_armed: Arc::new(AtomicBool::new(false)),
    });
    let untouched = store.dispatch_with_receipt(5).expect("准入").wait();
    assert_eq!(untouched, DispatchOutcome::Completed, "无预算 = 现状");
    assert_eq!(runs.lock().expect("runs 锁").len(), 5);
    store.close();
}

/// 溢出沿父链传播：外层组合不设预算、内层设 cap 2，子件产 3 条 ⇒ 内层子缓冲
/// 溢出事实传回根 ⇒ 整次拒绝；产 2 条 ⇒ 收。嵌套各层独立设 cap 不互相吞没。
#[test]
fn nested_branch_budget_overflow_propagates_to_root() {
    let _serial = serial();
    #[derive(Clone)]
    struct Mid {
        child: Leaf,
        cap: usize,
    }

    impl Reducer for Mid {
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
                self.child.clone(),
                lift_out as fn(Effect<u64, u64>, &mut EffectWriter<u64, u64>),
            );
            skeleton_infra::compose::TreeRoot::new(frag.with_branch_budget(self.cap))
                .reduce(s, a, out)
        }
    }

    #[derive(Clone)]
    struct Outer {
        mid: Mid,
    }

    impl Reducer for Outer {
        type State = u64;
        type Action = u64;
        type Op = u64;

        fn initial(&self) -> u64 {
            0
        }

        fn reduce(&self, s: &u64, a: u64, out: &mut EffectWriter<u64, u64>) -> u64 {
            // 外层不设预算（现状全额借出）；内层 cap 2 的溢出必须传到根。
            let frag = combine(
                |s: &u64| s,
                |s: &mut u64, c: u64| *s = c,
                std::convert::identity,
                |a: &u64| Some(*a),
                self.mid.clone(),
                lift_out as fn(Effect<u64, u64>, &mut EffectWriter<u64, u64>),
            );
            // 外层树不设预算：全额借出现状；内层溢出经 mark_overflowed 沿
            // 树世界父链传回适配器根缓冲 ⇒ 边界 panic 显形（#279 等义判据）。
            skeleton_infra::compose::TreeRoot::new(frag).reduce(s, a, out)
        }
    }

    let (store, runs) = store_with(Outer {
        mid: Mid {
            child: Leaf::plain(),
            cap: 2,
        },
    });
    // 内层 cap 2 溢出：树世界 latch 沿父链传回适配器根 ⇒ 边界 panic 显形。
    let over = catch_unwind(AssertUnwindSafe(|| {
        store.dispatch_with_receipt(3).expect("准入").wait()
    }));
    assert!(over.is_err(), "内层 cap 2 溢出传根（边界显形）");
    assert_eq!(*store.snapshot(), 0);
    assert!(runs.lock().expect("runs 锁").is_empty());

    let at = store.dispatch_with_receipt(2).expect("准入").wait();
    assert_eq!(at, DispatchOutcome::Completed, "恰内层 cap：照常提交");
    assert_eq!(runs.lock().expect("runs 锁").len(), 2);
    store.close();
}

// ── ② panic 矩阵 ─────────────────────────────────────────────────────────────

/// panic①：子件 EffectBuf 填充中途 panic（子缓冲已入 3 条）——状态不前进、
/// 零转发、**预算账目归零**（借出 credit 由 RAII 租约归还：布防解除后恰 cap
/// 条的一拍照常提交；若 credit 泄漏该拍必被拒）、store 不报废。
#[test]
fn child_fill_panic_releases_all_reserved_credits() {
    let _serial = serial();
    let _hook = SilentHook::arm();
    let armed = Arc::new(AtomicBool::new(true));
    let (store, runs) = store_with(BudgetParent {
        child: Leaf {
            boom_at: 3,
            armed: Arc::clone(&armed),
        },
        cap: Some(4),
        unwrap_armed: Arc::new(AtomicBool::new(false)),
        lift_boom_op: 0,
        lift_armed: Arc::new(AtomicBool::new(false)),
    });
    let caught = catch_unwind(AssertUnwindSafe(|| store.dispatch(5)));
    assert!(
        caught.is_err(),
        "子件填充中途 panic 必须上浮（fail-visible）"
    );
    assert_eq!(*store.snapshot(), 0, "被中断转换不发布状态");
    assert!(runs.lock().expect("runs 锁").is_empty(), "零转发");

    // 预算账目归零：解除布防后恰 4 条（= cap = 借出量）的一拍必须被接受；
    // 若 unwind 漏还 3 条借出 credit，该拍必被拒。
    armed.store(false, Ordering::Relaxed);
    let ok = store.dispatch_with_receipt(4).expect("准入").wait();
    assert_eq!(
        ok,
        DispatchOutcome::Completed,
        "panic 后预算账目归零（借出 credit 全数归还）"
    );
    store.close();
}

/// panic②：父路由决策（unwrap 闭包）panic——在租约建立之前：dispatch panic、
/// 状态不动、零转发；解除布防后照常提交（store 不报废）。
#[test]
fn parent_decision_panic_is_fail_visible_and_recoverable() {
    let _serial = serial();
    let _hook = SilentHook::arm();
    let unwrap_armed = Arc::new(AtomicBool::new(true));
    let (store, runs) = store_with(BudgetParent {
        child: Leaf::plain(),
        cap: Some(4),
        unwrap_armed: Arc::clone(&unwrap_armed),
        lift_boom_op: 0,
        lift_armed: Arc::new(AtomicBool::new(false)),
    });
    let caught = catch_unwind(AssertUnwindSafe(|| store.dispatch(3)));
    assert!(caught.is_err(), "父决策 panic 必须上浮");
    assert_eq!(*store.snapshot(), 0, "状态不动");
    assert!(runs.lock().expect("runs 锁").is_empty(), "零转发");

    unwrap_armed.store(false, Ordering::Relaxed);
    let ok = store.dispatch_with_receipt(3).expect("准入").wait();
    assert_eq!(ok, DispatchOutcome::Completed, "解除布防后照常提交");
    store.close();
}

/// panic③：merge（lift 转交）中途 panic——已转交前缀随整次转换丢弃、状态不动、
/// 零转发；解除后恰 cap 一拍照常提交（转交中途 panic 未漏还 credit）。
#[test]
fn merge_transfer_panic_releases_all_reserved_credits() {
    let _serial = serial();
    let _hook = SilentHook::arm();
    let lift_armed = Arc::new(AtomicBool::new(true));
    let (store, runs) = store_with(BudgetParent {
        child: Leaf::plain(),
        cap: Some(4),
        unwrap_armed: Arc::new(AtomicBool::new(false)),
        lift_boom_op: 4,
        lift_armed: Arc::clone(&lift_armed),
    });
    let caught = catch_unwind(AssertUnwindSafe(|| store.dispatch(5)));
    assert!(caught.is_err(), "merge 中途 panic 必须上浮");
    assert_eq!(*store.snapshot(), 0, "被中断转换不发布状态");
    assert!(
        runs.lock().expect("runs 锁").is_empty(),
        "已转交前缀也被整段丢弃"
    );

    lift_armed.store(false, Ordering::Relaxed);
    let ok = store.dispatch_with_receipt(4).expect("准入").wait();
    assert_eq!(
        ok,
        DispatchOutcome::Completed,
        "merge panic 后预算账目归零（借出 credit 全数归还）"
    );
    store.close();
}

// ── ③ Buffered / BufferedMut 位点同语义（裸 reduce 级：溢出标志到根） ────────

/// `Buffered::with_branch_budget`（skeleton 位点）：旧 Reducer 经 `Buffered` 进
/// 融合链，子件产 3 条 > cap 2 ⇒ 根缓冲溢出标志置位、只入 2 条（store 层将整段
/// 拒绝）；恰界 2 条 ⇒ 无溢出。
#[test]
fn buffered_adapter_branch_budget_marks_root_overflow() {
    let _serial = serial();
    // #279 案乙：Buffered 挂强世界桥接（BridgedInto）——裸级直调，租约协议锚在
    // 调用方持有的真实缓冲上（溢出标志直接落在根缓冲，与预翻转语义同点）。
    // 超界：子件产 3 条 > cap 2 ⇒ 只入 2 条、根缓冲 latch 置位。
    let mut out = EffectBuf::<u64, u64>::new();
    let adapted = skeleton::Buffered::new(Leaf::plain()).with_branch_budget(2);
    let next = BridgedInto::reduce_into(&adapted, &0u64, 3, &mut out);
    assert_eq!(next, 1, "状态照常迁移（拒绝是效果面）");
    assert_eq!(out.len(), 2, "只入 cap 条");
    assert!(out.overflowed(), "第 3 条被拒 ⇒ 溢出标志沿父链传回根");

    // 恰界：产 2 条 ⇒ 无溢出。
    let mut out = EffectBuf::<u64, u64>::new();
    let adapted = skeleton::Buffered::new(Leaf::plain()).with_branch_budget(2);
    let _ = BridgedInto::reduce_into(&adapted, &0u64, 2, &mut out);
    assert_eq!(out.len(), 2);
    assert!(!out.overflowed(), "恰界不溢出");
}

/// `BufferedMut::with_branch_budget`（原地路径位点）：同语义裸级直测。
#[test]
fn buffered_mut_branch_budget_marks_root_overflow() {
    let _serial = serial();
    // #279 案乙：BufferedMut 挂强世界桥接（BridgedMut）——租约协议锚在调用方
    // 持有的真实缓冲上；根事务三步（clone → reduce_mut → 提交）在调用方内联。
    // cap 2，子件产 3 条 ⇒ 根缓冲溢出标志置位、只入 2 条。
    let mut out = EffectBuf::<u64, u64>::new();
    let adapted = BufferedMut::new(Leaf::plain()).with_branch_budget(2);
    let mut working = 0u64;
    BridgedMut::reduce_mut(&adapted, &mut working, 3, &mut out);
    assert_eq!(working, 1, "状态照常迁移（拒绝是效果面，不动状态事务）");
    assert_eq!(out.len(), 2, "只入 cap 条");
    assert!(out.overflowed(), "第 3 条被拒 ⇒ 溢出标志沿父链传回根");

    // 恰界：产 2 条 ⇒ 无溢出。
    let mut out = EffectBuf::<u64, u64>::new();
    let adapted = BufferedMut::new(Leaf::plain()).with_branch_budget(2);
    let mut working = 0u64;
    BridgedMut::reduce_mut(&adapted, &mut working, 2, &mut out);
    assert_eq!(working, 1);
    assert_eq!(out.len(), 2);
    assert!(!out.overflowed(), "恰界不溢出");
}

// ── ④ 宽度×深度矩阵内存峰值（D-250-1 修后判据） ─────────────────────────────

const O: usize = 64;

struct Reading {
    peak_bytes: usize,
    allocs: usize,
    staged: usize,
}

fn measure<R>(root: &R, initial: &R::State) -> Reading
where
    R: Reducer<Action = u64, Op = u64>,
{
    let baseline_live = CountingAllocator::live_bytes();
    CountingAllocator::reset_peak();
    let t0 = CountingAllocator::total_allocs();
    let mut out = EffectBuf::new();
    // #279：预算收紧臂（子件产出 > cap）在 TreeRoot 边界 panic 显形——同一
    // workload 下 allocator 读数照常可取（峰值/分配计数全局累计），staged 因
    // panic 发生在转交前而为 0。
    let reduced = catch_unwind(AssertUnwindSafe(|| {
        root.reduce(initial, O as u64, &mut EffectWriter::from(&mut out))
    }));
    let peak_bytes = CountingAllocator::peak_bytes();
    let allocs = CountingAllocator::total_allocs() - t0;
    let panicked = reduced.is_err();
    let staged = if panicked { 0 } else { out.len() };
    drop(out);
    if reduced.is_err() {
        // panic 臂：payload 在 unwind 边界已被 store/measure 收容语义丢弃。
        drop(reduced.err());
    } else {
        drop(reduced.ok());
    }
    // 无半构建泄漏判据（仅非 panic 臂）：live 回基线 ± 1 KiB（跨测试残留
    // ~0.5 KB = panic/stderr 机制自留；staged 效果泄漏 ≥ 1.5 KiB 必越界）。
    // #279 边界 panic 臂不设 live 硬界：panic 机制自留量随工具链漂移（实测
    // ~9 KB/拍）；效果泄漏判据由 staged==0（转交未发生）+ 子缓冲 cap 上界 +
    // RAII 展开（缓冲随 unwind 析构，无半构建泄漏）承担。
    if !panicked {
        assert!(
            CountingAllocator::live_bytes() <= baseline_live + 1024,
            "一拍后 live 不得超基线 1 KiB（无半构建泄漏）：{} vs {baseline_live}",
            CountingAllocator::live_bytes()
        );
    }
    Reading {
        peak_bytes,
        allocs,
        staged,
    }
}

/// 窄层（1 子）×宽层（w 子广播）：D-250-1 的「大 fanout 组合」形态（d-1 个窄层
/// 在宽层之上）。每格三读数：compat 无预算（现状）/ 预算恰界 / 预算收紧。
/// 判据：预算恰界 ≤ 无预算（不恶化）；预算收紧 ≪ 无预算（cap 上界钉死峰值）。
#[test]
fn width_depth_matrix_peak_bounded_by_branch_budget() {
    let _serial = serial();
    #[derive(Clone)]
    struct Wide {
        w: usize,
        cap: Option<usize>,
    }

    impl Reducer for Wide {
        type State = Vec<u64>;
        type Action = u64;
        type Op = u64;

        fn initial(&self) -> Vec<u64> {
            vec![0; self.w]
        }

        fn reduce(&self, s: &Vec<u64>, a: u64, out: &mut EffectWriter<u64, u64>) -> Vec<u64> {
            let mut next = s.clone();
            for i in 0..self.w {
                let frag = combine(
                    move |s: &Vec<u64>| &s[i],
                    move |s: &mut Vec<u64>, c: u64| s[i] = c,
                    std::convert::identity,
                    |a: &u64| Some(*a),
                    Leaf::plain(),
                    lift_out as fn(Effect<u64, u64>, &mut EffectWriter<u64, u64>),
                );
                let frag = match self.cap {
                    Some(cap) => frag.with_branch_budget(cap),
                    None => frag,
                };
                next = skeleton_infra::compose::TreeRoot::new(frag).reduce(&next, a, out);
            }
            next
        }
    }

    #[derive(Clone)]
    struct Narrow<C> {
        child: C,
        cap: Option<usize>,
    }

    impl<C> Reducer for Narrow<C>
    where
        C: Reducer<Action = u64, Op = u64, State: Clone> + Clone + 'static,
    {
        type State = Vec<C::State>;
        type Action = u64;
        type Op = u64;

        fn initial(&self) -> Vec<C::State> {
            vec![self.child.initial()]
        }

        fn reduce(
            &self,
            s: &Vec<C::State>,
            a: u64,
            out: &mut EffectWriter<u64, u64>,
        ) -> Vec<C::State> {
            let frag = combine(
                |s: &Vec<C::State>| &s[0],
                |s: &mut Vec<C::State>, c: C::State| s[0] = c,
                std::convert::identity,
                |a: &u64| Some(*a),
                self.child.clone(),
                lift_out as fn(Effect<u64, u64>, &mut EffectWriter<u64, u64>),
            );
            let frag = match self.cap {
                Some(cap) => frag.with_branch_budget(cap),
                None => frag,
            };
            skeleton_infra::compose::TreeRoot::new(frag).reduce(s, a, out)
        }
    }

    // 单格测量：每臂多轮试验取**最小值**读数。并行 harness 的并发分配噪声
    // （后台线程惰性初始化等）只会把计数/峰值**抬高**，最小值 = 干净读数
    // （分配数为只增计数器，减法噪声不存在）。staged 与臂内确定，取任一轮断言。
    fn trial<R>(root: &R, tag: &str, staged_expect: usize) -> (usize, usize)
    where
        R: Reducer<Action = u64, Op = u64>,
    {
        let initial = Reducer::initial(root);
        let r = measure(root, &initial);
        assert_eq!(r.staged, staged_expect, "staged 不变量 {tag}");
        (r.peak_bytes, r.allocs)
    }

    fn min_of<R>(root: &R, tag: &str, staged_expect: usize, trials: usize) -> (usize, usize)
    where
        R: Reducer<Action = u64, Op = u64>,
    {
        let mut best = (usize::MAX, usize::MAX);
        for _ in 0..trials {
            let cur = trial(root, tag, staged_expect);
            best = (best.0.min(cur.0), best.1.min(cur.1));
        }
        best
    }

    let mut rows = String::from("cell,peak_bytes,allocs,staged\n");
    // 预热一拍（丢弃读数）：并行 harness 可能把本测试落在新鲜线程上，线程
    // 惰性初始化（TLS 等）的一次性分配会落进首个计量窗——预热后窗口干净。
    {
        let warm = Narrow {
            child: Wide {
                w: 4,
                cap: Some(4 * O),
            },
            cap: Some(4 * O),
        };
        let warm_initial = Reducer::initial(&warm);
        let _ = measure(&warm, &warm_initial);
    }
    for w in [4usize, 16, 64] {
        let need = w * O;
        let trials = 4;
        // d=2：窄层 → 宽层；d=4：三层窄层 → 宽层。二臂对比全用 min 读数。
        // 判据（修后不恶化）：预算恰界臂与无预算臂**干净分配次数严格相等**
        // （结构不变式：upto 租约不引入任何分配）；峰值留 1/16 裕量（实测
        // 干净读数差 ~100B = 计量环境噪声）。
        let none2 = Narrow {
            child: Wide { w, cap: None },
            cap: None,
        };
        let at2 = Narrow {
            child: Wide { w, cap: Some(need) },
            cap: Some(need),
        };
        let none4 = Narrow {
            child: Narrow {
                child: Narrow {
                    child: Wide { w, cap: None },
                    cap: None,
                },
                cap: None,
            },
            cap: None,
        };
        let at4 = Narrow {
            child: Narrow {
                child: Narrow {
                    child: Wide { w, cap: Some(need) },
                    cap: Some(need),
                },
                cap: Some(need),
            },
            cap: Some(need),
        };
        let (unb2, none_allocs2) = min_of(&none2, "compat_none_d2", need, trials);
        let (at2, at_allocs2) = min_of(&at2, "compat_budget_at_d2", need, trials);
        let (unb4, none_allocs4) = min_of(&none4, "compat_none_d4", need, trials);
        let (at4, at_allocs4) = min_of(&at4, "compat_budget_at_d4", need, trials);

        assert_eq!(
            at_allocs2, none_allocs2,
            "预算恰界臂干净分配次数必须与无预算臂严格相等（结构零成本判据，d2 w={w}）"
        );
        assert_eq!(
            at_allocs4, none_allocs4,
            "预算恰界臂干净分配次数必须与无预算臂严格相等（d4 w={w}）"
        );
        assert!(
            at2 <= unb2 + unb2 / 16,
            "预算恰界峰值不恶化（d2 w={w}）：{at2} vs {unb2}"
        );
        assert!(
            at4 <= unb4 + unb4 / 16,
            "预算恰界峰值不恶化（d4 w={w}）：{at4} vs {unb4}"
        );

        // 预算收紧（cap = 2 ⇒ 宽层子缓冲 2 条即溢出）：效果缓冲扩容结构性消失。
        let tight2_root = Narrow {
            child: Wide { w, cap: Some(2) },
            cap: Some(2),
        };
        let tight4_root = Narrow {
            child: Narrow {
                child: Narrow {
                    child: Wide { w, cap: Some(2) },
                    cap: Some(2),
                },
                cap: Some(2),
            },
            cap: Some(2),
        };
        let (tight2, tight_allocs2) = min_of(&tight2_root, "compat_budget_tight_d2", 0, trials);
        let (tight4, tight_allocs4) = min_of(&tight4_root, "compat_budget_tight_d4", 0, trials);

        assert!(
            tight2 < unb2 && tight4 < unb4,
            "预算收紧峰值必须低于无预算（w={w}）：tight {tight2}/{tight4} vs none {unb2}/{unb4}"
        );
        assert!(
            tight_allocs2 * 2 < none_allocs2 && tight_allocs4 * 2 < none_allocs4,
            "收紧臂效果缓冲分配必须结构性地消失（w={w}）：allocs {tight_allocs2}/{tight_allocs4} vs none {none_allocs2}/{none_allocs4}"
        );

        rows.push_str(&format!(
            "compat_none_d2_w{w},{unb2},{none_allocs2},{need}\n\
             compat_budget_at_d2_w{w},{at2},{at_allocs2},{need}\n\
             compat_budget_tight_d2_w{w},{tight2},{tight_allocs2},2\n\
             compat_none_d4_w{w},{unb4},{none_allocs4},{need}\n\
             compat_budget_at_d4_w{w},{at4},{at_allocs4},{need}\n\
             compat_budget_tight_d4_w{w},{tight4},{tight_allocs4},2\n"
        ));
    }
    println!("=== WIDTH x DEPTH MATRIX AFTER (o={O}) ===\n{rows}");
}
