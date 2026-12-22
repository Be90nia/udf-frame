# 候选 Z（Owner + Backup 双观察者 wake 协议）唯一规范正文（z-canonical）

**效力**：本文是候选 Z 的唯一规范正文，合并自 r5.1–r5.4 及 r5.4.1 全部增量（经维护者 r5.3/r5.4/r5.4.1 复核裁决修订；r5.4.1 独立对抗审计 PASS 见维护者 comment `7947510145`），于 2026-12-22 合并生效；合并生效提交以 `INDEX.md` git blame 与 `git log` 记录为准（不预填提交 SHA，以免提交后回填改动文件字节破坏校验清单）。
**supersede 声明**：`z-candidate-role-separated.md`、`z-r52-design.md`、`z-r52-contract-amendment.md`、`z-r52-prereg-supplement.md`、`z-r53-1..5-*.md`、`z-r54-1..4-*.md` 及全部 `z-*.for-issue.md`/`z-r52-for-issue.md`/`z-candidate-r51-for-issue.md`/`z-r53-for-issue.md`/`z-r54-for-issue.md` 与 `z-r541-*` 增量自本版本起全部 **SUPERSEDED**（含各 `for-issue` 贴票副本与合并计划稿）。历史文件不删不改，逐文件完整清单见同目录 `INDEX.md`（原 `MANIFEST.md` 受历史清单引用约束保持原字节不变）。
**验证状态诚实声明**：本文中的测试套件（T-ZB、T-Z8b-L3 等）与全部 mutation（M-ZB/M-ZC/M-Z8b-*）均为**验收规格，未因此次文档合并而执行或自动通过**；U-ZB2、U-ZB3、U-ZB4、U-ZB5、U-ZB6、U-ZC-1 维持 **UNVERIFIED**。L3 loop-step catch 为本方案新增控制流（现码仅 L2 :1270），在产品实现与测试落地并经审计核验前，本文不构成产品实现批准或性能批准；产品实现、#52/#109 合同改动与正式 benchmark 的授权仍以维护者显式裁决为准。

## 0. 文件头与效力声明

### 0.1 现码锚与引用规则

- **现码锚**：`std-ext/src/scheduler.rs` @ `3ef40d9`（`aedab60`、`05ab7e5`、`3ef40d9` 三处 `scheduler.rs` 内容经 `git diff` 核验零字节差异，本文全部现码行号锚在上述提交下一致）。历史稿中的行号仅作现码定位锚；协议规则以本文第 0–10 章为准。
- **规则与路径编号**：保留协议规则/机制名（P2′、P2b、P3′、P4′、P5′、P6′、H1–H5、R1–R4、E1–E3、D1–D4、INV-*、M-R52-*、M-R53-*、T-Z*/M-Z*），章节引用统一使用本文十进制章节号（如「第 4 章」「4.2」）。被废除的历史规则不在本文并列保留；历史溯源索引见附录 D（非规范条款）。
- **通知站点编号约定**：站点 1 = register 成功（push :708 后）；站点 2 = cancel 赢家（CAS + epoch++ 后）；站点 3 = reclaim>0（堆重建后）；站点 4 = Every 重臂（push :818 后）。四站点统称「四站点」，其中站点 4 专指 Every 重臂通知站点。

### 0.2 非硬实时与劳动力可用性披露

本合同**不是**「所有环境下任务必在某固定微秒数内执行」。Scheduler 现有 API 无硬实时承诺，本方案不新增硬实时承诺；若未来需要硬实时语义，另立设计（裁决原文）。及时性验收 = 可验证协议性质（①②③，测试面钉死）+ 实测 SLO（格式见第 5 章 5.3）。

劳动力可用性披露（劳动力可用性披露口径）：全部非 owner worker 忙时，到期条目执行延迟 ≤ 剩余 callback 时长——显式申报口径，非协议缺口。

## 1. 协议基座：Gate、sticky token、角色与基础路径

### 1.1 Gate 保护域与数据结构

Gate = 一把专用 `Mutex<GateState>`（下称 **Wake Gate**，区分于 State 锁）。Gate 是**唯一**保护角色、槽位与 owner/backup 身份的同步域；任务堆仍由现有 State 锁管理。GateState 字段全集如下（含 `owner_armed` 与 `backup`，后两者不变量见第 2 章）；`WorkerNode` 无 `backup` 专属缓存字段。

```rust
struct GateState {
    generation: u64,                  // 调度视图失效版本；Gate 内普通 u64，非原子
    timer_owner: Option<WorkerId>,    // 唯一 deadline 观察者；Gate 内读写
    owner_armed: bool,                // true ⇔ owner 已发布锚臂；false ⇔ owner 忙（Running callback）或转换中（未臂）
    backup: Option<WorkerId>,         // 备份观察者；Some(b) ⇒ b ∈ waiters；名册唯一事实源（不加 per-node 缓存）
    waiters: Vec<Arc<WorkerNode>>,    // parked 非 owner worker；槽位表（含在表 backup / plain waiter）
    closed_g: bool,                   // Gate 侧关闸旗（close 广播载体）
}

struct WorkerNode {
    id: WorkerId,                          // u32，spawn 序分配（唤醒路由用，非诊断编号，#87 边界见 9.3）
    handle: OnceLock<Arc<Thread>>,         // 线程句柄；None = 未发布（不可被唤醒）
    wait_slot: Option<usize>,              // 在 waiters 中的槽位；仅 Gate 临界区内读写
    stop: Arc<AtomicBool>,                 // per-worker 停信标（#72 原样；store 移入 Gate CS）
    pending_role: Role,                    // 本次 unpark 的唤醒意图：WORK | OWNER；仅 Gate 内写、醒后 Gate 内读
}

enum Role { Starting, TimerOwner, WorkWaiter, Running, Exiting, Exited }
```
约定与基础不变量：

- **INV-SLOT**：`node.wait_slot = Some(i) ⟺ Arc::clone(node) == waiters[i]`；`swap_remove(i)` 后，被移动节点（原末位）的 `wait_slot` 在**同一 Gate 临界区**内改写为 `i`。禁止「懒删除永不压缩」——防止 X r3 的 immortal registry 换名回归。
- **INV-HANDLE**：`handle.set`（线程体首指令）sequenced-before 该节点进入可被唤醒集合（waiters push / timer_owner 赋值）——Gate 串行化 + 同线程程序序保证；unpark 方仅在 Gate 内读到已发布句柄（见 1.2 M-3）。
- **INV-OWNER**：任意 Gate 线性化点上 `timer_owner` 至多指一个 live worker；赋值/转移/清除全部在 Gate 内；idle 协议的 check-then-set 由 Gate 互斥原子化（Gate 互斥保证）。
- **INV-PUBLISH**（PM 修法承重点）：worker 发布 waiter 角色的 Gate 线性化点上，堆内不存在 `PENDING ∧ deadline ≤ now` 条目（发布前 ④ 的 Gate→State 嵌套检查）。
- **INV-COVER**：任意时刻，每个 `PENDING ∧ deadline ≤ now` 条目都有 designated waker（owner / backup / 在途 claim 三臂之一，见 2.6 INV-DUAL）——Z 的全时正确性主不变量。

### 1.2 内存序总则、锁序与 Gate 临界区白名单

内存序总则（Z-M）：

| 编号 | 机制 | 序 |
|---|---|---|
| M-1 | State 锁（现有 `lock()` :420，中毒恢复） | mutex acquire/release ⇒ HB；堆操作全部锁内（现状不动） |
| M-2 | Wake Gate 锁 | mutex acquire/release ⇒ HB；generation/角色/槽位读写全部锁内，**无需原子**（比 X 的原子 epoch 更少序面） |
| M-3 | `handle: OnceLock<Arc<Thread>>` | `set` Release / `get` Acquire（std 文档保证）；发布先于入集合（INV-HANDLE） |
| M-4 | `stop: AtomicBool`（#72 原样） | SeqCst load/store（与现有合同一致）；store 点从 State CS 移入 Gate CS |
| M-5 | `park/unpark` sticky token | std 文档语义（unpark 先于 park ⇒ park 立即返回；token 饱和合并）——原语性质（sticky token / 逐 handle 定向 / 纯 std / MSRV 1.87 不动）（四条件全 ✔：sticky token/逐 handle 定向/纯 std/MSRV 1.87 不动） |
| M-6 | `cancel_epoch`/`live`/`capacity`/`panics`/`worker_passes` | 现状 SeqCst 原样，Z 不新增读者 |

**锁序全序**：唯一允许嵌套 = **Gate ⊃ State**（Gate 外层）。producer 恒为顺序两段（State 释放后才取 Gate，禁 State→Gate 嵌套，锁序纪律）；close = Gate（置 closed_g 与广播清扫）→ 释放 Gate → State（关闸清堆）两段顺序获取，Gate 恒先于 State，序合规；idle 协议 Gate→State 嵌套，序合规。锁等待图无环 ⇒ 无死锁（close 锁序论证见第 2 章 P5）。

**Gate 临界区白名单**（B-2 式纪律）：角色/槽位/pending_role/generation/closed_g 读写、`stop.store`、`Thread::unpark`、`Vec` push/swap_remove。**禁入**：heap 操作（归 State）、分配、析构、callback、Clock 调用（C-12）、join、任何阻塞 IO。违约闸 = grep 白名单 + PR 检查单。

### 1.3 sticky token 与 lost-wakeup 四落点封闭

观察窗 = owner 一轮锚臂（P2）：记 **s** = Gate 内复检（② + ④ State 读定稿 d），**r** = Gate 释放（⑦），**p** = park 进入（⑧）。生产事件 e（State 提交 → Gate: generation++ → unpark(owner)，同线程程序序）的 Gate 临界区落点：

- **e-Gate < 本轮 s**（本轮 Gate 获取前完成）：owner 的 ④ State 读在本轮 Gate CS 内 ⇒ e 的 State 提交 happens-before 该读（e 序：State 先于其 Gate CS；Gate 全序把 e-Gate 排前）⇒ owner 读到新堆顶 ⇒ 锚正确，无需 token。若 e 的 State 提交在 owner 的 State 读**之后**、而 e-Gate 仍在 s 前：结构性不可能——owner Gate→State 嵌套连续持锁，e 的 State 提交须排在 owner State CS 前后二者之一：排前 ⇒ 上半；排后 ⇒ e-Gate 亦排后（producer 禁持 State 等 Gate，序恒 State→Gate）⇒ 落下述窗内 case。
- **s < e-Gate < r**（复检后、释放前）：不可能——s 与 r 同一 Gate CS，Gate 互斥排除 e 插入。
- **r < e-Gate < p**（释放后、park 前，零函数调用窗）：e 的 unpark 置 token；该窗 owner 无消费点 ⇒ token 存续至 ⑧ ⇒ park 立即返回 ⇒ 回循环顶重采样（本轮锚旧但从未入睡）。
- **e-Gate > p**（park 后）：owner 已 parked ⇒ unpark 直接唤醒（M-5 主语义）⇒ 重采样。
- **虚假唤醒任意落点**：醒即回循环顶重采样；无 token 时 park_timeout 按锚继续——多余迭代有界（每 token ≤ 1 次假醒）。

waiter 侧同构：waiter 的可唤醒事件（P3/P4/P5）全部 Gate 内 + 摘槽先于 unpark ⇒ 对 waiter 的 r→p 窗同样被 token 封闭；waiter 无锚 ⇒ 无「睡满旧 deadline」态。承载机制要点：mutex HB 替代 SeqCst epoch 全序（Gate 互斥给出同样的 case-split 完备性），token 语义两案相同。P-1..P-5 对应不变量：P-1（复检先于状态读取）= P2′ 顺序；P-2（r→p 纯度）= ⑦⑧ 间无调用（实现纪律，测试 Z2 停靠钉）；P-3（生产者四站点全走 Gate + 双目标 unpark）= 第 3 章发布路径表 + grep 白名单闸；P-4/P-5（无 ABA 载体/枚举完备）由 INV-SLOT/INV-HANDLE 承担。

### 1.4 角色模型、「接管即检查」与基础路径适用关系

每 worker 的角色状态全集（每 worker 恰一态）：`STARTING → OWNER_ARMED | OWNER_BUSY | BACKUP | WAITER_PLAIN | RUNNING_PLAIN | EXITED`。其中 `OWNER_BUSY` 即 owner 正在执行 callback（`owner_armed=false`）；`BACKUP` 与 `WAITER_PLAIN` 均在 `waiters` 表内；`RUNNING_PLAIN` 为表外执行者。观察者集合 = {Timer Owner（恒武装或处于转换），Backup Observer（仅 owner 忙/未武装转换且存在在表空闲 waiter 时存在，恰一名）}；plain waiter 无超时纯 `park()` 而不承担 deadline 观察臂。

**「接管即检查」规范定位**：继任者被任命后的**首个 idle 协议入口必经 P2′④**（Gate→State ready 检查）先于任何 park 臂。观测义务在 owner 转移线性化点 τ 由旧 owner 无缝移交，移交的兑付动作即 ④ 检查；**「任命→直接 park」为禁止形态**。点火协议步归第 5 章 W-obs 协议工作量模型；完成 = 点火 + callback 时长（劳动力可用性披露，非墙钟承诺）。

**路径合并适用规则**：生产者通知路径采用第 3 章四站点同构终版（取代早期三站点单/双醒草稿）；idle 协议 P2′、backup 醒后 P2b、交接 P3′、stop P4′、close P5′ 与退出 P6′ 的合并终版统一见第 2 章，本文不并列保留与之冲突的旧版 P1/P2/P6 伪代码。

### 1.5 交接期间 register/cancel/close 交错矩阵

**主论证**：交接临界区（P3④/P6②，持 Gate）与其余全部 Gate 参与者互斥串行——producer 两段序（State 释放后取 Gate，第 3 章四站点）、close 两段序（Gate 先于 State，P5）、idle 嵌套（G⊃S，P2′④/P3②）⇒ 任一外部事件相对交接 CS 的线性化位置**二值**：完整先于或完整后于，无半个事件。四保证由此归约到两列核查：

- **唯一 owner**：`timer_owner` 赋值/转移/清除全在 Gate CS（INV-OWNER），外部事件不写该字段 ⇒ 交接 CS 原子性直接给出唯一性；「waiters 非空 ∧ timer_owner=None」不可达（下表逐行）。
- **无丢失 waiter**：table 成员 ⇔ park 义务（publish 入表先于 park，P2⑥；全部出队路径 P3④/P4③/P5④/P6②③ 同 CS 摘除并 unpark）⇒ 无「摘而不醒」、无「在表不达」；r→p 窗 token 兜底（本章 1.3）。
- **无重复槽位**：`wait_slot` 仅 Gate CS 内读写（INV-SLOT）⇒ swap_remove-修槽对在互斥下原子。
- **无 ready 滞留**：首入口 ④ 检查义务（见本章 1.4「接管即检查」与第 5 章 H-Z-r53）+ 下表 HB 链。

**交错矩阵**（锚 @aedab60；「先」= 完整完成于交接 CS 前，「后」= 完整完成于交接 CS 后）：

| 事件 | 先于交接 CS | 后于交接 CS |
|---|---|---|
| register :718/:708 | State push 先于交接（S→G 序 + Gate 全序）⇒ 继任者 P2④ 读堆必见（HB 链：register State CS < register Gate CS < 交接 CS < 继任者 State CS）；unpark 打旧 owner（退位中）⇒ token 随亡无害（U-Z1）；ready 滞留 = 无（首入口 ④ 检查兑付） | 继任者已是 owner ⇒ unpark 直达；arm 前窗 token 存续（本章 1.3 r→p 窗）；④/重采样见新条目 |
| cancel 赢家 :1113/:1127 | CAS 锁外已提交（#109）⇒ 堆顶可能成墓碑 ⇒ 继任者 ④ 墓碑跳过重锚（:854-870 形态）；被取消任务无执行义务，无滞留可言；cancel 不触 waiters ⇒ 槽面零影响 | 同形态；generation++ 失效陈旧锚；unpark 继任者重采样 |
| CAS 输家 / reclaim==0 / 拒绝路径 | 不通知（合法省略平移）⇒ 零 Gate 事件 ⇒ 零交错 | 同 |
| reclaim>0 :976 | State 重建先于交接 ⇒ 继任者读重建后堆（只删墓碑，无 ready 损失）；unpark 旧 owner 无害 | unpark 继任者，锚刷新 |
| close :887/:910 | close 的 Gate CS（③④）先于交接 ⇒ waiters 全摘全 unpark（P5④，见第 2 章）⇒ 交接 P6② pop 得空 ⇒ owner=None——闭闸后无点火义务（C-10 同族：无 worker 可执行即无观测义务）；已 unpark 者醒见 closed_g → EXIT（P2′②）；无丢 waiter（广播即达 + token 兜底） | 交接先 ⇒ 继任者已任命 ⇒ close ④ 广播 = owner（继任者）+ 全 waiters 摘除并 unpark ⇒ 醒见 closed_g → EXIT；P5⑥ 清堆与 register 的 State 线性化裁决现状平移（P5 锁序与幂等论证） |
| stop(target)（P4 形态，:1232 平移） | target=旧 owner：信标+unpark，死亡路径照常走 P6′（信标不阻塞 handler）；target=继任者 v：P4③ 摘 v 槽（若仍在表）+信标 ⇒ 交接 pop 得空或得他人，无重复任命（Gate 串行）；target=无关者：零交错 | 继任者醒见信标 → P6′ 正常入口 → 再继任（P6②）⇒ 每环先交接再退，无真空 |

**焦点 cell 步进推演**（最难 cell：panic 交接窗内 register 先到；W=2 {A,B}，T@d≤now 在堆）：

| t | 动作 | owner / waiters / 堆 | 保证核查 |
|---|---|---|---|
| t0 | A 框架步 panic，L3 catch 捕获，展开挂起 | A（垂死，义务未卸）/ {B} / {T} | 有界转换 = handler 白名单段（第 7 章 p6_prime_l3_safe） |
| t1 | register T′（更早 deadline）：State push → Gate gen++ → unpark(A) → token 落 A（A 不再 park，token 随线程亡，无害 U-Z1） | A / {B} / {T,T′} | designated waker = A（臂 B）恒在 |
| t2 | A handler P6′①–④：Gate ⇒ owner=B，B.pending_role=OWNER，B 出表 + 被移节点修槽，unpark(B)；unlock | B（未 arm）/ ∅ / {T,T′} | L-Z1 交接线性化；无重复槽（B 槽位同 CS 注销） |
| t3 | B 醒（token 先于 arm ⇒ park 立即返回）⇒ idle ② owner=自己 ⇒ ④ State CS：top_ready ⇒ claim T | B RUNNING / ∅ / {T′} | 臂 C；INV-PUBLISH 不适用（未 publish） |
| t4 | B 执行 T；waiters 空 ⇒ owner 自排空路径兑付 T′（第 5 章 W-obs 交接链项） | — | 无滞留 |
| t5 | join(A) 返回 Err(payload) ⇒ :1204 重抛 | — | G29-D6 join 面，payload 同一 |
| t6 | 终态核查 | 唯一 owner（t2 起恒 =B）；B 出表即醒（无丢失）；无重复槽；T/T′ 皆点火 | 四保证全过 |

## 2. 角色账目与 E1–E3/D1–D4 规则

### 2.1 backup 不变量、Gate 白名单增量与 M-R52 内存序

- **INV-BACKUP（成员约束）**：任意 Gate 线性化点，`backup = Some(b) ⇒ b ∈ waiters ∧ timer_owner.is_some() ∧ owner_armed == false`。全部赋值/清除在 Gate CS 内（与 INV-OWNER 同构论证：Gate 互斥串行化 check-then-act）。
- **INV-BACKUP-COVER（功能覆盖，选举方向）**：任意 Gate 线性化点，`timer_owner.is_some() ∧ owner_armed == false ∧ waiters ≠ ∅ ⇒ backup.is_some() ∨ timer_owner 处于有界转换`（有界转换 = 刚被任命未及首次 ④ State 复检的窗口；该窗口由转换方**协议强制**的 fresh-arm 饱和检查覆盖，见本章 2.6 臂 B′）。

**INV-BACKUP-COVER 的成立性逐点核对**（每个使前件成立的线性化点，后件在**同一 CS 出口**成立）：

| 前件成立点 | 机制 | 后件兑付 |
|---|---|---|
| E2：owner 领取时 waiters 为空 → 转 Busy（owner_armed=false） | P3′⑤/P2′④ | 同 CS 内 waiters=∅ ⇒ 前件不完整（∅ 表），无需 backup；首个 waiter publish 时由 E1 兑付 |
| E1：waiter publish 时 owner Busy ∧ backup=None | P2′⑥″ | publish + 选举同一 CS：publish 完成即 backup=Some(publisher) |
| E3：backup 节点被移出 waiters（stop/exit/claim/pop 继任） | P4′③/P6′③/P2b④/P6′② | 同 CS 内：若 owner Busy ∧ 余表 ≠ ∅ ⇒ 提升余表末位为 backup + unpark；否则 backup=None 且前件不再成立（余表 ∅）或 owner 可观察（armed/转换） |
| D1：owner 重新臂（armed=true） | P2′⑥′ | 同 CS 内 backup=None ⇒ 前件第二合取支失效，无需 backup |
| D2：交接 pop 到 backup | P3′④/P6′② | backup 身份移交为 owner（timer_owner=Some(v)），backup=None；v 转换覆盖 |
| D3：close 广播 | P5′④ | closed_g=true ⇒ 观察义务整体消灭（C-10 同族），backup 随表清扫=None |

E1–E3 与 D1–D4 线性化点总表（D4 = 懒降级自清，归角色账目写点全集）：

| # | 事件 | 位置（Gate CS 内） | 原子性依据 |
|---|---|---|---|
| E1 | backup 随 publish 当选 | P2′⑥″（publish + 选举同 CS） | Gate 互斥 check-then-set；INV-PUBLISH 前置 ④ 不受影响 |
| E2 | owner 转 Busy | P3′⑤/P2′④-claim-empty | 同 CS 置 owner_armed=false；此时表必空（交接规则） |
| E3 | backup 移除即席重选 | P4′③/P6′③/P2b④ | 移除+重选+unpark 同 CS；sticky token 封 r→p |
| D1 | owner 臂降级 backup | P2′⑥′ | 同 CS：owner_armed=true ∧ backup=None |
| D2 | backup 随 pop 接管为 owner | P3′④/P6′② | 身份移交单 CS：backup=None ∧ timer_owner=v |
| D3 | close 清扫 | P5′④ | 广播循环内清账 |
| D4 | 懒降级自清 | P2b⑤/分派第三支 | worker 自醒自降，Gate CS 内读改 |

**Gate 白名单增量**（本章 1.2 白名单 + 以下各项，均在白名单原语族内）：`owner_armed`/`backup` 读写、E3 提升（pop 末位 + 槽位改写 + unpark）、producer 双 unpark。**无新禁区触碰**：备份臂计算不含 Clock（M-R52-4）、不含堆访问（d_b 经既有 Gate⊃S 嵌套段读取，:854 形态）、不含分配/析构/callback/IO。

**M-R52 内存序表**（在 1.2 M-1..M-6 之上新增；零新增原子量）：

| 编号 | 访问点 | 序 | 理由 |
|---|---|---|---|
| M-R52-1 | `owner_armed` 读/写 | mutex 内普通 bool | Gate 互斥给出全序（M-2 同构）；读者全部在 Gate CS 内（P1′/P2′/P2b/E3） |
| M-R52-2 | `backup` 读/写 | mutex 内普通 Option | 同上；写点穷尽 = E1/E3/D1/D2/D3/P2b③⑤（全部 Gate CS） |
| M-R52-3 | backup 身份判定（醒后）`backup == Some(self.id)` | Gate CS 内读 | 不加 per-node 缓存（避免第二事实源/漂移面）；读路径已在 Gate CS，零额外同步代价 |
| M-R52-4 | backup 臂时钟取样 `now_s` | **Gate/State 双锁外**取样（C-12 纪律） | Clock 禁入锁内；`timeout = d_b.saturating_sub(now_s)`，饱和 0 = 已过期 → 立即醒重检（park_timeout 零时长语义） |
| M-R52-5 | E3 提升的 `unpark` | Gate CS 内 | sticky token（M-5）封 r→p 窗：被提升者若已醒/未 park，token 存续至其 park 立即返回（第 1 章 1.3 sticky 论证同样适用于 waiter 侧） |

### 2.2 统一 idle 协议 P2′ 与循环顶分派

```text
P2′ idle_protocol(w)：
  ① lock_gate()
  ② if closed_g ∨ w.stop.load(SeqCst)：unlock → EXIT（P6′）
  ③ if timer_owner.is_none()：timer_owner = Some(w.id)；owner_armed = false      // 首个 idle worker 成为 owner（Gate 串行 ⇒ check-then-set 原子）→ 转后续定稿/入表流程
  ④ State CS（Gate⊃S 嵌套，既有白名单方向）：
       if top_ready(s)：task = claim(s)                        // 有 ready work：绝不带工作入睡
          → 交接规则（先交接再执行，M-Z9 承重）：
            if waiters ≠ ∅：v = pop 末位；timer_owner = Some(v.id)；owner_armed = false
               if v 原为 backup：backup = None（D2）
               v.pending_role = OWNER；v.wait_slot = None（swap_remove + 修被移节点槽位）；v.unpark()
            → unlock(State+Gate) → run_callback（全锁外）→ 回循环顶 LP-1
       else：d = next_pending_deadline（跳墓碑，:854 形态）
  ⑤ if 本 worker 原 role = WorkWaiter（被 handoff 唤醒后落到此路径）：按 pending_role 分派后重入本协议
  ⑥ 发布/定稿（同 Gate CS）：
       ⑥′ 若 w 为（或将任）owner：owner_armed = true（D1）；若 backup.is_some() 则 backup = None（懒降级，不 unpark，见下）
       ⑥″ 若 w 为普通 publish（owner ≠ self）：
             若 wait_slot.is_none()：wait_slot = waiters.len()；waiters.push(w)；role = WorkWaiter（INV-PUBLISH 线性化点，④ 已核无 ready work）
             若 owner_armed == false ∧ backup.is_none()：backup = Some(w.id)（E1 选举，身份与入表同 CS）
  ⑦ unlock_gate()
  ⑧ park 臂（三分；锁外取样 now_s，Clock 禁入锁内）：
       - owner：park_timeout(d.saturating_sub(now_s))
       - backup（⑥″ 当选，或 E3 提升醒后保持）：按第 3 章 R1/R2 臂规则——d_b 有值则 park_timeout(timeout_b)，d_b=None 则无限 park()
       - plain waiter：park()（纯等工作：handoff/close/stop 唤醒；覆盖义务由 INV-BACKUP-COVER 归 owner/backup）
  ⑨ 醒后回循环顶（回 LP-1 分派；禁止携带旧锚直接再入睡）
```

**循环顶分派优先级（LP-1）**：

```text
stop/closed → EXIT（P6′）→ timer_owner == self → owner 路径（P3/P2′）
→ backup == Some(self) → backup 路径（P2b）
→ wait_slot.is_some() → 已在表（懒降级醒来的旧 backup / token 假醒）：④ 重检后按 ⑥′/⑥″/⑧ 重决
→ 其余：pending_role 分派（WORK/OWNER）→ fresh publish（⑥″）
```

- **懒降级披露（D1 不 unpark）**：旧 backup 醒后经分派第三支自降 plain；每 episode ≤1 次冗余醒（有界、零领取，入 rustdoc 义务）。不选急降级的原因：owner 每轮锚臂都触发会退化为周期互醒；懒降级频度 = episode 频度。
### 2.3 backup 醒后路径 P2b

```text
P2b backup_wake(w)：                                    // 分派条件：backup == Some(self)
  ① lock_gate()
  ② if closed_g ∨ w.stop：unlock → P6′（P6′③ 自清含 backup=None + E3）
  ③ if backup != Some(self)：unlock → 分派第三支（已在表 plain 分支）       // 懒降级醒来的旧 backup
  ④ State CS（Gate⊃S）：
       if top_ready：
         backup = None；E3（owner_busy 即 timer_owner.is_some() ∧ !owner_armed，且余表≠∅ ⇒ 提升末位为 backup 并 unpark；否则 backup=None）   // 同 CS 原子交接
         → claim → unlock(State) → unlock_gate() → run_callback（w 以普通 worker 身份执行，不接 owner）→ 回循环顶 LP-1
     else：d_b = next_pending_deadline（跳墓碑）
  ⑤ if owner_armed == true：backup = None → 解锁后回分派第三支（自降级；owner 已可观察）
  ⑥ 保持 backup → 解锁后按第 4 章 H1–H5 重新采样握手（或重入本轮臂规则）；d_b=None 时执行第 3 章 R2 无限 park()
```

- backup 领取**不改 owner 唯一性**（INV-OWNER 零触碰）；领取语义与 tick pop 同锁同形（:742）。「竞争领取」= State 互斥下 claim 竞争，输者经各自 ④ 重检收敛，无饿死。
- **空堆重臂纪律（R2）**：④ 无 ready 且 `d_b == None` 时执行无限 `park()`，不周期醒检；醒后一律回循环顶重检（E3 提升转换段除外，其醒后首入口必经 State 重检），禁复用旧 `d_b`。
### 2.4 owner 醒循环 P3 与交接增量（P3′）

```text
P3 owner_wake(w)：                                        // w 醒后分派确认 timer_owner == Some(self)
  loop {
    ① lock_gate(); if closed_g ∨ w.stop → unlock → EXIT（P6′）
    ② State CS（Gate→State）：if top_ready(s)：task = claim(s) else { unlock×2 → 转 P2′ 重锚/park }
    ③ unlock(State)
    ④ if waiters 非空：                                    // 先交接再执行
         v = waiters 末位；swap_remove + 修 v.wait_slot（INV-SLOT）
         if v 原即 backup：backup = None（D2：backup 随 pop 接管为 owner-transitioning）
         timer_owner = Some(v.id)；owner_armed = false；v.pending_role = OWNER；v.wait_slot = None
         v.handle.unpark()（句柄已发布时）                  // Gate 内定向；交接 unpark 不适用 self-exclusion
         unlock_gate(); run_callback(task)（全锁外）        // w 变为普通执行者
         → 回循环顶 LP-1（此后 w 走 P2′：owner ≠ 自己 ⇒ 成在表 waiter 或领工）
    ⑤ else（waiters 空，E2：owner 转 Busy 唯一直接执行入口）：
         owner_armed = false（E2 显式置位）                 // owner 领取时表非空必走 ④ 交接，故 OWNER_BUSY ∧ waiters≠∅ 不可达
         unlock_gate(); run_callback(task)（全锁外）
         → 回循环顶 LP-1                                  // 期间收到的 token 保留；返回后禁沿用旧锚
  }
```

- **P3′ 交接增量与覆盖保留**：pop 到 plain waiter 时 `backup` **保留**，用于覆盖继任者 v 的转换窗（以及锚事件先到时由 backup 被双醒重臂）；保留的代价 = backup 在新 owner 臂后 D1 懒降级，每 episode ≤1 次冗余醒（与 D1 同账）。owner 处于 `owner_armed=false` 且 `timer_owner=Some(self)` 时由 P2′④ 与 P3 共同构成 owner 路径，回 LP-1 时按 `timer_owner==self` 分支统一汇入。
- 接力终止：某轮 ② 发现无 ready work ⇒ 持 owner 角色重锚 park，链自然终止；每 waiter 每 episode 至多被 unpark 一次（T-Z5 断言）。
- 交接与前交错的并发安全：v 被移出 waiters 先于 unpark（Gate 内）；v 若在「publish 后、park 前」窗收到 token ⇒ park 立即返回（同本章 1.3 r→p 论证）。
- producer 锚事件落在交接窗：timer_owner 已 = v ⇒ 站点 unpark 打向 v 的 handle（及保留的 backup）；v 尚未 arm ⇒ token 存续到其 arm 后首 park ⇒ 立即醒重采样。
### 2.5 stop、close 与退出路径终版（P4/P5/P6 合并 P4′/P5′/P6′）

#### P4 指定 worker stop（合并 P4′）

```text
P4 stop(target)：
  ① lock_gate()
  ② target.stop.store(true, SeqCst)                        // 信标 store 在 Gate CS（#72 原子序不变）
  ③ if target.wait_slot = Some(i)：swap_remove(i) + 修被移动节点槽位（O(1) 摘除，INV-SLOT）
     if target 原为 backup：backup = None + E3 原子重选（owner 仍 busy 且余表非空 ⇒ 提升新 backup 并 unpark）
  ④ if target.handle 已发布：target.handle.unpark()        // 定向 unpark ×1；运行中 callback 不受影响（非中断语义，G29-D2 保持）
  ⑤ unlock_gate()
```

- 目标无论 owner/backup/waiter/running 都醒或带 token：醒后循环顶见信标 → EXIT（P6′）。若 target 为 busy owner（owner_armed=false）时 target 不在 waiters 内，`timer_owner` 保留至 owner 返回后走 P6′ 退位继任，期间 backup 覆盖持续。
- 不 join 合同保持（G29-D3/D4）：Drop 语义逐字；无关 worker 不被 stop 唤醒（每站点/入口定向唤醒，stop 虚假醒收窄）。测试 teardown 镜像本路径（现状镜像关系平移）。

#### P5 close（合并 P5′）

```text
P5 close()：
  ① lock_gate()
  ② if closed_g：unlock_gate() → 转 State 侧幂等早退（现状 :890 形态）
  ③ closed_g = true
  ④ 广播清扫：unpark(timer_owner if any)；对每个 waiter：swap_remove 全部 + 修槽位 + unpark；
     backup = None（D3：同一循环同一 CS 顺带清账）
     —— O(W) 生命周期广播（不计入 producer 双醒 ≤2 额度，单独记账）
  ⑤ unlock_gate()
  ⑥ State CS（现状 :887-905 形态）：closed = true；std::mem::take(heap)；scanned_epoch = cancel_epoch 快照
  ⑦ 锁外 retire 循环（CANCELLED）+ 析构（现状逐字；额度回收 #58 恰好一次保持）
  ⑧ 不 join、不等在途回调（G29-D3/D4/D5 逐字保持）；幂等；回调内重入合法（重入时 ② 早退 + ⑥ 幂等）
```

- **Gate 先于 State**：close 先取 Gate 完成 `closed_g` 发布与名册广播、释放后再取 State 清堆，与 idle 协议的 Gate→State 嵌套在全序上相容（若反向持 State 等 Gate 则构成 ABBA 死锁）。
- 在途回调不受影响：callback 全锁外执行，返回后回循环顶见 closed_g/stop → EXIT；其任务已被 ⑥ 清堆回收额度（retire 恰好一次，#58 保持）。
- close 窗口内 register 交错：register 的 State.closed 检查与 ⑥ 同锁线性化——先于 ⑥ 提交的注册被 ⑥ 清堆；后于 ⑥ 的注册得 Err(Closed)。④ 广播覆盖全部已入表 parked worker，token 存续封闭其后 park 窗。

#### P6 退出与死前交接（合并 P6′；含 backup 账）

```text
P6′ exit(w, panic_tag)：                                   // 入口 = stop/closed 正常退出、L2 panic handler、L3 panic handler
  ① lock_gate()（中毒恢复 into_inner；L3 handler 内经 p6_prime_l3_safe 安全包装，见第 7 章）
  ② if timer_owner == Some(w.id)：                          // owner 退位 → O(1) 继任选择
       先完成 self 槽位/身份清理，再 if let Some(v) = waiters.pop 末位：
          timer_owner = Some(v.id)；owner_armed = false；v.pending_role = OWNER
          if v 原为 backup：backup = None（D2：身份原子移交 owner；余表若仍满足 owner busy 条件按 E3/INV 规则补齐）
          v.wait_slot = None；v.unpark()（句柄已发布时）
       else：timer_owner = None（后续第一个 idle worker 按 P2′③ 接管）
  ③ if backup == Some(w.id) 或 self 仍在 waiters：
       摘除 self 槽位（swap_remove + 修槽位，INV-SLOT）；
       if backup == Some(w.id)：backup = None + E3 原子重选（owner busy 且余表非空 ⇒ 提升 C 并 unpark(C)，C ≠ self）
       若 owner 转 owner 继任后余表存在 backup 需求亦按 INV-BACKUP 同 CS 收敛
  ④ role = Exited；w.wait_slot = None；unlock_gate()
  ⑤ 线程结束：正常入口 return（join 得 Ok）；L3 panic 入口 resume_unwind(原 payload)（L3 不增 panic_count）；
     L2 panic 入口先 panics++ 再交接 return（G29-D6 形态不变）
```

- 正常退出口（stop/closed）与 panic 入口共用 ①–④；无 waiter 时 owner 置空且 `backup` 按 INV-BACKUP 同步为 None ⇒ 无幽灵账、无 worker 态义务消灭（C-10 同族）。
- **panic 入口承重序**：L2（tick catch）与 L3（新增外层 loop-step catch）都必须在 `return` / `resume_unwind` 之前完成 P6′ 交接并通过自洽验证；交接实现走第 7 章 `p6_prime_l3_safe`（单 Gate 锁 + `into_inner` + 内层二次 catch 失败即 `abort()` 兜底）。backup 自身框架步 panic 时同理由 E3/交接把覆盖移交非 self 承接者（T-ZB4 规格）。
### 2.6 三角色五形态迁移状态机与 INV-DUAL 证明

角色全集（每 worker 恰一态）：`STARTING → OWNER_ARMED | OWNER_BUSY | BACKUP | WAITER_PLAIN | RUNNING_PLAIN | EXITED`。（OWNER_BUSY 即 RUNNING 中的 owner 态；BACKUP/WAITER_PLAIN = waiter 表内两态；RUNNING_PLAIN = 表外执行者。）

**五形态 × 角色迁移表**（每格：→ 目标态 ∣ Gate 动作 ∣ 覆盖承接）：

| 形态＼角色 | OWNER_ARMED | OWNER_BUSY | BACKUP | WAITER_PLAIN | RUNNING_PLAIN |
|---|---|---|---|---|---|
| **callback 返回**（回 idle 协议） | 不适用（未在跑） | → P2′：有 ready∧表≠∅ → 交接（变 RUNNING_PLAIN，owner=v）；有 ready∧表∅ → 保持 BUSY 再跑；无 ready → **OWNER_ARMED**（D1 降级 backup） | 不适用（未在跑） | 不适用 | → P2′④ 领取（臂C）或 publish：E1 当选 → **BACKUP**（臂至 d_b）/ plain → **WAITER_PLAIN** |
| **stop（定向信标+unpark）** | → 醒见信标 → **EXITED**（P6′② 继任 pop：v=backup 则 D2 身份移交） | 信标置位不中断；callback 返回后 → **EXITED**（同左继任） | → 醒见信标 → **EXITED**（P4′③/P6′③：E3 重选） | 同左（E3 仅在 owner Busy 时需要） | 信标照置；callback 返回后 → **EXITED**（无表务） |
| **自然退出**（循环顶见信标/关闸） | 同 stop 行 | 同 stop 行 | → **EXITED**（P6′③ 自清 + E3） | → **EXITED**（自清） | → **EXITED** |
| **panic（框架步；callback panic 归 L1 不入本表）** | unwind→L3 handler→P6′①-④（继任/D2）→resume_unwind→**EXITED** | Busy 态无框架步；panic 必发生在返回后（同 OWNER_ARMED 行） | handler：E3 重选 → resume_unwind → **EXITED** | handler 自清 → **EXITED** | handler 无表务 → **EXITED** |
| **close（Gate 广播）** | token → 醒见 closed_g → **EXITED** | callback 返回 → 醒见 closed_g → **EXITED**（D3：backup 已随广播清账） | 广播摘槽+unpark → 醒 → **EXITED** | 同左 | callback 返回 → 醒 → **EXITED** |

迁移完备性：每格唯一迁移族，无「未定义」格。**不可达态排除**：`OWNER_BUSY ∧ waiters≠∅ ∧ backup=None` 违反 INV-BACKUP-COVER；唯一成因入口 E2 在表空时成立，表非空领取走交接（M-Z9）⇒ 不可达（本章 2.6 推论 C-1）。
> **INV-DUAL（owner+backup 双覆盖）**：任意 Gate 线性化点 λ，记 e* = 堆内最早有效 deadline 的 PENDING 条目（无则本不变量对 e* 空真），W_idle = 非 owner 的非 RUNNING worker 全体（waiters 表）：
>
> - **臂 A′（owner 武装）**：owner_armed=true ⇒ owner parked 且臂超时目标 ≤ deadline(e*) ∨ token 封闭的重臂转换（四落点封闭见第 1 章 1.3）。
> - **臂 A″（backup 武装）**：owner_armed=false ∧ timer_owner.is_some() ∧ W_idle ≠ ∅ ⇒ 恰一 backup∈W_idle 已按超时目标 `arm ≤ deadline(e*)` 武装 ∨ backup 处于有界重臂/重选转换（E3 提升后 ρ_wake+C_gate 内达；锚更新由四站点双醒强制传播（第 3 章））。
> - **臂 B′（有界转换义务）**：owner 或 backup 处于 Gate CS / r→p 窗 / 醒后重检前，其协议强制重采样（sticky token 或 fresh-arm 饱和：park_timeout(≤0) 立即返回）先于任何再 park。
> - **臂 C（in-flight）**：某 worker claim→callback 间（State CS 内刚 pop），与基座 claim 语义相同。
> - **条件句（劳动力界，诚实申报）**：owner_armed=false ∧ W_idle=∅（全部非 owner worker 忙）⇒ e* 的执行延迟 ≤ 剩余 callback 时长（劳动力可用性界，劳动力可用性披露口径；**现状全员观测实现同窗存在**：全员忙时同样无人臂守，属 Z 协议既有披露而非新退化）。
> - **双撤除排除**：不存在交错使臂 A′ 与 A″ 的持有者同时消失而覆盖无承接——owner 与 backup 的全部身份变更点（E1/E2/E3/D1/D2/D3）在 Gate 全序上串行，且每个变更 CS 出口处臂 A′/A″/B′ 重新成立或条件句如实接管。

与 1.1 INV-COVER 的关系：臂 A′/B′/C 语义承袭三臂之 A/B/C；臂 A″ 新增；原臂 B 中「owner 忙 = 臂 B 延迟 ≤ 剩余 callback」在 W_idle≠∅ 时由臂 A″ 承接观察义务（观察与重采步骤归第 5 章 W-duo 模型，非墙钟上界）——即残留窗 R-Z1 的条件性闭合。
**引理 D-串行**（新证）：身份账（timer_owner/backup/owner_armed）全部写点 = E1/E2/E3/D1/D2/D3/D4，全在 Gate CS ⇒ 任意两写点全序可比、无并发写窗（M-R52-1/2 + Gate 互斥，INV-OWNER 同构）。

**引理 D-传播**（新证）：owner Busy 期间任何锚变化（第 3 章四站点）⇒ backup token 已交付（双醒 backup 路）⇒ 醒后 P2b④ 重读 State ⇒ 臂新鲜。反例封闭：backup 路 unpark 缺失则 (d_b−d′) 窗内多睡至旧锚（M-ZB-f） → T-ZB5 红（M-ZB-f）。

**逐形态覆盖承接**：

1. **owner callback 期间到期**（T-ZB1）：E2 后首个 publish 触发 E1 → 臂 A″；到期 → backup 醒 → P2b④ claim → 臂 C。协议工作量按第 5 章 W-duo 计，实际完成时刻按四句式合同②④实测；表空 → 条件句。
2. **owner 忙期间 stop(owner)**：信标非中断；返回后 P6′② 继任：pop 到 backup ⇒ D2 零断档；pop 到 plain ⇒ backup 保留覆盖转换窗（A″+B′）。
3. **backup stop/自然退出**（T-ZB3）：同 CS E3：余表≠∅ ⇒ 新 backup 臂（重选转换增加一次 token 醒与一次 Gate 获取（协议步计））；余表=∅ ⇒ 条件句。移除与重选同 CS（引理 D-串行）⇒ 无「双 backup/无 backup 空窗」中间态可被观察。
4. **backup panic**（T-ZB4）：handler ub 行先重选后 resume_unwind ⇒ 承接先于任何跨线程可观察点（u0-u6 继承）。
5. **close**：D3 清账 + closed ⇒ 义务消灭（C-10 同族）。

**推论 C-1（Busy-with-waiters 不可达）**：`OWNER_BUSY ∧ waiters≠∅` 的成因必经「owner 领取时表空」（E2），其后任一 worker 入表即 E1 选举 → INV-BACKUP-COVER 兑付 ⇒ 不存在「Busy ∧ 有表 ∧ 无 backup」线性化点。变异钉：M-Z9（交接缺失）对应测试规格 T-Z4 判红；M-ZB-a（选举缺失）由 T-ZB1 判红。

**推论 C-2（双撤除排除，完备枚举）**：owner 覆盖撤除 = {交接（承接者 v 同 CS）、转 Busy（义务移交 backup 账/条件句/E1）、退位死亡（P6′② 同 CS）、close}；backup 覆盖撤除 = {退出/stop（E3 同 CS）、claim（P2b④ 同 CS）、接管为 owner（D2：以 owner 身份续）、owner 臂（D1：归还 A′）、close}。每事件承接动作与其触发同 Gate CS（引理 D-串行）⇒ 任何交错前缀上「双覆盖皆空 ∧ 义务存续」不可达。枚举完备性 = 写点穷尽（引理 D-串行）。
**「双撤除排除」反例攻击自查**：

攻击 1（双 stop 并发）：stop 序 Gate 串行；owner 侧不中断、B 侧立即退 + E3 ⇒ owner 返回退位时 P6′② 再继任 ⇒ 任意时刻 ≥1 承接。非反例。
攻击 2（E3 提升者未醒窗）：= 臂 B′ 有界转换（强制 fresh ④ 先于任何 park，token 饱和兜底）⇒ 被 B′ 承接非撤除；其「有界」依赖 ⑦⑧ 间零调用纪律（见第 4 章 4.5 白名单论证）。
攻击 3（无限 callback + 恒新 publisher）：旧 backup 醒后分派第三支重决，无漏醒；双醒窗 ≤ 1 episode，T-ZB2a/b 与冗余醒上界断言。
### 2.7 退化条款

证明责任见本章 2.6（C-1/C-2 与 D-串行/D-传播）。若发现未枚举交错击穿 INV-BACKUP-COVER：**退化 = 全 waiter 有界重检**（备选 B 形态：全员臂改为有界 `park_timeout` 重检；改动局部 = ⑧ 并入有界重检臂并撤 E1/E3 特例）；发现即升级并在票面登记，禁以「罕见」降级、禁静默留空窗。

## 3. 空堆规则、发布路径穷举与四站点通知

### 3.1 空堆臂规则 R1–R4

```text
d_b = next_pending_deadline()            // State 锁下读取，跳墓碑（:854 形态；tombstone 判定 SeqCst load :858-861）
timeout_b = match d_b {
    Some(d)  => d.saturating_sub(now_s), // max(0, deadline − now)：有界 park_timeout；饱和 0 = 已过期 ⇒ 超时目标到期即入重检路径（实际重运行时刻按第 5 章合同②不承诺）
    None     => ∞,                       // 空堆：无限 park()，正确性依赖 sticky unpark 与 R3 通知完备性
}
```

- **R1（有 deadline）**：有最近有效 deadline ⇒ backup 按 max(0, deadline − now) 有界 park_timeout（裁决原文「park_timeout」句）。
- **R2（空堆）**：`next_pending_deadline() == None` ⇒ backup `park()`（无限期）。空堆没有待观察 deadline，无须周期醒检；唯一合法醒源 = sticky token（任何站点 unpark 先于 park ⇒ park 立即返回）。
- **R3（空堆→非空通知义务）**：任何能使有效 deadline 从无到有的**成功发布路径**，必须经 producer 通知协议（Gate CS：generation++ → unpark(owner) → unpark(backup)）唤醒当前 owner 与存在的 backup。
- **R4（漏通知处置）**：若存在「空堆但存在未被 producer 通知覆盖的未来有效 deadline」的真实路径 ⇒ 修复该发布路径（纳入通知站点），**禁止恢复周期轮询**（裁决原文）。

### 3.2 四站点同构通知算法（最终 P1 视图）

```text
P1 四站点同构通知（register 站点 1 / cancel 赢家站点 2 / reclaim>0 站点 3 / Every 重臂站点 4）：
  ① State CS：堆/有效性变更（push / CAS 后 epoch++ / reclaim 重建；reclaim 保持 reclaimed>0 才进站条件）
  ② 释放 State（producer 恒定 State→Gate 顺序两段，禁持 State 等 Gate）
  ③ lock_gate()（中毒恢复 into_inner）
  ④ generation += 1                              // 无条件执行，self-exclusion 不豁免代数递增（M-R53-1）
  ⑤ if timer_owner 有值且 timer_owner.id != self_worker_id（句柄已发布）：unpark(timer_owner)   // 定向，≤1
     if backup 有值且 backup_id != self_worker_id：unpark(backup)                           // 定向，≤1
     —— 同一 Gate CS 内 gen++ 严格先于两路 unpark（M-R53-5）；合计每事件 ≤2 定向 unpark
  ⑥ unlock_gate()
```

- 外部 producer 线程 `self_worker_id = None`；worker 线程闭包 `self_worker_id = Some(w.id)`。O(1) `Option<WorkerId>` 比较，零遍历、零分配、零 OS tid 查询。两路目标若同时存在（不同 id）则各 unpark 一次；`gen++` 与 unpark 不拆 CS。
- 失败省略：close 拒绝路径 / 容量拒绝 / cancel CAS 输家 / `reclaimed == 0` 均无有效堆集新增 ⇒ 不通知（现状合法省略平移）；close 后 register 得 Err(Closed) 无 push、Every 重臂复核 :812 不通过则不 push（见 3.3 P-G）。
### 3.3 发布路径穷举表（P-A..P-G 与 R3 完备性论证）

堆条目唯一创建原语 = `heap.push`。全库检索实测：产品面 push 站点恰两处 = **:708（register）**、**:818（Every 周期重臂）**；reclaim 重建为本地 `kept.push` 后整体替换 `s.heap = BinaryHeap::from(kept)`（条目集 ⊆ 原堆，非堆上新增）；cfg(test) 直推不在产品合同面。

| # | 路径 | 堆效果 | 线性化点 | 现码通知点 | 空堆→非空？ | Z 规范判定 |
|---|---|---|---|---|---|---|
| P-A | register 成功（try_after :564 → register :672 → push :708） | 新增 PENDING 条目 | push :708（State CS 内） | unlock 后 :718 ⇒ Z 站点 1（四站点同构通知） | **是** | ✔ 已覆盖 |
| P-A-err | register 失败（AdmissionError::Full :700-704 / Err(Closed)） | 无堆变更 | — | — | 否 | 无义务 |
| P-B | **Every 重臂**（fire → 回调后复核 :812 → push :818） | 回调窗内堆可空（本条目已 pop，他条目可已 cancel 尽）⇒ push 使堆空→非空 | push :818（State CS 内） | **无通知**（现码 :822-823 注释「不 notify：重臂只会把 deadline 推后」） | **是（条件性）** | 现码缺通知 ⇒ **Z 站点 4 强制通知（本章 3.4）** |
| P-C | reclaim>0（:930-976） | 仅删墓碑（kept ⊆ 原堆，且全为 PENDING 才保留） | 重建（State CS） | :976（reclaimed>0 才通知） | 否（墓碑在 next_pending_deadline 口径本不计入 ⇒ 有效性集不变） | ✔ 非空堆→非空；Z 站点 3 保留为锚传播冗余（保守），非 R3 依赖 |
| P-D | cancel 赢家（:1107 → retire CAS（:428 形态，锁外）→ epoch++ :1125） | 有效性删除（PENDING→CANCELLED） | CAS（锁外） | :1127 | 否（只消灭 deadline） | 无空堆转非空 R3 义务；锚后移失效传播由站点 2 四站点协议承担 |
| P-E | TaskHandle::drop :1157 → cancel_inner(false) | 同 P-D（静默取消；notify 在 emit 判断外 :1127 照发） | CAS | :1127 | 否 | 同 P-D |
| P-F | stop / WorkerHandle::drop（信标 :1215-1232） | 无堆变更 | 信标置位（State CS） | :1232 定向 | 否 | 无空堆发布义务；由 P4′ 定向醒目标 |
| P-G | close :887 | 清空堆 + closed=true | closed 置位（State CS） | 广播 :910 | 义务消灭 | 无义务（close 后 register Err(Closed) 无 push；重臂复核 :812 摘除；INV-DUAL 义务消灭条款） |

**完备性论证**：有效 deadline 从无到有 ⇔ 出现 PENDING push 且 push 时 `next_pending_deadline()` 原为 None。push 站点穷尽 = {:708, :818}（grep 实测）；条目复活不存在（任务状态机单向 PENDING→CANCELLED/DONE，#58/#109）。∴ 候选仅 P-A（已通知）、P-B（漏通知）——恰一条漏通知路径，无第二例。

### 3.4 站点 4 修复条款与通知义务（R4）

Z 采用 owner + backup 双集中观察者后，纯 worker 去中心重臂不再自动等价于「存在在睡观察者已知新锚」：当重臂线程本身只是 plain 执行者而当前 backup 恰在空堆无限 park 上时，必须由站点 4 显式投递 token 唤醒 backup 重采样。R3/R4 的通知义务为协议强制义务，不得以「回调重臂只会推后 deadline」的局部直觉省略。

**确定性构造**（T-ZB2b 判别场景，第 8 章 T-ZB2b）：owner A 执行长 Once 回调持住；backup B 领取已到期 Every 任务 T（P2b④：清账 + E3 提升 C + claim，堆转空）；C 经 handshake 于 H2 读得 None ⇒ 无限 park；B 回调返回 ⇒ 重臂 push :818（空→非空）；无站点 4 ⇒ C 不醒、A 不返 ⇒ T@next 滞留至 A 返回（无界窗）。修复后：重臂进站 ⇒ C token 醒 ⇒ H1-H5 重臂至 next ⇒ 窗闭合。

**修复条款（文档层，非产品码）**：四站点通知集合：register :718 / **Every 重臂 :818** / cancel 赢家 :1127 / reclaim>0 :976。四站点同构（Gate CS 内 generation++ + ≤2 定向 unpark），唯 worker 侧站点（reclaim / 重臂——producer 即 worker 线程）统一采用 `self_worker_id` 筛选（见第 7 章）：目标 worker id == producer 自身 id 时跳过该路 unpark（RUNNING 线程 unpark = token 置位无害但纯冗余；外部 producer 的 `self_worker_id=None`，恒不匹配任何 worker id）。额度：每站点 ≤2 定向 unpark 不变（见第 6 章双醒记账表）；close 广播单独记账不变。

**成本披露**：重臂站点增量 = 每次 Every fire +1 Gate CS + ≤2 unpark（回调成本主导路径，非热路径）；#52 Cancel 合同零触碰；prereg M-R52-2 / M-R52-4 面扩重臂站点（见第 9 章 9.5 prereg 指标），尾延迟增量未测 ⇒ U-ZC-1（UNVERIFIED，如实保留）。

**成本披露**：重臂站点增量 = 每次 Every fire +1 Gate CS + ≤2 unpark（回调成本主导路径，非热路径）；#52 Cancel 合同零触碰；prereg M-R52-2 / M-R52-4 面扩重臂站点（第 9 章 prereg），尾延迟增量未测 ⇒ U-ZC-1（UNVERIFIED，见第 10 章）。

## 4. H1–H5 handshake 与 arm 三相生命周期

### 4.1 arm 三相定义、生命周期图与判定分账

backup arm 生命周期由线程本地栈上相位变量 `phase` 表达，Gate/State 零新增生产字段。相位变量初值 `none`，取值与物理区间唯一对应如下：

| 相 | 定义 | 物理段 |
|---|---|---|
| **arm committed**（事件性标记） | LP-COMMIT 兑付：w 曾在持 Gate 的 H3 CS 内验证 `backup==Some(w.id) ∧ generation==g0 ∧ ¬closed_g ∧ ¬w.stop` 并已离开该 CS。只标记「本轮已提交过」，**不承载「仍有效/仍在睡」语义** | H3 CS 出口置位（相位区间：H3 出口 → H5 进入点，含 H4） |
| **arm pending**（相位） | committed ∧ 本轮 park 尚未返回——「返回」三因互斥穷尽：token 消费 ∨ park_timeout 自然到期 ∨ spurious return（不消费 token）；三相一律使本轮 arm discharged。本相位只覆盖 H5 睡中段（H4 属 committed 段）；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 | H5 进入点 → H5 返回点（矩阵 B4） |
| **arm discharged**（相位） | **本轮 park 已返回即 discharged——无论返回原因是 token 消费、park_timeout 自然到期还是 spurious 虚假返回（timeout 返回即 discharged，零 token 消费也算；spurious 不消费 token、不伪装成 timeout，同样一律 discharged）**；本轮观察义务已兑付 ⇒ 线程必须进入重检路径（循环顶分派 → P2b④ 或 H1 重臂），旧臂不得再被当作当前等待臂：禁按旧 d_b 续睡、禁携带旧锚复用（「禁止携带旧锚直接入睡」禁令同样适用于 backup） | H5 返回点 → 循环顶分派消化 |

生命周期图（单线程顺序推进；中断路径单列）：

```text
none ──H3 全复核过──► committed ──H5 进入点──► pending ──token / timeout / spurious 返回──► discharged
  ▲                                                                    │
  └────────────── 循环顶分派消化（P2b④ 领取 / H1 重臂 / 自降 plain）◄────┘
中断：H3 复核败 ⇒ 回 H1（本轮无 committed，无相）；身份变更（E3/D2/stop 摘除）/closed ⇒ discharged
      + EXIT 或弃臂（按第 6 章场景 4/5 与交错 5 承接）
```

**有效性与通知资格分账（判定规则）**：

- **pending 判定式**：`pending ⇔ committed ∧ ¬returned`，其中 `returned ≡ 本轮 park 返回`（token 消费 ∨ timeout 到期 ∨ spurious 虚假返回，三源任一返回即置 returned）。`committed`、`pending`、`discharged` 均为 backup 线程本地栈上相位，不占用 Gate 字段。
- **两职责严格分账**：Gate 瞬时身份谓词（`backup == Some(self)`、`closed_g`、`w.stop`）只承担 **producer 通知资格与身份承接**判定，不承担「当前臂是否仍有效」判定；当前臂有效性由 backup 自身重检协议兑付（H2 新鲜堆视图、H3 `generation == g0` 复核、token 强制重采）。
- **失效事件归属**：使已提交臂失效的事件分为身份/关闸类（E3/D1/D2/D3/P4′③ 等 Gate CS 内写点，伴随同 CS 身份承接）与 producer 代数类（四站点 `generation++` + 同 CS unpark）两支，覆盖全部写点；两支都不靠「Gate 瞬时读」直接判臂有效，只负责触发通知/承接，由 backup 重检路径收敛。
### 4.2 H1–H5 规范算法（内嵌三相迁移）与初选快径

```text
H0（循环顶分派入 backup 路径：backup == Some(w.id)；进入本轮时 phase = none 或 discharged，不得为 pending）
│
H1 身份确认与代读 [Gate 单锁 → H1 尾即释放 | mutex acquire/release 全序；无原子量]
│   lock_gate()
│   复核：¬closed_g ∧ ¬w.stop ∧ backup == Some(w.id)
│   g0 ← generation                       // 快照代数
│   任一复核失败 → unlock_gate() → 回循环顶分派（closed→EXIT / stop→EXIT / 非 backup→第三支自降 plain）
│   unlock_gate()
│
H2 锚采样 [State 单锁 → H2 尾即释放 | mutex 全序；堆内 task.state 读 = SeqCst load（:858-861 形态）]
│   lock_state()
│   d_b ← next_pending_deadline()         // 跳墓碑（:854 形态）：最近有效 deadline + 取消可见性
│   unlock_state()                        // 禁持 State 等 Gate
│   // d_b == None ⇒ 空堆臂变体：H5 用 park() 无限等（R2）；H4 定时差值仅在 Some(d) 时形成超时目标
│
H3 复核与提交 [Gate 单锁 → 复核失败先释放 | mutex 全序]
│   lock_gate()
│   复核：¬closed_g ∧ ¬w.stop ∧ backup == Some(w.id) ∧ generation == g0
│   任一失败 → unlock_gate() → 弃 d_b（不得携带复用）→ 回 H1
│   全部成立 ⇒ arm 提交（线性化点 LP-COMMIT = 本 Gate CS 出口）
│   CS 出口：phase ← committed             // 相位区间：H3 出口 → H5 进入点（含 H4）
│   unlock_gate()
│
H4 臂值计算 [零锁 | Clock 采样为无同步普通读（C-12：Clock 禁入调度器锁）；phase 仍为 committed]
│   now_s ← Clock.sample()（双锁外取样）
│   timeout ← d_b.map(|d| d.saturating_sub(now_s))   // Some(d)→Some(max(0,d−now_s))，饱和 0 = 超时目标到期即入重检（实际重运行时刻不承诺，第 5 章合同②）；None→None
│   // H3 unlock 至 H5 之间的中间路径 = {phase 栈写, Clock 采样, saturating_sub}：零锁、零阻塞、零 token 消费
│
H5 park [零锁；进入点 phase ← pending；sticky token 唯一可能消费点]
│   park 进入点：phase ← pending
│   gate_park(timeout 或 None)            // 薄包装内部调 park_timeout(timeout) / park()（空堆无限；第 3 章 R2）；返回三源：token / timeout / spurious
│   park 返回点（醒后第一语句，先于循环顶分派）：phase ← discharged —— 不分返回原因
│     · token 消费 / timeout 自然到期 / spurious 虚假返回三源一律 discharged（spurious 不消费 token、不计 timeout）；
│     · spurious 不消费 token：若原 token 仍在，下一次 park 立即早醒一次（多付一次重检，安全向）；三源归因不影响迁移——
│       返回即 discharged，未消费 token 经 sticky 存续兜底（其后任何 park 立即返回）
│
醒后 → 回循环顶分派（LP-1：closed/stop 最优先）→ P2b④（State（Gate⊃S 既有白名单方向）：ready ⇒ 清账 + E3 + claim；否则 ⇒ 回 H1 重臂）
H0 分派前置（单线程顺序性推论）：仅 phase ∈ {none, discharged} 可达 H1；
  phase == pending ⇒ 线程必处于 H5 睡中段（H3–H4 属 committed 段，同样不在循环顶），结构上不在循环顶 ⇒ H1 不可达
分派禁令：phase == discharged ⇒ 必经 P2b④ 或 H1 重臂后再睡；禁按旧 d_b 续睡/复用（mutation 判别见第 8 章 M-ZC-g / M-ZC-h）
```
初选快径（E1 当选兼作 H1）不变：当选 CS 出口 phase ← none（本轮尚无提交），随后走 H2–H5 与上同。

**初选快径（完整形式）**：E1 当选发生在 P2′⑥″ 的 Gate CS 内（入表 + `backup=Some` 同 CS）。当选线程已在 Gate 内 ⇒ 选举 CS 直接兼作 H1（身份确认与 `g0` 读取同 CS 兑付），CS 出口 `phase ← none`（本轮尚无提交），随后释放 Gate 进 H2——避免一次冗余 Gate 获取。五步语义与上述 H2–H5 完全一致。

### 4.3 线性化点登记与单调性

| 线性化点 | 时刻 | 语义 |
|---|---|---|
| LP-H1 | H1 CS 内读 `generation=g0` | 身份与代快照；此后任何身份变更/失效事件在 Gate 全序上要么先于此点（H1 已见新值），要么后于此点（见下两行） |
| LP-H2 | H2 CS 的 State 读集 | `d_b` = 该 mutex 持有窗内堆的最近有效 deadline（含取消可见性：tombstone 判定 SeqCst load） |
| **LP-COMMIT** | **H3 CS 出口** | **arm 提交点**：backup 以「generation==g0 ∧ 身份在 ∧ 未关闸」的一致视图武装。此后任何使 `d_b` 失效的 producer 事件必线性化于更晚的 Gate CS 且伴随同 CS unpark(backup)（见本章 4.4 通知资格论证） |
| LP-PARK | H5 进入 park | 臂生效；token 已置 ⇒ 立即返回（sticky 封闭 r→p 窗，M-5 同构） |

**单调性论证**：`generation` 严格递增、只在四站点（register / 重臂 / cancel 赢家 / reclaim>0）的 Gate CS 内写。备份在 H3 持 Gate 读得 `generation==g0` ⇒ 一切**先于** H3 CS 线性化的站点失效**都未发生**（gen 仍 g0 ⇒ 无站点穿越）；一切后于 H3 的站点失效必在更晚 Gate CS 内 bump gen 并 unpark(backup)（若 backup 身份仍在——身份变更者自担同 CS 承接，第 6 章场景 2/4）。二支穷尽 ⇒ 不存在「失效已发生而臂既不新鲜也未被打断」的状态。

### 4.4 通知资格与 Gate 侧身份定向论证（相位无关性）

**输入集事实**：四站点 Gate CS 只读 {`timer_owner.is_some()`, `backup.is_some()`, `closed_g`, 目标 `w.stop`}（四站点统一）。arm phase 是 backup 私有线程本地量，Gate 内无载体，**不可读也不必读**——这是零字段选择的直接推论，而非巧合。

**正确性不依赖 phase 的论证（按相枚举，含 discharged 行）**：

| backup 相 | producer 站点 CS 相对序 | 结局 | 兑付机制 |
|---|---|---|---|
| none / B2（未提交） | 先 | H1/H3 读得新 gen ⇒ 复核败 | OK-R 弃臂重采 |
| | 后 | 提交照常；同 CS unpark ⇒ token | OK-T |
| committed / B3（已提交未睡） | 先于 H3 | H3 复核败 | OK-R |
| | 后于 H3 | token 必达（站点 Gate CS 无等待点） | OK-T |
| pending / B4（睡中） | 任意 | token 使 park 返回 ⇒ 醒即 discharged ⇒ 重检 | OK-T |
| **discharged / B6（timeout 源）或 SD（spurious 源）覆盖标签** | 任意 | unpark 打在 RUNNING 线程 = token 置位（sticky 存续）：重检路径上的下一次 State 读（H2 或循环顶采样）按 mutex 全序必见该提交，或 H3 见 gen≠g0 ⇒ R 弃臂重采；置位 token 在其后任何 park 立即返回 | OK-R ∨ OK-T |

**失效事件覆盖（三支穷尽）**：任何使已提交臂失效的 producer 事件 ∈ 四站点（写点穷尽见第 3 章发布路径表）⇒ pending 相位的失效必以同 CS token 送达；discharged 相位**无臂可失效**（旧臂已兑付）；none/B2 相位无本轮臂，失效由 H1/H3 复核兜住。身份/关闸类事件（E3/D1/D2/D3/P4′③）全在 Gate CS（引理 D-串行）⇒ 任何相位的线程在下一个 Gate 获取点（H1/H3/循环顶分派）必见新身份，同 CS 承接完成。

**结论**：producer 通知资格 = `backup.is_some()`（瞬时名册位），通知动作 = 同 CS `gen++ → unpark(backup)`；**相位无关性由「通知按身份、判定按重检」的分账结构保证**，不依赖对 backup 内部相的任何知识。discharged 相位下站点 unpark 是无害冗余（协议正确性由重检必经 State 读承重，本章 7.6）——但站点不读相位、无法知道对方 RUNNING，故保持身份定向不变。
按握手步骤细分的通知结局（与上表按相枚举互为印证，结论码同一集合）：

producer 规则（四站点同构）：Gate CS 内只读瞬时名册事实（owner/backup 字段）与关闸/信标原语，从不读 handshake 相位。按握手步骤细分：

| backup 相位 | producer 站点 CS 相对序 | 结局 | 闭合机制 |
|---|---|---|---|
| H1 前后（已读/将读 g0） | producer 先 | H1/H3 读得新 gen ⇒ 复核败 | 弃臂重采（OK-R） |
| | producer 后 | 提交照常；producer 同 CS unpark ⇒ token | token 强制重采（OK-T） |
| H2（State 读，Gate 外） | producer 先 | H3 复核 gen≠g0 ⇒ 弃臂 | OK-R |
| | producer 后 | H3 过 ⇒ 提交；随后 token 必达 | OK-T |
| H3（Gate 内复核） | producer CS 先于 H3 | 复核读得新 gen ⇒ 弃臂 | OK-R |
| | H3 先于 producer CS | 提交成立；producer CS 内 `backup.is_some()` 为真 ⇒ unpark 必达（中间若有身份变更 CS，承接已同 CS 完成，见第 6 章场景 2） | OK-T ∨ OK-C |
| H4/H5（提交后，零锁→park） | 任意 | token 先于/伴随 park ⇒ 立即返回重采 | OK-T |

每阶段结局 ∈ {OK-R 弃臂重采, OK-T token 重采, OK-C 同 CS 承接}，并集闭合 ⇒ producer 在步骤 1–5 任一阶段通知皆正确，无需知道相位。
### 4.5 步骤 5 中间路径白名单论证（H3 释放 → H5 进入）

H3 `unlock_gate()` 到 H5 `park` 之间中间执行集 = **{phase 线程本地栈写, Clock.sample(), saturating_sub}**（本章 4.2 白名单）。逐项：
- Clock 采样：无同步原语、无锁、无 park（C-12 纪律：Clock 禁入调度器锁；采样实现为普通读）。
- saturating_sub：纯算术，`Instant`/`Duration` 栈上值，零分配、零用户代码（无 callback/Drop/IO）。
- 故窗口内**不存在任何阻塞原语**（无 park 调用 / 无 condvar / 无 channel recv / 无锁获取；末尾进入 gate_park 即 LP-PARK）⇒ token 不可能被提前消费；park(_timeout) 是唯一消费者，sticky 语义下先置后睡必立即返回（与本章 1.3 sticky 论证同构）。
- stop/close 落入该窗：站点/targeted unpark 置 token ⇒ H5 立即返回 ⇒ 循环顶 stop/closed 最优先分派 ⇒ EXIT，不丢。
- **机械核查闸**：该窗口形态入 Gate 白名单 grep 闸（H3 unlock 与末尾 `gate_park(` 调用点之间禁出现 `park(` / `recv` / `lock(` / 分配调用符号——测试面静态断言，第 8 章 M-ZC-c 的停靠构造为其动态判别）。
### 4.6 Gate 白名单核对与 M-R53 内存序总表

白名单核对：H1/H3 只做布尔/id/u64 读比（原语族内）；H2 的堆读在 State 锁下（非 Gate）；H4 零锁零分配；**Gate CS 内零 Clock、零堆访问、零分配、零析构、零 callback、零 IO**；臂路径 H1–H5 全程无锁嵌套（顺序两段获取），仅 P2b④ claim/E3 段保留既有 Gate⊃S 白名单嵌套。

| 编号 | 访问点 | 序 | 理由 |
|---|---|---|---|
| M-R53-1 | `generation` 读/写 | Gate mutex 内普通 u64 | 全序由 mutex（M-2 同构）；写点 = 四站点 Gate CS（穷尽） |
| M-R53-2 | H2 `task.state` SeqCst load | SeqCst（现码 :858-861 形态原样） | 取消可见性：CAS（SeqCst，锁外）先于 H2 获取 State mutex ⇒ H2 必见 |
| M-R53-3 | `w.stop` / `closed_g` / `backup` 读 | Gate CS 内 | 白名单原语 + mutex 全序（M-R52-1/2 延续） |
| M-R53-4 | `now_s` 采样 | Gate/State **双锁外** | C-12；采样时点在 LP-COMMIT 之后 ⇒ 臂值不早于提交视图 |
| M-R53-5 | 站点 `generation++` 与双 unpark | 同一 Gate CS，gen 先、unpark 后 | 裁决全序要求（见第 6 章全序图与第 3 章 P1）；拆序即 M-ZC-d 变异面 |
### 4.7 B2/B3/B4 对 timeout 返回窗的覆盖与到 B6 的映射

| 态 | timeout 语义 | 有向边 |
|---|---|---|
| B4 armed（pending 载体段） | **timeout 事件唯一发生段**：park_timeout(d_b) 到期返回 ⇒ 醒，phase←discharged | B4 →（timeout 返回）→ **B6**（第 6 章显式状态） |
| B3 hs（committed 未 park） | **无 timeout 事件**——未 park 即无超时可言；B3 的离场穷尽 = token（T）/ 复核失败（R）/ stop-close 承接（S/X）。r→p 窗由 sticky token 封闭（见本章 4.5 白名单） | B3 → {T, R, S, X}；**B3 → B6 直达边不存在** |
| B2 present-unarmed | **无 timeout 入边**——B2 线程未持有本轮臂；discharged 线程不是 B2 | B2 是 B6 的**下游**：B6 →（循环顶 H0）→ B2/H1 重入 |

窗口归属结论：「timeout 返回 → 下一轮 H1/H2 之间」整体 = **B6**；B2/B3/B4 行的矩阵覆盖按上述有向边补注（落格见第 6 章统一矩阵）。该窗口内事件（Register/Cancel/stop/close/新 deadline/身份变更）逐格结论见第 6 章五点名 timeout 交错。

**B2/B3/B4 各格到 B6 的显式映射段（裁决「矩阵中的 B2/B3/B4 如何覆盖 timeout 返回到下一轮 H1/H2 之间的窗口」逐格对应）**

timeout 返回后的窗口只有一个物理载体（已醒未重入 H1 的 discharged 线程），B2 未持臂、B3 未进 H5 均不可能身处该窗口内部；为显式给出 B2/B3/B4 与该窗口的逐格映射关系，规定如下映射（每格 = 一个 (O,B) 组合 × PR0/PR1/PR2/3 相位；O = owner 四态，PR 相位随时间单调前进、不因本线程 timeout 返回而后退）：

| 源行各格（见第 6 章统一矩阵） | timeout 入/出边及落格映射 | 该格在窗口内的覆盖归属 |
|---|---|---|
| **B4（armed，phase=pending 睡中段）各实格**：主覆盖 = O3×B4（PR0/PR1/PR2/3）；其余 O×B4 格按 INV-BACKUP 等判不可达（见第 6 章） | **timeout 出边唯一源**：`B4(O, PR) ──timeout 返回──► B6(O', PR')`，其中 `PR' ≥ PR`（全序格偏序意义下 PR 相位不后退；具体落列由着陆时刻 PR 实测决定），`O'` 为着陆时刻 owner 态。例如 O3×B4 PR1 在 timeout 返回瞬间若 producer 仍在 PR1 ⇒ 落 `B6(O3, PR1)`；若窗口内 producer 已完成 gen++/unpark ⇒ 落 `B6(O3, PR2/3)`（token 已置，H5 已返或下次 park 立即返） | timeout 窗口**不在 B4 行内停留**，B4 格只负责「睡中→timeout 醒」边（保证从 park_timeout 正常返回到达 discharge 点，且 timeout 臂值来自最近有效 d_b ⇒ 非无限漏睡）；落点 B6 各 (O', PR') 格结论 = 第 6 章 6.3 统一矩阵 B6 列结论与 B6 结论模板句 |
| **B3（已提交未睡，含 H4，phase=committed）各实格**：O3×B3（PR0/PR1/PR2/3）；其余 O×B3 不可达 | **无 timeout 入边、无 B3→B6 直达边**（未进 H5 即无超时事件；timeout 事件结构上只能发生于 H5 = B4 段）。B3 段未进 H5、自身不产生 park 返回事件；此段若收到 token，sticky token 使随后进入 H5 的 `gate_park` 立即返回（并随即按循环顶分派重检），该返回源非 timeout、不贴 B6 标签 | 在「timeout 返回 → H1/H2」窗口内，B3 格的职责是**不冒充窗口载体**：其既有各 PR 格结论（PR0 B′、PR1 T-待达/R、PR2/3 T）覆盖 H3→park 段；timeout 一旦真正发生，必先已离开 B3 经 B4，落点仍归 B6 行 |
| **B2（present-unarmed，H1/H2 中）各实格**：O3×B2（PR0/PR1/PR2/3）；其余 O×B2 不可达 | **无 timeout 入边**（B2 线程本轮无已提交等待臂可 timeout）。与窗口的方向关系是**下游出口**：`B6 ──循环顶 H0 分派（非 owner/非 stop/非 closed 且仍 backup）──► H1 ──► B2`；若 B6 内已 claim/身份变则转执行或 B5/B1，不经 B2 | B2 格承接 **B6 窗口的出口一侧**（B6 线程完成循环顶分派进入 H1/H2 后即落 B2 语义，B2 既有各格 PR0 B′ / PR1 R∨T-待达 / PR2/3 T∨R 原样适用）；「窗口内部」的覆盖结论由 B6 行承担，B2 不承担窗口内部停留态 |

补充一致性说明（phase 与矩阵状态标签的分工）：`phase=discharged` 是**所有** park 返回（token／timeout／spurious）后共有的线程本地相位；矩阵标签 **B6 特指 timeout 源返回后的 discharged 重检窗**（承接裁决「timeout-discharge 窗」命名与 T-ZB6 `wake_source=timeout` 维度）。token 源返回后的 discharged 线程同样不回旧臂续睡、必经 P2b④/H1-H2 重检，其矩阵覆盖已由 B4 行各 PR 格的 T/A 结论与循环顶分派规则给出；token、timeout、spurious 各返回源在「旧臂兑付、必须重检」上的义务完全同构，仅测试注入的 `wake_source` 标签不同。

## 5. 及时性合同、W 模型与实测报告规格

### 5.1 deadline 及时性合同（四句式全文）

> **deadline 及时性合同（Z）**
> ① backup 根据最近有效 deadline（d_b）计算 park timeout，**超时目标不晚于该 deadline**（臂值 = max(0, d_b − now_s) 的有界 park_timeout；空堆 = 无限 park，正确性依赖 sticky 唤醒与四站点通知完备）。
> ② **timeout 到期后线程应重新检查 State；实际重新运行时间可能晚于 deadline**——park_timeout 只规定线程等待的超时目标；OS 调度与线程唤醒延迟可能使线程在 deadline 之后才重新获得运行机会，本合同不保证实际 park 返回时刻不晚于 deadline。
> ③ producer 锚变化**通过 generation 递增 + sticky unpark 使旧臂失效**（强制重采样）。
> ④ 实际 deadline overshoot **只按 observed_wall_clock_overshoot 实测**（p50 / p95 / p99 / p99.9 / max / 样本量 N / 负载分层 / 平台与 OS 版本），**不承诺数学墙钟上界**；max 一律标注「观测极值，非数学最坏界限」。

本合同的 SLO 与测试标注统一补充：各行点火断言口径 = **工程测试阈值内点火（SLO 断言）**；`park_timeout` 合同仅提供①超时目标 / ②到期重检 / ③失效传播（及④实测 overshoot 报告口径），不提供墙钟上界——任何时间断言红 = SLO 越限，非 `park_timeout` 理论保证被违反。

### 5.2 protocol_work_bound：W-obs / W-duo 协议工作量模型

**W-obs（owner/继任路径协议步组成）**

| # | 协议步 | 工作量 | 锚 |
|---|---|---|---|
| 1 | token 臂醒 | ×1；sticky ⇒ park 立即返回 | M-5 |
| 2 | Gate mutex 获取 | ×1；现持有者 CS = O(1) 原语步（白名单） | 第 1 章 Gate 白名单 |
| 3 | State mutex 获取 | ×1；持锁段零用户代码 | :419-422 中毒恢复 lock 纪律 |
| 4 | 墓碑跳过 | 每墓碑 1×lock+pop O(log n) + peek O(1)，摊销 O(1)/墓碑 | :854 形态 |
| 5 | claim pop | O(log n) | :742 形态 |
| 6 | 交接链 B_chain（继任者不亲执时） | episode 数 ≤ min(\|ready\|, \|waiters\|) + owner 自排空段；每 episode = Gate + State + claim + ≤1 unpark + callback 时长 | 2.4 P3 交接链结构 |

**W-duo（backup 路径，含五步握手）**

| # | 协议步 | 工作量 | 锚 |
|---|---|---|---|
| 1 | token 臂醒 | ×1 | 同上 |
| 2 | Gate mutex 获取 | ×2（H1 + H3；初选快径合并记 ×1） | 第 4 章 H1–H5 |
| 3 | State mutex 获取 | ×1（H2；全程无嵌套） | 同上 |
| 4 | 墓碑跳过 + claim | 同 W-obs 4/5 | 同上 |
| 5 | E3 提升路径增量 | + token 醒 ×1 + Gate ×1 | 第 4 章 H1–H5 |
| 6 | 交接链 | **无**（backup 自领取自执行，无 B_chain 项） | backup 自领取自执行的结构事实 |

**成立前提（两路径同）**：每次锁获取最终被授予；线程最终被调度。
**显式排除（不入模型、无墙钟界限，裁决点名列明）**：mutex 等待时长（无界）；OS 线程调度延迟（无界）；Clock 采样实现时长；callback 执行时长（归劳动力可用性披露）。
### 5.3 observed_wall_clock_overshoot 报告规格

每个（平台/OS × 负载分层 × 场景层）单元报告：**p50 / p95 / p99 / p99.9 / max / 样本量 N / 分层标签 / 平台与 OS 版本**。
- max 一律标注「**观测极值，非数学最坏界限**」（裁决原文）。
- 场景层沿用 prereg 增补：s1 owner 武装到期 / s2 owner 忙 backup 领取（callback 10ms/100ms 档）/ s3 锚更新传播（含 站点 4 重臂传播形态）。
- 有效性闸改写：s2 层 p99 ≤ **工程阈值**（FP-R52-2 改版 = SLO 安全系数 × W-duo 先验，冻结后作 SLO 断言用）且对 Y 同层非劣。**有效性闸标注**：工程阈值 = SLO 断言，非 `park_timeout` 理论保证（四句式合同④）；断言红 = SLO 越限，非合同违反。
- 统计纪律全部继承预注册基线统计纪律（见第 9 章 9.5）（MDE_log、12 blocks、INCONCLUSIVE 处置、pilot 前置）。
### 5.4 引理 H-Z-r53 与测试时间断言统一规则

> **引理 H-Z-r53（接管及时性·协议工作量模型）**：设 τ 为任一 owner 转移线性化点（三入口：P2③ 自任 / P3④ 链交接 / P6② 退位继任，覆盖 stop、自然退出、panic 全部死亡形态），若 τ 时刻堆内存在 `PENDING ∧ deadline ≤ now(τ)` 条目 e，则 e 的点火（State CS 内 claim 完成、进入执行）所需的**协议步序列 = W-obs**（本章 5.2），每步为有界工作量且序列确定。**模型承诺到此为止**：墙钟及时性不在本引理承诺范围——锁等待与调度延迟无天然界限（裁决原文）；实测归 observed_wall_clock_overshoot（U-ZB2 对应采集池，UNVERIFIED 保持）。
> 「接管即检查」规范定位不变：继任者首个 idle 入口必经 P2④，先于任何 park 臂；「任命→直接 park」仍为禁止形态。即时性两段口径改写：点火协议步 = W-obs（模型）；完成 = 点火 + callback 时长（劳动力披露，两段均非墙钟承诺）。

**应用与变异面（不变部分）**：T-Z8/T-Z8b/T-Z11 的断言文本改口径为「工程测试阈值内点火（SLO 断言）」，构造与 mutation 判据零改动——M-Z8b-b（删 ④ ⇒ 永不 claim）红 = 协议步缺失，非时延越限本身；「a 钉醒来、b 钉醒后即观察」的合取结构原样。
**全测试面时间断言规则**：一切时间断言标注「**工程测试阈值 / SLO**」，不得写成数学墙钟界承诺；阈值冻结归 FP-R52-2 改版或宽松结构闸（隔数量级防病态）。原绝对墙钟界措辞的测试断言（涉及 T-ZB1/T-ZB3/T-ZB4/T-ZB5、T-Z8/T-Z8b/T-Z11/T-Z12 及全部 T-ZB6 格）统一按「工程测试阈值内点火（SLO 断言）」解释；rustdoc 披露义务按第 9 章（四句式合同 + W 模型 + 空堆无限 park + 四站点通知）执行。

## 6. 状态矩阵（B1–B6 与 SD）与并发场景证明

### 6.1 状态维度、相位定义与 SD 覆盖子窗标签

**owner（4）**：
- `O1` owner 空缺（`timer_owner=None`；由 P6′② 表空置空或初始态）
- `O2` armed（`owner_armed=true`，owner 臂超时目标 ≤ 堆顶有效 deadline；空堆 = 无限 park）
- `O3` busy（owner 执行 callback，`owner_armed=false`）
- `O4` owner 臂握手窗（⑥′ 提交已过 Gate CS、尚未 park 的 r→p 窗，或醒后重臂窗；token 封闭，第 1 章 1.3）

**backup（6 个显式名册/相位格状态 B1–B6；SD 为覆盖子窗标签，不新增第 7 名册态）**：
- `B1` absent（`backup=None`）
- `B2` present-unarmed（E1 当选，H1/H2 进行中，arm 未提交）
- `B3` arm committed（H3 已提交、未进 H5，含 H4 臂值计算段；`phase=committed`）
- `B4` armed / pending（H5 睡中段，`phase=pending`；按 R1/R2 为 `park_timeout(timeout_b)` 或空堆无限 `park()`）
- `B5` exiting-or-handoff（stop 目标化 / E3 / D2 / claim 进行中）
- `B6` **timeout-discharged（醒后重检中）**：本轮 park 已因 **timeout 源**返回（park_timeout 到期返回；协议正确性不依赖运行期归因，测试分类由注入模式标识）而返回——**B6 标签专指 timeout 源，不含 token 源与 spurious 源**，phase = discharged（定义见第 4 章 4.1）；线程处于「park 返回 → 下一轮 H1 入口」之间，执行循环顶分派/重检路径；backup 名册位仍在（`backup==Some(w.id)`），stop/closed 未触、身份未被移除。出场 = 进入下一轮 H1（转 B2 语义）/ P2b④ 领取（转执行）/ 身份变更或 stop-close 承接（转 B5/EXIT）。
与既有 B1–B5 态互斥：B4 = pending（睡中）；B6 = 已醒未重入 H1。B3→B6 无直达边、B2 无 timeout 入边（论证见第 4 章 4.7）。spurious 返回一律进 phase=discharged，但不贴 B6 标签，走 SD 覆盖子窗标签（见下）。

**相位与覆盖标签分工**：`phase=discharged` 是 token、timeout、spurious 三类 park 返回共有的线程本地相位。状态矩阵显式态 B6 专指 timeout 源返回后的 discharged 窗；token 源返回走 B4 行 T 结局（循环顶 P2b④／H1-H2 重检）；spurious 源返回走覆盖标签 SD（spurious-discharge 窗，见本章 6.1 SD 规则），SD 与 B6 的覆盖格结论逐格相同。

- **spurious-discharge 归属与覆盖标签 = `SD`**：不新设第 7 个 backup 名册状态，而定义 `SD` 为**矩阵覆盖子窗标签（非独立名册态、非 B 轴新列）**，物理相位 = `phase=discharged`、名册前提与 B6 完全相同（`backup==Some(self)`、owner busy、stop/closed 未触）。
  - **进入边（B4 离场新增）**：`B4(O, PR) ──spurious 返回（离场码 SD）──► SD(O, PR)`（着陆相位为 discharged，PR 取着陆时刻相位、只进不退）。
  - **离场边（SP 消费路径与 B6 同构）**：`SD ──LP-1──► P2b④ / H1-H2 / 执行 / B5 / EXIT`（与 B6 出场集合同一）。
- **覆盖格公式与结论**（扩展覆盖格，标签与含义显式）：
  - **标签**：`SD`（含义：**spurious-discharge 覆盖窗**——backup 因 std spurious return 醒来后处于 discharged 重检、尚未完成下一轮 H1 提交的窗口；它覆盖 B4 各格在 `wake_source=spurious` 离场后的重检段）。
  - **等价映射定理（SD ≡ B6 在协议决策上同格）**：进入 `phase=discharged` 后，协议在 LP-1 → P2b④/H1–H5 中读取的决策输入集 = `{closed_g, w.stop, timer_owner, backup, generation, State 堆快照（含墓碑 SeqCst）, Clock 当前样本}`——**该输入集不含「上次 park 由哪个源返回」**。因此从 `SD(O, PR)` 出发与从 `B6(O, PR)` 出发的合法协议后继、覆盖动作与终态码**逐格相同**（token 源由 B4 行的 T 结局走同一 LP-1 重检路径，也同构）。唯一非决策差异 = 未消费 token 可能仍置位（令下一次 park 提前返回一次），属早醒安全向且不改变任何一格的终态码或覆盖义务。
  - 故落格规则：`Cover(O, SD, PR) = Cover(O, B6, PR)`（B6 行的 O1/O2/O4 不可达列、O3 行 PR0/PR1/PR2/3 结论与结论模板原样适用）。

**scheduler（3）**：`S1` open；`S2` stop 已线性化（对某 worker 的信标已落）；`S3` close 已线性化（`closed_g=true`）。

**producer 相位（4；对四站点统一，定理 P-uni）**：站点结构恒为「State 提交 → Gate CS{generation++ → unpark(owner*) → unpark(backup*)}」（* = 存在且 ≠ producer，worker 侧站点 self-exclusion）：
- `PR0` State 提交前；`PR1` State 提交后、generation 更新前；`PR2` generation 更新后、unpark 前（同一 Gate CS 内）；`PR3` unpark 后。
**四站点**：register（push :708）/ Every 重臂（push :818）/ cancel 赢家（CAS）/ reclaim>0（重建）。

**结局代码**：`A` 覆盖成立（在臂观察者已臂且臂含当前锚，无需动作）；`T` token 强制重采样（sticky token 在途/已置，睡者必醒重采）；`R` 复核弃臂重采样（H3 见 gen≠g0 / 身份变更 ⇒ 弃 d_b 回 H1）；`C` 同 CS 承接（身份变更 Gate CS 内完成重选/移交/清账）；`B′` 有界转换义务（handshake/重臂必达，park 前强制重采样）；`L` 条件句（非 owner worker 全忙的劳动力可用性披露，非协议缺口）；`X` 义务消灭（closed）；`S` stop 定向承接。

**全序图（裁决点名顺序；现码行号为形态锚）**：

```text
Cancel:   TaskCell CAS(PENDING→CANCELLED, SeqCst, 锁外; retire :428 形态)
          → cancel_epoch.fetch_add(SeqCst, 锁外, :1125 形态)
          → Gate CS { generation++ → unpark(owner*) → unpark(backup*) }          [Z 通知段]
Register: State CS { 容量裁决 → heap.push :708 形态 } 释放
          → Gate CS { generation++ → unpark(owner*) → unpark(backup*) }
Rearm:    State CS { closed/PENDING 复核 :812 → heap.push :818 形态 } 释放
          → Gate CS { generation++ → unpark(owner≠self) → unpark(backup≠self) }  [站点 4]
Reclaim:  State CS { cancel_epoch 快照 :934 → 重建 kept⊆原堆 } 释放 → 锁外析构
          → Gate CS { generation++ → unpark(owner*) → unpark(backup*) }          (reclaimed>0 才进站)
Observer: H1 Gate{身份/g0} → H2 State{d_b=跳墓碑最近有效 deadline} → H3 Gate{复核=arm 提交}
          → H4 锁外取样 → H5 gate_park(timeout 或 None) + 返回即 phase←discharged（第 4 章）
Wake:     token → 循环顶分派(stop/closed 最优先) → P2b④ State(Gate⊃S 既有白名单方向){ready⇒清账+E3+claim; 否则⇒H1 重臂}
```

锁序：producer 全部「State 释放后才取 Gate」（顺序两段，无 State→Gate 倒挂）；观察者 claim/E3 段 = 既有 Gate⊃S 白名单方向；handshake 全程无嵌套（第 4 章）。

**全序图（裁决点名顺序；现码行号为形态锚）**：

### 6.2 组合定理 P-comp 与 P-uni

**定理 P-comp**：任意 Gate 线性化点 λ 的覆盖结论 = `Base(O,B)[PR] ∧ Overlay(S)`，其中 `Base(O,B)[PR]` 由本章 6.3 的 B1–B6 统一矩阵给出，`Overlay(S)` 为两条逐格机械展开规则：
- **OV-S2**：S2 格 = 同 (O,B,PR) 的 S1 结论，附加——若 λ 时刻覆盖持有者 = stop 目标 ⇒ 其退出由 P6′② 继任 pop（D2 身份移交 / plain 保留规则）或 P4′③/P6′③ E3 同 CS 承接（`S`）；非目标格不变。stop 对 owner 不中断（busy 照跑，返回后退位）。
- **OV-S3**：S3 格 = `X`（观察义务整体消灭；退出保证 = 第 2 章 P5/P6 保证不变；close 后四站点无新义务：register Err(Closed) 无 push、rearm 复核 :812 摘除、reclaim 无墓碑、cancel 无观察义务）。
**统一格账**：24×4=96 实格 + 48×4=192 规则展开 = 288。即 6 个 B 态 × 4 个 O 态 = 24 个 (O,B) 对：S1 下 24 对 × 4 个 PR 相位 = 96 实格；S2/S3 按 OV 规则展开共 48 个 (O,B,S 轴叠加) 基础项 × 4 PR = 192 规则展开格；合计 96 实格 + 192 规则展开 = 288 格，每格结论确定。

**定理 P-uni（相位语义站点无关）**：PR2 与 PR3 对 Gate 外观察者不可区分（gen++ 与双 unpark 同一 Gate CS，CS 内无他者可入 Gate；CS 外只能观察已完成 CS）⇒ 二者结论恒同；PR1 的结论仅依赖「观察者最近一次堆视图是否已含该提交」与「token 是否已置」，与站点身份无关。**方向注记**（按站点堆效果）：cancel 只消灭 deadline（锚后移）⇒ 旧臂早醒方向天然安全，PR1 窗无漏守；register/rearm 可使锚提前/从无到有 ⇒ PR1 窗依赖「T-待达」（producer 自身程序序必达，其 Gate CS = 白名单 O(1) 工作量、无等待点）；reclaim 锚值不变（墓碑口径）⇒ PR1 窗无影响。
### 6.3 统一状态矩阵（一张 B1–B6 六 B 列大表）

**格数总账**：24×4=96 实格 + 48×4=192 规则展开 = 288（6 个 B 态 × 4 个 O 态 = 24 个 (O,B) 对；S1 每对 × 4 PR = 96 实格；S2/S3 按 OV 规则展开共 48×4 = 192 规则展开格；96 实格 + 192 规则展开）。下表为唯一矩阵正表，不再分设 5 列旧表与 B6 附表。

| O / B | B1 absent | B2 present-unarmed | B3 arm committed（含 H4） | B4 armed（pending） | B5 exiting/handoff | B6 timeout-discharged |
|---|---|---|---|---|---|---|
| **O1 空缺** | PR0: L（e*∧全忙）∨ B′（回归 worker 循环顶自任）；PR1: 同 PR0（无目标可醒；回归 ④ 兜住，劳动力披露）；PR2/3: 同 PR0 | 不可达（INV-BACKUP：backup=Some ⇒ owner 存在） | 同左不可达 | 同左不可达 | 同左不可达 | PR0: 不可达（INV-BACKUP：B6 ⇒ backup==Some ⇒ owner 存在，同本表 O1 列论证）；PR1: 同左；PR2/3: 同左 |
| **O2 armed** | PR0: A；PR1: T-待达（锚已变，owner token 随 producer Gate CS 必达）；PR2/3: T（owner 醒 ⇒ ④ 重采） | 不可达（D1 同 CS 清账；B 线程冗余醒 ≤1/episode 披露） | 同左 | 同左 | 瞬态 → C（P4′③ 同 CS：owner armed ⇒ 只清账不重选） | PR0: 不可达（owner armed ⇒ D1 已同 CS 清 backup ⇒ backup==None，与 B6 前提 backup==Some 矛盾，同本表 O2 行论证）；PR1: 同左；PR2/3: 同左 |
| **O3 busy** | PR0: L（全忙）∨ B′（E1 窗瞬态）；PR1: 同 PR0；PR2/3: owner=RUNNING token 置位 ⇒ owner 返回即 ④ 重采（L 解除） | PR0: B′（handshake 必达；d_b 过期 ⇒ 饱和 0 立即醒）；PR1: 未过 H3 ⇒ R / 已过 ⇒ T-待达；PR2/3: T ∨ R | PR0: B′；PR1: T-待达；PR2/3: T | **PR0: A**（主覆盖格；e* 到期 ⇒ P2b④ claim；空堆 ∞ park 依赖站点通知）；PR1: A（H2 后于提交，视图新）∨ T-待达（H2 先于提交，臂旧）；PR2/3: T | PR0: C（E3/claim 同 CS 承接）；PR1-3: C ∨ T（承接者 E3 unpark 与 producer token 并达，均收敛于重采） | PR0: **B′（重检必达）**：循环顶复检 + H1/H2 按 mutex 全序读当前堆；旧臂已兑付，无臂债；PR1: H2 未跑：H2 直接见新值 ⇒ 臂新；H2 已跑：H3 gen 复核败 ⇒ R ⇒ 重入 H2 必见（站点 State CS 已提交）；token-待达（站点 Gate CS 程序序必达）；PR2/3: **T ∨ R**：token 已置/已发 ⇒ 后续任何 park 立即返回；正处 H1–H3 者 gen 复核兜住 |
| **O4 臂握手窗** | PR0: B′-owner（r→p 窗 token 封闭，第 1 章 1.3）；PR1: T-待达；PR2/3: T | 不可达（D1 已清） | 同左 | 同左 | 同左 | PR0: 不可达（⑥′ 已过 ⇒ armed=true ⇒ D1 已清 backup，同本表 O4 行「不可达（D1 已清）」论证）；PR1: 同左；PR2/3: 同左 |

不可达格的判定依据：INV-BACKUP（backup=Some ⇒ owner 存在 ∧ ¬owner_armed）+ 引理 D-串行（身份写点全在 Gate CS）+ D1 同 CS 清账——三者在任意交错前缀上成立 ⇒ 不可达格无例外窗口。

**B6 行结论句（裁决模板，逐格适用）**：旧臂已兑付，线程不会再次按旧 deadline park；新事件或被后续 State 快照看到（H2/循环顶采样，mutex 全序），或由 producer sticky token 保证重采样（token 置位存续至下次 park）。

**B2/B3/B4 行补注**：

| 行 | 补注 |
|---|---|
| B2 | 无 timeout/spurious 入边；作为 B6/SD 下游：B6 或 SD →（循环顶 H0）→ B2。B2 各格结论不变 |
| B3 | 覆盖含 H4 的 committed 段（未进 H5 无 park 返回事件）；B3→B6 直达边不存在。各格结论不变 |
| B4 | B4 按 park 返回源的离场三边互斥穷尽：token →（离场码 T）→ 循环顶 P2b④ 重检；timeout →（离场码 TO）→ B6；spurious →（离场码 SD，spurious-discharge 覆盖窗）→ SD(O, PR)，落格结论 = Cover(O, B6, PR)（等价依据：discharged 后协议决策输入集不含上次 park 返回源）。各格结论码不变；S/X/C 另按 OV 与身份规则展开 |

### 6.4 双醒与 O(1) 记账（四站点每事件 ≤2）

| 入口 | 定向 unpark 目标 | 额度 |
|---|---|---|
| register（含空→非空） | owner*、backup* | ≤2 |
| Every 重臂（站点 4） | owner≠self、backup≠self | ≤2 |
| cancel 赢家 | owner*、backup* | ≤2 |
| reclaim>0 | owner≠self、backup≠self | ≤2 |
| stop | 目标 worker ×1 | 非 producer 额度（定向信标） |
| close | 广播 O(W) | **单独记账，不纳入 producer 双醒额度**（裁决原文） |

- 无 worker 遍历：目标 = Gate 内 `timer_owner`/`backup` 两字段 O(1) 读；「owner 或 backup 正处于 arm handshake」**不进入**站点判定——站点只读瞬时事实，handshake 相位由 H3 复核与 token 兜底（第 4 章 4.4），判定面零扩张。
- 无重复无意义唤醒的无界反馈环：唤醒目标集合每事件恒为 {owner, backup} 恰两名册位；醒后动作 = 重采样/claim/退出，均不再触发站点（claim→callback 为用户代码，不入额度）⇒ 无自激环。close/stop 已线性化格：站点目标随清账自然消空（B1/O1 跳过），额度不增。
### 6.5 并发场景证明（场景 1–5）

#### 场景 1：backup 在 Cancel CAS 前后读取 State
- **(a) CAS 先于 H2**：CAS(SeqCst) 线性化先于 H2 的 State mutex 获取 ⇒ mutex 全序 + SeqCst load ⇒ H2 的墓碑判定必见 CANCELLED ⇒ d_b 跳过该条目（:854 形态语义）⇒ 臂视图已含取消 ⇒ `A`。
- **(b) CAS 后于 H2**：d_b 可能含将取消条目 X ⇒ 臂在 d_X：backup 于 d_X 醒 → top 非 ready（墓碑）→ P2b④ 无 ready → 回 H1 重臂 next——**早醒方向安全**（cancel 只消灭 deadline，不产生新 deadline）；且 cancel 站点 Gate CS 无论先后必触发 `R`/`T` 重采。
- 结论：两向闭合；CAS→gen++ 窗内 backup 要么读新（a）要么被 token 打断/早醒安全（b）。**#109 账本独立性**：cancel_epoch 递增仍在 CAS 后锁外（:1125 形态原样）；Gate `generation` 为独立计数器，reclaim 触发判定只用 cancel_epoch−scanned_epoch ⇒ 互不污染（变异钉 M-ZC-d）。

#### 场景 2：Cancel 已 CAS、尚未更新 generation，backup 完成 H3 复核并准备 park
精确交错：CAS(t1) → H3 过(t2, gen==g0) → park(t3) → epoch++(t4) → Gate{gen++, unpark(backup)}(t5)。
t2 读得 gen==g0 ⇒ cancel 站点 Gate CS 尚未跑（t5>t2）⇒ 提交有效；t5 ∈ PR2/3 ⇒ token 必达（producer 程序序，Gate CS 无等待点）：park 若在 t5 后 ⇒ 立即返回重采；若在 t5 前（已睡）⇒ 被 unpark 唤醒 ⇒ 重采（H2 重读见墓碑跳过）。**关键不变式（M-R53-5）**：unpark 紧随 gen++ 同 CS ⇒ 「复核过 gen 而失效未处理」的存活窗 ⊆ (t2,t5) 且窗内 token 必达 ⇒ 零丢失。变异红点：M-ZC-c（窗内吞 token）、M-ZC-d（断链，账本向）。

#### 场景 3：Register 与 Cancel 并发且 reclaim 次序相反（State 提交序 ≠ gen 序）
设 push(D) 先于 CAS(X) 提交，但 gen 序相反（gen_cancel 先于 gen_register 线性化）。backup 臂提交时点四情形：
1. 臂先于两 gen：两 token 依次送达 ⇒ 两次重采，末次视图含全部变更 ⇒ 闭合（T）。
2. 臂介于 gen_c 与 gen_r：H3 若在 gen_r 前 ⇒ token(gen_r) 打断 ⇒ T；若在 gen_r 后 ⇒ H3 读得 gen_r>g0 ⇒ R 弃臂 ⇒ 回 H1/H2，此时 push 已提交 ⇒ 新鲜视图 ⇒ 闭合。
3. 臂后于两 gen：H2 视图含 D 且 X 已墓碑 ⇒ 臂即新鲜 ⇒ A。
4. 堆视图单值性：d_b = 跳墓碑后的最近有效 deadline，由 State mutex 串行化 ⇒ 无论 CAS/push 交错次序，H2 快照单值无歧义。∎ 每条站点失效独立满足「fresh-or-token」二支，多站点并发 = 二支逐站点复合，序相反不破坏。

#### 场景 4：backup 在双醒期间 stop / 退出 / 接管
- **stop 信标已线性化（S2）**：backup 醒（token 或 :1232 形态定向醒）→ 循环顶 stop 最优先 ⇒ EXIT；其 backup 职责由 stop 线程的 P4′③ 或自醒线程的 P6′③ 完成同 CS E3 重选——两 Gate CS 全序串行，恰一者实际清账（先到者），后到者见账已清无操作 ⇒ 无双清/双选（引理 D-串行）。
- **handshake 中被 stop**：token 置位 ⇒ 提前醒 ⇒ H1/H3 复核见 stop ⇒ EXIT（无臂提交）；已提交（H3 过）未 park ⇒ stop 定向 unpark ⇒ park 立即返回 ⇒ EXIT。臂或未生效或立即失效，零悬挂。
- **接管（P6′② 退位 pop 命中 backup）**：D2 同 CS 身份移交（backup=None ∧ timer_owner=v）：睡者被继任 unpark 唤醒走 owner 分派；handshake 中者 H3 见 backup≠Some(self) ⇒ 弃臂 ⇒ 分派见 timer_owner==self 走 owner 路径。无双重身份窗口（单 CS 移交）。
- **claim 竞争**（backup 与 owner 返回并发领取）：State 互斥串行，输者重检收敛（2.3 竞争领取语义）。

#### 场景 5：close 与上述路径并发
- close 线性化前的一切站点/臂：P5′ Gate CS（closed_g=true + 广播清扫含 backup 清账）串行于全部身份 CS ⇒ 清账后无幽灵；已提交臂被广播 unpark 唤醒 ⇒ 醒见 closed ⇒ EXIT；handshake 各阶段复核见 closed_g ⇒ EXIT（H2 处于 State 内者由 mutex 串行获得清前/清后一致视图）。
- close 后四站点无新义务：register Err(Closed) 无 push；rearm 复核 :812 摘除；cancel CAS 仍可赢但无观察义务；reclaim 无墓碑（close 清堆 + scanned_epoch 对齐）。义务整体消灭 `X`；退出保证（join 重抛/Drop 合同）第 2 章 P5/P6 保证原样。
- close 与 stop 并发：循环顶 stop/closed 同优先级，先线性化者定退出原因，义务消灭等价。∎

**披露的残余窗（诚实申报，非新增强）**：producer 的「State 提交 → Gate CS」之间线程死亡（框架 bug 级）⇒ token 不达——现码同窗存在（register push→:718 之间），非本协议新增暴露面；停靠面钉「两段间零可 panic 原语」，指令级线程死亡语义归 U-ZB3（UNVERIFIED 保持）。
### 6.6 B6（timeout-discharged）五点名交错逐格证明

#### 交错 1：timeout 返回后、H1 前 Register
时序：t1 park_timeout 到期返回（phase←discharged，进 B6）→ t2 register 站点 State CS（push，第 3 章 P-A 形态）→ t3 站点 Gate CS{gen++, unpark(owner), unpark(backup=B)} → t4 B 到达 H1 → H2 读堆。
逐支：t3 先于 t4 的 H1 ⇒ H1 读得新 gen（g0 已新），H2 按 mutex 全序必见 t2 提交（State CS 先于 H2 获取）⇒ 臂含新注册 ⇒ 覆盖成立；B 的 H2/H3 抢在 t2/t3 前 ⇒ H3 见 gen≠g0 ⇒ R 弃臂 ⇒ 重入 H2 必见 ⇒ 覆盖；t3 置位的 token 兜底其后任何 park。
**结论**：旧臂已兑付，不再按旧 deadline park；新事件被后续 State 快照看到（H2，mutex 全序支），或由 sticky token 保证重采样（R 支 + token 支）。〔矩阵格：O3×B6 PR2/3〕

#### 交错 2：timeout 返回后、H1 前 Cancel
时序：t1 timeout 返回（B6）→ t2 cancel CAS（锁外，SeqCst，:428/:1125 形态）→ t3 站点 Gate CS{gen++, unpark(owner), unpark(B)} → B 重检。
逐支：cancel 只消灭 deadline（早醒安全向，本章场景 1b 承接）⇒ B 重检 H2 墓碑判定（SeqCst + mutex 全序，M-R53-2）跳过被取消条目 ⇒ d_b = next 或 None ⇒ 臂新或空堆臂；t3 token 兜底。无「按已取消 deadline park」窗。
**结论**：旧臂已兑付，不再按旧 deadline park；新事件（此处 = 有效性删除）被后续 State 快照看到（H2 墓碑跳过支），或由 sticky token 保证重采样。〔矩阵格：O3×B6 PR2/3；早醒安全向〕

#### 交错 3：timeout 返回后、H1/H2/H3 之间 stop / close
stop：B6 段或 H1–H3 段 stop 信标线性化（P4′② Gate CS）⇒ B 在 H1/H3 复核读 `w.stop` ⇒ 失败 → EXIT；B 的 backup 职责由 P4′③ 同 CS E3 重选或 P6′③ 承接（恰一者清账，引理 D-串行）；B 已过 H3（B3 段）者由 stop 定向 unpark 醒 → 循环顶 EXIT（本章场景 4 承接）。
close：`closed_g=true` + 广播（P5′④，:910 形态）⇒ B 复核见 closed_g ⇒ EXIT；观察义务整体消灭 X（本章场景 5 承接：close 后四站点无新义务）。
**结论**：旧臂已兑付，不再按旧 deadline park（零悬挂臂）；stop/close 事件被 H1/H3 复核（Gate 全序）看到并由定向 unpark/广播兜底——不属 producer sticky token 支，属身份/关闸承接支（S/X）。〔矩阵格：O3×B6 ×OV-S2/OV-S3 展开〕

#### 交错 4：timeout 返回后、H1/H2/H3 之间新 deadline 发布
register/rearm 站点（含站点 4，第 3 章 P-B 站点 4 形态）。H2 前：站点 State CS 先于 H2 获取 ⇒ d_b 含新 deadline ⇒ 臂新；H2 后 H3 前：H3 gen 复核败 ⇒ R ⇒ 回 H1/H2 重读必含（该站 State CS 已提交）；H3 后（已提交）：站点 Gate CS unpark(B) ⇒ token ⇒ H5 立即返回重采。三支 = OK-R/OK-T 复合穷尽（4.4 按相/按步通知结局同构适用于 timeout 唤醒源）。
**结论**：旧臂已兑付，不再按旧 deadline park；新事件或被后续 State 快照看到（H2 支），或由 sticky token 保证重采样（R 支与 T 支）。〔矩阵格：O3×B6 PR1/PR2/3〕

#### 交错 5：重检期间被选 owner 或被 E3 替换
**被选 owner**：D2/P6′② 退位 pop 命中 B，或 P6′② owner 置空后 B 循环顶 ③ 自任（首个 idle，Gate 串行 check-then-set）⇒ 同 CS `timer_owner=Some(B.id)`。B 后续分派读 timer_owner==self ⇒ 走 owner 路径（④ State 重检 + ⑥′ 重臂，禁沿用旧锚——P2′⑨ 禁令）；B6 旧 backup 臂已兑付 ⇒ 无臂债随身份转移；单 CS 移交 ⇒ 无双重身份窗（本章场景 4 承接）。
**被 E3 替换**：E3（stop/exit/claim/继任移除，2.1 E3 触发点集）同 CS 提升 C ⇒ `backup=Some(C.id)`。B 未过 H3 ⇒ H3 复核 `backup≠Some(self)` ⇒ 弃臂自降 plain（H1 第三支）；B 已过 H3 ⇒ 其臂随身份移交作废：站点/E3 的 Gate CS 事件在 B 的下一个 Gate 获取点必被看见（D-串行），清账由承接者完成。B 的旧臂已兑付 ⇒ 无人按旧 deadline 再睡。
**结论**：旧臂已兑付，不再按旧 deadline park；身份变更被后续 Gate 获取点（H1/H3/分派）看到并单 CS 承接——不属 token 支，属承接支（OK-C）。〔矩阵格：O3×B6 各 PR × 身份变更叠加；4.4「OK-C」编码复用〕

## 7. self-exclusion 三身份与 L2/L3 死前交接控制流

### 7.1 self-exclusion 结论、精确边界与承重义务（R1/R2）

**一句话结论**：在 Z 的 LOOP 结构与下述两条承重实现义务成立的前提下，**owner、backup、plain worker 三身份的 self-exclusion 全部成立，站点 4 通知义务无需修正**——任何身份下都不存在「rearm 后不回循环重检、仍按未兑付旧臂入睡且因 self-exclusion 吞掉唯一唤醒而丢失」的路径。

**承重实现义务（非静默假设；均为既有设计明文与既有 mutation 测试钉死项）**：
- **义务 R1（禁跨回调沿用旧锚）**：callback/`run_callback` 返回后**禁止**直接携带回调前的 `d`/`d_b` 进入 park；必须回 LOOP 顶分派（LP-1），并在到达任何 park 前经过一次晚于本次提交的 State 重读（owner：P2′④+⑥′ 同 CS；plain：④ 重检或 fresh publish ④；backup：P2b④ 或 H1→H2 新鲜读+H3 复核）。对应测试钉 = M-Z8b-b（任命→直接 park 必红）、M-ZC-b（携带复用跳 H2 必红）、M-ZC-g（timeout discharge 后跳过重检必红）。
- **义务 R2（死前必交接；L3 为本方案新增控制流）**：现码 @3ef40d9 **只有 L2** tick catch（:1270，且现码 L2 命中后仅 panics++ 直接 return :1274，无交接）；**L3 loop-step catch 不存在于现码，是本方案新增的必需控制流设计义务**。Z 落地后：L2（tick catch）与 L3（外层包 loop-step 非 tick 框架步的 catch）任一命中，都必须先调用经毒化恢复与内层 catch→abort 包装的 P6′（p6_prime_l3_safe），验证完成后 L2 `return`、L3 `resume_unwind(原 payload)`。对应测试钉 = T-Z8b、T-Z8b-L3、M-Z8b-c、M-Z8b-L3-a/b/c（全部为规格，未执行 ≠ PASS）。

**self-exclusion 的精确定义（只豁免什么、绝不豁免什么）**：
1. **豁免面**：仅限**四站点 producer Gate CS 内的目标 unpark**（register push :708 后 / Every 重臂 push :818 后 / cancel 赢家 CAS+:1125 后 / reclaim>0 :976 后），筛选规则 = 目标槽位 worker id 不等于 producer 自身 `w.id`。实现形态（文档层建议）：producer 线程本地持有 `self_worker_id: Option<WorkerId>`（外部线程为 `None`，worker 线程闭包自带 `Some(w.id)`），Gate CS 内跳过 `Some(target_id) == self_worker_id` 的那一路 `unpark`——O(1) `Option<WorkerId>` 比较，零 OS tid 查询、零 TLS 分配。worker 侧若统一用 `self_worker_id` 判定，重入 register/cancel 也自动被同一证明覆盖（见 7.5）。
2. **绝不豁免面（承重边界）**：
   - **不豁免 `generation++`**：站点 Gate CS 内 `generation += 1` 无条件执行（M-R53-1）。self-exclusion 只少打一次冗余 `unpark(self)`，不减少代数推进。
   - **不豁免身份移交/交接 unpark**：E3 提升新 backup 时的 `unpark(C)`、P6′②/D2/P3′④ 交接 pop 出继任者 `v` 时的 `v.unpark()`、P2′④ 任命 `v.pending_role=OWNER` 时的 `v.unpark()` 全部照旧——这些是「身份变更 CS 对承接者的唤醒」，不是 producer 站点对 RUNNING 观察者的冗余唤醒，**绝不适用 self-exclusion**。被选中接管者正是靠这一路 unpark（加上其首入口 ④）即时进入 LOOP。
   - **不豁免 stop 定向 unpark 与 close 广播**：stop 定向 ×1（P4′④）非 producer 额度，照旧对本 worker 发 unpark（本 worker 停信标路径自身带 unpark，见 C6）；close 广播（P5′④）独立记账、无 self-exclusion。

**正确性判据（替代「RUNNING 线程 unpark 冗余」一语带过的实质论证）**：一个 producer P 在站点 CS 跳过对自身的 `unpark` 不丢事件，当且仅当 P 自身不需要这枚 token 来发现自己的提交 S。分两种情形，互斥穷尽：
- **P 还会再 park**：则义务 R1 保证 P 在下次 park 前执行了晚于 S 的 State 快照 R。由于 S 与 R 都在同一 State mutex 保护下且程序序 `S ≺ R`，R 的 release/acquire 全序快照**必含 S 的效果**（若 S 推入的条目随后被并发 cancel 墓碑化，则该 deadline 已失效无须守；若被并发更早锚取代，R 读到的是更新且同样安全的锚）。self token 对 P 的唯一潜在用途是「打断基于 S 之前快照建立的睡眠臂」，而 P 从 callback 返回后**没有任何基于 S 之前快照的存活睡眠臂**（见本章 7.3 各身份旧臂状态核查）⇒ token 对 P 自身是纯冗余。同时站点 `gen++` 已无条件执行：对其他观察者（以及 self 若随后进入 H1–H5）按 4.3 单调性二支闭合——站点 CS 先于 H3 ⇒ 若 H1 已读得新 gen 则 H2 视图随 mutex 全序含该提交，若 H3 见 `generation≠g0` 则弃臂回 H1/H2 重采（OK-R）；站点 CS 后于 H3 ⇒ 站点对**非 self** 槽位的 unpark 必达（OK-T），而对 self 槽位未发的 unpark 由前句「self 下次 park 前的 State 读晚于自提交」独立兜住。故他人观察者不依赖 self token，self 也不依赖自己的旧臂 token。
- **P 不再 park（退出/终止/持续不 park）**：则 P 自身永不消费任何臂，self token 无消费者。其名下观察职责由退出前 Gate CS 内的 P6′ 移交（并 unpark 非 self 承接者）或 P5′ close 清堆/广播（义务消灭 X）处置，或落入 C-10 明文无 worker 态（见 7.4 逐路径表）。
### 7.2 LOOP 参与点枚举与现码控制流锚

#### 现码控制流骨架（std-ext/src/scheduler.rs）

- **worker 主循环 `worker_loop`**（:1246–:1342，`loop` 头 = **:1247**）：
  1. `worker_passes` 自增 :1248；
  2. `stop.load(SeqCst)` 检查 :1249 ⇒ 为真 `return` :1252（线程退出，不回后续步骤）；
  3. `is_closed()` 检查 :1254 ⇒ 为真 `return` :1256（线程退出）；
  4. `reclaim_cancelled()` :1259（State 锁 :932、cancel_epoch 快照 :934、阈值判定 :937、reclaimed>0 通知 :976）；
  5. `next_pending_deadline()` :1262（函数 :853–:871，末次 State 锁 :870 与堆顶 peek :871）+ `clock.now_instant()` :1263；
  6. `match park_until` :1264 三支：
     - 到期臂 `Some(d) if d <= now` :1265 → **L2** `catch_unwind(AssertUnwindSafe(|| sched.tick()))` :1270：`Ok` ⇒ 回 `loop` :1247；`Err` ⇒ `panics++` :1271 → **`return` :1274**（现码直接退出线程；Z 增量 = 在 return 前插入 P6′①–④ 交接，计数与退出形态不变）。
     - 定时臂 `Some(d)` :1277 → State 锁 :1287 内复检 `stop`/`closed`（真则 `return` :1289）+ 更早 deadline 双检 `continue`（:1294–:1296）+ 墓碑双检 `continue`（:1311）→ `wait_timeout` :1320 → 醒后回 `loop` :1247。
     - 空堆臂 `None` → State 锁 :1326 + 复检 `return` :1328 / 非空 `continue` :1333 → `wait` :1338 → 醒后回 `loop` :1247。
- **回调/点火子循环 `tick`**（:730–:751）：`reclaim_cancelled()` :733 → `loop` :735 → 每轮重读 `now` :737 → State 锁 `peek`/`pop` :739–:742（非到期 `_ => return fired` :744）→ 出锁调 `self.fire(entry, now)` :747。**`tick` 循环体内零 park、零 condvar 等待**：它要么锁内 pop 下一个到期条目继续 fire，要么在堆顶未到期时 `return fired` :744 交还主循环。
- **单条目 `fire`**（:755 起，尾返 :835）：
  - 预检 `state != PENDING`（惰性墓碑）⇒ 静默 `return false`（:757–:759）。
  - `Once` 分支 callback `catch_unwind` :770（Err ⇒ panics++ :771、retire DONE，无重臂）。
  - `Every` 分支（:789）：
    - callback `catch_unwind` :790 **Err** ⇒ `panics++` :792 → `retire(DONE)` :794 → warn 埋点 :795 ⇒ **不进入重臂分支，绝不 push**（用户回调 panic 后没有新 deadline 被本路径发布）。
    - callback **Ok**（:796 起）→ `now` :799（**在 push 前**）→ `rearm_deadline` :800（函数 :1068–:1077）→ State 锁 `lock` :811 → 复核 `s.closed || state != PENDING` :812：成立 ⇒ `drop(s)` :813 + `retire(DONE)` :816（**不 push**）；不成立 ⇒ **`s.heap.push` :818–:822** + `drop(s)` :823。
  - push 之后至 `fire` 返回的全部剩余语句：注释 :824–:825、`#[cfg(feature="log-embed")] if overloaded` 的 warn `embed_event!` :827–:828、收尾 `}`、debug `embed_event!` :834、`true` 返回 :835。

#### push :818 后窗口的可 panic 性核查（逐行实证）

`drop(s)` :823 与 `return true` :835 之间不含锁获取、不含堆操作、不含用户闭包直接调用、不含算术溢出点（`overloaded` 已在 :804–:807 于 push 前算好）。仅有的代码发射 = `embed_event!`（:828/:834）。查 `std-ext/src/lib.rs`：宏 `embed_event!`（:143–:159）展开为 `$crate::emit_embedded_event(|| { tracing::event!(...) })`；`emit_embedded_event` 内 `std::panic::catch_unwind(std::panic::AssertUnwindSafe(emit))` 位于 **lib.rs:98**，命中 Err 只递增 `EMBEDDED_EVENT_PANIC_COUNT`（:99–:103）后返回（:106）。⇒ **宿主 subscriber panic 被封装在 `emit_embedded_event` 内部，不可能 unwind 越过 push :818 后的尾段**。（`heap.push` :818 自身若 OOM，Rust 标准分配器默认走 abort 进程终止而非可捕获 unwind——进程消亡则无任何存活观察者/线程合同可违背；`rearm_deadline` 的 `checked_add().expect` :1075 也在 :800 执行、先于 push。）

#### Z 协议 LOOP 参与点（循环顶分派与四角色路径）

以本文第 2 章路径终版与第 4 章 H1–H5/三相定义为准，LOOP 参与点枚举如下（每条进 park 的边都在进 park 前列出其 State 重读点）：

| 编号 | LOOP 参与点 | 入口条件 / 动作 | 到下一次 park 前的 State 重读与代际闸 |
|---|---|---|---|
| **LP-1** | **循环顶总入口分派** | `run_callback` 正常返回后唯一归口（P2′④ 与 P2b④ 明文 `→ 回循环顶`；2.6 状态机 `RUNNING → 回循环顶 / 回 idle 协议（禁沿用旧锚）`）。优先级：`stop/closed` → P6′ EXIT（不 park）；`timer_owner==self` → LP-2；`backup==Some(self)` → LP-4；`wait_slot.is_some()`（已在表）→ `④ 重检后按 ⑥′/⑥″/⑧ 重决`（并入 LP-2/LP-3）；其余 → pending_role / fresh publish（LP-3） | 所有非 EXIT 分支都汇入 LP-2 / LP-3 / LP-4 的 ④ 或 H2；**无 LP-1→park 直达边** |
| **LP-2** | **owner 路径（P2′/P3′）** | ④ `State CS（Gate⊃S）`：`top_ready` ⇒ claim +（`waiters≠∅` 则同 CS 交接 pop `v`、设 `timer_owner=v`、`v.unpark()`）→ `run_callback` → **回 LP-1**；否则读 `d = next_pending_deadline`（跳墓碑）→ ⑥′ `owner_armed=true` 同 CS 定稿臂（D1 懒降级旧 backup）→ ⑧ | ④ State CS 读（在自 push 之后）；owner 进入 callback 前已 `owner_armed=false`（O3/E2），无跨回调存活的 owner 臂 |
| **LP-3** | **plain / 自任 owner 入口（P2′ fresh publish）** | ① Gate ② closed/stop 检查 ③ `timer_owner.is_none()` ⇒ `timer_owner=Some(self)` ④ State CS 检查 `top_ready` / 读 `d` ⑥″ 若 `owner≠self` 且 `owner_armed==false ∧ backup.is_none()` ⇒ E1 `backup=Some(self)`（入选则走初选快径 H2–H5）→ ⑥′/⑥″/⑦ 解锁 → ⑧ | ④ State CS（或 E1 快径随后的 H2 State CS）；plain 若最终走 `park()` 则**不持有观察臂**（覆盖归 INV-BACKUP-COVER） |
| **LP-4** | **backup 路径（P2b / H1–H5）** | P2b④ `State CS`：`top_ready` ⇒ 同 CS `backup=None` + E3 重选 C（并 unpark C）+ claim → `run_callback`（w 以普通 worker 身份执行）→ **回 LP-1**；非 ready ⇒ 回 H1 重臂（或第 4 章 H0 前置 `phase∈{none,discharged}` 达 H1） | H1（Gate 读 `g0`）→ **H2（State 读 `d_b`）** → **H3（Gate 复核 `gen==g0 ∧ backup==Some(self)`）** → H5；H3 失败 ⇒ 弃 d_b 回 H1 |
| **LP-5** | **EXIT 出口（P6′）** | 入口三因：stop / closed（现码裸 return 路径在 Z 下改为先 P6′ 正常清账再退出）/ L2（现码 :1270 catch，Z 增加交接）或 L3（本方案新增 catch，现码无）panic handler。Gate CS：② `timer_owner==Some(self)` ⇒ P6′② pop 继任 `v`（v 原 backup ⇒ D2 `timer_owner=v, backup=None`；置 `v.unpark()`）或表空 `timer_owner=None`；③/②后 `backup==self` 或槽位清理 ⇒ P6′③ `backup=None`+E3（余表非空且 owner busy ⇒ 提升 C 并 unpark C）/摘槽；`role=Exited`；解锁 → 线程终止（return 或 resume_unwind） | **不再 park**；承接者 `v`/`C`（均 ≠ self）已被同 CS unpark，且承接者首入口必经 ④ State 重检（H-Z-r53：「任命→直接 park」禁止） |
### 7.3 三身份逐路径证明

#### 判据前置：三身份在站点 Gate CS 的精确定义与旧臂状态

self-exclusion 在站点 Gate CS 内按 Gate 字段判定身份（非按线程刚刚执行过什么代码）：
- **身份 O（owner）**：`timer_owner == Some(self)`（此时必有 `owner_armed == false`——本线程正在 callback 内、尚未回 LP-2 ⑥′ 重新置 armed；INV-BACKUP 配套下若 `backup` 槽存在则 `backup != self`）。
- **身份 B（backup）**：`backup == Some(self)`（此时必有 `timer_owner != Some(self)`；本线程正在 callback 内 ⇒ 不在 H5 park 内 ⇒ **本线程没有正在生效的 H5 睡眠臂**；其 `phase` 也不可能是 H5 内 pending 段）。
- **身份 P（plain worker）**：`timer_owner != Some(self)` 且 `backup != Some(self)`（本线程在两观察槽均不在册 ⇒ **无观察臂义务**）。

身份写点全部在 Gate CS（引理 D-串行：E1/E2/E3/D1/D2/D3/D4），站点 CS 读到的三身份与 owner/backup 槽在同一 CS 内自洽（同一 CS 内不可能既是 owner 又是 backup：backup 只从非 owner 表成员 E1/E3 选出，D2/D1 同 CS 清账）。

**统一路径编号 C1–C7**（覆盖从 :818 push 或 :812 不 push 裁决之后离开 `fire` 的全部去向）：
- **C1**：正常返回（含 `tick` 排空后 :744 返回）→ LP-1 → LP-2 owner 路径。
- **C2**：正常返回 → LP-1 → LP-3 plain/fresh publish 路径（含 E1 当选 backup 后走 H2–H5，或最终 plain `park()`）。
- **C3**：正常返回 → LP-1 → LP-4 backup 路径（P2b④ 重检后 ready 则 claim 再跑回调并回 LP-1；否则 H1–H5）。
- **C4**：`tick` 内同轮续火（push 后 `fire` 返 `true` :835 → `tick` :747–:749 回 `loop` :735 → :737–:742 再 pop 到期条目 → :747 再进 `fire`/callback），**暂不回 LOOP 顶但全程零 park**；直到 :744 返回才转 C1/C2/C3 或 LP-5。若因回调持续推钟/持续有到期条目而长时间停留在 `tick` 内，线程始终处于 RUNNING 非 park 态（无睡眠臂可被陈旧化）；其名下 owner/backup 名册观察者覆盖（或进入既有的劳动力可用性 L 条件句披露）。
- **C5**：close 打断（外部 `close` 或回调内重入 `close`）——分 close 先于/后于 :812 State CS 两支（见本章 7.4 表）。
- **C6**：stop 本 worker（外部 stop/句柄 Drop 或回调内 Drop 自身 `WorkerHandle`）——`w.stop` 置位但 push 复核 :812 不查 `w.stop`（可能仍 push）；本线程回 LP-1 首优先级 `stop` → LP-5 P6′ 退出交接（见 7.4）。
- **C7**：框架 panic 退出（L2 为现码已有 catch :1270；**L3 为本方案新增 catch，现码 @3ef40d9 不存在**）——在 Z 的完整控制流设计下，二者命中后均先执行经 L3 安全包装的 P6′ 交接并验证，再分别 `return`（L2）/ `resume_unwind(原 payload)`（L3，先交接再传播）；未实现 L3 时 C7 的 loop-step panic 支不得声称已满足 R2（完整论证见本章 7.7）。

#### 身份 1：owner（站点 CS 时 `timer_owner==Some(self)`）

**控制流分派证据**：owner 身份在 Busy（跑 callback）期间保留 `timer_owner=Some(self)`（仅 `owner_armed=false`；owner 退位/移交只在 LP-1/LP-2 回 LOOP 后的 ④/P3′ 或 LP-5 发生）。owner 跑完 callback 后的正常归宿由 `tick` :744/:751 返回 → 回 LP-1：因 `timer_owner==self` 走 **C1（LP-2）**（若 closed/stop 置位则转 C5/C6 走 LP-5）。

| 路径 | owner 是否回 LOOP 重检后再 park？ | 本线程旧臂状态 | 为何不需要 self-unpark（不靠「RUNNING」一句） |
|---|---|---|---|
| C1 正常回 LP-2 | **是**：LP-1 先查 closed/stop，否则入 LP-2 ④ State CS（程序序与 mutex 序均晚于本线程 push :818）读 `top_ready`/`d`，⑥′ 同 CS 定稿新臂后才 park | 进入 callback 前已 `owner_armed=false`（O3），无旧 owner 臂 | 自 push 对 ④ 快照必可见：T_next 已到期则 `top_ready` 立即 claim 连火（不 park）；未到期则 owner 新臂 `d ≤ next_pending_deadline ≤ T_next`。**即使 owner 进 park 前一次自 unpark 都没收到，新臂已含自 push** |
| C2/C3（owner 身份经交接转非 owner） | 若 LP-2 ④ 发生交接（pop `v`，`timer_owner=Some(v)`、`v.unpark()`）：`v` 是 owner 且被交接 CS unpark；self 若继续跑/入表则按其新身份走 LP-3/LP-4 ④ 或 H2 重读 | 交接 CS 原子改册（引理 D-串行），self 不再以旧 owner 身份睡 | self 的新睡眠视图同样读于自 push 之后；被任命的 `v` 获得的 unpark 是**交接 unpark**（self-exclusion 豁免不到它），`v` 首入口必经 ④ |
| C4 tick 同轮续火 / 连跑下一个 callback | 在 `tick` 内或连续 claim 期间**不 park**；最终退出 tick/claim 后回 C1 或 LP-5 | 全程 `owner_armed=false`（busy/RUNNING），无 owner 睡眠臂 | 本线程不 park ⇒ 无 self-unpark 消费场景。且站点 4 Gate CS 对 **backup 槽**的处理：`backup` 若存在则 ≠ self（名册互异）⇒ **`unpark(backup)` 不被 self-exclusion 跳过**，备份观察者已被 token 唤醒守 T_next。若 backup 不存在（如余表空 L 条件句窗），覆盖缺口属已披露的劳动力可用性 L 条件句，且 owner 一旦回 idle 即 ④ 立即读堆自守 |
| C5 close / C6 stop / C7 panic（不回正常 LOOP 重检而退出） | **否，但去向 = LP-5 或 P5′ 清场，线程不再 park** | close 已清堆消灭义务（X）；stop/panic 由 P6′② 在退出 Gate CS 内完成继任 pop+D2/置空并 unpark 承接者 | 线程已死/将死且不再 park ⇒ self token 无消费者；旧 owner 名册槽在 P6′② 已原子转给 `v`（≠self）或置 None，T_next 由继任者醒来后 ④（或其余在表观察者）兑付；C5 下堆已清空（X）更无义务 |

**owner 身份结论**：self-exclusion **成立**，无需站点 4 修正。被选中接管（owner 自己就是 owner，或交接给 `v`）不产生漏醒：`v` 的任命 unpark 不在 self-exclusion 豁免面内。

#### 身份 2：backup（站点 CS 时名册 `backup == Some(self)` 的字面情形）

先区分两个层面，避免把「P2b④ 已经清掉 backup 名册」与「名册仍是 backup」混为一谈：

1. **Z 主路径事实（P2b④ claim 已先行转册）**：按 2.3 P2b④，backup 醒后领取任务的 CS 内已执行 `backup = None` + **E3 重选**（`owner_busy ∧ 余表≠∅` ⇒ 提升余表末位 `C` 为 `backup` 并 `unpark(C)`）→ claim → `run_callback（w 以普通 worker 身份执行，不接 owner）` → 回 LP-1。因此 backup 通过领取路径跑 Every callback 时，到 :818 push 与站点 4 Gate CS 时它的名册身份**已经是 plain worker**（归身份 3 证明），而站点 4 读到的 `backup` 目标是新提升的 `C`（`C` 从余表 pop 出，`C ≠ self`）⇒ `unpark(C)` 照常执行，**self-exclusion 对 backup 槽不触发**；E3 的 `unpark(C)` 也不属豁免面。
2. **字面名册 `backup==Some(self)` 情形（任何使 backup 槽仍指 self 时执行了 callback/rearm 的路径，含未来变体或竞态窗）**：仍须给出独立证明，不能只说「Z 主路径不会」。

| 路径（字面名册 backup==Some(self)） | 是否必回 LOOP 重检？ | 控制流与名册证据 | 为何不需要 self-unpark |
|---|---|---|---|
| C1/C2（回调后 `backup` 已被并发 E3/D1/D4 改掉或自任 owner） | 回 LP-1，按新名册走 LP-2/LP-3 ④ State 重检 | LP-1 分派按 `timer_owner`/`backup`/`wait_slot` 即时判定（2.2 循环顶分派优先级：非 `timer_owner==self`、非 `backup==Some(self)` 则进已在表 ④ 重检或 fresh publish）；H1 复核 `backup==Some(w.id)` 失败亦自降 plain（4.2 H1 第三支） | 自 push 先于其 LP-1 ④ / H2 State 读 ⇒ 快照含自提交；身份变更 CS 自带的 unpark（E3/D4 等）不受站点 4 self-exclusion 影响 |
| C3（回调后仍保持 `backup==Some(self)` 回 LP-4） | **必回**：LP-1 → P2b④ `State CS`（`top_ready` 则清账+E3+claim 回 LP-1，否则取 `d_b`）或 第 4 章 H0→H1→H2→H3 | 第 4 章 H0 前置：`phase==discharged` 必经 P2b④ 或 H1 重臂；仅 H5 返回后循环顶分派。H2 重读 State（晚于自 push），H3 复核 `generation==g0` | ① 本线程刚在 callback 内（RUNNING），不在 H5 内，**无正在生效的睡眠臂**可被本次 push 漏醒；② 下次臂的 `d_b` 采自晚于自 push 的 H2 ⇒ `d_b` 含 T_next（若 T_next 已过期则 `top_ready` 或饱和 0 立即醒）；③ 站点 `generation++` 未豁免 ⇒ 任何基于站点 gen++ 之前 `g0` 的 H3 复核必败（R 弃臂回 H1/H2）。self token 唯一会起作用的场景（已按旧臂睡着）在此不成立 |
| C4（`tick` 内续火/暂不回 LOOP 顶） | 在 `tick` 内不 park；退出 tick 后回 LP-1（C1/C2/C3 或 LP-5） | 同 7.2 中 `tick` 结构：循环内只有 State 锁 pop 与锁外 fire，无 park | 本线程无 park 消费点；若 self 在站点 CS 仍占 backup 槽、同时 owner 槽 `timer_owner=A`：owner A ≠ self（身份互异）⇒ **`unpark(owner A)` 不被豁免**（A 若 RUNNING 则 token 留存，A 返回后 ④ 重检）。若 owner 也在跑且无人醒，属 本章 7.3 身份 1 C4 已披露的观察转换/劳动力口径，非 self 漏醒自己的睡眠臂 |
| C5/C6/C7（close / stop / panic 退出） | 不回正常重检而**退出并不再 park** | LP-5 P6′③ / P4′③：`backup==self` ⇒ `backup=None` + **E3 同 CS 重选**（余表非空且 owner busy ⇒ 新 backup C 并 `unpark(C)`，C≠self）；close 则由 P5′④ 广播 `backup=None`（D3）并清堆 | self 已退出无 token 消费者；backup 名册与覆盖已由 E3 原子移交新 backup C（其 unpark 属身份重选，不被豁免，且新 C 醒来首入口 ④/H2 重读 State 必见自 push） |

**backup 身份结论**：无论走 Z 主路径（claim 前已 E3 换册，self-exclusion 对 backup 槽恒不触发）还是字面名册仍为 self 的情形，self-exclusion 均**成立**。

#### 身份 3：plain worker（站点 CS 时 `timer_owner≠self` 且 `backup≠Some(self)`）

**一步恒等证明（主证明）**：站点 4 Gate CS 的 unpark 目标集合只从 `timer_owner` 与 `backup` 两字段读取（O(1)，不遍历 worker，见 第 6 章 6.4）。在 `timer_owner ≠ Some(self)` 且 `backup ≠ Some(self)` 的前提下，**无论是否加 self-exclusion 规则，两槽的判定结果完全相同**——两槽若存在就都不是 self，都会照常 unpark；self 本来就不是这两路 unpark 的目标！因此对名册 plain 身份，self-exclusion 是**逐位零行为差异**的操作，不存在「因豁免 self 而少发一次 unpark」这回事。

**补充闭环（plain 自 push 后的自身归宿）**：名册 plain 跑 Every callback 的来源 = backup claim 后 P2b④ 已清 backup 槽（`w 以普通 worker 身份执行`）或 worker 领工后以非 owner/backup 身份执行。其回调后路径：
- C1/C2/C3（回 LP-1）：按即时名册分派——`④` State CS 重检（晚于自 push）决定 claim（`top_ready` ⇒ 立即执行，不 park）/ ⑥′ owner 臂 / ⑥″ E1 当选 backup 转 H2–H5（H2 亦晚于自 push）/ 最终 plain `park()`。**plain `park()` 不承载 deadline 观察臂**（覆盖义务由 INV-BACKUP-COVER 归 owner/backup 两槽）⇒ 即使 plain 永远睡在无超时 `park()` 上，T_next 也由站点 CS 已 unpark 的非 self owner/backup 观察者负责；plain 不需要为「发现自己的重臂」而被叫醒。
- C4/C5/C6/C7：C4 不 park；C5/C6/C7 退出不再 park 且 P6′③/③摘槽自清（plain 退出无 backup 账，P6′③ else 分支自清 `wait_slot` 并保证槽位无残留）。全部无需 self-unpark。

**plain 身份结论**：self-exclusion **成立**（且在两槽不含 self 时是恒等规则）。
### 7.4 「不回 LOOP」路径逐条处置汇总（N 序列）

下表穷尽从 callback/rearm 段出发**不走「正常回 LP-1 并 ④/H2 重检后入 LP-2/3/4 park」**的每一条路径（即裁决要求单列论证的「不回 LOOP」路径；表中「不回 LOOP」含「退出线程永不回」与「`tick` 内续火暂不回但最终必回或退出」两类）：

| 路径 | 触发条件与现码锚 | 是否执行 push :818 / 站点 4？ | 线程最终去向与是否再 park | 旧 arm / 观察义务的处置（同 CS 或锁序证据） | 为何不需要 self-unpark |
|---|---|---|---|---|---|
| **N1 用户 callback panic（L1）** | Every 回调 Err 于 `catch_unwind` :790 → `panics++` :792 → `retire(DONE)` :794 | **否**（panic 分支不重臂，不进 :812/:818） | 回 `tick` :735 继续或 :744 返回 → 正常回 LOOP 顶（worker **存活**） | 无新重臂 deadline 产生；原任务已 DONE 退役。其余条目仍由在册 owner/backup 守 | **未产生站点 4 事件**，self-exclusion 无作用对象；非「rearm 后不回循环且旧 arm 未兑付」形态 |
| **N2 close 先于重臂复核（含回调内 self `close()`）** | close State CS :889–:900（`closed=true` :893、`take(heap)` :896、notify :910）先于 :811 锁 ⇒ :812 `s.closed` 为真 | **否**（走 :813 `drop(s)` → :816 retire DONE） | 回调/fire 返回 → LP-1 `closed` 最优先 → **LP-5 P6′ EXIT，不再 park** | 堆已被 close 整体清空（:896），观察义务整体消灭 **X**（第 6 章 OV-S3 / 场景 5）；close 广播（P5′④）已唤醒在册者，self 醒见 `closed` 直接 EXIT | 新 deadline **根本没 push**；self 不 park 直接退出；堆空且 closed ⇒ 无任何旧臂可睡 |
| **N3 close 后于 :818 push 的 State CS** | push :818 先提交于 State CS；close 随后取 State CS 清堆（:896）并广播（:910 / P5′④） | **是**（站点 4 Gate CS 紧随 push 后执行） | self 回 LP-1 见 `closed`（或 LP-1 前 closed 检查）→ **LP-5 EXIT，不再 park** | push 入堆的 T_next 随即被 close 在 State CS 内 `mem::take`（:896）取出并逐条 `retire(CANCELLED)`（:907）⇒ 义务被 close **物理消灭（X）**，不存在任何需要兑现它的有效 deadline | ① 堆已空且 `closed` 不可逆 ⇒ 无有效 deadline 可漏；② self 回 LP-1 必见 `closed_g`/`closed` 直接 EXIT（P2′②/H1/P2b② 多重 closed 闸）；③ self-exclusion 本来就不豁免 close 广播 |
| **N6 stop 本 worker（外部 stop / `WorkerHandle::drop` / 回调内 Drop 自身句柄）** | `w.stop` 置位（Z P4′② Gate CS；现码 Drop 在 State 锁 :1229 内置位 :1230 后 `notify_all` :1232）+ **P4′④ 定向 unpark self**（stop 非 producer 站点，self-exclusion 不豁免） | **可能**（:812 只查 `s.closed` 与任务 `PENDING`，不查 `w.stop` ⇒ 若未 closed 且任务 PENDING 则照 push） | self 持 stop 定向 token；回 LP-1 第一优先级见 `w.stop` → **LP-5 P6′ EXIT，不再 park**（LP-2/3/4 内部 ② 也有 closed/stop 双检兜住） | LP-5 P6′ Gate CS：若 self 为 owner ⇒ P6′② pop `v` 继任（D2 或 plain 移交，同 CS `unpark(v)`）或 `timer_owner=None`；若 `backup==self` ⇒ P6′③ E3 重选并 unpark C。新 push 的 T_next 由继任/在册观察者醒后 ④/H2（读于 push 之后的 State 锁获取）看到。若 self 是**最后一个退出 worker**（无 waiters、无其他 owner）⇒ `timer_owner=None`、无在表观察者 ⇒ 落入 **C-10「无 worker 态」**（现码 rustdoc :1007–:1008 明文：「所有句柄都丢弃而调度器仍开放时，注册继续入堆但不再点火，直到再起 worker 或显式 close」） | ① self 被 stop 定向 unpark **本就已拿到 token**，根本不靠站点 4 self-unpark；② self 退出不再 park，且身份账在 P6′ 原子移交（承接者 unpark 不被豁免）；③ 全员退出时 C-10 明文规定无 worker 即无点火义务（外部新起 worker 时首个 idle 入口 P2③/P2④ 必自任并先 ④ 查 State，读到 T_next）——与自站点 4 token 无关 |
| **N7 框架步 panic（L2 现码已有 / L3 本方案新增）** | 非 callback 框架步 panic（callback panic 归 N1 L1）。**现码 @3ef40d9 只有 L2 catch（:1270）且无交接直接 return :1274；loop-step 各框架步（reclaim/时钟/锚计算/State/Condvar）无 L3 catch** | 若 panic 发生在本轮 push 之后：是 | Z 目标控制流（实现后生效）：L2 Err ⇒ panics++ ⇒ p6_prime_l3_safe ⇒ return；L3（外层包 loop-step，捕获时局部锁 guard 已全部 drop）Err(payload) ⇒ p6_prime_l3_safe（Gate 单锁 + into_inner + 内层二次 catch 失败即 abort）+ 非 panic 验证通过 ⇒ resume_unwind(原 payload)，均先交接后终止、不再 park | P6′②/③ 在 Gate CS 内移交 owner 继任 v 或置空（unpark v）并 backup=None+E3（unpark C），承接者 ≠ self 且交接 unpark 不被豁免；未实现 L3 而仅跑现码时本支不成立（loop-step panic 无交接裸 unwind） | 线程终止不再 park ⇒ 死 handle 无 token 消费者；存活观察者由 P6′ 对非 self 承接者的 unpark 与继任首入口 ④ 覆盖（U-Z1 仅辅助说明死 handle token 无害） |
| **N8 越过 catch 的极端残余 / abort** | handler 白名单外深层 bug 致 handler 自身再 panic（第 7 章 7.7 已用内层 catch→abort 与 p6_prime_l3_safe 白名单论证 handler 二次 panic 收口；展开中再 panic 原生语义亦为 abort）或 `panic=abort` 编译配置 | 视 abort 时点 | 进程级终止（abort）或 本协议防御态 | 进程 abort ⇒ 无存活进程内观察义务；协议将「unwind 越过交接」列为构造上不可达的防御态并以 close 广播兜底 | 非协议正常运行面；与 self-exclusion 无关（即便全量 unpark self 也无法唤醒 abort 进程或已 unwind 越过循环的死线程） |
| **N9 `tick` 内同轮续火暂不回 LOOP 顶（C4）** | `tick` `loop` :735 在 push 后继续 pop 其他到期条目（:741–:747）连续回调 | 每次 Every 重臂都可能各自进站 | **暂不立即回外层 LOOP**，但 `tick` 内零 park；每轮 pop 前重读 `now` 与 State 锁 `peek`（:737–:741），最终无到期项 :744 返回后必回外层 LP-1 | 期间本线程一直处于 RUNNING（`owner_armed=false` 或不持 backup 睡眠臂），从未进入任何 park；其余在册观察者已被各站点（非 self 路）unpark/token 覆盖 | 「暂不回 LOOP」≠「带着旧臂入睡」：本线程在 `tick` 内根本不执行 park ⇒ 无旧臂可失效、self token 无消费点 |

**核查裁决点名的「handle 失效 / unpark 已退出线程」语义**：`Thread::unpark` 对已终止线程调用是内存安全的（只尝试设置一个再也不会被消费的 park token，不 panic、不复活线程）——这是 **std 层面的无害性**，不是本证明的承重理由；本证明对死线程路径的承重理由是**「线程不再执行任何 park + P6′ 已在 Gate CS 把观察职责原子移交非 self 承接者并 unpark 承接者（或 close 已清堆消灭义务）」**。handle 失效与 U-Z1 只用于说明残余 token 无副作用，不用于替代交接证明。
> 编号说明：路径编号沿用原表 N 序列；原序列未单列 N4、N5（对应场景分别归入 N2/N3 close 路径与 N6 stop/C6 路径覆盖），此处不虚构补造新分支。
### 7.5 self 触发与重入路径专项

| self 触发形态 | 控制流实拍 | 对 self-exclusion 的影响与结论 |
|---|---|---|
| 回调内对**本 Every 任务** `cancel()` / Drop 其句柄 | `cancel_inner` CAS `PENDING→CANCELLED`（SeqCst，锁外，`retire`）→ 赢则 `cancel_epoch++`（:1125）+ notify（:1127）。随后回调返回进入 fire 重臂复核 :812：`state != PENDING` 成立 ⇒ **不 push**（retire DONE :816） | 本任务不再重臂，无站点 4 重臂事件；cancel 自身的站点 2 通知若按 `self_worker_id` 豁免 self，仍由本节 LOOP 证明覆盖（self 回 LOOP 走 ④/H2 新鲜读，且 cancel 只消灭 deadline 属早醒安全向） |
| 回调内 `self.close()`（重入 close，现码文档 :886「回调内调用合法（重入安全）」） | close 在 State CS :893 置 `s.closed=true`、:896 清堆、:910 唤醒 ⇒ 返回外层 fire :811/:812 同锁见 `s.closed=true` ⇒ 不 push | 归 **N2**：无 push、义务 X、LP-1 closed 最优先 EXIT。即便 close 在 push 后由外部并发触发也归 **N3**（堆被清、义务 X）。self-exclusion 不豁免 close 广播 |
| 回调内重入 `register`（站点 1）或 `cancel` 其他任务（站点 2） | 两函数均文档化重入安全；producer 执行线程 = 当前 worker 线程（正在外层 callback 内），但此刻**尚未发生外层 :818 push**（重入函数先完成自己的 State 提交与自己的 Gate CS，然后返回外层 callback 继续跑） | 统一 `self_worker_id` 规则下，重入 register/cancel 同样跳过 `unpark(self)`（外部 producer 线程 `self_worker_id=None`，恒不豁免）：此时外层 callback 尚未结束、本线程必处于 RUNNING 不 park；之后从外层 callback 返回到下次 park 仍走 C1–C7（④/H2 新鲜读或 LP-5 退出交接），且其他在册观察者槽位的 worker id 均 ≠ self，照常 unpark。 |
| Every 重臂锚的立即到期边界（period=0 或超载退化） | `rearm_deadline` :1068–:1077：`prev+period` 满足 `> now` 取周期锚，否则退化 `now+period`（period=0 时 `next=now`，在下一 State 采样时刻满足 `deadline ≤ now`） | push :818 的条目可能**立即 ready**：self 回 LP-1 后 ④ `top_ready` 立即 claim 连火（C1/C2，根本不 park），其他观察者 ④/H2 亦立判 ready。立即到期既不依赖 self-unpark 叫醒 sleep，也不引入「必须靠周期哨兵才能醒」的场景（与空堆无限 park 无冲突：堆非空且已到期） |
### 7.6 站点 4 通知义务结论与证伪条件

**最终通知义务（维持站点 4 设计，不修正）**：
```text
站点 4（Every 重臂 push :818 提交并释放 State 锁之后）：
  Gate CS {
      generation += 1;                                 // 无条件，绝不豁免
      if timer_owner 有值且 id != self_worker_id：unpark(timer_owner)
      if backup.is_some() 且 backup.id != self_worker_id：unpark(backup)
  }
  // 身份移交 unpark（E3 的 unpark(C)、交接 v.unpark()）独立于本站点判定，全部照常
```
每站点 ≤2 定向 unpark 上限不变（跳过 self 只减不增）；零遍历；close 广播独立记账。reclaim>0（:976）worker 侧站点同理成立（reclaim 只删墓碑不新增 deadline，其自身线程路径与 C1–C7 同构）。

**证伪条件（出现下列任一事实 ⇒ 本证明失效，必须撤回 self-exclusion 或先修结构，禁静默沿用）**：
1. **旧锚跨回调复用落地**：若实现为省一次 State 锁，在 callback 返回后沿用回调前缓存的 `d`/`d_b` 直接进 owner `park_timeout` 或 H5 而不重读 ④/H2，则条件 R1 破 ⇒ 当 self 为唯一活跃观察者时 self-exclusion 会导致按旧 deadline 睡满 ⇒ **此实现下 self-exclusion 不成立，必须禁掉自豁免**（既有 M-ZC-b / M-Z8b-b / M-ZC-g 即为该结构纪律的红线测试）。
2. **豁免面越界**：若实现把 self-exclusion 扩大到 `generation++`（跳过自身代数递增）或扩大到 P6′②/E3/交接 CS 对承接者的 unpark ⇒ 代数单调性与承接者即时唤醒被破坏 ⇒ self-exclusion 边界被违反，须回退到本章 7.1 精确边界。
3. **L2/L3 死前交接或 L3 控制流缺失**：L3 在本方案中是新增必需控制流（现码只有 L2 :1270 且 L2 现码也无交接）。若实现未建立外层 loop-step L3 catch，或 L2/L3 handler 在退出前漏做 P6′ 交接（M-Z8b-c、M-Z8b-L3-a 形态），或 L3 handler 替换原 payload（M-Z8b-L3-b），则 N7 路径的名册残指死线程 ⇒ self-exclusion 对 C7 支的证明不可用（self-exclusion 仅在 L2/L3 均完整实现并交接时对其余路径整体成立）。规格判红测试 = T-Z8b / T-Z8b-L3 / M-Z8b-c / M-Z8b-L3-a/b/c（未执行 ≠ PASS）。

**反向保险（design 稳健性备注）**：self-exclusion 只是**省一次冗余 token 的优化，不是正确性支点**。即使实现方保守起见不设 self-exclusion（站点 CS 对在场 owner/backup 无条件 unpark，含 self），上述全部路径同样闭合——唯一代价是 RUNNING self 被多置一枚 sticky token，使其下一次 H5/⑧ park 立即返回多重检一次（每事件 ≤1 次、醒后只重采不触发站点 ⇒ 无无界反馈环，与 第 6 章 6.4 论证一致）。因此 self-exclusion 在任何边界条件下都是「成立则省醒、删掉也安全」的非承重优化；反之它自身的成立不依赖任何未在 Z 协议中明文的假设。
### 7.7 L3 loop-step catch 规范（本方案新增必需控制流，正式内联）

- **现码事实（@3ef40d9 `worker_loop` :1246–:1343 实拍）**：现码只有 **L2** —— `catch_unwind(AssertUnwindSafe(|| sched.tick()))`（:1270），命中后 `panics.fetch_add`（:1271）→ 直接 `return`（:1274，**现码连 P6′ 交接都没有**）。worker_loop 其余框架步骤：`stop`/`is_closed`（:1249/:1254）、`reclaim_cancelled`（:1259）、`next_pending_deadline`（:1262）、时钟采样（:1263）、定时臂与空堆臂的 State 锁复检（:1287/:1326）与 Condvar `wait_timeout`/`wait`（:1320/:1338）——**全部无 L3 `catch_unwind` 包裹**，panic 时沿 OS 线程 unwind，直接经 `join` 重抛（`WorkerHandle::join` :1202–:1205 或 Drop 不可观察），无 unwind 前交接。现码 rustdoc 亦明文（:1241–:1245）：`panic catch 覆盖范围（G29-D6）：只包 tick() 点火驱动段……循环其余框架步骤……的 panic 沿线程 unwind`。

**规范地位**：**L3 不存在于现码 @3ef40d9，它是本方案新增的必需控制流设计义务**（现码 L2 也只有 :1270 裸 return、无交接）。产品实现若未落地 L3 及死前 P6′ 交接，R2 未满足，self-exclusion 证明中「不回 LOOP 且旧 arm 未兑付」的 C7 loop-step panic 支即不成立。

#### 7.7.1 P6′ 原语安全评估与 `p6_prime_l3_safe` 规范

下表把 P6′ 伪代码展开为其在 Rust 中必然使用的标准原语，逐项给出真实行为（依据 std 原语语义与现码锁惯例）及 L3 handler 内的强制包装规则。包装后的安全执行体记为设计函数 **`p6_prime_l3_safe`**（伪代码级规范，非本轮产品代码）。

| P6′ 步骤 / 原语 | 常规写法中的分配/锁/panic 风险 | 不会 panic / 安全面 | 必须替换成的 L3 safe 形式 |
|---|---|---|---|
| Gate 锁获取 `lock_gate()` | `Mutex::lock()` 在另一线程持锁 panic 后返回 `Err(PoisonError)`；若 `.unwrap()` 会 **panic**（在 L3 handler 内即二次 panic）；若 OS 锁永久被持可阻塞（见 7.7.3：外层 catch 保证本线程 unwind 后不再持锁，其他线程的持锁 CS 为 O(1) 白名单） | 正常无竞争或短时等待后获得；`into_inner` 恢复本身不 panic、不分配 | 固定 `gate.lock().unwrap_or_else(PoisonError::into_inner)`（现码 `lock()` :420–:422 同型），**禁 `.unwrap()`**；且整段 P6′ 只取 **Gate 单锁**（不取 State） |
| 自清 `w.wait_slot` 从 `waiters` 表移除（`swap_remove(i)`） | `swap_remove(i)` 在 `i >= table.len()` 时 **越界 panic**；若 slot 簿记因 panic 发生在中途而不可信，盲信 `w.wait_slot` 有风险 | 纯 Vec 索引移动与长度减 1，**不分配、不缩容 realloc**（容量不变）；`Vec::pop()` 返回 `Option` 不 panic | 先校验 `i < table.len()` 且 `table[i].id == self_id`；不符（防御）则在 `0..table.len()` 内按 `.iter().position(|s| s.id == self_id)` **纯读扫描**定位（O(W) 有界循环、零分配、不 panic）；找到才 `swap_remove`，并做 O(W) 槽位反向索引修正（纯字段写） |
| 继任 pop（`P6′②` 从余表 pop 末位 v） | 若先 pop 再发现 pop 出的是 self（self 未先摘槽），会把死线程重新任命为 owner | `Vec::pop()` 不分配不 panic | **顺序强约束：先在同一 Gate CS 内完成 self 的 waiters 摘槽与 `backup` 清除，再执行继任 pop** ⇒ pop 池内已无 self ⇒ self 永不可能被选为自己的继任者 |
| 字段写入（`timer_owner = Some(v.id)` / `timer_owner = None` / `backup = None` / `pending_role = OWNER` / `role = Exited` / `owner_armed = false` / `w.wait_slot = None`） | 纯字段赋值，无分配、无 Drop、无锁 | **不 panic、不分配** | 原样保留为纯字段写（值类型均为 `Copy` 的整数 id / bool / 枚举 / `Option<WorkerId>`） |
| 继任者 `handle.unpark()` / E3 提升后 `unpark(C)` | 若写 `slot.handle.as_ref().unwrap().unpark()`，当 handle 尚未发布（None）时 **unwrap panic**；`Thread::unpark` 本身非阻塞、对已终止线程安全 | `Thread::unpark` 对有效 `Thread` 引用无 panic 路径（sticky token 存原子/内部 futex，不执行用户代码）；Gate 槽中已存 `Option<Arc<Thread>>`，不 clone `Arc`（直接借引用调方法） | 一律 `if let Some(h) = &slot.handle { h.unpark(); }`（与 2.5 P4「if target.handle 已发布」原文一致），**禁 `unwrap()`、禁在 unpark 前额外 `Arc::clone`**（槽位内直接借引用调用无需 clone 引用计数） |
| 移除槽位的临时对象析构 | 若槽位或临时变量含 `Entry` / `TaskCell`（内含 `Arc<TaskKind>` 用户闭包）⇒ `Drop` 会执行**用户捕获对象的析构代码**，用户 `Drop` 可 panic、可分配、可 IO | Z Gate `waiters` 表槽位设计只含 `Copy` id/role/slot 与 `Option<Arc<Thread>>`；`Arc<Thread>` 最后引用释放走 std 内部释放（无用户回调、不 panic） | handler 内**严禁引入或临时持有任何 `Entry`/`TaskCell`/任务闭包对象**；不调用 `retire`、不调用 `close()`、不清任务堆。被 `swap_remove` 换出的槽位只做值交换并留在表尾由 `pop` 移出为局部值，局部值类型限定纯数据/`Arc<Thread>`（drop 无用户代码） |
| 交接后日志/埋点 `embed_event!(...)` | tracing 事件构造与 subscriber 调用可分配、可阻塞；尽管 `emit_embedded_event`（lib.rs:98）内 catch 了 subscriber panic，闭包环境准备仍在 | 与正确性无关的纯观测面 | **handler 内一律不调 `embed_event!`/`eprintln!`/`tracing`**（现码 :1273 注释纪律原样继承：teardown 有界路径禁止同步调 host subscriber）。需要留痕只用预分配静态计数器 `AtomicU64::fetch_add(1, Ordering::Relaxed)`（测试 `p6_handoff_count` / `l3_entry_count`） |

**`p6_prime_l3_safe` 伪代码骨架（签名与控制流契约，非函数体实现）**：
```text
p6_prime_l3_safe(gate: &Mutex<Gate>, self_id: WorkerId) -> bool:   // 返回 true = 交接且自洽性校验通过
    g = gate.lock().unwrap_or_else(PoisonError::into_inner)        // 唯一一把锁：Gate；不取 State、零分配
    1) self 槽位自清（先验证 index，失败则线性扫；找到则 swap_remove + O(W) 槽位反向修正；w.wait_slot=None）
    2) if g.backup == Some(self_id): g.backup = None；随后 E3-safe：
           若 g.owner_busy 且 自清后余表非空 ⇒ 从余表 pop/末位取一非 self 槽 c（c.id != self_id），
           g.backup = Some(c.id)，修正其槽位索引并 if let Some(h) unpark(c)；否则保持 g.backup = None
    3) if g.timer_owner == Some(self_id):
           若 自清后余表非空 ⇒ pop 末位 v（已保证 v.id != self_id）：g.timer_owner = Some(v.id)；
               若 v 原即 g.backup 则按 D2 令 g.backup=None（并维持 INV-BACKUP 一致：此处保守令 backup 由 E3 规则重算，
               确保 v 成为 owner 后不残留自我 backup 双身份）；v.pending_role=OWNER；if let Some(h) unpark(v)
           else：g.timer_owner = None
       else if g.owner_busy 且 g.backup.is_none() 且余表非空 ⇒ 按 E1 补选或按既定 INV-BACKUP 规则收敛（纯字段与 unpark）
    4) g.role_of(self_id) = Exited（纯枚举字段写）；局部单调计数 p6_commit_seq.fetch_add(1)（Gate 内普通 u64 亦可）
    5) 非 panic 验证（全部纯字段/切片迭代读取，禁 assert!/debug_assert!）：
           ok = (g.timer_owner != Some(self_id)) && (g.backup != Some(self_id))
                && g.waiters.iter().all(|s| s.id != self_id)       // 切片迭代无分配不 panic
                && 槽位反向索引抽查/全查（s.slot 与实际下标一致）   // O(W) 纯比较
       return ok                                                  // guard 随返回正常 drop 放 Gate
```

> 关于步骤 2/3 与 `owner_busy` 判定：P6′③ 的 E3 前件为 `owner_busy`（`owner_armed == false`）。为保证 **INV-BACKUP（`backup=Some ⇒ owner 存在 ∧ ¬owner_armed`）** 在纯 Gate 内可验证而不读 State，`owner_busy` 直接读 Gate 内既有 `owner_armed` 字段（`timer_owner.is_some() && !g.owner_armed`），全部在 Gate CS 内自洽，**不需要 State 锁**。步骤 2 与步骤 3 若同时命中（理论上 owner 与 backup 不同 id 不会同时 self，但防御双写）按先清 backup 再处理 owner 的顺序一次完成。下方验证步骤（或本章 7.7.5）失败（返回 `false`）由外层统一 `std::process::abort()`。
#### 7.7.2 L3 覆盖范围与 L2/L1 零重叠边界

**唯一选型与控制流结构**：采用单外层 `loop-step` catch 包住整个 loop 体迭代步（不含 `loop` 条件本身），`catch_unwind` 包在锁临界区之外；L2 `catch_unwind` 严格位于其内层只包 `sched.tick()`，且 L2 把 tick panic 消费为 `Err` 后不 rethrow，故外层 L3 **永远收不到 tick panic**，层间边界零重叠。

```text
worker_loop 外层 loop（单外层 L3 loop-step catch 包住整个 loop 体迭代步；L2 catch 位于其内层且不 rethrow）：
  match catch_unwind(AssertUnwindSafe(|| run_one_loop_body_iteration(...))) {
      // 闭包内依次包含：
      //   ① pre-tick 框架步：worker_passes++、stop/closed 检查、reclaim_cancelled（含锁外 drop 用户析构）、
      //      next_pending_deadline、Clock 采样与 owner/backup 锚值非 sleep 计算；
      //   ② 内层 L2：catch_unwind(AssertUnwindSafe(|| sched.tick()))（:1270 形态原样内层）——Err ⇒ panics++ →
      //      p6_prime_l3_safe 交接 → 正常 return（G29-D6 计数与退出形态不变），L2 不 rethrow；
      //   ③ LP-1 分派 / P2′·P2b 白名单段 / H1–H4 与进 park 前非 sleep 段 / gate_park / Condvar wait_timeout·wait 框架步。
      Ok(flow)     => 按 flow 继续外层 loop 或走正常退出分支（正常退出先 P6′ 清账，见 7.7.5）
      Err(payload) => L3 handler（p6_prime_l3_safe + 验证 + resume_unwind(原 payload)，见 7.7.5）
  }
```
覆盖边界逐项表（现码行号锚 @3ef40d9 / 05ab7e5 通用）：

| 类别 | 步骤（现码行号 @3ef40d9 + Z 增量节点） | 是否在 L3 `catch_unwind` 内 |
|---|---|---|
| **L3 覆盖内** | `worker_passes.fetch_add` :1248；`stop` 信标读取 :1249；`is_closed()`（内含 State 锁）:1254 | **在** |
| **L3 覆盖内** | `reclaim_cancelled()` :1259 **整体**——含 State CS 内快照/扫描/`Vec::with_capacity` 重建（:932–:963）、`reclaim_gate.park()` 测试停靠，以及**锁外 `drop(removed)`（:970 邻域）析构被摘条目的 `Arc<TaskCell>` → 用户闭包捕获物的 `Drop`**（用户 Drop 是 L3 必须接住的 panic 源） | **在**（含锁外析构段） |
| **L3 覆盖内** | `next_pending_deadline()` :1262（函数 :853–:871：State 锁、墓碑 peek/pop :859–:866、**循环内 `drop(entry)` 锁外析构**、末次 State peek :870–:871） | **在** |
| **L3 覆盖内** | 时钟采样 `clock.now_instant()` :1263 与 Z owner `Clock` 采样、backup **H4** `now_s ← Clock.sample()` 与 `saturating_sub`、**H4 至 H5 进入 `gate_park` 前的全部非 sleep 段**（零锁算术与局部量赋值） | **在** |
| **L3 覆盖内** | loop-step 全部 State 锁段与 Condvar 框架段：定时臂 State 锁 :1287–:1312（双检 `continue`、墓碑 SeqCst load）、`wait_timeout` :1317–:1322（含 LockResult 恢复）、空堆臂 State 锁 :1326–:1334 与 `wait` :1335–:1340 | **在** |
| **L3 覆盖内** | Z 的 LP-1 循环顶分派、P2′ idle 协议（① Gate→④ Gate⊃S State CS/claim/`next_pending_deadline`→⑥′/⑥″ 名册与槽位写→⑦ unlock）、P2b 路径（①–⑥）、H1（Gate 身份与 `g0` 读）/H2（State `d_b` 采样）/H3（Gate 复核与 arm 提交）/H4，以及 **H3 unlock 后到 `gate_park` 之前的白名单段**，连同 `gate_park`（`park`/`park_timeout`）调用本身（调用时已无 Gate 锁） | **在**（H5/⑧ park 内本身不持 Gate 锁；若 std park 内部 panic 或外部测试注入 panic，闭包内无任何残留 guard，L3 捕获后直接 P6′ 交接退出，不再回旧臂） |
| **不在 L3 内（归 L2）** | `sched.tick()` 整体（现码 :1270 L2 `catch_unwind` 内）：含 `tick` 内 `reclaim_cancelled`（:733 在 L2 内另跑一次属现码原样）、`heap.pop`（:742）、`fire`（:747，含 L1 callback catch 与重臂 push :818）等非 callback 框架 panic——全部由 L2 接住：`panics++` → P6′ 交接 → 线程正常 `return`（join 见 `Ok`），**L2 不 rethrow ⇒ L3 永不见 tick panic**（层间严格内层、零重叠，G29-D6 计数面不双计） | **不在（归 L2；L3 不重复捕获）** |
| **不在 L3 内（归 L1）** | 用户 callback 本体（Once :770 / Every :790 的 `catch_unwind` 内）——用户 panic 在 L1 即被摘除计数并 `retire`，从不传播到 tick 或 loop-step | **不在（归 L1）** |
| **不在 L3 内（非 worker loop-step）** | `WorkerHandle::join` 在 :1204 对 `Err(panic)` 调 `resume_unwind` ——发生在**调用 join 的外部线程**上，不在该 worker 的 loop-step 内，不应也不需被该 worker 的 L3 捕获 | **不在** |

#### 7.7.3 持锁/锁毒化安全完成、防递归 panic 与 ABBA 论证

#### 唯一选型：「外层包 loop-step（临界区外）」，否决「包在锁内」

| 候选 | panic 捕获时刻本线程持锁状态 | 致命问题 | 结论 |
|---|---|---|---|
| **A. 外层包 loop-step（包在锁临界区之外）——唯一选型** | `catch_unwind` 返回 `Err` 时，被包闭包的栈帧已完成 unwind ⇒ 闭包内全部局部 `MutexGuard`（State guard、Gate guard、Condvar `wait_timeout` 返回 guard）**已随析构 drop 释放 OS mutex**。进入 handler 时本线程持锁数恒为 **0**（RAII 结构性保证，不靠手工 drop） | 无自死锁；Guard drop 在 unwind 途中自动释放锁并置 poison 位，handler 随后 `into_inner` 恢复即可 | **采用** |
| B. 包在锁内（`let g = lock_gate(); let r = catch_unwind(|| { 临界区 })`） | `g` 在 `catch_unwind` **之外**存活，捕获 `Err` 进入 handler 时 **`g` 仍被本线程持有** | ① handler 内 P6′ 再 `lock_gate()` 对同一线程非重入 `std::sync::Mutex` ⇒ **同线程立即自死锁**；② 若在临界区内同时持有 Gate⊃State 两把锁，须手工保证先放哪把，顺序稍错即持 S 取 G；③ panic 点在 `swap_remove` 半途中，外层 guard 未走临界区收尾 | **否决** |

#### 锁毒化恢复与「不做跨 panic 临界区残留下毒假设」

- **进入 handler 先做什么**：**什么都不必先释放——因为外层选型保证 `Err` 分支执行第一行时本线程已 0 锁**（所有局部 guard 已 drop）。随后 `p6_prime_l3_safe` 直接对 Gate 调 `.lock().unwrap_or_else(PoisonError::into_inner)`。
- **锁 poison 的含义与恢复**：本线程持锁 panic 使 Gate/State mutex 进入 poison 状态。现码 `lock(&state)` 已实现 `state.lock().unwrap_or_else(PoisonError::into_inner)`（:420–:422，注释 :417–:419 论证「锁内零用户代码，状态无跨调用不变量可破坏，恢复继续」）；Z Gate 锁规范明文采用**同一中毒恢复纪律**（对应协议义务：硬性实现义务，**禁止在 Gate lock 上写 `.unwrap()`**）。
- **poison 后不变量为何仍可用**：协议所有 Gate CS 均短小且保持「单次自洽提交」（身份字段改写在同一 CS 内完成；若 panic 恰好发生在 CS 中间——如改了 `timer_owner` 未改 `backup`——`p6_prime_l3_safe` 的步骤 5 用 **Gate 内字段一致性检查**（`timer_owner != Some(self)`、`backup != Some(self)`、无 self 槽位残留）兜底，并在 E3/D2 整理时顺带恢复 INV-BACKUP；若连整理都无法使步骤 5 通过 ⇒ 返回 `false` ⇒ 外层 `abort()`，不把不一致名册留给其余线程）。
- **持锁测试注入的真实性**：测试 fault 钩若要测「持锁 panic → poison」，必须让 panic 发生在测试钩所在的**锁 guard 存活作用域之内**（例如 `reclaim_cancelled` State CS 内测试钩 :932 之后、`next_pending_deadline` State CS :855 之后、Gate CS 内测试钩）；因为外层 catch 包在临界区外，该 guard 在 unwind 中 drop 自动置 poison，真实走到 `into_inner` 恢复分支（与「未持锁 panic 锁不 poison」两组对照，测试格 `poison_mode ∈ {lock_held, lock_free}` 缺一不可）。

#### 防重复 / 递归 panic：内层 `catch_unwind` + `std::process::abort()` 显式兜底

**两层防线（结构性防二次 panic + 显式 fail-stop 兜底）**：
1. **第一层（让二次 panic 不可达）**：`p6_prime_l3_safe` 严格遵守 7.7.1 白名单——单 Gate 锁 + `into_inner`、无 `.unwrap()/.expect()`、无 `assert!/debug_assert!`、无直接 `[i]` 索引（用校验后 `get`/`swap_remove` 前置判断 + 纯读迭代）、零堆分配（只 `pop`/`swap_remove`/字段写）、不析构任何含用户代码的对象、不发 `embed_event!`/日志 IO、不获取 State 锁。
2. **第二层（万一内部仍 panic 立即 abort）**：L3（以及共用该 safe 包装的 L2）handler 对 `p6_prime_l3_safe` 调用本身再套一层 `catch_unwind(AssertUnwindSafe(...))`；内层若返回 `Err(_)`，或 `p6_prime_l3_safe` 返回自洽验证 `false`，**立即调用 `std::process::abort()`**。

**为什么选显式 `std::process::abort()` 而非放任二次 panic 继续传播**（要求写入代码注释的理由）：
- Rust 对「unwind 过程中再次 panic（double panic）」的原生处理就是 **abort 进程**，但在到达运行时 abort 判定前，第二次 `panic!` 宏可能执行格式化参数求值/构造新 panic message（潜在分配）并启动第二轮 unwinding 语义尝试，沿途还会尝试析构栈上尚未 drop 的其余局部对象；在名册已半更新且原 panic 尚未传播的脆弱时刻，这些额外行为不可控且拖慢 fail-stop。
- 另一半原因：**P6′ 只完成了一半的名册不能留给其余 worker 继续按正常不变量使用**（例如 `timer_owner` 指向垂死线程而 `backup` 已清）。显式 `std::process::abort()` 在第二现场第一时间由内核终止整个进程，不依赖 unwinding、不运行任何析构器或宿主回调、不分配内存——是干净、即时、可预期的 fail-visible 终止（测试在独立子进程观察非零退出/信号即可验证）。
- 该设计**不吞原 panic**：正常路径下 `p6_prime_l3_safe` 成功且验证 `true` 后，一定走到 `std::panic::resume_unwind(original_payload)`；只有「交接本身已失败到不可安全代表协议继续」的绝境才 abort。正常二次 panic 路径不存在时，进程表现与原 G29-D6 逐字一致。

#### ABBA 与锁序论证（固定 G 单锁，不触 State）

- **全协议既有锁序**：Z 的白名单嵌套方向恒为 **`Gate → State`（G⊃S）**（仅 LP-1/P2′④/P2b④ claim 段既有方向）；producer 四站点（register/cancel/rearm/reclaim）全部为「先 State CS、释放 State、再 Gate CS」的**顺序两段获取**，**任何代码路径都不存在「持有 State 锁的同时等待获取 Gate 锁」（`S→G` 等待边）**；close 亦为先 Gate 后放再 State（P5′）。因此全系统锁依赖图只有 `G→S` 一种有向边（加上单锁自获取 `G→G` / `S→S` 被非重入禁止），天然无环。
- **L3 handler 的锁序列**：进入 handler 时持锁数 = 0；`p6_prime_l3_safe` **只获取 Gate 一把锁且全程不获取 State 锁、不获取任何其他 mutex**（继任者需要的堆新鲜度由继任者被 unpark 醒来后走自己的首入口 ④/H2 获取 State 读重检——这正是 P6′ 的设计，H-Z-r53「任命→直接 park 禁止」已保证）。⇒ handler 的锁获取边集合为 **空集**（单锁内部不存在不同锁之间的等待边）⇒ **不可能在锁图里添加任何环，ABBA 死锁结构性不可能**。
- **「先释放锁再做交接还是临界区内交接」**：L3 外层 catch 已经保证**先释放所有 loop-step 局部锁再执行交接**（由闭包 unwind 完成）；交接自身的名册原子性在 **`p6_prime_l3_safe` 内部单独持 Gate 一个临界区**内完成（释放 State 之后的独立 Gate CS，符合 producer 同型的两段序，不与任何 `G⊃S` 嵌套段竞争成环）。交接 CS 内的 `unpark` 调用与 P4′/P1′ 白名单一致（在 Gate CS 内 unpark 目标线程是 Z 协议既定白名单原语）。
#### 7.7.4 与 L2 的关系及 G29-D6 合同保持

- L2（现码 :1270）在 Z 中的义务：`Err ⇒ panics++ ⇒ P6′①–④（改用同一 p6_prime_l3_safe 及其内层 catch→abort 保护）⇒ return`；`panic_count` +1、线程正常结束（`join` 得 `Ok`）的合同逐字不变。因 L2 在 tick 外 catch（tick 内 State 锁/局部 guard 已随 L2 闭包 unwind drop），进入 L2 的交接包装时本线程同样 **0 锁**。
- L3 计数面严守 L3 计数纪律：Err ⇒ `p6_prime_l3_safe` + 验证 ⇒ `std::panic::resume_unwind(payload)`，**不递增 `panic_count`**，payload 为原 `Box<dyn Any + Send + 'static>` 按值移动、**绝不 downcast 后替换、绝不重新 `panic!("...")`**。于是经 `WorkerHandle::join`（:1202–:1204）或底层 `JoinHandle::join` 观察到的 `Err(payload)` 与原始 panic **同一指针/同一标记**。
#### 7.7.5 先交接再传播的完整控制流与可观测落账

```text
L3 捕获点（位于 loop 迭代体外层、临界区外）：
  match catch_unwind(AssertUnwindSafe(|| run_one_loop_body_iteration(...))) {
      Ok(StepFlow::Continue)    => 继续外层 loop,
      Ok(StepFlow::ExitNormal)  => {           // stop / closed 正常退出（原 return 点）在 Z 下同样先做正常 P6′ 清账
          let r = catch_unwind(AssertUnwindSafe(|| p6_prime_l3_safe(...)));
          if r.is_err() || r.ok() != Some(true) { std::process::abort(); }
          return;                              // 正常 return（G29-D6 close/stop 正常结束）
      },
      Err(payload)              => {           // L3 panic 入口（payload 为原 panic Box，未被动过）
          l3_enter_cnt.fetch_add(1, Relaxed);  // 测试面 cfg(test) 计数
          let r = catch_unwind(AssertUnwindSafe(|| p6_prime_l3_safe(&sched.gate, self_id)));
          if r.is_err() || r.ok() != Some(true) { std::process::abort(); }   // 二次 panic / 自洽验证失败 ⇒ 显式 abort
          // 此刻 P6′ 已完成、验证已过、Gate guard 已 drop、名册变更在 Gate mutex 全序上已发布：
          // 测试面时序探针：记录 p6_done_seq = seq_clock.fetch_add(1)（先于 resume_unwind）
          std::panic::resume_unwind(payload);  // 原 payload 原样传播，不吞不换；L3 不计 panic_count
      }
  }
```

- **「先于线程终止落账」的可观测判据**：`p6_prime_l3_safe` 在持有 Gate 的 CS 内完成全部 `timer_owner`/`backup`/`waiters`/`role` 写入后才释放 Gate（释放锁 = mutex release）；随后 `p6_done_seq` 递增并 `resume_unwind`；Rust 线程体 unwind 完毕 ⇒ OS 线程终止 ⇒ `join` 返回 `Err(payload)`。按 mutex release/acquire 与 join HB：**任何在 `join` 返回后读取 Gate 快照的线程都 happens-before 在 P6′ 写入之后**。无需靠「先落账探针再 join」的竞态时序猜测——HB 由 join 保证。为避免 `WorkerHandle::join` 自带的 `close()`（:1200）把现场混淆，测试面同时维护**单调只增落账计数** `p6_exit_handoff_total`（P6′ 完成且验证通过后才 +1，close 不清零），并区分 close 前后快照：close 前已经完成的 P6′ 计数保留，join 后核对 `timer_owner != Some(死id)`、`backup != Some(死id)`（close 本也会清 backup，但 `timer_owner` 的继任值与 `p6_exit_handoff_total` 增量不会被 close 洗掉）。

## 8. 测试与 mutation 规格

> **章首统一硬声明（规格 ≠ PASS）**：本章全部测试套件与全部 mutation（含 T-Z1..Z12、T-ZB*、T-Z8b、T-Z8b-L3 与 M-Z*/M-ZB-*/M-ZC-*）均为**验收规格文本，本次文档合并未实现、未执行其中任何测试或变异，存在规格与绿灯 CI 均不构成 PASS**。本章一切时间/点火断言均为**工程测试阈值（SLO 断言）**——`park_timeout` 只承诺超时目标、到期重检与失效传播，不承诺实际返回或完成时刻；任何时间断言红 = SLO 越限，非理论保证被违反。U-ZB2、U-ZB3、U-ZB4、U-ZB5、U-ZB6、U-ZC-1 六项一律维持 **UNVERIFIED**，任何测试绿不得使其改标 PASS；PASS/FAIL 判定归审计方按交付清单出具。

### 8.1 测试基建、停靠纪律与探针账

| 件 | 形态 | 使用者 |
|---|---|---|
| `backup_elect_dock` | E1 CS 内停靠（持 Gate） | T-ZB1 / T-ZB2a·2b |
| `backup_reelect_dock` | E3 CS 内停靠（持 Gate） | T-ZB3/T-ZB4 |
| `callback_gate: mpsc` | callback 持住（基座测试基建复用） | T-ZB1/T-ZB2/T-ZB5 |
| `backup_armed_count()` 探针 | Gate 内快照：`backup.is_some() as usize`（+ per-node 臂态旗，测试面） | T-ZB2/T-ZB3（恰一 backup 断言） |
| per-node `unpark_count` | 基座测试基建复用 | T-ZB3/T-ZB5 |

确定性声明：交错全部以**停靠点构造**（持 Gate 停车，非 sleep 竞速）；时界断言 = SystemClock + 有界窗（C-14 配对，禁虚拟钟+worker）；「GateClock 注入锚」兑付为注入 Clock 的锚点由停靠钩钉线性化序（确定性来自停靠非来自钟）。钩间指令级交错不可穷举的诚实边界承 U-ZB3 loom 缺位边界。
基建增补（cfg(test)，SettleGate 形态平移）：`h1_dock/h2_dock/h3_dock/h4_dock`（对应 e1-e4 停靠，持锁态停靠与既有 reclaim_gate/register_gate 同形）；探针：`backup_arm_gen`（测试面快照：最近一次提交臂的 generation）、`park_state`（park 进入/返回旗）、`unpark_count`/`armed_count`（既有复用）。token 源基线参数格 = 8.2 中 e0–e5 六边 × 六操作共 36 格用例（τ0/τ0_sp 与三源扩展按 8.3 格账计入总 84 格）：每格按表注入 → 释放 → 断言终态码 + 点火 SLO 断言；同一格内多操作按序注入（组合格），每格红点归 M-ZC/M-ZB 对应变异。CI 压力循环承 U-ZB4。
测试探针账（全部 `#[cfg(test)]`，零生产字段）按返回事件三源互斥计数，发侧 `unpark_count` 不参与返回恒等式（sticky token 合并与 RUNNING 上置 token 使发侧调用数不等于返回数）：

- 在**测试 H5 返回包装点**按**测试分类标签**计三账：`tok_ret_cnt`（本测试场景标记的 token 源返回次数）、`timeout_ret_cnt`（timeout 源返回，取代原 `discharge_count` 别名）、`sp_ret_cnt`（经 spurious 注入分支返回次数）；
- 另设 `h5_return_total`（每次 H5 返回无条件 +1）；
- **自检恒等式改为**：`h5_return_total == tok_ret_cnt + timeout_ret_cnt + sp_ret_cnt`（按返回事件三源互斥分类计数，不用发侧 `unpark_count` 参与恒等式）；`unpark_count` 仅作发侧唤醒强度独立指标保留。
- 在 `spurious` 注入返回时**显式断言 token 消费计数不变**：`tok_consume_cnt_after == tok_consume_cnt_before`（测试 H5 封装内的 token 消费观测仅测试面统计，或等价断言 `sp_ret_cnt` 增量恰 1 而 `tok_ret_cnt` 增量 0）⇒ 从探针上钉死「spurious 不算 token 消费」。

### 8.2 handshake 边注入表（含 τ0 / τ0_sp）

| 边＼操作 | Register | Cancel | Reclaim | Rearm | stop | close |
|---|---|---|---|---|---|---|
| e0 | PR0 格（第 6 章） | PR0 | PR0 | PR0 | S→目标承接 | X |
| e1 | B2 格 PR1：R/T | R/T（早醒安全向） | 锚不变：B′ 照常 | B2 格 PR1：R/T | S | X |
| e2 | R（未过 H3）/ T-待达（已过） | R / 早醒安全 | 无效（d_b 口径含跳墓碑） | R / T-待达 | S（复核见 stop） | X（复核见 closed） |
| e3 | T-待达 → 醒重采 | T（token 同 CS 必达） | 无影响（A 保持） | T-待达 | T → 醒见 stop → EXIT | T → 醒见 closed → EXIT |
| e4 | token 保持至 H5 ⇒ 立即重采（M-ZC-c 红点边） | 同左 | A 保持 | 同左 | token ⇒ 醒 ⇒ EXIT | token ⇒ 醒 ⇒ EXIT |
| e5 | 新鲜重臂/领取 | 重臂 next | 重臂同值 | 重臂 next | EXIT 已定 | EXIT 已定 |
| τ0（H5 timeout 返回点醒后第一语句后、LP-1 前；`phase←discharged` 落点） | B6 格（着陆 PR）结论 | B6 格结论（墓碑已可见） | B6 格结论 | B6 格结论 | S（H1/H3 见 stop → EXIT） | X（见 closed_g → EXIT） |
| τ0_sp（`ForceSpurious` 注入返回点；物理停靠位置同 τ0、`wake_source=spurious`） | SD 覆盖格（= Cover(O, B6, PR)） | SD / B6 同格（spurious 不消费 token，后续 State 读见墓碑） | SD / B6 同格结论 | SD / B6 同格结论 | S → EXIT | X → EXIT |

每格预期结局与第 6 章统一矩阵及场景证明一一对应。`τ0` 与 `τ0_sp` 共用「H5 返回点醒后第一语句后、LP-1 之前」物理停靠位置，按 `wake_source` 区分进入方式、分列计数；`τ0_sp` 仅发生于 H5 睡中（B4）的 spurious 返回分支。UNVERIFIED：停靠钩间指令级交错不可穷举（U-ZB3 保持，案例表为终态口径）。

### 8.3 空堆测试 T-ZB2a/T-ZB2b 与 T-ZB6 三源 84 格规格

| # | 名称 | 构造（确定性停靠） | 预期状态 | 断言（工程阈值/SLO 口径） | mutation 红点 |
|---|---|---|---|---|---|
| **T-ZB2a** | **空堆长期静止零周期醒** | owner busy 持住（callback_gate）；B 当选 backup，H2 读得 None ⇒ 无限 park（park_state 探针=睡）；固定墙钟窗 W（CI 档，SystemClock） | 全程零站点、零超时源 | 窗内 unpark_count 增量 == 0 ∧ B.park_state==睡 ∧ armed_count ≤1；**零周期醒为判据（非密度预算）** | 任何周期臂回归（如重引入有界哨兵臂）→ wake ≥1 → 红；M-ZB-h（双选举）→ armed 探针红 |
| **T-ZB2b** | **空堆转非空通知触发重采样**（两子场景） | (i) register 站点：同 T-ZB2a 基态，中途注册 D；(ii) rearm 站点（3.4 判别场景）：B 领取到期 Every 任务 T（E3 提升 C，C 于 H2 读得 None ⇒ ∞ park），B 回调返回重臂 push | C 醒（token）→ H1-H5 重臂至 D/next → P2b④ 到期领取 | D/T@next 在 [deadline, deadline+工程阈值] 点火（SLO 断言）；owner 全程未返回（gate 仍持）；armed_count 恒 ≤1 | M-ZC-f（站点 4 漏唤醒）→ (ii) 滞留至 owner 返回 → 红；M-ZB-a/M-ZB-f → (i) 红 |

**T-ZB6 套件扩维**：

**T-ZB6 套件扩维**：

- 新增参数维 **wake_source ∈ {token, timeout, spurious}（三值互斥；spurious 由 cfg(test) ForceSpurious 接缝在 gate_park 内短路返回注入，不调 OS park 不消费 token）**。timeout 源的确定性构造：MockClock 推进越过 d_b、无站点注入 ⇒ park_timeout 自然到期（纯 timeout 返回，零 token）。
- 新增停靠边 **τ0 = park 返回点**（discharge 事件边，phase←discharged 落点，先于循环顶复检；SettleGate 形态平移）。
- 格账（r5.4.1 三源）：总 84 格 = token 源 36 格（既有 e0–e5 × 6 操作）+ timeout 源 24 格 + spurious 源 24 格。
  - timeout 源 24 格 = τ0 × 6 操作（6）+ e0/e1/e2 三边 × 6 操作 timeout 源重跑（18）；spurious 源 24 格 = τ0_sp × 6 操作（6）+ e0/e1/e2 三边 × 6 操作 spurious 源重跑（18），τ0_sp 与 τ0 同为 park 返回点停靠位置、按注入源区分。
  - e3/e4 对 timeout 与 spurious 均不扩：两者皆为 park 返回事件，只发生于 H5 睡中（B4），H3 后未进 H5 无 park 可返回，结构不可达。
  - 五必选 T-ZB6-τ1..τ5 在 wake_source ∈ {token, timeout, spurious} 三值下全部参数化执行（其 τ0/e0–e2 注入点已含于 84 格内，不重复计数）；新增判别用例 T-ZB6-MZC-h-spurious-recheck 专钉 M-ZC-h。
- 探针增补（cfg(test)）：`timeout_ret_cnt`（timeout 源返回计数；原 `discharge_count` 名称的精确化）＋ `tok_ret_cnt` ＋ `sp_ret_cnt` 与 `h5_return_total`：自检恒等式改为 `h5_return_total == tok_ret_cnt + timeout_ret_cnt + sp_ret_cnt`（三源返回事件互斥计数；发侧 `unpark_count` 因 sticky 合并/在 RUNNING 置 token 不等于 token 消费返回次数，不入恒等式）；`backup_phase`（测试面相位快照，零生产字段）。

**mutation 映射（新增 M-ZC-g + 既有五格映射）**：

| # | 变异（改坏→红→还原） | 停靠点 | 预期（变异态） | 断言与红点 |
|---|---|---|---|---|
| **M-ZC-g**（新增） | **discharge 后跳过重检**：timeout 返回后不回 H1/H2，按旧 d_b 直接重睡/复用旧锚 | τ0 停靠；τ0-Register 格注入早锚 D | D 不入新臂视图 ⇒ 按 stale 臂睡满 | T-ZB6-τ1：D 迟点火超工程阈值 → 红；`backup_phase` 快照恒 discharged/none 不翻 → 辅助判别。与 M-ZC-b 正交（b 在 H3 复核失败点携带复用，g 在醒后分派点跳过重检），合取覆盖「错误保留旧 deadline」全形态（裁决 mutation 清单第 2 类补全） |
| τ1（交错1） | M-ZB-f（register 站点漏唤醒） | e0/τ0 | D 滞留 | 迟点火红（本章 8.5 M-ZC-a..f 原样） |
| τ2（交错2） | M-ZC-d（cancel 账本吞并；#109 独立性判别向） | e1/τ0 | 墓碑滞留 | 驻留计数红（本章 8.5 M-ZC-a..f 原样） |
| τ3（交错3） | M-ZC-e（退出清账不交接） | e1/e2 | C 无限 park | 早锚迟点火 + INV-BACKUP-COVER 红（本章 8.5 M-ZC-a..f 原样） |
| τ4（交错4） | M-ZC-a（跳 gen 复核）/ M-ZC-c（吞 token） | e1/e2/τ0 | 旧臂携过期视图提交 / 长睡 | 簿记探针红 / 迟点火红（本章 8.5 M-ZC-a..f 原样） |
| τ5（交错5） | M-ZC-e（E3 缺席） | τ0/e0 | 幽灵账 | 双判别红（本章 8.5 M-ZC-a..f 原样） |
| M-ZC-h（新增） | spurious 返回后跳过重检、携带旧 d_b 直接再进 H5 | τ0_sp 停靠；`ForceSpurious` 一次性注入 | 未重读 H2 按旧锚重睡 | `T-ZB6-MZC-h-spurious-recheck` 跨 H5 必经 H2 重检序断言红（详见 8.4） |

### 8.4 可注入 spurious 接缝与 M-ZC-h 规格

**注入位置**：所有 worker 睡眠（backup H5、owner ⑧、plain ⑧）收口于同一薄包装函数 `gate_park(park_dur: Option<Duration>, mode_tag)`（设计层命名；生产实现中就是一个直接调用 `thread::park()` 或 `thread::park_timeout(d)` 的极薄内联函数，**不在 Gate/State 锁内调用**）。该函数内部结构（伪代码/签名级描述，非本轮写产品码）：

```text
fn gate_park(park_dur, mode_tag) -> ParkWakeTag:      // ParkWakeTag ∈ {TokenOrOther, TimedOut, InjectedSpurious}（生产侧可省略返回值）
    #[cfg(test)]
    if let Some(ParkFault::ForceSpurious) = TEST_PARK_FAULT.take_one_shot() {   // 原子 swap(0) 一次性消费注入令牌
        TEST_PARK_PROBE.note_spurious_injected();                                // sp_ret_cnt + 1；不改任何 token
        return ParkWakeTag::InjectedSpurious;                                     // 直接返回：不调 OS park、不调 unpark、不消费 token
    }
    // 生产唯一分支（测试未注入时同样走这里）：
    match park_dur { None => thread::park(), Some(d) => { thread::park_timeout(d); } }
    #[cfg(test)] TEST_PARK_PROBE.note_real_park_return();                          // 仅测试探针计数
    返回 std 返回结果（生产调用方丢弃归因，只执行 phase ← discharged）
```

- **为什么不调 OS `park` 而直接在测试分支返回**：Rust 协议侧能观察到的「spurious return」的全部效果 = 「控制流从 park 调用返回 + 协议自身未执行任何 token 消费语句」。本接缝在不调用 `park` 的同时也不调用 `unpark`、不动任何 Gate/State 字段，随后落入**完全相同的 `phase ← discharged` 第一语句** ⇒ 对协议状态机而言与真实 OS spurious return **逐状态等价**，且确定性 100%、零墙钟等待、可与 `SettleGate`（现码 :294–:362）组合精确停在 τ0_sp。这比「真睡再等 OS 偶发假醒」（可能 CI 跑百万次一次不触发）具有严格更强的判别力。
- **与真 OS park 的关系**：接缝只在 `#[cfg(test)]` 编译单元存在，生产编译产物零字段零分支；真 `park`/`park_timeout` 调用行保持唯一生产路径（未注入测试照常覆盖真 OS park 返回路径）。测试缝放在 **H5 调用点外侧/包装函数内**而非在 H5 之后模拟状态改写，因此 `phase ← discharged` 的生产语句是真实被执行的（不会被测试绕过）。
- **非 backup 臂共用**：`gate_park` 同样包住 owner ⑧ `park_timeout` 与 plain ⑧ `park()`，因此 plain/owner 路径的 spurious 返回也自动遵守同一 discharged/重检纪律（plain 醒后本就回 LP-1 ④ 重检）。
| 项 | 内容 |
|---|---|
| **编号 / 名称** | **`M-ZC-h`：spurious return 后错误沿旧锚再次 park（skip-recheck after spurious）** |
| **变异改坏点** | 在 H5 返回点之后的 discharged 分派处：当返回来自 park 且未被判定为 closed/stop 时，**跳过 LP-1 的 P2b④/H1-H2 重检，不执行 H2 `next_pending_deadline` 采样，直接携带本轮进入 H5 前的旧 `d_b` 重新设置 `phase = pending` 并再次调用 H5 `gate_park`**（或在 `loop` 内形成「H5→H5」不回 LP-1 的短回路）。 |
| **预期行为（变异态）** | spurious 返回未带来新 token，也未改变旧 `d_b`；变异线程跳过重检按原 `d_b` 再次长睡。若真实环境偶发 spurious 恰好发生在「早于 d_b 的新 deadline 已被外部写入但通知被某缺陷吞掉/尚未送达」的边界上，旧臂将漏守至 `d_b`；即使在有 token 的场景，`d_b` 复用本身违反 discharged 分派禁令。 |
| **测试名与确定性注入构造** | 测试名 **`T-ZB6-MZC-h-spurious-recheck`**（同时作为 T-ZB6-τ1 在 `wake_source=spurious` 下的 mutation 判别实例）。构造：B 当选 backup 并提交 `d_b = D_old`（远锚）进入 H5；测试缝一次性注入 `ParkFault::ForceSpurious`；B 从 `gate_park` 返回触发 `phase←discharged` 时，经 `SettleGate` 形态停靠在 **τ0_sp（返回点与 LP-1 之间）**。 |
| **主判据断言点（不被 token 掩护）** | **结构重检簿记断言**：测试探针维护单调计数 `h2_state_read_seq`（每次 H2 `next_pending_deadline` State 读完成时 +1）与 `last_h5_entry_h2_seq`（每次进入 H5 时记录当时的 `h2_state_read_seq`）。断言：在 spurious 返回之后、下一次进入 H5（或进入 owner/plain park）之前，必有 `h2_state_read_seq_now >= last_h2_seq_at_spurious_return + 1`（或若本次直接 EXIT，则断言退出码 ∈ {stop, closed} 且无第二次 H5 进入）。**变异体未重读 H2 就重入 H5 ⇒ 在进入第二次 H5 的测试挂钩点立即 panic（断言红），确定性 100%、不依赖任何 producer token 是否在场**。 |
| **为什么不用单一「早锚点火超时」当唯一判据** | 若 τ0_sp 停靠期间用 register 注入早锚 D，站点会 unpark(B) 置 sticky token——正确实现与「只重睡一次的变异」都可能因 token 而早醒，导致 liveness 断言**被 token 掩护而假绿**（与 M-ZC-a 同类 token 掩护问题）。因此主判据取**跨 H5 必经 H2 的重检序断言**（直接钉住「discharged 后必须重检、禁沿旧锚直接再睡」这条协议不变量本身）。辅以零 token 场景：若需 liveness 辅助红点，用 cfg(test) 专用堆夹具在 B 睡稳后**仅写入堆不发 unpark** 放入早到期项 D（仅测试夹具隔离 token 变量，生产协议从不走该路径），断言 D 在工程阈值内点火（SLO 断言）——变异版睡旧 `d_b` ⇒ D 迟点火红。 |
| **改坏→红→还原纪律** | 改坏（插入 H5→H5 跳重检分支）→ 跑 `T-ZB6-MZC-h-spurious-recheck` 必红（簿记断言点红，记录失败信息）→ 还原 → 同测试连同 T-ZB6 spurious 24 格全绿。 |
### 8.5 M-ZC-a..h 与 M-ZB 族、基座 M-Z mutation 规格

| # | 变异（改坏→红→还原） | 停靠点/注入 | 预期（变异态） | 断言与红点 |
|---|---|---|---|---|
| M-ZC-a | H3 复核跳过 `generation==g0` | h2_dock 停 B；e2 注入 register(早锚 D)；放行 | 提交携旧 d_b 而 gen 已进 ⇒ 「臂代数 ≥ 事件代数 ⇒ 臂含事件」簿记不变式破 | `backup_arm_gen` 探针：< 事件后 generation → 红。**诚实注**：liveness 轴被 token 掩护（早醒安全向，单事件重采自愈）⇒ 判别力在簿记轴——这正是第 6 章 PR1 格分析所依赖的前提，变异钉其成立 |
| M-ZC-b | 复核失败不弃旧 d_b（携带复用，跳 H2） | h3_dock 停 B；注入 register(D 早于 d_b) → gen 变 → 放行 | 重入 H1 后仍臂旧（晚）值 ⇒ D 无臂守；token 早醒循环但 d_b 恒旧 | D 迟点火超工程阈值 → 红；醒计数异常放大（重臂循环空转）辅助判别 |
| M-ZC-c | H3 提交后、H5 前插入 token 消费点（中间 park——裁决禁止形态） | h4_dock 停 B；e4 注入 register(D)；放行 | 中间 park 吞 token ⇒ H5 按旧 d_b 长睡 ⇒ D 漏守 | D 迟点火超工程阈值 → 红（liveness 直判）；4.5 白名单 grep 闸为静态伴生闸 |
| M-ZC-d | cancel 站点 Gate CS 内以 gen++ 吞并 cancel_epoch++（取消账本被 Gate 机制破坏） | FLOOR 次 cancel 后触发 reclaim 断言（:1573/:1596/:1488 形态复用 + Gate 化后新用例） | epoch 不进 ⇒ snapshot−scanned 恒 < FLOOR ⇒ 不扫堆 ⇒ 墓碑滞留驻留 | reclaim 后堆内墓碑数/驻留计数断言红（账本轴直判）。**注**：「仅删 gen++ 保留 epoch++」向被 token 掩护（cancel 早醒安全向）⇒ 非判别变异，登记不采；判别向取账本吞并（裁决「#109 的取消账本不能被 Gate generation 机制破坏」对应） |
| M-ZC-e | backup 退出清账但不交接（P4′③/P6′③ 跳过 E3 提升） | backup_reelect_dock 停 E3 CS 前；stop(B) 注入；放行 | C 保持 plain 无限 park；owner busy ⇒ 早锚无人守 | 早锚迟点火超工程阈值 → 红（liveness）+ INV-BACKUP-COVER 探针（armed_count==0 ∧ owner busy ∧ 表非空）→ 红（invariant）双判别 |
| M-ZC-f | 站点 4（rearm）漏唤醒 backup（⑤′ 缺席） | T-ZB2b(ii) 场景构造 | C ∞ park 不醒 ⇒ T@next 滞留至 owner 返回（无界窗） | T@next 迟点火超工程阈值 → 红；register/cancel 站点对应变异 = M-ZB-f（既有，正交保留） |

与 M-ZB 族关系：M-ZB-a..h 全部保留（E1/E3/清账/双醒/唯一性轴）；M-ZC-a..d 钉 handshake 代数轴、M-ZC-e/f 钉交接与站点 4 轴——M-ZC-a..f 与 M-ZC-g（8.3）、M-ZC-h（8.4）及 M-ZB 族合取覆盖各修订轴。结构性变异（无运行时红）如实登记：锁序不变项归第 1 章锁序论证；Gate 白名单违规 = grep 闸（含 4.5 中间路径窗）。
| # | 变异 | 红于 | 钉住的不变量 |
|---|---|---|---|
| M-ZB-a | E1 选举删除（publish 恒 plain） | T-ZB1 / T-ZB2a·2b | INV-BACKUP-COVER 选举方向 |
| M-ZB-b | backup 醒后不重读 State（直接重臂旧值） | T-ZB1（领取缺失红）+ 空堆长窗重臂缺失暴露 | P2b④ 强制重检（D-Z1「竞争领取」） |
| M-ZB-c | E3 重选删除（backup 移除即清账不提升） | T-ZB3 | 交接原子性/覆盖接续 |
| M-ZB-d | backup 移除不清账（幽灵 backup） | T-ZB3（探针 INV-BACKUP）+ T-ZB2a/b（后续选举被幽灵抑制） | INV-BACKUP 成员约束 |
| M-ZB-e | panic handler 去 E3（直接 resume_unwind） | T-ZB4 | 第 7 章死前交接承重序 |
| M-ZB-f | 四站点通知中 backup 路 unpark 删除（只醒 owner） | T-ZB5 | 引理 D-传播（锚新鲜度） |
| M-ZB-g | backup claim 不清账不重选 | T-ZB3 变体（B 领取后第二到期滞留） | P2b④ 出口账目 |
| M-ZB-h | 双选举（E1/E3 不查已有 backup） | T-ZB2a（armed_count ≤1 探针） | backup 唯一性 |

与 r5.1 M-Z8b 族的关系：M-Z8b-a/b/c 钉 **owner 身份轴**（panic 交接/醒后即观察/L2 出口）；M-ZB 族钉 **backup 身份轴**（选举/重选/传播/唯一性）。两轴正交（不同 Gate 字段、不同 Docking 面），合取覆盖双撤除排除的两侧变异面。结构性变异（无运行时红，如实登记）：锁序不变项由 r5.1 附录 C 承接（r5.2 无新嵌套）；Gate 白名单违规 = grep 闸。

M-ZB-a..h 钉 backup 身份轴（选举/重选/传播/清账/唯一性），与 M-ZC-a..h 的 handshake 代数、旧臂复用、token 消费、账本、E3 交接与站点 4/spurious 重检轴正交合取。结构性变异（无运行时红）如实登记：锁序不变项归第 1 章锁序论证与白名单 grep 闸，禁宣称运行时变异完备。

| # | 变异 | 红于 | 备注 |
|---|---|---|---|
| M-Z1 | 删 owner park handshake 的 Gate 复检（②/④ 跳过） | T-Z2 | 丢醒主锚 |
| M-Z2 | owner 定向 unpark 改为唤醒任意 waiter（错目标） | T-Z1/T-Z6 | 锚事件打不到观测者 |
| M-Z3 | handoff 链跳过 owner 转移（链内新 claim 者不接 owner 角色） | T-Z5 | 链断裂/接力失效 |
| M-Z4 | 重复 owner（转移不清旧 / 双任命） | T-Z3/T-Z8 | 唯一性 |
| M-Z5 | swap_remove 遗漏 wait_slot 改写 | T-Z7 | INV-SLOT |
| M-Z6 | stop 不摘 waiter 槽 | T-Z3/T-Z7 | 残留/双醒目标 |
| M-Z7 | close 不广播（只置 State.closed） | T-Z9 | parked worker 睡过关闸 |
| M-Z8 | owner 退出不选继任者（直接置 None 不查 waiters / 不交接） | T-Z8 | 观测者真空 |
| M-Z9 | callback 前不交接 owner（waiters 非空仍直接跑） | T-Z4 | 先交接再执行 承重规则 |
| M-Z10 | （本文）idle 协议有 ready work 仍 park（去掉 P2④ 检查） | T-Z11 | PM 修法本体 |
| M-Z11 | （本文）callback 返回后不重采样直接沿用旧锚入睡 | T-Z12 | P2⑨ 禁令 |

### 8.6 L2/L3 测试与 mutation 注入规格（T-Z8b / T-Z8b-L3 / M-Z8b-*）

沿用现码 `SettleGate` 测试基建（`scheduler.rs` :294–:362，字段 `register_gate`/`reclaim_gate` 在 :389/:394 仅在 cfg(test) 构造）的惯例，新增一个 `#[cfg(test)]` 故障注入器 `FaultHook`（生产构建零字段零分支）：
- 结构（概念）：`site: AtomicU8`（武装的目标步骤编码：`0=off, 1=reclaim_cancelled, 2=clock_sample, 3=next_pending_deadline`，外加 L3 测试内部变体码）+ `mode: AtomicU8`（`0=锁外注入, 1=State/Gate 锁持有中注入`）+ `consumed: AtomicBool`（`swap(true)` 一次性触发，保证只炸一次、handler 内绝不重触发）+ `payload_tag: &'static str`（预置静态字面量，如 `"L3_FAULT_RECLAIM"`, `"L3_FAULT_CLOCK"`, `"L3_FAULT_ANCHOR"`，`panic_any(tag)` **零堆分配格式化**携带可 downcast 的精确标记）。
- 三个注入点具体位置（在产品实现落地时按下列位置接线）：
  1. **`reclaim_cancelled`**：函数内 `lock(&self.shared.state)` 成功之后（锁内变体测 poison）与 State 锁释放之后锁外 `drop(removed)` 之前（锁外变体）各设一个 `fault_hook.check(Site::Reclaim)` 测试点。
  2. **时钟采样**：采用**测试专用 `Clock` 包装 `FaultClock`**（`#[cfg(test)]` 构造 `Arc<dyn Clock>` 注入 `with_spawn`（:470）——复用现有 `with_spawn` 构造缝而非新造构造入口）。`FaultClock` 内包 `SystemClock`（遵守 G29-D11 配对约束：`SystemClock` 语义 + 真实 park，不混 MockClock 与真实 condvar worker），未武装时把 `now_instant()` 原样委托给内层 `SystemClock`（零行为变化）；武装且命中 `Site::ClockSample` 时在 `now_instant()` 内 `panic_any("L3_FAULT_CLOCK")`。这真实覆盖 `worker_loop` :1263 时钟采样调用行与 Z H4 `Clock.sample`。
  3. **`next_pending_deadline`**：在函数 `next_pending_deadline`（现码 :853–:871）State 锁获取后（锁内变体）与函数返回前的末次 State 读前/测试钩点（锁外变体）设 `fault_hook.check(Site::NextPendingDeadline)`；同时验证锁外墓碑 `drop(entry)` 路径用 `Drop` 触发 fault 的捕获闭包对象亦可作为补充构造（可选非必选格）。

| 测试名 | 参数与注入 | 断言①（P6′ 交接先于线程终止落账） | 断言②（原 panic 原因/payload 传播，fail-visible） | 断言③（名册与 gate 账目无残留，join 后核对） |
|---|---|---|---|---|
| **`T-Z8b`**（既有保留，口径修订） | L2 入口（tick 框架段 hook）与 L3 入口两路 | L2：panics++ 与 P6′ 在 `return` 前完成（`p6_exit_handoff_total` 增 1）；L3 同 7.7.5 HB 序 | L2：`panic_count` +1 且正常退出（G29-D6）；L3：`panic_count` **不变**且原 payload 传出 | 同下述 ③ 口径，继任者醒后首 ④ 在工程阈值内点火早锚（SLO 口径） |
| **`T-Z8b-L3`**（新增主套件，6 格参数化） | `step ∈ {reclaim_cancelled, clock_sample, next_pending_deadline}` × `poison_mode ∈ {lock_free（锁外/不持锁）, lock_held（State 锁持有中或 Clock 调用无锁）}`；环境：owner A 是死前 holder（名册 `timer_owner=Some(A)` 或 `backup=Some(A)`），余表含 B（继任者），堆内有到期/将到期锚任务 D；若测 owner=AnotherBusy 场景可另设 backup 参数子格 | join 返回 `Err` 后（mutex release→join HB）读 `p6_exit_handoff_total` 增量恰 == 1；并设时序证据：在 `resume_unwind` 前一刻测试探针记录 `handoff_done_before_unwind == true`（线程退出清理回调/TLS 析构中读取该 flag 已为 true，证明交接落账先于线程退出落账——用 TLS/线程退出析构观察而非事后猜时序） | 在测试线程用 `catch_unwind(AssertUnwindSafe(|| handle_or_raw_join()))` 包住 join，断言得到 `Err(e)` 且 `e.downcast_ref::<&'static str>() == Some(&tag)`（`&'static str` payload 的字符串内容逐字等于注入 tag）；并核对 `panic_count` 未因 L3 增加。**注意不裸调 `WorkerHandle::join` 而不接 panic**（它 :1204 会 resume_unwind 到测试线程）：外层 catch 接住即可核对原 payload | 经测试面只读快照（`#[cfg(test)] fn gate_snapshot_for_test()`，零生产面）核对：`timer_owner != Some(死worker.id)`（要么等于继任者 B.id，要么 None）、`backup != Some(死worker.id)`、`waiters` 中无 `id==死worker.id` 且无 self `wait_slot` 悬挂；若该格有另一存活 owner busy 且余表非空则 backup 已被 E3 重选；后续 D 由继任 owner 或新 backup 在工程测试阈值内点火（SLO 断言）；若锁 poison 变体，其他 worker 随后 `lock`（`into_inner`）正常完成一次 register/tick 无死锁 |

| 变异编号 | 改坏内容（实现侧变异，不改测试断言） | 停靠/注入配合 | 预期红点（测试名 + 断言点） |
|---|---|---|---|
| M-Z8b-a（既有：panic catch 段去交接） | L2/L3 catch `Err` 分支跳过 P6′ 直接 `resume_unwind` / 退出 | T-Z8b 循环步 panic 注入；waiters={B} | T-Z8b 红：B 永不接管 owner（名册真空/继任不触发）；早锚 D 迟点火超工程阈值（SLO 红） |
| M-Z8b-b（既有：任命后直接 arm park） | 删除继任者首入口 P2′④ ready/State 检查（`timer_owner` 已移交但不检查即臂） | P6′② 继任任命后、首次 ④ 前停靠注入早锚 | T-Z8b 红：继任命者未观察即睡旧视图，早锚 D 超工程测试阈值点火（SLO 红）；与 M-Z8b-a「不醒来」正交 |
| **M-Z8b-c**（既有，原样保留并明确 L2） | L2 tick catch（:1270）出口去掉 P6′ 交接：`Err ⇒ panics++ ⇒ return`（现码裸行为） | L2 tick 框架步注入 panic；waiters={B}，堆内早锚 D | T-Z8b（L2 实例）红：`p6_exit_handoff_total` 增量 == 0 ≠ 预期 1（名册 `timer_owner` 残留死 A）；早锚 D 迟点火超工程阈值（SLO 红） |
| **`M-Z8b-L3-a`**（新增：L3 去交接） | L3 catch 已包，但 `Err(payload)` 分支**直接 `resume_unwind(payload)` 跳过 `p6_prime_l3_safe`**（等价于现码裸 unwind） | 三注入点任一（reclaim / clock / next_pending_deadline 三格各跑） | **`T-Z8b-L3` 全注入格红**：join 后核对 `timer_owner == Some(死A.id)` 或 `backup == Some(死A.id)` 或 self 槽位残留（断言③红）；`p6_exit_handoff_total` 增量 == 0 ≠ 1（断言①红）；残余 B 若依赖 E3/E1 亦触发早锚滞留 SLO 红 |
| **`M-Z8b-L3-b`**（新增：替换/吞原 panic） | L3 handler 完成 P6′ 后不 `resume_unwind(payload)`，改为 `panic!("L3 swallowed")` 或 `resume_unwind(Box::new("replaced"))`（新分配 Box） | 同三注入点 | **`T-Z8b-L3` 断言②红**：`e.downcast_ref::<&'static str>()` 得到 `Some(&"L3 swallowed")` 或 `"replaced"`，不等于注入的 `tag`（且 `panic_count` 若误走 `panic!` 路径亦偏离 L3 不计数预期）⇒ 原 panic fail-visible 被替换被确定性抓出 |
| **`M-Z8b-L3-c`**（新增：handler 内非毒化安全锁/ unwrap 触发二次 panic） | 将 `p6_prime_l3_safe` 的 `lock().unwrap_or_else(PoisonError::into_inner)` 改回 `lock().unwrap()`（或删掉内层 `catch_unwind`→abort 保护并在 `swap_remove` 前去掉边界检查），制造锁 poison 时 handler 二次 panic | `poison_mode = lock_held`（保证 Gate 或 State 锁 poison——本格需同时让 handler 对**被 poison 的那把 Gate 锁** unwrap：注入点设于 **Gate CS 内**的 loop-step 钩以令 Gate mutex poison），且测试**必须在该用例内以子进程隔离运行**（`std::process::Command` 调当前测试二进制加 `--exact T-Z8b-L3-abort-child --nocapture` 并给环境变量标记，防递归 spawn） | 父测试进程断言子进程 **`ExitStatus::success() == false`**（`std::process::abort()` 产生非零退出码/Unix SIGABRT，Windows 非零异常退出码），且子进程未打印出 `handoff_ok=true` ⇒ 证明二次 panic 走了 abort fail-stop 而非带着半更新名册继续存活传播。**严禁在主测试进程内直接跑该变异**（abort 会杀死测试 runner 进程本身） |

> 补充接线说明：为使 `M-Z8b-L3-c` 确实 poison 的是 **Gate** mutex（因 `p6_prime_l3_safe` 只取 Gate 锁），`lock_held` 变体分两类：`poison_target ∈ {state_lock, gate_lock}`；对 State 锁 poison 测的是后续 `reclaim`/`is_closed`/继任者 `④` 的 `into_inner` 恢复，对 Gate 锁 poison（loop-step 内 P2′/H1 Gate CS 测试钩注入）测的是 handler `into_inner` 恢复 Gate 锁成功。`T-Z8b-L3` 基线格覆盖两者，`M-Z8b-L3-c` 重点打 `gate_lock` poison。
### 8.7 基座测试 T-Z1–T-Z12（SLO 口径；T-Z8b 采用 8.6 修订版）

| # | 名称 | 构造 | 停靠点 | 断言（SLO 口径） | 判别力 |
|---|---|---|---|---|---|
| T-Z1 | 正向及时性（Z1 重述） | owner parked@60s；注 D=now+100ms；SystemClock | — | 任务在 [D, D+2s]（OS 时钟）点火；不晚于旧锚 | 锚变化直达 owner（M-Z2 变异红） |
| T-Z2 | owner park handshake | owner_arm_hook 停 owner 于 ⑦→⑧ 窗；注入 register+cancel 各一；放行 | Gate 释放后、park 前 | park 立即返回（owner_passes 增 + 工程测试阈值内醒）；无墓碑睡满 | M-Z1（删 Gate 复检）红 |
| T-Z3 | owner transfer 竞速 | transfer_dock 停交接 CS；并发 stop(新 owner) 与 register | P3④ 内 | 恰一 owner（探针）；被 stop 者不出现在 waiters/owner；无 waiter 遗失（全数 exit） | M-Z4（重复 owner）/M-Z6 红 |
| T-Z4 | owner callback + idle waiters（先交接再执行） | waiters={B}；owner claim 后 callback_gate 持住；断言交接先于 callback | transfer_dock + callback_gate | callback 持住期间 timer_owner ≠ 旧 owner（已交接）；新 owner arm 期间锚事件被新 owner 吸收（注早 deadline ⇒ 新 owner 工程测试阈值内醒） | M-Z9（callback 前不交接）红：旧 owner 带 owner 角色跑 callback ⇒ 探针红 |
| T-Z5 | parallel handoff | N=4 ready（delay=0）+ M=3 waiters；owner 醒 | P3 链 | 执行者 ≤ min(N,M)=3；链在无 ready 后终止（owner 重锚 park；worker_passes 增量有界） | M-Z3（跳过交接/链不断）红：waiter 唤醒数 < min(N,M) 或链空转 |
| T-Z6 | stop owner | stop(owner)；owner parked；waiters={B,C} | exit_dock | owner 定向醒并退出；B 或 C 恰一成为新 owner；无关 worker unpark_count=0 | M-Z2（唤醒任意 waiter 替代 owner）红：owner 不醒/继任错乱 |
| T-Z7 | stop waiter | stop(队列中 waiter W)；W parked | — | W 工程测试阈值内醒并退出；waiters 槽表探针：len−1、被移动节点 wait_slot 正确、无重复槽 | M-Z5（漏修槽位）/M-Z6（不摘除）红：探针 INV-SLOT 违约 |
| T-Z8 | owner exit race | exit_dock 停 owner 退出 CS；并发 register（早锚）+ close 两轮 | P6② 内 | owner 不永久为空（继任或置空后首个 idle 接管）；parked worker 无一遗漏唤醒；无挂死（有界看门狗） | M-Z8（不选继任）红 |
| T-Z9 | close | owner parked + 3 waiters + 1 callback 在途（callback_gate 持住） | — | 全部 parked worker 工程测试阈值内醒并 exit；close 有界返回（不等 callback）；放行后 join 成功；句柄侧任务全 Cancelled（额度回收，#58） | M-Z7（close 不广播）红：parked worker 睡过 close |
| T-Z10 | churn | live W=2；累计 spawn/exit 1000 次（#87 spawner 桩控速） | — | 全程 waiters.len ≤ 2、owner ∈ {None, live}、节点驻留 ≤ 2（探针连续采样）；终态无残留 | 驻留违约（懒删除回归）红 |
| T-Z11 | **mid-flight（PM 缺口）** | 构造 t0–t6 序列：A callback 持住（callback_gate）→ B 领 T2 持住 → **T3 DUE 注入** → A 返回进 idle | P2④（修法检查窗，持 Gate 停靠 A 于检查前，注入后放行） | T3 在 **A 的 idle 检查窗内被 A 领取并执行**（工程测试阈值内点火，OS 时钟）；A 未进入 waiters（探针）；不依赖 B 返回 | **M-Z10（idle 有 ready work 仍 park）红**：T3 滞留至 B callback 返回 ⇒ SLO 阈值断言超时 |
| T-Z12 | callback 返回后旧锚 | owner（waiters=∅）领 T1（长 callback 持住）；持住期间注 D=now+300ms（token 落 owner handle）；放行 callback | callback_gate | D 在 [D, D+2s] 点火（重采样生效）；不晚于旧锚 d_far=60s | **M-Z11（沿用旧锚入睡）红**：D 迟至 d_far ⇒ 断言红 |

## 9. 对 #52/#109 与 rustdoc 的义务接口

> 本章列出的 #52/#109 合同与 rustdoc 修订均为**实现波次待维护者确认的合同接口义务**：本合并只固化设计侧义务清单，未改动冻结 issue 正文、rustdoc 源码或仓库 ADR。D-Z2 非劣门（Y↔Z 预注册配对若越界则优化或回退，禁以正确性理由合并）对全部义务一体适用。

### 9.1 #52 Cancel 与锚语义修订条款（草案义务）

**修订 1-1【核心口径】**（合同修订草案；生效以维护者确认与 issue 正文更新为准）
- 现有语义（C-1/C-4 对表）：cancel 路径 zero-lock（不取任何调度锁）；park 锚由每个 worker 各自观测。
- 修订后条款草案：
  > Cancel 提交合同 = **O(1) 提交 + bounded synchronization**。同步段构成：TaskCell CAS（锁外，#109 语义原样）→ Gate mutex 临界区（generation 递增 + ≤2 次定向 unpark：Timer Owner 优先、已武装 Backup Observer 次之；四站点同构适用，worker 侧目标按第 7 章 `self_worker_id` 规则筛选）。**无堆扫描/重建、无 worker 遍历、无分配、锁内无 callback 与用户析构。** 本合同不再声称 lock-free / zero-lock；Wake Gate mutex 的引入为 D-Z2 窄修订批准范围。
- 归属说明：本次修订非性能豁免——Y↔Z 预注册配对若显示 Cancel 吞吐/尾延迟越非劣界限，Z 不得以正确性理由合并，必须优化或回退（D-Z2 原文）。

**修订 1-2【锚语义与观察者集合】**（合同修订草案，待维护者确认）
- 修订后条款草案：
  > park 锚 = 最近有效 deadline（跳墓碑，:854 形态）。**观察者集合** = {Timer Owner（主观察者，恒武装或处于有界转换），Backup Observer（仅 owner 忙/未武装转换且存在在表空闲 waiter 时武装，恰一名）}。其余空闲 plain waiter 纯 `park()`，其覆盖义务由 owner/backup 承担。有 deadline 时等待超时目标为 `max(0, d_b − now_s)`（`park_timeout` 只约束超时目标）；到期后必须重检 State，producer 锚变化通过 `generation++` + sticky unpark 使旧臂失效。实际重新运行/完成时刻不作墙钟上界承诺，overshoot 只按第 5 章 `observed_wall_clock_overshoot` 实测 SLO 报告。全部非 owner worker 均在执行 callback 时，执行延迟 ≤ 剩余 callback 时长（劳动力可用性披露口径，非协议缺口）。
- 跳墓碑语义单点继承：`next_pending_deadline`（:854 形态）单点统一「驱动不为墓碑多醒一拍」的口径。
**修订 1-4【stop 虚假醒登记句更新】**（合同修订草案，待维护者确认）
- 草案：无关 worker 因 stop 虚假醒的登记成本消除（定向唤醒，C-16 收窄）；**新增披露**：Backup Observer 懒降级每 episode 至多 1 次冗余醒（有界、零领取），owner/backup 双醒使 producer 事件唤醒数上界 2。

### 9.2 #109 取消契约与 cancel_epoch 账本独立性

**修订 2-1【锁面表述】**（合同修订草案，待维护者确认）
- 现有语义（C-4）：CAS 锁外、cancel_epoch++、全程不取 state 锁；reclaim_gate 停靠测试钉死禁取消侧持 state 锁；O(1)、不扫堆。
- 修订后条款草案：
  > 取消侧新增**取 Gate（Wake Gate，非 State 锁）**：临界区动作 = cancel 站点通知路由（generation++ + ≤2 定向 unpark）。#109「锁外取消」语义保持为「不取 State 锁」：CAS、epoch 递增、退役额度（#58 恰好一次）全部仍在 Gate/State 之外锁外完成。reclaim_gate 停靠测试面保持；**新增 Gate 侧停靠测试义务**（禁取消侧在 Gate 内做堆访问/Clock/分配——同形停靠断言，测试规格见第 8 章 8.1 基建）。
- O(1) 构成更新：CAS + epoch++ + Gate ×1 + ≤2 unpark。逐项非 O(1) 项披露义务按 O(1) 逐项披露口径（close O(W) 生命周期账单列，不入 Cancel 热路径）。

**#109 账本独立性硬约束**：`cancel_epoch` 递增仍在 cancel CAS 赢家路径锁外（:1125 形态原样），Gate `generation` 为独立的 mutex 内普通 `u64`；reclaim 触发判定只读 `cancel_epoch − scanned_epoch`（:934–:937 形态），绝不读取 `generation`。`M-ZC-d`（8.5）专钉在 Gate CS 内以 `gen++` 吞并 `epoch++` 的变异。

### 9.3 模块 rustdoc 义务清单

| # | 落点 | 义务（草案要点，待维护者确认） |
|---|---|---|
| 3-1 | 模块头（:58-67 邻域） | 新增「角色分离与双观察者」段：**四句式及时性合同 + W 模型（W-obs/W-duo 协议工作量组成与排除项）+ 空堆无限 park + 四站点通知（每事件 ≤2 定向 unpark）**；不含任何空堆周期常量或墙钟上界公式 |
| 3-2 | worker_loop 文档（:1240-1245） | 循环描述改三臂 park（owner/backup/plain）+ 循环顶分派序（stop/closed → owner → backup → 在表重决 → pending_role） |
| 3-3 | WorkerHandle::drop 文档（:1232 邻域） | 定向唤醒语义 + backup 移除即席重选（E3）披露 |
| 3-4 | close 文档（:887） | Gate 广播含 backup 清账；不 join/不等在途回调逐字保持 |
| 3-5 | 锚语义句（#52 锚条目 rustdoc 映射） | 观察者集合句（与 9.1 修订 1-2 同文：跳墓碑、超时目标、四句式合同②③） |
| 3-6 | 懒降级披露 | 每 episode ≤1 冗余醒（修订 1-4 同文） |
| 3-7 | `worker_loop` panic 覆盖范围文档（:1241–1245 邻域） | 明文区分 L1（callback）、L2（现码 :1270 仅包 `tick()`，Z 落地后退出前加 P6′ 交接）与**新增 L3**（外层 loop-step catch 覆盖范围与不重叠边界，见 7.7.2），声明 L3 未实现前 loop-step panic 裸 unwind 现状；披露 `p6_prime_l3_safe` 失败即 `abort()` 的 fail-stop 语义 |

### 9.4 #87 槽位边界接口（简）

`waiters` 表 + `timer_owner` + `backup` 为**唤醒路由用功能性槽位**，非诊断编号账本：一 live worker 至多一槽、退出/stop/close 及时摘除、不累计 spawn 总数、无 reservation/phantom 计数、spawn 失败零残留；驻留 O(W) 不随累计 spawn/exit 增长由 T-Z10 churn 测试（含 backup 探针）验证。`owner_armed` 与 `backup` 均为 Gate 内字段，不外泄。

### 9.5 prereg 基础纪律与 M-R52 指标面（合并 r5.3 改版口径）

状态：**FROZEN-PENDING**——纯设计/协议文本，零正式采数、零预写数字，所有预期均为先验而非读数。基础预注册文件本体（`unified-prereg-r4.md` 及其 G1–G8 门）不被本增量修改；r5 冻结时并入并重新冻结，正式采数解锁继承基线三层序（正确性门全绿 + mutation 改坏→红→还原归档 + 维护者验收 + 实现 SHA 回填）。W 矩阵、负载维度与环境冻结继承预注册基线。

采集前门增量（在基线 G1–G8 之上追加，全绿方可采 Z 臂）：

| 门 | 内容 | 继承 |
|---|---|---|
| G-R52-1 | 正确性门：第 8 章测试规格全部执行绿（含 T-ZB2a/2b、T-ZB6 84 格、T-Z8b 与 T-Z8b-L3）+ 对应 mutation（M-Z1..M-Z11、M-ZB-a..h、M-ZC-a..h、M-Z8b-a/b/c 与 M-Z8b-L3-a/b/c）逐条「改坏→红→还原」归档 | 新增 |
| G-R52-2 | 双醒/停靠钩装置自检：backup_elect_dock/backup_reelect_dock 停靠可复现、armed_count 探针零生产残留 | 新增（形态承 G7） |
| G-R52-3 | pilot 2 blocks：Y↔Z log-ratio MAD ≤ MDE_log/2 | r4 G5 同款 |
| G-R52-4 | 补丁面等价（F4/P_state）±MDE 带内 | r4 G6 同款 |
| G-R52-5 | C-14 配对合规：worker 面 = SystemClock + 真实 OS 线程；禁虚拟钟+worker | G29-D11 继承 |

M-R52 指标与判据（已并入零周期醒与四站点改版，旧周期候选档条目作废）：

| # | 指标 | 测量方法 | 面 | 验收/判据口径 |
|---|---|---|---|---|
| M-R52-1 | **idle CPU / 空堆醒计数密度**：两相位——(a) 全闲（无任务）；(b) owner-busy-heap-empty（callback 持住固定窗） | 测试面 `worker_passes`/`unpark_count` 探针差分 ÷ 窗长 + 进程 CPU 时间差分（OS API，非 criterion）；每档 W ∈ {2, 8}；W 窗长固定、预注册冻结 | 测试面（cfg(test) runner） | 判据改写：(a)/(b) 空堆均为**零周期醒密度**（>0 即红，对应周期臂回归或站点缺陷）；不再采集三候选周期档（原 FP-R52-1 档面积废除） |
| M-R52-2 | **wake amplification**：每次 producer 操作（四站点 register / cancel / rearm / reclaim>0）的 unpark 事件数，分层 owner Armed/Busy | `per-node unpark_count` 差分总和 ÷ 操作数；停靠钩控制相位分层（确定性非概率采样） | 测试面（Y↔Z 配对，Y 侧同口径计数） | 结构目标 ≤2 定向 unpark/事件（设计账非读数）；close 广播与 stop 定向单列记账 |
| M-R52-3 | **deadline overshoot**：`fire_time − deadline` 分布（p50/p95/p99/p99.9/max/N/分层/平台与 OS 版本），三层：s1 owner 武装到期 / s2 owner 忙 backup 领取（callback 10ms/100ms 档）/ s3 锚更新传播（含站点 4 重臂传播形态） | 事件级双时戳：注册点 t0 与点火观察点 t_f；**回调效果可见与 retire 落账为两个独立观察事件，分别时戳，禁假设原子**；OS 时钟；≥12 pairs × 层 | 测试面（SystemClock + 真实线程） | s2 层 p99 ≤ **工程阈值**（FP-R52-2 改版 = SLO 安全系数 × W-duo 先验）且对 Y 同层非劣；**工程阈值 = SLO 断言，非 `park_timeout` 理论保证**，红 = SLO 越限；max 标注「观测极值，非数学最坏界限」 |
| M-R52-4 | **Cancel/Register（并扩四站点）提交尾延迟**：CAS/State 提交起点 → Gate CS 出口（含 ≤2 定向 unpark）p50/p99/max | 锁外双时戳（中毒恢复 lock 前后），预分配环写缓冲；≥12 blocks × log-ratio 95% CI | 计时面（Y↔Z 配对） | 非劣门 D-Z2 不变：CI 越上界 ⇒ 优化或回退，禁以正确性理由合并 |
FROZEN-PENDING 登记簿（本增补续段）：

| # | 项 | owner | 解锁条件 |
|---|---|---|---|
| FP-R52-0 | Z 臂定义换版冻结 | 本设计文档维护方 | 正确性门 G-R52-1 + 维护者验收 |
| FP-R52-2 | M-R52-3 s2 层 overshoot SLO 安全系数（候选 ×2；W-duo 先验论证） | prereg 持有人 | 先验分布回收（U-ZB2 关联池）；采集前校准入 manifest，冻结后作 SLO 断言用（非界限兑现） |
| FP-R52-3 | 预注册对照矩阵 Z 列回填（≤2 unpark 行、backup 行、驻留行） | 本设计文档维护方 | 预注册合并冻结 |
| FP-R52-4 | G-R52 系门实现（正确性门归 CI 面；探针归装置票） | 实现波次 | 装置自检可跑；正式读数仍锁 |

> 原 `FP-R52-1`（空堆周期臂候选档位）已随第 3 章空堆规则 R2 整体删除，无替代项。
**统计纪律（全部继承预注册基线，零新增自由参数）**：

- 符号/方向、MDE_log = ln(1.05) = 0.04879、12 blocks、配对 log-ratio 95% CI、INCONCLUSIVE 处置（CI 跨 0 或 |median| < MDE ⇒ 不计胜出证据、禁宣称无回归）、>15% 回退规则、pilot 前置（G-R52-3）——逐条原样继承。
- M-R52-1/M-R52-2 为计数密度（非延迟）：比值类同用 log-ratio；计数零膨胀格（两侧皆 0）记 NO-EVENT，不入 CI（登记 manifest）。

**非劣界限与预期方向（先验口径）**：

- **Y↔Z 非劣预期（均为先验非读数）**：M-R52-4 两侧非劣（Z 增量 = Gate ×1 + ≤2 unpark）；M-R52-2 预期 Z ≤ Y（定向 vs 广播/全员）。M-R52-3 s2 层为 Z 新能力层：Y 无 backup 时该层退化为「callback 剩余时长」劳动力披露——该格为能力对照格，非劣判据不适用，如实报告两侧形态。
- **空堆相位成本**：M-R52-1 (a) 相位预期两侧同（owner 武装时 backup 不存在）；(b) 相位为 Z 独有账目，两侧均报告实际空堆周期醒计数（目标均为 0），不虚构造假对照。
- **越界处置**：任一非劣格 REGRESSED ≥ MDE ⇒ 按预注册基线评判流程 + D-Z2 硬条款（优化或回退）。
- **采集预算与未验证**：全部指标、门与统计参数当前均为 FROZEN-PENDING 文本，零正式读数；MDE 功效未经 pilot（G-R52-3 前置）；U-ZB2 的 overshoot 分布、U-ZB4 的停靠 flake 率与 U-ZC-1 的重臂站点尾延迟增量均未测（UNVERIFIED 见第 10 章）。

## 10. UNVERIFIED 登记簿与验证纪律

| # | 项 | 状态 |
|---|---|---|
| U-ZB1 | 原空堆周期醒长跑稳定性项 | 已随空堆规则删除（无替代项） |
| U-ZB2 | observed_wall_clock_overshoot 分布（含 ρ 采样延迟面）实测 | **UNVERIFIED**（U-Z2/U-Z3 同池；r5 采集解锁） |
| U-ZB3 | 停靠钩间指令级交错置信度（loom 缺位） | **UNVERIFIED**（案例表为终态口径，永久有效） |
| U-ZB4 | 停靠 flake 率（CI 压力绿窗） | **UNVERIFIED** |
| U-ZB5 | W 极大双醒热点增量 | **UNVERIFIED** |
| U-ZB6 | 空堆长跑零周期醒 + 空堆转非空通知重采稳定性（T-ZB2a/2b 压力面） | **UNVERIFIED**（改写自原哨兵长跑项） |
| U-ZC-1 | rearm 站点尾延迟/吞吐增量 | **UNVERIFIED**（新增） |

**纪律声明（裁决原话兑付）**：以上各项不因设计闭合升级为已验证；任何测试绿**不得**使 UNVERIFIED 改标 PASS；PASS/FAIL 判定归审计方按交付清单出具。

补充验证纪律：第 7 章 self-exclusion 三身份证明与 L3 `p6_prime_l3_safe` 控制流、以及第 4–6 章三相/矩阵证明均属**设计证明规格**；其成立以产品代码满足 R1/R2 承重义务并经独立审计与真实测试核验为前提。在实现、采数与审计核验完成前，任何人不得因文档合并、CI 绿或矩阵自洽而宣称 U-ZB2..U-ZB6、U-ZC-1 已解锁，亦不得宣称产品实现已批准。L3 新增控制流的覆盖范围、payload 保持与 `abort()` fail-stop 分支均须由第 8.6 节规格实测验证。

## 附录 D：历史裁决溯源与 supersede 关系索引（非规范条款）

> 本附录只提供历史溯源映射与出处索引，不构成任何规范条款；规范引用一律以本文第 0–10 章为准。历史文件正文与其字节校验清单均保持原样，逐文件 superseded 登记见 `INDEX.md`。本附录不照录任何历史被废句原文或补丁附注原文。

### D.1 一句话级来源 → 正典映射

| 规范主题 | 历史来源文件（全部仅作历史审计证据） | 本文落点与一句话关系 |
|---|---|---|
| Gate 基座、M-1..6、sticky 四落点、交错矩阵 | `z-candidate-role-separated.md` | 并入第 1 章；其中 B_obs 作墙钟上界的写法在第 5 章降格为协议工作量模型与实测 SLO |
| 角色账目、E1–E3/D1–D4、三角色状态机、INV-DUAL | `z-r52-design.md` | 并入第 2 章；原空堆周期臂规则与常量整体废除，由第 3 章 R2 无限 park 取代 |
| 空堆规则 R1–R4、发布穷举、站点 4 通知 | `z-r53-1-empty-heap-park.md` | 并入第 3 章；历史删除清单与裁决对照元数据不进入规范正文 |
| H1–H5 五步与握手内存序 | `z-r53-2-arm-handshake.md` | 并入第 4 章；原单态提交判定由 r5.4 三相生命周期取代，有效性与通知资格分账 |
| 及时性合同与 W 模型 | `z-r53-3-bound-downgrade.md`、`z-r54-1-timeout-contract.md` | 第 5 章采用四句式合同全文；r5.3 两句式及时性表述已被四句式取代，旧绝对墙钟措辞废除 |
| 四轴矩阵、P-comp/P-uni、场景 1–5 | `z-r53-4-dual-wake-matrix.md` | 并入第 6 章；五 B 列扩为 B1–B6 六列统一表，格数重算为 96 实格加 192 规则展开共 288 |
| 三相生命周期与 B6 显式状态、五交错 | `z-r54-2-arm-lifecycle.md`、`z-r54-3-timeout-discharged-matrix.md` | 第 4 章内嵌三相迁移算法（相位边界统一为 H5 进入点起 pending）与第 6 章 B6 行、五交错 |
| spurious 三源返回、SD 标签、探针账与 M-ZC-h | `z-r541-1-spurious-discharge.md` | 第 4、6、8 章统一为 token / timeout / spurious 三源互斥返回分类；SD 为覆盖子窗标签不扩名册轴；T-ZB6 扩至 84 格 |
| 一致性与补丁痕迹清理、合并映射模板 | `z-r541-3-consistency-and-index.md`、`z-r541-canonical-merge-plan.md` | 定义行直接替换、旧补丁附注清理与映射指令在合并内存副本上一次性应用，历史原文件零改动 |
| self-exclusion 三身份与站点 4 通知 | `z-r54-4-self-exclusion.md` | 第 7 章保留三身份逐路径证明与证伪条件；历史裁决汇总表（过程元数据）不进正文 |
| L3 loop-step catch 与死前交接安全控制流 | `z-r541-2-l3-catch.md` | 第 7 章内联正式 L3 规范：L3 于 r5.4.1 明列为**本方案新增必需控制流**（现码仅 L2 :1270），早期把 L3 简写为现码已有的读法已撤回 |
| #52/#109 合同接口、rustdoc 与 prereg 面 | `z-r52-contract-amendment.md`、`z-r52-prereg-supplement.md` | 并入第 9 章；原 B_duo 墙钟公式与空堆周期常量条目删除，M-R52 判据按零周期醒与四站点改版合并 |
| 测试拆分、M-ZC 族与 UNVERIFIED 登记簿 | `z-r53-5-test-mutation.md` | 并入第 8、10 章；T-ZB2 拆为 T-ZB2a/2b，六项 UNVERIFIED 原状态保留，U-ZB1 随空堆规则删除 |
| 早期 r5.1/r5.2/r5.3/r5.4/r5.4.1 贴票副本 | `z-candidate.for-issue.md`、`z-candidate-r51-for-issue.md`、`z-r52-for-issue.md`、`z-r53-for-issue.md`、`z-r54-for-issue.md`、`z-r541-for-issue.md` | 仅作历史 issue 发布快照保留，规范效力全部由本文取代（`z-r541-for-issue.md` 未列入 SHA256SUMS-r541，以 git 树核验未改动） |

### D.2 裁决、审计与合并授权索引

- 维护者分轮裁决与 PM 承诺锚（issue #337 评论）：`7940689480`（r5.2 形态裁决承诺）、`7942364423`（r5.3 测试/握手裁决）、`7943474573`（r5.4 合同/生命周期/B6/self-exclusion 裁决）、`7943505479`（r5.4 PM 承诺）、`7945988195`（r5.4 复核裁决及**正典形态裁决**：审计 PASS 后合并唯一规范正文并在索引标 superseded）、`7946249296`（r5.4.1 PM 承诺）。
- r5.4.1 独立对抗审计 PASS 与 G-MERGE 放行：设计验收 PASS 见维护者 comment `7947510145`；维护者 G-MERGE 开工指令确认合并范围覆盖 r5.1–r5.4 与 r5.4.1 并保留历史文件不删不改。
- 历史版本逐文件取代登记与校验说明：同目录 `INDEX.md`；合并正文哈希清单：`SHA256SUMS-canonical`。
