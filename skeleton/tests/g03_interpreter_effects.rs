//! G03 解释器端口契约 conformance（issue#280 / DAR `docs/audit/design/G03.md`
//! §3-G03-D1/D2、§6「必须补的验证」）。
//!
//! 本文件用**最小外部 Store fixture**（实现公共 `Store`/`Reducer`/`EffectRuntime`
//! trait，不依赖 `skeleton-infra`）钉住当前签名下可执行的契约面：
//!
//! 1. Emit 由 Store 在唯一转发点直接回灌，**不经解释器**；Runtime 只见 Run/Cancel
//!    且顺序不变（G03-D1 的路由契约；类型层收窄 `InterpretableEffect` 归实现票，
//!    冻结方案见票面 #280「方案比较 B」与 DAR G03-D1）。
//! 2. 托管适配档准入拒绝（closed/overloaded/no-runtime 替形）必须进入适配器
//!    结构化计数面——可观察、不静默、不伪装已接管；核心不自动重试（G03-D2
//!    冻结语义：unit 签名下 handoff 真值在适配器结构化面，typed outcome 是
//!    票面显式延后的演进）。
//! 3. run panic = at-most-once attempt：不重试、外部结果 indeterminate；
//!    已转发前缀不重放、未转发后缀按 FIFO 续转。
//!
//! fixture 是单线程 conformance harness（FxScope 真实准入归 G34，此处以
//! `admit=false` 建模准入拒绝的最小替形）。

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use skeleton::{
    ActionSender, Effect, EffectBuf, EffectId, EffectRuntime, EffectWriter, Reducer, Store,
    Subscription,
};

/// 订阅登记表（Mutex 护搬移；回调本体在锁外执行）。
type Subs = Mutex<Vec<(u64, Box<dyn FnMut(&i64) + Send>)>>;

/// 解释器收到的效果记录（含违规收到的 Emit——断言恒为零）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Seen {
    Run {
        id: u64,
        op: u64,
    },
    Cancel {
        id: u64,
    },
    /// 契约违规形态：Emit 不应到达解释器（G03-D1）。
    EmitViolation,
}

/// 解释器故意 panic 的载荷标记。
#[derive(Debug)]
struct RuntimeInterrupted;

#[derive(Debug, Clone, PartialEq, Eq)]
enum FxAction {
    /// 纯状态迁移。
    Add(i64),
    /// 产出 [Emit(Add(n))]——Emit 回灌场景。
    EmitAdd(i64),
    /// 产出一条 Run(id=n, op=n)。
    RunOnly(u64),
    /// 产出 [Emit(Add(5)), Run(20), Cancel(20)]——路由+顺序场景。
    EmitThenRun,
    /// 产出 [Run(20, 解释时 panic), Run(21)]——at-most-once + 后缀续转场景。
    SpawnPanicFirstThen,
}

struct FxReducer;

impl Reducer for FxReducer {
    type State = i64;
    type Action = FxAction;
    type Op = u64;

    fn initial(&self) -> i64 {
        0
    }

    fn reduce(&self, state: &i64, action: FxAction, out: &mut EffectWriter<FxAction, u64>) -> i64 {
        match action {
            FxAction::Add(n) => state + n,
            FxAction::EmitAdd(n) => {
                out.push(Effect::Emit(FxAction::Add(n)));
                *state
            }
            FxAction::RunOnly(n) => {
                out.push(Effect::Run {
                    id: EffectId::new(n),
                    op: n,
                });
                *state
            }
            FxAction::EmitThenRun => {
                out.push(Effect::Emit(FxAction::Add(5)));
                out.push(Effect::Run {
                    id: EffectId::new(20),
                    op: 20,
                });
                out.push(Effect::Cancel {
                    id: EffectId::new(20),
                });
                *state
            }
            FxAction::SpawnPanicFirstThen => {
                out.push(Effect::Run {
                    id: EffectId::new(20),
                    op: 20,
                });
                out.push(Effect::Run {
                    id: EffectId::new(21),
                    op: 21,
                });
                *state
            }
        }
    }
}

/// 解释器 fixture，双形态一体：
/// - 同步档（`admit = true`）：立即解释，记录 `seen`；
/// - 托管档替形（`admit = false`）：准入恒拒（scope closed/容量拒/无 runtime 的
///   最小替形）——按单元签名正常返回，拒绝落进自身结构化计数面。
struct FxRuntime {
    seen: Vec<Seen>,
    /// 对该 id 的 Run：解释时 panic。
    panic_on: Option<u64>,
    /// 准入闸（托管档替形）。
    admit: bool,
    /// 结构化计数面：准入接受/拒绝（托管档读侧）。
    accepted: Vec<u64>,
    rejected: u64,
}

// 手写 Default：admit 语义缺省为「准入放行」（derive 会给 false）。
impl Default for FxRuntime {
    fn default() -> Self {
        Self {
            seen: Vec::new(),
            panic_on: None,
            admit: true,
            accepted: Vec::new(),
            rejected: 0,
        }
    }
}

impl EffectRuntime<FxAction, u64> for FxRuntime {
    fn run(&mut self, effect: Effect<FxAction, u64>, _back: &ActionSender<FxAction>) {
        match effect {
            Effect::Run { id, op } => {
                if !self.admit {
                    // 准入拒绝：可观察（结构化计数），不执行、不伪装已接管、不
                    // panic——核心不自动重试，拒绝真相在适配器自己的面。
                    self.rejected += 1;
                    return;
                }
                if self.panic_on == Some(id.get()) {
                    std::panic::panic_any(RuntimeInterrupted);
                }
                self.seen.push(Seen::Run { id: id.get(), op });
                self.accepted.push(id.get());
            }
            Effect::Emit(_) => self.seen.push(Seen::EmitViolation),
            Effect::Cancel { id } => {
                // 托管档：取消请求同样经准入；同步档记录。
                if self.admit {
                    self.seen.push(Seen::Cancel { id: id.get() });
                } else {
                    self.rejected += 1;
                }
            }
            _ => unreachable!("Effect 词表当前仅三变体"),
        }
    }
}

struct FxShared {
    reducer: FxReducer,
    state: Mutex<i64>,
    staged: Mutex<EffectBuf<FxAction, u64>>,
    pending: Mutex<VecDeque<Effect<FxAction, u64>>>,
    runtime: Mutex<FxRuntime>,
    work: Mutex<VecDeque<FxAction>>,
    subs: Subs,
    next_sub_id: AtomicU64,
    closed: AtomicBool,
    runtime_panics: AtomicU64,
}

/// 最小外部 Store fixture：Emit 分流 + handoff 语义的可执行形态。
struct FxStore {
    core: Arc<FxShared>,
    sender: ActionSender<FxAction>,
}

impl Default for FxStore {
    fn default() -> Self {
        Self::new()
    }
}

impl FxStore {
    fn new() -> Self {
        Self::with_runtime(FxRuntime::default())
    }

    fn with_runtime(runtime: FxRuntime) -> Self {
        let core = Arc::new(FxShared {
            reducer: FxReducer,
            state: Mutex::new(0),
            staged: Mutex::new(EffectBuf::new()),
            pending: Mutex::new(VecDeque::new()),
            runtime: Mutex::new(runtime),
            work: Mutex::new(VecDeque::new()),
            subs: Mutex::new(Vec::new()),
            next_sub_id: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            runtime_panics: AtomicU64::new(0),
        });
        let weak = Arc::downgrade(&core);
        let sender = ActionSender::new(move |a: FxAction| match weak.upgrade() {
            Some(core) if !core.closed.load(Ordering::SeqCst) => {
                core.work.lock().expect("work").push_back(a);
                true
            }
            _ => false,
        });
        let store = Self { core, sender };
        let initial = store.core.reducer.initial();
        *store.core.state.lock().expect("state") = initial;
        store
    }

    /// 托管档替形（准入恒拒）。
    fn with_closed_admission() -> Self {
        Self::with_runtime(FxRuntime {
            admit: false,
            ..FxRuntime::default()
        })
    }

    /// 同步档替形（对该 id 的 Run 解释时 panic）。
    fn with_panic_on(id: u64) -> Self {
        Self::with_runtime(FxRuntime {
            panic_on: Some(id),
            ..FxRuntime::default()
        })
    }

    // ---- 读侧 ----

    fn runtime_seen(&self) -> Vec<Seen> {
        self.core.runtime.lock().expect("runtime").seen.clone()
    }

    fn accepted_ids(&self) -> Vec<u64> {
        self.core.runtime.lock().expect("runtime").accepted.clone()
    }

    fn rejected_count(&self) -> u64 {
        self.core.runtime.lock().expect("runtime").rejected
    }

    fn runtime_panic_count(&self) -> u64 {
        self.core.runtime_panics.load(Ordering::SeqCst)
    }

    // ---- 管线（与 g01 fixture 同构，精简掉预算/判别力通道）----

    fn enqueue(&self, action: FxAction) {
        self.core.work.lock().expect("work").push_back(action);
    }

    fn drain(&self) {
        loop {
            let next = self.core.work.lock().expect("work").pop_front();
            let Some(action) = next else { break };
            if self.core.closed.load(Ordering::SeqCst) {
                continue;
            }
            self.process(action);
        }
    }

    fn process(&self, action: FxAction) {
        let core = &*self.core;
        let mut staged = std::mem::take(&mut *core.staged.lock().expect("staged"));
        staged.clear();
        let current = *core.state.lock().expect("state");
        let reduced = catch_unwind(AssertUnwindSafe(|| {
            core.reducer
                .reduce(&current, action, &mut EffectWriter::from(&mut staged))
        }));
        match reduced {
            Ok(next) => {
                // 提交点：整段并入 pending（先于状态发布）。
                {
                    let mut pending = core.pending.lock().expect("pending");
                    while let Some(e) = staged.pop_front() {
                        pending.push_back(e);
                    }
                }
                staged.clear();
                *core.staged.lock().expect("staged") = staged;
                *core.state.lock().expect("state") = next;
                self.forward_pending();
                self.notify(&next);
            }
            Err(payload) => {
                staged.clear();
                *core.staged.lock().expect("staged") = staged;
                resume_unwind(payload);
            }
        }
    }

    fn forward_pending(&self) {
        loop {
            let effect = self.core.pending.lock().expect("pending").pop_front();
            let Some(effect) = effect else { break };
            match effect {
                Effect::Emit(a) => {
                    // G03-D1 唯一转发点分流：Emit 由 store 核心直接回灌入队。
                    self.enqueue(a);
                }
                run_or_cancel => {
                    let mut runtime =
                        std::mem::take(&mut *self.core.runtime.lock().expect("runtime"));
                    let ran = catch_unwind(AssertUnwindSafe(|| {
                        runtime.run(run_or_cancel, &self.sender)
                    }));
                    // 先归还解释器再处理 panic（panic 零毒化）。
                    *self.core.runtime.lock().expect("runtime") = runtime;
                    if ran.is_err() {
                        // at-most-once attempt：不重试；本拍停止转发，未转发后缀
                        // 留 pending（下一拍续转），已转发前缀不重放。
                        self.core.runtime_panics.fetch_add(1, Ordering::SeqCst);
                        break;
                    }
                }
            }
        }
    }

    fn notify(&self, state: &i64) {
        let mut subs = self.core.subs.lock().expect("subs");
        for (_, cb) in subs.iter_mut() {
            cb(state);
        }
    }
}

impl Store for FxStore {
    type State = i64;
    type Action = FxAction;
    type Op = u64;

    fn dispatch(&self, action: FxAction) {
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

    fn sender(&self) -> ActionSender<FxAction> {
        self.sender.clone()
    }

    fn close(&self) {
        self.core.closed.store(true, Ordering::SeqCst);
    }

    fn is_closed(&self) -> bool {
        self.core.closed.load(Ordering::SeqCst)
    }
}

/// DAR §6.2：Store conformance——Emit 由 Store 回灌，Runtime 只看到 Run/Cancel，
/// 且 Run/Cancel 顺序不变；Emit 的派生 action 已被 reduce（状态推进）。
#[test]
fn emit_is_loopbacked_by_store_runtime_sees_only_run_cancel_in_order() {
    let store = FxStore::new();
    // reducer 输出 [Emit(Add(5)), Run(20), Cancel(20)]。
    store.dispatch(FxAction::EmitThenRun);
    assert_eq!(
        *store.snapshot(),
        5,
        "Emit 已由 store 回灌 reduce（状态推进）"
    );
    assert_eq!(
        store.runtime_seen(),
        vec![Seen::Run { id: 20, op: 20 }, Seen::Cancel { id: 20 },],
        "Runtime 只见 Run/Cancel 且写入序 = 转发序，实际 {:?}",
        store.runtime_seen()
    );
}

/// DAR §6.2 补面：纯 Emit 拍解释器零记录（Emit 处理不触碰解释器）。
#[test]
fn pure_emit_dispatch_never_touches_runtime() {
    let store = FxStore::new();
    store.dispatch(FxAction::EmitAdd(3));
    assert_eq!(*store.snapshot(), 3);
    assert!(store.runtime_seen().is_empty(), "纯 Emit 拍解释器零记录");
}

/// DAR §6.5 / 票面 P1-B：托管适配档准入拒绝必须可观察——run 按单元签名正常
/// 返回（handoff 真值在适配器结构化计数面），拒绝不执行、不静默、不伪装已接管；
/// 后续拍不受影响（handoff 不楔死 store）；核心不自动重试。
#[test]
fn managed_adapter_rejection_is_observable_not_silent() {
    let store = FxStore::with_closed_admission();
    store.dispatch(FxAction::RunOnly(30));
    assert_eq!(store.rejected_count(), 1, "准入拒绝进入结构化计数面");
    assert!(store.accepted_ids().is_empty(), "拒绝的效果未被执行");
    assert!(store.runtime_seen().is_empty(), "拒绝的效果未进解释器记录");
    assert_eq!(*store.snapshot(), 0, "拒绝不是状态迁移失败（store 不楔死）");
    // 后续拍照常推进。
    store.dispatch(FxAction::Add(2));
    assert_eq!(*store.snapshot(), 2);
}

/// DAR §6.6 / 票面 P1-B：run panic = at-most-once attempt（不重试）；
/// 已转发前缀不重放；未转发后缀按 FIFO 续转。
#[test]
fn run_panic_is_at_most_once_attempt_with_suffix_continuation() {
    let store = FxStore::with_panic_on(20);
    // 前缀：Run(10) 正常转发。
    store.dispatch(FxAction::RunOnly(10));
    // 拍2：Run(20) 解释 panic（至多一次尝试），Run(21) 留后缀。
    store.dispatch(FxAction::SpawnPanicFirstThen);
    assert_eq!(store.runtime_panic_count(), 1);
    // 拍3：健康拍续转后缀。
    store.dispatch(FxAction::RunOnly(99));
    assert_eq!(
        store.runtime_seen(),
        vec![
            Seen::Run { id: 10, op: 10 },
            Seen::Run { id: 21, op: 21 },
            Seen::Run { id: 99, op: 99 },
        ],
        "每个效果恰好一次：panic 的 20 不重试，前缀 10 不重放，实际 {:?}",
        store.runtime_seen()
    );
    assert_eq!(
        store.runtime_panic_count(),
        1,
        "后续拍不重试 panic 的效果（at-most-once attempt）"
    );
    assert_eq!(store.accepted_ids(), vec![10, 21, 99]);
}
