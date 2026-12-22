# 【for-issue 自足版】Y 与 R 精确差异清单 + notify_all 成本记账

> #337 第三轮审计复核（2026-12-22 04:16）§四-3 交付项。纯设计记账文档：零产品码、零采数；#52/#109 冻结正文不动；候选 Y 原文（`y-optimized-wakegate.md`）不改。臂口径：R = raw C1–C7（Wake Gate 协议细化版）；O = 候选 Y（优化 Wake Gate）；B = cc27ef2 现状。
>
> 本版为自足版：不依赖任何本地文件即可读。分 4 节粘贴【(i/4)】。

---

【(1/4)】

## 一、notify_all 成本四项分离记账（审计要求 1）

### 1.0 为什么必须分离

审计判定成立：`notify_all` 是一个 API 调用，不等于底层工作量和持锁时间为 O(1) 或与 W 无关；「白名单只有两条语句」不能推导「临界区成本有界」。一次 notify_all（wake_all 内部，G0/O/R 同形）的真实成本拆为四项独立量，逐项记机制与证据状态。

### 1.1 第一项：调用次数（每锚失效事件 1 次）

| 事件 | notify_all 调用次数 |
|---|---|
| register 成功路径 | 1/次成功注册；拒绝路径（Closed/Full）0 次（合法省略） |
| close | 1/次；幂等重入早退 0 次 |
| reclaim | 1/次且仅 reclaimed>0；==0 不通知（合法条件省略） |
| cancel（CAS 赢家） | 1/次赢家；输家 0 次 |
| stop 信标 + 测试 teardown ×3 | 1/次 |

全仓调用点 = `wake_all()` 内部 1 处（grep 白名单闸钉死；源码复核：scheduler.rs 共 8 处 `shared.signal.notify_all` = 生产 5 站点 718/910/976/1127/1232 + 测试 3 处 1751/1809/2029，SettleGate/GateClock 为自有 cv 不在口径内）。**要点：调用次数是代码路径量，不是成本量**——「每事件 1 次」约束语义完备性，对开销无任何上界含义。把「1 次调用」写成「O(1) 成本」正是被禁止的口径混同。

### 1.2 第二项：平台内核唤醒成本

绑定面：Rust std `Condvar`——unix 端走 `pthread_cond_broadcast`；windows 端走原生 `CONDITION_VARIABLE` 的 `WakeAllConditionVariable`（std 采用原生条件变量的版本相关，pinned 1.96.0 下实际绑定以实现波次核对为准——UNVERIFIED）。

**Linux（glibc nptl → futex）**——文献/源码口径：
- glibc `nptl/pthread_cond_broadcast.c`（2015 condvar 重写版）：等待组规模非零 ⇒ 对组 futex 字 `fetch_add` 组规模个信号值，随后 `futex_wake`（唤醒上限=该组规模=全部现行等待者）；组交接（G1/G2 组）可能引入至多两次唤醒调用（精确细节随 glibc 版本——UNVERIFIED）。
- 内核侧：`futex(2)` man 页 FUTEX_WAKE =「wakes at most val of the waiters」；内核 `futex_wake` **在同一系统调用内同步循环**逐个唤醒至 val 个等待者（每任务 try_to_wake_up：选核、入队、远核发 IPI——IPI 投递异步，发送计入调用方）。
- ⇒ **唤醒循环在调用方线程内、在 gate 临界区内同步执行**（notify 调用点在 gate CS 内）。
- 零等待者 fast path：组规模判零 ⇒ 不进内核，纯用户态数次原子读（源码可见）。

**Windows（WakeAllConditionVariable）**——文档语义 + 镜像佐证：
- Microsoft Learn：唤醒**全部**等待线程。
- ntdll 真实内核路径闭源，UNVERIFIED。镜像实现佐证唤醒工作量随等待者数伸缩：ReactOS `sdk/lib/rtl/condvar.c`（keyed-event 逐等待者形态）、Wine `dlls/ntdll/sync.c`（早期形态=内部信号量 `NtReleaseSemaphore`，释放计数=等待者数）——两代镜像均确认「一次广播 = 对等待者集合的计数化唤醒」；微软官方实现的确切传输体与唤醒循环是否在调用方系统调用内同步完成——UNVERIFIED。
- 零等待者：镜像均早退；官方 fast path 同形推断——UNVERIFIED。

**macOS（Darwin）**——文档语义 + 内核 shim 佐证：
- `pthread_cond_broadcast` 文档语义：唤醒全部等待线程。
- XNU 将 pthread 同步原语经 psynch 系统调用族转发（`bsd/pthread/pthread_shims.c/.h` 分发表，含 `psynch_cv*` 族），广播经 `psynch_cvbroadcast` 进内核等待队列/turnstile 唤醒；libpthread KEXT 闭源 ⇒ 唤醒循环位置与每等待者成本全部 UNVERIFIED（仅「内核介导的全量广播」有公开源码佐证）。

小结：三平台在「零等待 ⇒ 无系统调用」「有等待 ⇒ 唤醒工作量 ∝ 等待者数」一致（均有文献/源码/镜像佐证）；「唤醒循环同步发生在调用方临界区内」仅 Linux 源码级确认，Win/macOS 机制同形推断——UNVERIFIED。全部数量级未实测。

【(2/4)】

### 1.3 第三项：gate 锁持有时长（指令级分解 + 「语句少≠有界」）

生产侧 gate CS 指令级分解（白名单 2 操作 + 锁对）：

| 步骤 | uncontended | contended/有等待者 |
|---|---|---|
| lock acquire | lock cmpxchg（文献先验 ~10² 周期量级） | 慢路径内核排队，等待时长 ∝ 前序 CS 时长 |
| gen `fetch_add`（SeqCst） | 数十周期量级（先验） | 缓存行迁移/跨核 ~10² ns 量级（先验）；与热原子同线时叠加反压 |
| `notify_all` | 零等待 ⇒ 纯用户态原子读，有界 | W_parked>0 ⇒ 1 次 syscall + 内核同步唤醒循环 ∝ W_parked——**时长是 W_parked 与拓扑的函数** |
| unlock | 数十周期量级（先验） | 慢路径（唤醒后继竞争者） |

（全部数字为文献先验非测量；实测义务移交预注册修订，见 1.7。）

**「白名单 2 语句 ⇒ 成本有界」不成立的五条论证**：
1. **第 2 条语句本身不是有界时长原语**：notify_all 有等待者时是系统调用，时长 ∝ W_parked 与内核唤醒拓扑——「语句数」与「时长」在此脱钩（主因）。
2. **锁自身不有界**：acquire contended 慢路径是内核排队，等待时长 ∝ 前序持锁者 CS 时长（含其 notify）——排队把 W 相关成本串行传播给每个后来者。
3. **RMW 成本与语句数无关**：SeqCst fetch_add 在竞争缓存行上成本数量级跳变（乒乓/跨 socket）；无布局隔离时与 cancel_epoch 等热原子同线弹跳进一步放大。
4. **持锁被抢占**：hold time 上界=调度量子，与语句数完全无关。语句数只上界「可执行代码量」，不上界墙钟。
5. **fast/slow path 是两条时长分布**：白名单约束两路径的代码形状相同，不约束 slow path 时长分布。

正确口径：白名单给的是**结构性上界**（排除用户代码/回调/分配/析构/IO/O(n) 堆操作进入 CS——真实且重要），**不是时间上界**；时间上界只能来自实测。推论：以「T_CS 先验亚 µs」推得的吞吐上界 10⁶–10⁷ 事件/s 隐含 T_CS 与 W 无关；W_parked 大时 T_CS ∝ W_parked，该上界退化——先验数字只能标注适用域（W_parked 小），禁作通用上界引用。

### 1.4 第四项：被唤醒线程数（W 全量 herd）

- notify_all 语义 = 唤醒全部现行等待者 W_parked（≤W）；W 个 worker 全 park 时 = **W 全量**。运行中 worker 不受影响，下一轮 gate 复检见新代数。
- **herd 后效**（gate CS 外，计入单事件总成本）：W_parked 个线程各自 context switch 回用户态 → **串行**竞争重入 gate（每次=锁对+1 次复检 load，失配即 continue）→ 各自全量重采样（snap 重取、锚相：state 锁进出+堆顶读+timeout 重算）。虚假唤醒放大口径与今日同形（模块文档已登记）。
- 单事件总成本 = CS 内段（∝W_parked）+ herd 段（∝W_parked×重采样成本）。
- W=1（生产推荐形态）下 W_parked≤1：成本模型退化为「每事件≈常数」——这是全局 gate 在生产形态下合理的机制级解释；但该退化**仅在大 W 不成立**，不得外推。

### 1.5 成本模型与结论（不得写 O(1)）

```
notify_all 真实成本模型：
  C_event ≈ C_gate_hold + C_herd
  C_gate_hold = T_lockpair(queue) + T_RMW(line-state) + T_notify(平台, W_parked) + T_preempt(无界项)
  C_herd      ∝ W_parked × (context switch + gate 重入 + 全量重采样)
  T_notify    = 0(用户态)                     if W_parked == 0（三平台 fast path）
              = syscall + 内核唤醒循环 ∝ W_parked  if W_parked > 0
即：notify_all 成本 = f(平台, W, W_parked, gate 排队深度, 缓存线状态)。
```

**结论（格式钉死）**：notify_all 的真实成本模型 = **f(W, 平台, waiter 数)**——每锚失效事件恰 1 次调用；每次调用的内核唤醒工作 O(W_parked) 且发生在 gate CS 内（Linux 确认/其余平台 UNVERIFIED）；另有 O(W_parked) herd 后效在 CS 外。**禁止将 notify_all 成本写为 O(1)**。允许 O(1) 的仅限三处：调用次数/事件、白名单代码路径长度、gen RMW 次数。

### 1.6 对候选 Y 文本的一处记账口径修正（erratum；不改其原文）

- Y 原文「有 waiter 时 1 次内核唤醒原语，**被唤醒线程的调度成本发生在临界区外**」不精确：Linux 上 make-runnable（try_to_wake_up 循环，含远核 IPI 发送）在 notify 系统调用内同步执行，而该调用在 gate CS **内**；CS 外只有被唤醒线程自身的 context switch 与后续重入。以本节口径取代。
- 同理，Y 的吞吐上界先验（10⁶–10⁷ 事件/s）适用域限制见 1.3 末段。
- 修正为记账口径层面，不改变 Y 的任何结论性裁决（G0 推荐、白名单设计、应急出口定位）。

### 1.7 测量义务移交（本单禁采数，零读数）

| 量 | 测法（登记） | owner | 解锁 |
|---|---|---|---|
| 调用次数/事件 | 静态审计（grep 白名单 + 装置计数器） | 实现票 | 预注册修订冻结 |
| 内核唤醒成本分平台 | parked-waiter 数分档 × notify_all 单调用时长（in-CS 计时） | 装置票 | FP-8 |
| gate CS hold time 分布 | W_parked 分档 × CS 时长直方图（herd 计量臂分离） | 装置票 | FP-8 |
| herd 放大 | 单事件 Δworker_passes / 重采样耗时闭式账 | 装置票 | FP-8 |

（对应审计明令新增的预注册项「对 notify_all 内核唤醒成本与 gate 锁持有时长的独立测量」。）

---

## 二、O 臂 vs R 臂精确差异清单（审计要求 2）

枚举方法：对齐面=数据结构/通知点逐站点/worker 握手/wake_all 定义/锁序/毒锁/rustdoc/测试设计。行为差异=改变 O 臂生产构建运行时可观察行为（内存布局、指令序列、同步拓扑、内存序、通知集合/位置/次数）；不满足者归「纪律」或「测试设计」（cfg(test) 面）。

| # | 差异 | R（raw C1–C7） | O（候选 Y） | 类型 | 运行时效应 |
|---|---|---|---|---|---|
| Δ-1 | wake 字段 cache-line 隔离 | 仅新增字段，无对齐/pad 要求 | 义务化：`#[repr(align(64))]` 或显式 pad，与 cancel_epoch/live/capacity/worker_passes 隔离 + 实现 PR 附布局审计 | **布局** | **有——生产运行时唯一行为差异**（消除 wake 字段与 RMW 热原子同线弹跳） |
| Δ-2 | 站点×粒度同步矩阵 + 合法省略判定 | 逐站点表（单 gate 列） | 扩展为 G0/G1/G2 粒度族矩阵，逐站裁定可省略通知集合 | 纪律 | 无（裁定集合=现状语义） |
| Δ-3 | 白名单按锁全展开 + PR 检查单 | gate 白名单 + grep 闸 | 展开至五把锁（wake_gate 生产/worker 两侧、state=heap、clock、测试锁）逐临界区禁入清单 | 纪律 | 无 |
| Δ-4 | 否决证明与契约冻结条款 | 只钉实现形态，不附反例 | 同锁换序良性证明（实现仍维持原形态）；合并/批进/绕 gate/非堆顶过滤四处否决附反例；SeqCst 降级弱序反例；#52 lost-wakeup 优先句草案 | 纪律 | 无（禁止未来改动的证明资产；执行的协议与 R 逐字相同） |
| Δ-5 | G1 应急出口条款 | 无 | 触发条件 = gate-wait REGRESSED≥MDE ⇒ 新预注册修订版重开；O(S) 如实记账 | 纪律 | 无（O 臂运行时不含 G1） |
| Δ-6 | 测试设计具体化 | 登记「5 类闸+变异判别」为实现波次工作 | T1–T5 停靠矩阵 + M-Y1..M-Y9 判别矩阵 + cfg(test) hook 语义钉死 | 纪律（测试设计） | 无（cfg(test) 面） |
| Δ-7 | rustdoc 契约段增补 | 已有契约段 | 增补三句（lost-wakeup 优先/过度通知保留/复杂度分账）——草案 | 纪律 | 无 |
| Δ-8 | 复杂度分账表 | 无独立表 | 五路径 × 均/摊/最坏 | 纪律 | 无 |
| Δ-9 | 协议本体 | — | — | **协议** | **零差异**：同一把 gate mutex 与同一 CS 内容（gen++ SeqCst → 同锁 notify_all）；同一 worker 握手（snap SeqCst → equality 复检 → wait）；同一内存序；同一通知位置（close/reclaim 前置/备选两案相同同推荐）；同一毒锁策略；同一调用次数与通知集合（8 站点全迁 wake_all） |

**审计条件句成立性声明**：「若仅有 cache-line 布局变化，O/R 对决只能证明布局优化，不能称协议层竞争优化」——**本枚举下该条件成立**：生产运行时差异恰为 Δ-1 一项，Δ-2..Δ-8 不改变运行时，Δ-9 确认协议零差异。结论（事实陈述非假设）：**O/R 对决只能证明布局优化（false-sharing 消除）收益，不能称为协议层竞争优化。**佐证：两臂 gate 竞争拓扑逐项相同，比较格上 O−R 的可归因差异只能来自布局效应（或环境噪声，按 INCONCLUSIVE 纪律处置）。

对预注册修订的含义（本单不改 prereg r3）：①R vs O 格的预期登记应改写为「布局效应单变量对照」——「O 的目的即改变 R/O 关系」在协议层已不成立；②O 臂价值定位按审计裁决=「更严格的 Wake Gate 工程化版本」（布局义务+纪律资产），「性能优于 R」不存在且未证；③若修订取消 Δ-1，则 O/R 对决退化为同构臂复测，是否保留 O 独立臂归预注册修订 owner 拍板。

【(3/4)】

## 三、G1 应急出口未证义务清单（审计要求 3）

定位：G1（按 shard gate）在候选 Y 中「不采纳为默认；保留为应急结构，触发条件写死」。审计要求其三项前置证明列为**待证义务**；候选 Y 对它们的现有陈述（含「正确性兜底存在」）**不构成证明**。义务清空前 G1 不得作为应急出口激活，不得进入任何预注册修订版的臂集合。

### OBL-G1-1 多生产者固定 shard 顺序证明【未证】

- 现状：Y 把「生产者按固定 shard 全序遍历（否则两生产者交叉持锁可成环——ABBA）」列为**要求**，无证明文本。
- 缺口：
  1. 遍历形态未钉死，两种形态证明义务根本不同：(a) **无嵌套串行**（逐 shard 锁-notify-释放，任一时刻至多持一把 shard 锁）⇒ ABBA 结构性不可能（无 hold-and-wait 边对），此时「固定顺序」反是多余约束；(b) **持多锁遍历**才需全序证明，且 shard 锁与 state 锁/Clock 的边须一并纳入锁序矩阵。
  2. Y 的 happens-before 链（gen++ 在 shard-0 CS 内 → 后续 unlock(g_j) release）是**单生产者串行遍历**论证；多生产者交错（P1 已过 shard-k、P2 自 shard-0 递增 gen）下 per-shard 唤醒完备性未重推。
  3. gen++ 落点未钉死（仅 shard-0 一次 vs 每 shard 递增）——「每事件恰一次递增」是论证前提。
- 清空条件：钉死遍历形态 → 锁图扩展 → 交错完备性命题（逐 shard 重推）→ 交错确定性测试 + 变异判别。

### OBL-G1-2 panic 部分完成后的通知语义【未证】

- 现状：Y 承认「遍历循环**无部分完成保证**：panic 在 shard k ⇒ shard>k 已入眠者睡到锚超时」，并标注「gate 中毒策略需逐 gate 展开」——两处均为**承认缺口**非证明。
- 缺口：①逐 gate 毒锁策略未展开（S 锁=S 个中毒点；单锁 into_inner 纪律不自动迁移）；②截断后无修复/补通知机制——shards>k 通知义务无人接手，只能靠后续事件完整遍历或锚超时，「后续事件一定到来」无证明（见 OBL-G1-3(b)）；③panic 边界未定义（持锁 panic=中毒+截断叠加，未推演）；④无截断注入变异测试设计。
- 清空条件：逐 gate 毒锁策略文本 → 截断后果枚举表（每 park 形态×每截断点）→ 修复机制显式决策（补通知器/接受有界破口+合同修订）→ 截断注入测试方案（unwind 语义下确定性构造）。

### OBL-G1-3 「后续 shard 等锚点自然醒」准时性合同审查【未证】

- 现状：Y 把兜底写为「醒后复检+重采样」+「准时性契约出现**有界破口**」——承认破口但未对照任何合同条款审查，且「自然醒」覆盖面被高估。
- 缺口（按 park 形态枚举；「睡到锚超时」只在 (a) 成立）：
  - **(a) 有 timeout 睡眠**（锚=Some(d)）：截断 ⇒ 睡到旧锚 d ⇒ 更早 deadline 的注册**迟到至旧锚**（任务迟到）。须逐条对照调度器及时性契约审查「有界迟到（界≤旧锚−now）」是否可接受；**接受与否=维护者合同决策，不默认**。
  - **(b) 无 timeout 睡眠（空堆 park，None 分支）**：截断 ⇒ **无自然 deadline、无限期睡眠 = liveness 失败**（非「有界破口」）。空堆 park 唯一醒源是通知；遍历截断在其 shard 之前即丢醒，后续无新事件则永不醒——新任务已提交但 worker 永不执行。与审计对候选 X 空堆 park 的否决（X-BLOCK-3）**同构**；G1 文本未覆盖此形态。
  - **(c) stop liveness**：stop 置位后依赖通知唤醒 worker 退出；截断的 stop 遍历 + (b) ⇒ worker 永不观察 stop ⇒ close/retire/join 语义链断裂。
  - **(d) 墓碑类**：睡满墓碑原 deadline = 「不为墓碑醒」契约破口（#52 第五支 flake 同症状）——已有界登记，未入合同审查。
- 清空条件：park×截断×醒源完备表 → 每格合同条款引用与接受判定 → **无 timeout 形态必须存在结构性兜底机制**（不能以「正确性兜底存在」一句话替代）→ 维护者对 (a)(d) 有界破口的显式接受记录（合同修订文本，非冻结正文就地修改）。

### 派生义务

| # | 内容 | 状态 |
|---|---|---|
| OBL-G1-4 | G1 版完备性表与排他命题：候选 Y 的完备性表是 G0 形态（单 gate 单 notify）；per-shard notify 下「任何锚失效变更⇒受影响等待者必醒」须逐 shard 重推——事件遍历完整性成为命题前提，截断直接破命题 | 未证 |
| OBL-G1-5 | S 把 gate 各自 pad/align（Y 已列义务）：采纳时并入布局审计 | 登记 |
| OBL-G1-6 | S 静态性/归属：Scheduler 级静态配置、扩缩不支持（Y 已判）；预注册若采 G1 须增 shard 人口分布观测项 | 登记 |

义务汇总：OBL-G1-1/2/3/4 全部**未证**，清空条件见各节；G1 采纳的前置 = 全部清空 + 预注册修订版重注册。

【(4/4)】

## 四、UNVERIFIED 汇总（诚实纪律；零采数）

| # | 项 | 验证方法 | 责任 | 解锁 |
|---|---|---|---|---|
| U-1 | Windows ntdll 条件变量真实内核路径 | 内核级微基准（1.7）+ 文档/镜像比对 | 装置票 | FP-8 |
| U-2 | macOS psynch_cvbroadcast 内部（KEXT 闭源） | 同上（macOS 臂） | 装置票 | FP-8 |
| U-3 | glibc 组交接细节 at pinned 发行版 | 发行版源码核对（静态） | 实现票 | 实现波次 |
| U-4 | std Condvar 平台绑定面 at pinned 1.96.0 | 源码核对（静态） | 实现票 | 实现波次 |
| U-5 | 全部数量级数字（锁对/RMW/syscall/唤醒循环） | 1.7 四项实测 | 装置票 | FP-8 |
| U-6 | 候选 Y 既有 UNVERIFIED（复检降级、锁外移位、弱序面、旧实现判别边界） | 见 Y 原文登记，承袭不改 | 原 owner | 原 condition |

上文全部「~10²周期/百 ns」类数字均为文献先验（UNVERIFIED），不作设计断言。

## 产物边界声明

本文档不改候选 Y/协议细化/统一预注册/任何冻结正文原文；不含候选 X 内容；不含 prereg 修订文本；§1.6 修正与「二」末段含义移交各 owner 折入其单。审计三条要求映射：一→要求 1（四分离项各成小节+f(...) 模型）；二→要求 2（Δ-1..Δ-9 逐条带类型标注+条件句成立性声明）；三→要求 3（OBL-G1-1/2/3 逐项待证+派生义务+清空条件汇总）。
