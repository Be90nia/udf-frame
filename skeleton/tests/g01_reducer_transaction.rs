//! G01 reducer 事务契约 conformance（issue#278 / DAR `docs/audit/design/G01.md`
//! §3-G01-D1/D4「拟冻结文本」）。
//!
//! 票面 P0：reducer 双输出（返回值 next_state + `EffectBuf` staging）的提交边界
//! 必须成为**跨 Store** 可执行契约。本文件用**最小外部 Store fixture**（实现公共
//! `Store`/`Reducer`/`EffectRuntime` trait，不依赖 `skeleton-infra`，非 SyncStore
//! 私有测试自证）逐条验证冻结要求：
//!
//! 1. 每次 reducer 调用独立 staging；正常返回前 effects 不被解释/外泄为 committed；
//! 2. 预算（本段条数上限）拒绝 = 全有或全无：不发布 next_state、零转发；
//! 3. reducer panic：本次 staging 整段作废、next_state 不发布、panic 传播到
//!    dispatch 调用点（fail-visible），已提交 pending 后缀原样留存；
//! 4. 解释器 panic：已转发前缀不重放、未转发后缀按 FIFO 续转（票面 conformance
//!    第 3 条的续转面）；
//! 5. initial/Restore 装配矩阵：`Empty`/`FromInitial` 恰调 initial 一次、
//!    `FromSnapshot` 零调、重放不逐条重建 initial（G01-D4 可执行形态）。
//!
//! `discrimination_*` 两测试把同一探针打在**故意违反协议**的 fixture 上
//! （`Protocol::Sloppy`），证明上述断言非恒真（mutation 判别力：契约违反可观测）。
//!
//! fixture 是单线程 conformance harness：并发准入/停放/回执/审计归 G32 面，不在
//! 本单范围；事务语义对照参考实现 `skeleton-infra/src/runtime.rs` 排空环的
//! staged/pending 两段式（issue#44）逐条同构——reducer/解释器运行期间不持任何
//! 内部锁（缓冲 `mem::take` 出锁外运行），panic 不毒化任何锁。

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use skeleton::{
    ActionSender, Effect, EffectBuf, EffectId, EffectRuntime, EffectWriter, Reducer, Restore,
    Store, Subscription,
};

/// reducer 故意 panic 的载荷标记（测试断言传播的正是本 fixture 的 panic）。
#[derive(Debug)]
struct ReducerInterrupted;

/// 解释器故意 panic 的载荷标记。
#[derive(Debug)]
struct RuntimeInterrupted;

/// Action 词表：每种形态钉死一个票面场景。
#[derive(Debug, Clone, PartialEq, Eq)]
enum TxAction {
    /// 纯状态迁移（零效果）。
    Add(i64),
    /// 产出一条 `Emit(Add(n))`——Emit 回灌环场景。
    EmitAdd(i64),
    /// 写入两条 Run 后 panic——票面 P0 场景 1（≥2 条 effect 后 panic）。
    Spawn2ThenPanic,
    /// 写入 `n` 条 Run（id = 10+i，op = i）——预算场景。
    Spawn(u64),
    /// 写入一条「解释时 panic」的 Run(id=70) + 一条正常 Run(id=71)——后缀续转场景。
    SpawnPanicFirstThen,
}

/// State = `i64`；Op = `u64`（效果载荷 = 语义 id，断言按值比对）。
struct TxReducer;

impl Reducer for TxReducer {
    type State = i64;
    type Action = TxAction;
    type Op = u64;

    /// 确定性常量初值：无时钟/随机/环境/全局可变状态读取（G01-D4 契约形状）。
    fn initial(&self) -> i64 {
        100
    }

    fn reduce(&self, state: &i64, action: TxAction, out: &mut EffectWriter<TxAction, u64>) -> i64 {
        match action {
            TxAction::Add(n) => state + n,
            TxAction::EmitAdd(n) => {
                out.push(Effect::Emit(TxAction::Add(n)));
                *state
            }
            TxAction::Spawn2ThenPanic => {
                out.push(Effect::Run {
                    id: EffectId::new(1),
                    op: 1,
                });
                out.push(Effect::Run {
                    id: EffectId::new(2),
                    op: 2,
                });
                std::panic::panic_any(ReducerInterrupted);
            }
            TxAction::Spawn(n) => {
                for i in 1..=n {
                    out.push(Effect::Run {
                        id: EffectId::new(10 + i),
                        op: i,
                    });
                }
                state + n as i64
            }
            TxAction::SpawnPanicFirstThen => {
                out.push(Effect::Run {
                    id: EffectId::new(70),
                    op: 70,
                });
                out.push(Effect::Run {
                    id: EffectId::new(71),
                    op: 71,
                });
                *state
            }
        }
    }
}

/// 解释器收到的效果记录（含**违规**收到的 Emit——断言它恒为零）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Run {
        id: u64,
        op: u64,
    },
    Cancel {
        id: u64,
    },
    /// 契约违规形态：Emit 不经解释器（G03-D1；记录以便断言为零）。
    EmitViolation,
}

#[derive(Default)]
struct TxRuntime {
    seen: Vec<Seen>,
    /// 对该 id 的 Run：解释时 panic（at-most-once attempt 场景）。
    panic_on: Option<u64>,
}

impl EffectRuntime<TxAction, u64> for TxRuntime {
    fn run(&mut self, effect: Effect<TxAction, u64>, _back: &ActionSender<TxAction>) {
        match effect {
            Effect::Emit(_) => self.seen.push(Seen::EmitViolation),
            Effect::Run { id, op } => {
                if self.panic_on == Some(id.get()) {
                    std::panic::panic_any(RuntimeInterrupted);
                }
                self.seen.push(Seen::Run { id: id.get(), op });
            }
            Effect::Cancel { id } => self.seen.push(Seen::Cancel { id: id.get() }),
            _ => unreachable!("Effect 词表当前仅三变体"),
        }
    }
}

/// 协议模式：`Conformant` 按冻结契约；`Sloppy` 故意违反（判别力对照）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Protocol {
    Conformant,
    Sloppy,
}

/// 订阅登记表（Mutex 护搬移；回调本体在锁外执行）。
type Subs = Mutex<Vec<(u64, Box<dyn FnMut(&i64) + Send>)>>;

/// 全部共享态 Sync 化（Mutex/Atomic）：订阅票据与 sender 闭包需要 `Send` 捕获。
/// 锁只护搬移，用户代码（reducer/解释器/回调）一律在锁外运行。
struct TxShared {
    reducer: TxReducer,
    protocol: Protocol,
    /// 本段条数预算（每次 reduce 入口重设——禁沿用上一拍）。
    segment_budget: usize,
    state: Mutex<i64>,
    staged: Mutex<EffectBuf<TxAction, u64>>,
    /// 已提交待转发的效果后缀（跨 action 存活，全局 FIFO）。
    pending: Mutex<VecDeque<Effect<TxAction, u64>>>,
    runtime: Mutex<TxRuntime>,
    /// 待处理 action 队列（dispatch 与 Emit 回灌共用；Emit = 纯入队，不递归）。
    work: Mutex<VecDeque<TxAction>>,
    subs: Subs,
    next_sub_id: AtomicU64,
    closed: AtomicBool,
    reducer_panics: AtomicU64,
    budget_rejects: AtomicU64,
    runtime_panics: AtomicU64,
    initial_calls: AtomicU32,
}

impl TxShared {
    /// 调 initial 并计数（唯一调用点，装配矩阵按此审计）。
    fn call_initial(&self) -> i64 {
        self.initial_calls.fetch_add(1, Ordering::SeqCst);
        self.reducer.initial()
    }
}

/// 最小外部 Store fixture：事务契约的实现形态（对照 SyncStore 排空环同构精简）。
struct TxStore {
    core: Arc<TxShared>,
    /// 回灌句柄（解释器 `back`）；闭包持 Weak 接线，不构成引用环。
    sender: ActionSender<TxAction>,
}

impl TxStore {
    /// 按 Restore 三态装配（G01-D4 矩阵的可执行形态）。
    fn assembled(restore: Restore<TxAction, i64>) -> Self {
        Self::assembled_in(Protocol::Conformant, restore, 64)
    }

    /// 同 [`Self::assembled`]，但解释器对 `id` 的 Run 解释时 panic（后缀续转场景）。
    fn assembled_with_panic_on(id: u64) -> Self {
        let store = Self::assembled(Restore::Empty);
        store.core.runtime.lock().expect("runtime").panic_on = Some(id);
        store
    }

    fn assembled_in(protocol: Protocol, restore: Restore<TxAction, i64>, budget: usize) -> Self {
        let core = Arc::new(TxShared {
            reducer: TxReducer,
            protocol,
            segment_budget: budget,
            state: Mutex::new(0),
            staged: Mutex::new(EffectBuf::new()),
            pending: Mutex::new(VecDeque::new()),
            runtime: Mutex::new(TxRuntime::default()),
            work: Mutex::new(VecDeque::new()),
            subs: Mutex::new(Vec::new()),
            next_sub_id: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            reducer_panics: AtomicU64::new(0),
            budget_rejects: AtomicU64::new(0),
            runtime_panics: AtomicU64::new(0),
            initial_calls: AtomicU32::new(0),
        });
        // sender 闭包持 Weak 接线（纯准入：只入队不夺排空权；本 fixture 的排空由
        // `dispatch` 驱动——回灌排空语义归 G32 面，不在本单 conformance 范围）。
        let weak = Arc::downgrade(&core);
        let sender = ActionSender::new(move |a: TxAction| match weak.upgrade() {
            Some(core) if !core.closed.load(Ordering::SeqCst) => {
                core.work.lock().expect("work").push_back(a);
                true
            }
            _ => false,
        });
        let store = Self { core, sender };
        match restore {
            Restore::Empty => {
                // 恰调 initial 一次，零 apply。
                let s = store.core.call_initial();
                *store.core.state.lock().expect("state") = s;
            }
            Restore::FromInitial(actions) => {
                let s = store.core.call_initial();
                *store.core.state.lock().expect("state") = s;
                // 重放经 store 逐条 dispatch（效果环照常运转）——不逐条重建 initial。
                for a in actions {
                    store.dispatch(a);
                }
            }
            Restore::FromSnapshot(snapshot, actions) => {
                // 快照直取：不调用 initial。
                *store.core.state.lock().expect("state") = snapshot;
                for a in actions {
                    store.dispatch(a);
                }
            }
            other => unreachable!("Restore 词表当前仅三态，遇到 {other:?}"),
        }
        store
    }

    // ---- 读侧（conformance 断言面）----

    fn runtime_seen(&self) -> Vec<Seen> {
        self.core.runtime.lock().expect("runtime").seen.clone()
    }

    fn reducer_panic_count(&self) -> u64 {
        self.core.reducer_panics.load(Ordering::SeqCst)
    }

    fn budget_reject_count(&self) -> u64 {
        self.core.budget_rejects.load(Ordering::SeqCst)
    }

    fn runtime_panic_count(&self) -> u64 {
        self.core.runtime_panics.load(Ordering::SeqCst)
    }

    fn initial_call_count(&self) -> u32 {
        self.core.initial_calls.load(Ordering::SeqCst)
    }

    // ---- 事务管线（Store::dispatch 的实现核）----

    fn enqueue(&self, action: TxAction) {
        self.core.work.lock().expect("work").push_back(action);
    }

    fn drain(&self) {
        loop {
            let next = self.core.work.lock().expect("work").pop_front();
            let Some(action) = next else { break };
            if self.core.closed.load(Ordering::SeqCst) {
                continue; // 闭门：排空环只消费已入队残留（契约④：dispatch no-op）
            }
            self.process(action);
        }
    }

    fn process(&self, action: TxAction) {
        enum Step {
            Committed(i64),
            BudgetRejected,
        }
        let core = &*self.core;
        // 规则1：本段独立 staging——入口清零 + 重设本段上限（禁沿用上一拍）。
        // 缓冲 `mem::take` 出锁外：reducer 运行期间不持任何内部锁（panic 零毒化）。
        let mut staged = std::mem::take(&mut *core.staged.lock().expect("staged"));
        staged.clear();
        staged.set_effect_cap(core.segment_budget);
        let current = *core.state.lock().expect("state");
        let reduced = catch_unwind(AssertUnwindSafe(|| {
            core.reducer
                .reduce(&current, action, &mut EffectWriter::from(&mut staged))
        }));
        match reduced {
            Ok(next) => {
                let step = if staged.overflowed() {
                    match core.protocol {
                        Protocol::Conformant => {
                            // 规则3（全有或全无）：整段作废——不发布、零转发。
                            // 已写入 staged 的前 k 条同样不算数。
                            staged.clear();
                            core.budget_rejects.fetch_add(1, Ordering::SeqCst);
                            Step::BudgetRejected
                        }
                        // 判别力对照：违规实现照常提交 = 「部分提交」分裂结局。
                        Protocol::Sloppy => {
                            Self::commit_staged(&mut staged, core);
                            Step::Committed(next)
                        }
                    }
                } else {
                    // 规则4：整段并入 pending——提交点先于状态发布（对照 SyncStore）。
                    Self::commit_staged(&mut staged, core);
                    Step::Committed(next)
                };
                *core.staged.lock().expect("staged") = staged;
                match step {
                    Step::Committed(next) => {
                        *core.state.lock().expect("state") = next;
                        self.forward_pending();
                        self.notify(&next);
                    }
                    Step::BudgetRejected => {}
                }
            }
            Err(payload) => {
                match core.protocol {
                    Protocol::Conformant => {
                        // 规则5：本次 staging 整段作废、next_state 不发布；
                        // panic 传播到 dispatch 调用点（fail-visible，传播语义不变）。
                        staged.clear();
                        *core.staged.lock().expect("staged") = staged;
                        core.reducer_panics.fetch_add(1, Ordering::SeqCst);
                        resume_unwind(payload);
                    }
                    // 判别力对照：违规实现把 panic 拍的 staged 效果照常执行
                    // = 「effect 已发生、state 未提交」分裂结局。
                    Protocol::Sloppy => {
                        let mut leaked = Vec::new();
                        while let Some(e) = staged.pop_front() {
                            leaked.push(e);
                        }
                        *core.staged.lock().expect("staged") = staged;
                        self.execute_all(leaked);
                        core.reducer_panics.fetch_add(1, Ordering::SeqCst);
                        resume_unwind(payload);
                    }
                }
            }
        }
    }

    /// 提交点：staged 整段并入 pending（原子：无部分并入路径）。
    /// 框架侧路径：这里持有真实 [`EffectBuf`]（写侧能力权威），借出 writer 的
    /// 只有 reduce 调用点（#279）。
    fn commit_staged(staged: &mut EffectBuf<TxAction, u64>, core: &TxShared) {
        let mut pending = core.pending.lock().expect("pending");
        while let Some(e) = staged.pop_front() {
            pending.push_back(e);
        }
        staged.clear();
    }

    /// 转发环：Emit 由 store 核心直接回灌入队（不经解释器）；Run/Cancel 交解释器。
    /// 解释器 panic：该效果至多一次尝试（不重试、不谎称未执行），已转发前缀不重放，
    /// 未转发后缀原地留 pending（下一拍续转），本拍停止转发。
    fn forward_pending(&self) {
        loop {
            let effect = self.core.pending.lock().expect("pending").pop_front();
            let Some(effect) = effect else { break };
            match effect {
                Effect::Emit(a) => {
                    // Emit 由 store 核心直接回灌入队（不经解释器）。
                    self.enqueue(a);
                }
                run_or_cancel => {
                    // 解释器 panic：该效果至多一次尝试（不重试、不谎称未执行），
                    // 本拍停止转发——未转发后缀原地留 pending（下一拍续转），
                    // 已转发前缀不重放。
                    if self.run_on_runtime(run_or_cancel) {
                        break;
                    }
                }
            }
        }
    }

    /// 单条解释（锁外运行）。panic 时计数并留痕，效果已消费（至多一次尝试）；
    /// 返回是否 panic。
    fn run_on_runtime(&self, effect: Effect<TxAction, u64>) -> bool {
        let mut runtime = std::mem::take(&mut *self.core.runtime.lock().expect("runtime"));
        let ran = catch_unwind(AssertUnwindSafe(|| runtime.run(effect, &self.sender)));
        // 先归还解释器再处理 panic（锁外运行，panic 零毒化）。
        *self.core.runtime.lock().expect("runtime") = runtime;
        let panicked = ran.is_err();
        if panicked {
            self.core.runtime_panics.fetch_add(1, Ordering::SeqCst);
        }
        panicked
    }

    /// 判别力对照专用：绕过事务管线直接执行（Sloppy 模式的违规通道）。
    fn execute_all(&self, effects: Vec<Effect<TxAction, u64>>) {
        for effect in effects {
            let mut runtime = std::mem::take(&mut *self.core.runtime.lock().expect("runtime"));
            let _ = catch_unwind(AssertUnwindSafe(|| runtime.run(effect, &self.sender)));
            *self.core.runtime.lock().expect("runtime") = runtime;
        }
    }

    fn notify(&self, state: &i64) {
        let mut subs = self.core.subs.lock().expect("subs");
        for (_, cb) in subs.iter_mut() {
            cb(state);
        }
    }
}

impl Store for TxStore {
    type State = i64;
    type Action = TxAction;
    type Op = u64;

    fn dispatch(&self, action: TxAction) {
        self.enqueue(action);
        self.drain();
    }

    fn snapshot(&self) -> Arc<i64> {
        Arc::new(*self.core.state.lock().expect("state"))
    }

    fn subscribe(&self, f: impl FnMut(&i64) + Send + 'static) -> Subscription<i64> {
        let id = self.core.next_sub_id.fetch_add(1, Ordering::SeqCst);
        self.core.subs.lock().expect("subs").push((id, Box::new(f)));
        let weak = Arc::downgrade(&self.core);
        Subscription::new(move || {
            if let Some(core) = weak.upgrade() {
                core.subs
                    .lock()
                    .expect("subs")
                    .retain(|(sid, _)| *sid != id);
            }
        })
    }

    fn sender(&self) -> ActionSender<TxAction> {
        self.sender.clone()
    }

    fn close(&self) {
        self.core.closed.store(true, Ordering::SeqCst);
    }

    fn is_closed(&self) -> bool {
        self.core.closed.load(Ordering::SeqCst)
    }
}

// ---- conformance：票面「必须补的 conformance tests」逐条 ----

/// 票面第 1 条：reducer 写入 ≥2 条 effect 后 panic ⇒ 零条被执行、state 保持旧值、
/// panic 传播到 dispatch 调用点；实例恢复后下一拍正常工作。
#[test]
fn conformance_reducer_panic_executes_zero_effects_and_keeps_state() {
    let store = TxStore::assembled(Restore::Empty);
    let err = catch_unwind(AssertUnwindSafe(|| {
        store.dispatch(TxAction::Spawn2ThenPanic)
    }))
    .expect_err("reducer panic 必须传播到 dispatch 调用点（fail-visible）");
    assert!(err.downcast_ref::<ReducerInterrupted>().is_some());
    assert!(
        store.runtime_seen().is_empty(),
        "panic 拍的 staged 效果零执行，实际 {:?}",
        store.runtime_seen()
    );
    assert_eq!(*store.snapshot(), 100, "next_state 不发布");
    assert_eq!(store.reducer_panic_count(), 1);
    // 恢复：下一拍正常提交（staged 不串味、后缀无残留）。
    store.dispatch(TxAction::Add(3));
    assert_eq!(*store.snapshot(), 103);
    assert!(store.runtime_seen().is_empty());
}

/// 票面第 2 条：reducer 正常返回但 effect budget 超限 ⇒ state/effects 均不提交
/// （全有或全无——已写入 staged 的前 k 条同样不算数）。
#[test]
fn conformance_budget_reject_commits_neither_state_nor_effects() {
    // 本段预算 2：reducer 写 3 条，第 3 条 push 被拒并置溢出标志。
    let store = TxStore::assembled_in(Protocol::Conformant, Restore::Empty, 2);
    store.dispatch(TxAction::Spawn(3));
    assert_eq!(*store.snapshot(), 100, "预算拒绝不发布 next_state");
    assert!(
        store.runtime_seen().is_empty(),
        "预算拒绝零转发（含已入 staged 的 2 条），实际 {:?}",
        store.runtime_seen()
    );
    assert_eq!(store.budget_reject_count(), 1, "拒绝显形（专属计数）");
    // 拒绝不留残渣：预算内下一拍正常提交。
    store.dispatch(TxAction::Spawn(1));
    assert_eq!(*store.snapshot(), 101);
    assert_eq!(store.runtime_seen(), vec![Seen::Run { id: 11, op: 1 }]);
}

/// 票面第 3 条：前一 action 已提交 pending 后缀（解释器 panic 中断转发所致），
/// 后一 action reducer panic ⇒ 前一后缀仍可续转，已转发前缀不重放。
#[test]
fn conformance_committed_suffix_survives_later_reducer_panic() {
    let store = TxStore::assembled_with_panic_on(70);
    // 拍1：Run(70) 解释 panic（前缀止步），Run(71) 留 pending 后缀。
    store.dispatch(TxAction::SpawnPanicFirstThen);
    assert_eq!(store.runtime_panic_count(), 1);
    assert_eq!(*store.snapshot(), 100);
    // 拍2：reducer panic——不得清空前拍已提交后缀（禁无差别清空）。
    let caught = catch_unwind(AssertUnwindSafe(|| {
        store.dispatch(TxAction::Spawn2ThenPanic)
    }));
    assert!(caught.is_err(), "reducer panic 传播");
    assert_eq!(*store.snapshot(), 100);
    assert_eq!(store.reducer_panic_count(), 1);
    // 拍3：后缀续转——71 恰好一次；前缀 70 不重放（重试会再次 panic 计数）。
    store.dispatch(TxAction::Add(0));
    assert_eq!(store.runtime_seen(), vec![Seen::Run { id: 71, op: 71 }]);
    assert_eq!(store.runtime_panic_count(), 1, "已转发前缀不重放");
}

/// 票面第 4 条（+G01-D4）：同一语义由最小外部 Store fixture 验证 + initial/Restore
/// 调用矩阵——Empty/FromInitial 恰一次，FromSnapshot 零调，重放不逐条重建 initial。
#[test]
fn conformance_restore_matrix_initial_call_counts() {
    // Empty：恰调 initial 一次，零 apply。
    let empty = TxStore::assembled(Restore::Empty);
    assert_eq!(empty.initial_call_count(), 1);
    assert_eq!(*empty.snapshot(), 100);
    assert!(empty.runtime_seen().is_empty());
    // FromInitial：恰调一次；重放走 store 效果环（Emit 派生动作再生），
    // 不逐条重建 initial。100 +1 → Emit 回灌 +5 → +2 = 108。
    let from_initial = TxStore::assembled(Restore::FromInitial(vec![
        TxAction::Add(1),
        TxAction::EmitAdd(5),
        TxAction::Add(2),
    ]));
    assert_eq!(from_initial.initial_call_count(), 1, "重放不重建 initial");
    assert_eq!(*from_initial.snapshot(), 108);
    // FromSnapshot：零调 initial（快照直取），增量照常经效果环 apply。
    let from_snapshot = TxStore::assembled(Restore::FromSnapshot(500, vec![TxAction::Add(7)]));
    assert_eq!(
        from_snapshot.initial_call_count(),
        0,
        "快照路径绕过 initial"
    );
    assert_eq!(*from_snapshot.snapshot(), 507);
}

// ---- mutation 判别力：同一探针打违规 fixture，契约违反可观测 ----

/// 违规形态 A：panic 拍的 staged 效果照常执行（「effect 已发生、state 未提交」分裂）。
#[test]
fn discrimination_sloppy_store_executes_panicked_reduction_effects() {
    let store = TxStore::assembled_in(Protocol::Sloppy, Restore::Empty, 64);
    let err = catch_unwind(AssertUnwindSafe(|| {
        store.dispatch(TxAction::Spawn2ThenPanic)
    }))
    .expect_err("panic 照常传播");
    assert!(err.downcast_ref::<ReducerInterrupted>().is_some());
    assert_eq!(
        store.runtime_seen().len(),
        2,
        "违规实现的执行分裂被同一探针抓到：{:?}",
        store.runtime_seen()
    );
    assert_eq!(*store.snapshot(), 100, "state 未提交——分裂结局成立");
}

/// 违规形态 B：预算超限仍部分提交（state 发布 + 已入 staged 的 2 条被转发）。
#[test]
fn discrimination_sloppy_store_partially_commits_on_budget() {
    let store = TxStore::assembled_in(Protocol::Sloppy, Restore::Empty, 2);
    store.dispatch(TxAction::Spawn(3));
    assert_eq!(
        *store.snapshot(),
        103,
        "违规实现的 state 部分提交被同一探针抓到"
    );
    assert_eq!(
        store.runtime_seen().len(),
        2,
        "staged 已收的 2 条被照常转发"
    );
    assert_eq!(store.budget_reject_count(), 0, "违规实现无拒绝显形");
}
