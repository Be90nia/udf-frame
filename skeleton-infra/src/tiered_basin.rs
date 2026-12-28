//! 二维类盆阻塞任务调度器与池句柄生命周期封装（opt-in，feature `class-basin`）。
//!
//! # 默认关闭与零改动承诺
//!
//! 本模块由 `class-basin` feature 门控（`class-basin = ["pool"]`），默认 feature
//! 集合**不包含**它。未开启 `class-basin` 时本模块零编译、零符号导出，默认 `FIFO`、
//! `ByteBudget`、`ThreadPool`、`ObjectPool` 行为零改动。纯 `std` 实现，零新增三方依赖。
//!
//! # 五层总览（外层 async 收派 × 任务调度 × 线程调度 × 池句柄 × 内存预算）
//!
//! 统一模型的五层在本仓库对应三个 opt-in 模块，本模块承担中间三层：
//!
//! | 层 | 归属模块（feature） | 入口 |
//! |---|---|---|
//! | ① 外层 async 收派（提交/等待/超时/取消联动） | [`async_bridge`]（`class-basin` + `tokio`） | [`async_bridge::AsyncBasinClient`] |
//! | ② 任务调度（`k`×`w` 类盆矩阵、粘滞、公平兜底） | 本模块 | [`ExecutorBuilder`] → [`Executor`] |
//! | ③ 线程调度（OS worker 粘滞消费、零自旋退出） | 本模块 | [`ExecutorBuilder::worker_count`] |
//! | ④ 池句柄（close 策略绑定、单所有/共享） | 本模块 | [`Executor::wrap_owned`] / [`Executor::wrap_shared`] → [`PooledHandle`] / [`SharedPooled`] |
//! | ⑤ 池调度 + 内存保底（idle 驻留分层字节预算） | `objpool` + `tiered_budget`（`pool`） | [`crate::objpool::ObjectPool`] + [`crate::tiered_budget::TieredByteBudget`] |
//!
//! 五层逐级叠加的可运行教程见 `docs/tutorials/five-layer-basin.md`；完整串联示例
//! `examples/five_layer_basin.rs`（`cargo run -p udf-skeleton-infra --example
//! five_layer_basin --features class-basin,tokio,pool`）。
//!
//! # 优先级、粘滞/浸没与服务机会界 vs 墙钟界
//!
//! - [`ExecutorMode::StaticWeightTier`]：按 `SubmitOptions.weight_tier`（`0..W`）入队。
//!   高数字档位代表更高优先重选顺序，但重选时机由 [`StickyMode`] 决定：
//!   - [`StickyMode::StickyFIFO`]：当前盆未排空时只从当前盆取（保留同盆连续局部性），
//!     绝不宣称新到高档立即优先。
//!   - [`StickyMode::BoundedStickyImmersion`]：最多连续消费当前盆 `max_batch_q` 个或
//!     `max_slice_t` 时间片（每 16 次 pop 摊销读时钟一次）后重选最高非空档。
//! - [`ExecutorMode::DynamicTierPlugin`]：可插拔零先验自动升降档插件（Legacy /
//!   Experimental，默认关闭，已 `#[deprecated]`，gh-346）。
//!   要求 `W == 4` 且 `fairness_dispatch_cap` 为 `Some(M >= 1)`。提交时 `weight_tier`
//!   必须填 `0`
//!   （非 `0` 返回 `SubmitErrorKind::InvalidTier`），实际入队层由该类当前
//!   `next_enqueue_tier` 决定；已在队任务留在原物理层桶**绝不搬桶**。
//! - [`Executor::builder` 的 `fairness_dispatch_cap`]（`M_aging`）：全局最老 Ready
//!   任务在被 claim 前经历的**非自身 dispatch 次数上界严格 `≤ M`**。这是**服务机会界**
//!   （次数上界），**不是墙钟时间上界**：若不可抢占闭包时长无上界，墙钟等待同样无上界。
//!   同桶队列始终保持 `VecDeque` 尾部入队、`pop_front` 出队的 FIFO 顺序。
//!
//! # 取消、超时与终态语义（两本账）
//!
//! - `TaskOutcome` 是任务真实终态（五态吸收、只写一次）；`WaitOutcome` 是调用方观察结果。
//! - `request_cancel` 只置协作标志（`cancellable == false` 时拒绝并返回 `false`），绝不强杀闭包。
//!   闭包内部显式检查 [`CancelToken::is_cancelled`] 并返回 `TaskExit::Cancelled` 才落
//!   `CancelledCooperative`；闭包忽略标志返回 `TaskExit::Completed` 则如实落 `Completed`。
//! - `wait_timeout` 到期只置 `timed_out = true` 并返回 `WaitOutcome::TimedOut`，**绝不篡改**
//!   真实执行终态；闭包之后正常完成仍落 `Completed`，若结果无人取走则在 `TaskSlot` 释放时
//!   计入 `result_unobserved` 并析构结果。`live_bytes_used` 元数据预算退账唯一发生在
//!   `TaskSlot::drop`（内存真实释放时才退，晚退偏严），且仅对已激活 `budget_charged`
//!   标志的槽位生效：锁外预构建、从未入账的骨架槽位（如被拒绝提交的预分配对象）
//!   drop 时零预算副作用，与建槽扣账严格「一扣一退」同额配对。
//!
//! # Panic 可恢复与不可恢复边界
//!
//! - 用户闭包 panic 在 worker 栈内由 `catch_unwind` 截停，落 `TaskOutcome::Panicked`；闭包栈帧
//!   内的 `Owned` 在 unwind 中析构，按 `ObjectPool` 原生语义走 `panic_dropped`（销毁 + 回吐宇宙配额）。
//! - **不可恢复边界**：若捕获句柄或闭包捕获的 `H` 的 `Drop` 在 unwind 途中**再次 panic**，Rust
//!   语言直接 `std::process::abort()`，任何 `catch_unwind` 均无法拦截。若 `H` 的 `Drop` 在非
//!   unwind 段 panic 导致 worker 线程退出，`WorkerExitGuard` 负责兜底清理 `inflight[w]`、补写
//!   `WorkerExit` 终态、递减 `workers_alive`（唯一扣减点）并分块清理残留孤儿队列任务。

use std::collections::VecDeque;
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::objpool::{ObjectPool, Owned};

#[cfg(feature = "adaptive-policy")]
pub(crate) mod adaptive;
#[cfg(feature = "adaptive-policy")]
pub use adaptive::{
    AdaptiveModeState, AdaptivePolicySnapshot, DecisionReason, DecisionRecord, FallbackReason,
    SuggestedAction, TieredBasinAdaptivePolicy, WindowStatus,
};
#[cfg(feature = "adaptive-policy")]
mod adpb;
#[cfg(feature = "adaptive-policy")]
pub use adpb::{AdaptiveQControlConfig, AdaptiveQControlStats};
mod auto_tier;
mod core;
mod handle;
/// FP-1 预冻结纯 std 通知原语（V4.0 §2.5.3）：Wave 1 交付实现与单测，Wave 2A
/// `async_bridge` 事件唤醒路径消费。
#[cfg(feature = "tokio")]
pub(crate) mod task_notify;

pub use handle::{PooledHandle, SharedPooled};

use auto_tier::{
    LegacyAutoState, class_depths_locked, eval_all_fall_and_hygiene_locked,
    eval_class_rise_only_locked,
};
use core::{CloseState, SharedCore, StickyParams};
use handle::{PoolPolicyShared, PooledHandleCore};

#[cfg(test)]
mod it_a;
#[cfg(test)]
mod it_b;
#[cfg(test)]
mod it_c;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_extra;

/// weight tier 最大档数（合法档位 `0..W`，`1 <= W <= 8`）。
pub const W_MAX: usize = 8;
/// class_id 最大槽位数（`1 <= K <= 64`）。
pub const K_MAX: usize = 64;
/// Min-Active Floor 保底最大组数（合法组号 `0..MAX_FLOOR_GROUPS`，即 `0..8`）。
pub const MAX_FLOOR_GROUPS: usize = 8;
/// 每槽位元数据计费帽（除闭包句柄 `F` 外的槽位常驻结构预算）：非 `tokio` = 128B；
/// `tokio` = 144B（`OnceLock<Arc<TaskNotifyInner>>` 64 位实测 16B 增量，FP-1 预冻结，
/// V4.0 §2.5.3；T-47 以 `size_of::<TaskSlot>()` 实测断言兜底）。
#[cfg(not(feature = "tokio"))]
const SLOT_META_OVERHEAD_BYTES: usize = 128;
#[cfg(feature = "tokio")]
const SLOT_META_OVERHEAD_BYTES: usize = 144;
const DEFAULT_METADATA_BUDGET: usize = 64 * 1024 * 1024;
const DEFAULT_WORKERS: usize = 4;
const DEFAULT_MAX_PENDING: usize = 65_536;
const DEFAULT_INITIAL_BUCKET_CAP: usize = 16;

static NEXT_REGISTRY_TAG: AtomicU64 = AtomicU64::new(1);

/// 闭包执行结果：显式区分正常完成与协作取消。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskExit<R> {
    /// 正常完成并携带结果 `R`。
    Completed(R),
    /// 闭包内部协作检查取消标志后主动放弃。
    Cancelled,
}

/// 协作取消令牌（内部 `Arc<AtomicBool>`）。只是信号，绝不强杀闭包。
#[derive(Clone, Debug)]
pub struct CancelToken {
    pub(crate) flag: Arc<AtomicBool>,
}

impl CancelToken {
    pub(crate) fn new() -> Self {
        Self {
            flag: Arc::new(AtomicBool::new(false)),
        }
    }

    /// 当前是否已被请求取消。
    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

/// 取消种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelKind {
    /// 闭包未开始执行即被取消跳过。
    BeforeStart,
    /// 闭包运行中协作返回 `TaskExit::Cancelled`。
    Cooperative,
}

/// 任务真实终态（只写一次，存于 `TaskSlot`，吸收态不可覆盖）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskOutcome {
    /// 闭包正常返回 `Completed`（包括超时之后完成）。
    Completed,
    /// 闭包未开始即被取消（`request_cancel` 后 pop 跳过或 `close(Cancel)` 摘除）。
    CancelledBeforeStart,
    /// 闭包运行中返回 `TaskExit::Cancelled`。
    CancelledCooperative,
    /// 闭包 panic（由 worker 内层 `catch_unwind` 捕获）。
    Panicked,
    /// 承载 worker 意外退出或孤儿清理兜底写入。
    WorkerExit,
}

/// 等待者观察结果（与 `TaskOutcome` 严格两本账）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitOutcome<R> {
    /// 真实正常返回且结果已交付。
    Completed(R),
    /// 真实落账为取消。
    Cancelled(CancelKind),
    /// 闭包 panic。
    Panicked,
    /// worker 意外退出兜底。
    WorkerExit,
    /// 本次等待超时（**不代表任务已停止或已取消**，真实结果稍后可由 `outcome()` 观察）。
    TimedOut,
}

/// 关闭模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseMode {
    /// 继续消费完所有已入队任务后退出；关闭后新提交返回 `Closed`。
    Drain,
    /// 立即摘除未开始且 `cancellable == true` 的任务并结算为 `CancelledBeforeStart`；
    /// 不可取消任务和已运行任务继续执行至自然返回。
    Cancel,
}

/// 池句柄归还策略（构造期必填，无默认）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosePoolPolicy {
    /// 执行器 close 后延迟回池的句柄不走 idle 留存，而是 `Owned::detach()` 释放一次宇宙配额后
    /// 直接销毁对象 `T`（绝不进池 idle、绝不二次释放宇宙配额）。
    DropOnReturn,
    /// 执行器 close 后延迟回池句柄仍按 `ObjectPool` 既有 `drop_handle` 规则归还入池或按 idle_cap 溢出丢弃。
    RetainIdle,
}

/// 粘滞模式（构造期必填，无默认）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickyMode {
    /// 当前盆未空只从当前盆 pop；配合 `fairness_dispatch_cap` 可显式开启最老任务机会兜底。
    StickyFIFO,
    /// 最多连续消费当前盆 `max_batch_q` 个任务或 `max_slice_t` 时间片后重选全局最高非空档。
    BoundedStickyImmersion {
        /// 连续消费当前盆的任务数上限（必须 `>= 1`）。
        max_batch_q: u32,
        /// 粘滞时间片上限（每 16 次 pop 摊销检查一次时钟）。
        max_slice_t: Duration,
    },
}

/// 自动升降档参数（仅 `ExecutorMode::DynamicTierPlugin` 使用）。
///
/// # Legacy / Experimental（默认关闭）
///
/// legacy 实验插件参数（gh-346），已随插件整体 `#[deprecated]`；
/// 默认 `ExecutorMode::StaticWeightTier` 路径完全不使用本类型。
#[deprecated(note = "Legacy experimental plugin (gh-346); use StaticWeightTier or adaptive-policy")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AutoTierConfig {
    /// 全部类初始入队层号（唯一合法值 `1`）。
    pub initial_tier: u8,
    /// 自动升档最高可达层号（`1 <= max_tier <= 3`，因动态模式固定 `W == 4`）。
    pub max_tier: u8,
    /// 类总排队深度严格 `>` 该阈值时触发升档计时。
    pub rise_threshold: usize,
    /// 类总排队深度严格 `<` 该阈值时触发降档计时（必须 `< rise_threshold`）。
    pub fall_threshold: usize,
    /// 升档条件需连续满足的最短持续时间。
    pub hold_window: Duration,
    /// 降档条件需连续满足的最短持续时间。
    pub settle_window: Duration,
    /// 一次变档后的最短驻留冷却期（必须 `>= max(hold_window, settle_window)` 且非 0）。
    pub cooldown: Duration,
}

#[allow(deprecated)]
impl Default for AutoTierConfig {
    fn default() -> Self {
        Self {
            initial_tier: 1,
            max_tier: 3,
            rise_threshold: 64,
            fall_threshold: 16,
            hold_window: Duration::from_millis(5),
            settle_window: Duration::from_millis(5),
            cooldown: Duration::from_millis(20),
        }
    }
}

/// 执行器模式（构造期二选一）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(deprecated)] // 枚举体字段引用 deprecated AutoTierConfig（gh-346 最小豁免）
pub enum ExecutorMode {
    /// 静态二维权重档模式：任务自带 `weight_tier` 作为入队层。
    StaticWeightTier,
    /// 动态升降档插件模式：入队层由插件按类积压深度与假/真时钟驱动。
    ///
    /// # Legacy / Experimental（默认关闭）
    ///
    /// legacy 实验插件变体（gh-346），已 `#[deprecated]`；
    /// 新负载请用 [`ExecutorMode::StaticWeightTier`]（或等待 `adaptive-policy` 面）。
    #[deprecated(
        note = "Legacy experimental plugin (gh-346); use StaticWeightTier or adaptive-policy"
    )]
    DynamicTierPlugin {
        /// 插件参数。
        cfg: AutoTierConfig,
    },
}

/// 配置错误（构造期一次性返回）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// `w` 不在 `1..=8`。
    InvalidWeightTierCount,
    /// `k` 不在 `1..=64`；或 `min_active_floor` 分组映射长度与 `k` 不符 /
    /// 组号越界（`>= MAX_FLOOR_GROUPS`）。
    InvalidClassCount,
    /// worker 数不在 `1..=1024`。
    InvalidWorkerCount,
    /// 未显式设置 `sticky_mode`。
    StickyModeRequired,
    /// 未显式调用 `fairness_dispatch_cap`（即使要 `None` 也须显式调用）。
    FairnessCapRequired,
    /// `fairness_dispatch_cap` 为 `Some(0)`（必须为 `None` 或 `Some(M >= 1)`）；
    /// 自适应策略启用时 `fairness_dispatch_cap` 非 `Some(M >= 1)` 同样映射到本变体返回。
    InvalidFairnessCap,
    /// 未显式设置 `close_pool_policy`。
    ClosePolicyRequired,
    /// `BoundedStickyImmersion` 的 `max_batch_q == 0`；自适应策略要求
    /// `BoundedStickyImmersion` 或 `q_ladder` 阶梯/q_base 校验失败同样映射到本变体返回。
    InvalidStickyBatch,
    /// 动态升降档模式要求 `w == 4`。
    DynamicTierRequiresFourTiers,
    /// 动态升降档模式要求 `fairness_dispatch_cap` 为 `Some(M)` 且 `M >= 1`。
    DynamicTierRequiresFairnessCap,
    /// `fall_threshold` 未严格小于 `rise_threshold`。
    InvalidAutoTierThresholds,
    /// 自动升降档 `initial_tier` / `max_tier` 越界；自适应策略与 legacy
    /// `DynamicTierPlugin` 互斥冲突或非阶梯类数值域字段校验失败同样映射到本变体返回。
    InvalidAutoTierConfig,
    /// `cooldown` 为 0 或小于 `max(hold_window, settle_window)`。
    InvalidAutoTierCooldown,
    /// 元数据预算小于初始桶容量字节。
    MetadataBudgetSmallerThanBase {
        /// 初始预分配桶容量字节。
        base_bytes: usize,
        /// 配置的预算上限。
        budget: usize,
    },
    /// OS worker 线程创建失败（已回收已启动 worker）。
    WorkerSpawnFailed,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "class-basin config error: {self:?}")
    }
}

impl std::error::Error for ConfigError {}

/// 自适应调度策略配置错误（FP-1 冻结的独立新公开类型，V4.0 §2.3/§2.5；additive
/// semver 合规——绝不向既有 `ConfigError` 增补变体）。
///
/// Wave 2B/3 的 `TieredBasinAdaptivePolicy::validate` 与 builder 自适应校验使用本
/// 类型返回字段级错误；`build()` 需要经由 `ConfigError` 汇报时映射到既有
/// `InvalidFairnessCap` / `InvalidStickyBatch` / `InvalidAutoTierConfig`
/// （三者的 rustdoc 已注明该映射约定）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdaptiveConfigError {
    /// 自适应调度策略（`TieredBasinAdaptivePolicy`）与 legacy `DynamicTierPlugin`
    /// 同时开启：两套调度策略互斥，只能二选一。
    ConflictWithLegacy,
    /// 开启自适应策略但 `sticky_mode` 不是 `BoundedStickyImmersion`。
    RequiresBoundedSticky,
    /// 开启自适应策略但 `fairness_dispatch_cap` 不是 `Some(M >= 1)`。
    RequiresFairnessCap,
    /// 自适应配置字段校验失败，携带静态字段错误说明。
    Invalid(&'static str),
}

impl fmt::Display for AdaptiveConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // FP-1 冻结文本（T-08 钉死非空稳定；Wave 2B/3 校验路径消费）
            AdaptiveConfigError::ConflictWithLegacy => f.write_str(
                "adaptive policy error: conflicts with legacy DynamicTierPlugin (only one scheduling policy may be enabled)",
            ),
            AdaptiveConfigError::RequiresBoundedSticky => f.write_str(
                "adaptive policy error: requires sticky_mode == BoundedStickyImmersion",
            ),
            AdaptiveConfigError::RequiresFairnessCap => f.write_str(
                "adaptive policy error: requires fairness_dispatch_cap == Some(M >= 1)",
            ),
            AdaptiveConfigError::Invalid(what) => {
                write!(f, "adaptive policy error: invalid config: {what}")
            }
        }
    }
}

impl std::error::Error for AdaptiveConfigError {}

/// 稠密类槽标识：字段全私有，只能由 `ClassRegistry` 产出。携带 `registry_tag` 防跨注册表串号。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ClassId {
    pub(crate) slot: u32,
    pub(crate) registry_tag: u64,
}

impl ClassId {
    /// 槽位下标（`< K`）。
    pub fn slot(&self) -> u32 {
        self.slot
    }
}

/// `ClassRegistry::id` 越界错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClassIdError {
    /// 下标超出 `K`。
    OutOfRange {
        /// 请求的下标。
        index: u32,
        /// 注册表类数 `K`。
        k: u32,
    },
}

impl fmt::Display for ClassIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange { index, k } => write!(f, "class slot {index} out of range 0..{k}"),
        }
    }
}

impl std::error::Error for ClassIdError {}

/// 类槽注册表（稠密槽位、冻结不复用，与所属执行器共享同一 `registry_tag`）。
#[derive(Clone, Debug)]
pub struct ClassRegistry {
    k: u32,
    registry_tag: u64,
}

impl ClassRegistry {
    /// 创建独立注册表（仅接受 `1..=64`）。
    pub fn new(k: u32) -> Result<Self, ConfigError> {
        if !(1..=K_MAX as u32).contains(&k) {
            return Err(ConfigError::InvalidClassCount);
        }
        Ok(Self {
            k,
            registry_tag: NEXT_REGISTRY_TAG.fetch_add(1, Ordering::Relaxed),
        })
    }

    /// 类槽总数 `K`。
    pub fn len(&self) -> u32 {
        self.k
    }

    /// 是否为空（恒 `false`，因 `K >= 1`）。
    pub fn is_empty(&self) -> bool {
        self.k == 0
    }

    /// 产出稠密槽位 `ClassId`；`slot_index >= K` 返回 `OutOfRange`。
    pub fn id(&self, slot_index: u32) -> Result<ClassId, ClassIdError> {
        if slot_index >= self.k {
            Err(ClassIdError::OutOfRange {
                index: slot_index,
                k: self.k,
            })
        } else {
            Ok(ClassId {
                slot: slot_index,
                registry_tag: self.registry_tag,
            })
        }
    }
}

/// 提交参数。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubmitOptions {
    /// 静态模式：`0..W`，由调用方显式指定恒生效（执行器不改写）；动态插件模式：
    /// 必须填 `0`。映射辅助见 [`weight_tier_from_band`]。
    pub weight_tier: u8,
    /// 本执行器注册表产出的类标识。
    pub class_id: ClassId,
    /// 是否允许协作/未开始取消（`false` 时 `request_cancel` 恒返回 `false`）。
    pub cancellable: bool,
}

/// 单条提交单元（泛型闭包 `F` 在阶段 A/B0 失败时原封保留不拆箱）。
pub struct SubmitItem<H, F> {
    /// 提交选项。
    pub options: SubmitOptions,
    /// 随闭包捕获传递的句柄（例如 `()`、`PooledHandle<T>`、`SharedPooled<T>`）。
    pub handle: H,
    /// 任务闭包。
    pub job: F,
}

impl<H, F> fmt::Debug for SubmitItem<H, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubmitItem")
            .field("options", &self.options)
            .field("job", &"FnOnce(CancelToken, H) -> TaskExit<R>")
            .finish()
    }
}

/// 批次元素类型别名（与 `SubmitItem` 同一结构）。
pub type BatchItem<H, F> = SubmitItem<H, F>;
/// tag/业务带 → 重量档位的纯整数映射辅助（2A 调用侧）。
///
/// 语义：`min(band, tier_count - 1)`——`band` 超出调用方业务档位先验时截断到最高档；
/// `tier_count == 0`（配置防御位）直接返回调用方给定的中性 `fallback_tier`，绝不
/// `tier_count - 1` 下溢 panic。调用方应先写自己的显式映射封装（如
/// `fn tier_for_task(kind: TaskKind) -> u8 { match kind { ... } }`）再以本函数兜底；
/// 框架**不维护任何隐藏 tag→tier 粘性状态，不做墙钟运行时长自动分档学习**——
/// [`SubmitOptions::weight_tier`] 由调用方显式指定恒生效，执行器不改写它。
///
/// # Examples
///
/// ```
/// use skeleton_infra::tiered_basin::weight_tier_from_band;
///
/// // ① 已知业务 tag → 档位（w = 3 层）：调用方显式映射后再换算。
/// fn tier_for_task(kind: u32) -> u32 {
///     match kind {
///         0 => 2, // 关键路径
///         1 => 1, // 常规批
///         _ => 0, // 后台
///     }
/// }
/// // `band` 是调用方业务原始档位值（u32 宽度），本函数返回的才是 u8 档位。
/// assert_eq!(weight_tier_from_band(tier_for_task(0), 0, 3), 2);
/// // ② 未知/超先验 band → 截断到最高档；tier_count == 0 → 中性 fallback。
/// assert_eq!(weight_tier_from_band(9, 0, 3), 2);
/// assert_eq!(weight_tier_from_band(5, 0, 0), 0);
/// ```
pub fn weight_tier_from_band(band: u32, fallback_tier: u8, tier_count: u8) -> u8 {
    if tier_count == 0 {
        return fallback_tier;
    }
    (band as usize).min((tier_count - 1) as usize) as u8
}

/// 提交拒绝原因（所有拒绝路径绝不丢弃或半执行调用方闭包/句柄）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SubmitErrorKind {
    /// 执行器已进入 close（Drain 或 Cancel 均拒绝新提交）。
    Closed,
    /// `weight_tier` 越界。
    InvalidTier {
        /// 传入档位。
        got: u8,
        /// 最大合法上界（静态为 `W`，动态为 `1`）。
        max_w: u8,
    },
    /// `class_id.slot >= K`。
    InvalidClass {
        /// 传入槽位。
        got: u32,
        /// 本执行器 `K`。
        max_k: u32,
    },
    /// `ClassId` 的 `registry_tag` 与本执行器不匹配（跨注册表混号）。
    ForeignClassRegistry,
    /// 在途排队软容量已达 `max_pending_tasks`。
    QueueSoftCapExceeded {
        /// 配置的软容量上限。
        cap: usize,
    },
    /// 元数据预算不足（含 B0 后真实 `capacity()` 复核失败）。
    MetadataBudgetExhausted {
        /// 本次需要的额外元数据字节。
        need: usize,
        /// 当前剩余可用预算字节。
        avail: usize,
    },
    /// 阶段 B0 `VecDeque::try_reserve_exact` 分配失败（未入队任何元素）。
    AllocFailed,
}

impl fmt::Display for SubmitErrorKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "class-basin submit error: {self:?}")
    }
}

impl std::error::Error for SubmitErrorKind {}

/// 携带原始输入的提交错误：`into_item()` 原封取回 `SubmitItem` 或完整 `Vec<BatchItem>`。
#[must_use = "错误内含未执行的原任务与句柄所有权，必须显式处理"]
pub struct SubmitErrorOf<T> {
    /// 拒绝原因。
    pub kind: SubmitErrorKind,
    pub(crate) item: T,
}

impl<T> SubmitErrorOf<T> {
    /// 拒绝原因引用。
    pub fn kind(&self) -> &SubmitErrorKind {
        &self.kind
    }

    /// 原封取回未装箱、未 drop 的原始输入。
    pub fn into_item(self) -> T {
        self.item
    }

    /// 借用原始输入。
    pub fn item_ref(&self) -> &T {
        &self.item
    }
}

impl<T> fmt::Debug for SubmitErrorOf<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubmitErrorOf")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

/// 原子批次回执（通过公开字段 `handles` 直接访问句柄 Vec）。
#[must_use = "包含已入队任务的 TaskHandle，丢弃将失去取结果与主动取消能力"]
pub struct BatchReceipt<R> {
    /// 按输入顺序排列的任务句柄。
    pub handles: Vec<TaskHandle<R>>,
}

impl<R> fmt::Debug for BatchReceipt<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BatchReceipt")
            .field("len", &self.handles.len())
            .finish()
    }
}

impl<R> BatchReceipt<R> {
    /// 批内任务数。
    pub fn len(&self) -> usize {
        self.handles.len()
    }

    /// 是否为空批。
    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }
}

/// 泛型阻塞调度接口。
pub trait BlockingDispatcher {
    /// 提交单任务；失败 `Err` 原封退回 `SubmitItem`。
    fn submit<H, F, R>(
        &self,
        item: SubmitItem<H, F>,
    ) -> Result<TaskHandle<R>, SubmitErrorOf<SubmitItem<H, F>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static;

    /// 原子批次提交：全部接受或全部拒绝，拒绝时退回完整原 Vec。
    fn submit_batch<H, F, R>(
        &self,
        items: Vec<BatchItem<H, F>>,
    ) -> Result<BatchReceipt<R>, SubmitErrorOf<Vec<BatchItem<H, F>>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static;
}

/// `TaskHandle` 消费式等待句柄（唯一取结果权，不实现 `Clone`）。
#[must_use = "丢弃 TaskHandle 不会取消任务，只会放弃取结果权（结果记 result_unobserved）"]
pub struct TaskHandle<R> {
    task_id: u64,
    slot: Arc<core::TaskSlot>,
    cancellable: bool,
    marker: PhantomData<fn() -> R>,
}

impl<R> fmt::Debug for TaskHandle<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskHandle")
            .field("task_id", &self.task_id)
            .field("cancellable", &self.cancellable)
            .finish()
    }
}

impl<R: 'static> TaskHandle<R> {
    pub(crate) fn new(task_id: u64, slot: Arc<core::TaskSlot>, cancellable: bool) -> Self {
        Self {
            task_id,
            slot,
            cancellable,
            marker: PhantomData,
        }
    }

    /// 任务诊断标识（等于入队 `enqueue_seq`，严格单调递增）。
    pub fn task_id(&self) -> u64 {
        self.task_id
    }

    /// 请求协作取消：`cancellable == false` 返回 `false`；否则置令牌并返回 `true`。
    /// 只写旁路取消标志，不直接写任务终态。
    pub fn request_cancel(&self) -> bool {
        if !self.cancellable {
            return false;
        }
        self.slot.cancel_token.flag.store(true, Ordering::Release);
        true
    }

    /// 当前已落账的真实 `TaskOutcome`（未落终态返回 `None`；超时后后台补写的终态也会在此反映）。
    ///
    /// 冻结公开观察接口：只读 `TaskOutcome`，与结果 `R` 是否已被 `wait`/`wait_timeout` 取走无关。
    pub fn outcome(&self) -> Option<TaskOutcome> {
        self.slot.outcome()
    }

    /// 非阻塞提取（FP-1 预冻结，V4.0 §2.5.3；Wave 2A async future 的轮询挂点）：
    /// 非终态返回 `None`；终态复用 [`Self::extract_locked`] 映射并交付。
    ///
    /// **为什么返回 `Option<WaitOutcome<R>>` 而不是 `Option<R>`**：`Cancelled` /
    /// `Panicked` / `WorkerExit` 也是终态，必须立即完成 future 并经
    /// `BasinAsyncResult::from_wait` 映射交付；若返回 `Option<R>`，这些终态会永远
    /// 返回 `None` 把 future 挂死。复用 `extract_locked` 保证 `R` 仅交付一次、重复
    /// 观察返回 `Panicked` 哨兵不改 `phase`，且**绝不修改 `wait_deadline`**（不污染
    /// `wait_timeout` 计时指标）。
    ///
    /// `tokio` feature 或单测下编译（`async_bridge` 与 T-03 消费）。
    #[cfg(any(test, feature = "tokio"))]
    pub(crate) fn try_extract(&self) -> Option<WaitOutcome<R>> {
        let mut inner = self.slot.mu.lock().unwrap_or_else(PoisonError::into_inner);
        if !inner.phase.is_terminal() {
            return None;
        }
        Some(Self::extract_locked(&mut inner))
    }

    fn extract_locked(inner: &mut core::SlotInner) -> WaitOutcome<R> {
        match inner.phase {
            core::SlotPhase::Done(TaskOutcome::Completed) => match inner.result.take() {
                Some(boxed) => match boxed.downcast::<R>() {
                    Ok(v) => WaitOutcome::Completed(*v),
                    Err(_) => WaitOutcome::Panicked,
                },
                // 结果已被首次观察取走：固定返回 Panicked 作为非 Completed 哨兵（不改 slot 终态）
                None => WaitOutcome::Panicked,
            },
            core::SlotPhase::Done(TaskOutcome::CancelledBeforeStart) => {
                WaitOutcome::Cancelled(CancelKind::BeforeStart)
            }
            core::SlotPhase::Done(TaskOutcome::CancelledCooperative) => {
                WaitOutcome::Cancelled(CancelKind::Cooperative)
            }
            core::SlotPhase::Done(TaskOutcome::Panicked) => WaitOutcome::Panicked,
            core::SlotPhase::Done(TaskOutcome::WorkerExit) => WaitOutcome::WorkerExit,
            core::SlotPhase::Queued | core::SlotPhase::Running => {
                unreachable!("slot not terminal at extract; invariant violation")
            }
        }
    }

    /// 阻塞等待至终态并消费句柄取回结果（不带超时，调用方需自行保证任务有界返回）。
    ///
    /// 重复观察语义与 `wait_timeout` 一致：`Completed` 结果仅交付一次，已交付后再次观察恒返回
    /// `WaitOutcome::Panicked` 哨兵而不改动 slot 真实终态。
    pub fn wait(self) -> WaitOutcome<R> {
        let out = {
            let mut inner = self.slot.mu.lock().unwrap_or_else(PoisonError::into_inner);
            while !inner.phase.is_terminal() {
                inner = self
                    .slot
                    .cv
                    .wait(inner)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            Self::extract_locked(&mut inner)
        };
        out
    }

    /// 有界等待 `dur`：到期未终态则只置 `timed_out = true` 并返回 `TimedOut`，不写 `TaskOutcome`。
    ///
    /// 重复等待冻结语义（一句话写死）：`Completed` 的 `R` 经 slot `Option::take` 恰好交付一次，
    /// 结果已被首次 `wait`/`wait_timeout` 取走后再次调用 `wait` 或 `wait_timeout` 恒返回非 Completed 的
    /// `WaitOutcome::Panicked` 哨兵（不覆盖 slot 真实终态，`outcome()` 仍为 `Some(TaskOutcome::Completed)`，
    /// `panicked_total` 计数器不增加；非 `Completed` 终态重复观察则幂等返回对应 `Cancelled`/`Panicked`/`WorkerExit`）。
    pub fn wait_timeout(&self, dur: Duration) -> WaitOutcome<R> {
        let start = Instant::now();
        let deadline = start.checked_add(dur);
        let mut inner = self.slot.mu.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.phase.is_terminal() {
            let out = Self::extract_locked(&mut inner);
            drop(inner);
            return out;
        }
        inner.wait_deadline = deadline;
        loop {
            if inner.phase.is_terminal() {
                // 以终态真实落账时间对比等待截止线（而非唤醒时刻），消除 OS 定时器粒度 oversleep
                // 把「截止线内已完成」误判为超时、或把「截止线后完成」误判为 Completed 的抖动。
                let completed_before_deadline =
                    deadline.is_none_or(|d| inner.terminal_at.is_none_or(|t| t < d));
                if completed_before_deadline {
                    let out = Self::extract_locked(&mut inner);
                    drop(inner);
                    return out;
                }
                inner.timed_out = true;
                drop(inner);
                return WaitOutcome::TimedOut;
            }
            let elapsed = start.elapsed();
            let remaining = dur.saturating_sub(elapsed);
            if remaining.is_zero() {
                inner.timed_out = true;
                drop(inner);
                return WaitOutcome::TimedOut;
            }
            // why 50ms 帽：唤醒完全由终态写入的 notify_all 即时驱动；50ms 帽仅作虚假唤醒/OS 时钟粒度兜底，非轮询调度。
            let (g, _) = self
                .slot
                .cv
                .wait_timeout(inner, remaining.min(Duration::from_millis(50)))
                .unwrap_or_else(PoisonError::into_inner);
            inner = g;
        }
    }
}

/// `SliceHandle` 区间校验错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceError {
    /// `start + len` 超出 `u64` 范围。
    Overflow,
    /// 区间超出 backing 长度（含 `len == 0` 但 `start > backing_len`）。
    OutOfBounds {
        /// 起点。
        start: u64,
        /// 长度。
        len: u64,
        /// backing 长度。
        backing_len: u64,
    },
    /// 索引无法转换为平台 `usize`。
    IndexTooLargeForUsize,
}

impl fmt::Display for SliceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "slice handle error: {self:?}")
    }
}

impl std::error::Error for SliceError {}

/// `u64` 宽区间描述符（支持 `> 4 GiB` backing）。payload 本身只通过句柄/切片引用传递，零 payload copy。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SliceHandle {
    /// 起始偏移（字节或元素单位由调用方约定，与 `backing_len` 同单位）。
    pub start: u64,
    /// 区间长度。
    pub len: u64,
}

impl SliceHandle {
    /// 机械边界校验：checked_add 防溢出；`len == 0 && start <= backing_len` 合法（`s..s`）；
    /// `start > backing_len` 即使 `len == 0` 也返回 `OutOfBounds`。
    pub fn validate(self, backing_len: u64) -> Result<std::ops::Range<usize>, SliceError> {
        let end = self
            .start
            .checked_add(self.len)
            .ok_or(SliceError::Overflow)?;
        if end > backing_len {
            return Err(SliceError::OutOfBounds {
                start: self.start,
                len: self.len,
                backing_len,
            });
        }
        let s = usize::try_from(self.start).map_err(|_| SliceError::IndexTooLargeForUsize)?;
        let e = usize::try_from(end).map_err(|_| SliceError::IndexTooLargeForUsize)?;
        Ok(s..e)
    }

    /// 校验后直接切片只读视图（不拷贝 payload 字节）。
    pub fn get<'a>(&self, backing: &'a [u8]) -> Result<&'a [u8], SliceError> {
        let range = self.validate(backing.len() as u64)?;
        Ok(&backing[range])
    }
}

/// 池收敛独立观察结果（不由 `executor_join` 单独承诺外部句柄归零）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolConvergence {
    /// 执行器已 join 且池 `borrowed == 0`：对象全在 idle 或已销毁。
    ExecutorJoinedAndNoBorrowedOut,
    /// 仍有外部句柄持有（`borrowed > 0`）或执行器尚未 join。
    ExternalHandlesOutstanding {
        /// 池外借出数。
        borrowed: usize,
        /// 池内空闲数。
        idle: usize,
    },
    /// 所有外部强引用释放，`Weak<ObjectPool>::upgrade()` 为 `None`（池与剩余 idle 全销毁）。
    PoolDestroyed,
}

/// 独立观察池收敛状态。注意：`Owned`/`SharedPooled` 内部持有池强引用，外部句柄未全释放时池不会销毁。
pub fn observe_pool_convergence<T>(
    pool_weak: &Weak<ObjectPool<T>>,
    executor_joined: bool,
) -> PoolConvergence {
    match pool_weak.upgrade() {
        None => PoolConvergence::PoolDestroyed,
        Some(pool) => {
            let m = pool.metrics();
            drop(pool);
            if executor_joined && m.core.borrowed == 0 {
                PoolConvergence::ExecutorJoinedAndNoBorrowedOut
            } else {
                PoolConvergence::ExternalHandlesOutstanding {
                    borrowed: m.core.borrowed,
                    idle: m.core.idle,
                }
            }
        }
    }
}

/// 单调时钟抽象（测试可注入手动假时钟精确驱动时间片与升降档窗口，零真实 sleep 依赖）。
pub trait BasinClock: Send + Sync {
    /// 当前单调时刻。
    fn now(&self) -> Instant;
}

/// 默认系统单调时钟（`Instant::now()`）。
#[derive(Debug, Default)]
pub struct SystemBasinClock;

impl BasinClock for SystemBasinClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// 执行器快照指标（只读副本；`metadata_used_total = capacity_bytes_used + live_bytes_used`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutorMetrics {
    /// 队列中未开始任务总数。
    pub pending_total: usize,
    /// 已 claim 未清理任务数。
    pub running_total: usize,
    /// `inflight` 非空槽位数（应等于 `running_total`）。
    pub inflight_count: usize,
    /// 存活 worker 数（只在 `WorkerExitGuard::drop` 扣减）。
    pub workers_alive: usize,
    /// 意外退出/未正常清理退出的 worker 累计数。
    pub crashed_workers: u64,
    /// 距上次 floor 兜底已发生的普通 dispatch 次数。
    pub since_last_floor_pop: u64,
    /// 切盆次数（pop 坐标 `(t, c)` 变化次数）。
    pub basin_switches: u64,
    /// 累计正常完成数（含超时后完成）。
    pub completed_total: u64,
    /// 超时之后才完成（`Completed` 且 `timed_out == true`）的任务数。
    pub completed_after_timeout: u64,
    /// 结果从未被句柄取走而在 `TaskSlot` 释放时析构的次数。
    pub result_unobserved: u64,
    /// 未开始即取消终态数。
    pub cancelled_before_start_total: u64,
    /// 协作取消终态数。
    pub cancelled_coop_total: u64,
    /// panic 终态数。
    pub panicked_total: u64,
    /// worker 退出终态数。
    pub worker_exit_total: u64,
    /// 桶环形数组已付账容量字节（单调不减，与真实 `capacity()` 严格对应）。
    pub capacity_bytes_used: usize,
    /// 在途任务元数据字节（仅 `TaskSlot::drop` 退还）。
    pub live_bytes_used: usize,
    /// 已用元数据总字节（`capacity_bytes_used + live_bytes_used <= metadata_budget`）。
    pub metadata_used_total: usize,
    /// 元数据预算上限。
    pub metadata_budget: usize,
    /// 固定桶基座字节 `W * K * size_of::<VecDeque<Envelope>>()`（不含桶内环形数组）。
    pub base_metadata_bytes: usize,
    /// 初始桶预分配真实容量字节。
    pub initial_queue_capacity_bytes: usize,
    /// 排队软容量上限。
    pub max_pending_tasks: usize,
    /// 各类在所有物理层中的排队总数 `class_queue_depth`。
    pub class_queue_depth: Vec<usize>,
}

/// Min-Active Floor 保底只读统计快照（opt-in；additive semver——独立新公开类型，
/// 绝不向既有 `ExecutorMetrics` 增补字段）。`ExecutorBuilder::min_active_floor`
/// 未开启时 [`Executor::min_active_floor_stats`] 返回 `None`。
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MinActiveFloorStats {
    /// 累计通过保底分支认领的次数（公平抽样步骤 0 的认领不计入）。
    pub floor_claims: u64,
    /// 当前各组在途任务数快照（长度 = 映射中最大组号 + 1，`<= MAX_FLOOR_GROUPS`）。
    pub active_by_group: Vec<u32>,
}

/// `join(self)` 收敛报告：仅在全部 worker OS 线程退出并 join 完毕后返回。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinReport {
    /// 已调用 `JoinHandle::join` 的 worker 数（含 `join_timeout` 预 join 的部分）。
    pub workers_joined: usize,
    /// 完成总数（含超时后完成）。
    pub completed_total: u64,
    /// 超时后完成数。
    pub completed_after_timeout: u64,
    /// 未开始取消总数。
    pub cancelled_before_start_total: u64,
    /// 协作取消总数。
    pub cancelled_coop_total: u64,
    /// panic 总数。
    pub panicked_total: u64,
    /// worker 退出终态总数。
    pub worker_exit_total: u64,
}

/// `join_timeout` 非无限阻塞观察结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinObservation {
    /// 执行器收敛（队列/在途/关闭结算均为 0，或 worker 已全部退出）。
    Converged,
    /// 到期仍在运行（真实快照，绝不谎称线程已终止）。
    StillRunning {
        /// 存活 worker 数。
        active_workers: usize,
        /// 排队未开始任务数。
        pending_tasks: usize,
        /// 已 claim 运行中任务数。
        running_tasks: usize,
    },
}

/// `ExecutorBuilder`：构造参数显式化。`sticky_mode`、`fairness_dispatch_cap`、
/// `close_pool_policy` 三项不设默认，未显式调用对应 builder 方法则 `build` 报错。
///
/// # 适用范围（Important）
///
/// `tiered_basin` 面向 **K ≥ 2 的多类别混合、重量档优先级/公平兜底与类别上下文
/// 粘性负载**。纯 **K=1 单类别极短微任务**（拼极限 QPS）不属于本执行器推荐适用
/// 范围，产品层已正式撤回早期『K=1 直通 `<1.03`』吞吐承诺；此类负载请直接使用
/// 默认 `ThreadPool`。静态模式下 [`SubmitOptions::weight_tier`] 由调用方显式指定
/// 恒生效，执行器不改写它；业务侧可用纯函数 [`weight_tier_from_band`] 做
/// tag→档位映射（框架不做任何隐藏 tag→tier 粘性状态，不做墙钟时长学习）。
pub struct ExecutorBuilder {
    k: u32,
    w: u8,
    mode: ExecutorMode,
    sticky: Option<StickyMode>,
    fairness_cap: Option<u64>,
    fairness_cap_set: bool,
    worker_count: usize,
    metadata_budget: usize,
    max_pending_tasks: usize,
    initial_queue_capacity_per_bucket: usize,
    close_pool_policy: Option<ClosePoolPolicy>,
    /// Min-Active Floor 保底分组映射（`Some` 即开启；见
    /// [`Self::min_active_floor`](#method.min_active_floor)）。
    min_active_floor_groups: Option<Vec<u8>>,
    clock: Option<Arc<dyn BasinClock>>,
    #[cfg(feature = "adaptive-policy")]
    adaptive_policy_cfg: Option<TieredBasinAdaptivePolicy>,
    #[cfg(feature = "adaptive-policy")]
    adaptive_q_cfg: Option<AdaptiveQControlConfig>,
    #[cfg(test)]
    test_worker_start_gate: Option<Arc<core::ParkGate>>,
}

impl ExecutorBuilder {
    /// 新建 builder。
    ///
    /// **三个数各管一层，新手最易混淆**：
    ///
    /// - `k`：**tag 类别桶数**（`1..=64`）——任务按 [`SubmitOptions::class_id`] 落进
    ///   哪个类别盆；类别是业务分片（如「图像任务 / 音频任务」），不是并发度。
    /// - `w`：**重量/高度档位层数**（`1..=8`）——每类内部按 [`SubmitOptions::weight_tier`]
    ///   分几层优先级；`w` **不是 worker 线程数**。
    /// - OS 线程数由 [`ExecutorBuilder::worker_count`] 显式设置（默认 4），与
    ///   `k` / `w` 完全独立。
    ///
    /// 参数名不表意的场合可用自解释别名 [`ExecutorBuilder::with_shape`]（等价委托）。
    pub fn new(k: u32, w: u8) -> Self {
        Self {
            k,
            w,
            mode: ExecutorMode::StaticWeightTier,
            sticky: None,
            fairness_cap: None,
            fairness_cap_set: false,
            worker_count: DEFAULT_WORKERS,
            metadata_budget: DEFAULT_METADATA_BUDGET,
            max_pending_tasks: DEFAULT_MAX_PENDING,
            initial_queue_capacity_per_bucket: DEFAULT_INITIAL_BUCKET_CAP,
            close_pool_policy: None,
            min_active_floor_groups: None,
            clock: None,
            #[cfg(feature = "adaptive-policy")]
            adaptive_policy_cfg: None,
            #[cfg(feature = "adaptive-policy")]
            adaptive_q_cfg: None,
            #[cfg(test)]
            test_worker_start_gate: None,
        }
    }

    /// [`Self::new`] 的自解释别名：`k_tags` = tag 类别桶数，`weight_tiers` =
    /// 重量/高度档位层数（OS 线程数仍由 [`Self::worker_count`] 显式设置，不在本
    /// 签名内）。内部委托 [`Self::new`]，行为完全等价。
    ///
    /// # Examples
    ///
    /// ```
    /// use skeleton_infra::tiered_basin::{ClosePoolPolicy, ExecutorBuilder, StickyMode};
    ///
    /// let exec = ExecutorBuilder::with_shape(4, 3) // 4 类别桶 × 3 重量档（不是 4 线程！）
    ///     .sticky_mode(StickyMode::StickyFIFO)
    ///     .fairness_dispatch_cap(Some(64))
    ///     .close_pool_policy(ClosePoolPolicy::DropOnReturn)
    ///     .worker_count(4) // OS 线程数在这里
    ///     .build()
    ///     .expect("config valid");
    /// assert_eq!(exec.class_registry().len(), 4);
    /// ```
    pub fn with_shape(k_tags: u32, weight_tiers: u8) -> Self {
        Self::new(k_tags, weight_tiers)
    }

    #[cfg(test)]
    pub(crate) fn test_worker_start_gate(mut self, gate: Arc<core::ParkGate>) -> Self {
        self.test_worker_start_gate = Some(gate);
        self
    }

    /// 设置静态/动态执行器模式（默认 `StaticWeightTier`）。
    pub fn mode(mut self, mode: ExecutorMode) -> Self {
        self.mode = mode;
        self
    }

    /// 设置粘滞模式（必填）。
    pub fn sticky_mode(mut self, mode: StickyMode) -> Self {
        self.sticky = Some(mode);
        self
    }

    /// 显式设置全局最老任务兜底间隔 `M`（`Some(M >= 1)` 或 `None` 纯粘滞）。必填调用。
    pub fn fairness_dispatch_cap(mut self, cap: Option<u64>) -> Self {
        self.fairness_cap = cap;
        self.fairness_cap_set = true;
        self
    }

    /// 开启「最小驻留执行槽保底（Min-Active Floor）」（opt-in，默认关闭）。
    ///
    /// # 语义
    ///
    /// `group_of_class` 是长度恒等于 `k` 的类→组映射表（下标即类槽位
    /// `c`，与 [`SubmitOptions::class_id`](struct.SubmitOptions.html) 同一索引域，
    /// 元素为组号 `0..MAX_FLOOR_GROUPS`）。开启后，只要某个组 `g` 的队列里有未
    /// 认领任务、且当前正在执行/在途持有该组任务的 worker 数为 0
    /// （`active_by_group[g] == 0`），下一个进入认领的 worker 就会优先从组 `g`
    /// 取走至少 1 个任务执行——保证任何被保底的组都至少有 1 个执行资源在服务
    /// 它，防止重活洪峰抢占全部 worker 让轻活饿死；判据对任何组双向对称（轻活
    /// 洪峰同样能保住会饿死的重活组）。
    ///
    /// # 与其它机制的关系
    ///
    /// - **work-conserving 不空睡**：所有组在途均非零、或挨饿组队列已空时保底
    ///   不触发，worker 照常按粘滞/重量层认领，绝不因固定分组而空睡；
    /// - **不打断正在跑的任务**：保底只影响「下一个认领」的选桶决策，绝不抢占
    ///   或中断已开始执行的任务；
    /// - **优先级**：保底认领分支在公平抽样（`fairness_dispatch_cap` 全局最老
    ///   兜底）之后、粘滞重选与重量层选择之前执行——优先于粘滞 `q_limit` 与
    ///   重量层高低；每次保底触发按普通 dispatch 递增公平计数，`M` 服务机会界
    ///   对全局最老任务仍然成立；
    /// - 多个组同时满足保底条件时，组间与组内统一按「队首 `enqueue_seq` 最小
    ///   （最老未派发任务）」选桶，且选与弹同一个桶（PR #358 审查 C-1 修正：
    ///   绝不出现「小桶贡献最小 seq 却弹其它桶」的钉死）——每次 pop 后该组队首
    ///   seq 严格递增（seq 全局唯一单调），必然轮流服务，不会永久饿死某个组。
    ///
    /// # 参数与错误
    ///
    /// - 组号上限 [`MAX_FLOOR_GROUPS`]（8），合法组号 `0..8`；映射中出现的最大
    ///   组号 + 1 为组数（`n_groups`）。
    /// - `group_of_class.len() != k` 或存在越界组号 ⇒
    ///   [`ConfigError::InvalidClassCount`](enum.ConfigError.html)。
    /// - 组数超过 `worker_count` 不报错（允许超配）：多组同时 `active == 0` 时按
    ///   组最老入队任务公平轮流触发，不会永久饿死某个组；但推荐「保底非空组数
    ///   `<= worker_count`」以获得最快保底响应（每个挨饿组立刻能分到一个空闲/
    ///   轮换 worker）。
    /// - 重复调用以后者覆盖；关闭（不调用本方法）时热路径行为与原产品完全一致
    ///   （`floor` 为 `None`，认领/结算路径零开销直通）。保底统计快照见
    ///   [`Executor::min_active_floor_stats`](struct.Executor.html#method.min_active_floor_stats)。
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    /// use skeleton_infra::tiered_basin::{ClosePoolPolicy, Executor, StickyMode};
    ///
    /// // k=4 类：类 0、1 归「轻」组 0，类 2、3 归「重」组 1（组号 0..8）。
    /// let ex = Executor::builder(4, 3)
    ///     .sticky_mode(StickyMode::BoundedStickyImmersion {
    ///         max_batch_q: 64,
    ///         max_slice_t: Duration::from_secs(1),
    ///     })
    ///     .fairness_dispatch_cap(None) // 关掉全局最老抽样，保底独立生效
    ///     .min_active_floor(vec![0, 0, 1, 1])
    ///     .close_pool_policy(ClosePoolPolicy::DropOnReturn)
    ///     .build()
    ///     .expect("config valid");
    /// let stats = ex.min_active_floor_stats().expect("floor enabled");
    /// assert_eq!(stats.floor_claims, 0);
    /// assert_eq!(stats.active_by_group, vec![0, 0]);
    /// ex.join();
    /// ```
    pub fn min_active_floor(mut self, group_of_class: Vec<u8>) -> Self {
        self.min_active_floor_groups = Some(group_of_class);
        self
    }

    /// 设置 worker 线程数（`1..=1024`，默认 4）。
    pub fn worker_count(mut self, n: usize) -> Self {
        self.worker_count = n;
        self
    }

    /// 设置元数据预算字节（默认 64 MiB，须不小于初始桶容量字节）。
    pub fn metadata_budget(mut self, bytes: usize) -> Self {
        self.metadata_budget = bytes;
        self
    }

    /// 设置排队软容量上限（默认 65536）。
    pub fn max_pending_tasks(mut self, n: usize) -> Self {
        self.max_pending_tasks = n;
        self
    }

    /// 设置每桶初始预分配 `VecDeque` 槽数（默认 16）。
    pub fn initial_queue_capacity_per_bucket(mut self, n: usize) -> Self {
        self.initial_queue_capacity_per_bucket = n;
        self
    }

    /// 设置池句柄归还策略（必填）。
    pub fn close_pool_policy(mut self, policy: ClosePoolPolicy) -> Self {
        self.close_pool_policy = Some(policy);
        self
    }

    /// 注入时钟实现（默认 `SystemBasinClock`）。
    pub fn with_clock(mut self, clock: impl BasinClock + 'static) -> Self {
        self.clock = Some(Arc::new(clock));
        self
    }

    /// 配置 Tiered Basin 专属的 ADP-A 自适应策略（**仅 shadow 观察**，绝不修改调度行为）。
    ///
    /// 本策略只观测窗口指标并记录建议游标/建议批次，绝不改写 `sticky.q_limit`、
    /// 队列顺序、认领逻辑或公平计数；与 legacy `DynamicTierPlugin` 互斥。
    ///
    /// 本方法只保存配置（保持 `build` 幂等与构造期报错模式），实际校验在
    /// [`Self::build`] 执行：未指定 `fairness_dispatch_cap` 或指定 `Some(0)` 按原规则
    /// 返回 `InvalidFairnessCap`；以下自适应校验失败复用既有 [`ConfigError`] 变体返回
    /// （精确字段级原因可先经 [`TieredBasinAdaptivePolicy::validate`] 查询）：
    /// - 与 legacy `DynamicTierPlugin` 冲突 ⇒ [`ConfigError::InvalidAutoTierConfig`]；
    /// - `sticky_mode` 非 `BoundedStickyImmersion` 或 `q_ladder`/`q_base` 阶梯非法 ⇒
    ///   [`ConfigError::InvalidStickyBatch`]；
    /// - `fairness_dispatch_cap` 非 `Some(M >= 1)` ⇒ [`ConfigError::InvalidFairnessCap`]；
    /// - 其余数值域字段非法 ⇒ [`ConfigError::InvalidAutoTierConfig`]。
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    /// use skeleton_infra::tiered_basin::{
    ///     ClosePoolPolicy, Executor, StickyMode, TieredBasinAdaptivePolicy,
    /// };
    ///
    /// let policy = TieredBasinAdaptivePolicy {
    ///     q_ladder: vec![4, 8, 16],
    ///     window_ns: 50_000_000,
    ///     min_samples: 4,
    ///     rise_backlog_permille: 600,
    ///     down_backlog_permille: 200,
    ///     min_idle_ratio_permille: 800,
    ///     rise_streak: 2,
    ///     down_streak: 2,
    ///     cooldown_windows: 1,
    ///     switch_budget_per_epoch: 4,
    ///     epoch_windows: 16,
    ///     ring_cap: 64,
    /// };
    /// let ex = Executor::builder(2, 2)
    ///     .sticky_mode(StickyMode::BoundedStickyImmersion {
    ///         max_batch_q: 4,
    ///         max_slice_t: Duration::from_secs(1),
    ///     })
    ///     .fairness_dispatch_cap(Some(16))
    ///     .close_pool_policy(ClosePoolPolicy::DropOnReturn)
    ///     .adaptive_policy(policy)
    ///     .build()?;
    /// assert_eq!(ex.adaptive_policy_snapshot().cur_idx, 0);
    /// assert!(ex.adaptive_policy_decisions(4).is_empty());
    /// assert_eq!(ex.adaptive_policy_log_stats(), (0, 0));
    /// ex.join();
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[cfg(feature = "adaptive-policy")]
    pub fn adaptive_policy(mut self, policy: TieredBasinAdaptivePolicy) -> Self {
        self.adaptive_policy_cfg = Some(policy);
        self
    }

    /// 开启 ADP-B 主动粘滞调节（opt-in，默认关闭；与 ADP-A shadow 相互独立）。
    ///
    /// ADP-B 在观测窗口闭合点（`sched_mu` 内）作为唯一写者调节 `s.sticky.q_limit`：
    /// 压力连续窗单步降档、零服务红线立即回 `q_base`（`q_ladder[0]`，须等于
    /// `BoundedStickyImmersion::max_batch_q`）、低换盆收益试次自动回滚，并在冷却、
    /// 驻留与 epoch 预算约束下探测升档。要求有界粘滞、非 legacy 模式且配置了
    /// `fairness_dispatch_cap(Some(M >= 1))`。关闭/CloseFlush 时恢复 `q_base`。
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    /// use skeleton_infra::tiered_basin::{
    ///     AdaptiveQControlConfig, ClosePoolPolicy, Executor, StickyMode,
    /// };
    ///
    /// let ex = Executor::builder(2, 2)
    ///     .sticky_mode(StickyMode::BoundedStickyImmersion {
    ///         max_batch_q: 4,
    ///         max_slice_t: Duration::from_secs(1),
    ///     })
    ///     .fairness_dispatch_cap(Some(16))
    ///     .close_pool_policy(ClosePoolPolicy::DropOnReturn)
    ///     .adaptive_q_control(AdaptiveQControlConfig::new(vec![4, 8, 16]))
    ///     .build()?;
    /// assert_eq!(ex.adaptive_q_control_stats().q_limit, 4);
    /// assert_eq!(ex.adaptive_policy_snapshot().q_suggested, 0);
    /// ex.join();
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[cfg(feature = "adaptive-policy")]
    pub fn adaptive_q_control(mut self, config: AdaptiveQControlConfig) -> Self {
        self.adaptive_q_cfg = Some(config);
        self
    }

    /// 校验全部必填项与约束并启动 OS worker 线程。
    pub fn build(self) -> Result<Executor, ConfigError> {
        if !(1..=W_MAX as u8).contains(&self.w) {
            return Err(ConfigError::InvalidWeightTierCount);
        }
        if !(1..=K_MAX as u32).contains(&self.k) {
            return Err(ConfigError::InvalidClassCount);
        }
        // Min-Active Floor 保底映射校验（严禁新增 ConfigError 变体，复用 InvalidClassCount）
        if let Some(map) = &self.min_active_floor_groups {
            if map.len() != self.k as usize
                || map.iter().any(|&g| usize::from(g) >= MAX_FLOOR_GROUPS)
            {
                return Err(ConfigError::InvalidClassCount);
            }
        }
        if !(1..=core::MAX_WORKERS).contains(&self.worker_count) {
            return Err(ConfigError::InvalidWorkerCount);
        }
        let sticky = self.sticky.ok_or(ConfigError::StickyModeRequired)?;
        if matches!(
            sticky,
            StickyMode::BoundedStickyImmersion { max_batch_q: 0, .. }
        ) {
            return Err(ConfigError::InvalidStickyBatch);
        }
        if !self.fairness_cap_set {
            return Err(ConfigError::FairnessCapRequired);
        }
        let close_policy = self
            .close_pool_policy
            .ok_or(ConfigError::ClosePolicyRequired)?;
        #[allow(deprecated)] // legacy 变体校验（gh-346，语句级最小豁免）
        if matches!(self.mode, ExecutorMode::DynamicTierPlugin { .. }) {
            if self.w != 4 {
                return Err(ConfigError::DynamicTierRequiresFourTiers);
            }
            if !matches!(self.fairness_cap, Some(m) if m >= 1) {
                return Err(ConfigError::DynamicTierRequiresFairnessCap);
            }
        }
        if self.fairness_cap == Some(0) {
            return Err(ConfigError::InvalidFairnessCap);
        }
        #[allow(deprecated)]
        if let ExecutorMode::DynamicTierPlugin { cfg } = self.mode {
            if cfg.fall_threshold >= cfg.rise_threshold {
                return Err(ConfigError::InvalidAutoTierThresholds);
            }
            if cfg.initial_tier != 1 || cfg.max_tier >= 4 || cfg.initial_tier > cfg.max_tier {
                return Err(ConfigError::InvalidAutoTierConfig);
            }
            if cfg.cooldown.is_zero() || cfg.cooldown < cfg.hold_window.max(cfg.settle_window) {
                return Err(ConfigError::InvalidAutoTierCooldown);
            }
        }

        #[cfg(feature = "adaptive-policy")]
        if let Some(policy) = &self.adaptive_policy_cfg {
            #[allow(deprecated)] // legacy 变体检查（gh-346，语句级最小豁免）
            let legacy_enabled = matches!(self.mode, ExecutorMode::DynamicTierPlugin { .. });
            let (sticky_bounded, q_base) = match sticky {
                StickyMode::BoundedStickyImmersion { max_batch_q, .. } => (true, max_batch_q),
                StickyMode::StickyFIFO => (false, 0),
            };
            if let Err(err) =
                policy.validate(q_base, legacy_enabled, sticky_bounded, self.fairness_cap)
            {
                use AdaptiveConfigError as E;
                return Err(match err {
                    E::ConflictWithLegacy => ConfigError::InvalidAutoTierConfig,
                    E::RequiresBoundedSticky => ConfigError::InvalidStickyBatch,
                    E::RequiresFairnessCap => ConfigError::InvalidFairnessCap,
                    E::Invalid(what)
                        if what.starts_with("q_ladder") || what.starts_with("q_base") =>
                    {
                        ConfigError::InvalidStickyBatch
                    }
                    E::Invalid(_) => ConfigError::InvalidAutoTierConfig,
                });
            }
        }

        #[cfg(feature = "adaptive-policy")]
        if let Some(q_cfg) = &self.adaptive_q_cfg {
            #[allow(deprecated)] // legacy 变体检查（gh-346，语句级最小豁免）
            let legacy_enabled = matches!(self.mode, ExecutorMode::DynamicTierPlugin { .. });
            let (sticky_bounded, q_base) = match sticky {
                StickyMode::BoundedStickyImmersion { max_batch_q, .. } => (true, max_batch_q),
                StickyMode::StickyFIFO => (false, 0),
            };
            if let Err(err) =
                q_cfg.validate(q_base, legacy_enabled, sticky_bounded, self.fairness_cap)
            {
                use AdaptiveConfigError as E;
                return Err(match err {
                    E::ConflictWithLegacy => ConfigError::InvalidAutoTierConfig,
                    E::RequiresBoundedSticky => ConfigError::InvalidStickyBatch,
                    E::RequiresFairnessCap => ConfigError::InvalidFairnessCap,
                    E::Invalid(what)
                        if what.starts_with("q_ladder") || what.starts_with("q_base") =>
                    {
                        ConfigError::InvalidStickyBatch
                    }
                    E::Invalid(_) => ConfigError::InvalidAutoTierConfig,
                });
            }
        }

        let w = self.w as usize;
        let k = self.k as usize;
        let mut queues = Vec::with_capacity(w);
        let mut tag_len = Vec::with_capacity(w);
        let mut accounted = Vec::with_capacity(w);
        let mut initial_cap_bytes = 0usize;
        for _ in 0..w {
            let mut row = Vec::with_capacity(k);
            let mut lens = Vec::with_capacity(k);
            let mut acc_row = Vec::with_capacity(k);
            for _ in 0..k {
                let q: VecDeque<core::Envelope> =
                    VecDeque::with_capacity(self.initial_queue_capacity_per_bucket);
                let cap = q.capacity();
                initial_cap_bytes = initial_cap_bytes
                    .saturating_add(cap.saturating_mul(std::mem::size_of::<core::Envelope>()));
                lens.push(0u32);
                acc_row.push(cap);
                row.push(q);
            }
            queues.push(row);
            tag_len.push(lens);
            accounted.push(acc_row);
        }
        if initial_cap_bytes > self.metadata_budget {
            return Err(ConfigError::MetadataBudgetSmallerThanBase {
                base_bytes: initial_cap_bytes,
                budget: self.metadata_budget,
            });
        }

        // V4.0 §2.1：legacy 状态整体堆装箱，仅 DynamicTierPlugin 模式 Some
        #[allow(deprecated)]
        let legacy_auto = match self.mode {
            ExecutorMode::DynamicTierPlugin { cfg } => {
                Some(Box::new(LegacyAutoState::new(true, cfg)))
            }
            ExecutorMode::StaticWeightTier => None,
        };
        let inflight = (0..self.worker_count)
            .map(|_| core::CacheLine(None))
            .collect();
        let registry_tag = NEXT_REGISTRY_TAG.fetch_add(1, Ordering::Relaxed);
        let close_pool_policy_shared = Arc::new(PoolPolicyShared {
            policy: close_policy,
            pool_open: AtomicBool::new(true),
        });
        let base_metadata_bytes = w
            .saturating_mul(k)
            .saturating_mul(std::mem::size_of::<VecDeque<core::Envelope>>());
        let clock: Arc<dyn BasinClock> = self.clock.unwrap_or_else(|| Arc::new(SystemBasinClock));
        let core = Arc::new(SharedCore {
            sched_mu: Mutex::new(core::SchedState {
                k,
                w,
                mode: self.mode,
                sticky: StickyParams::from(sticky),
                fairness_cap: self.fairness_cap,
                queues,
                tag_len,
                tag_mask: vec![0u64; w],
                tier_mask: 0,
                accounted_capacity: accounted,
                capacity_bytes_used: initial_cap_bytes,
                base_metadata_bytes,
                initial_queue_capacity_bytes: initial_cap_bytes,
                metadata_budget: self.metadata_budget,
                max_pending_tasks: self.max_pending_tasks,
                pending_total: 0,
                running_total: 0,
                settling_cancelled: 0,
                close_state: CloseState::Open,
                inflight,
                workers_alive: 0,
                crashed_workers: 0,
                hot: core::CacheLine(core::ClaimHot {
                    since_last_floor_pop: 0,
                    basin_switches: 0,
                    pops_since_tier_eval: 0,
                    rr_cursor: 0,
                }),
                next_enqueue_seq: 1,
                registry_tag,
                legacy_auto,
                floor: self.min_active_floor_groups.map(|map| {
                    let n_groups = map.iter().copied().max().map_or(0, |g| usize::from(g) + 1);
                    Box::new(core::FloorState {
                        group_of_class: map.into_boxed_slice(),
                        n_groups,
                        active_by_group: [0; MAX_FLOOR_GROUPS],
                        floor_claims: 0,
                    })
                }),
                #[cfg(feature = "adaptive-policy")]
                adp: None,
                #[cfg(feature = "adaptive-policy")]
                adp_a_enabled: false,
                #[cfg(feature = "adaptive-policy")]
                adpb: None,
            }),
            cv_sched: std::sync::Condvar::new(),
            pool_policy: close_pool_policy_shared,
            clock,
            live_bytes_used: std::sync::atomic::AtomicUsize::new(0),
            completed_total: AtomicU64::new(0),
            completed_after_timeout: AtomicU64::new(0),
            result_unobserved: AtomicU64::new(0),
            cancelled_before_start_total: AtomicU64::new(0),
            cancelled_coop_total: AtomicU64::new(0),
            panicked_total: AtomicU64::new(0),
            worker_exit_total: AtomicU64::new(0),
            #[cfg(test)]
            test_hooks: Mutex::new(core::TestHooks {
                worker_start_gate: self.test_worker_start_gate.clone(),
                ..core::TestHooks::default()
            }),
        });

        // ADP-A / ADP-B 共享窗口时钟状态（s.adp）：任一开启即创建，在 sched_mu 内、worker 启动前初始化。
        #[cfg(feature = "adaptive-policy")]
        if self.adaptive_policy_cfg.is_some() || self.adaptive_q_cfg.is_some() {
            let mut g = core.sched_mu.lock().unwrap_or_else(PoisonError::into_inner);
            let now = core.clock.now();
            let initial_backlog = g.pending_total as u64;
            if let Some(policy) = self.adaptive_policy_cfg {
                g.adp = Some(Box::new(adaptive::AdaptiveState::new(
                    now,
                    policy,
                    initial_backlog,
                )));
                g.adp_a_enabled = true;
            } else if let Some(q_cfg) = &self.adaptive_q_cfg {
                // 仅开 ADP-B 时的内部占位 policy：永不传给 evaluate_window（adp_a_enabled=false），
                // 其 window_ns / min_samples 与 ADP-B 对齐供既有窗口闭合判定复用。
                let placeholder = TieredBasinAdaptivePolicy {
                    q_ladder: q_cfg.q_ladder.clone(),
                    window_ns: q_cfg.window_ns,
                    min_samples: q_cfg.min_samples,
                    rise_backlog_permille: 600,
                    down_backlog_permille: 200,
                    min_idle_ratio_permille: 800,
                    rise_streak: 1,
                    down_streak: 1,
                    cooldown_windows: 0,
                    switch_budget_per_epoch: 1,
                    epoch_windows: 1,
                    ring_cap: 1,
                };
                g.adp = Some(Box::new(adaptive::AdaptiveState::new(
                    now,
                    placeholder,
                    initial_backlog,
                )));
            }
            if let Some(q_cfg) = self.adaptive_q_cfg {
                let k = g.k;
                let initial_switches = g.hot.0.basin_switches;
                let initial_q = q_cfg.q_ladder[0];
                g.adpb = Some(Box::new(adpb::AdpQRuntime::new(q_cfg, k, initial_switches)));
                g.sticky.q_limit = initial_q;
            }
        }

        let mut handles = Vec::with_capacity(self.worker_count);
        for i in 0..self.worker_count {
            {
                let mut g = core.sched_mu.lock().unwrap_or_else(PoisonError::into_inner);
                g.workers_alive += 1;
            }
            let thread_core = Arc::clone(&core);
            match std::thread::Builder::new()
                .name(format!("basin-gate1-{i}"))
                .spawn(move || core::worker_main(i, thread_core))
            {
                Ok(h) => handles.push(h),
                Err(_) => {
                    {
                        let mut g = core.sched_mu.lock().unwrap_or_else(PoisonError::into_inner);
                        g.workers_alive -= 1;
                    }
                    core::close_core(&core, CloseMode::Cancel);
                    for h in handles {
                        let _ = h.join();
                    }
                    return Err(ConfigError::WorkerSpawnFailed);
                }
            }
        }

        Ok(Executor {
            core,
            join_handles: Mutex::new(Some(handles)),
            registry: ClassRegistry {
                k: self.k,
                registry_tag,
            },
            joined: false,
            prejoined_workers: 0,
        })
    }
}

/// 二维类盆执行器（外壳单所有者；内部共享状态在 `Arc<SharedCore>` 中由 worker 安全持有）。
///
/// `Drop` 外壳时若未 `join` 只触发 `close(CloseMode::Drain)` 不阻塞死等；仍在运行的
/// worker 凭各自持有的 `Arc<SharedCore>` 跑完剩余任务后自行退出（未 join 的 OS 线程
/// 句柄由标准库 detach 回收），绝不发生悬垂引用或强杀 OS 线程。
pub struct Executor {
    core: Arc<SharedCore>,
    join_handles: Mutex<Option<Vec<std::thread::JoinHandle<()>>>>,
    registry: ClassRegistry,
    joined: bool,
    /// `join_timeout` 已提前 join 掉的 worker 数（`join()` 的 `workers_joined` 必须并入计数，
    /// 否则预 join 后再 `join()` 会少报已 join worker 总数）。
    prejoined_workers: usize,
}

impl fmt::Debug for Executor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("Executor")
            .field("k", &self.registry.k)
            .field("w", &g.w)
            .field("close_state", &g.close_state)
            .field("pending_total", &g.pending_total)
            .field("workers_alive", &g.workers_alive)
            .finish()
    }
}

impl Executor {
    /// 新建 `ExecutorBuilder`。
    pub fn builder(k: u32, w: u8) -> ExecutorBuilder {
        ExecutorBuilder::new(k, w)
    }

    /// 本执行器绑定的类注册表（用外部独立 `ClassRegistry::new` 产出的 `ClassId` 会因
    /// `registry_tag` 不匹配收到 `SubmitErrorKind::ForeignClassRegistry`）。
    pub fn class_registry(&self) -> &ClassRegistry {
        &self.registry
    }

    /// 取本执行器的第 `slot_index` 个类标识。
    pub fn class_id(&self, slot_index: u32) -> Result<ClassId, ClassIdError> {
        self.registry.id(slot_index)
    }

    /// 提交单任务（单任务专用 A/B0/B1 原子核心，与批次语义逐分支等价，失败原封退回
    /// `SubmitItem`；热路径零 `Vec` 中间分配）。
    ///
    /// # 适用范围（Important）
    ///
    /// `tiered_basin` 面向 **K ≥ 2 的多类别混合、重量档优先级/公平兜底与类别上下文
    /// 粘性负载**。纯 **K=1 单类别极短微任务**（拼极限 QPS）不属于本执行器推荐适用
    /// 范围，产品层已正式撤回早期『K=1 直通 `<1.03`』吞吐承诺；此类负载请直接使用
    /// 默认 `ThreadPool`。静态模式下 [`SubmitOptions::weight_tier`] 由调用方显式
    /// 指定恒生效，执行器不改写它；业务侧可用纯函数 [`weight_tier_from_band`]
    /// 做 tag→档位映射。
    pub fn submit<H, F, R>(
        &self,
        item: SubmitItem<H, F>,
    ) -> Result<TaskHandle<R>, SubmitErrorOf<SubmitItem<H, F>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
    {
        // 单任务热路径：不经 Vec 中间分配（与批次 A/B0/B1 语义逐分支等价）
        core::submit_one_core(&self.core, item)
    }

    /// 原子批次提交：全部接受或全部拒绝，绝无任何半批对 worker 可见。
    pub fn submit_batch<H, F, R>(
        &self,
        items: Vec<BatchItem<H, F>>,
    ) -> Result<BatchReceipt<R>, SubmitErrorOf<Vec<BatchItem<H, F>>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
    {
        core::submit_items_core(&self.core, items).map(|handles| BatchReceipt { handles })
    }

    /// 将池 `Owned` 包装成绑定本执行器 `ClosePoolPolicy` 的单所有者句柄。
    pub fn wrap_owned<T>(&self, owned: Owned<T>) -> PooledHandle<T> {
        PooledHandle::from_core(PooledHandleCore::new(
            owned,
            Arc::clone(&self.core.pool_policy),
        ))
    }

    /// 将池 `Owned` 直接包装成共享句柄。
    pub fn wrap_shared<T>(&self, owned: Owned<T>) -> SharedPooled<T> {
        SharedPooled::from_owned(owned, Arc::clone(&self.core.pool_policy))
    }

    /// 首次调用原子切换 `Open -> Closing(mode)`、置 `pool_open = false` 并唤醒全部 worker，返回 `true`。
    /// 重复或并发后续调用返回 `false` 且不修改已生效的 CloseMode。
    pub fn close(&self, mode: CloseMode) -> bool {
        core::close_core(&self.core, mode)
    }

    /// 触发 `close(Drain)`（若已 `close(Cancel)` 则保留原模式不篡改），join 全部 worker OS 线程后返回。
    ///
    /// 返回时严格保证：全部 worker 已退出；每个 accepted 任务终态已恰好一次写入；`running_total == 0`、
    /// `pending_total == 0`、所有 `inflight` 为空；队列与闭包中未交付的句柄均已按策略释放。
    /// **不承诺**外部调用方仍持有的 `SharedPooled`/`Owned` 已回池（请用 `observe_pool_convergence`）。
    ///
    /// `workers_joined` = 本调用实际 join 的句柄数 + 此前 `join_timeout` 已预 join 的句柄数
    /// （`prejoined_workers`），保证先 `join_timeout` 后 `join()` 仍报告全部 worker 总数。
    pub fn join(mut self) -> JoinReport {
        self.close(CloseMode::Drain);
        let handles = self
            .join_handles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let mut workers_joined = self.prejoined_workers;
        if let Some(handles) = handles {
            for h in handles {
                let _ = h.join();
                workers_joined += 1;
            }
        }
        self.joined = true;
        let m = self.metrics_snapshot();
        JoinReport {
            workers_joined,
            completed_total: m.completed_total,
            completed_after_timeout: m.completed_after_timeout,
            cancelled_before_start_total: m.cancelled_before_start_total,
            cancelled_coop_total: m.cancelled_coop_total,
            panicked_total: m.panicked_total,
            worker_exit_total: m.worker_exit_total,
        }
    }

    /// 非无限阻塞等待收敛。到期未收敛返回真实快照 `StillRunning`；绝不强杀 OS 线程。
    ///
    /// 收敛判定（返回 [`JoinObservation::Converged`]）：`workers_alive == 0`（全部 worker OS
    /// 线程已退出，通常此前已 `close`）**或**执行器已 quiescent（`pending_total == 0` 且
    /// `running_total == 0` 且 `settling_cancelled == 0`，即便尚未调用 `close`）即返回
    /// `Converged`。`Converged` 分支会对已 finish 的 worker 句柄先行 join 并计入
    /// `prejoined_workers`；这些句柄随后不再出现在 `join()` 的剩余列表中，因此 `join()`
    /// 的 `workers_joined` 必须并入该预 join 计数，才能如实报告全部已 join worker 总数。
    /// 本调用**不改变关闭状态**（不代替 `close`，也不写任何任务终态）。
    pub fn join_timeout(&mut self, dur: Duration) -> JoinObservation {
        let start = Instant::now();
        loop {
            let g = self
                .core
                .sched_mu
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if g.workers_alive == 0 || core::quiescent_locked(&g) {
                let mut handles_guard = self
                    .join_handles
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                if let Some(handles) = handles_guard.as_mut() {
                    let mut still = Vec::new();
                    for h in handles.drain(..) {
                        if h.is_finished() {
                            let _ = h.join();
                            // 预 join 落账：join() 的 workers_joined 必须并入，否则少报
                            self.prejoined_workers += 1;
                        } else {
                            still.push(h);
                        }
                    }
                    *handles = still;
                }
                return JoinObservation::Converged;
            }
            let remaining = dur.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                return JoinObservation::StillRunning {
                    active_workers: g.workers_alive,
                    pending_tasks: g.pending_total,
                    running_tasks: g.running_total,
                };
            }
            let (g2, _) = self
                .core
                .cv_sched
                .wait_timeout(g, remaining.min(Duration::from_millis(20)))
                .unwrap_or_else(PoisonError::into_inner);
            drop(g2);
        }
    }

    /// Min-Active Floor 保底只读统计快照（`sched_mu` 锁内读取，保证快照一致）。
    ///
    /// 未调用 [`ExecutorBuilder::min_active_floor`](struct.ExecutorBuilder.html#method.min_active_floor)
    /// 时返回 `None`；开启时返回 `Some`。`floor_claims` 为累计通过保底分支认领的
    /// 次数，`active_by_group` 为当前各组在途任务数快照。
    pub fn min_active_floor_stats(&self) -> Option<MinActiveFloorStats> {
        let g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        g.floor.as_ref().map(|f| MinActiveFloorStats {
            floor_claims: f.floor_claims,
            active_by_group: f.active_by_group[..f.n_groups].to_vec(),
        })
    }

    /// 诊断指标快照（读 `sched_mu` 下计数与无锁原子终态计数器）。
    pub fn metrics_snapshot(&self) -> ExecutorMetrics {
        let g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        core::metrics_snapshot_locked(&self.core, &g)
    }

    /// 读取当前 ADP-A shadow 策略只读快照（Copy；不暴露内部引用、不改调度）。
    ///
    /// 未配置 [`ExecutorBuilder::adaptive_policy`] 时返回全零默认快照（`q_suggested == 0`、
    /// `mode_state == Observing`）。`FallbackLatched` 状态在 Executor 生命周期内锁存，
    /// 恢复只能新建 `Executor`。
    ///
    /// # Examples
    ///
    /// ```
    /// use std::time::Duration;
    /// use skeleton_infra::tiered_basin::{ClosePoolPolicy, Executor, StickyMode};
    ///
    /// let ex = Executor::builder(2, 2)
    ///     .sticky_mode(StickyMode::BoundedStickyImmersion {
    ///         max_batch_q: 4,
    ///         max_slice_t: Duration::from_secs(1),
    ///     })
    ///     .fairness_dispatch_cap(Some(16))
    ///     .close_pool_policy(ClosePoolPolicy::DropOnReturn)
    ///     .build()?;
    /// assert_eq!(ex.adaptive_policy_snapshot().q_suggested, 0);
    /// ex.join();
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[cfg(feature = "adaptive-policy")]
    pub fn adaptive_policy_snapshot(&self) -> AdaptivePolicySnapshot {
        let g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !g.adp_a_enabled {
            return AdaptivePolicySnapshot::default();
        }
        g.adp
            .as_ref()
            .map_or_else(AdaptivePolicySnapshot::default, |a| a.snapshot())
    }

    /// 读取 shadow 决策日志最新 `min(max_n, 存活条数)` 条记录（按 `seq` 从老到新）。
    ///
    /// 锁内仅复制固定尺寸 POD 记录到新建 `Vec`，释放锁后返回；不修改控制状态或调度。
    #[cfg(feature = "adaptive-policy")]
    pub fn adaptive_policy_decisions(&self, max_n: usize) -> Vec<DecisionRecord> {
        let g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !g.adp_a_enabled {
            return Vec::new();
        }
        g.adp
            .as_ref()
            .map_or_else(Vec::new, |a| a.ring.read_latest(max_n))
    }

    /// 返回决策日志统计 `(total_written, dropped_log_count)`（累计写入数与被覆盖丢弃数）。
    #[cfg(feature = "adaptive-policy")]
    pub fn adaptive_policy_log_stats(&self) -> (u64, u64) {
        let g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !g.adp_a_enabled {
            return (0, 0);
        }
        g.adp.as_ref().map_or((0, 0), |a| a.ring.log_stats())
    }

    /// 读取 ADP-B 主动粘滞调节统计快照（`q_limit` 为当前真实生效的批次上限）。
    ///
    /// 未配置 [`ExecutorBuilder::adaptive_q_control`] 时返回当前静态 `q_limit` 与其余字段全 0；
    /// 只配置 ADP-B 时 [`Self::adaptive_policy_snapshot`] 仍返回默认零值（不写 shadow 环）。
    #[cfg(feature = "adaptive-policy")]
    pub fn adaptive_q_control_stats(&self) -> AdaptiveQControlStats {
        let g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match g.adpb.as_ref() {
            Some(b) => b.stats(g.sticky.q_limit),
            None => AdaptiveQControlStats {
                q_limit: g.sticky.q_limit,
                cur_idx: 0,
                windows_total: 0,
                probe_started: 0,
                probe_committed: 0,
                probe_rolled_back: 0,
                pressure_downs: 0,
                redline_drops: 0,
                fallbacks: 0,
            },
        }
    }

    /// 当前在途任务快照：`(task_id, 已运行真实/注入时钟时长)`。
    pub fn inflight_snapshot(&self) -> Vec<(u64, Duration)> {
        let g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let now = self.core.clock.now();
        g.inflight
            .iter()
            .filter_map(|rec| {
                rec.0
                    .as_ref()
                    .map(|r| (r.task_id, now.saturating_duration_since(r.started_at)))
            })
            .collect()
    }

    /// 各类当前自动入队层 `next_enqueue_tier`（长度 `K`）。
    ///
    /// # Legacy / Experimental（默认关闭）
    ///
    /// legacy 动态档插件专用观察口（gh-346，已 `#[deprecated]`）。
    /// 静态模式（`legacy_auto == None`）返回空 `Vec`。
    #[deprecated(
        note = "Legacy experimental plugin (gh-346); use StaticWeightTier or adaptive-policy"
    )]
    pub fn auto_tier_snapshot(&self) -> Vec<u8> {
        let g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match g.legacy_auto.as_ref() {
            Some(la) => la.state.next_enqueue_tier[..g.k].to_vec(),
            None => Vec::new(),
        }
    }

    /// 各类 `(rise_count, fall_count)` 变档累计计数。
    ///
    /// # Legacy / Experimental（默认关闭）
    ///
    /// legacy 动态档插件专用观察口（gh-346，已 `#[deprecated]`）。
    /// 静态模式（`legacy_auto == None`）返回 `(0, 0)`（两个空 `Vec`）。
    #[deprecated(
        note = "Legacy experimental plugin (gh-346); use StaticWeightTier or adaptive-policy"
    )]
    pub fn auto_tier_counts(&self) -> (Vec<u64>, Vec<u64>) {
        let g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match g.legacy_auto.as_ref() {
            Some(la) => (
                la.state.rise_count[..g.k].to_vec(),
                la.state.fall_count[..g.k].to_vec(),
            ),
            None => (Vec::new(), Vec::new()),
        }
    }

    /// 测试/诊断同步评估入口（不经 32-pop 摊销）：在 `sched_mu` 内对所有类先跑升档评估再跑
    /// 降档与计时器清理评估（动态模式外为无操作）。
    #[doc(hidden)]
    pub fn debug_evaluate_tiers_now(&self) {
        let mut g = self
            .core
            .sched_mu
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // depths 先取（求值不触碰队列，恒等）；装箱可变借用期间不再读 g
        let depths = class_depths_locked(&g);
        let k = g.k;
        let now = self.core.clock.now();
        if let Some(la) = g.legacy_auto.as_mut() {
            if la.state.enabled {
                for (c, &depth) in depths.iter().enumerate().take(k) {
                    eval_class_rise_only_locked(&mut la.state, c, depth, now);
                }
                eval_all_fall_and_hygiene_locked(&mut la.state, k, &depths, now);
            }
        }
    }
}

impl BlockingDispatcher for Executor {
    fn submit<H, F, R>(
        &self,
        item: SubmitItem<H, F>,
    ) -> Result<TaskHandle<R>, SubmitErrorOf<SubmitItem<H, F>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
    {
        Executor::submit(self, item)
    }

    fn submit_batch<H, F, R>(
        &self,
        items: Vec<BatchItem<H, F>>,
    ) -> Result<BatchReceipt<R>, SubmitErrorOf<Vec<BatchItem<H, F>>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
    {
        Executor::submit_batch(self, items)
    }
}

impl Drop for Executor {
    fn drop(&mut self) {
        if !self.joined {
            self.close(CloseMode::Drain);
        }
    }
}

#[cfg(feature = "tokio")]
pub mod async_bridge;

#[cfg(test)]
mod pr_a_tests {
    use super::*;

    /// T-47：槽位布局与元数据计费常量矩阵（非 tokio = 128；tokio = 144）。
    ///
    /// 四种 feature 组合（class-basin × tokio）的实测表由各编译面各跑一次本测试
    /// 聚合；本测试断言当前编译面的 `SLOT_META_OVERHEAD_BYTES >= size_of::<TaskSlot>()`
    /// 并打印实测值。紧预算槽数公式：单槽账面 = `size_of::<F>() + SLOT_META_OVERHEAD_BYTES`。
    #[test]
    fn static_cost_layout_and_metadata_budget_matrix() {
        #[cfg(feature = "tokio")]
        let expected = 144usize;
        #[cfg(not(feature = "tokio"))]
        let expected = 128usize;
        assert_eq!(SLOT_META_OVERHEAD_BYTES, expected);
        let slot = std::mem::size_of::<core::TaskSlot>();
        assert!(
            SLOT_META_OVERHEAD_BYTES >= slot,
            "TaskSlot 实测 {slot}B 超出每槽元数据计费帽 {expected}B"
        );
        assert_eq!(
            core::live_charge::<u8>(),
            std::mem::size_of::<u8>() + SLOT_META_OVERHEAD_BYTES,
            "紧预算槽数公式：单槽位账面 = size_of::<F>() + SLOT_META_OVERHEAD_BYTES"
        );
        println!(
            "size_of::<TaskSlot>() = {slot}B; SLOT_META_OVERHEAD_BYTES = {expected}B (tokio={}); live_charge::<u8>() = {}B",
            cfg!(feature = "tokio"),
            core::live_charge::<u8>()
        );

        // M-3（不依赖时钟）：真实 builder 的 metadata_budget 紧边界断言。错误
        // `MetadataBudgetSmallerThanBase { base_bytes }` 携带真实初始桶容量字节，
        // 以 `base + N*live_charge` 边界验证「恰能建 vs 被拒」与紧预算槽数公式。
        let builder = || {
            Executor::builder(2, 2)
                .sticky_mode(StickyMode::StickyFIFO)
                .fairness_dispatch_cap(Some(64))
                .close_pool_policy(ClosePoolPolicy::RetainIdle)
                .worker_count(1)
        };
        let ConfigError::MetadataBudgetSmallerThanBase { base_bytes, budget } =
            builder().metadata_budget(1).build().unwrap_err()
        else {
            panic!("预算 1 必然小于初始桶容量字节");
        };
        assert_eq!(budget, 1);
        // 恰好 base + 1*charge：初始容量账面 + 恰 1 个槽位 charge 可建（紧边界）
        let charge = core::live_charge::<()>();
        let ex = builder()
            .metadata_budget(base_bytes + charge)
            .build()
            .expect("metadata_budget == base + 1*charge 必须恰好可建");
        let c0 = ex.class_id(0).expect("slot 0");
        let mk_item = |c0: ClassId| SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: c0,
                cancellable: true,
            },
            handle: (),
            job: |_, _: ()| TaskExit::Completed(()),
        };
        let _ = ex
            .submit(mk_item(c0))
            .expect("预算恰含 1 个 charge 时首任务必收");
        assert!(
            matches!(
                ex.submit(mk_item(c0)),
                Err(SubmitErrorOf {
                    kind: SubmitErrorKind::MetadataBudgetExhausted { .. },
                    ..
                })
            ),
            "第二任务必因 live_charge 超出 base+1*charge 紧预算被拒"
        );
        ex.join();
        // 反向：base_bytes - 1 必被拒（< 初始桶容量字节）
        assert!(matches!(
            builder().metadata_budget(base_bytes - 1).build(),
            Err(ConfigError::MetadataBudgetSmallerThanBase { .. })
        ));
    }

    /// T-07：纯整数映射截断与 `tier_count == 0` 防下溢（不 panic）。
    #[test]
    fn weight_tier_from_band_mapping_and_zero_tier_guard() {
        assert_eq!(weight_tier_from_band(0, 0, 8), 0);
        assert_eq!(weight_tier_from_band(7, 0, 8), 7);
        assert_eq!(weight_tier_from_band(9, 4, 8), 7, "band 超档截断到最高档");
        assert_eq!(weight_tier_from_band(u32::MAX, 0, 1), 0);
        assert_eq!(
            weight_tier_from_band(3, 5, 0),
            5,
            "tier_count == 0 返回 fallback_tier 不 panic"
        );
        assert_eq!(weight_tier_from_band(u32::MAX, 6, 0), 6);
    }

    /// T-08：FP-1 新公开类型 `AdaptiveConfigError` 的 `Display` 文本冻结（非空稳定；
    /// additive semver——`ConfigError` 零新增变体），并断言既有 `ConfigError`
    /// 变体不受影响。
    #[test]
    fn pr_a_config_error_variants_display_frozen() {
        assert_eq!(
            AdaptiveConfigError::ConflictWithLegacy.to_string(),
            "adaptive policy error: conflicts with legacy DynamicTierPlugin (only one scheduling policy may be enabled)"
        );
        assert_eq!(
            AdaptiveConfigError::RequiresBoundedSticky.to_string(),
            "adaptive policy error: requires sticky_mode == BoundedStickyImmersion"
        );
        assert_eq!(
            AdaptiveConfigError::RequiresFairnessCap.to_string(),
            "adaptive policy error: requires fairness_dispatch_cap == Some(M >= 1)"
        );
        assert_eq!(
            AdaptiveConfigError::Invalid("field x out of range").to_string(),
            "adaptive policy error: invalid config: field x out of range"
        );
        // 既有 ConfigError 变体不受 FP-1 影响（含 Debug 兜底臂非空保持）
        assert!(!ConfigError::StickyModeRequired.to_string().is_empty());
        assert!(!ConfigError::InvalidFairnessCap.to_string().is_empty());
    }
}
