//! G05（#281）冻结面：typed dispatch 结果——基础 [`Store`] 六方法之外的
//! 标准加法结果面。
//!
//! 基础 [`Store::dispatch`] 是 void：完成边界、回灌预算停放（Deferred）与
//! 资源保护拒绝都在类型层不可见，泛型调用方无法判断「这个 action 到底提交
//! 了没有」。本模块冻结标准扩展 trait（DAR 方案 B）：
//!
//! - [`DispatchOutcomeStore`]：有界/延迟两型 store 的 typed 终局面，一次
//!   调用给出 [`DispatchOutcome`]（`Committed` / `Rejected` / `Deferred` /
//!   `Closed`）。
//! - [`DispatchRejection`]：拒绝原因词表（预算 / 容量），与 G01 staging
//!   事务协议、G02 全有或全无拒绝语义对齐——拒绝 = 零提交。
//! - [`DeferredReceipt`]：停放回执的最小协议——区分「根已提交但子树被
//!   停放」的局部终局与全因果完成，绝不把前者写成后者。
//!
//! # 冻结决策（DAR G05 §3/§5）
//!
//! 1. 方案 B 胜出：基础 Store 六方法保持不变（方案 C 的公开 API 迁移面
//!    不被 0.1 采用现状证明值得付；方案 A/D 的「禁止基础面拒绝」与既有
//!    资源保护语义冲突）。本 trait 为加法面，semver minor，存量消费方
//!    零迁移。
//! 2. **解释器失败不进结果面**：失败按基础契约 fail-visible panic 穿透
//!    （与 [`Store::dispatch`] 同语义）——本面只表达资源结局，不改写
//!    失败通道（参考实现的 `DispatchOutcome::Failed` 是实现层加宽，不
//!    上推为契约词表）。
//! 3. 停放子树身份与恢复/丢弃操作**不在**契约层：身份（序号/句柄）与
//!    resume/discard 归实现方结果面（参考实现
//!    `skeleton_infra::runtime::SyncStore::dispatch_with_receipt` /
//!    `resume_deferred`）。本协议只承载可跨实现比较的终局计数。
//!
//! 快照/订阅顺序边界（G05-D3）与 close 分层（G05-D4）的统一声明属
//! [`Store`] 契约文档域，不在本模块复述（禁双源漂移）。

use crate::Store;

/// typed dispatch 结果面（issue#281 P0 冻结）：[`Store::dispatch`] 的加法
/// 终局面。
///
/// 语义契约（实现必须兑现）：
///
/// 1. **同一完成边界**：本方法阻塞至与 [`Store::dispatch`] 完全相同的完成
///    边界（状态提交 → 效果转发 → 通知返回，且全部因果后代终局），返回时
///    给出本 action 的 typed 终局。与 void 面的唯一差异 = 多一份结局证词，
///    不改变任何提交行为。
/// 2. **排空回调内禁调用**：reducer / 解释器 / 订阅回调 / 审计回调运行在
///    排空环上，等待自己的根终局 = 等待排空环 = 自死锁。实现必须
///    fail-visible panic（参考实现 `DispatchReceipt::wait` 同族纪律）。
///    回调内派生工作走 [`Store::dispatch`] 或
///    [`crate::ActionSender::dispatch`]（纯准入，不等终局）。
/// 3. **拒绝 = 零提交**：[`DispatchRejection`] 两型都保证该 transition
///    什么都没发生——next state 未发布、它产出的效果零转发、无部分进展。
///    判定与数值由实现方配置，本契约不定数值。
/// 4. **Deferred = 局部终局**：根的状态与已转发效果已生效，但被停放的
///    因果子树**没跑**——调用方不得把 [`DispatchOutcome::Deferred`] 当
///    成功完成；恢复语义（可否续、如何续）归实现方文档，本协议不承诺
///    自动重试。
/// 5. **失败穿透**：解释器失败按基础契约 panic，不折算为本结果面的任何
///    变体。
/// 6. **闭门**：闭门后调用返回 [`DispatchOutcome::Closed`]（零提交），与
///    [`Store::dispatch`] 的闭门 no-op 同一闸位。
///
/// # 与 trait object 的取舍
///
/// 本 trait 自身方法面 dyn-compatible，但 supertrait [`Store`] 因
/// `subscribe` 的 `impl FnMut` 参数非 dyn-safe，本 trait 同样不可作
/// trait object。取舍与 [`Store`] 相同：出现真实采用方需求前不预付
/// `Box<dyn>` 装箱复杂度。
///
/// # Examples
///
/// ```
/// use skeleton::dispatch_outcome::{
///     DispatchOutcome, DispatchOutcomeStore, DispatchRejection, DeferredReceipt,
/// };
/// use skeleton::{ActionSender, Infallible, Store, Subscription};
/// use std::cell::Cell;
///
/// /// 有界玩具 store：单值预算 + 闭门闸（示例形状，非完整实现）。
/// struct Bounded {
///     state: Cell<u64>,
///     budget: u64,
///     closed: Cell<bool>,
/// }
///
/// impl Store for Bounded {
///     type State = u64;
///     type Action = u64;
///     type Op = Infallible;
///     fn dispatch(&self, action: u64) {
///         let _ = self.dispatch_outcome(action); // legacy void 面：只丢弃结局
///     }
///     fn snapshot(&self) -> std::sync::Arc<u64> {
///         std::sync::Arc::new(self.state.get())
///     }
///     fn subscribe(&self, _: impl FnMut(&u64) + Send + 'static) -> Subscription<u64> {
///         Subscription::new(|| {})
///     }
///     fn sender(&self) -> ActionSender<u64> {
///         ActionSender::new(|_| false)
///     }
///     fn close(&self) {
///         self.closed.set(true);
///     }
///     fn is_closed(&self) -> bool {
///         self.closed.get()
///     }
/// }
///
/// impl DispatchOutcomeStore for Bounded {
///     fn dispatch_outcome(&self, action: u64) -> DispatchOutcome {
///         if self.closed.get() {
///             return DispatchOutcome::Closed;
///         }
///         if action > self.budget {
///             // 预算拒绝 = 零提交：state 不动（契约③）。
///             return DispatchOutcome::Rejected(DispatchRejection::Budget);
///         }
///         self.state.set(self.state.get() + action);
///         DispatchOutcome::Committed
///     }
/// }
///
/// let store = Bounded { state: Cell::new(0), budget: 10, closed: Cell::new(false) };
/// assert_eq!(store.dispatch_outcome(4), DispatchOutcome::Committed);
/// assert_eq!(*store.snapshot(), 4);
/// // 超预算：零提交
/// assert_eq!(
///     store.dispatch_outcome(11),
///     DispatchOutcome::Rejected(DispatchRejection::Budget)
/// );
/// assert_eq!(*store.snapshot(), 4);
/// // 闭门：显式闸位
/// store.close();
/// assert_eq!(store.dispatch_outcome(1), DispatchOutcome::Closed);
/// ```
pub trait DispatchOutcomeStore: Store {
    /// dispatch 并给出 typed 终局（语义契约见类型文档）。
    fn dispatch_outcome(&self, action: Self::Action) -> DispatchOutcome;
}

/// 根 action 的 typed 终局（issue#281 P0 冻结词表）。
///
/// 四型即全词表；`#[non_exhaustive]` 留演进位——下游 match 必须带通配臂，
/// 编译期强制面对未知终局（fail-closed，纪律同 [`crate::Restore`]）。
///
/// 与参考实现词形映射（实现层适配，不上推契约）：`Committed` ↔
/// `DispatchOutcome::Completed`；`Deferred` ↔ `Deferred`/`CapacityRejected`
/// （按 [`DeferredReceipt::unparked`] 是否非零分流）；`Rejected(Budget)` ↔
/// `BudgetRejected`；`Closed` ↔ `AdmissionOutcome::Closed`。实现层的
/// `Failed` 不在本词表（trait 契约⑤：失败穿透）。
///
/// 下游穷尽 match 被编译期拒绝（doctest 即下游 crate 视角编译验证）：
///
/// ```compile_fail
/// use skeleton::dispatch_outcome::DispatchOutcome;
/// fn describe(outcome: DispatchOutcome) -> &'static str {
///     match outcome {
///         DispatchOutcome::Committed => "committed",
///         DispatchOutcome::Rejected(_) => "rejected",
///         DispatchOutcome::Deferred(_) => "deferred",
///         DispatchOutcome::Closed => "closed",
///     } // ERROR E0004: non-exhaustive patterns，`_` 臂缺失
/// }
/// ```
///
/// 带通配臂即放行，且已知变体照常命中自身臂：
///
/// ```
/// use skeleton::dispatch_outcome::DispatchOutcome;
/// let described = match DispatchOutcome::Closed {
///     DispatchOutcome::Committed => "committed",
///     DispatchOutcome::Rejected(_) => "rejected",
///     DispatchOutcome::Deferred(_) => "deferred",
///     DispatchOutcome::Closed => "closed",
///     _ => "future variant",
/// };
/// assert_eq!(described, "closed");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DispatchOutcome {
    /// 完整因果完成：状态已提交、效果段已提交、通知已过声明边界、无任何
    /// 因果后代被停放。
    Committed,
    /// 整次 transition 零提交（原因见 [`DispatchRejection`]）：state 与
    /// effects 都未改变。
    Rejected(DispatchRejection),
    /// 局部终局：根已提交，但被停放的因果子树没跑（计数见
    /// [`DeferredReceipt`]）。**不是**成功完成。
    Deferred(DeferredReceipt),
    /// 闭门后调用：零提交（与 [`Store::dispatch`] 闭门 no-op 同一闸位）。
    Closed,
}

/// 拒绝原因词表（typed，非模糊布尔）。两型共同点：**零提交**、无部分进展；
/// 差异点决定处置策略，故分列不合并。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DispatchRejection {
    /// 资源预算保护拒绝：整次转换被实现方的预算策略拒收（例如单次 reducer
    /// 输出超过实现配置的效果条数界）。对齐 G01（staging 整段作废、next
    /// state 不发布、效果段不解释）与 G02（超限全有或全无）。处置：调大/
    /// 重配预算或改写 action——立即重试同值无意义。
    Budget,
    /// 准入容量拒绝：action 未入队（队列/缓冲满，不部分插入、不阻塞）。
    /// 处置：过载退避后重试，或走 [`crate::ActionSender::dispatch`] 的
    /// 准入面（不承担本调用同步边界）。
    Capacity,
}

/// 停放回执的最小协议（issue#281 P1 冻结面）：只承载可跨实现比较的终局
/// 计数，不携带停放子树身份与恢复/丢弃操作（归实现方）。
///
/// 不变量：`retained + unparked >= 1`——零停放不是 `Deferred`，是
/// [`DispatchOutcome::Committed`]；由 [`DeferredReceipt::new`] 强制。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeferredReceipt {
    /// 成功留存的停放记录数（恢复语义归实现方文档；本协议不承诺自动重试）。
    pub retained: u64,
    /// 本应停放、却被停放容量拒收而未留存的记录数（非成功终局；与
    /// `retained` 分列——禁把「被拒收」混写成「已停放待恢复」）。
    pub unparked: u64,
}

impl DeferredReceipt {
    /// 构造并强制不变量（`retained + unparked >= 1`，违例 panic——零停放
    /// 不是 Deferred 终局，是编程错误）。
    pub fn new(retained: u64, unparked: u64) -> Self {
        assert!(
            retained.checked_add(unparked) >= Some(1),
            "udf-frame: DeferredReceipt 零停放（retained+unparked=0）不是 Deferred 终局",
        );
        Self { retained, unparked }
    }
}
