# 对 #363《Unified Locality-Priority Adaptive Scheduler 最终设计》的 Gate 0 复审意见

> 审查范围：对照当前 `origin/main`（`a7deefc`）真实代码逐条核验。
> 总体结论：**方向合理，硬护栏设计明显吸取了 #362 的正确教训**（静态先验起步、相邻档对称探测、样本资格准入 app_limited、禁止改写 priority、默认 opt-in、Gate 1 静态 → Gate 2 shadow → Gate 3 控制器分阶段推进、Lotspeed 画像隔离，且 `ClassId { slot, registry_tag }` 等类型引用与源码一致）。
> 但**不建议按当前文字直接冻结进入实现**——有 **6 处硬矛盾或与 `main` 事实冲突**会在编码时引发歧义或错误实现，另有 5 处口径/预算问题需在 Gate 0 文本中澄清。修订以下内容后再冻结 Gate 0 即可，整体骨架不用推倒。

---

## 一、必须先改的 6 处硬矛盾 / 与 `main` 事实冲突

### 1. 「高优中途到达是否立即打断低优粘滞」§2.2.3 与 §2.3 自相矛盾，且与 `main` 不一致

- **代码事实**（`skeleton-infra/src/tiered_basin/core.rs:942, 960-968`）：
  ```rust
  let mut reselect = local.cur_basin.is_none() || local.consumed_in_sticky >= mode.q_limit;
  // 仅 t_limit 到期才额外置 reselect
  if !reselect {
      if let Some((t, c)) = prev_coord {
          if t < s.w && c < s.k && s.tag_len[t][c] > 0 {
              chosen = Some((t, c));   // 直接领当前盆，不重查最高非空 tier！
          }
      }
  }
  ```
  在 `main` 上，只要没触发 q/t 边界，worker 会**继续从原粘滞盆领任务（即使更高 weight_tier 刚来了新任务）**，直到 `q_limit` 或摊销 `t_limit` 到期才换到高层。
- **设计内冲突**：
  - §2.2 第 3 条：「sticky class 仍非空且未触发 q/t 边界，继续从该 class FIFO 领取」——与 `main` 一致；
  - §2.3：「若更高 priority tier 在批次中途出现，必须在下一次 claim 检查点重新仲裁」以及 §8 第 3 条测试（「下一 claim 检查点必须重新仲裁」）——**与 §2.2.3 和 `main` 都相反**。
- **为什么必须拍死**：若实现者按 §2.3 / §8.3 去改 `claim_locked`，就是在改**静态默认/静态类盆的高优响应语义**，直接冲撞 §0.7「不改默认 FIFO / 现有语义」和 Gate 1「静态组合先独立成立、不得依赖动态控制」。
- **建议修改**：二选一并全篇统一：
  - **推荐 (a)**：明确「批次边界即 q/t 边界；`main` 静态粘滞内不重查更高 tier」，删除或改写 §2.3 与 §8.3 的强制即时重查表述（高优响应上界本来就有 §0.4 的 `fairness_cap` 和 `t_limit` 兜底）；
  - **备选 (b)**：若坚持下一 claim 重查高优，必须声明这是独立 opt-in 的静态新选项（默认关），并指定实现用 `s.tier_mask & ((1u64 << t) - 1) != 0` 的 O(1) 位图判断，单独测它带来的锁内开销。

### 2. §2.2「普通 dispatch 唯一规则」漏了已合入的 `Min-Active` Floor；「取消/tombstone 不计 cap」与代码冲突

- **漏掉 Floor**：`core.rs:918-939` 已经有合入的 opt-in `Min-Active Floor`，位于**公平 cap 之后、粘滞重选之前**，且按设计明文「优先于粘滞 `q_limit` 与重量层高低」。§2.2 只写「公平 cap → 最高 tier 粘滞」两步，漏了这一步；实现者按 §2.2 重写会把已有测试弄红。
- **取消/tombstone 记账事实**（`core.rs:551-588`、`901-915`、`run_claimed_outside_lock`）：
  - `pop_bucket_and_account_locked` **从不检查 cancel token**，直接 `pop_front`、扣 `tag_len`/`pending_total`、加 `running_total`、写 `inflight` 并返回 `Some(env)`；
  - 公平 floor 分支拿到 `Some` 立即执行 `since_last_floor_pop = 0`（`core.rs:905`）并调 `after_successful_claim`（累加 `pops_since_tier_eval`）；
  - 取消检查发生在**出锁后执行前**（`run_claimed_outside_lock` 里 `cancel_token.is_cancelled()` → 写 `CancelledBeforeStart`），并不存在跳过 tombstone 的 pop 循环。
  - 因此 §2.2.5「只有成功 claim 计入 dispatch/fairness 计数，取消/tombstone/失败 claim 不计」**在 `main` 上不成立**：被取消的任务被 pop 出队时照样吃掉了那一次公平 floor 名额。
  - 同样 §2.1.3「现有版本化 slot/tombstone 规则」与 §2.2.5「claim 前验证任务版本」在 `Envelope`（`core.rs:208-215`）中没有对应字段——`Envelope` 只有 `task_id / enqueue_seq / cancellable / cancel_token / slot / run`，没有 `version` 字段，也没有任务跨桶迁移机制。
- **建议修改**：§2.2 补齐四步顺序（公平 cap → `Min-Active` Floor（若 opt-in 开）→ 粘滞/重选 → pop 记账），并把公平计数口径改为忠实复述 `main` 现状（「pop 出队即计一次 claim 与 floor 复位；取消任务在认领后执行前转为 `CancelledBeforeStart` 终态，回滚不入队」）；若确要改成「取消不占 floor 名额」，须标为显式契约变更而非沿用现状。

### 3. 单一全局标量 `effective_batch_q` 与二维优先级分层自相牵制

- **代码事实**：`StickyParams { q_limit, t_limit }`（`core.rs:251-254`）是**全执行器一个值**，`claim_locked` 对所有 `t`（`weight_tier`）读同一个 `mode.q_limit`（`core.rs:897`）。
- **设计内冲突**：§3.1 只给一个 `effective_batch_q` 标量，但 §3.2 样本分类引入了 `PrioritySkewed`（「按 tier 分层统计，不进入全局 q 试次」）。问题在于：**观测按 tier 分层，写入的却是一个所有 tier 共用的标量 `q`**——当高优层和低优层负载不同步时，给低优大批次调大 `q` 会直接拉长高优层每次重选前的驻留时间，反过来给高优保响应的小 `q` 又会让低优失去局部性收益。
- **建议修改**（二选一写死）：
  - **首版收窄（推荐）**：明确首版控制器**只在单一指定 `priority_tier`（默认主工作层）生效**，其余 tier 的 `q` 固定为静态 `q_base`（实现最简单、不碰多优先级耦合，Gate 3 最容易出干净归因数据）；
  - 或者定义 `effective_batch_q: [u32; N_TIERS]` 定长 Copy 快照（每 tier 独立 `q_min/q_max/q_base`），§3.4 的「一次只允许一个试验所有者」限定为同一时刻只在一个 tier 上试验。

### 4. `Envelope` 无入队时间戳，`queue sojourn p95/p99` 指标与「热路径纯整数累加 + 开销 ≤1%」直接冲突

- **代码事实**：
  - `Envelope`（`core.rs:208-215`）**没有入队时间戳字段**（`started_at` 只存在 pop 时写入的 `InflightRecord` 里）；
  - 另外 `pop_bucket_and_account_locked:567` 现在每次 pop 已经调了一次 `core.clock.now()`，`claim_locked` 重选时再调一次（`core.rs:1018`）。
- **设计内冲突**：§3.3 要求观测「per-tier/per-class queue sojourn time（含 oldest-ready age 与分位数）」和「service-time 分布」，§3.6.3 又要把 `queue sojourn p95/p99` 写进每次试次的硬判据；但 §3.3 同时规定「热路径只做必要的 worker-local 整数累加，禁止堆分配或复杂统计」、§7 要求控制器吞吐回退点估计 ≤1%（CI 上界 ≤2%）。
- **量级算账**：实测开启控制器后我们的执行器每 pop 在锁内总耗时也就几十 ns 量级，**1% 的吞吐预算折合约 <1 ns/pop**——一次原子 `fetch_add` 或一次系统时钟读取（几到几十 ns）就会超预算。而 `sojourn` 要算准必须每任务在 submit 时多存一个 `Instant`（改 `Envelope` 布局 + 元数据预算 + 每次 submit 读钟），`p95/p99` 还得做分位数统计（非整数简单累加能完成）。
- **建议修改**：明确写出**抽样与近似算法**（例如：仅对 `task_id % N == 0` 抽样任务在桶侧或 handle 上记时间戳，分位数用固定容量 sketch / 分桶直方图并在窗口外更新，主判据只看吞吐/服务量，sojourn 只设宽松防灾难护栏上限而非要求统计显著）；并在 §7 把「≤1% 开销」严格限定为**只针对允许放在热路径上的那几个非原子/计数器累加**，超出预算即按设计自身规则退回静态。

### 5. 「控制器不持有 `sched_mu` + worker 各自异步读快照」与「配对窗口 / 单一试验所有者」缺线性化点

- **问题**：§6 要求「控制器不持有 `sched_mu`」「worker 在安全检查点读 versioned snapshot」，§3.4 要求「每次只允许一个试验所有者」，§3.5 要求「采用配对窗口」。
- 若每个 worker 各自在 claim 时异步读到新发布的 `q`：
  - worker 0 在 t=10ms 切到试次 `q`，worker 15 正在长任务或长粘滞里到 t=18ms 才切——**同一个窗口里前半程用旧 q、后半程用新 q**，试次窗口与基线窗口不可比；
  - 「单一试验所有者」在 16 个 worker 共享一个全局 `q` 时没有明确含义（到底谁决定窗口闭合、谁记试次基线？）；
  - 若控制器在锁外分别读各 worker 的计数快照再求和，读取 A 和读取 B 之间 worker 仍在跑，**跨 worker 窗口求和没有原子线性化点**，基线本身带采样错位误差。
- **建议修改**（在 §6 加一句即解决，不违反「不持有 `sched_mu` 做决策」）：
  - 明确区分「**决策计算与快照发布**（锁外/窗口外，绝不持锁）」与「**窗口闭合与 `q` 生效点**（在现有 `sched_mu` 锁内、每 16 pop 摊销检查点处，仅做固定大小整数计数器的 O(1) 拷贝并读取一次原子 `q` 快照应用到下一轮）」；
  - 明确「锁内禁止遍历 worker、禁止 `clock.now()`、禁止分配、禁止分位数计算」，这样全体 worker 在同一个 epoch 一起换 `q`，窗口计数与 `q` 严格配对，也消除了「试验所有者」歧义（试次状态只属于窗口闭合那一处）。

### 6. §3.6 试次判据（MDE 3% CI 显著 + p95 护栏同时达标）与短试次预算在统计功效上打架

- **实测参照**：在 #362 的 16 worker 实测里，即便平稳负载，单窗口吞吐的相对波动也在 ±5%～15% 量级。要在一次「相邻档对称试次」里把 **3% MDE 做出配对 95% CI 显著**、同时保证 `sojourn p95/p99` 不回退，每次试次往往需要数十甚至数百个窗口（数秒到几十秒）。
- **逻辑后果**：§3.5 又规定「对于运行周期短于完成一次有效配对试验的 workload，保持静态」。两个条款合在一起意味着：**动态控制器只会在持续几十秒不变的稳态负载上动作——而在那种负载上，静态 `q_base` 本来就足够好**，自适应大概率只能得到 `NO_DIFF`（§3.6 也规定 `NO_DIFF` 不宣称收益）。
- **建议修改**：在 Gate 0 先写明**一次有效配对试验的预估窗口数 / 墙钟时长下限**（用历史 trace 方差先估算出来），并据此把功能定位收窄写实：
  - 主收益判据聚焦**端到端吞吐/有效工作量**（对齐 BBR delivery rate 的思想：应按完成的有效工作量或服务时间加权衡量吞吐，而不是单纯按 `win_pops` 任务个数——**长任务占比升高时任务个数吞吐会下降但真实工作量在上升**，只比 `win_pops` 会产生负载构成偏差）；
  - `sojourn p95` / fairness / CoDel 只做**安全护栏阈值**（越线才否决，不要求每项都做出统计显著）；
  - 明确定位为「长驻留且阶段持续时间 ≫ 试次周期的负载的静态参数在线微调器」，不对短任务/快速脉冲负载承诺动态收益。

---

## 二、建议一并澄清的 5 处口径 / 细节（不推翻骨架）

7. **`priority_tier` 与现有 `weight_tier` 的命名与语义关系**：§0.1/§2.1 写 `queues[priority_tier][class_id]`，§10 却把 `weight tier` 和 `class locality` 并列（读起来像第三个维度）。源码里 `queues[s.w][s.k]` 的第一维就是 `weight_tiers`（`tiered_basin.rs:1123` `with_shape(k_tags, weight_tiers)`，`core.rs:297-298` `k`=类数、`w`=重量档层数）。请在 §2.1 明写「`priority_tier` 即现有 `weight_tier` 物理层 `t`（本文改称业务优先级层，不新增第三维）」；同时注明这与 #346 早期把该层叫「轻重档」的历史叫法的映射关系，避免实现者去找一个不存在的第三维字段。
8. **`W` 符号在正文里一词多义**：§7 的 `W=1/2/4/8/16` 指 worker 线程数，而 `core.rs` 里 `s.w` 指重量档层数。建议全文用 `N_workers`（worker 线程数）、`N_tiers`（优先级层数）、`N_classes`（类槽数）替代裸 `W`，§8.2「`W=1`、容量 1」写清是 worker 数还是层数。
9. **公平 floor 本身的 `O(N_tiers × N_classes)` 扫描要计入基线说明**：`global_min_seq_bucket_locked`（`core.rs:480-501`）每次 cap 到期都在 `sched_mu` 锁内遍历全部 `(t, c)` 桶比较队首 `enqueue_seq`（例如 4 层 × 64 类 = 256 次队列检查/次兜底）。§7 做「动态 vs 同一静态 `q_base` ≤1%」对照时必须保证两臂 `fairness_dispatch_cap` 配置完全相同，并在开销拆解里单列这笔固定成本，不能算到控制器头上也不能漏算。
10. **`BacklogSaturated` / `WorkerLimited` 的可观测代理量需落成公式**：目前 §3.2 是自然语言（「供给持续足以让 worker 有活可领」「worker 被外部阻塞」）。外部无法直接知道一个 busy worker 是「在执行计算」还是「在闭包内阻塞等 IO」。建议 Gate 0 就把它落到两个现有可观测量的组合上（或新增 worker-local 认领空转计数）：
    - 队列侧饱和度：窗口内各 worker 认领落空（claim 返回空/无可领桶）次数占 claim 尝试比例 ≤ 阈值 α；
    - worker 侧占用率：窗口内 `running_total`（忙 worker 数）/ `workers_alive` 均值 ≥ 阈值 β（低于 β 且非 `SupplyLimited` 才考虑 `WorkerLimited`）。
    公式写死后，§8.5/§8.6 的 mutation「剥掉 backlog qualification 必红」才有可操作的实现标准。
11. **Gate 1 范围与现有已冻结测试对齐**：Gate 1 列了「静态 2D 与 FIFO 行为对照」，注意当前 `main` 上静态二维矩阵（`weight_tier` 优先 + `BoundedStickyImmersion` + `fairness_cap` + 可选 `Min-Active`）**已经存在且有测试**（`tiered_basin` 相关测试目标）。建议 Gate 1 表述改为「**在现有静态二维实现上复核不变量并补齐 #363 要求的特定交错测试，禁止重写已有静态路径**」，避免 Gate 1 变成重造一遍静态调度器。

---

## 三、复审裁决建议

- **VERDICT：CONDITIONAL（有条件通过）**
- 认可架构骨架、优先级与 q 解耦原则、样本资格准入思想、默认 opt-in 与 Gate 0→5 顺序。
- 建议将上文 **第一节 6 条**直接修入 #363 正文（尤其第 1 条高优重查冲突、第 2 条 `Min-Active`/取消记账与 `main` 的一致性、第 3 条全局标量 q 的作用域、第 5 条窗口闭合与 q 切换的线性化点），第二节 5 条作为 Gate 0 输出契约表的必填列。**修完这 6 条后即可冻结 Gate 0 进入 Gate 1，无需再推翻重设计。**
