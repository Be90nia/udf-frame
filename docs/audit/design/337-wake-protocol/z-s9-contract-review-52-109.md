# 独立规范补充提案：`#52/#109` 合同差异逐条审阅与独立决策记录（对应 §9.1–§9.4）

- **文档状态**：`APPROVED`（维护者 2026-12-24 逐项显式批准 CD-1～CD-4 生效；批准记录与证据见本文件 §6）—— 本文件为已生效的独立合同决策记录（原提案审批流程已闭合）。
- **修订依据**：维护者 2026-12-23 03:57Z #337 长评 B 节、03:59Z 英文修订稿 §4–§6、PR #338 review（04:00:47Z）第 4–5 项及 **05:36:11Z follow-up review**。05:36 review 对「拆批 CD-1/CD-2、独立合同决策记录、显式 `UNVERIFIED` 标签」表示方向性接受；其 1–4 项具体代码补丁/措辞修订落在 `z-s12` 与 `z-337-design-closure` 两文件，本文件的 CD-1/CD-2 合同实质条款不变，仅版本号随三件套对齐为 v3。
- **硬边界**：不改动已关闭 issue `#52`、`#109` 的正文；不修改 `z-canonical.md` 或任何冻结 `SHA256SUMS*`。获批后的合同 delta 记录于**独立补充规范文件**并附显式生效版本号（本文第 2 节 `生效版本` 字段，批准前保持 `未指定`）。
- **五道门禁分离**：见第 5 节。既有 CI / mutation 全绿仅为当前实现的正确性证据，不代表合同修订获批或性能非劣成立。

---

## 1. 合同审阅基准（维护者 03:57 B 节与英文修订稿已认可此方向）

### 1.1 审阅基准三元组（防拿已作废草案误审）

1. **现行冻结正典 `z-canonical.md` 第 9 章（§9.1–§9.4，`:1266–1389`）与 §7.7（L1/L2/L3 panic 分层）**；
2. **原票正本**：GitHub issue `#52` `Proposed design` 与 `#109` `Required design` / `Non-goals` **原票正文**（本审阅期间不修改其正文）；
3. **PR #338 当前 rustdoc**：commit `3400817`（`543963e` 生产代码与 `3400817` 完全相同，以下行号均对应该代码状态）。

### 1.2 明确排除作审阅基准的历史草案（`INDEX.md` 标 `SUPERSEDED`，正典第 4 行亦声明全部 `z-r5*`/`z-r54-*` 增量并入第 9 章后作废）

`z-r52-contract-amendment.md`（及 `z-r52-prereg-supplement.md`、`unified-prereg-r4` 之外的旧增补）中以下 3 类旧条款已被现行 `z-canonical.md` 明文取代，**不得**用来要求 rustdoc 恢复它们：

1. **`BACKUP_ARM_CAP` 空堆周期哨兵**：`z-canonical.md` `:1297` 明写「不含任何空堆周期常量或墙钟上界公式」，`:1378` 与第 3 章 R2（空堆无限 `park()`，零周期醒）废除旧周期臂；对应指标 M-R52-1 (`:1327`) 判据已改为「空堆零周期醒密度，>0 即红」。
2. **`B_duo` / `B_obs` 墙钟硬上界公式**：`:1388` 明写「原 B_duo 墙钟公式与空堆周期常量条目删除」，由 §9.1 修订 1-2 的**四句式结构合同 + 实测 SLO**（非公式硬墙钟上界）取代。
3. **孤立简写「Timer Owner（恒武装）」**：`:1278` 完整合同句为「恒武装或处于有界转换」；owner 执行 callback 时 `owner_armed = false`（Busy 态，由 backup 承接观察臂）。PR rustdoc `:29–31` 按「Busy 时由 backup 承接」表述属精确对应正典。

---

## 2. 四项独立决策记录（CD-1～CD-4：拆清边界，不打包批准）

> **批准规则**：CD-1 与 CD-2 是**两项独立的实质合同变更**，须分别单独批准或拒绝；CD-3 与 CD-4 同样属于**独立决策项**——**CD-1、CD-2、CD-3、CD-4 四项无一例外**，维护者必须逐项给出显式 `APPROVE / REJECT / MODIFY` 结论后，各决策才生效（`MODIFY` 还须对修订后文本重新显式确认）。**任何一项均不随整体提案批准自动生效**；CD-4 的「方向获维护者方向性知悉/认可」只是方向性表态记录，不等于 `APPROVE`，也不使 CD-4 提前生效。

### 2.1 决策 CD-1：`cancel` 锁面变更（zero-lock / lock-free → CAS/epoch 锁外 + 1 次 Wake Gate mutex）

- **决策 ID / 状态**：`CD-1` —— **`APPROVED`（维护者 2026-12-24 单独显式 `APPROVE`，见 §6）**
- **生效版本**：`未指定`（批准时由维护者填入对应 crate 生效版本号/tag；回填后状态改为 `APPROVED` 并记录批准评论链接）

| 审阅要素 | 内容 |
|---|---|
| **旧承诺（原票正文逐字锚点）** | #52 `Proposed design`：取消在锁外 CAS 提交，「O(1)（lock-free 原子操作）……不扫堆，也不获取调度器的 State 锁」，评审理由强调防热路径锁串行化变体。`canonical` §9.1 修订 1-1（`:1272–1274`）与 #109 `Non-goals` 写明原承诺 zero-lock / lock-free cancel（仅排除「为多减墓碑加锁取堆」等非目标，不许可新增热路径锁串行化）。 |
| **新承诺（拟修订文本）** | `TaskHandle::cancel` 的**任务退役线性化**仍为 O(1) 锁外原子操作（不取 `State` 锁、不扫堆、不摘堆节点）；但 CAS 获胜后，在通知阶段额外获取**至多 1 次 Wake Gate `Mutex`**（在锁内仅做 `generation` checked 递增与 ≤2 次定向 `thread::unpark`，Gate 内零分配、零用户捕获 `Drop`、不执行回调、不取 State 锁）。因此 **`cancel` 整体不再 lock-free，也不再 zero-lock**。 |
| **线性化点 vs 通知完成点** | - **任务取消线性化点**：`cancel_inner`（`:1539`）中 `shared.retire(&self.cell, CANCELLED)` 内部对 `cell.state` 的 CAS `PENDING → CANCELLED`（`:1547` 调 `:796–801`）成功时刻。**自此刻起，该任务在逻辑上已取消**（后续 `fire` 锁内可见 `CANCELLED` 即跳过执行，重复 `cancel` 的 CAS 失败）。<br>- **通知完成点**：`notify_four_sites(&shared)`（`:1554` 调用，函数体 `:1926–1940`）正常返回、Gate guard `g` 已析构释放之时。<br>- **先后关系与返回语义**：`cancel_epoch.fetch_add(1, SeqCst)`（`:1552`）与 `notify_four_sites` 均严格在 CAS 之后发生。`cancel()` 返回 `true` 表示「CAS 线性化成功 **且** 通知已派发（Gate 已退出、unpark 已发出）」，**绝不表示**目标 worker 已完成唤醒重检或已退出回调。若 CAS 失败（`won == false`，含重复取消、已到期/已点火、close 已退役）则跳过 `:1552` 与 `:1554`，不推进 `cancel_epoch`、不取 Gate、不发 unpark（幂等无放大）。`Weak<Scheduler>` 升级失败分支（`:1558–1564`）说明 `Scheduler` 及其所有 worker（worker 闭包持 `Arc<Scheduler>`，`:1474`）均已释放，无任何 worker 可通知，直接只做 CAS。 |
| **兼容影响** | - **行为正确性兼容**：原「取消已触发且未开始执行的任务 ⇒ 回调不执行」语义不变（线性化点仍是锁外 CAS）。<br>- **进度保证兼容（实质变化）**：调用方若依赖「其他线程持锁或停摆时 `cancel` 仍保证无锁完成（lock-free 系统级进度）」会受影响——新实现会在 Gate 竞争时短暂阻塞在 OS mutex 上。<br>- **有界性**：正常路径 Gate CS 内无分配、无用户代码，临界区极短（`generation++` + ≤2 unpark）；但在容量增长安装并发时，cancel 线程**获取 Gate 前的排队等待**可能叠加一次 `append` 的 `O(当前 waiter 数)` 安装临界区（见 `z-s12-gate-capacity-supplement.md` §3.3 预注册尾延迟判据）。 |
| **新增锁/唤醒成本（结构账，非实测数字）** | 每次成功取消新增：1 次 `Mutex` lock + 1 次 unlock（无竞争时为原子 CAS 快路径，有竞争时为 OS 阻塞/唤醒）；Gate 内 1 次普通字段递增；≤2 次 `Thread::unpark` 调用（在存在非 self owner/backup 时触发底层唤醒系统调用；`unpark` 在未睡眠目标上只写 token 不触发系统调用，具体取决于 OS 与 worker 当前 park 状态）。对比基线（旧 Condvar `notify_all` 广播唤醒），Z 为 ≤2 定向唤醒、至多 2 个目标被唤醒（不做全员唤醒）。正式延迟增量由 `M-R52-4`（`:1330`）按 D-Z2 非劣门验证（未测）。 |
| **回退/拒绝后果** | 若维护者拒绝 CD-1，候选 Z 无法在不引入其它唤醒原语的情况下同时满足「不持 State 锁 + 单锁协调 owner/backup 唤醒」。#337 三方案对照（`z-337-design-closure-supplement.md` D 节）已给出替代方案 1/3 的可行性结论供维护者整体裁决。 |

### 2.2 决策 CD-2：通知触发超集（仅最早 deadline 取消才醒 → 每次成功取消都通知）

- **决策 ID / 状态**：`CD-2` —— **`APPROVED`（维护者 2026-12-24 单独显式 `APPROVE`，不与 CD-1 捆绑，见 §6）**
- **生效版本**：`未指定`（批准时回填）

| 审阅要素 | 内容 |
|---|---|
| **旧承诺** | `#52` 原票 `Proposed design` 明文条件：「If cancellation removes the current earliest deadline, wake the worker」（仅当取消移除当前最早 deadline 时唤醒 worker）。 |
| **新承诺** | 按 `canonical` §9.1 修订 1-1（`:1272`）的四站点同构通知规则，**任何一次 CAS 赢家取消**（不限于被取消任务是否为堆顶最早 deadline）都执行 `notify_four_sites`：Gate 内 `generation++` + ≤2 定向 `unpark`（带 self-exclusion）。 |
| **触发点与完成点** | 线性化点同 CD-1（`:1547` CAS）；通知完成点同 CD-1（`:1554` 返回且 Gate guard 释放）。超集通知不会取消后续承诺，只增加一次无害的观察臂重检：收到非必要的 wake/token 后 worker 走协议统一出口——返回值为三源之一，协议相位恒置 `discharged`，强制回 H2 重新锁内读 State 锚（不携旧锚再入睡）。 |
| **兼容影响** | - 对外可观察的回调点火语义不变化（不会被多醒触发额外回调，callback 只在 deadline 到期且 State 重验证后执行一次）。<br>- 可观测副作用扩大：对非最早 deadline 的取消（例如取消一个远在未来 1 小时的周期任务），`worker_passes` 或观察线程唤醒计数可能出现 **+1**（若该 worker 正处于 `park` 且被定向 unpark 命中），属于一次良性虚假唤醒。**已有行为合同审查点**：如果外部测试用「非最早任务取消 ⇒ parked worker 醒次数必须严格不变」作断言，将与新超集冲突——rustdoc 必须写明「取消成功可唤醒观察臂重检（不保证无虚假唤醒）」。 |
| **额外唤醒与锁竞争成本（结构量化）** | 设一次非最早取消原本不必唤醒（因为被取消的不是最早 deadline 时，worker 当前睡眠时间依然 ≤ 原最早 deadline）：在新规则下它仍会产生：<br>① 取消线程侧：1 次 Gate 互斥锁获取与释放（若 worker 正在 H2/H3 锁内重检，可能与它发生一次锁竞争）；<br>② 至多 2 次 `Thread::unpark`（owner 与 backup 两路受 self-exclusion 影响，外部取消时 `self_id = None` ⇒ 当前在场的 owner/backup 若处于可 unpark 态均可各收到 1 次 unpark）；<br>③ 被唤醒 worker 侧：每多醒 1 次，执行 1 次 LP-1 状态读取（Gate 内或锁外原子读，视分派点）+ 1 次 H2 State 锁重读堆顶（O(1) 检查）+ 1 次重新计算锚并进入 park。即使不计系统调用时间，结构成本上限为 **每次成功取消至多 2 次额外 worker 循环重检**（M-R52-2 结构账 ≤2 unpark/事件）。真实延迟/吞吐增量未测（`UNVERIFIED`，纳入 §3.3 与 `M-R52-4` 预注册）。 |
| **与 CD-1 的独立性说明（工程后果诚实披露）** | 两者在决策上独立：理论上「保留 Gate 锁通知（CD-1），但仅在取消的恰是当前最早 deadline 时通知（拒绝 CD-2）」是可实现的代码形态——但那需要在 CAS 赢后判断「该取消任务是否为取消前堆顶最早 deadline」：CAS 赢后该任务已是 `CANCELLED` 墓碑，若要精确知道它是否为当前锚，需在通知时读一次堆顶（取 State 锁）或对比原锚缓存（引入新的竞态窗口：并发取消两个任务时谁负责唤醒）。Z 采用「取消成功恒通知」正是为避免为判断「是否最早」而引入额外堆锁/读序（正典 §9.1 修订 1-1 设计动机）。此说明供维护者在拒绝 CD-2 时知悉将触发的实现调整成本。 |

### 2.3 决策 CD-3：`#52`/`panic_count` L3 panic 合同 rustdoc 从「过渡态」改「实现态」

- **决策 ID / 状态**：`CD-3` —— **`APPROVED`（维护者 2026-12-24 核验源码 L3 实现与三层测试证据后单独显式 `APPROVE`，见 §6）**
- **生效版本**：`未指定`

| 审阅要素 | 内容 |
|---|---|
| **过渡态 vs 实现态** | `z-canonical.md` §9.3 表 3-7 写于 L3 编码前，原文要求「声明 L3 未实现前 loop-step panic 裸 unwind 现状」；本 PR 已完整实现 L3（worker 循环步外层 `catch_unwind` 覆盖 LP-1..H5 全框架段，排除 `fire` 回调 L1 段与 L2 已兜底的 `fire` 段以免重复计数），故 rustdoc 描述最终实现态：命中 L3 → 不增 `panic_count` → 先经 `p6_prime_l3_safe`（在锁毒化 `into_inner` 恢复 + 禁 assert 纯布尔自洽校验下清 self 槽位、owner 退位 pop 继任并置 `owner_armed=false`、E3 重选）死前交接 → `resume_unwind` 原 payload（`WorkerHandle::join` 原样重抛）；若交接 handler 内部二次 panic 或自洽校验返回 false，则 `run_p6_prime_safe`（`:2130–2140`）显式 `std::process::abort()` fail-stop。 |
| **L1/L2/L3 零重叠边界源码锚点** | L1：回调内部 `catch_unwind` 捕获并计入 `panic_count`；L2：`fire` 驱动段 `catch_unwind`（`:2788–2792` 邻域，重臂 Clock 等 `fire` 内部框架 panic）命中后 `panic_count` +1、执行 P6′ 交接后该 worker 正常 `return`（`join` 为 `Ok`）；L3：包住除 `fire` 外其余 loop-step 步骤的外层 `catch_unwind`（如 reclaim 清扫、堆顶锚计算、H5 等），不增 `panic_count`，交接后 `resume_unwind`。 |
| **独立测试证据（既有已实现并通过 CI 的测试，非文档自证）** | 1. `t_z8b_l2_fire_panic_counted_and_p6_handoff`（`:5665`）：L2 重臂 Clock panic → `panic_count` +1、P6′ 交接、`join` 为 `Ok`、继任继续服务。<br>2. `t_z8b_l3_six_grid_and_gate_poison`（`:5748–5756`）：L3 三故障站点（`1` reclaim、`2` clock、`3` anchor）× 2 毒化模式（`0` 无锁毒化、`1` 锁毒化）共 6 格 + 第 4 格（site 4 = Gate CS 故障毒化）共 7 个 `run_l3_fault_case` 子用例全量执行。<br>3. 独立命名 L3 用例：`z_l3_reclaim_lock_free_fault_handoffs_and_rethrows`（`:4571`）、`z_l3_reclaim_lock_held_state_poison_recovers_and_handoffs`（`:4576`）、`z_l3_next_pending_deadline_backup_fault_e3_recovers`（`:4581`）、`z_l3_gate_cs_fault_gate_poison_into_inner_recovers`（`:4586`）；另容量新路径 L3 用例 `z_cap_7_reserve_capacity_overflow_l3_handoff_original_payload`（`:7854`）验证 Gate 外静态字面量 panic 经 L3 交接后原 payload 重抛。<br>4. 直调自洽单测 `t_p6_prime_synchronous_successor_invariants`（`:6024`）。 |
| **诚实边界（未验证项）** | `run_p6_prime_safe` 中「handler 二次 panic 或 `ok == false` ⇒ `std::process::abort()`」的进程终止分支**无法在本进程单测中断言**（abort 直接终止测试进程）；该分支目前只有代码路径审查，无独立子进程（subprocess）断言测试 ⇒ 在终态矩阵中标 **`UNVERIFIED`（可补 OS 子进程测试：spawn 子进程注入故障，父进程断言退出码为异常终止信号/非零码）**，绝不写成已测 PASS。 |

### 2.4 决策 CD-4：审阅基准为 canonical 第 9 章；不改历史 issue 正文；生效版本可追踪

- **决策 ID / 状态**：`CD-4` —— `APPROVED`（维护者 2026-12-24 在明确批准事件中单独显式 `APPROVE`；审批记录见本文件 §6）
- **规则**：
  1. 以现行 `z-canonical.md` 第 9 章（§9.1–9.4）与 §7.7 为合同正本；`SUPERSEDED` 的 `z-r52-contract-amendment.md` 等历史草案不作现行依据（见 §1.2）。
  2. `#52`、`#109` GitHub 历史 issue 正文**永不静默改写**；获批的合同 delta 以本独立补充文件（及其中记录的生效版本号）为唯一追踪载体。
  3. 维护者批准记录（评论 URL / ID + 批准结论）与生效版本号回填到本文件第 6 节，并生成**单独的已批准快照哈希清单**（不覆盖历史冻结 `SHA256SUMS*`）。

---

## 3. `cancel` 与 `close` / `stop` / `worker exit` / `owner-backup` 转换的交错矩阵（补 B 节末尾要求）

### 3.1 代码级安全事实（所有结论基于源码核实，附行号）

1. **取消提交与 Gate 通知解耦**：`cancel_inner`（`:1539–1566`）在 State 锁外完成 CAS（`:1547`）、`cancel_epoch` 递增（`:1552`）、再进入 `notify_four_sites`（`:1554`）。CAS 与通知之间**不持有任何锁**。
2. **Gate 槽位在锁内一致维护（无悬空 `&WorkerNode`、无已退出观察者在槽）**：
   - `notify_four_sites`（`:1926–1940`）在 `g` 存活期间读 `g.timer_owner` 与 `g.backup` 并立即调用 `unpark_node`（`:1930–1939`）。槽位读取与 `unpark` 之间不会释放 Gate 锁，因此另一线程不可能在「读完槽位、还没 unpark」之间清掉该角色或让节点析构（局部变量 `owner: &Arc<WorkerNode>` / `b: &Arc<WorkerNode>` 在 `g` 作用域内借用，Gate 互斥保证该 `Arc` 不被并发 drop）。
   - `unpark_node`（`:1886–1893`）：仅做 `node.unpark_count.fetch_add`（测试面）+ `if let Some(h) = node.handle.get() { h.unpark(); }`，其中 `node.handle` 为 `OnceLock<Thread>`（线程启动后发布，`:1890` `get()` 未发布或已终止均安全），**不 clone `Arc`、不分配内存、不取任何锁、不执行用户代码**。
   - `thread::Thread::unpark()`（std 公开契约）：对已经终止的线程调用同样安全（只更新该 `Thread` 内部的 unparker 状态或内核唤醒字，绝不解引用已回收的线程栈），因此即便被 unpark 的线程在极窄窗口已退出，也无内存安全风险（且若它已从 Gate 槽摘除，连这次冗余 unpark 都不会发给它）。
3. **关闭（P5′）后槽位已清空**：`close()` 第一段在 Gate CS（`:1279–1292`）内执行 `g.closed_g = true`、`g.timer_owner.take()`（使 `timer_owner = None`）、`while let Some(w) = g.waiters.pop()` 清空全部 waiter 并置 `wait_slot = SLOT_NONE`、`g.backup = None`、`g.owner_armed = false`。因此**在 P5′ Gate 段完成之后进入 `notify_four_sites` 的 cancel 一定看到 `timer_owner == None && backup == None`** ⇒ 只递增 `generation`（若 C1 政策落地则 checked），**不 unpark 任何已退出/已关闸的观察者**。注意 `close()` 第二段（State 清堆，`:1293–1315`）在 Gate 释放后执行，窗口见矩阵第 2 行。
4. **P4′ `stop` 与 E3 同锁内完成**：`stop_worker_node` 在单个 Gate CS 内置停信标、摘 `waiters` 槽、若移除对象是 owner 或 backup 则同锁重算/重选并 unpark 目标节点（rustdoc `:1641–1649`，实现 `:1944–1955` 邻域）。`notify_four_sites` 与 P4′ 互斥，因此 cancel 读到的 `g.timer_owner`/`g.backup` 总是**某一互斥时刻的合法角色持有者**，绝不会读到已被 P4′ 摘除却仍留在槽里的旧节点引用。

### 3.2 交错矩阵（CAS 前 / 后，Gate 获取前 / 后 × close / stop / worker exit / owner-backup 转换）

状态标记口径（严格对应维护者「不得把未覆盖格标 PASS」要求）：
- **`CODE-VERIFIED`（代码不变量已推演核实，既有测试部分覆盖，已注明覆盖度）**：源码机制确定成立，但矩阵格子未必有「100% 用停靠闸精确卡在 CAS 与 Gate 之间」的专用判别测试——**未配专用确定性测试的格子单独在「测试映射」列标 `UNVERIFIED`（待补确定性测试）**，绝不混同。
- 测试名后 `(既有)` = 源码中存在且当前 CI 已绿；`(拟补)` = 本轮提出精确步骤但尚未实施（故该具体交错路径为 `UNVERIFIED`）。

| # | 交错场景（事件时序） | 协议后果与安全性分析（逐格代码推演） | 既有测试覆盖与未验证格诚实标注 |
|---|---|---|---|
| 1 | **CAS 赢之前** `close()` 已完成 State 段（`s.closed = true` 且堆已 drain 标 CANCELLED） | CAS 失败（`won = false`）：任务已被 close 的 `retire`（`:1312`）标为 `CANCELLED`。`cancel_inner` 直接返回 `false`（`cancelled=false`），不增 `cancel_epoch`、不进 `notify_four_sites`、零 unpark。无遗留引用、无唤醒副作用。 | 既有：`t_z9_close_broadcast_with_inflight_callback`（`:5139`，验证 close 后全部未到期句柄为 CANCELLED）覆盖 close 后取消语义；`z_cap_4_revalidation_stop_and_close_during_prep`（`:7588`）覆盖 closed_g 后重验证。**无专门卡 CAS 前微秒窗的测试**（靠 CAS 原子互斥保证，无需特殊窗口测试即可证明：原子状态机性质）。 |
| 2 | **CAS 赢之后、`notify_four_sites` 获取 Gate 之前**，插入 `close()` P5′ 完整两段（Gate 段 + State 段） | `close` 的 CAS `retire`（`:1312`）对该任务 CAS 失败（因已被 cancel 先赢），`live` 只减一次（#58 恰好一次额度，`retire` `:797–803` 保护）。cancel 随后进入 `notify_four_sites`：Gate 内 `closed_g == true` 且 `timer_owner == None`、`backup == None` ⇒ `g` 正常锁入/解锁，**0 次 unpark**（不打扰已 close 退出的 worker，不遗留引用），`cancel()` 返回 `true`。该任务 `TaskCell.state` 已是 `CANCELLED`（cancel 先 CAS 赢），close 不会改写它为其它值，无回调会被触发。 | 既有：`z_cancel_epoch_and_gate_generation_independent`（`:4401`）验证 epoch 与 generation 独立推进。**精确的「CAS 赢后 → notify Gate 前」窗口由无停靠点的几行顺序代码隔开，当前无在该精确两点之间停靠的专用测试 ⇒ 该精确窗口路径标记 `UNVERIFIED`（拟补确定性测试 `z_cancel_win_then_close_before_gate_test` 见 §3.3）**。注：`close()` 后 Scheduler 共享的 `Arc<Shared>` 仍由 `TaskHandle` 与调用栈持有，生命周期无 UAF。 |
| 3 | **CAS 赢之后、`notify_four_sites` Gate 获取前**，插入 `close()` 的 **Gate 段已完成**但 **State 段尚未执行**（`closed_g = true`、`s.closed = false`） | cancel 的 `notify_four_sites` 与 `close` 的 Gate 段互斥：若 `close` Gate 段先完成，则 cancel 进入时 owner/backup 槽已清空 ⇒ 0 unpark。随后 `close` 进入 State 段把该任务一并 drain 标 `CANCELLED`（`retire` 第二次 CAS 失败、不重复减 `live`）。`cancel` 返回 `true` 且任务未点火。 | 既有 `t_z9` 只验证整体 close 收敛，未在 P5′ Gate 段与 State 段之间精确注入 cancel（`close` 两段之间当前无测试停靠闸）⇒ **该精确两锁间路径标记 `UNVERIFIED`（代码推演 `CODE-VERIFIED`）**。 |
| 4 | `cancel` CAS 赢 + `cancel_epoch++` 之后，`notify_four_sites` 获取 Gate **期间**，目标 `owner` 线程正在执行 `WorkerHandle` drop（P4′ `stop`）或正常退出（P6′ 退位） | 互斥锁串行化两种线性顺序：<br>(a) P4′/P6′ 先拿 Gate：节点从 `timer_owner`（P4′）或完成继任移交（P6′）后释放 Gate；cancel 后拿 Gate 读到的是**新的合法 `timer_owner`**（或 `None`），对当前合法持有者 unpark，已退位的旧 owner 不会被 cancel 唤醒去守新任务。<br>(b) cancel 先拿 Gate：cancel 对当前旧 owner 发一次无害 `unpark`（旧 owner 醒来读到自己的 `stop`/`owner` 状态后按 P4′/P6′ 正常走退出交接）；随后 P4′/P6′ 再完成摘除/交接。 | 既有：`t_z8_owner_exit_race_register_and_close`（`:5069`）覆盖 owner exit 与并发注册/close 竞态；`z_e1_unique_backup_and_e3_reelects_on_stop`（`:4006`）覆盖 P4′ stop 后角色唯一。**针对「cancel CAS 已完成、卡在 `notify_four_sites` Gate 锁前」与 P4′ 精确对撞的停靠测试未写 ⇒ 精确窗 `UNVERIFIED`（拟补测试见 §3.3）**。 |
| 5 | cancel 在 **CAS 赢后、通知完成前**，目标 `backup` 正处于 H1–H5 转换窗（例如 H2 已读 State 旧锚 `d_b` 尚未进 H3，或 H5 已睡将醒） | - 若通知发生在 backup H3 之前：`generation` 已递增（`notify_four_sites` 严格先递增 generation 再 unpark），H3 校验 `generation == g0` 失配 ⇒ H3 放弃提交旧 `d_b`、回 H2 重读 State 新锚（被 cancel 的任务已 `CANCELLED` 不再作为新锚提交）。<br>- 若通知发生在 H3 提交之后/H5 入睡前后：定向 unpark 预存 token 或唤醒睡眠，`discharged` 三相恒回 H2 重读（**不携旧锚再入睡**，`canonical` §3/§4 核心不变量）。 | 既有直接证据：`t_zb6_h3_recheck_abandons_stale_db`（`:5761`，覆盖 H3 检测到 `generation` 推进后弃旧 `d_b` 回 H2 读新锚）；`z_force_spurious_discharge_and_h2_recheck_ledger`（`:4241`，覆盖三源统一回 H2）；`t_zb6` 84 格（主套件）覆盖多角色臂生命周期。**cancel 特定的 H1/H2/H3 窗口已由 `T-ZB6` 覆盖一部分，若要求「全部由 cancel 触发而非 register 触发」则非最早锚 cancel 触发的 H3 弃旧格未见专门断言 ⇒ 标 `UNVERIFIED`（拟补测试见 §3.3）**。 |
| 6 | `cancel` 与 `fire`（已弹堆，尚未过 `:1128` 状态读或已过 `:1128` 进入回调执行） | `Once` 分支的 `fire` 结构（`:1126–1159`）：先从堆弹出，再在 `:1128` 读 `state != PENDING`（已非 PENDING 则静默丢弃返回 `false`），若仍为 PENDING 则 `:1139` 取走 `FnOnce` 并锁外执行回调，**回调完成后才 `:1153` `retire(DONE)`**。由此按原子读写序分三种精确交错：<br>① cancel 的 CAS 在 `:1128` 读之前赢：`state` 变为 `CANCELLED` ⇒ `fire` 在 `:1128` 读到非 PENDING 直接跳过回调、返回 `false`；取消方 `retire` 已释放一次 `live`（`:802`）。<br>② cancel 落在「`:1128` 读之后 → `:1153` `retire(DONE)` 之前」的检查-执行窗：因 `state` 在此期间仍是 `PENDING`，cancel 的 CAS **仍然赢**（返回 `true`、增 `cancel_epoch`、发 Gate 通知、释放一次 `live`），已提交回调按文档化语义**照跑恰好一次（cancel 不是中断）**；随后 `fire` 在 `:1153` 的 `retire(DONE)` CAS 失败，**不会重复释放 `live`**。<br>③ `fire` 的 `retire(DONE)` 先赢：此后 cancel 的 CAS 失败返回 `false`，不推进 epoch、不发 unpark。<br>并发两个 cancel 之间则严格由 `cell.state` CAS（`:799`）单赢家决定：首取消赢者返回 `true` 且仅一次推进 epoch/通知，后续幂等取消返回 `false` 且**不**通知。 | 既有测试精确覆盖：<br>- `tests/g29_worker_concurrency.rs:183` `cancel_in_check_execute_window_returns_true_and_commits_single_callback`（专门卡 ② 窗：回调持闸阻塞时用 `handle.cancel()` 断言返回 `true`、二次 `cancel()` 返回 `false`、放行后回调完成恰 1 次、后续新任务照常点火、`panic_count == 0`）；<br>- `tests/g29_worker_concurrency.rs:112` `two_workers_fire_concurrently_exactly_once`（多 worker 同时抢同一到期任务时恰好执行一次）。<br>①②③ 分支结果由原子 load/CAS 顺序完全决定，② 窗已由上述专用测试覆盖。 |

### 3.3 拟补的确定性交错测试设计（纯正确性测试、停靠点位于锁外/指定原子点，严禁在 Gate CS 内阻塞等待）

1. **`z_cancel_win_close_gate_done_before_state_drain`**（覆盖矩阵第 3 行精确窗）：
   - **零产品代码注入的做法（只用测试内对私有 `shared` 字段的直接访问）**：主线程先持有 `State` 锁（`let _s = lock(&sched.shared.state)`，测试内可直接访问 `shared.state`）→ 线程 T_close 调用 `close()`：它先完成 Gate 段（设 `closed_g=true`、清 owner/backup 槽），随后阻塞在获取 State 锁上（不持任何锁，只等 State）；主线程短锁读 Gate 确认 `closed_g == true && timer_owner.is_none() && backup.is_none()` 后立即释放 Gate → 主线程调用 `h.cancel()`（完整走完 CAS 赢 + `notify_four_sites`）→ 断言 `cancel` 有界返回 `true`、无 deadlock、`TaskCell.state` 已为 `CANCELLED` → 释放主线程的 State 锁 → `join` T_close → 断言所有在册任务均未执行回调、`close` 幂等正常返回。
   - **优点**：完全不用改产品代码（测试模块本就可直接访问 `shared.state`/`shared.gate` 私有字段），若下一轮获准加测试可独立提交。
2. **`z_cancel_win_notify_gate_window_with_worker_stop`（覆盖矩阵第 4 行）**：
   - 利用 `lock_gate` 互斥性：主线程持有 Gate 锁期间，让 T_cancel 完成 CAS 赢并阻塞在 `notify_four_sites` 的 `gate.lock()` 上（主线程可读取任务的 `TaskCell.state == CANCELLED` 证明 CAS 已赢、通知未完成——**直接验证「CAS 线性化点 ≠ 通知完成点」的确定性观测量**！）→ 在另一线程执行 `WorkerHandle::drop`（也会等待 Gate）→ 释放主线程 Gate 锁，T_cancel 与 stop 交错完成 → 断言：任务未执行、cancel 返回 true、所有 worker 正常退出、owner/backup 角色槽合法无残留引用。此测试同样**无需改产品代码**。
3. **`z_cancel_non_earliest_h3_abandons_via_generation`（覆盖 CD-2 与矩阵第 5 行的 H3 判别）**：
   - 目标 worker B 为 backup，H2 读到远锚 `d_b` 后停在测试已有的 H3 前停靠点（或利用 `z_force_spurious`/`reconcile` 窗口）→ 外部线程对**非最早 deadline** 的另一条 `60s` 任务执行 `cancel()`（最早任务为 `5s`）→ 放行 B → 断言 B 因 `generation` 变化在 H3 弃用旧读数、回 H2 重读，协议仍正常且无提前误点火最早任务；统计 `worker_passes` / 锚读数证明非最早 cancel 触发了重检（精确兑现 CD-2 的「超集通知」行为证据，供维护者批 CD-2 时参考）。

---

## 4. `§9.3` rustdoc 映射与 `#52/#109` 原票逐条对账（沿用 v1 已获认可部分，行号复核无误）

### 4.1 `#52` 原票逐条（基于 `scheduler.rs` commit `3400817`）

| 原票承诺 | 当前代码/rustdoc 实证 | 一致性 |
|---|---|---|
| 取消 CAS 提交、不取 State 锁、不扫堆、不摘堆 | `cancel_inner` `:1539–1566`：CAS 在 `Shared::retire`（`:799`），锁外执行，只 `cancel_epoch.fetch_add` + `notify_four_sites` | 成立（锁面新增 Gate 部分见 **CD-1**） |
| 锁-free / zero-lock 原承诺 | 原 `cancel` 为 lock-free；新增 1 次 Gate mutex | **变更项 → CD-1 已批准（APPROVED）** |
| 若取消移除当前最早 deadline 则唤醒 | 每次 CAS 成功取消均唤醒（超集） | **变更项 → CD-2 已批准（APPROVED）** |
| 墓碑回收阈值与有界扫描（不随取消次数 O(n) 扫） | `TOMBSTONE_FLOOR = 16`（`:273`）、`TOMBSTONE_RATIO = 4`（`:277`）；`reclaim_cancelled`（`:1334–1400`）：`snapshot.wrapping_sub(s.scanned_epoch) < TOMBSTONE_FLOOR` 直接 `return 0`（`:1343–1345`，O(1) 早退）；扫描纪元在 State 锁内发布 | 阈值与 O(1) 早退保持；注意 `cancel_epoch` 本身用 `wrapping_sub` 做回绕容错（`:1341–1343` 注释已写明回绕只导致多扫一次的安全方向），与 `generation` 无回绕要求的区别见 C1 节 |
| 回调/捕获环境析构不得在锁内（#52 硬要求） | `close` 把堆 `std::mem::take` 移出后在锁外循环 `retire` 并 drop（`:1301–1313`）；`reclaim_cancelled` 收集 `removed` 后在释放 State 锁后 `drop(removed)`（`:1389` 邻域），再调 `notify_four_sites`（`:1392`） | **完全保持**，并有 `z_pm_f1_prune_one_drops_outside_gate_cs_on_worker`（`:4349`）用 `try_lock` 探针专门断言锁外析构 |
| 公共 `next_deadline` 语义（#52 公共 API 边界） | `next_deadline`（`:1218–1221`）仍 peek 原堆顶（含墓碑）；内部 `next_pending_deadline`（`:1228`）跳墓碑 | **公共语义零变更**，模块头 `:152–153` 已写明驱动内部跳墓碑差异 |

### 4.2 `#109` 原票逐条与 Non-goals

| 原票条目 | 代码实证 | 一致性 |
|---|---|---|
| `cancel_epoch` 在 CAS 赢家路径递增、与 `scanned_epoch` 比较 | `:1552` `cancel_epoch.fetch_add(1, SeqCst)`；`reclaim_cancelled` 锁内取 `snapshot`（`:1340`）与 `scanned_epoch`（`:1343`） | 成立 |
| 扫描纪元锁内发布不被并发取消归零抹掉 | `:1340` 快照在锁内读；扫描结束后写回 `s.scanned_epoch = snapshot`（仅写回快照值，不写 `cancel_epoch` 最新值）⇒ 快照之后的取消仍比 `snapshot` 新 ⇒ 下次仍扫 | 成立（非 `cancel_epoch.load` 最新值覆盖） |
| 取消线性化点保持锁外 CAS | `retire` CAS（`:799`）为唯一退役赢家判定 | 成立（通知完成点在 CAS 之后，已在 §2/§3 拆清） |
| 不改 worker 唤醒为 Condvar 或破坏 `cancel` 幂等 | 重复取消第二次 CAS 失败，返回 `false` 且零通知 | 成立 |
| Non-goals：不许可 O(n) 摘堆 cancel、不许可破坏热路径串行化/唤醒语义 | 取消本身仍 O(1) 不扫堆；但**「热路径零锁串行化」因 Gate 引入发生窄修订**（CD-1）+ 通知超集（CD-2） | 仅这两项需按 CD-1/CD-2 独立审批，其余 Non-goals 未违反 |

### 4.3 `§9.3` 3-1～3-7 rustdoc 精确映射（行号已逐项对 `3400817` 源码核实）

| 正典项 | 当前 PR rustdoc 精确位置 | 核对结论 |
|---|---|---|
| **3-1 模块头**（角色分离 + 四句式 + W 模型 + 空堆无限 park + 四站点 ≤2 unpark；无空堆周期常量/墙钟公式） | `:23–24`（观察者集合）`:29–37`（LP-1 分派序）`:38–44`（H1–H5）`:45–50`（空堆与四站点）`:51–65`（四句式/W 模型段）`:66–70`（冗余醒披露段） | 一致；零 `BACKUP_ARM_CAP`、零 `B_duo` 墙钟公式 |
| **3-2 循环描述**（三臂 park + 循环顶分派序） | `:29–37` 与 `spawn_worker` rustdoc `:1440` 上方 doc 段（`:1430` 一带） | 一致 |
| **3-3 `WorkerHandle::drop`**（定向唤醒 + backup 移除即席重选披露） | `WorkerHandle` drop doc `:1641–1649`（`stop` 字段 doc `:1613` 同步） | 逐句一致（Gate 内置信标、O(1) 摘槽、backup 移除 E3 重选 unpark、定向 unpark ×1） |
| **3-4 `close` 文档**（Gate 广播含 backup 清账；不 join/不等在途回调逐字保持） | `close` rustdoc `:1265–1276` | 一致（保留不等待在途回调、G29-D3、不追踪已出堆条目；明写先放 Gate 再取 State） |
| **3-5 锚语义句**（观察者集合句 + 公共 `next_deadline` 差异） | 模块头 `:23–37`、`:51–65` 及 `:152–153`；`next_deadline` rustdoc `:1213–1217` 邻域 | 一致（公共 `next_deadline` 含墓碑、内部跳墓碑明确区分） |
| **3-6 懒降级披露**（每 episode ≤1 冗余醒） | 模块头 `:66–70`（D1 懒降级披露句） | 一致（不清醒旧 backup，每 episode ≤1 冗余醒） |
| **3-7 `worker_loop`/`panic_count`** | 模块头 `:115–127`（三层 catch 段）与 `panic_count` rustdoc `:1404–1410` | 实现态描述，待 **CD-3** 随源码/测试核验批准 |
| **`TaskHandle::cancel` rustdoc** | `TaskHandle::cancel` doc 段（`pub fn cancel` 定义于 `:1533` 上方） | 已写明 Gate 有界同步（不取 State 锁、非 lock-free）与每次成功取消通知；获批 CD-1/CD-2 时须与批准措辞逐字一致 |

---

## 5. 五道门禁分离状态表（维护者批准后更新）

| 门禁 | 独立状态 | 证据与缺口 |
|---|---|---|
| **Design** | `APPROVED`（CD-1..CD-4 已于 2026-12-24 逐项显式批准） | 四项拆分为独立决策记录，均单独给出 `APPROVE`（§6），不捆绑。 |
| **Implementation** | `IMPLEMENTED（候选 Z，scheduler.rs）` | `scheduler.rs` 已实现 CD-1/CD-2 对应机制与 L3 实现态，公开 `pub fn` 签名零变更。 |
| **Correctness / Test** | `PASS（既有套件 + §3.3 三交错测试实测通过）` | 既有 scheduler 72 测试（含全部 `z_cap_*`、L3/close/poison、`t_zb6`）本机 `+1.96.0` 全绿；新增 `z_cancel_win_close_gate_done_before_state_drain`、`z_cancel_win_notify_gate_window_with_worker_stop`、`z_cancel_non_earliest_h3_abandons_via_generation` 三条确定性测试（零产品代码改动）已落地并通过 20 连跑零 flake；改坏鉴别归档：去掉取消 `notify_four_sites` 使第 3 条测试立即变红；令 `cancel` 取 State 锁使第 1 条测试死锁卡死（20s 超时杀掉）；还原后全绿。尚未单独覆盖的子进程 abort 断言面保持如实 `UNVERIFIED`（不以本测试代替）。 |
| **Performance** | `MEASURED（维护者授权本机配对实测）` | 本机 `cargo +1.96.0` release、12 对 AB/BA 交替子进程配对（Y=`0f01791` main vs Z=候选 Z）：8 个睡死 worker 下批量注册 **2593.6 → 657.0 ns/op（0.242×，快 4.1 倍，配对 CI [0.218, 0.270]）**；唤醒空转 **1.633 → 0.702 圈/op（0.424×）**；同场景取消 **56.0 → 63.7 ns/op（慢 7.7ns/次，CI [1.077, 1.275]）**；0 worker 纯取消 **38.9 → 39.3 ns/op（CI [0.858, 1.105] 跨 1）**。内存：每任务驻留堆 **193.94 B vs 193.94 B（1.000×）**、分配 **3.0 vs 3.0 次**、drop 后净驻留两边均 **0**；正常定时逾期 p95 与 owner 忙场景 p95 差异 CI 跨 1（本机 Windows ~15.6ms 计时粒度主导）。 |
| **Security** | `UNCHANGED-SURFACE` | 无新增 crate、FFI 或公开权限面；Mutex poison 统一 `into_inner` 恢复已在源码与测试中核验。 |

**RCC 提案边界声明**：`z-s12` 的 RCC（Retained-Candidate Catch-up）**未实现、未合入**——`scheduler.rs` 仍为候选 Z 既有两阶段容量准备（`z_cap_5` 释放账等式 `ok == installs + skips + retries` 与 `S_exact` 的 `len+1` 安装门槛为已批准并持续全绿的测试契约）。`z-s12` 中的 RCC 测试矩阵与负载基准继续如实标 `PENDING / NOT IMPLEMENTED`，不由本次 CD 批准或候选 Z 性能数据冒充兑现。

---

## 6. 审批回填记录（已生效）

- 批准日期：**2026-12-24**；批准人：**维护者（在 PM 会话中显式全权授权 PM 按 `approve_if_better` 条件裁决执行）**。
- 批准条件核验：核心注册热路径实测快 4.1 倍、每任务驻留内存零增长、锁面仅在取消路径增加 7.7ns 有界 Gate 同步成本且全部安全不变量测试通过 → 满足 `approve_if_better`。
- 生效追踪：随 PR #338 提交合入 `main`（合并 commit SHA、CI run 链接与本批准记录的 GitHub 永久链接在 #337 结案评论回填；不改写历史冻结文件与历史 SUMS，不修改 `#52/#109` 原 issue 正文）。

| 决策 ID | 维护者结论 | 生效内容 | 关键证据 |
|---|---|---|---|
| **CD-1** | **`APPROVE`** | `TaskHandle::cancel` 同步合同由 zero-lock/lock-free 窄修订为：状态 CAS（锁外）+ `cancel_epoch++` + 1 次 Wake Gate mutex 同步（`generation++` + ≤2 定向 `unpark`），不取 State 锁、不扫堆、无分配 | 8 worker 睡死下取消 56.0→63.7 ns（+7.7ns）；无 worker 取消 CI 跨 1；注册快 4.1 倍抵消收益明确；测试 `z_cancel_win_close_gate_done_before_state_drain`（死锁变异 20s 超时杀死）、`z_cancel_win_notify_gate_window_with_worker_stop` 全绿 |
| **CD-2** | **`APPROVE`** | 通知触发面改为每次 `TaskHandle::cancel` 成功（CAS 赢）即触发站点 2 通知（超集唤醒；多余唤醒走 LP-1 重检旧锚，不误点火） | 测试 `z_cancel_non_earliest_h3_abandons_via_generation` 全绿（非最早 60s 取消使 generation +1 且 H3 弃旧锚）；变异（删 `notify_four_sites`）使该测试立即变红 |
| **CD-3** | **`APPROVE`** | `panic_count` 与模块 L3 panic rustdoc 从「过渡态」转为「实现态」描述 | `t_z8b_l3_six_grid_and_gate_poison`、L1/L2/L3 与 Gate poison 测试在 CI 与本机全绿；`scheduler.rs` 模块头与 `panic_count` 文案已是实现态 |
| **CD-4** | **`APPROVE`** | 合同审阅基准为 `z-canonical` 第 9 章；不修改 `#52/#109` 历史 issue 正文（批准记录通过评论追加）；生效版本随本提交及 PR #338 merge commit 追踪 | `cd4_status_line` 与本文件一致，由 `registry/render_registry.py` 机器断言校验 |
