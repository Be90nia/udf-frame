//! 测试替身域：脚本化解释器 + TestStore 验收面——逻辑层零 IO 全测 + panic/挂起面注入。
//!
//! feature 门 `testing`（连带启用 `runtime`/`tokio` 底座）。绑契约 trait
//! `EffectRuntime`/`ActionSender`/`Effect` 与实现 `SyncStore`（单向依赖 infra 内
//! runtime→skeleton 契约）。
//!
//! 实现注记（其余签名/行为与契约对齐）：
//! ① `skeleton` 依赖走 `runtime` feature 门（`runtime = ["dep:skeleton"]`），
//!    `testing` 连带启用——守「零三方依赖」cargo tree 证明
//!    （同 fx.rs 先例：引用核心类型的域才引核心依赖）。
//! ② 测试构建（cfg(test)）私有留存 `Spawned` 句柄：「scope join=
//!    Panicked(msg)」测试要求可 join 的任务句柄，而 `run()` 不外借句柄——
//!    采用方构建不含此字段，struct 公开面不变。**任务终局的公共能力是
//!    `FxScope` 级**（G35-D2）：`shutdown()`/`shutdown_timeout()` 返回
//!    `ShutdownReport`（completed/cancelled/panicked/failed/still_running
//!    五桶归集）；单任务 join 非公共能力，外部测试以 scope 报告为统一终局
//!    （集成证据 tests/g35_scripted_runtime_strict.rs）。
//! ③ scope 关闸时 spawn 失败 → `expect` fail-fast（crate 纪律
//!    「禁静默丢弃 future」，测试替身里 fail-fast 即最清晰的失败信号）。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use skeleton::{ActionSender, Effect, EffectId, EffectRuntime, Infallible, Reducer, Store};

use crate::fx::FxScope;
#[cfg(test)]
use crate::fx::Spawned;
use crate::runtime::{SyncStore, lock};

/// 脚本步：`run` 每次出队一步（FIFO），行为完全由脚本驱动、与到达的 Effect 值无关。
pub enum Script<A, Op> {
    /// 回灌一个 Action（经 ActionSender）。
    Emit(A),
    /// 任务内 panic!（scope 捕获→TaskError::Panicked——验证 fail-closed 链）。
    Panic(&'static str),
    /// 永不完成（std::future::pending——挂起面/取消竞窗用）。
    Never,
    /// 占位透传：Op 语义由采用方在任务内断言（不改行为）。
    Run(Op),
}

/// 脚本耗尽策略（[`ScriptedRuntime::with_exhaustion`] 入参；G35-D1）。
///
/// 默认 [`ScriptExhaustion::Relaxed`]：空脚本=no-op——「未关注效果」测试便利，
/// 但忘 feed 或 reducer 意外多发会被静默吞；严格档让空脚本 fail-fast。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScriptExhaustion {
    /// 宽松（默认）：脚本耗尽 = no-op，不 spawn 不 panic；效果面断言
    /// （receive/finish）在任何模式下都须显式写。
    #[default]
    Relaxed,
    /// 严格：脚本耗尽 = fail-fast panic（报文含已消费步数诊断）。
    Strict,
}

/// 脚本化效果运行时：`SyncStore` 的解释器替身（TestStore 走自带的
/// `CollectRuntime` 回收面，见本文件下节）。
///
/// # 标准形模板（逻辑层零 IO 全测）
///
/// reducer 出描述式效果 → `ScriptedRuntime` 按脚本解释 → `Emit` 经回灌通道闭环保环：
///
/// ```
/// use std::sync::Arc;
///
/// use skeleton::{Effect, EffectBuf, EffectWriter, EffectId, Reducer, Store as _};
/// use skeleton_infra::fx::FxScope;
/// use skeleton_infra::runtime::SyncStore;
/// use skeleton_infra::testing::{Script, ScriptedRuntime};
///
/// enum Act {
///     Start,
///     Bump,
/// }
///
/// struct Counter;
///
/// impl Reducer for Counter {
///     type State = i32;
///     type Action = Act;
///     type Op = ();
///     fn initial(&self) -> i32 {
///         0
///     }
///     fn reduce(&self, s: &i32, a: Act, out: &mut EffectWriter<Act, ()>) -> i32 {
///         match a {
///             Act::Start => {
///                 out.push(Effect::Run { id: EffectId::new(0), op: () });
///                 *s
///             }
///             Act::Bump => s + 1,
///         }
///     }
/// }
///
/// # fn main() {
/// let rt = tokio::runtime::Builder::new_current_thread()
///     .enable_time()
///     .build()
///     .unwrap();
/// rt.block_on(async {
///     let scope = Arc::new(FxScope::new());
///     let mut scripted = ScriptedRuntime::<Act, ()>::new(Arc::clone(&scope));
///     scripted.feed([Script::Emit(Act::Bump)]);
///     let store = SyncStore::new(Counter, scripted);
///
///     store.dispatch(Act::Start); // reducer 出 Run 效果 → 脚本解释器接管
///     while scope.in_flight() > 0 {
///         tokio::task::yield_now().await;
///     }
///     assert_eq!(*store.snapshot(), 1, "脚本 Emit 经回灌推进 store");
///     let _ = scope.shutdown().await; // 收尾净空（泄漏断言锚见 fx::FxScope::expect_body_idle）
/// });
/// # }
/// ```
///
/// 本件不实现 clock——取消竞窗测试用 `tokio::time::start_paused`。竞窗三断言形
/// （就地模板）：①取消后零副作用（效果体未产生任何可观测变更）；②显式
/// `Cancelled`（join 归一 TaskError::Cancelled，非静默丢弃）；③journal 显式行
/// （取消进审计/账本时间线，可事后归因）。
///
/// # 脚本耗尽策略与消费诊断（G35-D1）
///
/// 默认**宽松**（`ScriptExhaustion::Relaxed`）：空脚本=no-op——「未关注效果」
/// 测试便利，但忘 feed 或 reducer 意外多发会被静默吞；效果面断言（receive/
/// `finish`）在任何模式下都必须显式写。严格测试用
/// `with_exhaustion(ScriptExhaustion::Strict)` opt-in fail-fast：空脚本 panic
/// 并报已消费步数。只读诊断 `remaining_scripts()`/`consumed_scripts()`（feed
/// 数量过多/不足经此可见），不外借队列可变引用。
pub struct ScriptedRuntime<A, Op> {
    scope: Arc<FxScope>,
    scripts: VecDeque<Script<A, Op>>,
    /// 脚本耗尽策略（默认宽松，见类型文档）。
    exhaustion: ScriptExhaustion,
    /// 已消费脚本步数（只读诊断面）。
    consumed: usize,
    /// 测试观测面（仅 cfg(test) 构建，见头注②）：run() 产出句柄供单测 join/abort。
    #[cfg(test)]
    handles: Vec<Spawned<()>>,
}

impl<A, Op> ScriptedRuntime<A, Op> {
    /// 绑定解释作用域（效果任务在此 spawn；停机面归 `FxScope`）。
    pub fn new(scope: Arc<FxScope>) -> Self {
        Self {
            scope,
            scripts: VecDeque::new(),
            exhaustion: ScriptExhaustion::Relaxed,
            consumed: 0,
            #[cfg(test)]
            handles: Vec::new(),
        }
    }

    /// 追加脚本序列（FIFO 消费）。
    pub fn feed(&mut self, scripts: impl IntoIterator<Item = Script<A, Op>>) {
        self.scripts.extend(scripts);
    }

    /// 作用域读侧（测试收尾 expect_body_idle 断言用）。
    pub fn scope(&self) -> &Arc<FxScope> {
        &self.scope
    }

    /// 设定脚本耗尽策略（builder 链式）：默认宽松，严格档见类型文档
    /// 「脚本耗尽策略与消费诊断」。
    pub fn with_exhaustion(mut self, policy: ScriptExhaustion) -> Self {
        self.exhaustion = policy;
        self
    }

    /// 尚未消费的脚本步数（只读诊断；feed 数量过多经此可见）。
    pub fn remaining_scripts(&self) -> usize {
        self.scripts.len()
    }

    /// 已消费的脚本步数（只读诊断；耗尽诊断与测试收尾对账用）。
    pub fn consumed_scripts(&self) -> usize {
        self.consumed
    }
}

impl<A, Op> EffectRuntime<A, Op> for ScriptedRuntime<A, Op>
where
    A: Send + 'static,
    Op: Send + 'static,
{
    /// 每次效果转发出队一脚本，经 scope.spawn_tracked 执行（对齐点：回灌调用=
    /// `ActionSender::dispatch` 公开方法；Panic/Never 在任务内展开）。
    fn run(&mut self, _effect: Effect<A, Op>, back: &ActionSender<A>) {
        let Some(script) = self.scripts.pop_front() else {
            // 脚本耗尽：宽松档=no-op（默认，「未关注效果」测试便利，见类型文档）；
            // 严格档 fail-fast（G35-D1：忘 feed/意外多发必须显式炸，禁静默吞）。
            match self.exhaustion {
                ScriptExhaustion::Relaxed => return,
                ScriptExhaustion::Strict => panic!(
                    "scripted runtime strict: script queue exhausted after {} consumed step(s); feed more scripts or use the relaxed policy",
                    self.consumed
                ),
            }
        };
        self.consumed += 1;
        let back = back.clone();
        let spawned = self
            .scope
            .spawn_tracked(async move {
                match script {
                    Script::Emit(a) => {
                        // 回灌即环闭合；false=store 已关（契约显式拒绝语义，采用方断言面）。
                        // 测试替身在停机语义上禁吞投递结果——闭门下 Emit
                        // 被静默吞会让 fail-closed 链的测试照绿，升格为显式断言。
                        assert!(back.dispatch(a), "scripted Emit rejected: store closed");
                    }
                    // 任务内 panic!→scope catch_unwind 归一 TaskError::Panicked（fail-closed 链）
                    Script::Panic(msg) => panic!("{}", msg),
                    // 永不完成：挂起面/取消竞窗锚（start_paused 测试模板见本类型文档）
                    Script::Never => std::future::pending::<()>().await,
                    // 占位透传：任务内持 op，零行为（采用方断言锚）
                    Script::Run(op) => {
                        let _op = op;
                    }
                }
            })
            .expect("scripted runtime: fx scope closed while expanding script");
        #[cfg(test)]
        self.handles.push(spawned);
        #[cfg(not(test))]
        drop(spawned);
    }
}

// ── TestStore 验收面：脚本化效果回收 + 逐动作断言 + 效果回填断言 ─────────────

/// 测试面：脚本化效果 + 逐动作断言 + 效果回填断言。
///
/// 验收纪律四条：逐动作断言 /
/// 效果断言 / 非法迁移负例 / tests 先行。
///
/// # Oracle 边界（G35-D4）
///
/// 本件是**顺序**验收 oracle：只验证单测试线程的 dispatch→reduce→状态迁移与
/// 效果形状。并发调度、订阅生命周期、真实停机、runtime panic 与资源边界
/// **不在其验收范围**——必须用真实 `SyncStore`/`FxScope` 专项测试，禁以本件
/// 宣称上述语义已验收。`state()` 返回最近一次同步 dispatch 后的快照借用，
/// 不提供并发共享读保证；mismatch/finish 的 Debug 输出仅限本地测试诊断，
/// 禁接入生产 telemetry。
pub struct TestStore<S, A, Op = Infallible> {
    store: SyncStore<S, A, Op>,
    /// 脚本化解释器的效果回收队列（FIFO）：[`TestStore::receive`] 逐条弹出比对
    effects: Arc<Mutex<VecDeque<Effect<A, Op>>>>,
    /// 最近一次 dispatch 后的 idle 快照：[`TestStore::state`] 直接借用免锁
    current: Arc<S>,
    /// 最近一次 dispatch 期间的回灌 Emit 计数：[`TestStore::receive`] 空队列
    /// 时区分「真没产效果」与「产了但走了回灌通道」。
    last_dispatch_feedback: u64,
}

/// [`TestStore`] 专用脚本化解释器：效果原样回收、永不解释——宿主逻辑层
/// 无 IO 全测（通用性基准 L1）。与 fx 侧 [`ScriptedRuntime`] 分工：本件只
/// 回收，不解释不 spawn。
struct CollectRuntime<A, Op> {
    sink: Arc<Mutex<VecDeque<Effect<A, Op>>>>,
}

impl<A, Op> EffectRuntime<A, Op> for CollectRuntime<A, Op> {
    fn run(&mut self, effect: Effect<A, Op>, _back: &ActionSender<A>) {
        lock(&self.sink).push_back(effect);
    }
}

/// 断言用效果期望值（[`TestStore::receive`] 入参）。`id: None` = 不校验寻址
/// id；`Some(id)` = 必须同值（[`EffectId`] 同义恒同值）。`Emit` 不在此列：
/// Emit 回灌由 store 核心以 Action 形态重入队列，从不进入效果转发路径——
/// 回环语义用 `dispatch` + [`TestStore::state`] 断言。
#[derive(Debug, PartialEq)]
pub enum ExpectedEffect<Op = Infallible> {
    /// 断言下一条效果为 [`Effect::Run`]
    Run {
        /// `None` = 不校验寻址 id；`Some(id)` = 必须同值（[`EffectId`] 同义恒同值）
        id: Option<EffectId>,
        /// 副作用载荷逐字比对（`PartialEq`）
        op: Op,
    },
    /// 断言下一条效果为 [`Effect::Cancel`]
    Cancel {
        /// `None` = 不校验寻址 id；`Some(id)` = 必须同值
        id: Option<EffectId>,
    },
}

/// `None` = 不校验 id；`Some` = 必须同值。
fn id_matches(expected: Option<EffectId>, actual: EffectId) -> bool {
    match expected {
        Some(id) => id == actual,
        None => true,
    }
}

impl<S: Clone + Send + Sync + 'static, A: Send + 'static, Op: Send + 'static> TestStore<S, A, Op> {
    /// 以脚本化解释器装配 store：效果不解释、原样回收，等 `receive` 逐条断言。
    pub fn new(root: impl Reducer<State = S, Action = A, Op = Op> + Send + Sync + 'static) -> Self {
        let effects = Arc::new(Mutex::new(VecDeque::new()));
        let store = SyncStore::new(
            root,
            CollectRuntime {
                sink: Arc::clone(&effects),
            },
        );
        let current = store.snapshot();
        Self {
            store,
            effects,
            current,
            last_dispatch_feedback: 0,
        }
    }

    /// 逐动作断言入口：dispatch 并刷新 idle 快照（同步排空至 idle 后取，
    /// Emit 回灌链已折叠完毕）。
    pub fn dispatch(&mut self, action: A) {
        let feedback_before = self.store.feedback_emitted_total();
        self.store.dispatch(action);
        self.current = self.store.snapshot();
        // 本轮回灌 Emit 快照——Emit 不进效果队列，receive 空队列时据此
        // 如实归因（禁再报「no effect produced」文不对题）。
        self.last_dispatch_feedback = self.store.feedback_emitted_total() - feedback_before;
    }

    /// 效果回填断言：**peek 比对、命中才 pop**（G35-D3）——mismatch 时效果
    /// 保留在队首作失败证据（后续 `finish` 仍会报出），测试失败即验收失败，
    /// fail-closed 禁静默吞。mismatch panic 后本 store 不得再当作通过的
    /// oracle 使用；复跑场景请用新 `TestStore` 实例。
    /// `#[track_caller]`：panic 位置指采用方调用点而非库内 assert 站。
    #[track_caller]
    pub fn receive(&mut self, expected: ExpectedEffect<Op>)
    where
        A: std::fmt::Debug,
        Op: std::fmt::Debug + PartialEq,
    {
        let mut queue = lock(&self.effects);
        let Some(actual) = queue.front() else {
            let feedback = self.last_dispatch_feedback;
            drop(queue);
            // Emit 永不进 receive 队列——本轮
            // 产过回灌 Emit 时如实归因并指正解（回环语义 dispatch + state 断言）。
            if feedback > 0 {
                panic!(
                    "receive: no effect for consumer ({} emitted action(s) were re-enqueued as feedback; Emit never enters the receive queue — assert the round-trip via dispatch + state())",
                    feedback
                );
            }
            panic!("receive: no effect produced (queue empty); expected {expected:?}");
        };
        let matched = match (&expected, actual) {
            (
                ExpectedEffect::Run { id, op },
                Effect::Run {
                    id: actual_id,
                    op: actual_op,
                },
            ) => op == actual_op && id_matches(*id, *actual_id),
            (ExpectedEffect::Cancel { id }, Effect::Cancel { id: actual_id }) => {
                id_matches(*id, *actual_id)
            }
            _ => false,
        };
        if !matched {
            let actual_debug = format!("{actual:?}");
            drop(queue);
            panic!(
                "receive: effect mismatch (effect retained at queue front as failure evidence; finish() still reports it — do not treat this store as a passing oracle)\n  expected: {expected:?}\n  actual: {actual_debug}"
            );
        }
        queue.pop_front();
    }

    /// 未消费效果数（只读诊断面：队列锁内取长度，不暴露可变访问）。
    pub fn pending_effects(&self) -> usize {
        lock(&self.effects).len()
    }

    /// 收尾断言（issue#210）：断言**没有未预期**的残留效果——多出的一条也不允许。
    ///
    /// `receive` 只能证明「期望的效果都在」；reducer 除了期望效果还多发一条时，
    /// 只 receive 一次的老写法会静默通过（残留条目随 `TestStore` 析构消失）。
    /// 本方法补上「没有多余的」那一半，测试应在每个场景末尾显式调用。
    ///
    /// 显式调用而非在 `Drop` 里 panic——失败定位落在测试自己的调用点。
    ///
    /// # Panics
    ///
    /// 队列非空：报文含剩余总数与**队列位置 0**（= 下一次 `receive` 会弹出的
    /// 那条）的效果内容。断言在锁外 panic（锁内 panic 会毒化队列锁，掩盖后续
    /// 诊断）。
    #[track_caller]
    pub fn finish(&mut self)
    where
        A: std::fmt::Debug,
        Op: std::fmt::Debug,
    {
        let queue = lock(&self.effects);
        if queue.is_empty() {
            return; // 成功路径零分配
        }
        let pending = queue.len();
        let first = format!(
            "{:?}",
            queue.front().expect("non-empty queue has a front effect")
        );
        drop(queue);
        panic!("finish: {pending} unexpected effect(s) remain; first at position 0: {first}");
    }

    /// 逐动作断言读侧：最近一次 `dispatch` 后的 idle 状态。
    pub fn state(&self) -> &S {
        &self.current
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fx::TaskError;
    use skeleton::{EffectId, EffectWriter, Reducer};
    use std::convert::Infallible;

    use crate::runtime::SyncStore;

    enum Act {
        Bump,
    }

    struct Counter;

    impl Reducer for Counter {
        type State = i32;
        type Action = Act;
        type Op = Infallible;
        fn initial(&self) -> i32 {
            0
        }
        fn reduce(&self, s: &i32, _: Act, _out: &mut EffectWriter<Act, Infallible>) -> i32 {
            s + 1
        }
    }

    /// store 自带 no-op 运行时（回灌测试不走它），经 `sender()` 取真回灌句柄
    /// （走实现方装配接线，与采用方同一来源）。
    struct NopRuntime;

    impl EffectRuntime<Act, Infallible> for NopRuntime {
        fn run(&mut self, _: Effect<Act, Infallible>, _: &ActionSender<Act>) {}
    }

    fn fixture() -> (
        Arc<FxScope>,
        SyncStore<i32, Act, Infallible>,
        ActionSender<Act>,
    ) {
        let scope = Arc::new(FxScope::new());
        let store = SyncStore::new(Counter, NopRuntime);
        let back = store.sender();
        (scope, store, back)
    }

    /// abort 的取消 poll 异步生效：让渡至计数归零（fx.rs 同款有界让渡，防挂死）。
    async fn wait_idle(scope: &FxScope) {
        for _ in 0..10_000 {
            if scope.in_flight() == 0 {
                return;
            }
            tokio::task::yield_now().await;
        }
        panic!(
            "fx scope not idle: {} task(s) still in flight",
            scope.in_flight()
        );
    }

    /// ① Emit 脚本→经 ActionSender 回灌收到（store 状态推进为证）。
    #[tokio::test]
    async fn emit_script_feeds_action_back() {
        let (scope, store, back) = fixture();
        let mut rt = ScriptedRuntime::<Act, Infallible>::new(Arc::clone(&scope));
        rt.feed([Script::Emit(Act::Bump)]);
        rt.run(
            Effect::Cancel {
                id: EffectId::new(0),
            },
            &back,
        );
        let handle = rt.handles.pop().expect("Emit 脚本必须产出任务");
        assert_eq!(handle.join().await, Ok(()));
        assert_eq!(*store.snapshot(), 1, "回灌 Action 必须推进 store");
        scope.expect_body_idle();
    }

    /// ② Panic→任务内 panic!，scope 捕获归一 TaskError::Panicked(msg)（fail-closed 链）。
    #[tokio::test]
    async fn panic_script_yields_panicked() {
        let (scope, _store, back) = fixture();
        let mut rt = ScriptedRuntime::<Act, Infallible>::new(Arc::clone(&scope));
        rt.feed([Script::Panic("scripted-boom")]);
        rt.run(
            Effect::Cancel {
                id: EffectId::new(1),
            },
            &back,
        );
        let handle = rt.handles.pop().unwrap();
        assert_eq!(
            handle.join().await,
            Err(TaskError::Panicked("scripted-boom".to_owned()))
        );
        wait_idle(&scope).await;
        scope.expect_body_idle();
    }

    /// ③ Never→任务挂起（in_flight=1），abort 后归零（挂起面/取消竞窗锚）。
    #[tokio::test]
    async fn never_script_holds_until_abort() {
        let (scope, _store, back) = fixture();
        let mut rt = ScriptedRuntime::<Act, Infallible>::new(Arc::clone(&scope));
        rt.feed([Script::Never]);
        rt.run(
            Effect::Cancel {
                id: EffectId::new(2),
            },
            &back,
        );
        assert_eq!(scope.in_flight(), 1);
        let handle = rt.handles.pop().unwrap();
        handle.abort();
        assert_eq!(handle.join().await, Err(TaskError::Cancelled));
        wait_idle(&scope).await;
        scope.expect_body_idle();
    }

    /// ④ 脚本耗尽=no-op：不 spawn 不 panic（TestStore.receive 超时即自然失败信号）。
    #[test]
    fn exhausted_scripts_are_noop() {
        let (scope, _store, back) = fixture();
        let mut rt = ScriptedRuntime::<Act, Infallible>::new(Arc::clone(&scope));
        rt.run(
            Effect::Cancel {
                id: EffectId::new(3),
            },
            &back,
        );
        assert_eq!(scope.in_flight(), 0);
        assert!(rt.handles.is_empty());
        scope.expect_body_idle();
    }

    /// ④b 严格档：空脚本 fail-fast，报文点名严格档并含已消费步数（G35-D1；
    /// mutation 锚：严格检查被移除→宽松照旧绿而本测红）。
    #[tokio::test]
    async fn strict_exhaustion_panics_with_consumed_count() {
        let (scope, _store, back) = fixture();
        let mut rt = ScriptedRuntime::<Act, ()>::new(Arc::clone(&scope))
            .with_exhaustion(ScriptExhaustion::Strict);
        rt.feed([Script::Run(())]);
        rt.run(
            Effect::Cancel {
                id: EffectId::new(7),
            },
            &back,
        );
        assert_eq!(rt.consumed_scripts(), 1);
        assert_eq!(rt.remaining_scripts(), 0);

        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rt.run(
                Effect::Cancel {
                    id: EffectId::new(8),
                },
                &back,
            );
        }))
        .expect_err("严格档空脚本必须 fail-fast");
        let message = panic_text(payload.as_ref());
        assert!(message.contains("strict"), "报文点名严格档：{message}");
        assert!(
            message.contains("1 consumed"),
            "报文含已消费步数：{message}"
        );
        wait_idle(&scope).await;
        scope.expect_body_idle();
    }

    /// ④c 只读诊断：consumed/remaining 与消费进度同步；feed 数量过多经
    /// remaining 可见（G35-D1）。
    #[tokio::test]
    async fn script_diagnostics_track_consumption() {
        let (scope, _store, back) = fixture();
        let mut rt = ScriptedRuntime::<Act, ()>::new(Arc::clone(&scope));
        rt.feed([Script::Run(()), Script::Run(()), Script::Run(())]);
        assert_eq!(rt.remaining_scripts(), 3);
        rt.run(
            Effect::Cancel {
                id: EffectId::new(9),
            },
            &back,
        );
        assert_eq!(rt.consumed_scripts(), 1);
        assert_eq!(rt.remaining_scripts(), 2, "超量 feed 经诊断面可见");
        rt.run(
            Effect::Cancel {
                id: EffectId::new(10),
            },
            &back,
        );
        rt.run(
            Effect::Cancel {
                id: EffectId::new(11),
            },
            &back,
        );
        assert_eq!(rt.consumed_scripts(), 3);
        assert_eq!(rt.remaining_scripts(), 0);
        wait_idle(&scope).await;
        scope.expect_body_idle();
    }

    /// ⑥ Emit 被拒（sender 返回 false=store 已闭）必须显式 panic，禁吞 false
    /// （G35 验收「Emit 被拒绝可见」；mutation 锚：断言被移除即红）。
    #[tokio::test]
    async fn emit_rejected_by_refusing_sender_panics() {
        let (scope, _store, _back) = fixture();
        let refused = ActionSender::new(|_: Act| false);
        let mut rt = ScriptedRuntime::<Act, ()>::new(Arc::clone(&scope));
        rt.feed([Script::Emit(Act::Bump)]);
        rt.run(
            Effect::Cancel {
                id: EffectId::new(12),
            },
            &refused,
        );
        let handle = rt.handles.pop().expect("Emit 脚本必须产出任务");
        let message = match handle.join().await {
            Err(TaskError::Panicked(m)) => m,
            other => panic!("Emit 被拒必须归一 Panicked，得 {other:?}"),
        };
        assert!(
            message.contains("scripted Emit rejected"),
            "拒绝语义必须显式报错：{message}"
        );
        wait_idle(&scope).await;
        scope.expect_body_idle();
    }

    /// ⑤ FIFO 消费序：句柄序=脚本序（Emit→Never→Panic 逐段核验，乱序即错位）。
    #[tokio::test]
    async fn scripts_consume_fifo() {
        let (scope, store, back) = fixture();
        let mut rt = ScriptedRuntime::<Act, Infallible>::new(Arc::clone(&scope));
        rt.feed([
            Script::Emit(Act::Bump),
            Script::Never,
            Script::Panic("third"),
        ]);
        rt.run(
            Effect::Cancel {
                id: EffectId::new(4),
            },
            &back,
        );
        rt.run(
            Effect::Cancel {
                id: EffectId::new(5),
            },
            &back,
        );
        rt.run(
            Effect::Cancel {
                id: EffectId::new(6),
            },
            &back,
        );
        let mut handles = std::mem::take(&mut rt.handles);
        assert_eq!(handles.len(), 3);
        assert_eq!(handles.remove(0).join().await, Ok(())); // 首脚本=Emit：回灌落地
        assert_eq!(*store.snapshot(), 1);
        let never = handles.remove(0);
        never.abort(); // 次脚本=Never：挂起可取消
        assert_eq!(never.join().await, Err(TaskError::Cancelled));
        assert_eq!(
            handles.remove(0).join().await,
            Err(TaskError::Panicked("third".to_owned()))
        ); // 末脚本=Panic
        wait_idle(&scope).await;
        scope.expect_body_idle();
    }

    /// 零覆盖 #12：Run(op) 占位透传——任务携 op 正常完成（join=Ok(())），零行为
    /// 零回灌（store 不动）；op 语义由采用方在任务内断言（文档契约的可达性面）。
    /// 变异检出：Run 臂若误回灌/误 panic/漏 spawn，此处立即红。
    #[tokio::test]
    async fn run_script_carries_op_through_without_side_effects() {
        let (fxscope_scope, store, back) = fixture();
        let mut rt = ScriptedRuntime::<Act, u8>::new(Arc::clone(&fxscope_scope));
        rt.feed([Script::Run(7u8), Script::Run(9u8)]);
        rt.run(
            Effect::Cancel {
                id: EffectId::new(1),
            },
            &back,
        );
        rt.run(
            Effect::Cancel {
                id: EffectId::new(2),
            },
            &back,
        );
        let mut handles = std::mem::take(&mut rt.handles);
        assert_eq!(handles.len(), 2, "两条 Run 脚本各产一个任务");
        assert_eq!(handles.remove(0).join().await, Ok(()));
        assert_eq!(handles.remove(0).join().await, Ok(()));
        assert_eq!(*store.snapshot(), 0, "透传零回灌：store 不动");
        wait_idle(&fxscope_scope).await;
        fxscope_scope.expect_body_idle();
    }

    // ── issue#210：`finish()` 补上「没有多余效果」那一半断言 ──────────────────

    /// 一条或多条 Run 效果（第二变体故意多发一条）。
    #[derive(Debug)]
    enum Emit {
        One,
        Two,
    }

    struct MultiEmitter;

    impl Reducer for MultiEmitter {
        type State = ();
        type Action = Emit;
        type Op = u8;
        fn initial(&self) {}
        fn reduce(&self, _: &(), action: Emit, out: &mut EffectWriter<Emit, u8>) {
            match action {
                Emit::One => out.push(Effect::Run {
                    id: EffectId::new(0),
                    op: 1,
                }),
                Emit::Two => {
                    out.push(Effect::Run {
                        id: EffectId::new(0),
                        op: 1,
                    });
                    out.push(Effect::Run {
                        id: EffectId::new(1),
                        op: 2,
                    });
                }
            }
        }
    }

    fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_default()
    }

    /// ① reducer 多发一条：只 receive 期望的那条时，`finish` 必须报出残留效果
    /// （修复前没有任何断言面——残留条目随 TestStore 析构静默消失）。
    #[test]
    fn finish_rejects_unexpected_remaining_effect() {
        let mut store = TestStore::<(), Emit, u8>::new(MultiEmitter);
        store.dispatch(Emit::Two);
        store.receive(ExpectedEffect::Run {
            id: Some(EffectId::new(0)),
            op: 1,
        });
        assert_eq!(store.pending_effects(), 1, "多发的第二条仍可观测");

        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| store.finish()))
            .expect_err("未预期的残留效果必须让 finish 失败");
        let message = panic_text(payload.as_ref());
        assert!(
            message.contains("1 unexpected effect"),
            "报文含剩余总数：{message}"
        );
        assert!(message.contains("position 0"), "报文含位置：{message}");
        assert!(
            message.contains("op: 2"),
            "报文含第一条残留效果内容：{message}"
        );
    }

    /// ② 全消费路径必须通过——断言不得在正确输入上误报。
    #[test]
    fn finish_accepts_fully_consumed_effects() {
        let mut store = TestStore::<(), Emit, u8>::new(MultiEmitter);
        store.dispatch(Emit::One);
        store.receive(ExpectedEffect::Run {
            id: Some(EffectId::new(0)),
            op: 1,
        });
        store.finish(); // 单条恰好消费完

        store.dispatch(Emit::Two);
        store.receive(ExpectedEffect::Run {
            id: Some(EffectId::new(0)),
            op: 1,
        });
        store.receive(ExpectedEffect::Run {
            id: Some(EffectId::new(1)),
            op: 2,
        });
        assert_eq!(store.pending_effects(), 0);
        store.finish();
    }
}
