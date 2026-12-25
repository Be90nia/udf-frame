//! 外层 async ↔ 内层同步批执行桥接（`tiered_basin` 五层模型的最外层，feature `tokio` 门控）。
//!
//! 职责单一：外层 async 侧管提交、等待、超时与取消联动；内层复用已合入的
//! [`Executor`] 同步批执行公开 API（OS worker 线程阻塞执行闭包），不触碰 Tokio
//! 执行器内核、不改 Reducer 因果 FIFO。
//!
//! # 桥接选型（为什么是 `outcome()` 短退避轮询，而不是每任务一个 `spawn_blocking`）
//!
//! 内层公开面没有完成回调钩子；[`TaskHandle`] 提供非阻塞
//! [`TaskHandle::outcome()`] 观察（`None` = 未落终态）。本桥接选择**短间隔退避
//! 轮询**（[`tokio::time::sleep`]，1ms 起 2 倍递增至 8ms 帽）等待终态，理由：
//!
//! - 不为每个任务钉死一个 Tokio 阻塞池 OS 线程去干等内层 Condvar
//!   （`spawn_blocking(move || handle.wait())` 的形态）；
//! - 不包装用户闭包注入通知 channel——内层闭包 `F` 原样提交，零额外间接层；
//! - 快任务零毫秒税：每轮先查终态，前 3 轮以 `yield_now` 让渡重查（亚毫秒完成
//!   即返回）；仍未终态才进入 1ms 起 2 倍退避、8ms 帽的 `sleep` 轮询——完成检测
//!   延迟为「快任务亚毫秒、慢任务 ≤ 8ms」。批处理型盆负载可接受；需要亚毫秒
//!   完成通知的场景应在调用方自有线程上下文用内层同步 `wait()`。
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
//! 桥接 future 内**绝不**执行阻塞等待：[`TaskHandle::wait()`] 只在 `outcome()`
//! 已观察到终态之后调用（终态五态吸收、只写一次 ⇒ 此刻 `wait()` 立即取结果返回，
//! 不碰 Condvar 阻塞路径）；**绝不**在 async 上下文调用 `Executor::join()` /
//! `join_timeout()`（同步 join OS 线程会占死 Tokio worker）。执行器 join 属同步侧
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
//! | drop future / drop `BasinTask` | **仅放弃等待与观察权，不取消内层执行**；显式 `request_cancel()` 才取消 | 由闭包走向决定 |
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
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::time::sleep;

use super::{
    CancelKind, CancelToken, CloseMode, Executor, ExecutorMetrics, SubmitErrorOf, SubmitItem,
    TaskExit, TaskHandle, TaskOutcome, WaitOutcome,
};

/// 终态轮询基间隔。
const POLL_BASE: Duration = Duration::from_millis(1);
/// 终态轮询间隔帽（完成检测延迟上界）。
const POLL_CAP: Duration = Duration::from_millis(8);
/// 进退避 `sleep` 前的 `yield_now` 快查轮数（快任务亚毫秒完成检测）。
const FAST_POLLS: u32 = 3;

/// 下一轮轮询间隔：2 倍退避，[`POLL_CAP`] 封顶。
fn next_backoff(cur: Duration) -> Duration {
    (cur * 2).min(POLL_CAP)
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
    handle: TaskHandle<R>,
}

impl<R> fmt::Debug for BasinTask<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BasinTask")
            .field("inner", &self.handle)
            .finish()
    }
}

impl<R: 'static> BasinTask<R> {
    pub(crate) fn new(handle: TaskHandle<R>) -> Self {
        Self { handle }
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
    pub fn into_inner(self) -> TaskHandle<R> {
        self.handle
    }

    /// 无外层超时等待终态。内层闭包无界则本 future 无界——有界性属调用方契约。
    ///
    /// 前 `FAST_POLLS` 轮以 `yield_now` 让渡重查（亚毫秒完成的快任务在此返回，
    /// 不付毫秒级 `sleep` 税）；仍未终态才进入 `POLL_BASE` 起 2 倍退避、
    /// `POLL_CAP` 封顶的 `sleep` 轮询。
    pub async fn join_async(self) -> BasinAsyncResult<R> {
        let mut fast_polls = FAST_POLLS;
        let mut backoff = POLL_BASE;
        loop {
            if self.handle.outcome().is_some() {
                return BasinAsyncResult::from_wait(self.handle.wait());
            }
            if fast_polls > 0 {
                fast_polls -= 1;
                tokio::task::yield_now().await;
            } else {
                sleep(backoff).await;
                backoff = next_backoff(backoff);
            }
        }
    }

    /// 有界等待：到期先 best-effort [`BasinTask::request_cancel`]，再返回
    /// [`BasinAsyncResult::TimedOut`]（附保留句柄）。与内层 `wait_timeout` 同序的
    /// 完成优先：同一轮先查终态后查截止线，截止线前已落终态的任务如实交付结果。
    ///
    /// 前 `FAST_POLLS` 轮以 `yield_now` 快查（同 [`BasinTask::join_async`]），
    /// 每轮仍核对截止线；`timeout` 大到 `Instant + timeout` 溢出时视为无截止线
    /// （永不超时，绝不 panic 溢出）。
    pub async fn with_timeout(self, timeout: Duration) -> BasinAsyncResult<R> {
        let deadline = Instant::now().checked_add(timeout);
        let mut fast_polls = FAST_POLLS;
        let mut backoff = POLL_BASE;
        loop {
            if self.handle.outcome().is_some() {
                return BasinAsyncResult::from_wait(self.handle.wait());
            }
            let now = Instant::now();
            if deadline.is_some_and(|d| now >= d) {
                let _ = self.handle.request_cancel();
                return BasinAsyncResult::TimedOut { task: self };
            }
            if fast_polls > 0 {
                fast_polls -= 1;
                tokio::task::yield_now().await;
            } else {
                match deadline {
                    // 截止线之前最多睡到截止线：到期检测不被退避间隔拖过截止线
                    Some(d) => sleep(backoff.min(d - now)).await,
                    None => sleep(backoff).await,
                }
                backoff = next_backoff(backoff);
            }
        }
    }
}

/// 外层 async 调用方的轻量可克隆执行器客户端。
///
/// 包装单所有者 [`Executor`] 为 `Arc` 共享提交入口；`Clone` 仅增引用计数。
/// 所有方法都不持锁、不阻塞：提交与关闭是亚微秒级入队/状态翻转，等待一律走
/// async 轮询 future（见模块级选型说明）。
#[derive(Clone)]
pub struct AsyncBasinClient {
    exec: Arc<Executor>,
}

impl fmt::Debug for AsyncBasinClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncBasinClient")
            .field("executor", &self.exec)
            .finish()
    }
}

impl AsyncBasinClient {
    /// 包装单所有者 [`Executor`] 为共享客户端。
    pub fn new(exec: Executor) -> Self {
        Self {
            exec: Arc::new(exec),
        }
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
        self.exec.submit(item).map(BasinTask::new)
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
}
