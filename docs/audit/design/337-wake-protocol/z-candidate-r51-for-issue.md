# 候选 Z r5.1 B 项加固增量（for-issue 自足版）

**票**：#337 · 候选 Z（z-candidate r5.0，DESIGN CANDIDATE）设计文档的 **B 项加固增量**（维护者四阻断 B：owner 退出/panic/交接证明义务）。本文件自足可独立阅读；章节编号与工作稿（入库基线 `docs/audit/design/337-wake-protocol/z-candidate-role-separated.md`，r5.0：§2.1 Gate 保护域 / §2.2 六路径 P1-P6 / INV-COVER + INV-PUBLISH / §3.2 反例 / §3.3 六窗 / Z1-Z12 / §7 mutation）一致。零产品码、零采数；现码锚实测基线 `std-ext/src/scheduler.rs @ aedab60`（行号 HEAD 实测）。

**基线速览**（读本文所需最小上下文）：Z = 单 Timer Owner + Work Waiter 角色分离 wake 协议。Wake Gate（专用 Mutex）串行化角色/槽位/owner 身份，State 锁管任务堆；唯一嵌套方向 G⊃S；owner 是唯一 deadline 观测者，waiter 无超时 park；producer 两段序（State 释放后取 Gate）只 unpark owner。维护者 B 项三点 = ①Z8/Z8b 增补「接管后及时观察并执行已到期任务」lemma（非仅「最终醒来」）；②catch_unwind 与 resume_unwind 先后关系 + G29-D6 panic 传播合同不变性逐行分析；③交接期间 register/cancel/close 交错的唯一 owner / 无丢失 waiter / 无重复槽位 / 无 ready 滞留证明。本文逐项交付，并附锁序穷举矩阵（附录 C）供审计方攻击面枚举。

---

### 4.5a 及时观察 lemma（r5.1 新增；维护者 B-①「非仅最终醒来」承接）

**Lemma H-Z（接管及时性）**：设 τ 为任一 owner 转移线性化点（三入口：P2③ 自任 / P3④ 链交接 / P6② 退位继任，覆盖 stop、自然退出、panic 全部死亡形态），若 τ 时刻堆内存在 `PENDING ∧ deadline ≤ now(τ)` 条目 e，则 e 的**点火**（State CS 内 claim 完成、进入执行）在界 **B_obs** 内发生：

> **B_obs = ρ_wake + C_gate + C_state + C_tomb + C_claim + B_chain**

逐项界源（全部为既有登记量，无新增自由参数）：

| 项 | 界 | 源 |
|---|---|---|
| ρ_wake | token 臂 = 0 级（sticky token ⇒ park 立即返回；P6②/P3④ 的 unpark 先于继任者 arm ⇒ token 必存，M-5）；timeout 臂 ≤ ρ | §4.1 / U-Z2 |
| C_gate | 一次 Gate 互斥获取；现持有者 CS = O(1) 原语步（白名单禁 Clock/heap/分配/析构/callback/IO，§2.1） | §2.1 白名单 |
| C_state | 一次 State 互斥获取；持锁段零用户代码（:419-422 中毒恢复 lock 纪律） | 现码 |
| C_tomb + C_claim | 堆顶墓碑跳过：每墓碑一次 lock+pop O(log n)（:854-870 形态，摊销 O(1)/墓碑）+ peek O(1)；claim pop O(log n)（:742 形态） | 现码 |
| B_chain | 继任者不亲执（waiters 非空 ⇒ P3④ 先交接）时：episode 数 ≤ min(\|ready\|, \|waiters\|) + owner 自排空段；每 episode = C_gate + C_state + C_claim + ≤1 次 unpark + callback 时长；每 waiter 每 episode ≤1 次 unpark | §8 handoff 行 / Z5 |

**「接管即检查」步的规范定位**：继任者被任命后的**首个 idle 协议入口必经 P2④**（Gate→State ready 检查）先于任何 park 臂。观测义务在 τ 由旧 owner 无缝移交（窗3），移交的兑付动作即 ④ 检查；「任命→直接 park」为禁止形态。即时性两段口径：**点火 ≤ B_obs（协议界，本 lemma 承诺）；完成 = 点火 + callback 时长（劳动力可用性界，§5 申报，非本 lemma 承诺）**——与 T-Z8b/T-Z11/T-Z12「界内点火」断言口径一致。

**应用**：T-Z8（stop/自然退出继任）与 T-Z8b（panic 继任）断言中的「界内点火早锚任务」由本 lemma 给出协议界推导；两测试构造与断言文本不变。测量对接：观测段（ρ_wake + C_gate + C_state + C_tomb）即 method3 W2 探针 φ3 的量测对象（实际醒来时刻 vs 醒后视角理想时刻，method3 文档 §W2）；r5 采集归 U-Z2/U-Z3。

**变异判据（改坏→预期红推导）**：M-Z8b-b = 删除继任者首入口 P2④（任命→直接 arm park）⇒ τ 时刻已到期条目无任何观测步 ⇒ 继任者按过期堆顶计算锚：park_timeout 过期时长饱和为 0 ⇒ 醒后仍无 ready 检查 ⇒ 空转且永不 claim ⇒ T-Z8b 断言「早锚任务界内点火」超界红。与 M-Z8b-a（catch 段去交接 ⇒ 继任者永不醒）正交：**a 钉「醒来」，b 钉「醒后即观察」**，合取方满足 B-① 完整要求。两变异登记于 §7（见文尾增补）。

### 4.5b panic 路径顺序分析（r5.1 新增；维护者 B-② 承接）

**现行三层 panic 架构**（`std-ext/src/scheduler.rs @ aedab60` 行号实测；G29-D6 合同原文 = worker_loop 文档 :1240-1245 + lib 文档 :58-67）：

| 层 | 覆盖范围 | 现码锚 | 现行为 |
|---|---|---|---|
| L1 fire | callback 体 | :770-773（Once）/ :790-793（Every） | catch → panics++（:771/:792）→ retire DONE → fire 返回；worker 存活；零传播 |
| L2 tick 驱动段 | `sched.tick()` 整体 | :1270-1275 | catch → panics++（:1271）→ return（线程**正常结束**，join 见 Ok）；零传播；出堆未退役条目额度由句柄 cancel/Drop 或调度器消亡释放（lib :66-67） |
| L3 框架步 | reclaim/锚计算/时钟取样/condvar 等待（:1258-1263/:1320） | 无 catch | 沿线程 unwind → join Err → resume_unwind（:1202-1205）；Drop 不可观察；**不计** panic_count（:993-994 读侧） |

锚更正申报：r5.0 版 §2.2 P6 与 §4.5 所引「:1285 catch」为行号漂移——实锚 L1 = :770/:790、L2 = :1270；工作稿两处已更正，本节为准。

**Z 的 catch 拓扑（承重实现义务，三分缺一不可）**：

| catch | Z 行为 | G29-D6 不变性 |
|---|---|---|
| L1 | 原样平移到 run_callback（计数+摘除+retire） | 回调面逐字 |
| L2 | Err ⇒ panics++ ⇒ **P6①-④ 交接** ⇒ return | 计数、退出形态（正常结束/join Ok/零重抛）逐字；交接为纯增量。**漏接 ⇒ tick 驱动段 panic 后 owner 真空（M-Z8b-c）** |
| L3（新增 loop-step catch） | Err ⇒ P6①-④ ⇒ resume_unwind(payload) | payload 同一 Box ⇒ join 侧（:1202-1205）收同一 panic、重抛点同一；不计数（合同「不计 panic_count」逐字） |

层间优先级：L2 严格内层于 loop-step catch ⇒ tick panic 在 L2 解析、loop-step catch 永不见 tick panic ⇒ L2 行为零漂移。

**catch_unwind / resume_unwind 先后关系逐行论证**：

| 步 | 事件 | 可观察性 |
|---|---|---|
| u0 | L3 panic 发生于框架步 | 局部 |
| u1 | unwind 抵 loop-step catch，展开挂起，handler 独占运行 | — |
| u2 | P6① lock_gate()（中毒恢复 :419-422 形态） | Gate 线性化开始 |
| u3 | P6② 继任选择/置空 + P6③ waiter 自清 + role=Exited | L-Z1 线性化点 |
| u4 | unlock_gate → resume_unwind(payload)，展开恢复 | — |
| u5 | 线程体结束 → thread.join() 返回 Err(payload) | panic **首次跨线程可观察**（join 面） |
| u6 | :1204 resume_unwind 原样重抛 | 调用方（G29-D6 合同点） |

**论证**：观测权移交（u2-u3 全部 Gate 线性化）程序序先于 u4，线程终止 HB 先于 u5 ⇒ **交接严格先于 panic 的任何跨线程可观察点**。u1-u4 间零用户代码、零 State 锁、零堆访问（白名单）。

**反例推演（若交接置于 resume_unwind 之后——为何现行顺序承重）**：handler 直接重抛 ⇒ 展开越过线程体 ⇒ Gate 永不获取 ⇒ `timer_owner` 残指已死线程 ⇒ waiters 全部 park() 无超时（P2⑧ waiter 臂）⇒ 开放期内三臂全空（臂 A 无锚臂主、臂 B 义务主体已死、臂 C 无在途）⇒ INV-COVER 全断 = 维护者禁令的「永久观测者真空」。sticky token 不可补救：token 消费点 = 被醒线程下一轮 Gate 复检（P2②/⑨），死线程无下一轮；producer 对 owner=None 的 unpark 为 no-op（P1⑤）。故「先交接后重抛」是协议承重序，非实现偏好。

**handler 免 panic 论证**：handler 操作 = 中毒恢复锁获取 + waiters 末位 pop/swap_remove + 槽位改写 + unpark——全白名单原语，索引自洽性由 INV-SLOT 承担（其 Gate CS 内成立性不因 unwind 改变）⇒ handler panic 不可达；若框架深层 bug 仍致 panic ⇒ 展开中 panic = abort（进程级 fail-visible，非静默回归），与基线 §4.5 防御登记同性质。

**T-Z8b 构造增补**：第二注入点（kernel claim 段 hook → L2 形态死亡）断言 join Ok + panic_count 增 1 + B 接管并界内点火早锚任务；原注入点（循环步 L3）断言 join 重抛 payload 同一 + B 接管并界内点火。

### 4.5c 交接期间 register/cancel/close 交错矩阵（r5.1 新增；维护者 B-③ 承接）

**主论证**：交接临界区（P3④/P6②，持 Gate）与其余全部 Gate 参与者互斥串行——producer 两段序（State 释放后取 Gate，P1）、close 两段序（Gate 先于 State，P5）、idle 嵌套（G⊃S，P2④/P3②）⇒ 任一外部事件相对交接 CS 的线性化位置**二值**：完整先于或完整后于，无半个事件。四保证由此归约到两列核查：

- **唯一 owner**：`timer_owner` 赋值/转移/清除全在 Gate CS（INV-OWNER），外部事件不写该字段 ⇒ 交接 CS 原子性直接给出唯一性；「waiters 非空 ∧ timer_owner=None」不可达（窗6 + 下表逐行）。
- **无丢失 waiter**：table 成员 ⇔ park 义务（publish 入表先于 park，P2⑥；全部出队路径 P3④/P4③/P5④/P6②③ 同 CS 摘除并 unpark）⇒ 无「摘而不醒」、无「在表不达」；r→p 窗 token 兜底（§4.1）。
- **无重复槽位**：`wait_slot` 仅 Gate CS 内读写（INV-SLOT）⇒ swap_remove-修槽对在互斥下原子。
- **无 ready 滞留**：§4.5a lemma（继任者首入口 ④）+ 下表 HB 链。

**交错矩阵**（锚 @aedab60；「先」= 完整完成于交接 CS 前，「后」= 完整完成于交接 CS 后）：

| 事件 | 先于交接 CS | 后于交接 CS |
|---|---|---|
| register :718/:708 | State push 先于交接（S→G 序 + Gate 全序）⇒ 继任者 P2④ 读堆必见（HB 链：register State CS < register Gate CS < 交接 CS < 继任者 State CS）；unpark 打旧 owner（退位中）⇒ token 随亡无害（U-Z1）；ready 滞留 = 无（lemma 兑付） | 继任者已是 owner ⇒ unpark 直达；arm 前窗 token 存续（§4.1 r→p）；④/重采样见新条目 |
| cancel 赢家 :1113/:1127 | CAS 锁外已提交（#109）⇒ 堆顶可能成墓碑 ⇒ 继任者 ④ 墓碑跳过重锚（:854-870 形态）；被取消任务无执行义务，无滞留可言；cancel 不触 waiters ⇒ 槽面零影响 | 同形态；generation++ 失效陈旧锚；unpark 继任者重采样 |
| CAS 输家 / reclaim==0 / 拒绝路径 | 不通知（合法省略平移，§9）⇒ 零 Gate 事件 ⇒ 零交错 | 同 |
| reclaim>0 :976 | State 重建先于交接 ⇒ 继任者读重建后堆（只删墓碑，无 ready 损失）；unpark 旧 owner 无害 | unpark 继任者，锚刷新 |
| close :887/:910 | close 的 Gate CS（③④）先于交接 ⇒ waiters 全摘全 unpark（P5④）⇒ 交接 P6② pop 得空 ⇒ owner=None——闭闸后无点火义务（C-10 同族：无 worker 可执行即无观测义务）；已 unpark 者醒见 closed_g → EXIT（P2②）；无丢 waiter（广播即达 + token 兜底） | 交接先 ⇒ 继任者已任命 ⇒ close ④ 广播 = owner（继任者）+ 全 waiters 摘除并 unpark ⇒ 醒见 closed_g → EXIT；P5⑥ 清堆与 register 的 State 线性化裁决现状平移（P5 论证原文） |
| stop(target)（P4 形态，:1232 平移） | target=旧 owner：信标+unpark，死亡路径照常走 P6（信标不阻塞 handler）；target=继任者 v：P4③ 摘 v 槽（若仍在表）+信标 ⇒ 交接 pop 得空或得他人，无重复任命（Gate 串行）；target=无关者：零交错 | 继任者醒见信标 → P6 正常入口 → 再继任（P6②）⇒ 每环先交接再退，无真空 |

**焦点 cell 步进推演**（最难 cell：panic 交接窗内 register 先到；W=2 {A,B}，T@d≤now 在堆）：

| t | 动作 | owner / waiters / 堆 | 保证核查 |
|---|---|---|---|
| t0 | A 框架步 panic，L3 catch 捕获，展开挂起 | A（垂死，义务未卸）/ {B} / {T} | 臂 B：有界转换 = handler 白名单段（§4.5a） |
| t1 | register T′（更早 deadline）：State push → Gate gen++ → unpark(A) → token 落 A（A 不再 park，token 随线程亡，无害 U-Z1） | A / {B} / {T,T′} | designated waker = A（臂 B）恒在 |
| t2 | A handler P6①-④：Gate ⇒ owner=B，B.pending_role=OWNER，B 出表 + 被移节点修槽，unpark(B)；unlock | B（未 arm）/ ∅ / {T,T′} | L-Z1 交接线性化；无重复槽（B 槽位同 CS 注销） |
| t3 | B 醒（token 先于 arm ⇒ park 立即返回）⇒ idle ② owner=自己 ⇒ ④ State CS：top_ready ⇒ claim T | B RUNNING / ∅ / {T′} | 臂 C；INV-PUBLISH 不适用（未 publish） |
| t4 | B 执行 T；waiters 空 ⇒ owner 自排空路径兑付 T′（§4.5a B_chain） | — | 无滞留 |
| t5 | join(A) 返回 Err(payload) ⇒ :1204 重抛 | — | G29-D6 join 面，payload 同一 |
| t6 | 终态核查 | 唯一 owner（t2 起恒 =B）；B 出表即醒（无丢失）；无重复槽；T/T′ 皆点火 | 四保证全过 |

---

## 附录 C：全路径锁序穷举矩阵（r5.1 新增；维护者 C-① 攻击面枚举）

粒度 = 临界区段（CS），序列按程序序；`A→B` = 顺序两段（A 释放后取 B），`G⊃S` = 嵌套持有。锚 @aedab60。Gate = Wake Gate；S = State 锁。

| 路径 | 锁序列 | 持锁动作 | 禁区核查 |
|---|---|---|---|
| P1a register | S→G | S：closed/容量裁决 + heap push（:708）；G：generation++ + unpark(owner) | S 段无 Clock（C-12）无回调；G 段白名单内（禁堆/Clock/分配） |
| P1b cancel 赢家 | [CAS 锁外]→G | CAS（:1113，#109 锁外取消）；G：gen++ + unpark；零堆访问 | G 段白名单 |
| P1c reclaim>0 | S→G | S：扫描 + 锁内重建，析构锁外（:930-976）；G：gen++ + unpark | 析构不在 S 段内；G 段白名单 |
| P2 idle owner 臂 | G⊃S→[释放 State]→[释放 Gate]→park | G②③ closed/stop/owner 决策；G⊃S④ top_ready/claim/锚读（跳墓碑）；G⑥ publish + 锚定稿；park 无锁 | S 段无 Clock（样本锁外，:1263 形态平移）；G 段白名单 |
| P2 idle waiter 臂 | G | G②③⑥ 决策 + 入表 publish（INV-PUBLISH 线性化点） | 白名单 |
| P3 owner 醒循环 | 每迭代 G⊃S→G→run | G②；G⊃S② claim；G④ 交接（槽位+owner+unpark）；run_callback 零锁 | 交接段白名单；callback 段零锁 |
| P4 stop | G | 信标 store（SeqCst，:1232 形态平移）+ 槽 O(1) 摘 + unpark | 白名单；无 State 段 |
| P5 close | G→S→[锁外 retire] | G③④ closed_g + 广播（owner + 全 waiters 摘除并 unpark）；S⑥ closed=true + take heap + epoch 对齐（:887-905 形态）；retire/析构锁外 | G 段白名单（广播 = 循环 unpark）；S 段无 Clock 无回调；两段**顺序无持锁重叠**（P5⑤ 先释放）——基线 §2.1「两段嵌套」为先后序措辞，本表以 P5 伪代码为准 |
| P6 exit 正常入口 | G | 继任选择/置空 + 自清槽 + role=Exited | 白名单 |
| P6 exit panic-L2 | [L2 catch]→G→return | panics++ → 交接（同上行）→ 线程正常结束 | §4.5b |
| P6 exit panic-L3 | [loop-step catch]→G→resume_unwind | 交接（同上）→ payload 重抛 | §4.5b |
| tick 内核（worker 自身，Z 保留形态） | S→[锁外 fire] | 时钟样本锁外（:737）→ S：peek/pop/终态裁决（:738-745）→ fire 锁外回调 + 短 S 段终态/重臂（:793/:818） | S 段无 Clock（:737 在锁外）；回调段零锁 |
| worker park 停靠 | S（wait_timeout 持引用等待，:1320） | 双检（stop/closed/堆顶/墓碑）+ condvar 等待 | 等待期间锁已让出（condvar 语义）⇒ 非持锁阻塞 |
| WorkerHandle::join | [P5 两段]→thread.join（无锁）→resume_unwind :1204 | join 等待零锁持有 | — |
| WorkerHandle::drop / TaskHandle::drop | G（P4 形态）/ [CAS]→G（P1b 形态） | 同上两行 | — |

**锁序全序判定**：唯一嵌套方向 G⊃S（P2④/P3②）；生产路径顺序两段方向一致（producer S→G；close G→S）；全表无任何 S→G 持锁嵌套 ⇒ 等待图无环（基线 §2.1/§4.4 结论在本表逐行复核下成立）。

### C-1 §3.3 六窗 × 维护者 C 四问自查表（我方可答部分）

| 维护者 C 问 | 自查结论 | 证据落点 |
|---|---|---|
| Q1 Gate/State 锁序在全部生产与退出路径一致 | 一致：唯一嵌套 G⊃S，无反向嵌套 | 附录 C 全表 |
| Q2 deadline 在 callback 期间到期→发布→owner 重检→park 的未覆盖窗 | 无未覆盖窗；时延 = 申报的臂 B/R-Z1 界（非缺口） | 下逐状态推导 |
| Q3 close × register/cancel/stop 并发的「已发布无人观测」态 | 不可达 | §4.5c close 行 + P5 原论证 |
| Q4 结构闸（Gate 白名单 / 禁 S→G）由现有检查机制守住 | 静态可查形态：grep 白名单 + PR 检查单 + SettleGate 停靠面（:295-362 形态）；诚实边界 = 非运行时完备（§7 结构性变异登记同口径） | §2.1 / §7 尾行 |

**Q2 逐状态推导**（callback 期间到期窗的完备状态巡检）：

| 状态 | 事件 | designated waker | 钉点 |
|---|---|---|---|
| S0 | owner RUNNING callback；waiters 已睡；堆无 ready | owner（臂 B 在身） | INV-PUBLISH（各 waiter 发布点已核，§3.1） |
| S1 | 时钟越 deadline（无锁、无生产者事件） | owner（臂 B：返回路径强制重采样，P2②⑨） | 已睡 waiter 无再检查点**不构成遮蔽**（INV-COVER 精确口径 §3.1） |
| S2 | 此窗 idle worker 进 P2④ | 该 worker 自领取 ⇒ 臂 C；**publish 不发生** | INV-PUBLISH 点式 ⇒ 「已发布 ∧ 有 ready」不可达（窗1） |
| S3 | owner callback 返回 → 循环顶 → idle ④ | owner → claim ⇒ 臂 C → P3 链分发 | 禁携带旧锚入睡（P2⑨；M-Z11/T-Z12 钉） |
| S4 | owner 重锚 park | owner（臂 A） | ρ 口径（U-Z2） |
| 时延账 | S1→S3 ≤ owner 剩余 callback | — | = §3.4 R-Z1 申报界（劳动力可用性界），D-Z1 裁决中；**申报界 ≠ 覆盖缺口**（区分依据 §3.1 修正案） |

判定：S0-S4 全部迁移有 designated waker 与钉点 ⇒ 无未覆盖窗口；S1→S3 时延为已申报界，归属 D-Z1，不构成本节缺口。

---

## §7 增补（r5.1）

表头改：「审计 9 条 + 本文 2 条 + r5.1 B 项加固 3 条」。M-Z11 行后追加：

| # | 变异 | 红 于 | 备注 |
|---|---|---|---|
| M-Z8b-a | （r5.1）panic catch 段去交接（Err 直接重抛，P6①-④ 跳过） | T-Z8b | 继任者永不醒 ⇒ 观测者真空（§4.5b 反例推演） |
| M-Z8b-b | （r5.1）继任者首入口删 P2④（任命→直接 arm park） | T-Z8b | 醒而不观察 ⇒ 早锚任务滞留（§4.5a lemma） |
| M-Z8b-c | （r5.1）L2 tick 驱动段 catch 出口去交接（panics++ 后直接 return） | T-Z8b 第二注入点 | 计数退出形态正确但 owner 真空（§4.5b） |
