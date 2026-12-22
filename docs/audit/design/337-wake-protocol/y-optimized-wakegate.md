【(1/8)】
# 候选 Y：优化后的 Wake Gate + generation —— 减竞争结构审查与验收物吸收（#337 第三轮 §一）

**票**：#337 第三轮 · 任务书 §一「候选 Y」（本文为 for-issue 自足版；与本地工作稿 `y-optimized-wakegate.md` 正文一致）
**基线**：方案 2 协议细化（C1–C7，#335 2026-12-22 02:08 审计评论采纳；#337 二轮交付之协议文档）为**正确性基线，不可弱化**；裁决链：方案 1 被拒（任意 W cancel=Θ(W)，定理 B 已采信）→ 方案 2 = PRIMARY CANDIDATE（design/performance gates pending）→ 方案 3 淘汰。
**性质**：纯设计/证明/尽调。零产品码改动、零采数、#52/#109 冻结正文不动（§C 只出 diff 草案）。
**树态**：cc27ef2（与已冻结预注册 P-05 基线一致），工作树净。
**源码事实基线**：`std-ext/src/scheduler.rs` @ cc27ef2，5 生产通知点 718/910/976/1127/1232 + 测试 3 处 1751/1809/2029 逐行复核（§2）。

---

## 0. 定位与结论先行

任务书要求候选 Y「以 C1–C7 为正确性基线**主动寻找减竞争结构**」。本文对五种结构方向逐一穷尽后，结论是：

1. **粒度维持全局单 gate（G0）为唯一主形态**——单堆调度器的锚失效面天然全局，gate 临界区已是最小形态（白名单 2 操作）；三种替代粒度全部被否（§1），但否决各有证明而非直觉。
2. **优化产出落在四处**：站点纪律矩阵（§2）、短临界区改造清单（§3）、锁布局义务（cache-line 隔离，§5.4）、以及**四个判「不可安全加」的优化项各附证明/反例**（§4）——否定性结论与肯定性结论同等交付。
3. 优化后的 Wake Gate = 现协议 + 布局/纪律强化，**无结构变更**；分片 gate 保留为「PC-gate-wait 实测回归 ≥MDE 时」的应急结构（触发条件+重注册义务写死，§1.2/§5.6）。

---

## 1. 三粒度评估（任务书 §一-1）

### 1.1 G0：全局 gate（现状协议粒度）

**锁竞争模型**。竞争者两类：
- **生产者面**：5 类通知站点（register/cancel/reclaim/close/stop）的调用线程，每次锚失效事件串行过 gate 一次。持锁时长 = 白名单 2 操作（1 次 gen RMW + 1 次 `notify_all`）。`notify_all` 无 waiter 时为原子 fast path（无系统调用）；有 waiter 时 1 次内核唤醒原语，被唤醒线程的调度成本发生在临界区外。
- **握手面**：W 个 worker，每次完整唤醒周期 2 次 gate 往返（入睡：gate 内复检→`wait` 原子放锁；醒来：`wait` 返回时重新持 gate→释放）。每次持锁 = 1 次原子 load + 锁进出，亚百 ns 量级（先验论证，未测量）。

竞争上界：gate 串行化 ⇒ 锚失效事件吞吐 ≤ 1/T_CS；T_CS ≈ 锁对 + RMW + notify（先验亚 µs，量级 10⁶–10⁷ 事件/s 上界——**先验论证非测量，实测归预注册单 gate-wait 面 F4**）。

**通知面改动**：零。8 个直接调用点全部迁入 `wake_all()`，语义与位置逐点保持（§3 改造清单）。

**正确性影响**：无——即 C1–C7 基线本体。

### 1.2 G1：按 shard gate（S 把锁）

**结构**：`wake_gate[i]`（i∈0..S）+ **全局单一 `wake_generation`** + per-shard condvar 复用 `signal` 形态（每 shard 一支）。worker 在 spawn 时按固定函数自选 shard（如 idx % S）；生产者事件遍历全 S。

**正确性（每 shard 握手定理成立，附扩展论证）**：全局 gen + 分片 notify 的关键在 happens-before 链——生产者在 shard-0 临界区内 gen++ 后，其**后续每次** `unlock(g_j)` 都 release 该线程此前全部写入（gen++ sequenced-before 每个 unlock）⇒ shard-j worker 获得锁后必见新代数。逐情形：
- worker 复检在生产者过 shard-j 之前 ⇒ 复检失配或入睡后必被该 shard 的 notify 唤醒（同锁协议）✓；
- 复检在生产者过 shard-j 之后 ⇒ 锁对传递 gen++ 可见 ⇒ 回圈重采样 ✓。
无丢醒。**但须钉死两条新规则**：①生产者按固定 shard 全序遍历（否则两生产者交叉持锁可成环——ABBA）；②遍历循环**无部分完成保证**：中断（panic/恐慌）在 shard k ⇒ shard>k 的已入眠者睡到锚超时——正确性兜底存在（醒后复检+重采样），但「不为墓碑多醒一拍」的准时性契约出现有界破口，且 gate 中毒策略需逐 gate 展开（毒锁恢复同款纪律可复用，复杂度增加）。

**锁竞争模型与 O(S) 记账（任务书 §一-6 兑付，如实）**：一次全局锚失效事件（堆顶取消/更早 deadline 注册/close/reclaimed>0）= **S 次锁对 + S 次 notify ⇒ 生产者单事件成本 O(S)**，不得只报「每把锁 O(1)」。唤醒次数不因分片减少：全局失效事件本就要求全部 W 个 worker 醒，分片只把入睡交接的锁串行分散，唤醒踩踏总量不变。

**热点分布**：收益窗 = 大 W × 多生产者高频 × 握手争用可测三条件同时成立。生产推荐形态 W=1 ⇒ 收益 = 0。堆顶取消类事件下 notify 面成本反而上升（1 次 → S 次）。

**false sharing**：S 把 gate 的锁字互相独立，须逐 gate pad/align 到 64B，防相邻 gate 锁字与热原子（cancel_epoch/live/capacity，均 RMW 热路径）同线弹跳。

**shard 重平衡成本**：gate **无 per-worker 状态**（rendezvous 本体就是 mutex 互斥权）⇒ worker 加入/退出换 shard = O(1) 自选，无迁移协议、无状态搬移——这是分片唯一真正便宜的部分。S 动态扩缩 = 生产者遍历集合并发变更，需再一层协调 ⇒ **判不支持动态扩缩**（S 为静态配置面）。

**裁决**：不采纳为默认。保留为应急结构，触发条件写死：预注册 gate-wait 面（P_gw/F4）实测「gate 等待使任一主判定指标 REGRESSED ≥MDE」⇒ 重开 G1 评估，且**必须按预注册 §0.1 新立修订版重注册后再采**（禁原地改臂）。

### 1.3 G2：按 worker-等待域 gate

**定义**：等待域 = 共享同一「锚失效面」的 worker 集合，每域一把 gate，生产者只通知受影响域。

**结构性否定**：本调度器单堆全序锚 ⇒ 稳态全部 park 中 worker 的锚 = 同一堆顶 deadline ⇒ **域数恒等于 1，G2 退化为 G0**——这是「等待域」概念在单堆形态下的真值，不是设计选择。

**一般化形态的否定（定理 B 同构）**：若按 worker 独立 gate（域数≤W），生产者须对每个可能受影响 worker 逐一锁+通知 ⇒ 单事件 O(W) 锁操作；按锚值分域（demand-driven）则需要锚→worker 索引及其维护/漏选/并发写回证明 = 候选 X 的 C-4 领域，本单范围外。O(W) 锁获取与方案 1 被拒的 Θ(W) 无锁唤醒**在记账口径上同触**（任务书 §四：原子操作/锁获取/唤醒次数分列，二者都是「对 W 线性」）⇒ 按裁决口径只能标记为「cancel latency 优化/关键路径转移」，不是消除 ⇒ **判不可采纳**，与定理 B 否决方案 1 同理由。

### 1.4 粒度推荐

**推荐 G0 全局单 gate 为唯一主形态。**理由一段：本调度器的全部锚失效事件源于**单一全局堆**的可见性变更，锚失效面天然全局——任何能改变堆顶观察面的提交都影响全部 park 中 worker，这不是实现巧合而是数据所有权结构（单堆、单全序）的直接推论；gate 只承载白名单 2 操作，临界区已不可再缩（§4 证明缩法的各形态要么无收益要么破坏不变量）；W=1 生产推荐形态（模块文档拍板）下竞争面趋近于零；G1 的收益窗窄且把生产者单事件成本推到 O(S)（裁决 §一-6 明令如实记账、不得以每锁 O(1) 掩盖）；G2 一般化是定理 B 同构。「主动寻找减竞争结构」的诚实结论是：**正确粒度就是全局粒度；可优化的是布局与纪律，不是同步域大小**——此结论附完整否定证明（§1.2/§1.3/§4），供审计攻击。

【(2/8)】
---

## 2. 站点-gate 同步矩阵（任务书 §一-2）

### 2.1 生产通知站点实测（@cc27ef2，逐行复核）

| 行 | 归属 | 调用方语境 | 持 state 锁？ | 现状 notify 位置 |
|---|---|---|---|---|
| 718 | `register` 成功路径 | 任意宿主线线程（try_after/try_every 两公开入口共用单插入路径） | 否（解锁后） | state 释放后、telemetry 前 |
| 910 | `Scheduler::close` | 任意线程（回调内重入合法） | 否（解锁后） | retire 循环后（现状位） |
| 976 | `reclaim_cancelled`（reclaimed>0 尾段） | worker/tick 线程 | 否（解锁+析构后） | `drop(removed)` 析构后 |
| 1127 | `TaskHandle::cancel_inner`（CAS 赢家） | 任意线程 | **全程无**（#109） | `cancel_epoch++` 后 |
| 1232 | `WorkerHandle::drop`（per-worker 停信标） | 句柄属主线程 | 否（置位在锁内、解锁后） | 解锁后 |
| 1751/1809/2029 | 测试 teardown ×3 | 测试线程 | 同 stop 协议（镜像） | 同 stop |

计数勘误（对 #335 02:19 评论口径）沿用二轮交付：`shared.signal.notify_all()` 共 **8 处** = 生产语义 5 站点 + 测试 3 处；「register×2」是入口数非通知行数。

### 2.2 矩阵（站点 × 粒度 → 必须同步的 gate 集合）

| 站点 | 受影响 waiter 面（锚失效语义） | G0 同步对象 | G1 同步对象 | G2 同步对象 | 省略判定 |
|---|---|---|---|---|---|
| 718 register 成功 | 锚 > 新 deadline 的 worker（更早锚失效）→ 实际=全员 | 唯一 gate | **全部 S** | 全部域 | 拒绝路径（Closed/Full）不通知 = **合法省略**（无堆变更） |
| 910 close | 全员（closed+堆空，终态） | 唯一 gate | 全部 S | 全部域 | 幂等重入早退不通知 = **合法省略** |
| 976 reclaim（>0） | 全员（锚可能提前） | 唯一 gate | 全部 S | 全部域 | reclaimed==0 不通知 = **合法条件省略**（堆未变=非锚失效，现状语义原样） |
| 1127 cancel（赢家） | 堆顶取消→全员；非堆顶→理论 0 | 唯一 gate | 全部 S | 全部域 | CAS 输家不通知 = 合法省略；**非堆顶过滤判不可加**（§4.4）⇒ 保留全员 |
| 1232 stop | 本 worker 必须；无关 worker 虚假醒可接受（模块文档登记） | 唯一 gate | 全部 S | **仅本 worker 域**（G2 唯一自然窄化点，但 G2 整体被拒） | 无 |
| 测试 1751/1809/2029 | 同 stop | 唯一 gate（迁 `wake_all`） | 全部 S | 同 stop | 无 |
| tick / every 重臂 / set_capacity / 容量计数 | 非通知者（§7.2 完备性表 ✘ 行，论证原样） | — | — | — | 维持现状 |

**§一-2 纪律兑付**：矩阵显示「受影响 waiter 面的并集」在任何粒度下**不变**——粒度只改变通知寻址方式，不改变通知义务集合。G1 下 6 个锚失效站点全部必须触达全 S 把锁（含 cancel），不存在「分片后可以少通知谁」；唯一理论窄化（非堆顶 cancel）与唯一自然窄化（stop→本 worker）分别在 §4.4 与 §1.3 处置，均不改变「禁止为减竞争遗漏通知者」的结论。

【(3/8)】
---

## 3. 短临界区 handshake（任务书 §一-3）

### 3.1 目标临界区形状

- **gate 临界区**（生产侧）：`gen++ (SeqCst)` + 同锁 `notify_all`，白名单外即违约（§B.2）。
- **gate 临界区**（worker 侧）：equality 复检 + `wait/wait_timeout`（原子放 gate 入睡）。
- **state 临界区**：内容**原样不动**——堆操作、cap 裁决、seq、scanned_epoch、closed、stop 置位全留 state 锁，**不入 gate**。
- 义务划分：generation/predicate/park 交接全部在 gate 内完成；HeapState 操作、分配、析构、回调、join、Clock、telemetry 全部在 gate 外（多数本就在全部锁外）。

### 3.2 逐站点核对与改造清单

| # | 站点 | 现状临界区内容（保持不动） | 现状锁外义务（核实 ✓） | Y 改造 |
|---|---|---|---|---|
| 1 | register 718 | state CS：closed 检查/cap 裁决/seq/入堆/live++ | `Arc::new(TaskCell)` 与 deadline 合成（Clock）在进锁前 ✓ | 718 行替换为 `wake_all()`（embed 前）；无分配/析构入 gate |
| 2 | close 910 | state CS：closed=true/`mem::take(heap)`/scanned_epoch 发布 | retire 循环+逐条析构在锁外 ✓ | notify 替换 `wake_all()`；位置二选一：**推荐前置**（解锁后、retire 循环前——堆已终态，retire 只翻句柄侧状态非锚失效）或现状位（retire 后）；两者均正确，= 既有 D-4 开放项，维护者拍板 |
| 3 | reclaim 976 | state CS：快照/计数/扫描/纪元发布/堆重建（+cfg(test) reclaim_gate 停靠） | `drop(removed)` 析构锁外 ✓ | notify 替换 `wake_all()`（仅 reclaimed>0）；位置同 D-4：推荐析构前 / 备选现状（析构后），被摘条目析构不影响锚 ⇒ 两序均正确 |
| 4 | cancel 1127 | **无 state CS**；CAS → `cancel_epoch++` | 全链锁外 ✓（#109 原样） | notify 替换 `wake_all()`：gate-only 路径（#52 修订见 §C.1） |
| 5 | stop 1232 | state CS：`stop=true` 置位（信标判定语义，原样） | 解锁后 notify ✓ | notify 替换 `wake_all()`；无关 worker 虚假醒放大维持可接受口径 |
| 6 | 测试 1751/1809/2029 | 同 stop | 同 stop | 同步迁 `wake_all()`；grep 白名单审计（§B.2-5） |

**worker 侧改造**（`worker_loop`，Y 的核心新增）：

```text
loop:
  ① snap = wake_generation.load(SeqCst)     # 新增，先于本轮一切调度状态读取
  ② stop/closed 无锁检查（现状原样）
  ③ 锚相（现状原样）：reclaim_cancelled → next_pending_deadline（state CS：
     墓碑弹出+堆顶 PENDING 确认）；墓碑析构与 Clock 取样均锁外（issue#101）
  ④ lock wake_gate（必须已释放 state 锁——嵌套禁令 §B.3）
  ⑤ gate 内复检：gen != snap ⇒ drop(gate); continue（禁 wait）
  ⑥ 相等 ⇒ signal.wait_timeout(gate, timeout) / signal.wait(gate)
     （timeout 在进 gate 前预计算为 Duration——gate 段无 Clock）
  ⑦ 醒来（通知/超时/虚假）→ 回 ① 全量重采样
```

现状双检（更早 deadline / 堆顶墓碑终态）**保留**于 state CS——它们服务锚的计算正确性；「wait 前最后防线」职责移交 ⑤ 的 generation 复检。

### 3.3 改造清单汇总（实现波次的工作分解）

1. `Shared` 增 `wake_gate: Mutex<WakeGateState>`（空状态，rendezvous=mutex 本体）+ `wake_generation: AtomicU64`；二者与热原子（cancel_epoch/live/capacity）做 cache-line 隔离（§5.4）。
2. 新增 `wake_all()`：lock → gen++(SeqCst) → 同锁 notify_all → unlock；毒锁恢复同 state 锁纪律（`into_inner`）。
3. 8 处 notify 站点迁移（§3.2 表）。
4. worker wait 端 mutex 从 state 换 gate + ① snap + ⑤ 复检。
5. rustdoc 契约段（§C.3）。
6. `#[cfg(test)] wake_gate_test_hook`（SettleGate 同形；停靠点=持 gate 停车，§A.1）。
7. grep 审计闸：全仓 `shared.signal.notify_*` 只允许 `wake_all` 内部 1 处（SettleGate 自有 cv 不在列）。

【(4/8)】
---

## 4. 优化项评估（任务书 §一-4：每项内存序 + lost-wakeup 证明，或判不可安全加并证明）

### 4.0 已采信结论：gate 内 gen++ 与 notify 换序良性（GateProofPack 全交错推演采信；附推演摘要）

情形枚举（P=生产者持 gate 执行 `{notify; gen++}`，W=worker）：
- (a) W 复检在 P 的 CS 前 ⇒ 读旧 gen 通过 → `wait` 原子放锁入睡 → P 的 notify（CS 内）必达（等待者已挂起）→ 醒后全量重采样 ✓；
- (b) W 复检落 P 的 CS 后 ⇒ 互斥保证 P 已 unlock ⇒ gen++ 已完成且经锁对 release/acquire 可见 ⇒ 复检失配 → 回圈 ✓；
- (c) W 在 P 的 CS 期间尝试获取 gate ⇒ 阻塞至 unlock ⇒ 同 (b) ✓；
- (d) 虚假醒 ⇒ 必经 gate 重取 ⇒ 同 (b)/(c) ✓。
任意 W 个 worker 独立成立（互斥串行化）。⇒ 同锁内换序不引入丢醒窗。**边界**：良性只覆盖「两操作同在锁内」；任一移出锁外见 4.3/O-3b 尾注与 M-Y 变异登记。

### 4.1 通知合并 —— **判不可安全加**

证明：合并（跨线程/跨事件批并）= 把「某事件的 gen++/notify」从提交点延迟到批 flush 点 ⇒ 存在「已提交且未通知」窗口 ⇒ C4 不变量「复检通过 ⇒ [snap, 复检] 区间内无已提交的锚失效变更」**破产**：worker 可携陈旧锚入睡且唯一醒源是未来 flush ⇒ flush 延迟无上界 = 无界迟到；给 flush 上界 = 有界陈旧语义 = 方案 3 领域 = 合同变更 ⇒ 在 C1–C7 基线下判不可加（维护者若要，须走合同修订+新正确性框架，非本单）。同线程批提交后一次 notify（close 一次通知、reclaim 条件通知）**已是合法合并**——提交与 notify 同线程程序序相邻，无窗口——保留现状，无需新增机制。

### 4.2 generation 批量推进 —— **判不适用；跨事件并批同 4.1**

单 gate 临界区单线程单事件 ⇒ 不存在「同一 CS 内两个事件」可并；跳号推进（+K）：equality-only 语义不受跳号影响，但 RMW 次数不变 ⇒ 零收益负复杂度；跨事件并批 = 4.1 同判。**不可加。**

### 4.3 读侧快路径 —— 三子项：一判不可加、两不采纳

- **O-3a snap 降级（SeqCst → Acquire/Relaxed）：判不可加，附反例。**SeqCst snap 承重论证：①snap 与 ③锚相都是读，弱序 ISA 允许 load 迟完成 ⇒ 反例：register 提交（state CS 入堆→解锁→gate CS gen++ v→v+1）；worker 的 snap 迟完成读到 v+1，而程序序更早的锚相 state 读已返回旧堆（无新条目）⇒ ⑤复检 v+1==v+1 通过 ⇒ 按**旧晚锚**入睡 ⇒ 新的更早 deadline 任务迟到至旧锚点火——不止丢一次唤醒，是**任务迟到**（punctuality 契约破）。SeqCst 全序禁止「snap 读到 v+1 ∧ 锚相读到产生 v+1 的提交之前的堆」这一组合。x86 TSO 上 load-load 不重排 ⇒ 本地不可复现 ⇒ 判别归弱序平台/loom 替代面（§A.4 M8）。
- **O-3b ⑤复检降级 Relaxed（依赖 mutex HB 链）：证明思路成立，判不采纳。**论证思路：复检在 gate 锁内，任何此前持锁者的 unlock release 其 sequenced-before 全部写入（含跨锁链：state 提交→state 解锁→gate 加锁→gen++→gate 解锁，同线程程序序把跨 mutex 副作用串成链）⇒ 后继持锁者即使 Relaxed load 亦可见。收益 ≈ 0（复检本在 mutex 内；x86 无差异，ARM 一条 acquire-load 差异 ns 级以下）且偏离裁决钉死的 SeqCst 代数口径 ⇒ **不做**。证明思路登记存档，标 **UNVERIFIED-EXTENSION**（我方推演，未经审计对抗复核，禁写「已证明」）。
- **O-3c 绕 gate 快路径（无变化则不进 gate 直接入睡）：判不可加。**「检查—入睡」原子性本身需要 gate 承载；原语三难（futex 原子无 `notify_all`——stable E0599 双探针实证；park/unpark 严格单线程定向）⇒ 无广播原语可替代 gate 的交接语义 ⇒ 绕 gate 即回到方案 1 定理 B 的根源形态。**不可加。**
- **尾注（gen++/notify 移出锁外的两个形态）**：gen++ 外移、notify 外移（gen++ 留 gate 内）——我方推演均疑似安全（前者靠「每次 RMW 是单点事件+复检失配即重采样」；后者靠「gen++ 在 gate 内是完备性 Token，notify 只需到达 gen++ 前已入睡者，gate 后入睡者必见新 gen 不依赖该 notify」），但**均未过审计全交错推演**（GateProofPack 只证了 gate 内换序）⇒ 双双登记 **UNVERIFIED**，实现维持 C2 钉死形态（同锁内、gen++ 先），零收益不值得偏离基线。

### 4.4 非堆顶 cancel 通知过滤 —— **判不可安全加（附反例）**

语义侧合法：锚 = min PENDING deadline；取消 X（PENDING）改变锚 ⇔ X 是当前 min ⇒ 非堆顶取消不使任何 worker 锚失效，过滤后完备性表仍封闭。
可行侧不可达：
- 生产者侧判别「X 是否当前锚」需读堆顶 ⇒ state 锁 ⇒ 违反 #109（取消不取 state 锁）；
- worker 发布锚索引（cancel 比对自己的键）：**单槽版反例**——worker 锚=k1；cancel X1 写槽 k1；cancel X2 写槽 k2（覆盖）；另一 worker 锚==k1 → 比对失配 → 入睡 → X1 是被取消的堆顶 ⇒ 睡满墓碑原 deadline ⇒ 「不为墓碑醒」契约破（#52 第五支 flake 同症状）；环/多槽版：生产者写 O(槽) 或覆盖同病；
- per-worker 槽 = Θ(W) 读 = 方案 1 路 a 被拒形态。
⇒ **判不可安全加**；现状「全部赢家通知」（过度通知）保留——它在安全侧，代价已入预注册 gate 竞争面（M1 mix）。

### 4.5 gate 分片 —— 见 §1.2（不采纳为默认；O(S) 如实记账）

【(5/8)】
---

## 5. gate 数量、热点、上界、false sharing、rebalance 与 O(S) 记账（任务书 §一-5/§一-6）

### 5.1 gate 数量与 W/S 关系

| 粒度 | gate 数 | 与 W 关系 | 与 S 关系 |
|---|---|---|---|
| G0（推荐） | **1，恒定** | 无关 | 无关（不引入 S） |
| G1 | S | 建议 S=min(W, 并发度) 或固定小常数；静态配置面 | 线性 |
| G2 | ≤W | 线性（域数） | — |

### 5.2 热点分布

G0 竞争面 = 生产者 × 握手。预注册 M1（cancel-heavy，8 cancel/组）下 cancel 是 gate 最高频客；M2（register-heavy）次之；reclaim/close/stop 稀疏（生命周期级）。握手面每次唤醒 2 次往返。W=1 生产推荐形态 ⇒ 生产竞争面≈0，gate 争用主要是「通知者 vs 唯一 worker 握手」。

### 5.3 锁竞争上界

事件吞吐 ≤ 1/T_CS（白名单 2 op + 锁对，先验亚 µs ⇒ 上界 10⁶–10⁷ 事件/s 量级——**先验非测量**）；唤醒踩踏：notify_all 使 W 个 waiter 醒后串行重入 gate（每次持锁亚百 ns）⇒ W=2048 时踩踏串行段 ~µs 量级（先验）。两数均归预注册 F4/gate-wait 面实测，禁入设计断言。

### 5.4 false sharing 风险（本单唯一**新增布局义务**）

`wake_gate`（mutex 锁字）与 `wake_generation` 若与 `cancel_epoch`/`live`/`capacity`/`worker_passes` 等 RMW 热原子同 cache line ⇒ cancel/register 热路径与 gate 持有者互相弹线 ⇒ 竞争凭空翻倍。**义务**：wake 对打包进 `#[repr(align(64))]` 包装或显式 pad，与上述热原子隔离；实现 PR 附 Shared 字段布局审计（字段偏移打印或 static assert）。

### 5.5 shard 重平衡成本

gate 无 per-worker 状态 ⇒ G1 的重平衡 = worker spawn/exit 时 O(1) 自选 shard，无迁移协议；S 扩缩不支持（§1.2）。G0 无此维度。

### 5.6 O(S) 如实记账（裁决 §一-6 兑付）

G1 下一次全局锚失效事件 = S 次锁对 + S 次 notify ⇒ **生产者单事件 O(S)**；循环中断 ⇒ 后段 shard 等待者睡到锚（正确性兜底、准时性契约有界弱化）⇒ 上述两条均入本文与 §C.4 分账表，禁以「每把锁 O(1)」口径替代。G0 下同事件 = 1 次锁对 + 1 次 notify = O(1)，唤醒数 = O(waiters)（内核侧，CS 外，与今日 notify_all 形态同）。

### 5.7 复杂度分账（裁决 §四格式；G0 形态全文并入 §C.4 diff 草案）

| 路径 | 记账（平均=摊销=最坏，另注） |
|---|---|
| Cancel synchronous path | CAS×1 + cancel_epoch RMW×1 + gate 锁对×1 + gen RMW×1 + notify×1，全 O(1)；最坏=gate 排队（前序 CS 白名单有界；量级先验，实测归 F4） |
| Notification propagation | G0：notify×1；唤醒数=O(waiters) 内核侧（CS 外，与现状同形）。G1：O(S) |
| Worker park handshake | snap load + gate 锁对 + 复检 load + condvar wait = O(1) |
| Anchor/index maintenance | Y **不引入索引**；锚相现状原样（墓碑弹出摊销 O(k·log n)、reclaim 触发面 #123 原样、堆顶 peek O(1)） |
| Shutdown/reclaim | close=O(堆)+retire 锁外 O(n)+wake O(1)+join 等线程；最坏滞留=在途回调（不受 Y 影响，G29-D3 原样） |

【(6/8)】
---

## A. 确定性交错测试设计（任务书 §六-4；GateProofPack 验收物 A 吸收正文）

### A.1 测试基础设施与 hook 落点

- `#[cfg(test)] wake_gate_test_hook: SettleGate`（落点已在方案 2 协议文档 §4.3 登记）：结构同 `SettleGate`（自有 mutex+cv，scheduler.rs:295-362 形态）；**停靠点语义 = 持 wake_gate 停车**（worker 已过复检、未进 wait）⇒ 停靠期间全部生产者被 gate 阻塞——这是有意构造面，测试用 `wait_entered`（OS 时钟 Condvar 超时，非 sleep）+ `release`（放行）编排，禁 sleep 竞速。
- 复用既有：`GateClock`（cfg(test) Clock 实现，自有 at_gate/release 锁，拦截 worker 锚相前**锁外**取样点——精确构造「已取样、未拿 state 锁」窗）与 `register_gate`/`reclaim_gate`（state 窗停靠）。
- 生产构建零残留（cfg(test) 消除，热路径无检查——SettleGate 同款纪律）。

### A.2 5 类停靠场景 × 站点矩阵

| # | 场景（停靠点） | 驱动站点 | 交错序（确定性编排） | 新实现必过断言 | 判别 mutation |
|---|---|---|---|---|---|
| T1 | **持 gate-复检后-入睡窗**（hook 停 worker：gate 已持、复检已过、wait 未进） | cancel 1127（堆顶） | ①hook 停 worker ②主线程 cancel——其 `wake_all` **阻塞于 gate** ③放行 ④worker 入睡 ⑤生产者获 gate→gen++→notify→worker 醒→重采样剪墓碑 | 有界窗内墓碑被剪（`next_deadline()` 归 None ≤500ms；OS 时钟断言非 sleep） | M1（删复检）→红；M5（旁路 notify）→红（见 T5） |
| T2 | **GateClock 取样窗取消**（worker 已取样本、未拿 state 锁——两实现共有缝） | cancel 1127（堆顶） | 既有 `cancelled_earliest_deadline_while_sampling_is_not_missed` 的 gate 化迁移镜像：取消落地→放行→锚相见墓碑剪除；**gate 化后双保险**（复检拦截 + notify 必达） | 同既有测试断言 | M2（复检不等才 wait，反转）→红 |
| T3 | **生产者持 gate 停靠**（hook 停生产者于 `wake_all` 内：gen++ 已提交、notify 未发） | register 718 | ①worker 入睡 ②生产者持 gate 停靠 ③断言停靠期 worker 不醒（有界窗 `worker_passes` 不增）④放行→notify→worker 醒 | worker 恰在放行后界内醒 | M3（删 notify）→红：worker 睡到锚超时（此场景锚=旧锚仍有效 ⇒ 超时醒重采样也正确 ⇒ 断言须钉「界内醒」而非「最终醒」） |
| T4 | **多 worker 全醒**（2+ worker 入睡后单事件） | stop 1232（或 register） | 两 worker 入睡→wake_all→两 worker 均界内醒（`worker_passes` ≥2） | 全醒 | M4（notify_all→notify_one）→红。**守卫项**：notify_all 现状本就全醒 ⇒ 旧实现亦绿——语义守卫非新旧判别项，如实标注 |
| T5 | **cancel 旁路判别**（同 T1 停靠窗，判别对象不同） | cancel 1127 **变异体**（绕过 wake_all 直呼 notify、无 gen++） | 停靠窗内旁路 notify **不被 gate 挡**、立即可发且空放（worker 持 gate 未入睡）→放行→worker 入睡→无第二通知 ⇒ 丢醒 | 正确实现同场景绿（wake_all 阻塞于 gate；放行后 gen++ 先于 notify ⇒ 醒） | M5 →红 |

测试 teardown 3 站点（1751/1809/2029）随 stop 协议迁移，不单设场景（同族）。

### A.3 「旧实现必现/新实现必过」的构造规格与诚实边界

- **新实现必过**：T1–T5 全部可确定性构造（hook/GateClock 停靠 + 有界 OS 时钟等待）。
- **旧实现必现的诚实边界**：T1/T5 的丢醒窗 = 「复检通过后、wait 放锁前」——旧实现（state 锁 wait 交接）该窗是 CS 尾部原子窗（ns 级），**旧实现无 gate 无停靠缝，确定性构造不可达**。如实改由两条兑付：①**历史竞速红证据**——CI run 50807294498（#52 第五支 flake：锁外取消 notify 空放，worker 按陈旧锚睡满 5s）即该窗的真实竞速命中，已归档；②**变异等价判别**——在旧形态上去掉 CS 内墓碑双检 ⇒ 既有 GateClock 测试红 ⇒ 证明旧实现正是靠该双检+竞速兜住此窗。禁宣称「旧实现确定性必现」。
- 「停靠点进入本身」类断言（T3 生产者侧）在旧实现 N/A（无 gate 无此点），测试以 hook 布防成立为前提，不构成旧实现判别项——矩阵中已标。

### A.4 mutation 判别矩阵（任务书 §六-5）

| mutation | 变更内容 | 判别测试 | 平台/边界注记 |
|---|---|---|---|
| M-Y1 | 删 gate 内 generation 二检（⑤） | T1/T2 红（丢醒→睡满墓碑锚→剪除断言超时） | 本地可判 |
| M-Y2 | ⑤ 反转（≠ 才 wait / == 回圈） | T2 红 | 本地可判 |
| M-Y3 | 删 notify（丢通知） | T3 红（界内醒断言） | 本地可判；注意「最终醒」不可判（gen 兜底）⇒ 断言必须钉时界 |
| M-Y4 | notify_all→notify_one | T4 红 | 本地可判；守卫项（旧亦绿） |
| M-Y5 | 站点旁路：绕 wake_all 直呼 notify（无 gen++） | T5 红；grep 白名单闸（结构性） | 本地可判 |
| M-Y6 | 破坏锁序（gate 内取 state / state 内取 gate） | 结构性：白名单+grep+PR 检查单；运行时：双线程反向序+有界看门狗断言完成（辅助，弱判别） | 死锁类无确定性红——**如实登记**：结构闸为主、看门狗为辅，禁宣称运行时完备 |
| M-Y7 | 同事件重复通知（双调 wake_all） | 正确性良性（gen 单调、equality-only）⇒ 无正确性红；判别归装置闸：唤醒放大系数（Δworker_passes/Δnotify 事件，闭式账）越界红 | 归预注册装置面，非正确性矩阵 |
| M-Y8 | snap 后移（状态读取后才 snap）/ snap 降级 SeqCst | 弱序平台丢醒（§4.3 O-3a 反例） | **x86 TSO 本地不可复现**⇒ 归交叉 target/loom 替代面；loom 若因依赖约束不可用 ⇒ 替代=弱序平台 CI 臂+本反例的定向断言，边界如实登记 |
| M-Y9 | 错误合并 / 迁移窗口 | **N/A**（4.1 判不可加、Y 无迁移协议）——矩阵保留行名以对齐任务书 §六-5 全清单 | — |

【(7/8)】
---

## B. 锁内重入审计专节（任务书 §二-4；GateProofPack 验收物 B 吸收正文）

### B.1 锁清单与两条勘误

- **勘误 1（三锁口径）**：任务书「gate/state/heap 三锁」——本仓 **heap 与 state 同锁**（`HeapState` 结构含 `BinaryHeap`，堆操作全部在 state CS 内，无独立堆锁）⇒ 白名单按 **wake_gate（新）/ state(=heap) / clock** 三把展开 + 测试锁注记。
- **勘误 2（GateClock 实际落点）**：GateClock 是 cfg(test) 的 `Clock` 实现（自有 `at_gate`/`release` 两把测试锁，scheduler.rs:2137-2184），拦截点 = worker 循环顶**锁外**取样（`now = clock.now_instant()`，state 锁外）——非「state 锁内取样」。全部 Clock 调用点复核锁外：register 预合成（:676）、worker 循环顶（:1268）、tick 循环顶（:738）、fire 重臂（:807）。Y 的 gate 不改变该落点（gate 段无 Clock，timeout 预计算为 `Duration`）。

### B.2 逐临界区白名单

| 锁 | 白名单（允许内容） | 禁入清单 | 违约闸 |
|---|---|---|---|
| **wake_gate**（生产侧 CS） | 进/出锁、`wake_generation.fetch_add`、`signal.notify_all` | 用户回调、析构、Clock、telemetry、heap、分配、阻塞 join、一切白名单外操作 | grep 闸（§3.3-7）+ PR 检查单 |
| **wake_gate**（worker 侧 CS） | gen equality 复检（1 次 SeqCst load）、`wait/wait_timeout`、（cfg(test)）hook park——**持 gate 停车**仅测试态，停靠即阻塞全部生产者（有意构造面） | 同上 | 同上 |
| **state**（=heap） | 堆 push/pop/peek/iter/rebuild、closed、next_seq、scanned_epoch、cap 读、live RMW、stop 置位、终态原子读、（test）SettleGate park | **用户回调**（fire 锁外执行，:767/:798 catch_unwind 段核实）、**捕获闭包析构**（三处全部锁外核实：`next_pending_deadline` 的 `drop(entry)` :871、reclaim 的 `drop(removed)` :975、close 的 retire 循环 :903）、**Clock 调用**（四处锁外 + `under_lock==0` 测试钉死 :2125）、**embed_event**（各站点解锁后）、**thread.join**（`WorkerHandle::join` 在 `close()` 返回后 :1197-1202） | 既有 grep/review 纪律 + 上述既有测试 |
| **clock** | Clock impl 自身状态（自有内部锁仅护自身）；**契约：Clock impl 不得回调 scheduler** | 反向依赖（clock→scheduler） | 契约面（clock.rs 纪律） |
| 测试锁（SettleGate/hook/GateClock 自有 mutex） | 只护测试编排状态；只被其宿主 CS 进入（SettleGate 于 state CS、hook 于 gate CS、GateClock 于无锁段） | 反向依赖被测锁序 | cfg(test) 范围内审查 |

### B.3 ABBA 形式化排除与锁序全序声明

- **R1**：`{wake_gate, state}` 互斥禁嵌套——任何线程任一时刻至多持其一；获取 gate 前必须已释放 state，反之亦然（改造清单 §3.3-4 兑付：worker ④ 在 state 释放后）。
- **R2**：Clock 调用零嵌套于任何调度器锁内（实际纪律；形式化上界=state→clock 单向序亦无环）。
- **R3**：测试锁只被宿主 CS 进入 ⇒ 依赖边恒为「测试锁→宿主」单向。
- **锁图**：节点={wake_gate, state, clock, 测试锁}；边集={R2 单向, R3 单向}，R1 使 wake_gate/state 间**无边** ⇒ 图恒为 DAG ⇒ 等待图无环 ⇒ **ABBA 不可能**（形式化：无环锁图上不存在两线程分别持有并等待对方所持锁的边对）。
- **gate CS 白名单的结构性保险**：「gate 内取 state」在白名单下不可表达（白名单外即违约）⇒ R1 违规由结构排除 + grep 闸，非仅靠审查。
- **G1 备查**（本单不推荐采纳）：若未来采分片，追加 R4=生产者按固定 shard 全序遍历（否则交叉持锁可成环）——登记备查不入现行规则。
- **挂起类判别的诚实注记**：锁序变异最坏形态=死锁挂起 ⇒ 运行时无确定性「红」；判别=结构闸（白名单+grep+检查单，主）+ 有界看门狗测试（辅，弱判别，窗口承认）——禁以看门狗测试宣称完备。

【(8/8)】
---

## C. #52/#109/Rustdoc/DAR 修订 diff 完整草案（任务书 §三；GateProofPack 验收物 C 吸收正文）

> **全部条目「待维护者确认」。冻结正文不动，本节只出 diff 草案文本。**

### C.1 #52 zero-locks 修订前后对照【待维护者确认】

**原文**（2026-11-23 06:27 评审评论逐字）：

> Cancellation stays **O(1)** (zero locks, no heap scan): weak-reference bookkeeping plus a tombstone count.

**修订后（草案）**：

> Cancellation stays **O(1)** (no heap scan, no HeapState lock): weak-reference bookkeeping plus a tombstone count; the wake handoff acquires only the dedicated wake-gate mutex, whose critical section contains solely the generation increment and `notify_all` — never the scheduler state lock, heap, accounting, callbacks, or destructors.

**评审理由同步（草案）**：

> The original concern — taking the state lock inside cancel serializes the hot path — no longer applies: cancel never takes the state lock. The residual serialization is on the independent wake gate, shared by all producers (register / cancel / reclaim / close / per-worker stop), bounded to a whitelist critical section, and measured under the preregistered performance gate before merge.

**lost-wakeup 优先声明（新增句，裁决 §三方向 1）**【待维护者确认】：

> Wake-handoff correctness (no lost wakeup) takes precedence over notification-path cost: every anchor-invalidating commit must complete the gate handshake before returning, and notification coalescing/batching across events is explicitly rejected under the current contract.

### C.2 #109 语义新增句 + 保留条款逐条【待维护者确认】

**新增句**（挂 Required design 第 4 条之后）：

> The cancellation path may additionally acquire the dedicated wake-gate mutex (never the scheduler state/heap mutex) solely for the wake handoff. Algorithmic work remains O(1), no heap scan or heap operation is performed on the cancellation path, and callback/capture destructors remain outside all scheduler locks.

**保留条款逐条重申（一字不改地保留）**：
1. 取消线性化点 = TaskCell CAS 置位成功（此后不再点火）；
2. O(1)：不摘堆、不扫堆、堆操作数为零；
3. 不取 scheduler state/heap mutex（Y 仅新增 wake-gate mutex，见新增句）；
4. 回调/捕获析构在全部调度器锁外；
5. #123 记账语义原样：cancel_epoch RMW、reclaim 触发面=「代数差+扫描纪元」、TOMBSTONE_FLOOR/RATIO 不动；
6. `cancel()==true` 承诺边界不变（阻止未来 rearm/dispatch；已提交 callback 不可撤）。

**解释基线**：#109 冻结文本若被逐字读为「不得获取任何 mutex」而非「state/heap mutex」，按 C7 边界须作为显式架构决策提交维护者裁决（既有 D-3 开放项），不得就地放宽。

### C.3 scheduler.rs 模块 rustdoc 契约段草案【待维护者确认】

（方案 2 协议文档 §8.3 全文承接，增补三句——增补处以 ★ 标注）

```rust
//! ## Wake 协议（Wake Gate + generation；#337 方案 2 契约）
//!
//! ★ Lost-wakeup 优先：唤醒交接正确性优先于通知面成本；每个锚失效提交必须
//!   先完成 gate handshake 才能返回；跨事件通知合并/批并被现行合同显式拒绝。
//! 所有改变 worker 锚有效性观察面的生产者（register / cancel / reclaim /
//! close / per-worker 停信标）必须经 [`wake_all`]：持 wake_gate →
//! `wake_generation` +1（SeqCst）→ 同锁内 `signal.notify_all()` → 解锁。
//! 全仓禁止绕过 gate 的裸 `shared.signal.notify_*`（白名单 = wake_all 内部
//! 一处；SettleGate 的自有 cv 不在此列）。例外登记：外部 `tick()` 点火不
//! 通知——点火前提 `deadline <= now` 保证 worker 最迟在自身锚点醒来重算
//! （「按锚准时醒」，非陈旧锚睡满）。
//! ★ 非堆顶取消同样全量通知（过度通知保留）：过滤语义合法（非锚失效）但
//!   O(1) 锁外判别不可达（需 state 锁违反 #109，或锚索引成本/反例未闭合），
//!   过度通知在安全侧，代价计入 gate 竞争面实测。
//! worker 每轮固定序：① `wake_generation` 快照（SeqCst，先于一切调度状态
//! 读取——SeqCst 承重，降级在弱序平台丢醒）→ ② 锚相（state 锁内墓碑弹出 +
//! 堆顶 PENDING 确认；析构与 Clock 均在锁外）→ ③ gate 内 equality 复检
//! （≠ 快照 ⇒ 回主循环，禁 wait）→ ④ 相等 ⇒ `signal.wait_timeout(gate, …)`
//! / `signal.wait(gate)` 原子放锁入睡。醒来（通知/超时/虚假）一律回 ①
//! 全量重采样。
//! 锁序：`wake_gate` 与 `state` 锁零嵌套——任何线程任一时刻至多持一把；
//! gate 临界区白名单 = 代数递增 + notify_all，无 heap / 回调 / Clock / 析构
//! / telemetry。generation 为 u64、只做相等比较、永不归零：回绕需在单个
//! snap→复检窗口（µs 级）内连续 2^64 次 gate 串行递增（物理不可达，
//! 满速 10^9/s 需约 584 年）。
//! ★ 复杂度分账：取消同步路径 = CAS + cancel_epoch RMW + gate 锁对 + gen
//!   RMW + notify，全 O(1)；通知传播 = notify_all 一次，唤醒数 =
//!   O(waiters)（内核侧，临界区外，与既有形态同）；gate 等待最坏受白名单
//!   临界区时长上界约束，实测归预注册 gate-wait 面。
//! 取消路径：TaskCell CAS 为唯一线性化点，不取 state 锁、不做 O(n) 堆操作
//! （#109/#123 原样）；唤醒走 wake_gate（#52 修订文本见 issue，待维护者
//! 批准后生效）。
```

### C.4 复杂度分账表（裁决 §四格式；= §5.7 表全文，diff 附件形态）【待维护者确认】

取消提交 / 通知路径 / 锁竞争 / 尾延迟**分别记账**：

- **取消提交**：CAS（线性化点）+ `cancel_epoch` RMW = O(1) 原子操作；
- **通知路径**：gate 锁对 + gen RMW + notify_all = O(1)；唤醒数 O(waiters)（内核侧 CS 外，如实记，与今日形态同）；
- **锁竞争**：gate 由全部 5 类生产者共享 = 残余串行化面，白名单有界；分账替代原「state 锁串行化热路径」担忧（#52 评审理由同步句）；
- **尾延迟**：cancel 返回延迟上界 = 前序 gate CS 时长（白名单 2 op，量级先验亚 µs，实测归预注册）；producer 在 CS 内被调度停顿的窗 = 等待者睡到锚超时的上界（正确性兜底=醒后复检重采样，迟到有界）。
- 表体：见 §5.7（五路径 × 平均/摊销/最坏），diff 草案引用不重复。

### C.5 墓碑记账与 wake protocol 分离声明【待维护者确认】

`cancel_epoch`/`scanned_epoch`（#123 清扫记账：扫描触发面）与 `wake_generation`（唤醒协议：锚失效可见性）**分立字段、分立语义、互不合并**——合并会把「清扫触发面」与「唤醒协议」耦合（扫一枪唤醒账、醒一枪清扫账，变异面互相污染）；两者均为 u64 单调永不归零但用途分账。#109 的 tombstone accounting 条款不因 Y 改动。

### C.6 DAR 修订（G29 — Scheduler 域，票 #305 关联设计评审条目）【待维护者确认】

- D10（共享 condvar、worker 数典型 1、虚假唤醒放大可接受）：增补句——gate 化后等待端 mutex 为 wake_gate，放大口径与「worker 数典型 1」前提**保持原样**；per-worker condvar 仍不做（同裁决口径：不到可测成本）。
- D2（cancel 线性化点）：增补句——唤醒交接走 wake_all（gate-only），线性化点仍为 TaskCell CAS，#109 新增句见 §C.2。
- DAR 台账定位：G29 条目见 2026-12-16 设计评审批次台账（PM 本地留存，d-std-ext-2 分片）；条目号与正文同步归维护者拍板后执行。

---

## 6. 风险、证伪、开放问题与 UNVERIFIED 汇总

**风险与证伪条件**：
1. 本单主结论是「优化后形态 = 现协议 + 布局/纪律强化」（四处优化判不可加）——**证伪条件**：预注册 gate-wait 面实测 gate 等待使任一主判定指标 REGRESSED ≥MDE ⇒ 重开 G1 分片评估（新预注册修订版 §0.1）；
2. cache-line 隔离义务若实现遗漏，竞争读数可能出现「无从归因的放大」——实现 PR 必须附字段布局审计；
3. 「非堆顶取消全量通知」在 cancel-heavy 负载是 gate 最高频客——若 PC1/C10 实测把它顶成主回退源，重新评估的出口仍是 §4.4（判别不可达），届时讨论对象只能是合同层（#109 修订扩权），不是实现层。

**UNVERIFIED 汇总（诚实纪律兑付，禁写「已证明」）**：
- O-3b 复检降级 Relaxed 的 HB 链论证——我方推演，未经审计对抗复核；
- gen++ 外移 / notify 外移（锁外）两形态的安全性推演——同上；
- M-Y8（弱序平台）本地 x86 不可复现——判别归弱序 CI/loom 替代面，替代证明边界已登记；
- 旧实现「确定性必现」不可达——以历史 flake 证据 + 变异等价判别替代（§A.3）；
- 全部 ns/量级数字为先验论证非测量（本单禁采数）——实测归已冻结预注册单。

**开放问题（维持维护者拍板）**：
- D-4：close/reclaim 通知前置 vs 现状位（两序均正确）；
- D-3：#109「任何 mutex vs state/heap mutex」逐字解释基线；
- G1 的 S 动态扩缩不支持是否可接受（若未来采分片）。
