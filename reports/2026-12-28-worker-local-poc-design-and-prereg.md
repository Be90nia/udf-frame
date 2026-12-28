# 独立 Worker-Local 观测 PoC —— 前置设计状态图与冻结预注册（编码前备案）

> **依据**：设计方在 #363 对 W1–W4 的开工冻结裁决（评论 `8147094330`）。
> **铁律边界**：这是**独立 PoC**，代码放在独立分支 `poc/worker-local-obs` 与 `verify/` 独立 Cargo 工程里，**不合入 `main`、不重开 PR #365、不启动 Gate 3、不改默认静态调度语义**。本文件先于一切产品改动落盘并发布。

## 1. 计数槽布局（每 worker 独占缓存行，executor 持有）

执行器在 `build()` 时一次性预分配 `N_workers` 个定长缓存行对齐槽（数组顺序与 worker ID `w` 固定一一对应）：

```rust
#[repr(C, align(64))]
pub(crate) struct WorkerObsSlot {
    // 热路径（仅 owner worker 在已持有 sched_mu 时写）：
    pub epoch: u64,           // 该槽当前计数所属的全局窗口 epoch
    pub pops: u64,            // 本 epoch 内成功 pop 数
    pub claim_empty: u64,     // 本 epoch 内「全局 Ready 桶为空」次数
    // 冷/异常路径（仅退出/异常保护在锁内写）：
    pub abnormal_exit: u8,    // 0=正常/运行中；1=panic 或非 drain 异常退出（该槽覆盖过的当前窗口标 Stale）
    pub incarnation: u64,     // 当前 worker 生命代数（本实现 build 固定绑定 =1，保留字段防复用覆盖）
    pub last_close_ns: u64,   // 该 worker 最近一次参与聚合闭窗的 epoch（诊断用，热路径不碰）
} // sizeof == 64，每 worker 恰好一条缓存行，零跨 worker 伪共享
```

**写入纪律（严格 W1）**：
- 每次写入都在**原本就已经持有 `sched_mu`** 的线性化点内完成；
- **零**新增锁获取、**零** `Atomic*`、**零**堆分配、**零**写其它 worker 的槽；
- 热路径单次 pop 只碰 `self_slot.epoch / pops` 三个本机独占字段；`claim_empty` 检查只碰 `claim_empty` 字段。

## 2. 全局窗口与惰性 epoch 切换（W2）

`SharedCore`（或 feature 门控的 `ObsCore`）在 `sched_mu` 下维护窗口元数据（只有闭窗检查点才会写）：

- `epoch: u64`（初始 1）、`epoch_start: Instant`、`epoch_due_at: Instant`（= start + window_ns）；
- 窗口历史环形缓冲：`VecDeque<EpochSample>`（容量 64，覆盖 3.2 秒，关窗一次性压入；正常验收读排空快照或预留定长缓冲避免热分配——关窗 50ms 一次分配一个固定小 struct 远在锁外/低频发，但为彻底避免锁内 malloc，预分配环形缓冲原地覆写）。

### 2.1 自然闭窗检查点（绝不定时唤醒 worker）

检查点只设在**原本就在锁内、且低成本能取到 `now`** 的位置：
1. `claim_locked` 中**原本就要调 `core.clock.now()` 的现有读取点**（重选/换盆/`t_limit` 摊销到达时）——复用那个 `now` 零新增读钟；
2. 在 worker 循环（`worker_main`）锁内执行完 `claim_locked` 后维护一个**本 worker 局部计数器 `local.wlops_since_obs_check`**（普通栈变量非共享）：每满 **64 次 claim 调用**（无论成功或空）调用一次 `core.clock.now()` 做窗口到期检查；
   - 栈变量自增不碰共享内存；每 64 次 claim 摊销一次 `Instant::now()` 成本约 0.2 ns/claim；
   - 当 `now >= s_obs.epoch_due_at` 时，在**当前持锁区间内**触发全局闭窗（见 §2.2），随后本次事件归入新 epoch；
   - 若没有事件到达（全部 worker 睡眠在 `cv_sched.wait`、外部无 submit），窗口**保持打开延迟闭合**——按 W2.5 规定，下一个自然检查点触发闭窗时用**真实 elapsed** 判定：若 elapsed ≥ 2× `window_ns` 则标 `Coalesced`（中性样本），绝不定时唤醒、绝不回填标称时长。

### 2.2 闭窗原子步骤（单次 `sched_mu` 临界区内完成）

在检查点发现 `now >= epoch_due_at` 时，执行固定顺序：

1. 先让「触发本次闭窗检查的那个事件」按**线性化顺序归属**：若该事件是 pop 成功/claim 检查，**先**在旧 epoch 完成本次计数（或检查点后立即闭窗——规定统一规则为：**检查点在 claim 事件之前执行**，到期即先闭旧窗再开新窗并把随后发生的事件记入新窗，保证事件恰好属于一窗）。
2. **一次有界 `O(N_workers)` 只读聚合**（W2.3 明许，仅此一次扫描所有槽）：
   - 对每个 worker `i`：若 `slots[i].epoch == old_epoch` 则把 `slots[i].pops / claim_empty` 累加进 `agg_pops / agg_empty`；若 `slots[i].epoch != old_epoch` 说明该 worker 本 epoch **零事件**（懒惰未触碰），贡献 `0`，**不要清零别人的槽**；
   - 若 `slots[i].abnormal_exit != 0` 且 `slots[i].epoch == old_epoch`，本窗标记 `Stale`；
   - 读取全局 `s.pending_total` 作为期末队列深度 `backlog_end`，配合开窗时记录的 `backlog_start`；
   - 记录本次 O(N) 扫描自身的耗时（`clock.now()` 前后差，单独存 `scan_ns` 字段，只入观测记录不参与分类）。
3. 将汇总结果写入预分配环形槽 `ring[old_epoch % CAP]`（原地写固定字段，**零分配**），`old_epoch += 1`，更新 `epoch_start = now`、`epoch_due_at = now + window_ns`。
4. 之后当前事件自然落入新 `epoch`（worker 写自己槽时发现 `slot.epoch != s_obs.epoch` 则先把自己的 `pops/claim_empty` 归零并设 `slot.epoch = s_obs.epoch`——**懒惰 rollover，从不遍历清零所有槽**）。

## 3. `claim_empty` 精确判定（W4.2）

`claim_locked` 里只有两处能判「全局 Ready 桶为空」：
- 步骤 2 执行 `highest_nonempty_tier_locked(s)` 返回 `None`（`core.rs:971`），以及步骤 0/0.5 的 floor 分支前——统一采用**在调用 `claim_locked` 前于 `worker_main` 锁内检查 `s.tier_mask == 0`**：
  - 因为 `tier_mask` 在所有 pop/push/移除路径上与 `pending_total` 同步维护，在持锁点 `s.tier_mask == 0` 严格等价于「全局 Ready 桶为空」；
  - **绝不**用 `claim_locked() == None` 代替（关闭期或非典型分支语义不同）；
  - 顺序：`lock(sched_mu)` → 检查到期（闭旧开新）→ 若 `s.tier_mask == 0` 记 `claim_empty += 1` 并走原有空分支 → 否则 `claim_locked` 成功 pop 记 `pops += 1`。
  - 注意：`claim_locked` 内部 `chosen?` 返回 `None` 的概率在 `tier_mask != 0` 下结构不出现（`rotated_best_bucket_locked` 扫非空位图），测试中用不变量断言 `pops + claim_empty == 总 claim 尝试` 覆盖。

## 4. 窗口样本分类与退出/异常状态转换图（W2/W3）

### 4.1 分类判定（固定组成 PoC，无 arrivals / 无 `CompositionChanged`）

对闭合后的全局 epoch 样本：

```text
样本落盘:
 ├─ 若关闭已开始且覆盖了关闭收尾段          → CloseFlush（排除出正式分母，单列计数）
 ├─ 若任一本窗活跃槽 abnormal_exit != 0     → Stale（排除出正式分母，单列计数）
 ├─ 若真实 elapsed >= 2 * window_ns         → Coalesced（排除出正式分母，单列计数）
 ├─ 若 agg_pops < min_pops                  → 再看 claim_empty 证据：
 │     ├─ agg_claim_empty > 0 或 backlog_end == 0 → SupplyLimited（证据①：worker 实际观察到空桶；证据②：期末队列已排空）
 │     └─ 否则                                    → Insufficient（队列有积压但窗口内完成 pop 过少，未达分类最小样本量）
 └─ 否则（agg_pops >= min_pops 且无上述豁免）     → BacklogSaturated（高积压可分类有效窗）
```

说明：`Insufficient` 在这里只表示「pop 少但 worker 也没看到全局空桶、期末队列仍非空」（例如 worker 正在执行超长阻塞任务而还没再次 claim）——是诚实的「无法从 pop 判断供给」，绝不冒充 `SupplyLimited` 充准确率。

### 4.2 worker 生命周期状态机（incarnation 与退出）

```mermaid
stateDiagram-v2
    [*] --> Registered : build() 预分配槽 w (epoch=0, pops=0, empty=0, abnormal=0, inc=1)
    Registered --> Running : worker_main 启动进入持锁循环
    Running --> Running : 持锁内写本槽 (epoch 懒惰匹配 / pops / claim_empty)
    Running --> ClosingDrain : close_drain / close_cancel 进入 Closing
    ClosingDrain --> ClosedNormal : WorkerExitGuard 正常 Drop / 循环退出\n锁内 abnormal 保持 0，后续窗口标记 CloseFlush
    Running --> AbnormalPanic : 用户任务 panic unwind / 非恢复 panic\nWorkerExitGuard 锁内 abnormal_exit=1（本槽已计数据保留不清零）
    AbnormalPanic --> ClosedNormal : 当前覆盖 epoch 标 Stale\n后续窗口持续 abnormal_exit=1 → 标 Stale，不入分母
    ClosedNormal --> [*] : Executor join 完成（槽仍由 Executor 持有至最后 Drop，不随栈帧销毁）
```

**W3.3 说明**：当前产品 worker 在 `build()` 创建后永不重建（源码核实 `tiered_basin.rs:1532` 固定 `0..N_workers`），因此每个槽 `w` 严格绑定唯一一个线程 incarnation（恒为 1）；字段 `incarnation` 保留并在状态转换图中显式建模，保证即使未来引入 worker 重建也不会覆盖旧 incarnation 未归档数据（若 incarnation 改变，旧 incarnation 计数须在闭窗时先归档后清零）。

## 5. 双二进制分离（W4.5，严禁带钩测性能）

1. **正式性能二进制（测 G2-A）**：
   - 编译自独立分支 `poc/worker-local-obs` 的**无测试钩子、无 `#[cfg(test)]` 时间戳采集、无 ground-truth 日志回调**的正常构建；
   - 负载与 G2-A 原 4 个饱和格（`sat_w16_q4 / sat_w4_q4 / sat_w16_q32 / sat_w4_q32`）及脉冲 2 格（`pulse_w16_q4 / pulse_w4_q4`）完全一致；
   - 每 worker 直接以栈局部累加自己的吞吐计数（arm-independent，两臂相同逻辑），外部只测整个稳态段的 makespan 墙钟；
   - 配对：8 臂拉丁方轮转（OFF=基线执行器不启用 feature 运行时开关；ON=启用 worker-local 观测），20 区组，LCG 负载探针 ±15% 自动剔除脏区组，`cargo`/`rustc` 重叠对硬剔除，2000 次区组 bootstrap 95% CI；
   - **硬门（逐字继承）**：4 个饱和格 `tp_on/tp_off` 比值点估计 ≥ 1/1.01（回退 ≤1%）且 95% CI 下界 ≥ 1/1.02（上界回退 ≤2%）；脉冲格作参考报告。任一饱和格失败 → PoC 判负止步。
2. **正确性对账二进制（与性能二进制完全分离）**：
   - 在独立 `#[cfg(test)]` / 测试专用工程（或 feature `wlocal-obs-test-hooks`）中通过确定性测试时钟或测试钩子逐窗口记录 ground-truth：从任务实际 `claim`/`pop` 和 `claim_empty` 的线性化事件直接推导期望窗口计数；
   - 与 `q` 观测环形缓冲里的窗口样本对账：**非豁免窗口（非 Stale / 非 Coalesced / 非 CloseFlush）计数 100% 精确一致**，零百分比模糊容忍；
   - 逐类报告 `Stale / Coalesced / CloseFlush` 窗口数与排除原因，禁止静默丢弃；
   - 分类门沿用原口径：持续饱和段 `BacklogSaturated` 占比 >90%、脉冲 `SupplyLimited` 召回 >90% 且误标 `SupplyLimited` 率 <5%；
   - 额外验收覆盖：长任务（300ms）跨多窗不重复计数、正常 `close_drain`/`close_cancel` 全部窗口正确归 `CloseFlush`、worker panic 窗口标 `Stale` 且此前已提交计数在总计账里不丢不重、多 worker 并发混跑下逐窗口总 pop 守恒。

## 6. O(N_workers) 聚合成本专项报告（额外开工约束）

在最小、典型、最大受支持 worker 数 **W ∈ {2, 8, 32, 64}** 下测量（正式无钩二进制内嵌诊断开关只记录总闭窗次数与总扫描 ns——每次 50ms 才写一次的冷计数，验证对热路径影响可忽略或单独对比）：
- 窗口平均扫描耗时 `scan_ns / windows` 分布；
- 窗口闭窗附加锁持有时间与 `N_workers` 的线性曲线；
- 对应 `N_workers` 下的吞吐影响实测。

## 7. 预注册冻结数值表（编码前写死）

| 参数 | 冻结值 |
|---|---|
| 标称窗口 `window_ns` | **50,000,000 ns（50 ms）** |
| 最小有效 pop 样本 `min_pops` | **64**（单窗 `agg_pops < 64` 进入 `Insufficient`/`SupplyLimited` 判别） |
| `Coalesced` 阈值 | 真实窗口 `elapsed >= 2 × window_ns`（100 ms） |
| `ring` 容量 | **64** 窗（预分配固定环形，原地覆写，零堆分配） |
| 每 worker 局部检查摊销 | 每 **64** 次持锁 claim 循环一次 `clock.now()` |
| G2-A 饱和主判据 4 格 | `sat_w16_q4`（W=16, q=4）、`sat_w4_q4`（W=4, q=4）、`sat_w16_q32`（W=16, q=32）、`sat_w4_q32`（W=4, q=32）——类数 4，类占比均匀，单任务确定性 CPU 循环与 Gate 2 V4/V5 完全同负载 |
| G2-A 饱和格任务量 | **6,000,000** 任务/区组（防窗口过短方差），20 平衡区组 |
| 脉冲参考 2 格 | `pulse_w16_q4`、`pulse_w4_q4`（节奏同 V4/V5，20 区组，作分类与延迟参考报告） |
| 配对与判据 | OFF/ON 同负载拉丁方轮转；环境探针 ±15% 剔除脏区组；重叠 cargo/rustc 对硬剔除；2000 次区组 bootstrap 95% CI；**4 个饱和格全部满足** `tp_on/tp_off` 点估计 ≥ 1/1.01 且 CI 下界 ≥ 1/1.02 才算 G2-A PASS |
| O(N) 扫描曲线 | 在 `W ∈ {2, 8, 32, 64}`（q=32）下测吞吐比与闭窗 `scan_ns` 均值/最大值 |

> 本文件落盘时间先于 PoC 代码实现；sha256 在发 issue 时一并公布。
