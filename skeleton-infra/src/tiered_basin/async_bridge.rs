//! 外层 async ↔ 内层同步批执行桥接（`tiered_basin` 五层模型的最外层，feature `tokio` 门控）。
//!
//! 职责单一：外层 async 侧管提交、等待、超时与取消联动；内层复用已合入的
//! [`Executor`] 同步批执行公开 API（OS worker 线程阻塞执行闭包），不触碰 Tokio
//! 执行器内核、不改 Reducer 因果 FIFO。
//!
//! # 等待模式（默认 `PollingFallback`，可选 `EventDriven`）
//!
//! - `PollingFallback`（默认，线上默认零变化）：先查 `TaskHandle::try_extract`
//!   终态，前 3 轮 `wake_by_ref` 快查，之后用复用的 `tokio::time::Sleep`（1ms 起
//!   2 倍退避、8ms 帽，`Sleep::reset` 复用不重复分配）挂起等待终态；
//! - `EventDriven`（经 [`AsyncBasinClient::enable_event_driven`] 切换或
//!   [`AsyncBasinClient::with_event_driven`] 构造）：槽位终态写成的锁外挂钩经
//!   `task_notify` 直接唤醒本任务注册的 `Waker`；受预算名额与 `gen`/`reg_id` 状态机
//!   约束，名额满 / `gen` 耗尽 / 槽位被其它登记占用时本任务安全降级回退轮询。
//!
//! 超时完全由外层 `with_timeout` 的独立 `tokio::time` timer（与完成分支 `biased`
//! 竞争、完成优先）裁决，退避轮询函数自身不做任何 deadline 比较。内层闭包 `F`
//! 原样提交，不注入包装 channel、不为每任务钉死 `spawn_blocking` OS 线程。
//!
//! # Examples
//!
//! 外层 async 收派最小环（提交 + 有界等待一步到位；快任务在前几轮 `yield_now`
//! 重查即完成，不付毫秒级 `sleep` 税）：
//!
//! ```
//! use std::time::Duration;
//!
//! use skeleton_infra::tiered_basin::async_bridge::{AsyncBasinClient, BasinAsyncResult};
//! use skeleton_infra::tiered_basin::{
//!     CancelToken, ClosePoolPolicy, Executor, StickyMode, SubmitItem, SubmitOptions, TaskExit,
//! };
//!
//! # fn main() {
//! # let rt = tokio::runtime::Builder::new_current_thread()
//! #     .enable_all()
//! #     .build()
//! #     .expect("tokio runtime");
//! # rt.block_on(async {
//! // 内层执行器：2 类别桶 × 2 重量档 × 2 OS worker（构造期必填三项显式给齐）。
//! let exec = Executor::builder(2, 2)
//!     .sticky_mode(StickyMode::StickyFIFO)
//!     .fairness_dispatch_cap(Some(64))
//!     .close_pool_policy(ClosePoolPolicy::DropOnReturn)
//!     .worker_count(2)
//!     .build()
//!     .expect("config valid");
//! let cid = exec.class_id(0).expect("slot 0 < k");
//!
//! // 外层客户端：Clone 仅增引用计数，可共享给任意多 async 任务。
//! let client = AsyncBasinClient::new(exec);
//!
//! let item = SubmitItem {
//!     options: SubmitOptions { weight_tier: 0, class_id: cid, cancellable: true },
//!     handle: (),
//!     job: |token: CancelToken, _: ()| {
//!         if token.is_cancelled() {
//!             TaskExit::Cancelled
//!         } else {
//!             TaskExit::Completed(42u64)
//!         }
//!     },
//! };
//!
//! match client
//!     .run_async(item, Some(Duration::from_secs(1)))
//!     .await
//!     .expect("executor open")
//! {
//!     BasinAsyncResult::Completed(v) => assert_eq!(v, 42),
//!     other => panic!("trivial task must complete, got {other:?}"),
//! }
//! # });
//! # }
//! ```
//!
//! [`BasinTask`] 持有内层 [`TaskHandle`]（唯一取结果权）：[`BasinTask::outcome`] /
//! [`BasinTask::request_cancel`] 透传观察与取消；[`BasinTask::into_inner`] 是同步侧
//! 逃生口（要在自有线程上下文 `wait` / `wait_timeout` 时取回内层句柄）。
//! [`BasinAsyncResult`] 是扁平结果枚举：`Completed` / `Inner`（内层五态终态透传）/
//! `TimedOut`（附保留句柄）。丢弃 `BasinTask` 只放弃等待与观察权，绝不取消内层任务。
//!
//! # 禁止死等铁律
//!
//! 桥接 future 内**绝不**执行阻塞等待：桥接只走非阻塞 `try_extract` 提取终态与
//! 结果（不碰 Condvar 阻塞路径，也不污染 `wait_timeout` 指标）；同步 `wait()` 仅在
//! 用户经 `into_inner()` 取回句柄后的同步上下文使用；**绝不**在 async 上下文调用
//! `Executor::join()` / `join_timeout()`（同步 join OS 线程会占死 Tokio worker）。执行器 join 属同步侧
//! 职责：经 [`AsyncBasinClient::executor`] 取回 `Arc<Executor>`，丢弃客户端后
//! `Arc::try_unwrap` 在同步上下文 join。本模块亦不调用 `Handle::current().block_on`。
//!
//! # 取消/超时/终态映射表
//!
//! | 内层事件 | 外层桥接观察 | 内层计数影响 |
//! |---|---|---|
//! | 闭包返回 `TaskExit::Completed` | [`BasinAsyncResult::Completed`]（`R` 经 slot 恰好一次交付） | `completed_total` +1（若结果无人取走，slot 释放时计 `result_unobserved`） |
//! | 外层 `with_timeout` 到期 | 先 best-effort `request_cancel()`，返回 [`BasinAsyncResult::TimedOut`] `{ task }`；`task` 保留句柄可继续 `outcome()` / 再次 `request_cancel()` | 按闭包最终走向：`completed_total` 或 `cancelled_coop_total` |
//! | 请求取消后闭包才完成（迟到交付） | 等待已终止时按句柄规则结算：句柄仍在（`TimedOut.task`）则 `outcome()` 可见；句柄已丢弃则结果在 slot 释放时计 `result_unobserved` | `completed_total` +1 |
//! | drop future / drop `BasinTask` | **仅放弃等待与观察权并清理本任务的槽位 waker 注册，不取消内层执行**；显式 `request_cancel()` 才取消 | 由闭包走向决定 |
//! | `close(CloseMode::Cancel)` 摘除队列中 cancellable 任务 | 等待中的 future 收 [`BasinAsyncResult::Inner`]`(`[`TaskOutcome::CancelledBeforeStart`]`)`，绝不挂死 | `cancelled_before_start_total` +1 |
//! | `request_cancel` 早于 worker 认领（未启动取消） | 同上 `Inner(CancelledBeforeStart)` | `cancelled_before_start_total` +1 |
//! | 运行中协作取消（闭包检查 token 后返回 `TaskExit::Cancelled`） | `Inner(CancelledCooperative)` | `cancelled_coop_total` +1 |
//! | 闭包 panic（worker `catch_unwind` 截停） | `Inner(Panicked)` | `panicked_total` +1 |
//! | worker 意外退出兜底 | `Inner(WorkerExit)` | `worker_exit_total` +1 |
//! | `close` 后新提交 | 提交步同步失败：`submit_async`/`run_async` 返回 `Err(SubmitErrorOf)` 原封退回 `SubmitItem`——拒绝**不进** future 结果枚举，保住闭包/句柄所有权 | — |
//!
//! # 共享与零拷贝
//!
//! `Executor::submit/close/metrics_snapshot` 均为 `&self`，客户端以 `Arc<Executor>`
//! 无锁共享给任意多 async 任务（[`Clone`] 仅增引用计数）；**没有任何锁跨 `.await`
//! 持有**，`Executor` 的 `&mut` 方法（`join_timeout`）不在桥接面内。桥接全程只 move
//! `SubmitItem`/`TaskHandle`/`R` 所有权，零 `clone`、零 payload 拷贝。

use std::fmt;
use std::future::{Future, pending, poll_fn};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use super::core::lock;
use super::task_notify::{NotifyBudget, NotifyRegistration, TaskNotifyInner, try_acquire_block};
use super::{
    CancelKind, CancelToken, CloseMode, Executor, ExecutorMetrics, SubmitErrorOf, SubmitItem,
    TaskExit, TaskHandle, TaskOutcome, WaitOutcome,
};

/// 终态轮询基间隔。
const POLL_BASE: Duration = Duration::from_millis(1);
/// 终态轮询间隔帽（完成检测延迟上界）。
const POLL_CAP: Duration = Duration::from_millis(8);
/// 进入退避 `sleep` 前的快查轮数（快任务亚毫秒完成检测）。
const FAST_POLLS: u8 = 3;

/// 单调递增的桥接任务实例登记 id（`task_notify` 账面 `reg_id` 归属标识）。
static NEXT_REG_ID: AtomicU64 = AtomicU64::new(1);

/// 下一轮轮询间隔：2 倍退避，[`POLL_CAP`] 封顶。
fn next_backoff(cur: Duration) -> Duration {
    (cur * 2).min(POLL_CAP)
}

/// 退避档位序列 1ms / 2ms / 4ms / 8ms（`backoff_idx` 0..=3，8ms 封顶）。
fn backoff_dur(backoff_idx: u8) -> Duration {
    let mut d = POLL_BASE;
    for _ in 0..backoff_idx.min(3) {
        d = next_backoff(d);
    }
    d
}

/// 桥接终态交付模式（默认 `PollingFallback` 保持线上默认行为零变化）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompletionMode {
    /// 默认短退避轮询（`wake_by_ref` 快查 + `tokio::time::Sleep` 退避）。
    #[default]
    PollingFallback,
    /// 事件唤醒优先：按 `max_live_notify_blocks` 预算名额注册槽位通知块，
    /// 满员或登记冲突时单任务安全降级轮询。
    EventDriven {
        /// 同一 client group 内允许存活的通知块（`TaskNotifyInner`）个数上限。
        max_live_notify_blocks: usize,
    },
}

/// 事件唤醒配置错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeConfigError {
    /// 预算名额上限 `cap` 不能为 0。
    ZeroBudgetCap,
    /// client group 已存在不同 `cap` 的共享预算账本；保持原配置不变。
    CapConflict {
        /// 当前已生效的预算名额上限。
        existing: usize,
        /// 本次请求的新预算名额上限。
        requested: usize,
    },
}

impl fmt::Display for BridgeConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BridgeConfigError::ZeroBudgetCap => {
                f.write_str("event-driven notify budget cap must be >= 1")
            }
            BridgeConfigError::CapConflict {
                existing,
                requested,
            } => write!(
                f,
                "event-driven notify budget cap conflict: existing {existing}, requested {requested}"
            ),
        }
    }
}

impl std::error::Error for BridgeConfigError {}

/// 同一 `Arc<BridgeClientConfig>` 下共享的配置与预算账本（一把 `cfg_mu` 保护配对）。
pub(crate) struct BridgeClientConfig {
    cfg_mu: Mutex<ClientCfgInner>,
}

struct ClientCfgInner {
    mode: CompletionMode,
    budget: Option<Arc<NotifyBudget>>,
}

/// 外层 async 等待一座内层盆任务的桥接结果（扁平枚举，不强迫用户剥多余包装）。
///
/// 泛型参数与内层 `WaitOutcome<R>` 对齐：`R` 只在 [`BasinAsyncResult::Completed`]
/// 中出现；非 Completed 终态以真实 `TaskOutcome` 原样透传（注意：内层 `TaskOutcome`
/// 是非泛型五态枚举，`R` 的承载由 slot `Option<Box<dyn Any>>` 下沉承担）。
pub enum BasinAsyncResult<R> {
    /// 内层闭包正常返回并交付结果（恰好一次；含「取消请求已发出但闭包未检查标志、
    /// 仍返回 Completed」的诚实路径）。
    Completed(R),
    /// 内层真实终态非 Completed：`CancelledBeforeStart` / `CancelledCooperative` /
    /// `Panicked` / `WorkerExit` 原样透传。
    Inner(TaskOutcome),
    /// 外层超时：已对该任务 best-effort `request_cancel()`（`cancellable == false`
    /// 时为 no-op）。附带保留的 [`BasinTask`] 供继续 `outcome()` 观察或显式再取消；
    /// 丢弃它即按句柄规则放弃观察权（迟到结果计 `result_unobserved`）。
    TimedOut { task: BasinTask<R> },
}

impl<R> BasinAsyncResult<R> {
    /// 终态提取：调用前提是 `outcome()` 已观察到终态（吸收态不可逆 ⇒ `wait()`
    /// 必立即返回，绝不阻塞；`WaitOutcome::TimedOut` 分支在此前提下不可达）。
    fn from_wait(out: WaitOutcome<R>) -> Self {
        match out {
            WaitOutcome::Completed(r) => BasinAsyncResult::Completed(r),
            WaitOutcome::Cancelled(CancelKind::BeforeStart) => {
                BasinAsyncResult::Inner(TaskOutcome::CancelledBeforeStart)
            }
            WaitOutcome::Cancelled(CancelKind::Cooperative) => {
                BasinAsyncResult::Inner(TaskOutcome::CancelledCooperative)
            }
            WaitOutcome::Panicked => BasinAsyncResult::Inner(TaskOutcome::Panicked),
            WaitOutcome::WorkerExit => BasinAsyncResult::Inner(TaskOutcome::WorkerExit),
            WaitOutcome::TimedOut => {
                unreachable!("wait() only called after observed terminal outcome")
            }
        }
    }
}

impl<R: fmt::Debug + 'static> fmt::Debug for BasinAsyncResult<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BasinAsyncResult::Completed(r) => f.debug_tuple("Completed").field(r).finish(),
            BasinAsyncResult::Inner(o) => f.debug_tuple("Inner").field(o).finish(),
            BasinAsyncResult::TimedOut { task } => f
                .debug_struct("TimedOut")
                .field("task_id", &task.task_id())
                .finish_non_exhaustive(),
        }
    }
}

/// 桥接等待任务：持有内层 [`TaskHandle`]（唯一取结果权），提供 `&self` 取消/观察
/// 与 async 等待。
///
/// **drop 语义**：丢弃 `BasinTask`（含丢弃正在 await 的桥接 future）只放弃等待与
/// 观察权，**绝不取消**内层执行；取消必须显式 [`BasinTask::request_cancel`]。
#[must_use = "丢弃 BasinTask 只放弃等待与观察权，不取消内层任务"]
pub struct BasinTask<R> {
    pub(crate) handle: TaskHandle<R>,
    mode: CompletionMode,
    budget: Option<Arc<NotifyBudget>>,
    reg: Option<NotifyRegistration>,
    budget_skipped: bool,
    gen_fallback: bool,
    finished: bool,
    fast_polls: u8,
    backoff_idx: u8,
    poll_sleep: Option<Pin<Box<tokio::time::Sleep>>>,
    reg_id: u64,
}

impl<R> fmt::Debug for BasinTask<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BasinTask")
            .field("inner", &self.handle)
            .finish()
    }
}

/// EventDriven 注册步骤 A 的锁内判定结果（不携带任何 `Waker`）。
enum RegPlan {
    /// 同 `reg_id` 且 `will_wake` 相同：复用既有 waker，不递增 `gen`。
    Reuse(u64),
    /// 槽位可写入新 waker：进入锁外 clone 与步骤 C 安装。
    Install,
    /// 转轮询回退（`gen` 耗尽或槽位被其它 `reg_id` 有效占用）。
    Fallback,
}

/// EventDriven 步骤 C 的安装结果（`old_waker` 单独返回在锁外析构）。
enum InstallOutcome {
    Installed(u64),
    Fallback,
}

impl<R: 'static> BasinTask<R> {
    pub(crate) fn new(
        handle: TaskHandle<R>,
        mode: CompletionMode,
        budget: Option<Arc<NotifyBudget>>,
    ) -> Self {
        Self {
            handle,
            mode,
            budget,
            reg: None,
            budget_skipped: false,
            gen_fallback: false,
            finished: false,
            fast_polls: FAST_POLLS,
            backoff_idx: 0,
            poll_sleep: None,
            reg_id: NEXT_REG_ID.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// 任务诊断标识（透传 [`TaskHandle::task_id`]）。
    pub fn task_id(&self) -> u64 {
        self.handle.task_id()
    }

    /// 请求协作取消（透传；`cancellable == false` 恒返回 `false`）。
    pub fn request_cancel(&self) -> bool {
        self.handle.request_cancel()
    }

    /// 当前已落账真实终态（透传；`None` = 未落终态）。
    pub fn outcome(&self) -> Option<TaskOutcome> {
        self.handle.outcome()
    }

    /// 取回内层同步 [`TaskHandle`]（逃生口）：要在自有线程上下文做 `wait` /
    /// `wait_timeout` 等同步观察时，不被桥接包装挡住。所有权恰好移交一次，本
    /// `BasinTask` 随之消失（此后丢弃句柄即按句柄规则放弃观察权）。
    ///
    /// 若任务此前处于事件驱动注册态，随 `self` 剩余字段析构自动摘除其匹配的
    /// 槽位 waker（本类型自身不实现 `Drop`，移动 `self.handle` 无 E0509）。
    pub fn into_inner(self) -> TaskHandle<R> {
        self.handle
    }

    /// 无外层超时等待终态。内层闭包无界则本 future 无界——有界性属调用方契约。
    ///
    /// 模式取 submit 时的配置快照（[`CompletionMode::PollingFallback`] 走退避
    /// 轮询，[`CompletionMode::EventDriven`] 走事件唤醒并在满员/冲突时降级轮询）。
    pub async fn join_async(self) -> BasinAsyncResult<R> {
        let mut task = self;
        task.completion_fut().await
    }

    /// 有界等待：到期先 best-effort [`BasinTask::request_cancel`]、清理匹配的
    /// waker 注册并做第二次 `try_extract` 复查，仍未完成才返回
    /// [`BasinAsyncResult::TimedOut`]（附保留句柄，且 `finished` 保持 `false`，
    /// 之后仍可 `into_inner` 后 `wait()` 或再次 `join_async`）。
    ///
    /// 截止线基于 `tokio::time::Instant`（与 Tokio timer 同一时钟域）；当 `timeout`
    /// 大到 `Instant::now().checked_add(timeout)` 返回 `None`（如 `Duration::MAX`）
    /// 时按永不超时处理（timer 分支恒 pending，绝不 panic）。同一 poll 内完成与
    /// timer 同时 ready 时由 `biased` 保证完成优先。
    ///
    /// 外层并发 drop 语义：若在完成前从外层 `tokio::select!` 等上下文 drop 掉本
    /// `with_timeout` future，只会经 `reg` 字段 `Drop` 清理槽位 waker 注册，
    /// **绝不调用 `request_cancel`**（只有 timer 分支超时收尾才请求取消）。
    ///
    /// `TimedOut` 返回只表示返回时刻结果尚未被观察，不保证此后不再有任何已提交的
    /// waker 回调（已提交的 wake 回调被契约允许在 timeout 返回后才执行）。
    pub async fn with_timeout(self, timeout: Duration) -> BasinAsyncResult<R> {
        let mut task = self;
        let deadline: Option<tokio::time::Instant> =
            tokio::time::Instant::now().checked_add(timeout);
        let timer = async move {
            match deadline {
                Some(d) => tokio::time::sleep_until(d).await,
                None => pending::<()>().await,
            }
        };
        tokio::pin!(timer);
        let end = {
            let fut = task.completion_fut();
            tokio::pin!(fut);
            tokio::select! {
                biased;
                r = &mut fut => Some(r),
                _ = &mut timer => None,
            }
        };
        match end {
            Some(r) => r,
            None => task.into_timeout_result(),
        }
    }

    fn completion_fut(&mut self) -> impl Future<Output = BasinAsyncResult<R>> + '_ {
        poll_fn(|cx| self.poll_once(cx))
    }

    /// 统一单步驱动入口（`join_async` / `with_timeout` / `Future` 实现共用）。
    /// 终态结果只交付一次：交付后 `finished == true`，再次 poll 返回 `Pending`。
    fn poll_once(&mut self, cx: &mut Context<'_>) -> Poll<BasinAsyncResult<R>> {
        if self.finished {
            return Poll::Pending;
        }
        match self.mode {
            CompletionMode::PollingFallback => self.poll_polling_backoff(cx),
            CompletionMode::EventDriven { .. } => self.poll_event_driven(cx),
        }
    }

    /// 共用退避轮询路径（默认 `PollingFallback` 与 `EventDriven` 降级分支共用）。
    /// 绝不在本函数内比较任何 deadline；超时只由外层 `with_timeout` timer 裁决。
    fn poll_polling_backoff(&mut self, cx: &mut Context<'_>) -> Poll<BasinAsyncResult<R>> {
        if let Some(w) = self.handle.try_extract() {
            self.finished = true;
            drop(self.reg.take());
            return Poll::Ready(BasinAsyncResult::from_wait(w));
        }
        if self.fast_polls > 0 {
            self.fast_polls -= 1;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        let dur = backoff_dur(self.backoff_idx);
        // 仅首轮创建 Sleep；同一档位未到期时收到伪 poll 不 reset 后推截止线
        if self.poll_sleep.is_none() {
            self.poll_sleep = Some(Box::pin(tokio::time::sleep(dur)));
        }
        let sleep_ready = self
            .poll_sleep
            .as_mut()
            .is_some_and(|s| s.as_mut().poll(cx).is_ready());
        if sleep_ready {
            self.backoff_idx = (self.backoff_idx + 1).min(3);
            if let Some(w) = self.handle.try_extract() {
                self.finished = true;
                drop(self.reg.take());
                return Poll::Ready(BasinAsyncResult::from_wait(w));
            }
            // 定时器已触发：重置到下一档位并立即再 poll 一次，确保 timer 挂到当前 cx.waker
            let next_dur = backoff_dur(self.backoff_idx);
            if let Some(s) = self.poll_sleep.as_mut() {
                s.as_mut().reset(tokio::time::Instant::now() + next_dur);
                let _ = s.as_mut().poll(cx);
            }
        }
        Poll::Pending
    }

    /// 惰性获取或申请槽位通知块；名额满/无预算时置 `budget_skipped = true` 返回 `None`。
    fn ensure_notify_block(&mut self) -> Option<Arc<TaskNotifyInner>> {
        let slot_notify = &self.handle.slot.async_notify;
        if slot_notify.get().is_none() {
            let Some(budget) = self.budget.as_ref() else {
                self.budget_skipped = true;
                return None;
            };
            let Some(candidate) = try_acquire_block(budget) else {
                self.budget_skipped = true;
                return None;
            };
            if let Err(unused) = slot_notify.set(candidate) {
                // 并发另一处已抢先 set：本地未入槽的多余 Arc 立即 drop 归还名额
                drop(unused);
            }
        }
        slot_notify.get().map(Arc::clone)
    }

    fn poll_event_driven(&mut self, cx: &mut Context<'_>) -> Poll<BasinAsyncResult<R>> {
        // 1. 快速终态通道（不碰 TaskNotify 锁）
        if let Some(w) = self.handle.try_extract() {
            self.finished = true;
            drop(self.reg.take());
            return Poll::Ready(BasinAsyncResult::from_wait(w));
        }
        if self.budget_skipped || self.gen_fallback {
            return self.poll_polling_backoff(cx);
        }
        // 2. 确保槽位通知块存在
        let Some(notify) = self.ensure_notify_block() else {
            drop(self.reg.take());
            return self.poll_polling_backoff(cx);
        };

        // 3. 步骤 A（锁内纯判断，Waker 的 clone/drop 一律在锁外）
        let my_reg_id = self.reg_id;
        let (plan, old_waker_a) = {
            let mut n = lock(&notify.inner);
            if n.gen_exhausted || (n.waker.is_some() && n.reg_id != my_reg_id) {
                (RegPlan::Fallback, None)
            } else if n
                .waker
                .as_ref()
                .is_some_and(|w| n.reg_id == my_reg_id && w.will_wake(cx.waker()))
            {
                (RegPlan::Reuse(n.reg_gen), None)
            } else if n.gen.checked_add(1).is_none() {
                n.gen_exhausted = true;
                (RegPlan::Fallback, n.waker.take())
            } else {
                (RegPlan::Install, None)
            }
        };
        drop(old_waker_a);

        match plan {
            RegPlan::Fallback => {
                self.gen_fallback = true;
                drop(self.reg.take());
                return self.poll_polling_backoff(cx);
            }
            RegPlan::Reuse(reg_gen) => {
                let need_guard = self
                    .reg
                    .as_ref()
                    .is_none_or(|r| r.reg_id != my_reg_id || r.reg_gen != reg_gen);
                if need_guard {
                    let old_reg = self.reg.replace(NotifyRegistration {
                        notify: Arc::clone(&notify),
                        reg_id: my_reg_id,
                        reg_gen,
                    });
                    drop(old_reg); // 当前无锁，安全析构
                }
            }
            RegPlan::Install => {
                // 步骤 B：锁外 clone Waker（包 Option 供 C 内 take，避免按分支条件 move）
                let mut cloned_waker = Some(cx.waker().clone());
                // 步骤 C：锁内只移动指针与整数；并发状态变化宁可转轮询也不覆盖他人
                let (installed, old_waker_c) = {
                    let mut n = lock(&notify.inner);
                    if n.gen_exhausted || (n.waker.is_some() && n.reg_id != my_reg_id) {
                        (InstallOutcome::Fallback, None)
                    } else if let Some(g) = n.gen.checked_add(1) {
                        let w = cloned_waker.take().expect("cloned waker taken once");
                        let old = n.waker.replace(w);
                        n.gen = g;
                        n.reg_id = my_reg_id;
                        n.reg_gen = g;
                        (InstallOutcome::Installed(g), old)
                    } else {
                        n.gen_exhausted = true;
                        (InstallOutcome::Fallback, n.waker.take())
                    }
                };
                drop(old_waker_c); // 锁外 drop 被替换的旧 waker
                // Installed 分支 Option 已为 None（no-op）；Fallback 分支在锁外 drop 本次 clone
                drop(cloned_waker);
                match installed {
                    InstallOutcome::Installed(g) => {
                        let old_reg = self.reg.replace(NotifyRegistration {
                            notify: Arc::clone(&notify),
                            reg_id: my_reg_id,
                            reg_gen: g,
                        });
                        drop(old_reg); // 锁外 drop 旧登记凭证
                    }
                    InstallOutcome::Fallback => {
                        self.gen_fallback = true;
                        drop(self.reg.take());
                        return self.poll_polling_backoff(cx);
                    }
                }
            }
        }

        // 4. 步骤 D：注册后再查一次 try_extract 防丢唤醒
        if let Some(w) = self.handle.try_extract() {
            self.finished = true;
            drop(self.reg.take());
            Poll::Ready(BasinAsyncResult::from_wait(w))
        } else {
            Poll::Pending
        }
    }

    /// 超时收尾：取消 → 清注册 → 第二次 `try_extract`（完成优先交付）→ `TimedOut`。
    /// 返回 `TimedOut` 时 `finished` 保持 `false`、`reg` 已为 `None`。
    fn into_timeout_result(mut self) -> BasinAsyncResult<R> {
        let _ = self.handle.request_cancel();
        drop(self.reg.take());
        if let Some(w) = self.handle.try_extract() {
            self.finished = true;
            return BasinAsyncResult::from_wait(w);
        }
        BasinAsyncResult::TimedOut { task: self }
    }
}

/// 作为 `Future` 使用时交付一次终态结果；终态交付后再次 poll 恒返回 `Poll::Pending`
/// 而不 panic。超时返回的 `BasinAsyncResult::TimedOut` 内保留的 `task` 因结果未取走，
/// `finished` 仍为 `false`，可继续驱动或 `into_inner`。
impl<R: 'static> Future for BasinTask<R> {
    type Output = BasinAsyncResult<R>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.get_mut().poll_once(cx)
    }
}

/// 外层 async 调用方的轻量可克隆执行器客户端。
///
/// 包装单所有者 [`Executor`] 为 `Arc` 共享提交入口；`Clone` 仅增引用计数并共享
/// 同一份完成模式与通知块预算账本（`cfg_mu` 原子保护模式与预算指针配对）。
#[derive(Clone)]
pub struct AsyncBasinClient {
    exec: Arc<Executor>,
    cfg: Arc<BridgeClientConfig>,
}

impl fmt::Debug for AsyncBasinClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncBasinClient")
            .field("executor", &self.exec)
            .finish()
    }
}

impl AsyncBasinClient {
    /// 包装单所有者 [`Executor`] 为共享客户端（默认 `CompletionMode::PollingFallback`）。
    pub fn new(exec: Executor) -> Self {
        Self {
            exec: Arc::new(exec),
            cfg: Arc::new(BridgeClientConfig {
                cfg_mu: Mutex::new(ClientCfgInner {
                    mode: CompletionMode::default(),
                    budget: None,
                }),
            }),
        }
    }

    /// 构造一个默认开启 EventDriven 模式的新客户端（拥有独立配置与预算账本，不影响其他已存在的客户端；若要在既有客户端组上切换模式请用 `enable_event_driven`）。
    ///
    /// `cap == 0` 返回 `BridgeConfigError::ZeroBudgetCap`（不创建客户端或配置）。
    pub fn with_event_driven(exec: Executor, cap: usize) -> Result<Self, BridgeConfigError> {
        if cap == 0 {
            return Err(BridgeConfigError::ZeroBudgetCap);
        }
        Ok(Self {
            exec: Arc::new(exec),
            cfg: Arc::new(BridgeClientConfig {
                cfg_mu: Mutex::new(ClientCfgInner {
                    mode: CompletionMode::EventDriven {
                        max_live_notify_blocks: cap,
                    },
                    budget: Some(Arc::new(NotifyBudget {
                        cap,
                        held: AtomicUsize::new(0),
                    })),
                }),
            }),
        })
    }

    /// 开启 `EventDriven` 模式（所有 `Clone` 出的 client 共享同一配置与预算账本）。
    ///
    /// - `cap == 0`：在拿锁前直接返回 `BridgeConfigError::ZeroBudgetCap`，不改任何状态；
    /// - 已有预算账本且 `cap` 不同：返回 `CapConflict { existing, requested }`，
    ///   原 `mode` 与 `budget` 保持不变；
    /// - 已有预算账本且 `cap` 相同：幂等切到 `EventDriven`（含从 `PollingFallback` 切回）；
    /// - 尚无预算账本：创建 `Arc<NotifyBudget>` 后切换模式。
    pub fn enable_event_driven(&self, cap: usize) -> Result<(), BridgeConfigError> {
        if cap == 0 {
            return Err(BridgeConfigError::ZeroBudgetCap);
        }
        let mut c = lock(&self.cfg.cfg_mu);
        match c.budget.as_ref() {
            Some(b) if b.cap != cap => Err(BridgeConfigError::CapConflict {
                existing: b.cap,
                requested: cap,
            }),
            Some(_) => {
                c.mode = CompletionMode::EventDriven {
                    max_live_notify_blocks: cap,
                };
                Ok(())
            }
            None => {
                c.budget = Some(Arc::new(NotifyBudget {
                    cap,
                    held: AtomicUsize::new(0),
                }));
                c.mode = CompletionMode::EventDriven {
                    max_live_notify_blocks: cap,
                };
                Ok(())
            }
        }
    }

    /// 切回默认 `PollingFallback` 模式（保留既有预算账本 `Arc` 供后续同 `cap`
    /// 重新启用或向后兼容已提交任务；已提交任务沿用各自 submit 时的快照）。
    pub fn set_polling_fallback(&self) {
        lock(&self.cfg.cfg_mu).mode = CompletionMode::PollingFallback;
    }

    /// 底层执行器共享句柄。同步侧 join 逃生口：丢弃客户端后 `Arc::try_unwrap`
    /// 取回 `Executor`，在自有（非 async）线程上下文 `join`。
    pub fn executor(&self) -> &Arc<Executor> {
        &self.exec
    }

    /// 关闭执行器（透传 [`Executor::close`]）；等待中的桥接 future 按模块映射表
    /// 收到对应终态（`Cancel` 摘除队列任务 ⇒ `Inner(CancelledBeforeStart)`）。
    pub fn close(&self, mode: CloseMode) -> bool {
        self.exec.close(mode)
    }

    /// 便捷 `close(CloseMode::Drain)`。
    pub fn close_drain(&self) -> bool {
        self.close(CloseMode::Drain)
    }

    /// 便捷 `close(CloseMode::Cancel)`。
    pub fn close_cancel(&self) -> bool {
        self.close(CloseMode::Cancel)
    }

    /// 执行器指标快照（透传 [`Executor::metrics_snapshot`]）。
    pub fn metrics_snapshot(&self) -> ExecutorMetrics {
        self.exec.metrics_snapshot()
    }

    /// 同步提交，返回可等待的桥接任务。非阻塞；拒绝时原封退回 `SubmitItem`
    /// （`into_item` 取回闭包与句柄所有权）。
    pub fn submit_async<H, F, R>(
        &self,
        item: SubmitItem<H, F>,
    ) -> Result<BasinTask<R>, SubmitErrorOf<SubmitItem<H, F>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
    {
        let handle = self.exec.submit(item)?;
        // submit 线性化快照：内层提交成功后、构造 BasinTask 前一次 cfg_mu 读取
        // (mode, budget) 配对，之后模式切换不影响该任务的执行与清理。
        let (mode, budget) = {
            let c = lock(&self.cfg.cfg_mu);
            (c.mode, c.budget.clone())
        };
        Ok(BasinTask::new(handle, mode, budget))
    }

    /// 提交 + 等待一步到位：`timeout = Some(d)` 等价
    /// `submit_async(item)?.with_timeout(d)`，`None` 等价 `submit_async(item)?.join_async()`。
    pub async fn run_async<H, F, R>(
        &self,
        item: SubmitItem<H, F>,
        timeout: Option<Duration>,
    ) -> Result<BasinAsyncResult<R>, SubmitErrorOf<SubmitItem<H, F>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
    {
        let task = self.submit_async(item)?;
        Ok(match timeout {
            Some(d) => task.with_timeout(d).await,
            None => task.join_async().await,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ClosePoolPolicy, StickyMode, SubmitOptions};
    use super::*;

    #[test]
    fn wait_outcome_maps_to_bridge_result() {
        let r: BasinAsyncResult<u32> = BasinAsyncResult::from_wait(WaitOutcome::Completed(7));
        assert!(matches!(r, BasinAsyncResult::Completed(7)));
        let r: BasinAsyncResult<u32> =
            BasinAsyncResult::from_wait(WaitOutcome::Cancelled(CancelKind::BeforeStart));
        assert!(matches!(
            r,
            BasinAsyncResult::Inner(TaskOutcome::CancelledBeforeStart)
        ));
        let r: BasinAsyncResult<u32> =
            BasinAsyncResult::from_wait(WaitOutcome::Cancelled(CancelKind::Cooperative));
        assert!(matches!(
            r,
            BasinAsyncResult::Inner(TaskOutcome::CancelledCooperative)
        ));
        let r: BasinAsyncResult<u32> = BasinAsyncResult::from_wait(WaitOutcome::Panicked);
        assert!(matches!(r, BasinAsyncResult::Inner(TaskOutcome::Panicked)));
        let r: BasinAsyncResult<u32> = BasinAsyncResult::from_wait(WaitOutcome::WorkerExit);
        assert!(matches!(
            r,
            BasinAsyncResult::Inner(TaskOutcome::WorkerExit)
        ));
    }

    #[test]
    fn backoff_doubles_then_caps() {
        let mut d = POLL_BASE;
        assert_eq!(d, Duration::from_millis(1));
        d = next_backoff(d);
        assert_eq!(d, Duration::from_millis(2));
        d = next_backoff(next_backoff(d));
        assert_eq!(d, Duration::from_millis(8));
        assert_eq!(next_backoff(d), POLL_CAP);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn smoke_completed_roundtrip() {
        let exec = Executor::builder(2, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::DropOnReturn)
            .worker_count(2)
            .build()
            .expect("executor builds");
        let cid = exec.class_id(0).expect("class slot 0");
        let client = AsyncBasinClient::new(exec);
        let item = SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid,
                cancellable: true,
            },
            handle: (),
            job: |_: CancelToken, _: ()| TaskExit::Completed(42u64),
        };
        match client.run_async(item, Some(Duration::from_secs(2))).await {
            Ok(BasinAsyncResult::Completed(v)) => assert_eq!(v, 42),
            other => panic!("unexpected result {other:?}"),
        }
    }

    // ---- Wave 2A 内部状态机单测（需要读取 task_notify / BasinTask 私有字段）----

    use std::sync::atomic::AtomicBool;
    use std::sync::{PoisonError, Weak};
    use std::task::{RawWaker, RawWakerVTable, Waker};
    use std::time::Instant;

    struct UnitProbe {
        clones: AtomicUsize,
        drops: AtomicUsize,
        lock_target: Mutex<Option<Weak<TaskNotifyInner>>>,
        outside_lock_hits: AtomicUsize,
    }

    impl UnitProbe {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                clones: AtomicUsize::new(0),
                drops: AtomicUsize::new(0),
                lock_target: Mutex::new(None),
                outside_lock_hits: AtomicUsize::new(0),
            })
        }

        fn record(&self) {
            if let Some(target) = lock(&self.lock_target).as_ref().and_then(Weak::upgrade) {
                if target.inner.try_lock().is_ok() {
                    self.outside_lock_hits.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    unsafe fn up_clone(data: *const ()) -> RawWaker {
        let state = unsafe { Arc::from_raw(data as *const UnitProbe) };
        state.clones.fetch_add(1, Ordering::Relaxed);
        std::mem::forget(Arc::clone(&state));
        RawWaker::new(Arc::into_raw(state) as *const (), &UNIT_VTABLE)
    }

    unsafe fn up_wake(data: *const ()) {
        let state = unsafe { Arc::from_raw(data as *const UnitProbe) };
        state.record();
    }

    unsafe fn up_wake_by_ref(data: *const ()) {
        let state = unsafe { Arc::from_raw(data as *const UnitProbe) };
        state.record();
        std::mem::forget(state);
    }

    unsafe fn up_drop(data: *const ()) {
        let state = unsafe { Arc::from_raw(data as *const UnitProbe) };
        state.record();
        state.drops.fetch_add(1, Ordering::Relaxed);
    }

    static UNIT_VTABLE: RawWakerVTable =
        RawWakerVTable::new(up_clone, up_wake, up_wake_by_ref, up_drop);

    fn unit_waker(state: &Arc<UnitProbe>) -> Waker {
        let raw = RawWaker::new(Arc::into_raw(Arc::clone(state)) as *const (), &UNIT_VTABLE);
        // SAFETY：UNIT_VTABLE 回调满足 RawWaker 所有权契约（clone 增 1、drop/wake 减 1）
        unsafe { Waker::from_raw(raw) }
    }

    fn setup_event_client(cap: usize) -> (AsyncBasinClient, super::super::ClassId) {
        let exec = Executor::builder(2, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::DropOnReturn)
            .worker_count(2)
            .build()
            .expect("executor builds");
        let cid = exec.class_id(0).expect("class slot 0");
        let client = AsyncBasinClient::new(exec);
        client
            .enable_event_driven(cap)
            .expect("enable event driven");
        (client, cid)
    }

    fn gated_item(
        cid: super::super::ClassId,
        release: Arc<AtomicBool>,
        val: u64,
    ) -> SubmitItem<(), impl FnOnce(CancelToken, ()) -> TaskExit<u64> + Send + 'static> {
        SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid,
                cancellable: true,
            },
            handle: (),
            job: move |_: CancelToken, _: ()| {
                for _ in 0..20_000 {
                    if release.load(Ordering::Acquire) {
                        return TaskExit::Completed(val);
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                TaskExit::Completed(u64::MAX)
            },
        }
    }

    /// 轮询一次任务直到 `pred` 成立（有界墙钟，不无限自旋）。
    async fn drive_until<R: 'static, F: Fn(&BasinTask<R>) -> bool>(
        task: &mut BasinTask<R>,
        cx: &mut Context<'_>,
        what: &str,
        pred: F,
    ) {
        let start = Instant::now();
        loop {
            if pred(task) {
                return;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "{what} timeout");
            let _ = Pin::new(&mut *task).poll(cx);
            tokio::task::yield_now().await;
        }
    }

    /// T-17：同 waker 重复 poll（`will_wake` 相同）⇒ 不 clone、不递增 `gen`、不替换。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pr_b_waker_same_will_wake_reuses_without_gen_bump() {
        let (client, cid) = setup_event_client(4);
        let release = Arc::new(AtomicBool::new(false));
        let mut task = client
            .submit_async(gated_item(cid, release.clone(), 7))
            .expect("submit");

        let probe = UnitProbe::new();
        let w1 = unit_waker(&probe);
        let mut cx = Context::from_waker(&w1);
        assert!(Pin::new(&mut task).poll(&mut cx).is_pending());

        let block = task
            .reg
            .as_ref()
            .map(|r| Arc::clone(&r.notify))
            .expect("registered");
        let (gen1, reg_gen1) = {
            let n = lock(&block.inner);
            (n.gen, n.reg_gen)
        };
        let clones1 = probe.clones.load(Ordering::Relaxed);
        assert_eq!(clones1, 1, "首次注册恰好 clone 一次");

        for _ in 0..3 {
            assert!(Pin::new(&mut task).poll(&mut cx).is_pending());
        }
        {
            let n = lock(&block.inner);
            assert_eq!(n.gen, gen1, "will_wake 相同不得递增 gen");
            assert_eq!(n.reg_gen, reg_gen1);
            assert_eq!(
                probe.clones.load(Ordering::Relaxed),
                clones1,
                "不得重复 clone"
            );
        }

        release.store(true, Ordering::Release);
        let res = task.join_async().await;
        assert!(matches!(res, BasinAsyncResult::Completed(7)));
        assert!(lock(&block.inner).waker.is_none(), "完成后槽位 waker 已清");
    }

    /// T-18：替换 waker 时旧 waker 的 drop 回调（重入读锁探针）发生在锁外不死锁，
    /// 旧 `NotifyRegistration` 的匹配 drop 不误删新 waker。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pr_b_waker_replace_drop_and_will_wake_outside_lock() {
        let (client, cid) = setup_event_client(4);
        let release = Arc::new(AtomicBool::new(false));
        let mut task = client
            .submit_async(gated_item(cid, release.clone(), 8))
            .expect("submit");

        let probe1 = UnitProbe::new();
        let w1 = unit_waker(&probe1);
        let mut cx1 = Context::from_waker(&w1);
        assert!(Pin::new(&mut task).poll(&mut cx1).is_pending());
        let block = task
            .reg
            .as_ref()
            .map(|r| Arc::clone(&r.notify))
            .expect("registered");
        *lock(&probe1.lock_target) = Some(Arc::downgrade(&block));

        let probe2 = UnitProbe::new();
        let w2 = unit_waker(&probe2);
        let mut cx2 = Context::from_waker(&w2);
        assert!(Pin::new(&mut task).poll(&mut cx2).is_pending());

        assert_eq!(
            probe1.drops.load(Ordering::Relaxed),
            1,
            "被替换的旧槽位 waker 恰好析构一次"
        );
        assert!(probe1.outside_lock_hits.load(Ordering::Relaxed) >= 1);
        {
            let n = lock(&block.inner);
            let w_now = n.waker.as_ref().expect("w2 installed");
            assert!(w_now.will_wake(&w2), "旧 reg drop 不得误删新 waker");
            assert!(!w_now.will_wake(&w1));
        }

        release.store(true, Ordering::Release);
        let res = task.join_async().await;
        assert!(matches!(res, BasinAsyncResult::Completed(8)));
    }

    /// `gen = u64::MAX` 在桥接路径锁存 `gen_exhausted` 并转轮询完成；
    /// 其它 `reg_id` 占用 waker 时不覆盖并转轮询完成。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pr_b_bridge_gen_exhaustion_and_foreign_reg_id_fall_back() {
        let (client, cid) = setup_event_client(4);
        let budget = lock(&client.cfg.cfg_mu).budget.clone().expect("budget");

        // 分支 1：预置 gen = u64::MAX
        let release1 = Arc::new(AtomicBool::new(false));
        let mut task1 = client
            .submit_async(gated_item(cid, release1.clone(), 11))
            .expect("submit 1");
        let block1 = try_acquire_block(&budget).expect("budget block 1");
        lock(&block1.inner).gen = u64::MAX;
        assert!(
            task1
                .handle
                .slot
                .async_notify
                .set(Arc::clone(&block1))
                .is_ok(),
            "fresh slot set 1"
        );
        let p1 = UnitProbe::new();
        let w1 = unit_waker(&p1);
        let mut cx1 = Context::from_waker(&w1);
        assert!(Pin::new(&mut task1).poll(&mut cx1).is_pending());
        assert!(task1.gen_fallback && !task1.budget_skipped);
        {
            let n = lock(&block1.inner);
            assert!(n.gen_exhausted);
            assert_eq!(n.gen, u64::MAX, "gen 不 wrap");
            assert!(n.waker.is_none());
        }
        release1.store(true, Ordering::Release);
        assert!(matches!(
            task1.join_async().await,
            BasinAsyncResult::Completed(11)
        ));

        // 分支 2：槽位已有其它 reg_id 的有效 waker，不覆盖并转轮询完成
        let release2 = Arc::new(AtomicBool::new(false));
        let mut task2 = client
            .submit_async(gated_item(cid, release2.clone(), 22))
            .expect("submit 2");
        let block2 = try_acquire_block(&budget).expect("budget block 2");
        let foreign_probe = UnitProbe::new();
        let foreign_waker = unit_waker(&foreign_probe);
        let foreign_check = foreign_waker.clone();
        let foreign_id = task2.reg_id + 10_000;
        {
            let mut n = lock(&block2.inner);
            n.try_register_waker(foreign_id, 1, foreign_waker)
                .expect("foreign register");
        }
        assert!(
            task2
                .handle
                .slot
                .async_notify
                .set(Arc::clone(&block2))
                .is_ok(),
            "fresh slot set 2"
        );
        let p2 = UnitProbe::new();
        let w2 = unit_waker(&p2);
        let mut cx2 = Context::from_waker(&w2);
        assert!(Pin::new(&mut task2).poll(&mut cx2).is_pending());
        assert!(task2.gen_fallback, "他人占用槽位 waker 应转轮询");
        let preserved_foreign = {
            let n = lock(&block2.inner);
            n.reg_id == foreign_id
                && n.waker
                    .as_ref()
                    .is_some_and(|w| w.will_wake(&foreign_check))
        };
        assert!(preserved_foreign, "不得覆盖他人 reg_id / waker");
        release2.store(true, Ordering::Release);
        assert!(matches!(
            task2.join_async().await,
            BasinAsyncResult::Completed(22)
        ));
    }

    /// 名额在 `BasinTask` 完成且清 waker 后仍占用（槽位 `OnceLock` 持有强引用），
    /// 只有 `TaskHandle`/`TaskSlot` 强引用释放后才归还；`budget_skipped` 任务不受阻。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pr_b_internal_budget_held_released_only_on_slot_drop() {
        let (client, cid) = setup_event_client(1);
        let budget = lock(&client.cfg.cfg_mu).budget.clone().expect("budget");
        let release1 = Arc::new(AtomicBool::new(false));
        let mut task1 = client
            .submit_async(gated_item(cid, release1.clone(), 101))
            .expect("task1");
        let p1 = UnitProbe::new();
        let w1 = unit_waker(&p1);
        let mut cx1 = Context::from_waker(&w1);
        assert!(Pin::new(&mut task1).poll(&mut cx1).is_pending());
        assert_eq!(budget.held(), 1, "首次事件驱动 poll 占 1 名额");

        // cap=1 满员：task2 首 poll 标 budget_skipped 转轮询，执行不受阻
        let release2 = Arc::new(AtomicBool::new(false));
        let mut task2 = client
            .submit_async(gated_item(cid, release2.clone(), 202))
            .expect("task2");
        let p2 = UnitProbe::new();
        let w2 = unit_waker(&p2);
        let mut cx2 = Context::from_waker(&w2);
        assert!(Pin::new(&mut task2).poll(&mut cx2).is_pending());
        assert!(task2.budget_skipped, "名额满应标 budget_skipped");
        assert!(task2.handle.slot.async_notify.get().is_none());
        release2.store(true, Ordering::Release);
        assert!(matches!(
            task2.join_async().await,
            BasinAsyncResult::Completed(202)
        ));
        assert_eq!(budget.held(), 1, "budget_skipped 任务不占名额也不误还名额");

        // task1 完成后只释放 waker，预算仍随 TaskSlot 强引用占用
        release1.store(true, Ordering::Release);
        drive_until(&mut task1, &mut cx1, "task1 ready", |t| t.finished).await;
        assert!(task1.reg.is_none(), "完成后 reg 已清理");
        assert_eq!(budget.held(), 1, "任务完成不得立即归还槽位名额");

        drop(task1); // 释放用户侧 TaskHandle → Arc<TaskSlot> 强引用
        let start = Instant::now();
        while budget.held() != 0 {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "槽位全部强引用释放后预算名额必须归还"
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }

        // 名额归还后新任务可重新走事件驱动完成
        let task3 = client
            .submit_async(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: true,
                },
                handle: (),
                job: |_: CancelToken, _: ()| TaskExit::Completed(303u64),
            })
            .expect("task3");
        assert!(matches!(
            task3.join_async().await,
            BasinAsyncResult::Completed(303)
        ));
    }

    /// 超时收尾第 3 步：清理注册后第二次 `try_extract` 命中终态 ⇒ 完成优先交付
    /// `Completed`（不返回 `TimedOut`），且第 2 步清理幂等无重复 waker 回调。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pr_b_internal_timeout_cleanup_second_try_extract_delivers_completed() {
        let (client, cid) = setup_event_client(4);
        let task = client
            .submit_async(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: true,
                },
                handle: (),
                job: |_: CancelToken, _: ()| TaskExit::Completed(777u64),
            })
            .expect("submit");
        // 不经过 poll_once 提取 R，直接等终态落账后走超时收尾函数
        let start = Instant::now();
        while task.outcome().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "terminal timeout");
            tokio::task::yield_now().await;
        }
        assert!(matches!(
            task.into_timeout_result(),
            BasinAsyncResult::Completed(777)
        ));
    }

    /// M-3：同一档位 Sleep 未到期时外部伪 poll 不得 `reset` 后推截止线；
    /// 只有 sleep 被 poll 到 `Ready` 消费后才推进 `backoff_idx` 并重置。
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn pr_b_backoff_spurious_poll_does_not_push_sleep_deadline() {
        let exec = Executor::builder(2, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::DropOnReturn)
            .worker_count(2)
            .build()
            .expect("executor builds");
        let cid = exec.class_id(0).expect("class slot 0");
        let client = AsyncBasinClient::new(exec); // 默认 PollingFallback
        let release = Arc::new(AtomicBool::new(false));
        let task = client
            .submit_async(gated_item(cid, release.clone(), 88))
            .expect("submit");
        let mut task = task;
        let p = UnitProbe::new();
        let w = unit_waker(&p);
        let mut cx = Context::from_waker(&w);

        // 3 次快查进入退避，第 4 次 poll 创建 1ms 档位的 Sleep（截止线 t0+1ms）
        for _ in 0..4 {
            assert!(Pin::new(&mut task).poll(&mut cx).is_pending());
        }
        assert_eq!(task.backoff_idx, 0);

        // 虚拟时钟前进 0.5ms（未到期），再发 10 次伪 poll：若每次都 reset 会把截止线推到 1.5ms
        tokio::time::advance(Duration::from_micros(500)).await;
        for _ in 0..10 {
            assert!(Pin::new(&mut task).poll(&mut cx).is_pending());
            assert_eq!(task.backoff_idx, 0, "未到期 Sleep 不得推进档位");
        }

        // 推进到 t0+1.1ms（越过原 1ms 截止线但未及 1.5ms）：正确实现应已完成 1ms 档位
        tokio::time::advance(Duration::from_micros(600)).await;
        assert!(Pin::new(&mut task).poll(&mut cx).is_pending());
        assert_eq!(
            task.backoff_idx, 1,
            "Sleep 必须在原截止线触发并推进档位，不能被伪 poll 推后"
        );

        release.store(true, Ordering::Release);
        assert!(matches!(
            task.join_async().await,
            BasinAsyncResult::Completed(88)
        ));
    }

    struct BlockWakeProbe {
        entered_tx: std::sync::mpsc::Sender<()>,
        calls: AtomicUsize,
        finished: AtomicUsize,
        gate: Mutex<bool>,
        cv: std::sync::Condvar,
    }

    unsafe fn bw_clone(data: *const ()) -> RawWaker {
        let state = unsafe { Arc::from_raw(data as *const BlockWakeProbe) };
        std::mem::forget(Arc::clone(&state));
        RawWaker::new(Arc::into_raw(state) as *const (), &BW_VTABLE)
    }

    unsafe fn bw_wake(data: *const ()) {
        let state = unsafe { Arc::from_raw(data as *const BlockWakeProbe) };
        if state.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let _ = state.entered_tx.send(());
            let mut released = state.gate.lock().unwrap_or_else(PoisonError::into_inner);
            let deadline = Instant::now() + Duration::from_secs(5);
            while !*released {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                let (g, _) = state
                    .cv
                    .wait_timeout(released, deadline - now)
                    .unwrap_or_else(PoisonError::into_inner);
                released = g;
            }
            drop(released);
            state.finished.fetch_add(1, Ordering::SeqCst);
        }
    }

    unsafe fn bw_wake_by_ref(data: *const ()) {
        let state = unsafe { Arc::from_raw(data as *const BlockWakeProbe) };
        std::mem::forget(state);
    }

    unsafe fn bw_drop(data: *const ()) {
        let _state = unsafe { Arc::from_raw(data as *const BlockWakeProbe) };
    }

    static BW_VTABLE: RawWakerVTable =
        RawWakerVTable::new(bw_clone, bw_wake, bw_wake_by_ref, bw_drop);

    /// M-2 内部直调：终态线程已锁内 take 走 Waker 且卡在锁外 `wake` 回调里未返回时，
    /// `into_timeout_result` 正常清理（匹配摘除对空槽位幂等）并交付 `Completed`，
    /// 随后放行 `wake` 回调正常返回，引用计数恰好归零（无泄漏/无二次释放）。
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pr_b_into_timeout_result_during_inflight_committed_wake() {
        let (client, cid) = setup_event_client(4);
        let release = Arc::new(AtomicBool::new(false));
        let mut task = client
            .submit_async(gated_item(cid, release.clone(), 555))
            .expect("submit");

        let (tx, rx) = std::sync::mpsc::channel();
        let state = Arc::new(BlockWakeProbe {
            entered_tx: tx,
            calls: AtomicUsize::new(0),
            finished: AtomicUsize::new(0),
            gate: Mutex::new(false),
            cv: std::sync::Condvar::new(),
        });
        let raw = RawWaker::new(Arc::into_raw(Arc::clone(&state)) as *const (), &BW_VTABLE);
        // SAFETY：BW_VTABLE 满足 RawWaker 引用计数所有权契约
        let waker = unsafe { Waker::from_raw(raw) };
        {
            let mut cx = Context::from_waker(&waker);
            assert!(Pin::new(&mut task).poll(&mut cx).is_pending());
        }

        release.store(true, Ordering::Release);
        // 返回时 worker 已在 wake_registered 锁内 take 走 waker，且正卡在锁外 wake 回调内
        rx.recv_timeout(Duration::from_secs(2))
            .expect("committed wake callback entered");
        assert_eq!(state.finished.load(Ordering::SeqCst), 0);

        let res = task.into_timeout_result();
        assert!(matches!(res, BasinAsyncResult::Completed(555)));
        assert_eq!(
            state.finished.load(Ordering::SeqCst),
            0,
            "into_timeout_result 必须在 committed wake 回调返回前完成"
        );

        {
            let mut g = state.gate.lock().unwrap_or_else(PoisonError::into_inner);
            *g = true;
            state.cv.notify_all();
        }
        drop(waker);
        let start = Instant::now();
        while state.finished.load(Ordering::SeqCst) != 1 || Arc::strong_count(&state) != 1 {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "wake cleanup never settled"
            );
            std::thread::yield_now();
        }
    }
}
