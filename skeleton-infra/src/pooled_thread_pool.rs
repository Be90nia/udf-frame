//! 组合件：`PooledThreadPool<T>`——`ObjectPool` × `ThreadPool` 互喂时序封装
//! （第三个可选池类型，纯 infra 侧组合层）。
//!
//! # 为什么借还发生在任务闭包内（worker 线程）
//!
//! [`ObjectPool::acquire`] 返回的 [`Pooled`](crate::objpool::Pooled) 是借用池的
//! 句柄（非 `'static`）——无法在提交线程借出后把句柄 move 进 `'static` 任务闭包
//! （自引用结构不可安全构造）。因此时序封装为：提交时只入队闭包，worker 认领
//! 任务后才借缓冲 → 跑 `f` → 句柄离开作用域 Drop 即还（RAII）。**panic unwind
//! 同样覆盖**：句柄是任务闭包的栈上局部量，unwind 展开路径照常 Drop，宇宙记账
//! 必回卷、池可继续用（`ObjectPool` 的 unwind 防御：panic 中对象不变量可能已破
//! ⇒ 销毁不回池 + `panic_dropped` 留痕，见
//! `tests/object_pool.rs::unwind_return_destroys_object_and_does_not_repool`；本件
//! 测试 `tests/pooled_thread_pool.rs::task_panic_returns_buffer_and_pool_stays_usable`
//! 钉住「panic 后零在借 + 池可继续用」）。
//!
//! # 借空语义 = 降级直构（永不丢任务）
//!
//! [`ObjectPool::acquire`] **永不阻塞、永不失败**：idle 有货即复用 → 宇宙
//! （idle + 正常借出，硬上界 `max`）未满即工厂新建 → **宇宙已满则降级直构**
//! （不入宇宙、归还即释放）。所以任务总能拿到缓冲执行完，本件**不存在「借不到
//! 缓冲就丢工作」的路径**——旧实现的 `acquire(borrow_timeout)` 超时丢弃 +
//! `borrow_rejected` 计数已退役。
//!
//! 可观测性不丢：降级面由 [`ObjectPool`] 自身的 `metrics()` 表达——`degraded`
//! （降级直构次数，宇宙饱和的直接读数）与 `constructed`（工厂调用总数，含降级）
//! 是两个独立计数，经 [`PooledThreadPool::buffer_pool`] 读。三轴口径（蓝图 §5）
//! 由此落地：alive 轴 = idle + 正常借出受 `max`；字节轴 = 仅 idle 常驻；降级轴 =
//! 宇宙满时直构、两轴皆不计。
//!
//! # 提交侧策略透传（G49 #325）：`submit Ok` 不等于用户函数必然执行
//!
//! 缓冲侧永不拒绝后，**唯一还会丢工作的地方是提交侧**（队列满且 worker 到
//! `max`，或 shutdown 后提交）。[`PooledThreadPool::new`] 接受任意已配置的
//! [`ThreadPool`]——四内建策略与自定义
//! [`RejectPolicy`](crate::pool::RejectPolicy) 均可传入，组合层只
//! 透传底层结果，不造第二套策略。结果矩阵（跟随 G47 #323 唯一表；饱和与
//! shutdown 两档触发缘由行为一致）：
//!
//! | 策略 | `submit` 返回 | 用户函数 | 缓冲侧 |
//! |---|---|---|---|
//! | Abort | `Err(RejectedTask)` | 不执行 | **零触达**（未 acquire，borrowed/degraded/constructed 不动） |
//! | CallerRuns | `Ok(())` | **提交线程**同步执行（panic 在提交线程传播；submit 时延含任务时延） | 提交栈内借还，宇宙满降级 |
//! | Discard | `Ok(())` | 不执行 | 零触达 |
//! | DiscardOldest | 未停机 `Ok(())` / 停机 `Err` | 新闭包入队待执行；被弃旧闭包未 acquire | 新闭包由 worker 认领后才借 |
//! | 自定义 | 透传 | 由底层策略决定，不保证运行 | 同底层 |
//!
//! **三本账禁互相换算**：`threads().metrics().rejected`（策略触发）、
//! `buffer_pool().metrics().degraded`（降级直构）与「用户函数实际执行数」
//! （测试 oracle 自记）是三条独立路径的留痕；worker 侧 `completed`/
//! `task_panics` 只统计 worker 执行，CallerRuns 内联执行**不进入**这两个数。
//! shutdown 语义完全跟随 [`ThreadPool`]（G47 #323 裁决：停机后新提交仍走策略
//! 分派，已接收任务照常排空）——本件不另造关停策略。
//!
//! # 资源边界：`ObjectPool::max` 不是组合件总并发硬上限
//!
//! `ObjectPool::max` 只约束**正常宇宙**（idle + 正常借出）；宇宙满时每次
//! acquire 走降级直构（归还即销毁）。`ThreadPool::max` 只限 worker 数——多
//! 提交线程并发 CallerRuns 时，内联执行数由外部提交并发度决定。故同时在用 T
//! 的峰值**可以超过 `max`**：这是降级轴的设计行为，不是账本错误。降级是可观测
//! 降级不是限流，CallerRuns 是调用线程背压不是系统级准入；硬性总并发/内存上限
//! 属于采用方入站准入或另立预算设计，本件默认不加中央 permit。
//!
//! # 双池管理面：独立、非原子
//!
//! [`PooledThreadPool::buffer_pool`] 与 [`PooledThreadPool::threads`] 是两个
//! 独立状态机：两池 resize 无共享锁/共同 epoch/回滚——一侧成功另一侧失败时
//! 组合处于中间态，**不存在原子跨池调参事务**；两池 `metrics()` 亦是各自独立
//! 快照，不同时点读数禁拼成同一瞬时状态做审计结论。wrapper `Drop` 只发
//! shutdown 不 join——确定性终态由调用方 `threads().shutdown();
//! threads().join()` 收尾；已接收闭包各持一份池 `Arc`，wrapper 亡后在途任务
//! 照常借还，最后一份引用释放池才析构。
//!
//! # 与 `MemoryPool` 组合件的差异（0.1.0 未发布，直迁）
//!
//! 缓冲域从 [`MemoryPool`](crate::memgov::MemoryPool) 换成 [`ObjectPool`]：`new`
//! 不再收 `borrow_timeout`（新语义无等待点，参数失去意义，已移除）；`mem_pool()`
//! 更名 [`PooledThreadPool::buffer_pool`]；`borrow_rejected()` 退役（读数改由
//! `buffer_pool().metrics().degraded` 承担）。
//!
//! # 文件位置
//!
//! 独立新文件而非并入 `pool.rs`：后者已 848 行（超单文件 800 行上限），且本
//! 件是跨 `objpool` + `pool` 两域的可选组合层，独立生命周期。零核心耦合：契约
//! 层零动，两池类型签名零变，两池彼此仍不认识。

use std::sync::Arc;

use crate::objpool::ObjectPool;
use crate::pool::{
    AllowAllSpawns, CallerRunsPolicy, RejectedTask, SpawnGate, ThreadPool, ThreadPoolTuning,
};

/// 对象池 × 线程池组合：提交 `FnOnce(&mut T)` 任务，缓冲从 [`ObjectPool`] 借、
/// 任务结束（含 panic）自动还。
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use skeleton_infra::objpool::ObjectPool;
/// use skeleton_infra::pool::{ThreadPool, ThreadPoolTuning};
/// use skeleton_infra::pooled_thread_pool::PooledThreadPool;
///
/// let buffers = Arc::new(ObjectPool::<Vec<u8>>::new(4, 2, Vec::new));
/// let ptp = PooledThreadPool::new(buffers, ThreadPool::new(ThreadPoolTuning::new(1, 2, 8)));
/// ptp.submit(|buf: &mut Vec<u8>| buf.push(7)).unwrap();
/// ptp.threads().shutdown();
/// ptp.threads().join();
/// assert_eq!(ptp.buffer_pool().metrics().core.idle, 1);
/// ```
///
/// 泛型参数 `G` 是底层线程池的创建闸（[`SpawnGate`]）：默认 [`AllowAllSpawns`]
/// 保持既有 `PooledThreadPool<T>` 使用形态不变；传 `ThreadPool<CustomGate>`
/// 时组合件原样持有（G49 #325：组合层不再把 SpawnGate 扩展点隐藏在默认类型
/// 后面——确定性创建失败注入/特殊线程创建环境走同一公共面）。
pub struct PooledThreadPool<T, G: SpawnGate = AllowAllSpawns> {
    buffers: Arc<ObjectPool<T>>,
    threads: ThreadPool<G>,
}

impl<T, G: SpawnGate> PooledThreadPool<T, G>
where
    T: Send + 'static,
{
    /// 组装。`buffers` 以 `Arc` 接入（宇宙/降级计数归池自身，组合件不重记）；
    /// `threads` 取所有权（Drop 时随件优雅关闭——确定性收尾用
    /// [`Self::threads`] 的 `shutdown()+join()`）。提交侧拒绝策略与创建闸由
    /// 传入的 [`ThreadPool`]（含其 `G`）原样决定——四内建策略、自定义
    /// [`RejectPolicy`](crate::pool::RejectPolicy)、自定义 [`SpawnGate`] 均可
    /// 传入（CallerRuns 便捷档见
    /// [`Self::with_caller_runs`]；结果矩阵见模块文档）。
    pub fn new(buffers: Arc<ObjectPool<T>>, threads: ThreadPool<G>) -> Self {
        Self { buffers, threads }
    }

    /// 提交任务：worker 认领后从缓冲池借 `T` → 跑 `f(&mut buf)` → 句柄 Drop
    /// 自动还池（panic unwind 同覆盖，见模块文档）。
    ///
    /// 返回值只反映**提交侧**拒绝（队列满/shutdown，透传 [`ThreadPool`] 的拒绝
    /// 策略）；`Ok` **不保证用户函数执行**（Discard 消费不执行、CallerRuns 内联
    /// 执行、Abort 退还——矩阵见模块文档）；执行期借空**不再丢任务**——
    /// [`ObjectPool::acquire`] 永不失败（宇宙满降级直构），降级面经
    /// [`Self::buffer_pool`] 的 `metrics().degraded` 可见。
    pub fn submit(&self, f: impl FnOnce(&mut T) + Send + 'static) -> Result<(), RejectedTask> {
        let buffers = Arc::clone(&self.buffers);
        self.threads.execute(move || {
            let mut buf = buffers.acquire();
            f(&mut buf);
        })
    }

    /// 缓冲池管理面入口（resize / metrics / prune_idle / 直接借还）。
    pub fn buffer_pool(&self) -> &ObjectPool<T> {
        &self.buffers
    }

    /// 线程池管理面入口（resize / metrics / shutdown+join / 审计订阅；保留
    /// 创建闸类型参数 `G` 的完整面）。
    pub fn threads(&self) -> &ThreadPool<G> {
        &self.threads
    }
}

impl<T> PooledThreadPool<T>
where
    T: Send + 'static,
{
    /// CallerRuns 档（默认 gate 便捷构造，G49 #325）：池饱和（队列满且 worker
    /// 到 `max`）时**提交线程代跑**被拒任务，不丢工作。策略复用
    /// [`ThreadPool::with_policy`] + [`CallerRunsPolicy`]（不新造第二套机制）；
    /// 内联任务在提交线程借缓冲，宇宙满则降级直构（内联执行不进入 worker 侧
    /// `completed`/`task_panics`——三本账口径见模块文档）。需要自定义创建闸
    /// （`ThreadPool<CustomGate>`）或其余策略档时改用 [`Self::new`] 直组。
    ///
    /// # Panics
    ///
    /// 同 [`ThreadPool::with_policy`]（非法调参 / worker 创建失败 fail-fast）。
    pub fn with_caller_runs(buffers: Arc<ObjectPool<T>>, tuning: ThreadPoolTuning) -> Self {
        Self::new(
            buffers,
            ThreadPool::with_policy(tuning, Arc::new(CallerRunsPolicy)),
        )
    }
}
