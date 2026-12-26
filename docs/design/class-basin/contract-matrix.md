# #346 Gate 0 契约冻结稿（contract-matrix v1.0）

> 本文件对应 GitHub issue **#346** v1.1，是对 #346 独立架构复审评论（id=8030752207）12 项意见的**全部采纳与闭合回答**，并做必要的延展补强。
> **铁律 1（零歧义）**：凡属于正确性语义的选项，本文件全部给出唯一确定的规则或构造期显式必填参数，**不留任何「或 / 二选一待预注册再定」的语义空白**。只有负载性能调优阈值允许在预注册文件中冻结数值，且本文件同时给出唯一默认冻结值。
> **铁律 2（零默认改动）**：本阶段仅冻结契约。产品 `src/` 保持零改动，不修改默认 `FIFO`/`ByteBudget`/`ThreadPool`/`ObjectPool`，不动 Tokio 执行器与 Store Reducer 因果顺序。Gate 0 验收通过前不写产品代码。

---

## 0. 常量上限与术语总表

| 名称 | 冻结值 / 定义 | 约束理由 |
|---|---|---|
| `W_MAX`（weight_tier 最大档数） | `8`（合法档位 `0..W`，`1 ≤ W ≤ 8`） | 固定小位宽，构造期确定 |
| `K_MAX`（class_id 最大槽位数） | `64`（合法类槽 `0..K`，`1 ≤ K ≤ 64`） | 单个 `u64` 位图恰好覆盖一层全部类槽 |
| `tier_mask` | `u64`，低 `W` 位有效；第 `t` 位为 1 ⟺ 第 `t` 档至少一个桶非空 | 只由锁内派生函数写 |
| `tag_mask[t]` | `u64`，低 `K` 位有效（每档一个）；第 `c` 位为 1 ⟺ `queues[t][c]` 非空 | 只由锁内派生函数写 |
| `tag_len[t][c]` | `u32`，`queues[t][c].len()` 的精确镜像 | 与队列同锁同事务更新 |
| 桶矩阵 | **构造期一次性稠密预分配** `W × K` 个 `VecDeque`（空 VecDeque 本身不分配堆内存） | 消除惰性建桶锁与运行时桶分配；桶数上限 `8×64=512` |
| payload copy 术语 | **统一称「零 payload copy」**，禁止把句柄/元数据分配称为「零分配」 | 区分四个独立计量账（见 §8） |

桶基座固定内存（不含 VecDeque 按需扩容的内部环形数组）：`W × K × size_of::<VecDeque<Envelope>>()`。64 位平台 `size_of::<VecDeque<T>>()` 实测写入报告（典型 32B，512 桶 ≈ 16 KiB 固定基座，一次性构造分配，非热路径）。

---

## 1. API 所有权表（谁持有 `H` / `R` / payload）

### 1.1 类型与签名（唯一冻结签名）

```rust
// 闭包执行结果：显式区分正常完成与协作取消（禁止靠 R 猜取消）
pub enum TaskExit<R> { Completed(R), Cancelled }

// 取消令牌：Clone，内部 Arc<AtomicBool>；只是协作信号，绝不强杀闭包
#[derive(Clone)] pub struct CancelToken { /* Arc<AtomicBool> */ }
impl CancelToken { pub fn is_cancelled(&self) -> bool; }

pub struct SubmitOptions {
    pub weight_tier: u8,       // 合法 0..W；构造后可校验越界 → 提交前拒绝
    pub class_id: ClassId,     // 私有字段 { slot: u32, registry_tag: u64 }，只能由本域 ClassRegistry 产出
    pub cancellable: bool,     // false 时 request_cancel 拒绝置位，恒返回 false
}

// 失败绝不丢弃调用方闭包与句柄：Err 原封带回 items
pub struct SubmitErrorOf<T> { pub kind: SubmitErrorKind, item: T } // T = 原输入类型；失败时原封持有
impl<T> SubmitErrorOf<T> {
    pub fn kind(&self) -> &SubmitErrorKind { &self.kind }
    pub fn into_item(self) -> T { self.item } // 单任务 T=SubmitItem 或批次 T=Vec<BatchItem>，统一取回
}

pub enum SubmitErrorKind {
    Closed,                        // 执行器已进入 close（不论 Drain 还是 Cancel）
    InvalidTier { got: u8, max_w: u8 },
    InvalidClass { got: u32, max_k: u32 },
    ForeignClassRegistry,          // ClassId 携带的 registry_tag 与本执行器不匹配
    QueueSoftCapExceeded { cap: usize },      // pending_total 已达构造期 max_pending_tasks
    MetadataBudgetExhausted { need: usize, avail: usize },
    AllocFailed,                     // 阶段 B0 try_reserve_exact 分配失败（未入队任何元素，原封退回）
}

// 泛型闭包 F 保持未装箱直到阶段 A 检查全部通过：失败时原封退回，绝无 trait object 拆包问题
pub trait BlockingDispatcher {
    // 成功：所有权移入执行器；返回 TaskHandle<R>（唯一拥有等待/取结果权，消费式方法）
    // 失败：Err 原封退回 SubmitItem<H, F>（闭包 F 与句柄 H 均未经装箱、未被 drop）
    fn submit<H, F, R>(&self, item: SubmitItem<H, F>) -> Result<TaskHandle<R>, SubmitErrorOf<SubmitItem<H, F>>>
        where H: 'static + Send + Sync, R: Send + 'static,
              F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static;

    // 原子批次：全部接受或全部拒绝（无任何半批对 worker 可见；Err 退回完整原 Vec）
    fn submit_batch<H, F, R>(&self, items: Vec<BatchItem<H, F>>) -> Result<BatchReceipt, SubmitErrorOf<Vec<BatchItem<H, F>>>>
        where H: 'static + Send + Sync, R: Send + 'static,
              F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static;
}


### 1.2 全路径所有权矩阵（每条路径恰好一个确定归宿）

| 路径 | 闭包与捕获句柄 `H` | 执行结果 `R` | payload 缓冲/池对象 |
|---|---|---|---|
| `submit` Ok | 移入 Envelope，随后移入队列 | 未产生；产生后放入 `TaskSlot` 一次 | 随闭包环境持有，仅通过移动传递 |
| `submit` Err（Closed/越界/软容量/元数据预算） | **仍在 `SubmitErrorOf` 内**，调用方取回或自行决定 drop | 未产生 | 执行器零接触、零句柄 drop |
| `submit_batch` Err | **完整原 Vec 在 `SubmitBatchErrorOf` 内**（`into_item()` 取回原 Vec，长度严格等于输入长度） | 未产生 | 同上；任何 worker 从未见过其中任何一条 |
| 队列中收到 `request_cancel` 且 `cancellable=true` | 留在 Envelope 内直到 worker 惰性 pop 到；pop 时不执行闭包，直接 drop 闭包捕获并释放句柄 | 不产生 `R`；落 `TaskOutcome::CancelledBeforeStart` | 句柄最后引用在锁外 drop 时按 §2.4 回池/销毁 |
| 闭包内 `token.is_cancelled()` 且闭包主动返回 `TaskExit::Cancelled` | 闭包已运行，捕获 `H` 随闭包返回析构（锁外） | 不产生 `R`；落 `CancelledCooperative` | 同上 |
| 闭包忽略 `token` 或 `cancellable=false` 且正常返回 `TaskExit::Completed(v)` | 同上 | 落 `Completed(v)`（**即使外部已 timeout，也严格记 Completed**） | 同上 |
| 外部 `wait_timeout` 到期 | 闭包继续运行（不可强杀） | 调用方拿到 `WaitOutcome::TimedOut`；slot 记录 `timed_out=true`，闭包之后若正常完成写 `Completed(v)`，`v` 无人取走则标记 `result_unobserved` 并在 slot 释放时 drop（锁外） | 句柄照常按生命周期回收 |
| 用户直接 drop `TaskHandle`（不调用 wait） | 任务继续执行不受影响 | slot 标记 `receiver_dropped=true`；完成后 `result_unobserved` 计数 +1 并 drop `R` | 同上 |
| `close(CloseMode::Drain)` | 未开始任务全部继续执行；已 running 继续执行；新提交返回 `Err(Closed)` 退回原 item | 正常结算 | 按 `ClosePoolPolicy` |
| `close(CloseMode::Cancel)` | 队列中未开始且 `cancellable=true` 的任务在 `close` 内一次性从各桶摘除（锁内摘除、锁外 drop），落 `CancelledBeforeStart`；**不可取消任务与已 running 任务继续跑到自然返回** | 摘除任务落 `CancelledBeforeStart`；其余按执行结果落账 | 同上 |
| 用户闭包 panic | `catch_unwind` 在 worker 栈内捕获，闭包捕获随 unwind 在 worker 栈析构；捕获后调用池/调度记账在锁外进行 | 落 `FailedPanicked` | 对象池自身 `drop_handle` 在 unwind 中自动销毁不回池（源码已核实） |
| worker 非闭包原因意外退出（不可恢复内部 panic） | 见 §7 `WorkerExitGuard`：`inflight[w]` 中至多 1 个已 claim 任务的闭包环境 drop，落 `FailedWorkerExit`；队列中未 pop 任务不受该 worker 死亡影响 | 落 `FailedWorkerExit` | 同上 |
| 重复 `close` / 重复 `drop` / `detach` 后 drop | 幂等；close 第二次返回 `false` 且不改变已生效的 CloseMode；句柄内部 Option::take 后二次 drop 为空操作 | 不重复写终态 | 绝不二次归还、绝不重复释放宇宙配额 |

---

## 2. TaskOutcome / WaitOutcome / ClosePolicy 状态机

### 2.1 终态唯一写入协议

每个已接受任务对应一个 `Arc<TaskSlot>`，核心状态受 `slot.mu: Mutex<SlotState>` 保护（`SlotState` 绝不调用用户代码）。`task_id: u64` 仅作诊断标识，槽位生命周期由 `Arc` 引用计数管理，**任务未落终态前 slot 绝不释放**。

`SlotState` 状态机（非终态两态 `Queued` / `Running`，吸收终态五态，共七态单向迁移，禁止逆向与跨终态迁移）：

```text
 Queued ──[worker claim]──▶ Running ──┬──闭包返回 Completed(R)──▶ DoneCompleted
   │                                  ├──闭包返回 Cancelled────▶ DoneCancelledCooperative
   │                                  ├──闭包 panic───────────▶ DonePanicked
   │                                  └──WorkerExitGuard──────▶ DoneWorkerExit（仅当闭包未自行落吸收态时兜底写入）
   └──[pop 时发现 cancel 标志==1 跳过]──▶ DoneCancelledBeforeStart

 任意 Done*（五态）都是吸收态：后续重复 cancel / timeout / WorkerExitGuard 补写全部忽略，绝不覆盖已有终态。
 另注：外部 timeout 与 request_cancel 只写旁路标志（timed_out / cancel_flag），不改变上述七态 phase。
```

**落终态线性化点**：`slot.mu` 锁内将 `phase` 从非吸收态改写为唯一 `Done*` 的那一瞬（配套 `cv_slot.notify_all()` 唤醒 `wait`）。同一任务所有终态写路径都先 `lock(slot.mu)` 并检查 `phase.is_terminal()`：为真立即返回不做任何事。代码上所有终态写路径**只允许调用同一个函数 `write_terminal_once(&slot, outcome)`**（内部锁 `slot.mu` 检查 `is_terminal` → 首次写终态并把 `R` 按终态类型放入 slot 或丢弃 → 解锁 → `slot.cv.notify_all()`；**此函数绝不触碰预算账**），禁止任何调用方绕过它自行改 `slot.phase`。预算退还唯一发生在 `TaskSlot::drop`（见 §4.2）。因此「超时后闭包完成 vs 取消 vs panic」由**谁先拿到 `slot.mu` 落终态**唯一决定，但 `wait_timeout` 到期**从不写 `TaskOutcome`**（只置 `slot.timed_out = true`），所以超时永远不会篡改真实执行结果。

### 2.2 `TaskOutcome` 与 `WaitOutcome`（严格两本账）

```rust
pub enum CancelKind { BeforeStart, Cooperative }

// 任务真实终态（只写一次，存于 slot）
pub enum TaskOutcome { Completed, CancelledBeforeStart, CancelledCooperative, Panicked, WorkerExit }

// 等待者看到的观察结果（wait / wait_timeout 消费 self）
pub enum WaitOutcome<R> {
    Completed(R),                 // 真实正常返回，结果已交付调用方
    Cancelled(CancelKind),        // 真实落账为取消（未到取消或协作取消）
    Panicked,                     // 闭包 panic（载荷已 drop）
    WorkerExit,                   // 承载它的 worker 意外退出（极端兜底）
    TimedOut,                     // 调用方等待超时；不承诺任务已停！任务真实结果之后记入 slot 并归入 result_unobserved
}

// 池/调度诊断计数器（单调递增 u64）独立反映后台终态，与 WaitOutcome 不混：
// completed_total, completed_after_timeout, result_unobserved, cancelled_before_start_total,
// cancelled_coop_total, panicked_total, worker_exit_total
```

`CancelToken` 与取消 API：
- `TaskHandle::request_cancel(&self) -> bool`：`cancellable == false` 时立即返回 `false`（不改任何状态）；`cancellable == true` 时向 `CancelToken` 的 `AtomicBool` 写 `true`（`Ordering::Release`）并返回 `true`。**它不直接写 `TaskOutcome`**——终态只能由「pop 时 worker 观察到标志跳过」或「闭包返回 `TaskExit::Cancelled`」或「闭包正常完成 `Completed`」产生。若 worker 在标志置位前已 claim 并开始执行且闭包不检查 token，最终如实落 `Completed`。
- 取消检查点：完全在闭包内部由业务代码显式检查（同步阻塞批不可被外部强制中断）。文档契约写明「不可取消长闭包可让墙钟延迟无上界」。

### 2.3 CloseMode 与关闭两阶段状态机

```rust
pub enum CloseMode { Drain, Cancel }

// 执行器 close 状态（存于 sched_mu 保护内，构造后初始为 Open）
// Open ──close(mode)──▶ Closing(mode) ──所有 worker 退出且 pending==0/running==0/settling_cancelled==0──▶ ClosedJoined
// 规则：
// 1) 首次 close(mode) 原子地把 Open 改为 Closing(mode)，置 mode 后唤醒全部 worker，返回 true；此后所有提交立即返回 Closed。
// 2) 后续 close(其他 mode) 返回 false 且不修改原 mode。
// 3) Drain：worker 继续从桶中 pop 未开始任务执行直至队列清空、pending_total==0、running_total==0 且 settling_cancelled==0，然后全部退出。
//    Cancel：close 首次调用时在 sched_mu 内把 queues 中所有 cancellable=true 任务摘除 move 进本地 `removed` Vec
//            （同步更新 tag_len/tag_mask/tier_mask 与 pending_total），并且【在锁内立即执行 `s.settling_cancelled += removed.len()`】，
//            释放 sched_mu 后才在锁外循环对每个任务写 `CancelledBeforeStart` 终态并 drop 闭包环境；
//            全部结算完后【再次获取 sched_mu 执行 `s.settling_cancelled -= n_removed` 并 `cv_sched.notify_all()`】再释放锁。
//            退出谓词强制包含 `s.settling_cancelled == 0`——杜绝「队列已扣减但终态尚未落账时 worker 走光、join 提前返回」的窗口。
//            不可取消任务留在队列继续被 worker 消费完。running 中任务发 CancelToken 但不强杀。
```

`Drop for Executor`：若用户未显式 close 就 drop `Executor` 外壳，内部共享状态 `SharedCore` 放在 `Arc` 中由全部 worker 持有，外壳 Drop 仅调用 `close(CloseMode::Drain)` 并尝试非阻塞收尾——**绝不阻塞在用户析构线程死等**，未退出的 worker 靠各自持有的 `Arc<SharedCore>` 安全跑完；详细约束见 §6 超时与存活契约。

### 2.4 ClosePoolPolicy（构造期必填，无默认）

作用于本执行器捕获并在任务/取消/拒绝回收路径中释放的池包装句柄（`PooledHandle`）：

```rust
pub enum ClosePoolPolicy {
    /// 执行器进入 close（非 Open）后，任何延迟回池的句柄不走 idle 留存，而是显式 detach 后直接销毁对象：
    /// 内部调用既有公开 API `owned.detach()`（已核实源码：detach 调 pool.release 回吐宇宙配额且 slot 置空，
    /// 随后 drop 被 detach 出的 T 直接析构，绝不进池、绝不二次 release）。
    DropOnReturn,
    /// 执行器 close 后，延迟回池句柄仍按 ObjectPool 既有规则归还（走 drop_handle，正常入池或按池 idle_cap 溢出丢弃）。
    RetainIdle,
}
```

实现约束（已修正「`Arc<Owned<T>>` 末引用直接走 `Owned::drop` 绕过策略」的漏洞——策略必须放在自定义类型的 `Drop` 里，绝不依赖手动调用 `return_inner`）：

```rust
struct PoolPolicyShared {
    policy: ClosePoolPolicy,           // 构造期冻结不可改
    pool_open: AtomicBool,             // 初始 true；执行器首次 close 时立即 store(false, Release)
}

// 核心包装：单句柄 PooledHandle<T> 与共享句柄 SharedPooled<T> 内部最终都归结到这一个 Drop 实现！
struct PooledHandleCore<T> {
    owned: Option<Owned<T>>,
    policy_shared: Arc<PoolPolicyShared>,
}
impl<T> Drop for PooledHandleCore<T> {
    fn drop(&mut self) {
        let Some(owned) = self.owned.take() else { return }; // take 出所有权，二次 drop 不可能
        let open = self.policy_shared.pool_open.load(Ordering::Acquire);
        if !open && self.policy_shared.policy == ClosePoolPolicy::DropOnReturn {
            let raw: T = owned.detach(); // 源码已核实：detach 释放一次宇宙配额并置 slot=None
            drop(raw);                   // 直接销毁对象 T，绝不入池 idle
        } else {
            drop(owned);                 // 走池既有 drop_handle（回池 idle 或按池规则溢出/unwind 销毁）
        }
    }
}
pub struct PooledHandle<T>(PooledHandleCore<T>);                    // 单所有者
pub struct SharedPooled<T>(Arc<PooledHandleCore<T>>);                // 共享：最后一个 Arc 引用归零才触发 PooledHandleCore::drop
impl<T> std::ops::Deref for SharedPooled<T> { type Target = T; ... } // 只暴露 &T，不暴露 &mut T
```

闭环验证：无论 `PooledHandle` 被直接 drop、被闭包环境 drop、还是 `SharedPooled` 的最后一个 `Arc` 引用在 `TaskSlot` 或外部变量里析构，最终都**必然调用 `PooledHandleCore::drop`** 并读取当时的 `pool_open` 原子标志执行策略——不存在绕过路径。`pool_open` 在 `Executor::close` 拿到 `sched_mu` 改 `close_state` 的同一事务中置 `false`（纯原子 store，不额外取锁），因此 close 之后发生的任何延迟回池都能可靠读到 `false`。另注：`Pooled<'p, T>` 借用句柄（非 `'static`）不放入跨任务 Envelope，只允许同线程池内即用即还。


- **禁止**在包装层手动调用 `pool.release(...)` 再 drop `Owned`（`drop_handle` 内部在丢弃分支已自行 `release`，手动重复调用会双释放宇宙账——已按 `objpool.rs:1255-1295` 源码核实）。

---

## 3. 并发选盆协议与锁顺序（正确性基线：单全局调度锁）

### 3.1 为什么 V1 用单 `sched_mu` 且可证明零空转

复审建议「若无法证明多锁协议，第一版采用明确的全局 claim 锁作为正确性基线」。本设计**采纳为 V1 唯一正确性基线**，但把「全局锁」严格限定在**入队/出队记账临界区**：

- `sched_mu: Mutex<SchedState>` **绝不保护用户闭包执行、池借还、结果 drop**（这些全部在锁外做）。
- 所有队列 `queues[t][c]`、`tag_len[t][c]`、`tag_mask[t]`、`tier_mask`、`pending_total`、`running_total`、`close_state`、`inflight[w]`（见 §7）都在 `sched_mu` 内读写。**没有任何 worker 在锁外读位图选盆**。
- 因此：每次 `claim` 尝试都在锁内要么返回一个**真实已从队列移除的任务**（进展 1），要么确认**当前满足条件的可服务任务集合为空**并立即在同一锁未释放前进入 `Condvar::wait` 原子睡眠。**空转忙等次数恒等于 0**——不需要「有界重试」补丁，因为没有忙等环。

### 3.2 位图一致性不变量（单派生函数）

锁内私有函数（伪代码）：

```rust
// 前置：调用方必须持有 sched_mu；刚修改了 queues[t][c].len() 与 tag_len[t][c]
fn refresh_masks_locked(s: &mut SchedState, t: usize, c: usize) {
    debug_assert_eq!(s.tag_len[t][c] as usize, s.queues[t][c].len());
    if s.tag_len[t][c] == 0 {
        s.tag_mask[t] &= !(1u64 << c);
    } else {
        s.tag_mask[t] |= 1u64 << c;
    }
    if s.tag_mask[t] == 0 {
        s.tier_mask &= !(1u64 << t);
    } else {
        s.tier_mask |= 1u64 << t;
    }
}
// 全局不变量 I-MASK（锁内任意时刻成立，退出临界区前必须成立）：
//   ∀t,c: (queues[t][c].is_empty() == (tag_len[t][c] == 0))
//         ∧ ((tag_mask[t] >> c) & 1 == 1 ⟺ tag_len[t][c] > 0)
//         ∧ ((tier_mask >> t) & 1 == 1 ⟺ tag_mask[t] != 0)
// 外部代码（含 aging、auto-tier 插件）禁止直接写 tag_mask / tier_mask 字段（Rust 私有字段 + 模块内唯一写点）。
```

由于 `K ≤ 64`（`u64` 移位 `c < 64` 永不溢出 panic）且 `W ≤ 8`，掩码运算无越界位移。

### 3.3 粘滞与浸没统一的 `claim_locked` 伪代码（消除语义冲突）

对外 `StickyMode` **构造期必填、无隐含默认**，两种语义边界清晰（不再把两种规则混写成一句话）：

```rust
pub enum StickyMode {
    /// 当前盆未空时只从当前盆 pop；绝不宣称「新到高档立即优先」。
    /// 契约明示：持续低档洪泛下高档 ready-to-start 无墙钟上界（除非 M_aging 兜底启用，见下）。
    StickyFIFO,
    /// 最多连续消费当前盆 Q 个任务或 T 时间片后，下一次 claim 重查全局最高非空档。
    BoundedStickyImmersion { max_batch_q: u32, max_slice_t: Duration },
}
```

内部统一表示 `StickyParams { q_limit: u32, t_limit: Duration }`（`StickyFIFO` 映射为 `q_limit = u32::MAX, t_limit = Duration::MAX`，**但仍保留 `M_aging` 公平兜底**：契约允许 `StickyFIFO` 显式设 `fairness_dispatch_cap: Option<u64>`，默认 `None` 即纯原版「排空才换」；设了 `Some(M)` 就是显式选择带机会兜底的 StickyFIFO，语义公开写明，不暗中插入）。

worker 本地持有：`cur_basin: Option<(u8, ClassId)>`、`consumed_in_sticky: u32`、`sticky_started_at: Instant`、`pops_since_clock: u32`。

```rust
struct WorkerLocal {
    cur_basin: Option<(usize, usize)>, // (t, c) 内部已验证物理桶坐标，静态/动态插件共用同一物理桶矩阵
    consumed_in_sticky: u32,
    sticky_started_at: Instant,
    pops_since_clock: u32,
}

// 静态与动态插件【共用唯一物理桶矩阵 queues[t][c] 及 tag_len/tag_mask/tier_mask】：
// - StaticWeightTier 模式：入队层 t = item.weight_tier；claim 重选层 t = 最高非空 tier_mask 位。
// - DynamicTierPlugin 模式：入队层 t = auto.next_enqueue_tier[class_id]（类升/降档只改这个整数）；
//   已在队任务留在入队时所在层桶【绝不搬桶】，故每个桶坐标 (t, c) 永久有效、cur_basin 永不因升档失效；
//   claim 重选层 t 仍取当前 tier_mask 最高非空位（旧任务残留层桶非空时自然可被服务，绝不丢 work-conserving）。

fn claim_locked(
    s: &mut SchedState,
    w: usize,
    local: &mut WorkerLocal,
    mode: &StickyParams,
    fairness_cap: Option<u64>,
    now_tick: &mut dyn FnMut() -> Instant,
) -> Option<ClaimedTask> { // ClaimedTask { job_env: Envelope, task_id: u64, slot: Arc<TaskSlot> }（Envelope 与 slot 共享 Arc 见下）
    // 步骤 0：公平兜底优先（O(1) 判断；每 M 次普通 dispatch 才扫一次桶头）
    if let Some(cap) = fairness_cap {
        if s.since_last_floor_pop >= cap {
            if let Some((t, c)) = global_min_seq_bucket_locked(s) {
                let prev = local.cur_basin;
                let task = pop_bucket_and_account_locked(s, w, t, c); // 内部完成 inflight[w] 写入（Arc 见下方）
                s.since_last_floor_pop = 0;
                // floor 强制切换同样走唯一粘滞更新点（cur_basin 更新为刚服务的盆，连续计数归 1，时钟起点刷新）
                update_sticky_after_pop(local, (t, c), true, prev, Some(now_tick()));
                return Some(task);
            }
        }
    }

    // 步骤 1：判断是否重选（Q 每次精确判；T 每 16 次 pop 摊销读时钟一次）
    let mut reselect = local.cur_basin.is_none() || local.consumed_in_sticky >= mode.q_limit;
    if !reselect && mode.t_limit != Duration::MAX {
        local.pops_since_clock += 1;
        if local.pops_since_clock >= 16 {
            local.pops_since_clock = 0;
            if now_tick().duration_since(local.sticky_started_at) >= mode.t_limit {
                reselect = true;
            }
        }
    }

    // 步骤 2：选目标坐标 (t, c)
    let prev_coord = local.cur_basin;
    let mut chosen: Option<(usize, usize)> = None;
    let mut did_reselect = reselect;
    if !reselect {
        if let Some((t, c)) = prev_coord {
            if s.tag_len[t][c] > 0 {
                chosen = Some((t, c));
            } else {
                did_reselect = true; // 当前盆已排空导致被动换盆，重置连续计数与时间片起点
            }
        }
    }

    if chosen.is_none() {
        let Some(t) = highest_nonempty_tier_locked(s) else {
            return None; // 全部桶为空（I-MASK 保证 queues 全空），不推进时钟/计数
        };
        // 档内 tag 上下文连续：优先沿用当前 worker 的 tag（若在该 t 档非空）
        if let Some((_, cur_c)) = prev_coord {
            if s.tag_len[t][cur_c] > 0 {
                chosen = Some((t, cur_c));
            }
        }
        // 否则选该档剩余任务数最多的非空 tag 桶（平局保留最小 c）
        if chosen.is_none() {
            let mut best_c = usize::MAX;
            let mut best_len = 0u32;
            for c in 0..s.k {
                let len = s.tag_len[t][c];
                if len > best_len {
                    best_len = len;
                    best_c = c;
                }
            }
            if best_c != usize::MAX {
                chosen = Some((t, best_c));
            }
        }
        if chosen.is_some() {
            did_reselect = true; // sticky_started_at 统一在下方 update_sticky_after_pop 单点刷新，不在此重复写
        }
    }

    let (t, c) = chosen?;
    let task = pop_bucket_and_account_locked(s, w, t, c);
    // 仅当将发生换盆/重选时才读时钟（避免未换盆每次多一次时钟调用）
    let now_opt = if did_reselect || prev_coord != Some((t, c)) { Some(now_tick()) } else { None };
    update_sticky_after_pop(local, (t, c), did_reselect, prev_coord, now_opt);
    s.since_last_floor_pop = s.since_last_floor_pop.saturating_add(1);
    Some(task)
}

fn update_sticky_after_pop(local: &mut WorkerLocal, new_coord: (usize, usize), did_reselect: bool, prev: Option<(usize, usize)>, now: Option<Instant>) {
    local.cur_basin = Some(new_coord);
    if did_reselect || prev != Some(new_coord) {
        local.consumed_in_sticky = 1;
        local.sticky_started_at = now.unwrap_or(local.sticky_started_at); // 调用方在重选/换盆分支保证 Some(now_tick())
        local.pops_since_clock = 0;
    } else {
        local.consumed_in_sticky = local.consumed_in_sticky.saturating_add(1); // 防 u32::MAX 溢出 panic
    }
}
```

四个私有辅助函数职责（全部仅在持有 `sched_mu` 时调用）：
- `global_min_seq_bucket_locked(s)`：扫描 `tag_len[t][c] > 0` 的桶，只读 `queues[t][c].front()` 取队首 `enqueue_seq` 找最小者（平局取最小 `(t,c)`）。`W*K ≤ 512` 次只读整数比较，每 `M` 次普通 dispatch 才一次，摊销 `≤ 512/M` 次比较/dispatch。
- `pop_bucket_and_account_locked(s, w, t, c)`：前置 `s.tag_len[t][c] > 0` 且 `s.inflight[w].is_none()`；`let env = s.queues[t][c].pop_front()...` 移出 Envelope；`tag_len -= 1`、`pending_total -= 1`、`refresh_masks_locked(s, t, c)`、`running_total += 1`；`let slot = Arc::clone(&env.slot);`（纯引用计数 +1，若此处因外部已 drop `TaskHandle` 导致不是唯一引用也没关系——关键是**所有 `Arc<TaskSlot>` 的 drop 全部放在 `sched_mu` 之外做**，见 §3.5 铁律第 3 条）；`s.inflight[w] = Some(InflightRecord { task_id: env.task_id, slot: Arc::clone(&slot) })`（注意 `s.inflight[w]` 前置必为 `None`，故此处覆盖赋值绝不会 drop 旧值）；返回 `ClaimedTask { env, task_id, slot }`。
- `highest_nonempty_tier_locked(s)`：静态与动态插件**同一实现**——若 `s.tier_mask != 0` 返回 `Some((63 - s.tier_mask.leading_zeros()) as usize)`（`tier_mask` 仅低 `W` 位有效，故 `< W`），否则 `None`。（动态插件的「动态性」完全体现在入队时的层号 `t` 由 `auto.next_enqueue_tier[class_id]` 决定与 worker 选层仍取当前最高非空层桶；已在队任务所在层即使不再是该类最新档位也照样凭 `tier_mask` 被正常消费，无需任何 `effective_level` 映射表。）

**公平性证明（严格服务机会上界，不是墙钟上界）**：
设某时刻 t0 时队列中（未被 claim 的任务集合中）`enqueue_seq` 最小的任务为 X：
- 只要 X 仍在队列中未被 claim，任何时刻调用 `global_min_seq_bucket_locked` 挑出的必然是 **X 所在的桶**（同桶内 FIFO，X 未出队前桶内其它任务入队更晚、`enqueue_seq` 更大，因此 X 必是桶头）。即：**每次 floor 兜底只要队列非空且 X 未走，弹出的必是 X 本身**。
- 普通路径每次成功 dispatch 将 `s.since_last_floor_pop` 加 1；一旦它达到 `cap = M`，下一次 `claim_locked` 在最开头（步骤 0）立即执行 floor 兜底并将计数清零。因此任意连续的非兜底普通 dispatch 次数 **严格 ≤ M**。
- 综合：从 X 成为全队列最小 `enqueue_seq` 者那一刻 t0 起，到 X 自己被 claim 出队为止，期间被 claim 的**其它任务**次数 **严格 ≤ M**（t0 时计数器初始余量 `0..M`，最迟再发生 M 次普通 dispatch 后下一次 claim 必触发兜底弹走 X）。该结论对「X 在队列内」这一精确谓词成立；X 一旦被 claim 进入 running，它就在 `inflight[w]` 中被追踪，不再占用队列名额。新到任务 `enqueue_seq` 严格更大，永远不会挤到 X 前面或抢走兜底名额。
- 桶内 FIFO 永不破坏：普通路径只 pop 所选桶 `pop_front`，兜底路径也只 pop 目标桶 `pop_front`（且所选的恰好是其桶头中全局 seq 最小者，更不可能跳过同桶更早任务）。
- **机会界与墙钟界分离**：上述 `≤ M` 仅计 dispatch 次数。若任务闭包执行时长无上界（不可抢占长闭包），墙钟等待延迟无上界；只有各闭包时长有已知上界 `L_max` 时，墙钟上界才形如 `O(M × L_max)`。文档与测试报告必须分开陈述，严禁把 dispatch 次数界写成墙钟时间保证。

### 3.4 原子批次提交（唯一线性化点 + 零半批可见 + 可失败预留前置）

本小节沿用 §1.1 的 `SubmitErrorKind` 枚举，并为其增加唯一一个分配失败变体 `AllocFailed`（仅在阶段 B0 `try_reserve_exact` 返回 Err 时使用）；除此之外无其它内部错误变体。

批次提交的完整执行序（按值语义描述，`items` 类型为 `Vec<BatchItem<H, F>>` 泛型闭包 `F` 未装箱）：

1. **锁外准备（不持锁）**：计算本批在途任务元数据字节 `meta_cost = n × live_charge::<F>()`（`live_charge` 为 §4.2 唯一公式 `size_of::<F>() + 128`，编译期泛型常量，与 B1 扣账和终态退账严格同一函数）。在锁外 `let mut handles: Vec<TaskHandle<R>> = Vec::with_capacity(n);`（结果收集 Vec 在锁外分配好）。
2. **获取 `sched_mu` 进入临界区，执行阶段 A（纯标量只读检查，不改状态、不装箱、不分配）**：
   - `close_state != Open` → `Err(Closed)`；
   - `n == 0` → 立即释放锁并返回 `Ok(BatchReceipt { handles: Vec::new() })`（不触发任何分配）；此处注意空批返回前 `handles` 已预留 0 容量（`Vec::with_capacity(0)` 不分配），安全；
   - 逐条校验 `class_id.registry_tag == s.registry_tag` 且 `class_id.slot < s.k` → 否则 `ForeignClassRegistry` / `InvalidClass`；静态模式校验 `weight_tier < s.w`（否则 `InvalidTier`）；动态插件模式（`DynamicTierPlugin`）按 §9.1 要求 `weight_tier == 0`（非 0 返回 `InvalidTier { got, max_w: 1 }`）。
   - `s.pending_total + (n as u64) <= s.max_pending_tasks as u64` → 否则 `QueueSoftCapExceeded`；
   - **快速预检（纯估算提前拒绝，最终准绳在 B0 后按真实 capacity 复核）**：在锁内对每个目标桶统计本批落入条数 `cnt[t][c]`，计算额外需要槽数 `need_more_slots[t][c] = max(0, (len[t][c] + cnt[t][c]) - accounted_capacity[t][c])`（`accounted_capacity` 为该桶已付账的容量额度，初始等于构造时 `capacity()`），汇总 `est_extra_cap_bytes = Σ need_more_slots[t][c] × size_of::<Envelope>()`。检查 `(s.capacity_bytes_used + s.live_bytes_used.load(Ordering::Relaxed)) + est_extra_cap_bytes + meta_cost <= s.metadata_budget` 作为快速拒绝线（若不满足直接返回 `MetadataBudgetExhausted` 退回 `items`）。
   - 以上任何 Err 分支都直接 `return Err(SubmitErrorOf { kind, item: items })`（`items` 原封未动，离开函数栈帧返回给调用方，执行器全程未 drop 任何元素或句柄）。
3. **阶段 B0（`try_reserve_exact(cnt)` 可失败容量预留 + 按真实 `capacity()` 增量复核预算，仍不消费 `items`）**：
   - 标准库 `VecDeque::try_reserve_exact(additional)` 的参数 `additional` 是**相对当前 `len()` 的额外槽位数**（保证调用后 `capacity() >= len() + additional`）。因此**参数必须直接传本批落入该桶的条数 `cnt`**（例如 `len=15, cap=16, cnt=5` 时传 `cnt=5` 保证 `capacity() >= 20`；传差值 4 只会保证 `cap >= 19` 导致 B1 第 20 次 push 隐式 realloc——该错误用法明确禁止）。
   - 对每个满足 `queues[t][c].len() + cnt[t][c] > queues[t][c].capacity()` 的桶调用 `try_reserve_exact(cnt[t][c])`；同时检查本批无需新扩容但历史 `accounted_capacity` 小于 `capacity()` 的桶（之前超配遗留）。
   - 所有 `try_reserve_exact` 返回 `Ok` 后（此阶段中若有桶返回 `Err` 也照常走到下方「统一预算复核与 Err 处理」保证已扩容量如实入账），计算真实新增容量：对每个桶求 `real_new_cap = queues[t][c].capacity()`，若 `real_new_cap > s.accounted_capacity[t][c]`，累加 `real_delta_bytes += (real_new_cap - accounted_capacity[t][c]) × size_of::<Envelope>()`。
   - **统一预算复核（B1 前唯一准绳）**：
     - 若发生 `try_reserve_exact` Err 或 `(s.capacity_bytes_used + s.live_bytes_used.load(Ordering::Relaxed)) + real_delta_bytes + meta_cost > s.metadata_budget`：
       - 按真实 `capacity()` 把各桶 `accounted_capacity` 与 `capacity_bytes_used` **如实更新到位**（已扩出来的物理内存已产生，预算账绝不少记，后续复用这些已记账容量无需再付费）；
       - 释放 `sched_mu`（`items` 原封未动，此阶段未 push 任何元素）后返回 `Err(SubmitErrorOf { kind: AllocFailed（或 MetadataBudgetExhausted）, item: items })`；错误优先级：有 `try_reserve` Err 报 `AllocFailed`，无 Err 但预算复核不过报 `MetadataBudgetExhausted`（确定性写明）；
     - 若复核通过：把 `s.accounted_capacity[t][c]` 更新为 `queues[t][c].capacity()` 并把 `real_delta_bytes` 加进 `capacity_bytes_used`（单调不减，见 §4.2），随后进入 B1。
   - **B1 零分配保证**：因所有桶已满足 `capacity() >= len() + cnt`，B1 每 push 一个元素到对应桶尾均不发生重新分配，且 `capacity_bytes` 与实际 capacity 严格相等无漏记。
4. **阶段 B1（纯装箱与 push，除 OOM abort 外语义上不可失败、不 unwind）**：
   - **契约明确冻结**：阶段 B1 只执行 `Box::new(closure)`（Rust 标准分配器 OOM 默认 `handle_alloc_error` → **`abort()` 进程终止，不 unwind**；由于 B0 已用 `try_reserve_exact` 把 VecDeque 分配全部前置到可失败预留，B1 唯一 alloc 就是闭包 Box，若调用方环境要求绝对不 abort 可在构造器加 `preboxed_jobs` 选项——V1 冻结标准语义并文档明示）、已验证下标的 `push_back`（容量已 B0 保证充足，零分配）、`u64` 饱和/已限幅整数加减与位图刷新。**B1 不含任何 `panic!`/`unwrap`/`expect`/用户代码调用，因此在 Rust 语义下不存在「B1 中途 unwind 导致半批残留」的执行路径。**
   - 循环内用 `for item in items` 消费（因为无 unwind 路径，`IntoIter` 剩余元素析构路径不可达），为每个元素分配单调递增 `enqueue_seq` 推入 `queues[t][c]` 尾，`tag_len[t][c] += 1`、`pending_total += 1`、`refresh_masks_locked` 同步，`s.live_bytes_used（AtomicUsize，仅 `sched_mu` 内 fetch_add） += slot.meta_charge（该任务创建 slot 时写入的精确 `live_charge::<F>()`）`，同时 `handles.push(...)`（已 `with_capacity(n)`，push 零分配）。
   - 全部 `n` 条 push 完毕后（此刻批次所有任务同时处于同一 `sched_mu` 保护下），调用 `cv_sched.notify_all()`。
5. **原子发布线性化点**：**释放 `sched_mu`（`drop(sched_guard)`）的那一瞬**即批次对全部并发 worker 可见的唯一时刻。此前任何 worker 因拿不到 `sched_mu` 都不可能观察到部分批次；释放锁后批内 `enqueue_seq` 保持输入顺序连续递增。
- **锁内零 Drop 纪律对批次同样成立**：Err 分支返回的 `items` 由调用方在锁外接收并决定是否 drop；`handles` 返回给调用方。函数内部没有任何 `drop` 用户对象的调用。

### 3.5 锁顺序图、锁内禁 Drop 纪律与丢失唤醒证明

**锁模型：单锁约束（比层级排序更强，彻底无环）**：

- `sched_mu` 保护调度器全部共享可变状态（桶队列、`tag_len`、`tag_mask`、`tier_mask`、`pending_total`、`running_total`、`close_state`、`inflight` 数组、元数据预留额度计数、自动升降档 `auto` 状态数组）。
- `slot.mu` 仅保护单个任务终态槽 `SlotState`（与 `slot.cv` 配对）。

**铁律「零锁嵌套、锁内零用户 Drop」**（任何时刻每线程至多持有一把 mutex，环等待在数学上不可能存在）：

1. 持 `sched_mu` 期间：**禁止**获取任何 `slot.mu`；**禁止** drop 任何 `Arc<TaskSlot>`、`TaskSlot` 内容、`Envelope`、闭包或 `R`（唯一例外是纯移动 move 出所有权，不在原地析构）；**禁止**调用任何用户闭包或池钩子。所有 `Option::take()` 取出的值（如 `inflight[w].take()`、close 摘除出的 Vec）一律先存入当前栈帧局部变量，**在释放 `sched_mu` 之后再让它们离开作用域析构**（下述代码用显式 `drop(sched_guard)` 在先、使用局部变量在后保证顺序）。
2. 写或读 `TaskSlot` 终态时：**先在不持有 `sched_mu` 的上下文里 lock `slot.mu`、写完/读完立即释放 `slot.mu`**；若之后需要改调度计数或唤醒调度，则先确认 `slot.mu` 已释放再 lock `sched_mu`。
3. **worker 退出与计数清理唯一出口（杜绝双扣 C1）**：worker 主循环内**绝不手动写 `workers_alive`**（退出时 `workers_alive` 减 1 **只**在 `WorkerExitGuard::drop` 里执行一次）。`running_total` 与 `inflight[w]` 的减少**只在两个互斥地方发生**：①正常闭包执行完毕的 `finish_claim_task` 清理段（把 `inflight[w].take()` 出来的记录存局部变量 `done_rec`，释放锁后 drop `done_rec`，同时 `running_total -= 1`；此时 `inflight[w]` 已变 `None`）；②若 worker 在①之前因意外 unwind/异常提前 return 导致 `inflight[w]` 仍为 `Some`，则由 `WorkerExitGuard::drop` 兜底清理（见 §7.2）。二者通过「`inflight[w]` 是否已被 `take()` 清空」这一唯一事实源互斥，永不重复扣减。
4. `Condvar` 配对固定：`cv_sched` 只配 `sched_mu`；`slot.cv` 只配 `slot.mu`；`join_cv` 只配 `sched_mu`（复用 `cv_sched` 即可，冻结复用 `cv_sched` 一个调度条件变量）。

**锁内 push 与唤醒协议（防丢唤醒证明）**：

```rust
// 生产者（submit / submit_batch / close）：
// 持 sched_mu 完成 push + 计数/mask 更新后，在仍持锁下调用 cv_sched.notify_all()（批次/关闭）或 notify_one()（单任务），然后 drop(g)。

// 消费者（worker 主循环骨架）：
// 栈帧局部变量声明顺序：先声明局部持有物（last_rec / closed_removed），最后声明 sched_guard 之前确保 guard 覆盖整个循环
struct WorkerExitGuard { w: usize, core: Arc<SharedCore> }
// Drop 实现见 §7.2：锁内只把 inflight take 到局部变量 taken_rec 并单点扣减计数，释放内部 MutexGuard 后于锁外写终态与 drop。

let mut exit_guard = WorkerExitGuard::new(w, Arc::clone(&core)); // 初始时锁外把 workers_alive += 1 完成（worker 启动时登记）
let mut g = sched_mu.lock()...; // MutexGuard 声明在局部变量之后 → Rust 反向析构保证先 drop(g) 再析构其它局部！
loop {
    if let Some(claimed) = claim_locked(&mut g, w, &mut local, &mode, fairness_cap, &mut clock) {
        // claimed 在循环体外层作用域取出，先 drop(g) 再执行闭包：
        drop(g);
        let outcome = run_job_outside_lock(claimed.job_env, &claimed.slot); // 锁外执行含内层 catch_unwind 的闭包
        // 1) 锁外写 slot 终态（内部自锁 slot.mu，写完立即释放）：
        write_terminal_outcome(&claimed.slot, outcome, &mut local_finished_result); // local_finished_result 为 Option<R> 供后续交付/丢弃
        // 2) 重新拿 sched_mu 清 running 账（inflight.take() 结果存外层局部变量 last_rec，绝不在锁内 drop）：
        g = sched_mu.lock()...;
        let done_rec = g.inflight[w].take();
        g.running_total -= 1;
        maybe_notify_all_done(&g); // 若 pending/running/settling_cancelled 全零则 cv_sched.notify_all()
        drop(g);                   // 先释放 sched_mu
        drop(done_rec);            // 再在锁外 drop 取出的记录（若其 Arc 为末引用也在锁外析构 slot！）
        drop(local_finished_result); // 未取走的结果 R 也在锁外 drop
        g = sched_mu.lock()...;    // 重新拿锁进入下一轮循环判断
        continue;
    }
    if should_worker_exit_locked(&g, w) {
        // 不在循环内手动减 workers_alive！直接退出 loop → 函数返回 → 反向析构先 drop(g)（MutexGuard 后声明先析构）
        // 然后 exit_guard Drop 统一减 workers_alive、notify_all 并唤醒 join。
        break;
    }
    g = cv_sched.wait(g).unwrap_or_else(PoisonError::into_inner);
}
// 函数栈展开顺序：g（MutexGuard，最后声明）先析构释放 sched_mu → 然后 exit_guard Drop 运行（安全再拿 sched_mu 更新并唤醒）→ 其它栈局部在锁外析构。
// 函数作用域结束：依声明逆序自动先 drop(g) 释放 sched_mu，再 drop(exit_guard) 完成唯一一次 workers_alive 扣减。
```

> 上述 Rust 变量声明顺序是关键实现约束并写入代码注释：`exit_guard` **必须先于** `g: MutexGuard` 声明（Rust 局部变量按声明逆序 drop，`g` 后声明故先 drop）。测试中专设一条「正常 worker 全部退出后 `workers_alive == 0` 且 `running_total == 0` 且 `crash_count == 0`」断言（IT-05/IT-12）抓双扣回归。

`should_worker_exit_locked` 的条件恒为（与 `close_state` 配套）：
- `s.close_state != CloseState::Open`
  且 `s.pending_total == 0`（所有队列已无任务；Close(Cancel) 可取消项已在首次 close 时摘除）
  且 `s.running_total == 0`（所有已 claim 任务均已跑完清理并 `take()` 掉 `inflight`）
  且 `s.settling_cancelled == 0`（所有 close 摘除项均已在锁外完成 `CancelledBeforeStart` 落账与句柄析构）。

主循环每次执行完闭包重新拿锁或从 `cv_sched.wait` 醒来后都先执行 `claim_locked` 再判退出谓词；`close()` 首次变更 `close_state` 时及每次 `settling_cancelled`/`running_total` 递减归零时均在持 `sched_mu` 下执行 `cv_sched.notify_all()`。`close` 重复并发调用只有第一个写 `close_state` 成功返回 `true`，其余幂等返回 `false` 并同样补一次 `notify_all()`。`executor_join` 消费的线程 `JoinHandle` 在全部 worker 返回后才 `join()` 完成，而 worker 返回前最后一个离开的 `WorkerExitGuard` 已在 `sched_mu` 下确认 `workers_alive` 减至 0 并唤醒，故 `executor_join` 返回时严格保证 §6.1 四项承诺全部落账完毕。

### 3.6 Poison 策略

锁内代码严格禁止可能 panic 的操作（位图位移已限 `c < 64`、索引已限 `t < W && c < K`、Vec 下标经越界前置检查、`tag_len` 增减与 `len()` 同步断言 `debug_assert`）。对 `Mutex` 一律采用 `unwrap_or_else(|e| e.into_inner())` 的容错恢复，不因无关 panic 污染而永久锁死调度器；若 `debug_assert` 在测试中发现状态不一致则立即 panic 暴露 bug（测试期 fail-fast，生产 `debug_assert` 编译关闭）。

---

## 4. class_id 映射与元数据预算

### 4.1 ClassId 稠密槽位契约（消除 u32 任意值与位图冲突）

```rust
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ClassId { slot: u32, registry_tag: u64 } // 字段全私有；外部无法凭空构造；slot < k 恒成立

pub struct ClassRegistry { k: u32 } // 构造期冻结 k，存于 Arc 内与执行器同寿

impl ClassRegistry {
    pub fn new(k: u32) -> Result<Self, ConfigError>; // 仅接受 1..=64；其余 ConfigError::InvalidClassCount
    pub fn len(&self) -> u32;                         // 即 K
    pub fn id(&self, slot_index: u32) -> Result<ClassId, ClassIdError>;
    // slot_index >= K → Err(ClassIdError::OutOfRange { index, k })；否则 Ok(ClassId { slot: slot_index, registry_tag: 本注册表唯一 tag })
}
```

- **稠密槽位、构造期冻结、不删除、不复用、无 generation**：`ClassId` 的有效期严格等于 `ClassRegistry`（及其所属执行器）的生命周期。`ClassRegistry` 提供 `Arc<ClassRegistry>` 共享给生产者；跨执行器误用另一注册表产出的 `ClassId` 时，只要数值 `< 本执行器 K` 会落在同编号槽位——为防止这种「跨注册表混号」，在每个 `ClassId` 的 `registry_tag` 字段（单调分配的唯一注册表序号）参与相等性与入队校验，入队时若 `registry_tag != 本执行器 tag` 直接返回 `SubmitErrorKind::ForeignClassRegistry`（已列于 §1.1 枚举）。这把「不同注册表同下标串号」也彻底封死，零运行时映射表开销。
- `K = 1` 快路径：`tag_mask` 恒只用 bit 0，`claim_locked` 档内 tag 循环退化为直接检查 `c = 0`（编译器或显式分支 O(1)），切盆计数语义不变。

### 4.2 元数据预算（接收前检查；容量账只增不退、永不双计；字段名统一 `capacity_bytes_used`）

元数据内存拆成**两个物理性质完全不同的分量**分别记账（分量相加即 `metadata_used_total`，永不混算）：

1. **桶容量分量 `metadata_used.capacity_bytes_used`（单调不减，与 VecDeque 实际 capacity 严格对应）**：
   - 单位：`size_of::<Envelope>()` 字节/槽。某桶 `VecDeque` 分配了多少槽位容量，就记多少字节，**pop 出队绝不减这个分量**（因为 `pop` 不会把内存还给分配器，`capacity()` 没缩！这彻底消除「退费但容量不缩」的超支反例）。
   - 初始预分配：若构造参数 `initial_queue_capacity_per_bucket = C0`（`C0 ≥ 0`，默认冻结 `16`），则构造时对所有 `W × K` 个桶执行 `VecDeque::with_capacity(C0)`，初始 `capacity_bytes = (W * K * C0) * size_of::<Envelope>()`（实际以各桶构造后真实 `capacity()` 求和为准）。
   - **构造期硬闸**：构造时立即检查 `initial_capacity_bytes <= metadata_budget`，若超出（例如用户给了极小预算配大初始容量）→ **构造直接返回 `Err(ConfigError::MetadataBudgetSmallerThanBase { base_bytes, budget })`**，绝不让池子在出生时就已经超预算。
   - 运行时扩容：仅通过 §3.4 阶段 B0 的 `try_reserve_exact` 发生；扩容前先用各桶 `try_reserve_exact` 申请的 `delta` 字节总和预加进 `capacity_bytes` 做预算检查，实际 `try_reserve_exact` 成功后按各桶真实 `capacity()` 增量精确结算到 `capacity_bytes_used`（并以 `accounted_capacity` 记录已付账额度防重复计费）。**队列总已付账 capacity 上限**由这个预算硬封顶：`Σ accounted_capacity[t][c] ≤ metadata_budget / size_of::<Envelope>()` **恒成立**（`capacity()` 若因分配器多给超过 `accounted_capacity`，差额在下次入队 B0 复核时一并按真实 `capacity()` 补记入 `capacity_bytes_used`）。（与 `max_pending_tasks` 独立，不再使用那个被反例证伪的「总容量 ≤ max_pending + W*K」公式）。
2. **在途任务对象分量 `live_bytes_used`（统一唯一公式、唯一扣点、唯一退还点）**：
   - **唯一计费公式**（泛型函数 `fn live_charge<F>() -> usize { size_of::<F>() + SLOT_META_OVERHEAD_BYTES }`，常量 `SLOT_META_OVERHEAD_BYTES = 128` 覆盖 `TaskSlot` 本体与其 Arc 控制块固定余量）：闭包 Box 字节 `size_of::<F>()` + 槽位份额 128B。`Envelope` 槽位本身已在桶 `capacity_bytes` 里计过，**严禁**再往 `live_charge` 里加 `size_of::<Envelope>()`（否则双计且无处退还）。
   - **唯一扣点**：与 §3.4 预检 `meta_cost` 共用同一个 `live_charge::<F>()`——预检的 `meta_cost = n × live_charge::<F>()`，B1 实际每 push 一个任务就扣 `live_charge::<F>()`，并将该精确整数存入该任务的 `slot.meta_charge` 字段。预检与扣账 100% 同一个值。
   - **唯一退还点（移至 `TaskSlot::drop`，内存真释放才退，严格晚退偏严）**：`live_bytes_used` 的唯一退还代码写在 **`TaskSlot::drop`** 中——当 `Arc<TaskSlot>` 最后一个强引用消失、`TaskSlot` 连同其内部暂存的 `Option<R>` 一起真实析构释放时，按建槽时存入的 `self.meta_charge`（固定整数，绝不修改）恰好执行一次 `live_bytes_used.fetch_sub(self.meta_charge, Ordering::Relaxed)`。
     - **为何挂 `TaskSlot::drop` 而不是终态落账点**：外部调用方若一直攥着 `TaskHandle` 不取结果，终态虽已落账，但 `R`（可能内含池句柄或大内存）仍在 `TaskSlot` 内驻留——若在终态落账即退账，会出现「账已退、内存仍驻留」的早退偏松导致真实驻留超预算。挂到 `TaskSlot::drop` 后：闭包 Box 在闭包执行完即先于 slot 释放、slot 本身也在 drop 这一刻才真正释放，退账时间**始终 ≥ 内存真实释放时间**（晚退），账本占用任意时刻 **≥** 该任务真实仍占用的元数据字节，严格保守偏严、绝不漏管超支。
     - **每任务恰好一次保证**：`Arc` 语义保证 `TaskSlot::drop` 在整个生命周期**恰好运行一次**；建槽扣账在 B1 恰好一次，因此「一次 `fetch_add` 对一次 `fetch_sub`」恒配对，零漏退零双退。
     - **禁循环引用与 Weak 升级规则**：`TaskSlot` 持有调度器核心的字段类型为 `core: Weak<SharedCore>`（**严禁 `Arc<SharedCore>`**——否则 `SharedCore.inflight → Arc<TaskSlot> → Arc<SharedCore>` 会形成引用环导致永不 drop）。`TaskSlot::drop` 中执行 `if let Some(core) = self.core.upgrade() { core.live_bytes_used.fetch_sub(self.meta_charge, Ordering::Relaxed); }`：若 upgrade 成功说明账本仍在正常退还；若失败说明调度器 `SharedCore` 本身都已析构、预算账内存已一并释放，无需再退。`TaskSlot` **绝不持有 `TaskHandle` 或 Envelope 引用**。任务落终态后外部 `TaskHandle` 被 drop 或消费取走结果时，`Arc` 计数归零触发 `TaskSlot::drop` 完成退账。V1 不做 slot 对象池复用；若未来引入槽位复用，退账点须同步迁至「槽位归池可复用点」，不可沿用 `drop`。

由此 `metadata_used_total = capacity_bytes_used + live_bytes_used ≤ metadata_budget` 在所有时刻（包括扩容、close 摘除中、超时延迟完成、worker panic）恒成立，接收前检查 `capacity_bytes_used + live_bytes_used.load(Relaxed) + 本次预计增量 <= metadata_budget`（该检查与随后的 B0/B1 扣账全程在 `sched_mu` 锁内原子完成）即可保证运行期永不超预算。
  - **字段载体与并发方向**：`capacity_bytes_used: usize` 只在 `sched_mu` 下读写；`live_bytes_used: AtomicUsize` 放在 `SharedCore` 共享区——**加**在 `sched_mu` 锁内 `fetch_add`、**减**在 `TaskSlot::drop`（持 `Weak<SharedCore>`，`upgrade()` 成功即取到 `core` 执行 `fetch_sub`，失败说明调度器与账本本身都已销毁无需再退）`fetch_sub`。并发退还只会让 `live_bytes_used` 变小（使预算更宽松），不会使已通过的预算检查后来变成超支，方向安全；绝无普通 usize 字段跨两把锁读写造成 data race。

### 4.3 空间复杂度与冷启动成本报告义务

- 稠密矩阵 vs 惰性稀疏映射**已由冻结规则选定构造期稠密预分配**，因此无需运行时映射表（HashMap）开销、无惰性并发初始化协议、无 class churn（槽位永不删除复用）。设计报告与基准报告必须如实列出：
  - 固定桶基座字节数 `B_base(W, K)`（构造时输出到 `ExecutorMetrics::base_metadata_bytes`）；
  - 初始队列预分配字节 `B_init`；
  - 冷启动首次入队分配次数（默认 `initial_capacity=16` 下应为 **0**）；
  - 超过初始容量后的扩容分配次数、扩容峰值字节、稳态 RSS 增量（用进程 RSS 前后差测）。

---

## 5. 粘滞与浸没冲突决策及 Q/T 预注册

- **冲突消解结论**：「最高非空档优先」只在**发生重选的时刻**成立；是否重选由显式选择的 `StickyMode` 决定。`StickyFIFO` 绝不宣称新到高档即时优先；`BoundedStickyImmersion` 保证高档任务在「当前闭包执行完 + 至多 Q-1 个当前盆后续任务（或时间片 T 粒度）」内获得重选机会，再叠加 `M_aging` 机会兜底保证全局最老 Ready 任务有服务机会上界。
- **默认值不替用户偷选**：构造器 `sticky_mode: StickyMode` 与 `fairness_dispatch_cap: Option<u64>` **均为构造参数显式传入**（为避免隐性选择，冻结 `ExecutorConfig` 这两个字段**不设 `Default`**，构造器对未填写字段返回 `ConfigError::MissingStickyConfig`——编译期用 builder 消耗式 `with_sticky(mode)` 或字段公开必填使调用方必须写）。冻结采用 **builder 消耗式必填校验**：`ExecutorBuilder::new(k, w)` 后未调用 `.sticky_mode(...)` 则 `.build()` 返回 `Err(ConfigError::StickyModeRequired)`。零隐含语义。
- **预注册候选参数**（在 Gate 2 预注册文件中冻结，供本次验证使用的当前候选值）：
  - `BoundedStickyImmersion` 候选：`Q ∈ {8, 32}`（两档预注册对比臂），`T = 2ms`（`Duration::from_millis(2)`），时钟每 16 次 pop 摊销检查一次；
  - `fairness_dispatch_cap` 候选：`M = 256`（成功 dispatch 次数上界）与 `None`（纯原版无上界对照）配对比较；
  - 对照负载 D1（必须含动态到达，不允许只测预入队静态批）：
    - 前 10ms 仅低 `weight_tier`（如 tier 0）持续洪泛（每个任务 0.5ms CPU，生产者以 20k task/s 速率补充），第 10ms 起一次性注入 64 个高档 `weight_tier = W-1` 任务（其中 32 个 5ms 长任务、32 个 0.1ms 短任务）并持续低优洪泛至全部结束；
    - 测量指标：每个高档任务的 `ready-to-start`（入队时刻→worker 开始闭包执行时刻，单调时钟记录）、局部性命中代理（同盆连续 pop 长度均值、切盆次数 `basin_switches`）、makespan、未升档/未选档最老 Ready 年龄。
  - 判定规则预注册（Gate 3 采样门）：`BoundedStickyImmersion` 的高档 `ready-to-start` p95 必须显著优于纯 `StickyFIFO(None)`（CI 上界 < 1）且不出现低档任务服务机会超界（启用 `M` 时零超界断言）；同时测量 `StickyFIFO` 在同工作集上的 makespan 优势是否保留，作为 opt-in 推荐依据，**不靠拍脑袋指定唯一默认**。

---

## 6. 两阶段收敛：executor_join 与 pool_quiescence

### 6.1 两个严格不同的完成概念

1. **`executor_join(&self) -> JoinReport`**（阻塞当前调用线程直至收敛）与 **`join_timeout(&self, dur: Duration) -> JoinObservation`**（非无限阻塞）：
   - 内部 `Executor` 持有 worker `JoinHandle` 列表于 `Mutex<Option<Vec<JoinHandle<()>>>>>`（只由执行器外壳持有；worker 本身只持 `Arc<SharedCore>`）。
   - `executor_join`：先触发 `close(CloseMode::Drain)`（若尚未 close；若已 `Closing(Cancel)` 则保留原 Cancel 模式不篡改），然后取出 JoinHandle 并逐个 `join()`。注意：**`executor_join` 消费或内部独占化 join 句柄**（`join(&mut self)` 或 `self` 消费式——冻结为 **`fn join(mut self) -> JoinReport` 消费式** + 若要外部观察可用 `join_timeout(&mut self, ...)`，防止多方同时 join 同一批句柄导致重复 join 或死锁；`&self` 版本需要额外状态机防并发 join，因此冻结简单无歧义的接口形态：`fn join(mut self) -> JoinReport` 与 `fn join_timeout(&mut self, dur: Duration) -> JoinObservation`）。
   - `executor_join` 完成（返回 `JoinReport`）**严格承诺**：
     1. 所有 worker OS 线程已退出并被 `join`；
     2. 所有 accepted 任务的 `TaskOutcome` 终态已恰好一次写入各自 slot（`CancelledBeforeStart`/`Completed`/`CancelledCooperative`/`Panicked`）；
     3. `running_total == 0`、所有队列 `pending_total == 0`、所有 `inflight[w]` 为空；
     4. 队列与闭包环境中未交付的捕获句柄已全部按 `ClosePoolPolicy` 在锁外释放或交还（无泄漏在锁内队列里）。
   - `join_timeout(&mut self, dur)`：使用 `slot`/core 条件变量有界等待收敛；到期未收敛返回 **`JoinObservation::StillRunning { active_workers: usize, pending_tasks: usize, running_tasks: usize }`**（真实计数快照），**绝不谎称线程已终止**。返回值里不销毁 `self`（`&mut self` 可再次调用 join/join_timeout 或放手）；若调用方随后直接 drop `self`（Executor 外壳），内部 `SharedCore` 的 `Arc` 仍被尚在运行的 worker 持有，worker 继续安全跑完闭包再自行退出（JoinHandle 若未 join 则由 Rust 标准库 detach，OS 线程资源在退出后自动回收）。**绝不强杀 OS 线程，绝不发生 worker 悬垂引用**。
2. **`pool_quiescence` 与 `pool_destroyed`**（不由 `executor_join` 承诺）：
   - 已核实源码：`Owned<T>` 持有 `pool: Arc<ObjectPool<T>>` **强引用**。因此：
     - `executor_join` 返回只说明 worker 和 accepted 任务收敛；外部调用方手里仍存活的 `SharedPooled<T>` / `Owned<T>` 继续持有对象与池的 `Arc`。
     - 池侧精确观察量：`pool.metrics()`（公开 API，返回 `idle` / `borrowed` 等，已核实 `metrics()` 存在）+ `Weak<ObjectPool<T>>::upgrade()`。
   - 提供明确的独立判据函数：
     ```rust
     pub enum PoolConvergence {
         /// 执行器已 join 完成，且池内 borrowed（外部借出未还）计数为 0——所有对象要么在池 idle 里，要么已按规则销毁。
         ExecutorJoinedAndNoBorrowedOut,
         /// 还有外部句柄/对象在外部持有中（borrowed > 0），池仍被外部强引用保活
         ExternalHandlesOutstanding { borrowed: usize, idle: usize },
         /// 外部所有强引用均已释放：Weak::upgrade() == None，ObjectPool 本体与剩余 idle 对象已全部销毁（pool_destroyed）
         PoolDestroyed,
     }
     pub fn observe_pool_convergence<T>(pool_weak: &Weak<ObjectPool<T>>, executor_joined: bool) -> PoolConvergence;
     ```
   - 长生命周期外部句柄持有测试证明：只要外部还持有 1 个 `SharedPooled`，`Weak::upgrade()` 必为 `Some`（池不被销毁），但 `borrowed` 计数如实反映它在外面——`executor_join` 不承诺它归零；外部句柄 drop 后，`borrowed` 按 `ClosePoolPolicy` 归零或按 `DropOnReturn` 销毁，最终 `Weak::upgrade() == None` 才算 `PoolDestroyed`。所有概念闭合无混用。

---

## 7. Panic 可恢复边界与 worker 退出结算

### 7.1 可恢复 vs 不可恢复（Rust 语言级事实，不做虚假承诺）

**可恢复边界（有代码路径与测试证明）**：
1. **用户闭包 panic**：在 worker 线程内以 `let r = catch_unwind(AssertUnwindSafe(|| job(token, handle)))` 捕获。闭包 unwind 展开的是 `job` 调用栈帧，未跨出 `catch_unwind`；`TaskSlot` 写 `Panicked` 终态在 `catch_unwind` 返回后正常上下文执行（非 unwinding 状态），worker 循环继续取下一任务。
2. **池内 reset / weight 钩子 panic**：由既有 `objpool.rs` 自行 `catch_unwind` 处理（`reset_panicked` 丢弃对象、weight panic 重抛后被外层闭包 `catch_unwind` 接住），本执行器不重复包裹破坏其语义。
3. **返回通道发送失败**：oneshot/channel 对端已 drop 只导致发送返回 `Err(SendError)`，忽略并记 `result_unobserved`，不 panic。

**不可恢复边界（文档明文声明，绝不承诺存活）**：
1. **析构函数在 unwinding 途中再次 panic**：Rust 语言直接 `std::process::abort()`，任何 `catch_unwind` 都无法拦截。若闭包捕获的 `H` 的 `Drop` 在闭包 panic unwind 时 panic，进程终止是 Rust 原生语义；本设计保证的是：**用户闭包本身的 panic 在没有二次 Drop panic 时绝不会杀死 worker**。`Drop` panic 单独发生在 `drop(slot)`/`drop(closure)`（非 unwind 期）由外层 worker 捕获并走 `WorkerExitGuard`。
2. **调度器内部不变量损坏（bug）**：`debug_assert` 失败或逻辑 panic 逃出 worker 主循环时，worker 线程终止。

### 7.2 `inflight` 与 `WorkerExitGuard`（O(1) 无遗漏兜底）

关键结构性事实：**一个阻塞 worker 在同一时刻最多运行一个闭包**。因此不需要复杂任务链表，每个 worker 有且仅有一个在途任务槽位：

- 在 `SchedState` 中设固定数组 `inflight: [Option<InflightRecord>; MAX_WORKERS]`（`InflightRecord { task_id: u64, slot: Arc<TaskSlot>, started_at: Instant }`）。`MAX_WORKERS` 构造期冻结（`1..=1024`），预分配在基座里（空 Option 不分配堆）。
- `claim_locked` pop 到任务时**在同一 `sched_mu` 事务内**写入 `inflight[w] = Some(record)` 并 `running_total += 1`。
- worker 正常完成闭包后的清理顺序（严格按零锁嵌套）：
  1. 先 `slot.mu` 写终态（非 unwinding 安全上下文）并释放 `slot.mu`；
  2. 再获取 `sched_mu`：`let done_rec = s.inflight[w].take();`、`running_total -= 1`，若满足退出条件 `cv_sched.notify_all()`，先释放 `sched_mu` 再 `drop(done_rec)`（绝不在 `sched_mu` 内写 `= None` 析构 `Arc`，与 MUT-19 一致）。
- `WorkerExitGuard` 精确 Drop 实现（只在本守卫一处扣减 `workers_alive`；只在本守卫一处兜底清理未 take 的 `inflight[w]`；锁内零 drop）：

const ORPHAN_CHUNK: usize = 64; // 固定栈分块大小：64 × size_of::<Option<Envelope>>() ≈ 10 KiB 栈空间，零堆分配、零预算占用

struct WorkerExitGuard {
    w: usize,
    core: Arc<SharedCore>,
}

impl Drop for WorkerExitGuard {
    fn drop(&mut self) {
        // 调用前提：此刻调用栈不持有任何 sched_mu 或 slot.mu（由 worker 声明顺序保证先 drop(MutexGuard) 后 drop(本 guard)）。
        // 1) 锁内段 A：只移动/整数计数/位图刷新，不 drop 任何 Arc 或闭包
        let mut need_orphan_drain = false;
        let taken_rec = {
            let mut s = self.core.sched_mu.lock().unwrap_or_else(PoisonError::into_inner);
            let rec = s.inflight[self.w].take(); // 正常完成清理已 take 过 → 这里为 None，绝不重复减 running_total
            if rec.is_some() {
                s.running_total -= 1;
                s.crashed_workers += 1;
            }
            s.workers_alive -= 1; // 全局唯一一处 workers_alive 减 1（worker 主循环绝不手动减）
            if s.workers_alive == 0 && s.pending_total > 0 {
                // 执行器已无 worker：原子进入 Closing(Drain) 拒收一切后续新提交（若仍 Open 则关闸），防止分块清队期间外部继续塞任务
                if s.close_state == CloseState::Open {
                    s.close_state = CloseState::Closing(CloseMode::Drain);
                }
                self.core.pool_policy.pool_open.store(false, Ordering::Release); // 同步池归还策略标志
                need_orphan_drain = true;
            }
            s.cv_sched.notify_all();
            rec
        }; // 内部 sched_mu 在此处已释放！

        // 2) 锁外段 A：无调度锁在手，补写本 worker 在途任务终态并释放记录
        if let Some(rec) = taken_rec {
            write_terminal_once(&rec.slot, TaskOutcome::WorkerExit); // 内含 is_terminal 吸收态检查，绝不覆盖已有终态；不动预算账（预算退还在 TaskSlot::drop）
            drop(rec); // 锁外释放 Arc；若此为末个 Arc 则触发 TaskSlot::drop 退还 meta_charge
        }

        // 3) 孤儿任务固定栈分块清队（零堆分配、零 unwrap、循环直到队列真清空）：
        if need_orphan_drain {
            loop {
                // [Option<Envelope>; 64] 在栈上，元素初始全 None；[const { None }; N] 支持非 Copy 类型 const 块初始化
                let mut batch: [Option<Envelope>; ORPHAN_CHUNK] = [const { None }; ORPHAN_CHUNK];
                let n_taken = {
                    let mut s = self.core.sched_mu.lock().unwrap_or_else(PoisonError::into_inner);
                    let mut k = 0usize;
                    'outer: for t in 0..s.w {
                        for c in 0..s.k {
                            while s.tag_len[t][c] > 0 && k < ORPHAN_CHUNK {
                                if let Some(env) = s.queues[t][c].pop_front() {
                                    batch[k] = Some(env); // 纯 move 入栈数组槽（原为 None，不触发旧值 drop），零分配零 panic
                                    k += 1;
                                    s.tag_len[t][c] -= 1;
                                    s.class_queue_depth[c] -= 1;
                                    s.pending_total -= 1;
                                } else {
                                    break; // 防御：len 与队列一致时不会走到
                                }
                            }
                            s.refresh_masks_after(t, c); // 锁内单点刷新 tag_mask/tier_mask（不碰用户代码）
                            if k == ORPHAN_CHUNK { break 'outer; }
                        }
                    }
                    s.cv_sched.notify_all();
                    k
                }; // sched_mu 已释放！

                // 锁外处理这 ≤64 个孤儿：逐个落 WorkerExit 终态并 drop（其内部闭包句柄在锁外析构；slot 份额随 Arc 归零在 drop 退还）
                for slot in batch.iter_mut().take(n_taken) {
                    if let Some(env) = slot.take() {
                        write_terminal_once(&env.slot, TaskOutcome::WorkerExit);
                        drop(env);
                    }
                }
                if n_taken < ORPHAN_CHUNK { break; } // 本轮不足一整批 → 已把全部桶扫空，分块循环终止
                // 因 close_state 已是 Closing(Drain)，外部新 submit 全部被拒并退回原 items，队列只减不增，循环必在有限步内结束
            }
        }
    }
}
```

**末 worker 退出与 `executor_join` 的时序闭环证明**：
- 若用户在**未调用 `close`、全部 worker 均异常退出**时调用 `join(self)`：`join` 内部先触发 `close(CloseMode::Drain)`（即使对死线程调用 close，也会把 `close_state` 改为 Closing），随后 `join()` 所有 worker 的 OS `JoinHandle`；
- **最后一个退出的 worker 的 `WorkerExitGuard::drop` 在 OS 线程函数返回之前同步执行完毕**（包括把全部残留队列任务按 64 槽栈数组分块取到锁外、逐个写 `TaskOutcome::WorkerExit`、drop 闭包句柄，并在此前把 `close_state` 切到 `Closing(Drain)` 封住外部新提交）；Rust 标准库 `JoinHandle::join()` 保证在线程函数返回且局部变量全部析构完毕后才返回；
- 因此 `join` 完成所有线程 `join()` 的那一刻，`pending_total == 0`、`running_total == 0`、`settling_cancelled == 0`，且**每个已接受任务均已通过唯一入口 `write_terminal_once` 落入吸收终态并由 `TaskSlot::drop` 恰好一次结算元数据账**——§6.1 四项承诺在「全员异常退出」这一最坏情况下同样严格成立（统一落 `TaskOutcome::WorkerExit`，因其语义是「执行器已无执行体可用」，且 §2.1 五吸收态里含 `DoneWorkerExit`，状态机图、§1.2 表与测试一致按 `TaskOutcome::WorkerExit` 断言）。
- `should_worker_exit_locked` 条件保持 `close_state != Open ∧ pending_total == 0 ∧ running_total == 0 ∧ settling_cancelled == 0`（孤儿清队分块内已同步递减 `pending_total` 与闭包账，其 `live_bytes_used` 份额由 `TaskSlot` 释放退还；由于 `JoinHandle::join()` 等待每个线程 guard 完整析构完毕才返回，`executor_join` 结束时所有孤儿均已处理完）。

---

## 8. 「零 payload copy」定义、SliceHandle 边界与共享写协议

### 8.1 术语与四本独立计量账

全文档及后续代码/报告一律使用 **「零 payload copy」**，**禁止**单写「零拷贝」指代零分配。四本账分开测量与断言：

| 账 | 指标名 | 承诺口径 |
|---|---|---|
| 1. payload 拷贝 | `payload_bytes_copied` | **恒 = 0**（含冷启动、稳态、扩容、取消、拒绝、关闭全部路径——payload 只移句柄/引用/Range 描述符，任何路径都不 memcpy payload） |
| 2. payload 分配 | `payload_pool_constructed` / `payload_buffer_alloc_count` | **仅稳态预热窗口**承诺增量 = 0（冷启动新建、超宇宙上界/idle_cap 拒绝后重建属允许路径，单独测试如实报告次数） |
| 3. 调度元数据分配 | `scheduler_metadata_alloc_count` / `metadata_used_bytes` | **不设「零分配」口号**，只承诺**受 `metadata_budget` 硬上界约束**并在预热稳态窗口（不超预分配桶 capacity）内实测报告分配次数与上限（目标 0，实测超目标即如实记录） |
| 4. 句柄引用计数 | `arc_clone_count` / `arc_drop_count` | 单独计数（通过测试专用包装类型统计 drop 次数与字节写入验证，不强改全局 Arc 内部）；测量认领/入队/出队/跨 tag 迁移（本模型不支持队列中跨盆搬迁，明确写「不搬已在队任务」）的 refcount 增减次数预算（每次移动入队出队应为 0 次额外 Arc clone——所有权纯 move） |

CountingAllocator 测试边界（复审 §7 已指出）：`pool_constructed` 不变**不能**单独证明无 payload 重分配或复制。验收必须**同时**使用：
- 自定义 payload 类型 `ProbePayload { buf: Vec<u8>, marker: [u8; 16] }` 实现 `ByteLen` 权重接口并埋自定义字节校验与分配钩子（`Vec` 替换为不可变冻结 `Box<[u8]>` + 自定义全局/包装分配计数），记录每次深拷贝类方法的调用次数（若类型本身无拷贝方法，用内存页保护/`mprotect` 不可读校验或显式字节写入审计计数器证明 payload 内存区在入队→执行→归还全流程中**零写操作**——双向只读页防护法（已纠正「只设源页只读防不住 memcpy 写目标」的漏洞）：Windows 上用 `VirtualProtect`（测试 FFI 直接两行 extern 声明零三方依赖）同时准备**源缓冲页 A**（填魔数并设为 `PAGE_READONLY`）与**候选目标缓冲页 B**（填全 0 并也设为 `PAGE_READONLY`）。闭包只读取 A 计算结果；若执行器在入队/出队/迁移/归还任一步骤偷偷 memcpy 把 payload 写到 B 或复写源 A，写只读页立即触发硬件访问违例（Access Violation，测试进程立即失败）。源 A 与目标 B 双向只读防「写源/写已知旧目标」，再补第三条防线封住「写到新分配页 C」：测试窗口用测试专用 `CountingAllocator` 拦截**所有 `size ≥ 16 KiB` 的新分配**（payload 缓冲固定取 **256 KiB** 大块，而任何元数据分配 `live_charge` 只有几百字节到数 KiB——只要 `payload_len = 256 KiB` 远大于一切元数据块，任何想新建缓冲承接 memcpy payload 的目标页 C 都必须是 ≥256 KiB 的大块分配）。测试断言窗口内 `large_alloc_count(size >= 16 KiB)` 增量 == 0（桶 capacity 预分配若超 16 KiB 也必须在预热窗口前一次性完成并计入预热，不放进被测窗口）。「源只读 + 已知目标只读 + 无大块新分配」是覆盖堆/页路径的硬件陷阱强证据；另针对「分到栈上 8 KiB scratch 分块拷贝绕过 16 KiB 阈值」的边界，补第四道防线：闭包接收的 payload 视图参数类型为只读封装 `ReadOnlyView<'_, T>`（仅暴露 `&T`/只读字节切片方法，**不实现 `AsMut`/`DerefMut`/`as_ptr` 可写转换**），使执行器代码在类型层面拿不到指向外部业务缓冲的可写引用（仅能读源、写自身返回值 `R`），任何对执行器内部临时 scratch 的读写都不改变外部源/目标对象状态。四者联合构成对本执行器全部真实代码路径的**强证据组合**（诚实定性为强证据与硬件陷阱保护，不夸大为对任意恶意代码的形式化定理）。

### 8.2 SliceHandle 机械化边界

```rust
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SliceHandle { pub start: u64, pub len: u64 } // 用 u64 不用 u32，支持 >4GiB  backing

pub enum SliceError {
    Overflow,                     // start.checked_add(len) 为 None
    OutOfBounds { start: u64, len: u64, backing_len: u64 },
    IndexTooLargeForUsize,        // 转换到平台 usize 索引会溢出
}

impl SliceHandle {
    // backing_len: u64（64 位平台即 buffer 字节数，u32 宽类型如元素数时以元素计并写明单位）
    pub fn validate(self, backing_len: u64) -> Result<core::ops::Range<usize>, SliceError> {
        let end = self.start.checked_add(self.len).ok_or(SliceError::Overflow)?;
        if end > backing_len { return Err(SliceError::OutOfBounds { start: self.start, len: self.len, backing_len }); }
        let s = usize::try_from(self.start).map_err(|_| SliceError::IndexTooLargeForUsize)?;
        let e = usize::try_from(end).map_err(|_| SliceError::IndexTooLargeForUsize)?;
        Ok(s..e)
    }
}
```

- **空切片语义唯一冻结**：`len == 0` 且 `start <= backing_len` 是**合法**的空区间 `s..s`（闭包自行处理空区间不读写）；`start > backing_len` 即使 `len == 0` 也返回 `OutOfBounds`（严格常规 Rust slice 索引语义一致）。规则唯一无歧义。
- 池句柄侧只暴露 `resolve_slice(&self, h: SliceHandle, backing_len: u64)` 类型的只读访问器（返回 `Result<&[u8], SliceError>` 经 validate 后切片），不绕过底层真实长度检查。

### 8.3 `SharedPooled<T>` 共享写边界

`SharedPooled<T>` 内部是 `Arc<PooledHandleCore<T>>`（`PooledHandleCore` 内含 `Option<Owned<T>>` 与 `Arc<PoolPolicyShared>`，见 §2.4）的语义封装：只实现 `Deref<Target = T>`，**不实现 `DerefMut`**（外层类型层面避免通过 `&self` 直接 `&mut T`）。
契约明文声明：
1. `SharedPooled<T>` 跨线程共享的 `T` 必须满足 `T: Send + Sync`（由 `Arc` 语义自然要求）。
2. **不承诺 `T` 深层不可变**：若 `T` 内部含 `Mutex`、`RwLock`、`Atomic*` 或 `Cell`（在 `T: Sync` 前提下），多个持有 `SharedPooled` 的任务仍可通过这些内部可变性修改底层对象。**「共享借用期间禁止回池被他人复用覆写」由所有权保证（池不会拿到它），但「两个同时持有 `SharedPooled` 的业务闭包会不会互相看到对方的字段写入」由调用方对该 `T` 内部并发协议负责**。文档与 rustdoc 必须写明这句，禁止宣传为「共享即不可变」。若业务需要跨任务只读不可污染，应使用不可变快照（那是拷贝语义，不在零 payload copy 承诺内）或独立池件。

---

## 9. 零先验自动升降档插件契约（可插拔、与静态模式共用同一物理桶矩阵）

### 9.1 集成位置与统一物理结构（彻底消除两套坐标/字段断裂）

自动升降档**不是**另一套队列结构，而是复用 §3 同一个物理桶矩阵 `queues[t][c]`（`t ∈ 0..W`、`c ∈ 0..K`，同样的 `tag_len/tag_mask/tier_mask`、同一 `claim_locked`、同一 `pop_bucket_and_account_locked`）。构造器模式互斥（`ExecutorMode` 枚举，构造期二选一）：

- `ExecutorMode::StaticWeightTier`：提交时任务自带 `options.weight_tier` 作为入队层 `t`。
- `ExecutorMode::DynamicTierPlugin { cfg: AutoTierConfig }`：提交时 `SubmitOptions.weight_tier` **被忽略（或要求恒填 0，契约冻结填 0，非 0 返回 `InvalidTier` 保持入参显式干净——冻结：填 0，非 0 报 `InvalidTier`）**，入队层 `t` 由执行器锁内查表给出：**`t = s.auto.next_enqueue_tier[class_id]`**。类盆升档/降档只修改 `next_enqueue_tier[c]` 这一个整数。

由此带来的三个结构性收益（把 M5 指出的坐标失效问题从根上消除）：
1. **已在队任务坐标永不失效**：它们留在入队时的物理层桶 `queues[old_t][c]` 里不动，worker 的 `cur_basin = (t, c)` 永远指向真实有效的桶；升档只改变**后续新到任务**落进哪个层桶。无需版本表、无需重入队计数、无 tombstone。
2. **层桶与类 tag 桶二维自然共存**：动态模式下第 `t` 层内仍按 `class_id` 分桶——新升到高档的任务进入高层桶按高优先级被选中；低层旧桶里的任务**不会被无限遗忘**，因为：①`claim_locked` 的档内选择只在当前最高非空层内做，而 `M_aging` 公平兜底直接扫描所有非空桶（不分层！`global_min_seq_bucket_locked` 本来就是全矩阵扫最小 `enqueue_seq`），低层旧任务作为老 `enqueue_seq` 必然在 `≤ M` 次非自身 dispatch 内被兜底清走。这就是「不搬旧任务」与「低层不饿死」同时成立的几何保证。
3. **档内 `cur_c` 连续策略原样复用**：§3.3 的「先沿用当前 tag、否则选该层 `tag_len` 最大桶」在动态模式下一字不改地运行（同 tag 桶内严格 FIFO、零重排）。

### 9.2 参数冻结、触发点、时钟摊销、收敛证明

`AutoTierConfig` 字段与校验（构造期冻结，全部写入预注册文件）：

| 字段 | 冻结含义 | 约束 / 预注册候选默认 |
|---|---|---|
| `W_dyn`（动态模式总层数） | 复用外层 `W`；动态模式固定构造要求 `W == 4`（合法层 `0,1,2,3`，数字越大优先级越高） | 构造时若 `W != 4` 返回 `ConfigError` |
| `initial_tier` | 全部类初始入队层号（无先验区分） | **唯一冻结值 `1`**（第 1 层） |
| `max_tier` | 自动升档最高可达层 | `≤ W - 1`（即 `≤ 3`）；构造校验 `initial_tier <= max_tier` |
| 积压信号 | 只依据**该类在所有层中的当前排队任务总数** `class_queue_depth[c] = Σ_t tag_len[t][c]`（类维度精确计数，整数数组，零浮点） | 信号唯一冻结为「类总排队任务个数」，不用字节/工作量混合（理由见 #346 实测） |
| `rise_threshold` | 升档阈值：类总深度严格 `>` 触发候选 | 预注册候选 `64` |
| `fall_threshold` | 降档阈值：类总深度严格 `<` 触发候选 | 预注册候选 `16`；构造硬校验 **`fall_threshold < rise_threshold`**，否则 `ConfigError` |
| `hold_window` | 升档条件需连续满足的最短持续时间 | 预注册候选 `5ms`（`Duration`） |
| `settle_window` | 降档条件需连续满足的最短持续时间 | 预注册候选 `5ms` |
| `cooldown` | 一次档位变更后该类禁止再变档的最短驻留冷却期 | 预注册候选 `20ms`；构造校验 `cooldown >= max(hold_window, settle_window)`（保证静止带收敛论证中的计时器不会在冷却内错位——冷却内计时器清零，冷却结束后重新计时） |
| `M_aging` | 公平兜底 dispatch 机会间隔 | 直接复用执行器的 `fairness_dispatch_cap: Option<u64>`，动态插件模式构造时强制要求 `Some(M)`（`M` 必须 `Some`，`None` 在动态插件模式下拒绝构造 `ConfigError`——因为动态升降档明确需要低层残留兜底保证公平） |

`auto` 状态数组（全部在 `SchedState` 内、固定长度 `[T; K_MAX]` 纯数组，零堆分配）：
`next_enqueue_tier: [u8; 64]`（初值全 `initial_tier = 1`）、`above_since: [Option<Instant>; 64]`、`below_since: [Option<Instant>; 64]`、`last_change_at: [Option<Instant>; 64]`、`rise_count: [u64; 64]`、`fall_count: [u64; 64]`。

**评估触发点（确定性写死，既保证响应又不每任务读时钟）**：
- **升档即时触发点（只评该类，O(1)）**：每次 `submit` / `submit_batch` 在 `sched_mu` 内完成 push 后，对本批涉及的**每个不同 `class_id`** 调用一次 `eval_class_rise_only_locked(s, c, clock.now())`（只读一次时钟评估本类升档条件，复杂度 O(1)；不扫其它类）。这使积压一到阈值就能被新到的 push 立刻推进判断，测试可用假时钟精确驱动。
- **降档摊销触发点**：`claim_locked` 每成功 **32 次 pop**（用 `s.pops_since_tier_eval` 计数，达 32 清零并执行一次）**或** `claim_locked` 返回 `None`（全部桶空即将睡眠）前，调用一次 `eval_all_fall_and_hygiene_locked(s, clock.now())`（扫描 K≤64 类做降档与过期计时器清理）。若队列已空导致 pop 不到 32 次，「返回 `None` 前」这一触发点保证了队列排空后降档必定会被及时评估（绝不留「永远等不到 32 次 pop 导致挂低档」的死区——这是我们在设计时补掉的摊销陷阱）。
- **类深度维护**：`class_queue_depth[c]` 在 `push` 时 `+1`、在 `pop_bucket_and_account_locked` 及 close 摘除时按摘除数同步 `-k`，与 `tag_len` 同锁更新，永不用跨锁求和。

评估函数（假时钟注入，纯整数与 Duration 比较）：

```rust
fn eval_class_rise_only_locked(s: &mut SchedState, c: usize, now: Instant) {
    let cfg = s.auto.cfg; // Copy
    if in_cooldown(s, c, now, cfg.cooldown) { s.auto.above_since[c] = None; return; }
    if s.auto.next_enqueue_tier[c] < cfg.max_tier && s.class_queue_depth[c] > cfg.rise_threshold {
        let since = s.auto.above_since[c].get_or_insert(now);
        if now.duration_since(*since) >= cfg.hold_window {
            s.auto.next_enqueue_tier[c] += 1;
            commit_tier_change(s, c, now); // 写 last_change_at、清 above/below_since、rise_count += 1、refresh masks（无需动队列）
        }
    } else {
        s.auto.above_since[c] = None;
    }
}

fn eval_all_fall_and_hygiene_locked(s: &mut SchedState, now: Instant) {
    let cfg = s.auto.cfg;
    for c in 0..s.k {
        if in_cooldown(s, c, now, cfg.cooldown) {
            s.auto.above_since[c] = None;
            s.auto.below_since[c] = None;
            continue;
        }
        // 顺便清理已超过 hold_window 但当前不满足升档条件的 above 计时器（由 push 路径负责，这里兜底清）
        if s.class_queue_depth[c] <= cfg.rise_threshold { s.auto.above_since[c] = None; }
        if s.auto.next_enqueue_tier[c] > 0 && s.class_queue_depth[c] < cfg.fall_threshold {
            let since = s.auto.below_since[c].get_or_insert(now);
            if now.duration_since(*since) >= cfg.settle_window {
                s.auto.next_enqueue_tier[c] -= 1;
                commit_tier_change(s, c, now); // 同步内部 tag/tier 无关；类入队层变了只影响后续入队
            }
        } else {
            s.auto.below_since[c] = None;
        }
    }
}
```

**防抖动、收敛与公平证明**：
1. `commit_tier_change` 每次最多把 `next_enqueue_tier[c]` 增减 **1**（绝不连跳），写入 `last_change_at[c] = Some(now)` 并清空两个计时器，进入至少 `cooldown` 冷却期；冷却期内所有评估直接返回且清空计时器。因此单类在时间窗 `Δ` 内变档次数 **`≤ floor(Δ / cooldown) + 1`**。
2. 由于 `fall_threshold < rise_threshold`，若某类 `class_queue_depth[c]` 持续落在闭区间 `[fall_threshold, rise_threshold]` 内（深度恰等于边界时严格 `>` 与严格 `<` 也都不成立，已按严格不等式写死），则 `above_since` 与 `below_since` 全部被清为 `None` → **档位永久收敛不变**。只要深度在 `[fall_threshold, rise_threshold]` 内持续 `max(cooldown, hold_window, settle_window)` 时长后继续保持不越界，所有类盆永久静止，这就是形式化收敛判据。
3. **work-conserving 与无硬配额**：升降档只改后续入队层号，从不限制任何盆可分配的 worker 数量（所有 worker 拿同一把锁 O(1) claim 后立即放锁并发执行），不存在并发名额上限、不存在因配额空睡。`M_aging`（`Some(M)` 强制）按 §3.3 已证上界保证全队列最老任务被 claim 前非自身 dispatch `≤ M`，低层残留旧任务同样受此保护。
4. **自检门**：测试必须断言 `sum(rise_count) > 0` 且 `sum(fall_count) > 0`（缺一即测试 FAIL，0/0 不许采数）；另加 mutation「删除 cooldown 早退分支」在阈值振荡负载 D3 中切换次数超出 `floor(Δ/cooldown)+1` 上界使测试变红。
5. **信号适用边界**：队列深度信号在「各类均匀同步涨跌」时无区分力（#346 实测升降为 0 属正常收敛到同档，不强行制造升降）。契约写明 `DynamicTierPlugin` 只面向「类间流量节奏不均衡的脉冲洪泛」，重轻静态悬殊批应选 `StaticWeightTier`。

## 10. 零泄漏 / 零二次归还 / 零 UAF 终账闭环与对账方案

### 10.1 与已核实 `objpool.rs` 真实语义的精确对接（再次钉死四本账）

1. **`Pooled<'p, T>` vs `Owned<T>` vs `SharedPooled<T>`**：
   - `Pooled<'p, T>`（生命周期参数 `'p`）：只允许在**同一线程栈内**借用-使用-归还的闭包场景（闭包不跨 `'static`），不放进跨任务队列；若用户需要在队列任务里跨任务传递，必须使用 `Owned<T>`（已持有池 `Arc`，自带 `'static`）。
   - `Owned<T>`：唯一所有权句柄，`Drop` 调 `pool.drop_handle(...)`（unwind 中自动销毁+release 宇宙账；非 unwind 走 reset/weight/入池或 overflow 丢弃 release）；`detach(self) -> T` 显式释放宇宙账并把 `T` 拿出池生命，之后句柄 Drop 只释放 `Arc` 不再归还（`slot: Option<T>` 已置空，源码已核实）。
   - `SharedPooled<T>`：内部 `Arc<PooledHandleCore<T>>`（`PooledHandleCore` 内含 `Owned<T>` 与策略共享引用；多一个外层 Arc 控制块计数开销，元数据账里登记），引用计数归零（最后一个 `SharedPooled` 的 `Arc<PooledHandleCore<T>>` drop）时才触发 `PooledHandleCore::drop`（按策略决定走 `Owned<T>::drop → drop_handle` 或 `detach` 销毁）。**任何单个任务/借用者 drop 自己那份 `SharedPooled` 时，只要别处还有引用，就绝不会触碰池、绝不回池、绝不 reset 覆写**。这从机制上实现了「引用未归零前内存绝不回池被复用污染」，且完全由 RAII 自动完成，无手动计数、无 TTL 猜测。

2. **`ByteBudget` 字节账 vs `alive/max` 宇宙账 vs 物理 RSS（已读源码核实，必须严格区分）**：
   - 查源码 `ObjectPool` 借用 `acquire` 路径（`objpool.rs:1230` 附近）：对象从 idle 被借出时**会释放 `ByteBudget` 驻留认领**（idle 字节出库）或按借出路径结算；归还入池成功时才重新 `try_take` 认领 idle 字节。**因此：外部 `SharedPooled` 持有期间（对象不在 idle 池里），它不占 `ByteBudget` 的 held 字节数，但仍占用 `ObjectPool` 的宇宙 `alive/max` 配额，并真实占用物理内存 RSS！**
   - **设计硬结论（小内存机器必读）**：`ByteBudget` 是「池内 idle 驻留字节预算」，**不是**「全进程该池总驻留内存上限」。小内存受限机上，要防外部任务长期持有 `SharedPooled` 导致真实 RSS 超标，**必须**同时配置 `ObjectPool` 构造期的宇宙上界 `max`（限制池宇宙中总对象数）与任务在途并发上限（限制同时被外部持有的句柄总数），不能只靠 `ByteBudget`。这个边界写进产品 rustdoc 与本设计 §10，消除「预算管一切」的误解。
   - 归还计量顺序（与 `drop_handle` 对齐）：
     - 真正成功入池 idle 的那一刻，由 `drop_handle`/`return_to_shard` 内部完成 `ByteBudget` `try_take`（额度不够则池返回 overflow 丢弃并 release 宇宙账）；
     - 外部借用/持有着期间，不做 idle 字节认领，直到最后一个 `SharedPooled` drop 才真正进入 `drop_handle` 结算；
     - 因此 `ByteBudget` 的 `held` 只在真正入池瞬间变化，**绝不因外部借用提前入账、绝不因延迟回池重复入账**（`ByteBudget` 内部 `give_back`/`try_take` 配对由池自身保证，本执行器**绝不额外调用 `ByteBudget::try_take/give_back`**——预算完全由池自身管理，执行器不越俎代庖碰字节账，从架构上根除双重记账）。本条写成铁律：**执行器与句柄包装层禁止直接调用 `ByteBudget` 方法，一切字节计量走 `ObjectPool` 既有路径。**

3. **禁止跨盆随意 `detach` 与跨池混用**：`Owned<T>` 天然绑定其 `pool: Arc<ObjectPool<T>>`，归还时永远回到借出时的 `home` 片与原池（源码注释明确）。跨 tag/类盆的任务句柄传递**不调用 `detach`**（`detach` 只用于 `ClosePoolPolicy::DropOnReturn` 明确丢弃销毁的路径），因此对象不会脱离池宇宙、不会被归还到错误的类池（每类池是独立的 `ObjectPool<T>` 实例或按类构造的池域，`PooledHandle` 绑定固定池域标识，跨池域提交闭包若混池由类型系统/句柄所属池实例天然隔离）。若池内部跨片认领/扫片属 `ObjectPool` 自身分片策略（已有 #248/last-hit 规则），执行器不干预。

### 10.2 六路径回收终态表（每路径守恒等式）

记构造期池对象总数最终收敛值 `C_final`、池内 idle 数 `N_idle`、池外存活对象数 `N_out`（含外部 `SharedPooled` 持有的）、已销毁对象数 `N_destroyed`：

守恒等式（在任意静默收敛点严格成立）：
`C_total_created == N_idle + N_out + N_destroyed`
（`metrics().idle` 提供 `N_idle`；`metrics().borrowed` 提供池视角借出数，注意 `Owned` 跨线程延迟回池时 borrowed 记数与外部持有对应关系由池源码保证，测试同时用 `LeakGuard` 弱引用/探针析构计数独立验证 `N_destroyed`）。

| 路径 | 终态行为 | 守恒与回收断言 |
|---|---|---|
| **1. 任务正常完成 / 闭包 panic** | 闭包返回后捕获句柄在 worker 栈锁外 drop；若句柄是任务最后一个引用则立即触发 `drop_handle`（或 unwind 分支销毁）；若闭包把 `SharedPooled` 移入结果 `R` 返回，则 `R` 由 `WaitOutcome::Completed(R)` 交给调用方继续持有，未取走时随 slot 释放 drop | 句柄不提前回池（若作为结果移出则活到调用方手里）；`R` 若被 timeout 后丢弃也有确定 drop 点 |
| **2. 外部 timeout / `TaskHandle` 提前 drop（取消 receiver）** | 仅置 `timed_out`/`receiver_dropped` 标志；任务闭包与其捕获句柄继续运行直到闭包返回；结果 `R` 在 slot 释放时 drop | **超时绝不触发句柄归还或 drop**，运行中闭包对 `H` 的引用全程有效（零 UAF）；最终闭包完成时恰好一次结算 |
| **3. 未开始任务取消（close_cancel 或 request_cancel 后 pop 跳过）** | 闭包未执行，直接 drop Envelope 内闭包环境（**锁外 drop**）；捕获的 `PooledHandle`/`Owned`/`SharedPooled` 在其最后一个外部引用不存在时 drop 归还池 | 每个未执行任务产生一次 `CancelledBeforeStart`；其捕获句柄 drop 恰好一次 |
| **4. `close(Drain)` / `close(Cancel)` 与 worker 循环并发** | `Drain` 消费完所有已入队任务；`Cancel` 在锁内摘除可取消队列任务到临时 Vec，解锁后统一结算 drop；外部此时新提交全部 Err 退回原 `items`（调用方所有权） | 已摘除任务绝不再次被 worker pop（因为已从 `VecDeque` 移除且 `tag_len`/mask/pending 同步扣减）；调用方 Err 退回任务不会被 close 路径重复 drop |
| **5. worker panic unwind / `WorkerExitGuard`** | 用户闭包 panic 在内层 `catch_unwind` 截停，Envelope 残余（若有）在锁外 drop；非闭包路径线程退出时 guard 分两步无嵌套清理 `inflight[w]`、递减 `running_total`、结算 slot 为 `WorkerExit`（吸收态不覆盖已有终态） | 每个 claim 过的任务恰好落一个终态；`inflight` 无残留；剩余队列任务由存活 worker 或兜底逻辑消费完毕 |
| **6. 重复 close / 重复 drop / detach 后 drop / Executor 外壳提前 drop** | close 幂等首调生效；`Owned` 的 `slot: Option<T>` 在 drop/detach 时 take 走（源码已核实二次操作安全）；`Executor` 外壳 drop 触发 `close(Drain)`，worker 持 `Arc<SharedCore>` 继续安全运行直到自然退出（detach join handle） | 无二次 release、无二次入池、无悬垂指针（所有共享数据都是 `Arc` 持活，没有指向栈帧或已 drop 外壳的裸引用） |

### 10.3 CountingAllocator / LeakGuard 对账验收方案（含反例变异自证）

1. **测试夹具**：在 `tests/` 或独立 spike 中用自定义计数 `GlobalAlloc`（仅在该测试二进制中生效，单测试进程串行跑）统计指定窗口的 `alloc/realloc/dealloc` 次数与净字节差；另用 `LeakGuard`（每个测试分配 `N` 个带唯一 ID 与 `Drop` 原子计数器的探针对象放进池与外部句柄）独立计数**创建数 vs Drop 析构数**。
2. **静止窗口判据（Steady-Quiescent Window）**：
   - 预热（warmup）完成后先关闭所有后台无关活动、完成所有前一批测试任务并确认全部 worker 回到 `cv_sched` 睡眠（`pending_total == 0 && running_total == 0`）；
   - 记录窗口基线：`constructed_0`、`drop_count_0`、`net_alloc_bytes_0`、`budget_held_0`；
   - 在纯测试控制窗口内执行固定批次的任务（不调用任何业务分配闭包、闭包内只做预分配的 CPU 运算与句柄移动，避免闭包自己 malloc 干扰计数）；
   - 窗口结束再次等到 `pending_total == 0 && running_total == 0`，并主动唤醒外部最后持有的句柄全部 drop、触发一次显式收敛检查；
   - 断言：`drop_count_after - drop_count_before` 的差值与预期销毁数精确相等（若全部归还 idle 则为 0 增量）、`constructed_after - constructed_before` 在稳态复用窗口内 == 0（不扩容场景）、净分配字节落在声明的元数据上界内（若预分配充足应为 0）、`ByteBudget::held()`（若池挂预算）回到 `budget_held_0`（所有临时驻留认领均已结算，**无漏记无残留**）、`LeakGuard` 存活数 = 预期外部持有数。
3. **反例变异自证（证明对账测试不是永远绿的摆设）**：预注册三条故意破坏账本/所有权的测试夹具变异（仅测试开关编译 feature，不进产品默认）：
   - M-leak-1：把 close 摘除任务的临时 Vec 用 `mem::forget` 故意不释放 → `LeakGuard` 存活数对账**必须变红**（证明零泄漏断言具判别力）；
   - M-uaf-1：在测试替身类型里模拟「未等最后引用归零就提前归还池复用」的行为（仅测试替身） → 只读页/内容污染断言**必须变红**（证明「最后引用归零才回池」断言具判别力）；
   - M-double-1：在替身路径中 `detach` 后人为再触发一次归还（仅测试替身） → 宇宙配额二次释放使池计数断言 / 借用计数不变量**必须变红**（证明防二次归还断言具判别力）。

---

## 11. 确定性交错测试矩阵与 Mutation 清单

### 11.1 确定性交错实现手段

产品调度器临界区纯 std `Mutex`/`Condvar`（不使用 unsafe 原子自旋锁），因此正确性主要靠：
1. **依赖注入调度钩（`#[cfg(test)]` 测试专用 barrier hook，生产编译关闭）**：在关键线性化点之间插入测试 barrier（如「worker 刚完成 `claim_locked` 前、`pop` 后未释放锁前」、「close 拿到锁前」、「batch 阶段 A 检查完阶段 B 前」），用多线程 barrier 精确驱动交错，不靠 `sleep` 碰运气。
2. **假时钟注入**：契约要求调度器的时钟函数为 `Clock` 注入（生产 `SystemMonotonicClock` 包 `Instant::now`，测试 `ManualClock` 精确手动推进毫秒），使 `T` 时间片、`hold_window`/`settle_window`/`cooldown` 的升降档状态机测试 **100% 确定性、毫秒不差、零 sleep 等待**（单次测试 <10ms 真实耗时）。
3. **模型驱动状态机对账**：单线程模型（参考实现纯函数 Vec 队列）与并发执行器在相同操作序列（submit/close/cancel/timeout）下最终核对每个任务的 `TaskOutcome` 集合与计数器不变量。

### 11.2 必过交错场景清单（至少 16 组）

| ID | 场景（驱动方式） | 必须成立的断言 |
|---|---|---|
| IT-01 | 单 worker claim 了任务但尚未 release `sched_mu`，另一 worker 同时 claim 同批桶 | 两条任务 `task_id` 不同，`pending_total` 恰好减 2，无重复 pop |
| IT-02 | 批次 100 条提交中（hook 在阶段 A 后）并发 `close(Cancel)` | 二选一全序结果：要么整批 100 条全进队后按 close 规则处理，要么整批 Err(Closed) 原封退回调用方且 `pending_total` 未加 1；绝不出现「部分进队且调用方拿到 Err」 |
| IT-03 | 批次 100 条在元数据预算只剩 50 条额度时提交 | 返回 `MetadataBudgetExhausted`，`err.into_item().len() == 100` 全部句柄归调用方，队列与 `metadata_used` 零变化 |
| IT-04 | worker 在 `cv_sched` 上刚睡眠，生产者 push 1 任务并 notify | 有界时间内（测试超时上限 2s，纯上界防挂死）worker 醒来并执行该任务，零丢唤醒 |
| IT-05 | 4 producer 并发各提交 1 万任务 + 同时第 5 线程 `close(Drain)` | 所有 Ok 任务全部执行且各 1 次，所有 Err 任务 100% 退回 producer，`pending_total == 0`、队列全空、`workers_alive == 0` |
| IT-06 | `close(Cancel)` 与 worker 正在 claim 队列头任务同刻竞争 | 若 worker 先 claim：该任务进 running 不受 Cancel 摘除影响；若 close 先摘除：该任务落 `CancelledBeforeStart` 且 worker 不会再 pop 到它；二者绝不同时发生 |
| IT-07 | 外部对 `cancellable=false` 任务 `request_cancel` 同时 `wait_timeout(1ns)` 超时，闭包 sleep 5ms 后正常返回 | `request_cancel` 返回 false；`wait_timeout` 返回 `TimedOut`；闭包之后落 `TaskOutcome::Completed`（绝非 Cancelled），`completed_after_timeout` +1 |
| IT-08 | 可取消任务在 pop 前 `request_cancel` 成功，随后 worker pop 到 | 闭包从未被调用（探针执行计数 == 0），落 `CancelledBeforeStart`，捕获句柄恰好 drop 一次 |
| IT-09 | 可取消任务运行中 `request_cancel` 成功，闭包在检查点返回 `TaskExit::Cancelled` | 落 `CancelledCooperative`；闭包返回值 `TaskExit` 是终态唯一来源：返回 `TaskExit::Cancelled` 落 `CancelledCooperative`；返回 `TaskExit::Completed(v)` 落 `Completed`（即使此前收到过 cancel 标志但闭包选择继续做完正常返回，也如实落 `Completed`本测试分别测返回 `Cancelled` 与返回 `Completed` 两分支各自断言正确终态 |
| IT-10 | 闭包 panic（捕获一个 `Owned` 池对象，对象 Drop 正常） | 闭包探针后续任务仍被同一 worker 执行成功；该 panic 任务落 `Panicked`；池 `panic_dropped` 或正常回池按是否 unwind 到句柄析构精确核对（注：`catch_unwind` 在 `job` 调用点包住闭包，`Owned` 在闭包栈内 drop 发生在 unwinding 中 → 按 `objpool.rs` 既有语义走 `panic_dropped` 销毁 + release 宇宙账！此细节与源码完全吻合，测试专门断言 `borrowed` 配额无泄漏） |
| IT-11 | 测试钩强制 worker 在闭包执行外（已 claim 未跑 `job` 窗口）触发非恢复退出模拟（仅测试替身） | `WorkerExitGuard` 清理后 `inflight[w] == None`、`running_total` 减回、slot 落 `WorkerExit`，`executor_join` 正常完成 |
| IT-12 | `join_timeout(1ms)` 作用于 50ms 不可取消长任务 | 返回 `StillRunning` 且 `running_tasks >= 1`（绝不报 Terminated）；随后 `join(self)` 正常返回 `JoinReport`，全部任务终态齐 |
| IT-13 | 外部持有 3 份克隆的同一 `SharedPooled`（跨 3 个并发闭包/主线程，内部共享 `Arc<PooledHandleCore<T>>`），释放其中 2 份后检查池 `idle`/`borrowed` 与对象内容 | 这 2 份 drop 未触发 `PooledHandleCore::drop`，池 `idle` 计数未增加该对象，对象内存未被重置覆写；释放第 3 份（最后一个 `Arc`）时才触发一次 `PooledHandleCore::drop` 按策略回池或销毁 |
| IT-14 | `ClosePoolPolicy::DropOnReturn` 下任务 timeout 后外部延迟 200ms drop 最后一份 `SharedPooled`（executor 已 close+join） | 对象走 `detach` 直接销毁（不进池 idle），`idle` 计数不增加，`alive` 宇宙配额减少一次且无二次释放 |
| IT-15 | 动态插件假时钟确定性测试（`ManualClock` 注入 + 测试专用入口 `#[cfg(test)] fn debug_evaluate_tiers_now(&self)`：在 `sched_mu` 内立即对指定类或全部类跑一次升降档评估，**不经 32-pop 摊销**；每次条件判断遵循「先在低/高深度触发第 1 次评估记录 `since = now`，再推进假时钟，再触发第 2 次评估判 elapsed」）：① 造深度 `> rise_threshold`，`debug_evaluate_tiers_now()`（记 `above_since`）→ 推进假时钟 `hold_window` → `debug_evaluate_tiers_now()` → 断言升到层 2；② 推进假时钟 `cooldown/2`（保证仍在 cooldown 内）→ `debug_evaluate_tiers_now()` → 断言仍层 2；③ 消费任务至滞回带 `fall_threshold <= depth <= rise_threshold`，再推进假时钟超过剩余 cooldown（确保已过 `last_change + cooldown`）→ `debug_evaluate_tiers_now()` → 再推进 `settle_window` → `debug_evaluate_tiers_now()` → 断言仍层 2；④ 继续消费至 `depth < fall_threshold` → **先** `debug_evaluate_tiers_now()`（此刻初始化 `below_since = now`）→ **再**推进假时钟 `settle_window` → **再** `debug_evaluate_tiers_now()` → 断言降到层 1 | 各步 `next_enqueue_tier[c]` 精确等于 `2 / 2 / 2 / 1`；`rise_count[c] >= 1` 且 `fall_count[c] >= 1`；整个时间轴内该类总变档次数 `<= floor(Δ / cooldown) + 1` |
| IT-16 | `M_aging` 开启 + 低档位洪泛持续注入 + 高档每次跑 2ms 长任务 | 任意非空桶队首任务经历的非自身服务 dispatch 间隔严格 `≤ M + (队列里其他更老任务数上界项)`（精确按 §3.3 证明的 `≤ M` 针对全系统最老队首公式断言：跟踪每个时刻的全局最小 `enqueue_seq` 未服务者，其被服务前发生的 dispatch 次数 `≤ M`） |

> IT-16 断言形式精确化：定义「全局最老 Ready 任务 X」为**当前仍在队列中（尚未被 claim）的任务里 `enqueue_seq` 最小者**。测试维护一个只读观察记录：每当观测到某任务 X 成为全队列 `enqueue_seq` 最小者，记录从那一刻起到 X 被 `claim` 出队之间发生的**其它任务成功 dispatch 次数**。§3.3 的证明保证该次数 **严格 ≤ M**（普通 dispatch 每 M 次必触发一次扫桶头最小 seq 的 floor 兜底，只要 X 还在队列里，兜底必弹出 X 本身）。由于兜底与普通路径都只 pop 各桶队首，同桶 FIFO 永不破坏。测试断言所有观测窗口的非自身 dispatch 次数最大值 `≤ M`（M 取预注册值如 256）。

### 11.3 剥闸 / 变异必红清单（每条变异独立开关，证明测试具杀伤力）

| 变异 ID | 故意引入的错误（测试时临时改） | 必须杀红它的测试 |
|---|---|---|
| MUT-01 | 删 `note`/`refresh_masks` 中 `tag_len == 0` 清 `tag_mask` 位逻辑（位图残留假非空） | IT-01/IT-05：`claim` 断言 `queues[t][c]` 与 mask 一致性检查红 |
| MUT-02 | worker 循环把 `claim` 检查与 `cv_sched.wait` 之间人为 unlock 再 lock（重开丢唤醒窗口）并注入受控延迟 | IT-04：通知在窗口内发出 → 测试超时红 |
| MUT-03 | `submit_batch` 把容量/预算检查挪到 push 循环中途做（push 了前一半才发现超预算返回 Err） | IT-02/IT-03：Err 退回原 item 长度断言与队列零残留断言红 |
| MUT-04 | `SubmitBatchError` Drop 时顺手把 `items` drop 掉且 `into_item` 只给空 Vec | IT-03：取回长度 != 100 红 |
| MUT-05 | `wait_timeout` 到期时直接写 `slot` 终态为 `CancelledBeforeStart` | IT-07：最终 slot 真实终态 != `Completed` 红 |
| MUT-06 | 把 `cancellable == false` 的检查删掉（也允许置 cancel 跳过标志） | IT-07：`request_cancel` 返回 true / 任务被跳过 → 红 |
| MUT-07 | `StickyFIFO` 下也强制每次按最高档重选（违背当前盆排空才换） | §5 预注册的粘性顺序断言（连续盆内 pop 长度统计）红 |
| MUT-08 | `BoundedStickyImmersion` 删掉 `consumed_in_sticky >= q_limit` 重选条件 | IT/动态 D1：低优持续洪泛下高档 ready-to-start 上界断言红 |
| MUT-09 | 自动升降档删掉 `cooldown` 判定 | IT-15 假时钟测试「cooldown 内不变档」断言红 + 振荡计数红 |
| MUT-10 | 自动升降档删掉 `fall_threshold < rise_threshold` 校验并令二者相等 | 构造配置校验测试 + IT-15 滞回带稳定不抖动断言红 |
| MUT-11 | 自动升降档把 `rise_count`/`fall_count` 硬编码或测试只跑纯静态负载（计数 0） | 自检门 `assert!(rise_sum > 0 && fall_sum > 0)` 红 |
| MUT-12 | 把 `SharedPooled` 内部从 `Arc<PooledHandleCore>` 换成直接 `Arc<Owned<T>>` 别名（绕过 `PooledHandleCore::drop` 策略与共享包装计数） | IT-14（DropOnReturn 未生效对象进了 idle）与 IT-13 断言红 |
| MUT-13 | `DropOnReturn` 包装层在 `detach()` 之后再手动调一次 `pool.release`（二次释放宇宙配额） | IT-14 宇宙 `alive`/`max` 配额计数断言红 |
| MUT-14 | `SliceHandle` 去掉 `checked_add` 溢出检查直接 `start + len` | `SliceError` 溢出单元测试（`u64::MAX` 输入）红 |
| MUT-15 | `WorkerExitGuard` 把已写好的 `Panicked` 终态强制覆盖成 `WorkerExit`（删 `is_terminal` 判断） | IT-10 终态断言（期望 `Panicked` 实得 `WorkerExit`）红 |
| MUT-17 | 在 worker 正常退出分支手动加一行 `workers_alive -= 1`（与 `WorkerExitGuard::drop` 形成双扣） | IT-05（`workers_alive` 下溢或 `crash_count != 0` / join 计数不等）红 |
| MUT-18 | `close(Cancel)` 摘除后在锁内先扣 `pending_total`、不增加 `settling_cancelled`（且锁外落终态前不阻塞退出谓词） | IT-06 并发 close(Cancel) 竞态测试：`executor_join` 返回瞬间断言所有摘除任务均已 `CancelledBeforeStart` → 红 |
| MUT-19 | worker 清理 `inflight[w]` 时在持有 `sched_mu` 下直接赋 `None` 触发末个 Arc 析构（测试用可探针检测析构时线程是否持调度锁的 `R` 或自定义 Drop 类型） | 锁内禁 Drop 检测测试（`R` 的 Drop 检查 `lock_is_free` 探针标志为 false 即 panic）红 |
| MUT-16 | 执行器层在任务提交时额外调用一次 `ByteBudget::try_take`（重复预算入账） | §10.3 `budget_held` 窗口对账断言红（held 翻倍回不去基线） |

---

## 12. 风险自检清单与预注册验证计划（Gate 1–Gate 4 门槛）

### 12.1 风险自检清单（Gate 0 交付复核勾选项）

- [x] 粘滞与二维优先级冲突已拆成 `StickyFIFO` 与 `BoundedStickyImmersion` 显式类型 + 动态到达 D1 预注册负载；
- [x] 选盆并发协议采用单 `sched_mu` 基线，mask 派生单写点、零锁嵌套、零忙等空转、丢唤醒证明闭合；
- [x] `ClassId` 私有字段稠密槽位 + 注册表 `registry_tag` 防跨域串号 + K≤64 / W≤8 硬上限，构造期稠密预分配桶矩阵；
- [x] 单任务与批次拒绝全部退回原所有权（统一 `into_item()`），批次「纯标量检查 + B0 可失败 `try_reserve_exact` 预留 + B1 零 unwind 推送 + 解锁发布」唯一线性化点；
- [x] `TaskOutcome`（真实执行）与 `WaitOutcome`（观察侧）分账，超时不篡改终态、取消令牌不伪造停止、不可取消任务声明闭环；
- [x] `executor_join`（worker+accepted 任务终态）与 `pool_quiescence`/`pool_destroyed`（外部 `Weak<ObjectPool>` 与 borrowed 计数）分离，`join_timeout` 绝不谎报；
- [x] 术语统一「零 payload copy」，四本账（payload bytes / payload 分配 / 元数据分配预算 / 句柄 refcount）分开验收 + 只读页硬件级证明；
- [x] 元数据预算覆盖 Envelope/闭包 Box/Arc 控制块/VecDeque 桶容量，接收前检查、超额拒绝退回所有权、空桶预分配基座从预算预扣；
- [x] panic 可恢复（闭包 panic 由 `catch_unwind` 兜底）与不可恢复（Drop 二次 panic abort）边界写清，`inflight` 每 worker 至多 1 项 + `WorkerExitGuard` 两段无嵌套结算、终态吸收态防覆盖；
- [x] `SliceHandle` u64 checked range + 空切片规则唯一；`SharedPooled<T>` 外层不可变但明示非深层不可变；
- [x] 公平性指标升级为全局最老 Ready `enqueue_seq` 被服务前非自身 dispatch 间隔上界 `≤ M`、最老年龄分布、p99/max ready-to-start，区分机会界与墙钟界，sticky 与 aging 组合测试；
- [x] 小内存安全补充契约：执行器不直接碰 `ByteBudget`；外部 `SharedPooled` 持有着不占 idle `ByteBudget` 但占宇宙 `max` 与真实 RSS，小内存机必须配合宇宙上界 `max` 与在途句柄数控制。

### 12.2 预注册验证计划（Gate 2 冻结 → Gate 3 正确性/守门 → Gate 4 配对性能）

所有配对采样统一纪律：工具链 `cargo +1.96.0`、独占物理机无并发基准负载（后台其它任务须确认静止）、worker 数同时报 `available_parallelism()` 实测值与 `W ∈ {4, N_cpu}` 档；配对采用 **4 臂/2 臂平衡拉丁方或全排列（每臂出现位置次数完全相等）**，每组 ≥24 个独立进程样本（进程级隔离消除内存碎片与线程状态残留），统计量为每对/每组比值的中位数与 bootstrap 95% CI（重采样 10,000 次固定 seed 预注册）。正确性测试不计墙钟阈值判据（除防挂死超时上界），性能结论只认预注册指标。

| Gate | 场景与对照臂 | 主指标（预注册） | 通过判据 / 止损规则 |
|---|---|---|---|
| **G3-正确性** | §11.2 全部 IT-01..16 + §11.3 MUT-01..19 变异测试 | 测试通过率、变异杀死率 | 16/16 测试通过且 **19/19 变异全部杀死（0 survived）**，任一未杀死 → 先补测试不准进 Gate 4 |
| **G3-泄漏与零 payload copy** | 正常批、取消风暴（10% 取消）、close_cancel 竞态、close_drain、panic 风暴（每 50 个闭包 1 个 panic）、外部长持有句柄延迟回池（覆盖 `DropOnReturn` 与 `RetainIdle` 两策略） | `LeakGuard` 存活对账、只读页 payload 写入违例（期望 0）、`metadata_used ≤ metadata_budget` 恒成立、`ByteBudget::held` 归位基线 | 全部守恒等式成立、0 违例、0 超预算；反例变异 M-leak/uaf/double 三件套均变红。任一失败 = FAIL |
| **V-STATIC 静态重轻主场**（验证二维合体真实增益） | 纯阻塞批 H1 常规重轻、H2 巨石碎沙、H3 悬殊巨石（沿用 `verify/2026-12-24-async-basin-poc` 已冻结负载种子）；臂：`FIFO` vs `QB-WaterBucket`（细权重桶） vs `2D-BoundedSticky` vs `2D-StickyFIFO` | makespan gm(CI)、各档完成时间、切盆次数 | 二维合体必须在 H1 不显著慢于 FIFO（CI 下界 ≥ 0.95），并在 H1 或 H3 至少一项显著快于 FIFO（CI 上界 < 1）；若两档模式全灭 → 静态调度产品化建议降级为不落地（止损） |
| **V-DYN 动态到达与粘滞冲突** | D1（前 10ms 低 tier 0.5ms 任务以 20k/s 洪泛，第 10ms 注入 64 个高档任务：32×5ms + 32×0.1ms，低 tier 洪泛持续到结束）；臂：`StickyFIFO(None)` / `StickyFIFO(M=256)` / `BoundedStickyImmersion(Q=8,T=2ms,M=256)` / `BoundedStickyImmersion(Q=32,T=2ms,M=256)` / `FIFO` | 高档 ready-to-start 中位与 p95、最老 Ready 年龄 max、切盆次数、整体 makespan、纯粘滞局部性指标（平均连续同盆 pop 长度） | ① 开 `M` 臂零「最老未服务者非自身 dispatch 间隔 > M」违规；② `BoundedStickyImmersion` 高档 p95 ready-to-start 至少优于 `StickyFIFO(None)`（CI 上界 < 1）；③ 若 `BoundedStickyImmersion` 也全输给 `StickyFIFO` 或 makespan 恶化 >10% → 只保留 `StickyFIFO` 形态或收缩推荐面，如实报告 |
| **V-AUTOTIER 自动升降档边界** | 脉冲负载（平时低深度、突发洪峰至 A 类 `> rise_threshold` 后回落平静）+ 临界阈值振荡负载（深度在 `rise_threshold` 上下高频抖动）+ 纯均匀 H1（预期零升降的负面对照如实报告）；臂：FIFO / `StickyFIFO` 原版 / `DynamicTierPlugin`（带 M 兜底） | 自检 `rise>0 && fall>0`、冷却窗内切换次数（振荡负载）≤ `Δ/cooldown + 1`、未升档盆 p95/max ready-to-start、各盆完成时间、makespan | 自检不过门直接 FAIL 不采数；振荡负载切换频率超上界 = FAIL；脉冲负载中 `DynamicTierPlugin` 对未升档盆的 p95 伤害若使整体或尾部不可接受（预注册线：整体 makespan 不得比 FIFO 慢 >5% CI 下界且未升档盆 p95 不得比 `StickyFIFO` 慢 >20% CI 下界），**则动态升降档插件否决落地，仅保留静态 weight_tier** |
| **V-OWNER 句柄流转与池对接** | 真实 `ObjectPool`（`Owned`/`SharedPooled`）作为闭包捕获 `H` 在类盆与二维调度器内流转（本类池绑定本 `class_id`）；对照：句柄流转 vs 裸闭包开销基线 | `payload_pool_constructed` 稳态增量（期望 0）、只读页证明 `payload_bytes_copied=0`、拒绝与 close 后延迟回池下的 `alive`/`idle`/`ByteBudget::held` 守恒 | 全部对账等式通过；若句柄流转引入超预算分配导致稳态 `constructed > 0`（排除宇宙容量不足因素）→ 定位分配源修复后再测，不靠放宽断言过关 |
| **V-LOCK 锁扩展演进门（仅 V1 单锁实测不足时触发）** | 对比 V1 单 `sched_mu` claim 吞吐（空任务闭环或 1µs 微闭包高并发推/弹速率 ops/s）与目标需求阈值 | 单 `sched_mu` 临界区 ops/s、worker 扩展比（W=1 vs W=N） | **契约默认冻结单锁基线**，不在本期为提速擅自拆多锁；只有当业务真实负载（非纯空转微基准）中 claim 锁成为主瓶颈且二维模式相比基线吞吐比 CI 上界 < 0.90 时才立项评估分段锁 V2，且 V2 必须重新做同等丢唤醒/半批证明 |

---

## 附：Gate 0 交付物索引

- 本文件（`contract-matrix.md`）同时全文同步至 GitHub issue #346 v1.1（正文放冻结摘要与替换后的接口/状态机/锁协议，完整本文件附于连续评论或正文，确保 GitHub 单平台可读全量）。
- 本地对应关系：`reports/2026-12-24-async-five-layer-unified-design.md` 同步更新为 v1.1，保留 v1.0 备份于 `reports/2026-12-24-async-five-layer-unified-design.v1.0.bak.md`。
