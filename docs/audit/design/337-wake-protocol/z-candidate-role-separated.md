# 候选 Z：角色分离 Wake Protocol（单 Timer Owner + Work Waiter）完整设计文档

**票**：#337 · 第五轮补充提案（候选 Z）设计验证 · 完整设计文档（与第三/四轮 X/Y 同规格）
**输入来源**：审计 Z 提案全文（2026-12-22 05:35:08 评论，§一~§六）；【PM】收货确认 + mid-flight 缺口申报 + 拟议修法（2026-12-22 05:43:38 评论，issuecomment-7938724951）；第三轮设计任务书（2026-12-22 03:42 评论，§四记账格式 + §六 7 项验收）；产品现状 `std-ext/src/scheduler.rs @ aedab60`（scheduler 最后一次产品改动 = cc27ef2，行号两版一致）。
**边界**：纯设计/证明/测试规格/复杂度记账。**零产品码、零采数、#52/#109 冻结正文未动**（合同修订义务在 §13 声明，不写 diff 正文）；不动 prereg r4（Z 臂归 r5，过正确性门后新增候选臂重新冻结）；不发 issue 评论。
**诚实声明**：本文按「攻击自己设计」纪律复查了审计提案与 PM 修法，发现并在文内如实处理三处：①§2.3 不变量的 PM 简写口径（「有 waiter 在睡 ⇒ 无 ready work 堆积」）需精确化为** designated-waker 覆盖式**才可全时成立（§3.1）；②PM 修法闭合的是**发布时刻**纯度，不闭合「owner 忙 + 时间自然越过 deadline」窗（§3.4 残留披露）；③审计提案未展开 **owner 线程 panic 死亡**路径——Z 结构下它使全部 waiter 失去 deadline 观测者，本文 §4.5 补齐（对 G29-D6 语义保持方式一并给出）。

---

## §0 文档定位与交付映射

| 输入 | 本文承接章节 |
|---|---|
| 审计提案 §2.1 状态与所有权 | §2.1（Gate 保护域数据结构，逐字段展开） |
| 审计提案 §2.2 Worker 状态机 | §2.2（六路径协议步）+ §2.3（状态机图） |
| 审计提案 §2.3 承重不变量 + PM 修法 | §3（全时闭合证明：反例推演 + 交错窗封闭 + 残留披露） |
| 审计提案 §三 锁序与线性化点 | §2.2 内存序标注 + §4.1（lost-wakeup 四落点） |
| 审计提案 §四 复杂度账 | §8（八行表 × 平均/摊销/最坏） |
| 审计提案 §五 测试与变异 | §6（Z1–Z12）+ §7（11 条 mutation） |
| 第三轮任务书 §六 7 项 | §10（逐项自检 + UNVERIFIED 三列） |
| 第三轮任务书 §四 格式 | §8（分平均/摊销/最坏）+ §9（通知入口覆盖矩阵） |
| 与 X r4/Y/R 关系（审计提案 §六） | §11（引用第四轮文档结论，不重写） |
| 产品现状逐条对表 | §1 |

---

## §1 现有合同对表（`std-ext/src/scheduler.rs @ aedab60` 逐条）

Z 只动 **wake/park 层**；下列逐条给出「现状 → Z 影响 → 处置」。行号为 HEAD 实测（scheduler 自 cc27ef2 未再改动）。

| # | 现有合同（现状） | Z 的影响 | 处置 |
|---|---|---|---|
| C-1 | Wake 原语 = 单 `Condvar signal`（Shared :373）+ `Mutex<HeapState>`；worker 经 `signal.wait_timeout/wait` 入睡（worker_loop :1246） | 换为专用 **Wake Gate**（Mutex，保护角色/槽位/generation）+ `Thread::park/unpark` 定向唤醒 + Gate 内 generation。State 锁与堆操作**原样不动**（审计 §2.1 明令不把堆操作迁入 Gate） | 改（局部）；#52 zero-lock 措辞修订义务同方案 2 流程（§13） |
| C-2 | 生产通知 5 站点，全部 `notify_all` 广播：register :718、close :910、reclaim :976（reclaimed>0）、cancel_inner :1127（CAS 赢家）、WorkerHandle::drop :1232；测试 teardown 3 处 :1751/:1809/:2029 镜像 stop 协议 | 目标改为：register/cancel/reclaim → **唯一 owner 定向 unpark**；close → owner + 全部 waiters；stop → 目标 worker。站点位置与条件不变（§9 矩阵） | 改（唤醒目标）；站点集合不变 |
| C-3 | park 锚语义（#52）：`next_pending_deadline`（:930）跳过堆顶墓碑；**每个** worker 各自计算同一锚并 park_timeout | 锚观测者 W → **1**（Timer Owner）；waiter 无超时 park（纯等工作）。#52「驱动不为墓碑多醒一拍」语义由 owner 单点继承；锚相（跳墓碑）逻辑原样复用 | 改（观测者数）；语义保持 |
| C-4 | 取消契约（#109）：TaskCell CAS 锁外（:1113）、`cancel_epoch++`、全程**不取 state 锁**（reclaim_gate 停靠测试钉死禁取消侧持 state 锁）；O(1)、不扫堆 | cancel 增加取 **Gate**（非 state 锁）：generation++ + owner unpark。#109 的「锁外取消」指 state 锁——Gate ≠ state 锁，停靠测试面保持；#52 zero-lock 文本口径需修订（§13） | 保持语义 + 修订声明 |
| C-5 | 墓碑惰性删除 + 阈值清扫（#52/#123）：TOMBSTONE_FLOOR=16/RATIO=4（:206/:210），锁内重建、锁外析构（reclaim_cancelled :930） | 原样不动；reclaim>0 站点增加 owner unpark（保守锚刷新） | 保持 |
| C-6 | close（G29-D3/D5）：State 锁内 `closed=true` + 清堆 + scanned_epoch 对齐（:887-930）；retire/析构锁外；幂等；回调内重入合法；**close 返回即完成，不等在途回调，不 join worker** | Gate 侧新增 `closed_g` + 广播（§2.2 P5）；State 侧序列原样；不 join 合同逐字保持。**close 必须先取 Gate 再取 State**（锁序 Gate⊃State，防与 idle 协议 Gate→State 嵌套成 ABBA，§4.4） | 扩展（Gate 侧）；State 侧逐字保持 |
| C-7 | join 语义（G29-D3）：`WorkerHandle::join` = close + 仅 join 本线程；**join 不是 join-all**；Drop 只停本 worker（#72 per-worker 信标），不 join | Z 不引入任何 join；Drop 信标路径改走 Gate（信标 store 移入 Gate 临界区 + 定向 unpark + O(1) 摘 waiter 槽，§2.2 P4） | 保持合同 + 改锁面 |
| C-8 | stop 判定窗口：现状「信标置位在 state 锁内、worker 谓词判定同在 state 锁内 ⇒ 无丢失唤醒」（WorkerHandle::drop 文档） | Z 的谓词判定移到 Gate 内（idle 协议入口 + 回调返回后），信标 store 同步移入 Gate 临界区——同构论证平移（§4.1） | 改锁面；论证平移 |
| C-9 | spawn 注入缝（#87）：`SpawnFn`（:279）+ `try_spawn_worker` 失败零残留、`WorkerHandle` 只在线程创建成功时存在 | Z 的 `WorkerNode` 构造序 = spawn 成功 → handle 发布（OnceLock）→ 才可进入 waiters/timer_owner 可唤醒集合（审计 §2.1 明令）——失败零残留结构性保持 | 保持 |
| C-10 | 无 worker 态：全句柄丢弃而调度器开放时，注册入堆不点火，直到再 spawn 或 close（spawn_worker 文档） | owner=None、waiters=∅：producer 的 Gate 临界区退化为 generation++ + no-op unpark；显式 `tick()` 内核不受影响 | 保持 |
| C-11 | worker 账本边界（#87）：「worker 数不计数，无编号可加，#87 明确不引入 worker 账本」（线程名诊断面） | Z 的 `waiters` 表 + `timer_owner` 是**唤醒路由用功能性结构**，不是诊断编号账本——但与 #87 决策的边界需维护者确认（D-Z3，§12） | 声明 + 待确认 |
| C-12 | 时钟纪律（issue#101）：注入 Clock 不得在 state mutex 下执行；锚时长用**锁外样本**；复检在样本之后锁内完成 | Z 同构：Clock 不得在 Gate 或 State 下调用；owner 锚样本锁外取，谓词复检 Gate 内完成，样本陈旧窗由 sticky token + Gate 内复检覆盖（§4.1） | 保持（锁面加 Gate） |
| C-13 | panic 纪律（G29-D6）：catch_unwind 只包 tick 点火驱动段，命中计数 + 退出；其余框架步骤 panic 沿线程 unwind、经 join 重抛、不计 panic_count | Z 补齐：owner 线程 panic 死亡 = 唯一观测者消失 → **unwind 路径必须先做 owner 交接再重抛**（§4.5）；计数面与重抛合同逐字保持 | 补齐（审计提案未展开） |
| C-14 | MockClock 配对（G29-D11）：`MockClock + tick` / `SystemClock + worker`；禁虚拟钟 + worker | Z 不改；Z 全部 worker 测试走 SystemClock + OS 时钟有界断言（§6） | 保持 |
| C-15 | 零自旋证据面：`worker_passes`（:998）idle 时静止 | owner park_timeout 到锚才醒、waiter 纯阻塞 park ⇒ 空闲圈数静止保持 | 保持 |
| C-16 | 虚假唤醒登记：现状「无关 worker 虚假醒来重算后重 park」为可接受成本（WorkerHandle::drop 文档） | Z 定向唤醒使无关 worker 不再因 stop 虚假醒——**语义子集收窄**，模块 rustdoc 需同步（§13 义务清单） | 改进 + 文档义务 |

---

## §2 机制规格

### 2.1 Gate 保护域数据结构

Gate = 一把专用 `Mutex<GateState>`（下称 **Wake Gate**，区分于 State 锁）。Gate 是**唯一**保护角色、槽位与 owner 身份的同步域；任务堆仍由现有 State 锁管理。

```rust
struct GateState {
    generation: u64,                  // 调度视图失效版本；Gate 内读写，非原子
    timer_owner: Option<WorkerId>,    // 唯一 deadline 观察者；Gate 内读写
    waiters: Vec<Arc<WorkerNode>>,    // parked 非 owner worker；槽位表
    closed_g: bool,                   // Gate 侧关闸旗（close 广播载体）
}

struct WorkerNode {
    id: WorkerId,                          // u32，spawn 序分配（路由用，非诊断编号，C-11）
    handle: OnceLock<Arc<Thread>>,         // 线程句柄；None = 未发布（不可被唤醒）
    wait_slot: Option<usize>,              // 在 waiters 中的槽位；仅 Gate 临界区内读写
    stop: Arc<AtomicBool>,                 // per-worker 停信标（#72 原样；store 移入 Gate CS）
    pending_role: Role,                    // 本次 unpark 的唤醒意图：WORK | OWNER；仅 Gate 内写、醒后 Gate 内读
}

enum Role { Starting, TimerOwner, WorkWaiter, Running, Exiting, Exited }
```

约定与不变量编号：

- **INV-SLOT**：`node.wait_slot = Some(i) ⟺ Arc::clone(node) == waiters[i]`；`swap_remove(i)` 后，被移动节点（原末位）的 `wait_slot` 在**同一 Gate 临界区**内改写为 `i`。禁止「懒删除永不压缩」——防止 X r3 的 immortal registry 换名回归（审计 §2.1 明令）。
- **INV-HANDLE**：`handle.set`（线程体首指令）sequenced-before 该节点进入可被唤醒集合（waiters push / timer_owner 赋值）——Gate 串行化 + 同线程程序序保证；unpark 方仅在 Gate 内读到已发布句柄（§2.2 M-3）。
- **INV-OWNER**：任意 Gate 线性化点上 `timer_owner` 至多指一个 live worker；赋值/转移/清除全部在 Gate 内；idle 协议的 check-then-set 由 Gate 互斥原子化（§4.2）。
- **INV-PUBLISH**（PM 修法承重点）：worker 发布 waiter 角色的 Gate 线性化点上，堆内不存在 `PENDING ∧ deadline ≤ now` 条目（发布前 Gate→State 嵌套检查，§3.1）。
- **INV-COVER**：任意时刻，每个 `PENDING ∧ deadline ≤ now` 条目都有 designated waker（三臂之一，§3.1）——Z 的全时正确性主不变量。

内存序总则（Z-M）：

| 编号 | 机制 | 序 |
|---|---|---|
| M-1 | State 锁（现有 `lock()` :420，中毒恢复） | mutex acquire/release ⇒ HB；堆操作全部锁内（现状不动） |
| M-2 | Wake Gate 锁 | mutex acquire/release ⇒ HB；generation/角色/槽位读写全部锁内，**无需原子**（比 X 的原子 epoch 更少序面） |
| M-3 | `handle: OnceLock<Arc<Thread>>` | `set` Release / `get` Acquire（std 文档保证）；发布先于入集合（INV-HANDLE） |
| M-4 | `stop: AtomicBool`（#72 原样） | SeqCst load/store（与现有合同一致）；store 点从 State CS 移入 Gate CS |
| M-5 | `park/unpark` sticky token | std 文档语义（unpark 先于 park ⇒ park 立即返回；token 饱和合并）——原语判定承 method1 尽调 §4.5（四条件全 ✔：sticky token/逐 handle 定向/纯 std/MSRV 1.87 不动） |
| M-6 | `cancel_epoch`/`live`/`capacity`/`panics`/`worker_passes` | 现状 SeqCst 原样，Z 不新增读者 |

**锁序全序**：唯一允许嵌套 = **Gate ⊃ State**（Gate 外层）。producer 恒为顺序两段（State 释放后才取 Gate，禁 State→Gate 嵌套，审计 §三.2）；close = Gate（广播）→ State（关闸清堆）两段嵌套，序合规；idle 协议 Gate→State 嵌套，序合规。锁等待图无环 ⇒ 无死锁（§4.4 复核 close 特例）。

**Gate 临界区白名单**（B-2 式纪律）：角色/槽位/pending_role/generation/closed_g 读写、`stop.store`、`Thread::unpark`、`Vec` push/swap_remove。**禁入**：heap 操作（归 State）、分配、析构、callback、Clock 调用（C-12）、join、任何阻塞 IO。违约闸 = grep 白名单 + PR 检查单（同 Y §B 形态）。

### 2.2 协议步：全六路径（伪代码级）

记 `lock_gate()` = Gate 互斥获取（中毒恢复，同 :420 纪律）；`top_ready(s)` = 堆顶跳墓碑后 `deadline ≤ now`；`claim(s)` = State 锁内 pop 堆顶 PENDING 条目。

#### P1 生产者路径（register / cancel / reclaim 三站点同构）

```text
P1（register :718 / cancel :1127 / reclaim :976）：
  ① State CS：堆变更（push / 无堆变更的 CAS+epoch++ / 清扫重建）——现状逐字
  ② 释放 State
  ③ lock_gate()
  ④ generation += 1
  ⑤ if let Some(owner) = timer_owner, owner.handle 已发布： owner.handle.unpark()   // 至多一次，定向
  ⑥ unlock_gate()
```

- producer **只 unpark owner**，不触 waiters（审计 §三 锚变化路径原样；§四「唤醒唯一 owner」）。「有可执行任务 ∧ 空闲 worker → 一个 Work Waiter」的事件类经由 owner 链与 idle 自检兑付（§5 口径声明）。
- close 拒绝路径 / 容量拒绝 / CAS 输家：无堆变更 ⇒ 不通知（现状合法省略平移，§9）。
- reclaim 保留 `reclaimed > 0` 条件（现状 :976 条件平移；保守刷新锚）。
- producer 恒定两段序（State→Gate），与 owner 的 Gate→State 嵌套构成全序无环。

#### P2 owner park 路径（idle 协议 = 角色决策 + PM 修法检查 + 锚臂）

worker 每轮循环顶（stop/closed 复检后）进入 idle 协议：

```text
P2 idle_protocol(w)：
  ① lock_gate()
  ② if closed_g ∨ w.stop.load(SeqCst)：unlock → EXIT（P6）
  ③ if timer_owner.is_none()：timer_owner = Some(w.id)          // 首个 idle worker 成为 owner（Gate 串行 ⇒ check-then-set 原子）
     → unlock → 转 P2-owner 臂
  ④ 【PM 修法】State CS（Gate→State 嵌套）：
       if top_ready(s)：task = claim(s)                        // 有 ready work：直接领取，绝不带工作入睡
          → unlock(State+Gate) → run_callback(task)（全锁外）→ 回循环顶
       else：d = next_pending_deadline 口径的堆顶（跳墓碑，C-3 语义单点化）
  ⑤ if 本 worker 原 role = WorkWaiter（被 handoff 唤醒后落到此路径）：按 pending_role 分派后重入本协议
  ⑥ publish：
       - 若 w 是 owner：保持 owner，d 即锚
       - 若 w 非 owner：wait_slot = waiters.len(); waiters.push(w); role = WorkWaiter
         —— INV-PUBLISH 线性化点（此刻堆内无 ready work，④ 已核）
  ⑦ unlock_gate()
  ⑧ park 臂：
       - owner：park_timeout(d − now_sample)     // now_sample = ⑦ 之前锁外取样（C-12）
       - waiter：park()                           // 无超时：纯等工作（handoff/close/stop 唤醒）
  ⑨ 醒后回循环顶（唤醒意图分类在下一轮 Gate 内完成：stop/closed/WORK/OWNER）
```

- **sticky token 封闭「Gate 释放后、实际 park 前」交错**（审计 §2.2 原文语义）：该窗内到达的 producer unpark 置 token ⇒ ⑧ 立即返回 ⇒ 回循环顶重采样。四落点穷尽证明 §4.1。
- owner 醒来（超时或 token）回 ②：重采样（堆顶已变则换锚；有 ready work 则经 ④ 领取）。**禁止携带旧锚直接入睡**——回调返回后同样经此路径（M-Z11 变异锚，Z12 测试）。

#### P3 handoff 链（owner 唤醒后的工作分发）

```text
P3 owner_wake(w)：                                        // w 醒来且 role 校验 = TimerOwner
  loop {
    ① lock_gate(); if closed_g/stop → EXIT
    ② State CS（Gate→State）：if top_ready(s)：task = claim(s) else { unlock×2 → 转 P2 ③臂重锚/park } 
    ③ unlock(State)
    ④ if waiters 非空：                                    // §2.3 承重规则：先交接再执行
         v = waiters 任一槽（取末位）；swap_remove + 修 v.wait_slot（INV-SLOT）
         timer_owner = Some(v.id); v.pending_role = OWNER; v.wait_slot = None
         v.handle.unpark()                                 // Gate 内定向
         unlock_gate(); run_callback(task)（全锁外）       // w 变为普通执行者
         → 回循环顶（此后 w 走 idle 协议：owner ≠ 自己 ⇒ ④ 分支成 waiter 或领工）
    ⑤ else（waiters 空，其余全忙或无其它 worker）：
         unlock_gate(); run_callback(task)（全锁外）
         → 回循环顶                                        // 期间收到的 token 保留；返回后禁沿用旧锚（P2 ⑨）
  }
```

- 接力终止：某轮 ② 发现无 ready work ⇒ 持 owner 角色重锚 park，链自然终止；每 waiter 每episode 至多被 unpark 一次（Z5 断言）。
- 交接与前交错的并发安全：v 被移出 waiters 先于 unpark（Gate 内）；v 若在「publish 后、park 前」窗收到 token ⇒ park 立即返回（同 P2 ⑧ 论证）。
- producer 锚事件落在交接窗：timer_owner 已 = v ⇒ unpark 打到 v 的 handle；v 尚未 arm ⇒ token 存续到其 arm 后首 park ⇒ 立即醒重采样（§3.3 窗 3）。

#### P4 指定 worker stop（WorkerHandle::drop / join 前置）

```text
P4 stop(target)：
  ① lock_gate()
  ② target.stop.store(true, SeqCst)                        // 信标 store 移入 Gate CS（C-8 论证平移）
  ③ if target.wait_slot = Some(i)：swap_remove(i) + 修被移动节点槽位（O(1) 摘除，INV-SLOT）
  ④ if target.handle 已发布：target.handle.unpark()        // 定向；运行中 callback 不受影响（非中断语义，G29-D2 保持）
  ⑤ unlock_gate()
```

- 目标无论 owner/waiter/running 都醒或带 token：醒后循环顶见信标 → EXIT（P6）。owner 走 P6 的继任选择。
- 不 join 合同保持（C-7）：Drop 语义逐字；无关 worker 零虚假醒（C-16 收窄，§13 文档义务）。
- 测试 teardown 3 站点（:1751/:1809/:2029）镜像本路径（现状镜像关系平移）。

#### P5 close

```text
P5 close()：
  ① lock_gate()
  ② if closed_g：unlock → 转 State 侧幂等早退（现状 :890 形态）
  ③ closed_g = true
  ④ 广播：unpark(owner if any)；对每个 waiter：swap_remove 全部 + 修槽位 + unpark
     —— O(W) 生命周期广播（审计 §四：不计入 Cancel 热路径口径）
  ⑤ unlock_gate()
  ⑥ State CS（现状 :887-905 逐字）：closed = true；std::mem::take(heap)；scanned_epoch = cancel_epoch 快照
  ⑦ 锁外 retire 循环（CANCELLED）+ 析构（现状逐字）
  ⑧ 不 join、不等在途回调（G29-D3 合同逐字）；幂等；回调内重入合法（重入时 ② 早退 + ⑥ 幂等）
```

- **Gate 先于 State**：若 close 先取 State，则与 idle 协议的 Gate→State 嵌套构成 State→Gate 反向等待 ⇒ ABBA 死锁；Gate-first 使 close 与 idle 协议在同一全序上串行（§4.4）。
- 在途回调不受影响：callback 全锁外（Gate/State 均不在手），跑完后回循环顶见 closed_g/stop → EXIT；其任务已被 ⑥ 清堆回收额度（retire 恰好一次，#58 保持）。
- close 窗口内 register 交错：register 的 State.closed 检查与 ⑥ 同锁线性化——先于 ⑥ 提交的注册被 ⑥ 清堆（与现状「register Ok → close 清堆 → 句柄侧 Cancelled」语义一致，逐字平移）；后于 ⑥ 的注册得 Err(Closed)。Gate 侧的 ④ 广播覆盖全部 parked worker（含 ⑥ 前刚 publish 的 waiter——④ 在其后于 Gate 全序 ⇒ unpark 必达或 token 必存，§4.1）。

#### P6 exit（worker 终态：stop / close / panic 三入口）

```text
P6 exit(w, panic_tag)：
  ① lock_gate()
  ② if timer_owner == Some(w.id)：                          // owner 退出 → O(1) 继任选择（审计 §2.2）
       if let Some(v) = waiters.pop 末位：timer_owner = Some(v.id); v.pending_role = OWNER;
          v.wait_slot = None（swap_remove + 修被移动节点）; v.handle.unpark()
       else：timer_owner = None                              // 之后第一个 idle worker 接管（P2 ③）
  ③ else：if w.wait_slot = Some(i)：swap_remove(i) + 修槽位  // waiter 退出自清（防残留；waker 通常已摘，此为 belt）
  ④ role = Exited；unlock_gate()
  ⑤ 线程结束（panic 入口：resume_unwind 原样重抛，C-13 合同保持）
```

- **panic 入口特判**（§4.5，审计提案未展开项）：owner 线程框架步骤 panic（非 fire 内 callback panic——那已被 fire 层 catch 摘除，:770-773/:790-793）时，unwind 会越过循环顶。Z 以 `catch_unwind` 包**循环步**（不含 fire 内段，计数面不变）：Err ⇒ 先跑 P6①-④（含继任选择）⇒ `resume_unwind` 原样重抛。若 unwind 已越过 P6（防御不可达态）：Gate guard 析构放锁，timer_owner 残指死线程——close 广播仍可终止全体（unpark 死 handle = token 无害，U-Z1），但开放期观测者缺失，故 catch-第一步是**承重**实现义务（M-Z 系测试 Z8b 钉）。
- 正常退出口（stop/close 唤醒）与 panic 入口共用 ①-④；无 waiter 时 owner 置空 ⇒ 无 worker 态合同（C-10）保持。

### 2.3 状态机（文本式）

```text
                  spawn 成功（#87 零残留）
                        │
                        ▼
                   ┌─────────┐  Gate: owner==None 首个 idle   ┌──────────────┐
                   │STARTING │──────────────────────────────►│ TIMER_OWNER  │◄─────────┐
                   └────┬────┘                               │ (park_timeout│          │
                        │ Gate: owner≠None                    │  = 锚)       │          │ 重锚/重采样
                        ▼                                    └──┬───┬───┬───┘          │
                   ┌────────────┐   handoff: pending_role=OWNER  │   │   │              │
                   │ WORK_WAITER│◄───────────────────────────────┘   │   │ 超时→claim   │
                   │  (park())  │                                    │   ▼              │
                   └──┬──┬──┬──┘        handoff: pending_role=WORK  │ [waiters 非空 → 先交接]
                      │  │  │            ┌──────────────────────────┘ │
          stop/close──┘  │  └──stop/close│                        ▼  │
          （定向 unpark） │               ▼                 ┌──────────┐
                         │          ┌──────────┐           │ RUNNING  │ callback 全锁外
                         │          │ RUNNING  │──────────►│ (owner 未│ waiters 非空 ⇒ 先交接再跑
                         │          │ (waiter  │ 回循环顶   │  交接态) │ waiters 空 ⇒ 直接跑
                         │          │  领工态)  │           └────┬─────┘
                         │          └────┬─────┘                │ 回 idle 协议（禁沿用旧锚）
                         ▼               ▼                      ▼
                   ┌──────────────────────────────────────────────┐
                   │ EXITED  （stop 信标 / closed_g / 框架 panic；P6 先交接再退出）│
                   └──────────────────────────────────────────────┘
```

线性化点登记（§六-1 承接）：

| # | 线性化点 | 位置 |
|---|---|---|
| L-Z1 | owner 任命 / 转移 / 置空 | Gate CS 内 `timer_owner` 赋值（P2③ / P3④ / P6②） |
| L-Z2 | waiter 入队（INV-PUBLISH） | P2⑥ push（前置 ④ ready 检查） |
| L-Z3 | waiter 出队 | P3④ / P4③ / P5④ / P6③ 的 swap_remove |
| L-Z4 | 任务领取 | State CS 内 pop（P2④ / P3②，与现状 tick 的 pop 同锁同语义） |
| L-Z5 | 锚发布 | P2⑥-⑦（owner role + d 锁内定稿、Gate 释放即线性化） |
| L-Z6 | 停信标生效 | P4②（Gate CS 内 store ⇒ 与醒侧 Gate 内 load 串行） |
| L-Z7 | 关闸 | Gate 侧 closed_g（P5③）；State 侧 closed（P5⑥）——两侧各自线性化，register/cancel 与 close 的竞态按 State 锁序裁决（现状合同平移） |

---

## §3 §2.3 承重不变量全时闭合证明

### 3.1 不变量精确化（对 PM 简写口径的修正声明）

PM 申报的口径：「拟议修法使『有 waiter 在睡 ⇒ 无 ready work 堆积』全时成立」。**该简写按字面读不可全时成立**，原因与 deadline 语义有关而非修法强度有关：ready work 可由**时间自然流逝**创造（堆顶 deadline 被时钟越过，无任何生产者事件、无任何锁参与），在「观测者醒来并领取」之前的任意异步系统中都存在「ready work 已成、执行尚未开始」的瞬态。字面式（睡着的 waiter ⇒ 堆内任何时刻无 ready 条目）在任何协议下都可被时钟交错击穿。本文将不变量精确化为可证形态：

> **INV-COVER（designated-waker 覆盖，全时）**：任意时刻，堆内每个 `PENDING ∧ deadline ≤ now` 条目 e 至少存在一个 designated waker，属三臂之一：
> - **臂 A（armed）**：timer_owner parked，其 park_timeout 锚 ≤ deadline(e)；
> - **臂 B（obligated）**：timer_owner 正在 callback 或有界转换中，且其返回路径被协议**强制**重采样（P2②⑨；token 已由 producer 交付或重采样兜底）；
> - **臂 C（in-flight）**：某 worker 正处于 claim→callback 之间且 e 对其可见（State CS 内刚 pop 或即将 pop）。
>
> 延迟口径两类：臂 A ≤ park 超睡 ρ + handoff 链；臂 B ≤ owner 剩余 callback 时长（**劳动力可用性界**，数据相关，§5 声明）；臂 C 为进行中。**任何 ready 条目永无「无 designated waker」态 ⇒ 无堆积**。

> **INV-PUBLISH（发布纯度，PM 修法）**：worker 发布 waiter 角色的 Gate 线性化点上，`top_ready = false`（发布前 Gate→State 检查）。

两式合取的直读：**waiter 入睡的每一刻，堆内无无人认领的 ready work**；入睡后新出现的 ready work，其 designated waker 是 owner（臂 A/B）——waiter 的沉睡不构成对任何 ready work 的遮蔽。「无 ready work 堆积」按此精确口径全时成立；字面口径不成立且不可修（除非 waiter 带超时 = 退回全员观测者形态，见 §3.4 备选 B）。

### 3.2 无修法反例逐步推演（PM 缺口的机械化）

W=2 {A, B}；任务 T1@now+1s、T2@now+1.2s、T3 稍后注入。无修法形态 = idle 协议省略 P2④ 的 ready 检查。

| t | 动作 | 状态（owner / waiters / 堆） | 违约点 |
|---|---|---|---|
| t0 | A 进 idle：owner=None ⇒ A=TIMER_OWNER，arm@1s | owner=A parked / ∅ / {T1,T2} | — |
| t1 | B 进 idle：owner≠None ⇒（无检查）publish waiter，park() | owner=A parked / {B} / {T1,T2} | — |
| t2 | 时钟越 T1：A 超时醒，claim T1；waiters={B} 非空 ⇒ 交接 owner→B，unpark B；A 执行 T1 callback（长，测试可持住） | owner=B醒/待arm / ∅ / {T2} | — |
| t3 | B 重采样：T2 未到期 ⇒ B arm@1.2s，park | owner=B parked / ∅ / {T2} | — |
| t4 | 时钟越 T2：B 醒，claim T2；**waiters=∅** ⇒ 审计 §2.3 领取时刻规则放行：B 直接执行 T2 callback（长，持住） | owner=B **RUNNING** / ∅ / ∅ | 领取时刻合法 |
| t5 | A 的 T1 callback 返回 → idle 协议：owner=B≠None ⇒（无检查）publish waiter，park() | owner=B **RUNNING** / {A} / ∅ | **领取时刻规则对此刻无约束——缺口诞生** |
| t6 | producer 注入 T3 DUE（D=now）：State push；Gate：generation++，unpark(owner=B) → B 在跑 callback ⇒ **token 置于 handle** | owner=B RUNNING / {A parked} / {T3 ready} | **审计 §2.3 禁止的状态被 mid-flight 构造出**：唯一 owner 跑无界 callback，idle worker 在睡，ready work 无人执行 |
| t7 | 若 B 的 T2 callback 再持 60s ⇒ T3 滞留 60s；期间任何新 idle worker 同样只 publish，无自救 | 同上 | 违约持续放大 |

变体（生产者事件在 publish **之前**落地）：t5′ producer 先注 T3（token 落 B handle），t5″ A publish waiter——A 的发布时刻堆内**已有 ready work**，无修法检查不到 ⇒ INV-PUBLISH 违约可见化。两变体共同根因：审计 §2.3 只在**领取时刻**强制「waiters 非空 ⇒ 先交接」，而「owner RUNNING + waiter 诞生」是 mid-flight 自由到达态，Z1–Z10 无一覆盖（PM 申报属实）。

### 3.3 修法后交错窗封闭（逐窗论证）

修法 = P2④（park 前 Gate→State ready 检查，有则领取）。逐窗封闭：

| 窗 | 交错 | 封闭论证 |
|---|---|---|
| 窗1 | waiter 发布时刻堆内已有 ready work（3.2 变体） | P2④ 在 publish 前同 Gate CS 内查 State：ready ⇒ 领取执行，**publish 不发生** ⇒ INV-PUBLISH 点式成立 ⇒ 窗内不存在「带工作入睡的 waiter」 |
| 窗2 | waiter 已睡（发布时无 ready work），producer 注入 due 条目 | producer P1⑤ unpark owner；owner 状态两种：(a) parked ⇒ 臂 A/B：醒 → P3 链把工作送到 waiter（交接或 WORK 唤醒由 pending_role 路由）；(b) RUNNING（3.2 t6 态）⇒ 臂 B：token 已置，返回路径强制重采样（P2②⑨）⇒ owner 返回即排水。**designated waker = owner 恒存在** ⇒ INV-COVER 臂 B 闭合；延迟 = owner 剩余 callback（§5 声明） |
| 窗3 | 交接窗（owner claim 后、新 owner arm 前）的锚事件 | 交接在 Gate 内把 timer_owner 改指 v；此后 producer unpark 打 v.handle。v 尚未 arm ⇒ token 存续到 v 首 park ⇒ 立即醒重采样。旧 owner 的观测义务终止于交接线性化点，新 owner 的义务自同一点起——两段义务在 Gate 全序上无缝衔接，无观测者真空 |
| 窗4 | waiter「publish 释放 Gate 后、park 前」 | waker（P3/P4/P5）的 unpark 在 Gate 内且先摘槽 ⇒ 若落在该窗：token 置位 ⇒ park 立即返回 ⇒ 循环顶按 pending_role 分派。sticky token 案例与 §4.1 case-3 同构 |
| 窗5 | owner callback 返回窗 | P2②：回 idle 协议入口，Gate 内复检 stop/closed，State 重采样——**禁携带旧锚入睡**（P2⑨ + Z12 变异钉）。窗内到达的一切事件（token/closed/信标）在该复检可见（mutex HB） |
| 窗6 | exit/close 与角色并存 | P5④ 广播先于（Gate 全序）任何「广播后才 publish」的 waiter 的 park ⇒ unpark 必达或 token 必存；P6② 保证 owner 退出必选继任或置空 ⇒ 「waiters 非空 ∧ timer_owner=None」不可达（除 P6② 与 P2③ 的 Gate 串行间隙——两 CS 互斥，间隙内新 idle worker 走 P2③ 自己接管） |

窗 1–6 与 §4.1 四落点合取 ⇒ INV-COVER 三臂在全部六路径上无未覆盖交错。臂 B 的延迟非零且数据相关——这是**申报的界**，不是未闭合（§5）。

### 3.4 残留窗诚实披露（修法不闭合的窗口）

**残留 R-Z1（time-passing ∩ owner-busy）**：waiter 在 t 时刻 publish（此刻无 ready work，INV-PUBLISH 过），其后**无生产者事件**、堆顶 deadline 被时钟自然越过、owner 恰在长 callback 中 ⇒ 该条目落臂 B：等 owner 返回。PM 修法不闭合此窗（修法是发布时刻的一次性检查；worker 已睡，无再检查点）。定量：延迟 ≤ owner 剩余 callback 时长；触发前提 = 「owner 领取时 waiters 空 → owner 直接跑 callback → callback 期间他者 publish waiter → 堆顶自然到期」。

**与现状实现的诚实对比**：现状全员各自 arm 同一锚 ⇒ 堆顶自然到期时**任一 parked worker** 的 wait_timeout 到点即醒即执行——现状**没有**此残留窗。Z 用「观测者 W→1」换通知成本 W→1，代价即此窗。**这是候选 Z 的核心交换，不是缺陷隐匿点**；采纳与否 = 维护者对「长 callback 期间自然到期任务可接受 callback 剩余时长延迟」的裁决（D-Z1，§12）。

**缓解备选（均记录、不默认采纳）**：
- 备选 A（producer 双醒）：due 注册时 Gate 内额外唤醒一个 waiter（审计事件分类第二行的直兑）。闭合窗2 的臂 B 延迟至 unpark 量级；代价 = producer 目标选择 + pending_role=WORK 路由面 + 双醒与 owner 链的去重证明。**不闭合 R-Z1**（自然到期仍无生产者事件）。
- 备选 B（waiter 带锚超时）：waiter publish 时 arm 到所见堆顶。闭合 R-Z1；代价 = deadline 交叉唤醒回到 W 级——**违背 Z 头条主张**（「不需要 W 个 worker 同时持有同一个 timer」），实为退回 Y/现状交叉形态，只保留锚变化定向化收益。归 r5 若 D-Z1 裁决需要时再立。
- 备选 C（owner 忙时自晋升）：idle worker 见 owner RUNNING（需 owner_state 细化）则夺主。闭合 R-Z1 且保 W→1；代价 = owner demotion 路径 + 旧 owner 返回去重，协议面最大。列为证伪后升级位。

---

## §4 正确性论证

### 4.1 lost-wakeup 消除：sticky unpark 四落点穷尽（与方案 1 文档 §6.2 同规格）

观察窗 = owner 一轮锚臂（P2）：记 **s** = Gate 内复检（② + ④ State 读定稿 d），**r** = Gate 释放（⑦），**p** = park 进入（⑧）。生产事件 e（State 提交 → Gate: generation++ → unpark(owner)，同线程程序序）的 Gate 临界区落点：

- **e-Gate < 本轮 s**（本轮 Gate 获取前完成）：owner 的 ④ State 读在本轮 Gate CS 内 ⇒ e 的 State 提交 happens-before 该读（e 序：State 先于其 Gate CS；Gate 全序把 e-Gate 排前）⇒ owner 读到新堆顶 ⇒ 锚正确，无需 token。若 e 的 State 提交在 owner 的 State 读**之后**、而 e-Gate 仍在 s 前：结构性不可能——owner Gate→State 嵌套连续持锁，e 的 State 提交须排在 owner State CS 前后二者之一：排前 ⇒ 上半；排后 ⇒ e-Gate 亦排后（producer 禁持 State 等 Gate，序恒 State→Gate）⇒ 落下述窗内 case。
- **s < e-Gate < r**（复检后、释放前）：不可能——s 与 r 同一 Gate CS，Gate 互斥排除 e 插入。
- **r < e-Gate < p**（释放后、park 前，零函数调用窗）：e 的 unpark 置 token；该窗 owner 无消费点 ⇒ token 存续至 ⑧ ⇒ park 立即返回 ⇒ 回循环顶重采样（本轮锚旧但从未入睡）。
- **e-Gate > p**（park 后）：owner 已 parked ⇒ unpark 直接唤醒（M-5 主语义）⇒ 重采样。
- **虚假唤醒任意落点**：醒即回循环顶重采样；无 token 时 park_timeout 按锚继续——多余迭代有界（每 token ≤ 1 次假醒）。

waiter 侧同构：waiter 的可唤醒事件（P3/P4/P5）全部 Gate 内 + 摘槽先于 unpark ⇒ 对 waiter 的 r→p 窗同样被 token 封闭；waiter 无锚 ⇒ 无「睡满旧 deadline」态。与方案 1 文档 §6.2 的差异仅在承载机制：mutex HB 替代 SeqCst epoch 全序（Gate 互斥给出同样的 case-split 完备性），token 语义两案相同。P-1..P-5 对应不变量：P-1（复检先于状态读取）= P2 顺序；P-2（r→p 纯度）= ⑦⑧ 间无调用（实现纪律，测试 Z2 停靠钉）；P-3（生产者全走 Gate+unpark(owner)）= §9 矩阵 + grep 白名单闸；P-4/P-5（无 ABA 载体/枚举完备）由 INV-SLOT/INV-HANDLE 承担。

### 4.2 owner 唯一性

任命（P2③）、转移（P3④/P6②）、置空（P6②）全部 Gate CS 内；idle 协议的「owner==None ⇒ 自命」check-then-set 在 Gate 互斥下原子。两个 worker 同时进 idle：Gate 全序串行 ⇒ 先者任命、后者见 Some 走 waiter 分支。转移时旧 owner 同 CS 内失去身份（timer_owner 改指）⇒ 不存在双 owner 线性化点。exit 竞态（owner 退出 ∧ register 同时）：P6② 与 P1⑤ 同 Gate 全序——先 P6 ⇒ register 见 None（unpark no-op）或见新 owner；先 P1 ⇒ 退出者醒见信标退出（P6 交接照常）。变异锚 M-Z4（重复 owner）→ Z3/Z8 红。

### 4.3 wait_slot 无残留

INV-SLOT 的操作性证明：全部出队路径（P3④/P4③/P5④/P6③）在同一 Gate CS 内 swap_remove + 被移动节点槽位改写；全部入队路径（P2⑥）push + 自写槽位。`wait_slot` 只在 Gate 内读写 ⇒ 无并发读写窗。churn 不累积：exit 自清（P6③ belt）+ close 全清（P5④）+ stop 定向摘除 ⇒ 节点驻留 = live worker 数（审计 §四 驻留行；Z10 churn 测试 + `registry_len()` 式探针钉）。变异锚 M-Z5/M-Z6 → Z7 红。

### 4.4 close 不 join 合同保持（G29-D3/D4/D5 对表）

- **不 join**：P5 无任何 join 调用；`WorkerHandle::join` 路径（close + join 本线程）不在 Z 改动面；join-all 仍须逐句柄（合同逐字）。
- **不等在途回调**：callback 全锁外；close 的 Gate 广播只置退出意图，不等待；在途回调跑完后 worker 自行 EXIT。
- **回调内重入 close**：重入线程取 Gate ⇒ ② 幂等早退 ⇒ ⑥ State 幂等早退；无自等死锁（回调持零锁）。
- **回调内 Drop 自己的 WorkerHandle（P4）**：当前线程 = 目标 worker 自身：Gate 取到 ⇒ 信标置位 ⇒ 醒侧=自己：回调返回后循环顶见信标 EXIT；无 join ⇒ 无自等死锁（G29-D4 保持）。
- **close vs idle 协议 ABBA 排除**：close = Gate→State 嵌套（序内）；idle = Gate→State（序内）；producer = 顺序两段（无嵌套）。唯一嵌套方向 Gate⊃State ⇒ 等待图无环。
- **post-close spawn**（G29-D5）：新 worker 首轮 idle 协议 ② 见 closed_g ⇒ EXIT 空转即退（现状合同「Ok 不承诺已启动」平移）。

### 4.5 panic 死亡路径（本文补齐项；审计提案未展开）

**问题**：owner 是唯一 deadline 观测者（Z 头条）。owner 线程因框架步骤 panic 死亡（非 callback panic——已在 fire 层 catch，:770-773/:790-793；tick 驱动段另有 L2 计数 catch :1270-1275，三层表见 §4.5b）⇒ 若无处置，waiters 全体睡在无超时 park 上，开放期内 deadline 交叉无人观测——**比现状更差**（现状其余 worker 各自观测，个别 worker 死亡不影响点火）。审计 §2.2 只写了「owner 退出时选继任」，未区分优雅退出与 unwind 死亡。

**处置（P6 panic 入口）**：worker 循环步包 `catch_unwind`（与现有 tick 段 catch 分层：fire 内段计数 catch 原样；循环步 catch 只为交接，不计数、不改 G29-D6 口径）：

1. Err ⇒ 在 unwind 捕获点执行 P6①-④（Gate 内 owner 交接/置空 + waiter 自清）；
2. `resume_unwind` 原样重抛 ⇒ join 侧合同（重抛）、Drop 侧合同（不可观察）逐字保持；
3. 循环步 catch 的 panic 源与现状一致（框架自身 bug），「不静默带病续跑」语义保持——Z 的增量只是**死前交接**，不是带病续跑。

**防御性登记（不可达态的兜底论证）**：若 unwind 越过循环步 catch（构造上不可达；双保险 = gate guard 析构放锁 + close 广播对死 handle unpark 无害 U-Z1），残余影响 = 开放期观测者缺失直到 close——此态在 catch-第一步承重下不可达，登记仅为完备性。测试 Z8b（mutation：catch 段去掉交接 ⇒ owner panic 后 waiters 永睡 ⇒ 红）。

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

**变异判据（改坏→预期红推导）**：M-Z8b-b = 删除继任者首入口 P2④（任命→直接 arm park）⇒ τ 时刻已到期条目无任何观测步 ⇒ 继任者按过期堆顶计算锚：park_timeout 过期时长饱和为 0 ⇒ 醒后仍无 ready 检查 ⇒ 空转且永不 claim ⇒ T-Z8b 断言「早锚任务界内点火」超界红。与 M-Z8b-a（catch 段去交接 ⇒ 继任者永不醒）正交：**a 钉「醒来」，b 钉「醒后即观察」**，合取方满足 B-① 完整要求。两变异登记于 §7。

### 4.5b panic 路径顺序分析（r5.1 新增；维护者 B-② 承接）

**现行三层 panic 架构**（`std-ext/src/scheduler.rs @ aedab60` 行号实测；G29-D6 合同原文 = worker_loop 文档 :1240-1245 + lib 文档 :58-67）：

| 层 | 覆盖范围 | 现码锚 | 现行为 |
|---|---|---|---|
| L1 fire | callback 体 | :770-773（Once）/ :790-793（Every） | catch → panics++（:771/:792）→ retire DONE → fire 返回；worker 存活；零传播 |
| L2 tick 驱动段 | `sched.tick()` 整体 | :1270-1275 | catch → panics++（:1271）→ return（线程**正常结束**，join 见 Ok）；零传播；出堆未退役条目额度由句柄 cancel/Drop 或调度器消亡释放（lib :66-67） |
| L3 框架步 | reclaim/锚计算/时钟取样/condvar 等待（:1258-1263/:1320） | 无 catch | 沿线程 unwind → join Err → resume_unwind（:1202-1205）；Drop 不可观察；**不计** panic_count（:993-994 读侧） |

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

**handler 免 panic 论证**：handler 操作 = 中毒恢复锁获取 + waiters 末位 pop/swap_remove + 槽位改写 + unpark——全白名单原语，索引自洽性由 INV-SLOT 承担（其 Gate CS 内成立性不因 unwind 改变）⇒ handler panic 不可达；若框架深层 bug 仍致 panic ⇒ 展开中 panic = abort（进程级 fail-visible，非静默回归），与上节防御登记同性质。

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

## §5 及时性诚实声明

1. **Z1 场景对 Z 结构性消解**。Z1（early deadline under lost hint）攻击的是「锚变化通知经 hint 通道传播、通道可丢」的形态（X r4 的 wake_epoch hint + coordinator 中继）。Z 无 hint 通道：producer 的 Gate CS 内直接对 owner handle unpark，token 语义兜底全部交错窗（§4.1）——**不存在可被切断的中间传播链**。因此审计 Z1 的「切断锚变化通知」构造对 Z 不适用；本文将 Z1 重述为正向及时性测试（§6 T-Z1）：owner parked@60s，注入 D=now+100ms，断言点火延迟有界（OS 时钟）。X 侧该子项维持第四轮复核的 OPEN/数据相关上界披露，不受 Z 影响。

2. **劳动力可用性界（非协议界）**：owner-callback 期间到达的 due 注册（窗2 臂 B）与自然到期（残留 R-Z1）的执行延迟 ≤ owner 剩余 callback 时长。定性：这是**固定 W 池的劳动力可用性界**——callback 在用户代码里跑，任何不中断 callback 的协议（非中断语义 = G29-D2 既有合同）都不能在 callback 返回前从「该 worker 正在跑的这双手」里要回劳动力；它不是通知丢失（designated waker 已就位、义务已登记、返回即排水）。与「协议界」（如 X r4 `lateness ≤ d−D+ρ` 的数据相关通知损失）区分：协议界可由修协议消除；劳动力界只能由加劳动力（更多 worker）或中断语义消除，两者均出 Z 范围。**诚实边界**：R-Z1 窗在现状实现中不存在（全员观测者），见 §3.4——采纳 Z 即接受该交换，归 D-Z1 维护者裁决。

3. **对 X r4/Y 的口径公平性**：X r4 的 Some 分支丢 hint 窗与 Z 的臂 B 窗同为「数据相关延迟」，但机理不同（X = 通知链失效；Z = 观测者在忙）。Z 不据此宣称及时性优于 X——X 的 backstop（T+ρ）在 owner-busy 场景反而给出**固定上界**，Z 的臂 B 上界随 callback 时长走。两案及时性对比须由 r5 同台预注册裁决（§10 UNVERIFIED U-Z3），本文禁预写结论。

---

## §6 测试规格（Z1–Z12）

### 6.1 测试基建（cfg(test) 新增件；全部 SettleGate/GateClock 形态平移，生产构建零残留）

| 件 | 落点/形态 | 使用者 |
|---|---|---|
| `wake_gate_hook: SettleGate 变体` | 停靠点语义 = **持 Gate 停车**（P2⑥ 前 / P3④ 交接前）；形态同既有 register_gate/reclaim_gate（:295-362） | Z2/Z3/Z4/Z5/Z8/Z9 |
| `owner_arm_hook` | owner ⑦→⑧ 窗停靠（Gate 已释放、park 未进） | Z2（token 窗钉） |
| `callback_gate: mpsc` | callback 体内持住（X r4 §5.1 回调门同款） | Z1/Z4/Z11/Z12 |
| `transfer_dock` | P3④ 交接 CS 内停靠（持 Gate） | Z3/Z4 |
| `exit_dock` | P6② 继任选择前停靠 | Z6/Z8/Z8b |
| `waiters_len()` / `owner_id()` 探针 | Gate 内快照读（测试面） | Z3/Z5/Z7/Z10 |
| per-node `unpark_count` | 逐 worker 唤醒计数 | Z5/Z6/Z9 |
| spawn 注入缝 | 复用 #87 `SpawnFn`（:279） | 全部（受控线程编排） |

### 6.2 测试总表

| # | 名称 | 构造 | 停靠点 | 断言 | 判别力 |
|---|---|---|---|---|---|
| T-Z1 | 正向及时性（Z1 重述） | owner parked@60s；注 D=now+100ms；SystemClock | — | 任务在 [D, D+2s]（OS 时钟）点火；不晚于旧锚 | 锚变化直达 owner（M-Z2 变异红） |
| T-Z2 | owner park handshake | owner_arm_hook 停 owner 于 ⑦→⑧ 窗；注入 register+cancel 各一；放行 | Gate 释放后、park 前 | park 立即返回（owner_passes 增 + 界内醒）；无墓碑睡满 | M-Z1（删 Gate 复检）红 |
| T-Z3 | owner transfer 竞速 | transfer_dock 停交接 CS；并发 stop(新 owner) 与 register | P3④ 内 | 恰一 owner（探针）；被 stop 者不出现在 waiters/owner；无 waiter 遗失（全数 exit） | M-Z4（重复 owner）/M-Z6 红 |
| T-Z4 | owner callback + idle waiters（§2.3 承重） | waiters={B}；owner claim 后 callback_gate 持住；断言交接先于 callback | transfer_dock + callback_gate | callback 持住期间 timer_owner ≠ 旧 owner（已交接）；新 owner arm 期间锚事件被新 owner 吸收（注早 deadline ⇒ 新 owner 界内醒） | M-Z9（callback 前不交接）红：旧 owner 带 owner 角色跑 callback ⇒ 探针红 |
| T-Z5 | parallel handoff | N=4 ready（delay=0）+ M=3 waiters；owner 醒 | P3 链 | 执行者 ≤ min(N,M)=3；链在无 ready 后终止（owner 重锚 park；worker_passes 增量有界） | M-Z3（跳过交接/链不断）红：waiter 唤醒数 < min(N,M) 或链空转 |
| T-Z6 | stop owner | stop(owner)；owner parked；waiters={B,C} | exit_dock | owner 定向醒并退出；B 或 C 恰一成为新 owner；无关 worker unpark_count=0 | M-Z2（唤醒任意 waiter 替代 owner）红：owner 不醒/继任错乱 |
| T-Z7 | stop waiter | stop(队列中 waiter W)；W parked | — | W 界内醒并退出；waiters 槽表探针：len−1、被移动节点 wait_slot 正确、无重复槽 | M-Z5（漏修槽位）/M-Z6（不摘除）红：探针 INV-SLOT 违约 |
| T-Z8 | owner exit race | exit_dock 停 owner 退出 CS；并发 register（早锚）+ close 两轮 | P6② 内 | owner 不永久为空（继任或置空后首个 idle 接管）；parked worker 无一遗漏唤醒；无挂死（有界看门狗） | M-Z8（不选继任）红 |
| T-Z8b | owner panic 交接（§4.5） | owner 于循环步注入 panic（测试 hook）；waiters={B}；早锚任务在堆 | 循环步 catch | panic 重抛（join 面合同）；B 接管 owner 并界内点火早锚任务 | mutation：catch 段去交接 ⇒ B 永睡 ⇒ 红 |
| T-Z9 | close | owner parked + 3 waiters + 1 callback 在途（callback_gate 持住） | — | 全部 parked worker 界内醒并 exit；close 有界返回（不等 callback）；放行后 join 成功；句柄侧任务全 Cancelled（额度回收，#58） | M-Z7（close 不广播）红：parked worker 睡过 close |
| T-Z10 | churn | live W=2；累计 spawn/exit 1000 次（#87 spawner 桩控速） | — | 全程 waiters.len ≤ 2、owner ∈ {None, live}、节点驻留 ≤ 2（探针连续采样）；终态无残留 | 驻留违约（懒删除回归）红 |
| T-Z11 | **mid-flight（PM 缺口）** | 复刻 §3.2 t0–t6：A callback 持住（callback_gate）→ B 领 T2 持住 → **T3 DUE 注入** → A 返回进 idle | P2④（修法检查窗，持 Gate 停靠 A 于检查前，注入后放行） | T3 在 **A 的 idle 检查窗内被 A 领取并执行**（界内点火，OS 时钟）；A 未进入 waiters（探针）；不依赖 B 返回 | **M-Z10（idle 有 ready work 仍 park）红**：T3 滞留至 B callback 返回 ⇒ 界内断言超时 |
| T-Z12 | callback 返回后旧锚 | owner（waiters=∅）领 T1（长 callback 持住）；持住期间注 D=now+300ms（token 落 owner handle）；放行 callback | callback_gate | D 在 [D, D+2s] 点火（重采样生效）；不晚于旧锚 d_far=60s | **M-Z11（沿用旧锚入睡）红**：D 迟至 d_far ⇒ 断言红 |

**现码可行性注记（供 PM 抽验）**：Z11 的四要素在现码上均有直接承载——①长 callback 持住：callback 体 `mpsc::Receiver::recv`（X r4 回调门同款，现码 callback 是普通 `Box<dyn FnOnce()>` 可携带）；②owner/waiter 编排：`SpawnFn` 注入缝 + 真实 OS 线程（G29-D11 合规）；③due 注入：公开 `try_after(Duration::ZERO, …)`（:672 入口，D=now 即 top_ready）；④停靠：`SettleGate` 三件套（:295-362）形态直移 Gate 侧，OS 时钟 `wait_entered` 有界等待、禁 sleep——与 :1500 区现役测试纪律同款。Z12 同理（D 用 `Duration::from_millis(300)`，旧锚用 60s 任务垫底）。两测试断言均钉**时界**而非「最终醒」（T3 的教训：gen/token 兜底下最终必醒，无判别力——本批 Y 文档 §A.2 T3 同款守卫）。

---

## §7 mutation 清单（审计 9 条 + 本文 2 条 + r5.1 B 项加固 3 条；每条对应确定性红）

| # | 变异 | 红 于 | 备注 |
|---|---|---|---|
| M-Z1 | 删 owner park handshake 的 Gate 复检（②/④ 跳过） | T-Z2 | 丢醒主锚 |
| M-Z2 | owner 定向 unpark 改为唤醒任意 waiter（错目标） | T-Z1/T-Z6 | 锚事件打不到观测者 |
| M-Z3 | handoff 链跳过 owner 转移（链内新 claim 者不接 owner 角色） | T-Z5 | 链断裂/接力失效 |
| M-Z4 | 重复 owner（转移不清旧 / 双任命） | T-Z3/T-Z8 | 唯一性 |
| M-Z5 | swap_remove 遗漏 wait_slot 改写 | T-Z7 | INV-SLOT |
| M-Z6 | stop 不摘 waiter 槽 | T-Z3/T-Z7 | 残留/双醒目标 |
| M-Z7 | close 不广播（只置 State.closed） | T-Z9 | parked worker 睡过关闸 |
| M-Z8 | owner 退出不选继任者（直接置 None 不查 waiters / 不交接） | T-Z8 | 观测者真空 |
| M-Z9 | callback 前不交接 owner（waiters 非空仍直接跑） | T-Z4 | 审计 §2.3 承重规则 |
| M-Z10 | （本文）idle 协议有 ready work 仍 park（去掉 P2④ 检查） | T-Z11 | PM 修法本体 |
| M-Z11 | （本文）callback 返回后不重采样直接沿用旧锚入睡 | T-Z12 | P2⑨ 禁令 |
| M-Z8b-a | （r5.1）panic catch 段去交接（Err 直接重抛，P6①-④ 跳过） | T-Z8b | 继任者永不醒 ⇒ 观测者真空（§4.5b 反例推演） |
| M-Z8b-b | （r5.1）继任者首入口删 P2④（任命→直接 arm park） | T-Z8b | 醒而不观察 ⇒ 早锚任务滞留（§4.5a lemma） |
| M-Z8b-c | （r5.1）L2 tick 驱动段 catch 出口去交接（panics++ 后直接 return） | T-Z8b 第二注入点 | 计数退出形态正确但 owner 真空（§4.5b） |

结构性变异（无确定性运行时红，如实登记，判别面 = 结构闸）：锁序反转（State→Gate 嵌套）——grep 白名单 + PR 检查单为主、双线程反向序 + 有界看门狗为辅（Y §A.4 M-Y6 同口径）；Gate CS 内混入 Clock/heap/分配——白名单闸。禁宣称运行时完备。

---

## §8 复杂度与资源账（第三轮任务书 §四格式；设计目标，非实测）

| 路径 | 平均 | 摊销 | 最坏 | 构成（原子/锁/扫描/分配/唤醒次数） |
|---|---|---|---|---|
| Cancel 同步路径 | O(1) | O(1) | O(1) | TaskCell CAS + cancel_epoch++ （现状）+ Gate 锁 ×1 + generation++ + **≤1 次 unpark**；零扫描、零分配、不遍历 worker |
| Register / 锚变化传播 | O(1) | O(1) | O(1) | State 入堆（现状）+ Gate ×1 + generation++ + ≤1 次 unpark（唯一 owner）；不遍历 W |
| Worker waiters 入/出队 | O(1) | O(1) | O(1) | push+槽位写 / swap_remove+被移动节点槽位改写（同 CS）；无扫描 |
| Owner 转移 | O(1) | O(1) | O(1) | 取一个槽位节点 + 角色赋值 + 1 次 unpark |
| Work handoff | 每激活 worker O(1) | 每 task 摊销 O(1) | 每 episode O(min(\|ready\|, \|waiters\|)) | 总量随实际 ready work 与空闲 worker 数增长；**不对每次 Cancel/注册全员广播**（与 X/Y 的本质差异点） |
| 指定 worker stop | O(1) | O(1) | O(1) | 信标 store + 槽位 O(1) 摘除 + 1 次定向 unpark；零名册扫描 |
| close | O(W) | 生命周期摊销 O(1)/worker | O(W) | Gate 广播（owner + 全 waiters）+ State 清堆 + retire 循环（现状）；**生命周期账**，不入 Cancel 热路径口径 |
| 驻留 | O(W) | O(W) | O(W) | 1 WorkerNode + 1 Thread handle + ≤1 槽位 / live worker；exit/close 双路回收 ⇒ 无 immortal registry、无累计 spawn 永久保留 |

对照义务（任务书 §四「不得只给笼统 O(1)」）：handoff 行的 episode 上界与 close 行的 O(W) 为**显式非 O(1) 项**，均已单列；Cancel/Register/stop 的 O(1) 构成逐项列出可机械核对。Gate mutex ⇒ #52 zero-lock 文本修订义务（§13），本文不宣称保留 zero-lock（审计 §四 同口径）。

---

## §9 生产通知入口覆盖矩阵（第三轮 §六-3；站点行号 @aedab60 实测）

| 站点 | 现状通知 | Z 唤醒目标 | 语义核对 |
|---|---|---|---|
| register 成功 :718 | notify_all | **owner ×1**（无条件；非堆顶注册也醒=保守刷新，成本 ≤ 现状 W 级广播；勿做「是否新堆顶」过滤——墓碑顶交错下过滤有漏醒反例，留 r5 快路径评估） | 拒绝路径（Closed/Full）不通知 = 合法省略（平移） |
| cancel 赢家 :1127 | notify_all | **owner ×1**（无条件，含非堆顶取消——非堆顶过滤判不可加，Y §4.4 反例继承） | CAS 输家不通知 = 合法省略（平移） |
| reclaim >0 :976 | notify_all | **owner ×1**（保留 reclaimed>0 条件） | reclaimed==0 不通知 = 合法条件省略（平移） |
| close :910 | notify_all | **owner + 全 waiters**（Gate 广播） | 幂等重入早退不通知 = 合法省略（平移） |
| stop :1232 | notify_all | **目标 worker ×1**（定向） | 无关 worker 零虚假醒（现状登记的虚假醒成本消除，C-16） |
| 测试 teardown :1751/:1809/:2029 | 镜像 stop | 镜像 P4 | 同族平移 |
| tick / every 重臂 / set_capacity / 容量计数 | 非通知者 | 非通知者（不变） | tick 在 worker 自身线程；重臂只推后锚（:845 注释语义）；容量/拒绝无堆变更 |

完备性声明：Z 的唤醒目标集合覆盖全部 5 生产站点 + 3 测试站点；省略行逐条与现状合法省略一一对应，无新增省略。**通知义务集合与 Y §2.2 矩阵结论一致**（粒度改变寻址，不改变义务）。

---

## §10 §六 7 项验收自检（逐项诚实）

| # | 任务书要求 | 状态 | 证据落点 |
|---|---|---|---|
| 1 | 完整状态机与线性化点 | ✅ | §2.3 状态机 + L-Z1..Z7 登记表 |
| 2 | happens-before/内存序证明 | ✅ | §2.1 M-1..M-6 + §4.1 四落点（mutex-HB 版）+ §3.3 窗表 |
| 3 | 生产通知入口覆盖矩阵 | ✅ | §9（5+3 站点全覆盖，省略行逐条平移） |
| 4 | 确定性交错测试规格 | ✅ | §6（Z1–Z12，构造/停靠/断言/判别力全列 + 现码可行性注记） |
| 5 | mutation 矩阵 | ✅ | §7（11 条映射 + 结构性变异诚实登记） |
| 6 | loom/等价穷举策略 | ⚠️ 继承 | loom 不引入（ADR-0007 dev 面保守口径，X r4 §5.4/Y §A 同立场）：案例表穷举 + Gate 侧 SettleGate 停靠确定性交错 + CI 压力循环三件套；钩间指令级交错不可穷举的诚实边界不变 |
| 7 | 平台原语证据及未验证项 | ⚠️ 部分 | park/unpark 四条件判定承 method1 尽调 §4.5（三平台矩阵）；残余 = U-Z1..U-Z6（下表三列） |

### UNVERIFIED 升级表（验证方法 / 责任方 / 解锁条件）

| # | 未验证项 | 验证方法 | 责任方 | 解锁条件 |
|---|---|---|---|---|
| U-Z1 | unpark 对已退出/未发布句柄线程的 benignity | 平台探针（exit 后 unpark 循环 + std 文档引证；承 U-X2 面，Z 残余 = P6② 继任 unpark 与目标 exit 竞速窗、close 对死 handle 广播） | 实现波次 + 审计复核 | 探针归档 |
| U-Z2 | unpark 唤醒延迟分布（owner 锚臂 punctuality 的 ρ） | 前置探针 bench：三平台 × 三 deadline 档 oversleep 分布；与 U-X1 同池采集 | perf 波次 | ρ_p99 ≤ 锚档/10；不达标 ⇒ §3.4 备选 B 重估 |
| U-Z3 | 劳动力可用性界实测分布（owner callback 时长谱） | r5 预注册新增 Z 臂（过正确性门后冻结；同 workload/机器/纪律；≥12 pairs + MDE 5% + paired log-ratio 95% CI + INCONCLUSIVE 纪律） | perf 波次 + prereg 持有人 | prereg r5 解冻 |
| U-Z4 | Gate 争用形貌（W 大时 idle 协议进出频率 vs producer 频率） | CX 系臂扩展（Gate 等待分布）；零预写数字 | perf 波次 | prereg 解冻 |
| U-Z5 | loom 缺位下交错案例表置信度 | 维护者批 loom ⇒ 约化模型（W=2、单堆、六路径全交错）；不批 ⇒ 案例表为终态（如实留痕） | 维护者（D-Z-loom） | D-Z-loom 裁决 |
| U-Z6 | Z11/Z12 停靠钩在真实调度压力下的 flake 率 | CI 压力循环（复用现有 run 纪律）+ 界断言余量校准 | 实现波次 | CI 连续绿窗 |

**审计纪律保持**：以上各项在推荐排序中一律视为未通过项，不得因设计闭合而视为已验证。

---

## §11 与 X r4 / Y / R 对照（引用第四轮文档结论，不重写）

| 维度 | X r4（A+B+C） | Y（优化 Wake Gate） | R（raw C1–C7） | Z（本文） |
|---|---|---|---|---|
| 正确性骨架 | 协调者/shard 中继 + backstop | 单 Gate + generation + notify_all（C1–C7 基线） | 同 Y 未优化 | 单 Gate + generation + **定向 owner unpark + sticky token**（继承 Y 骨架） |
| Cancel 同步成本 | O(1) 提交 + Θ(W) 扇出（异步转移，非消除——第四轮记账纪律） | O(1) 提交 + 全员广播 | 同 | O(1) 提交 + **≤1 定向** |
| deadline 观测者 | 每 worker park_timeout（backstop T 级 idle wake 成本） | 全员锚臂（现状形态） | 全员 | **1**（owner）；waiter 纯等工作 |
| 及时性 | Some 分支 earlier-deadline 丢 hint = OPEN（第四轮复核 §一；`d−D+ρ` 数据相关界）；None 分支 T+ρ | 与现状同类（全员醒） | 同 | 无 hint 通道（Z1 结构性消解）；owner-busy 窗 = 劳动力界（§5，申报口径）；R-Z1 残留窗披露（§3.4） |
| 驻留 | O(W_peak + S·(K+1))（B4 闭合） | O(W) | O(W) | O(W)（exit/close 双路回收 + Z10） |
| close | B5 全序重写 + framework_join | 现状合同 | 现状 | Gate 广播 + State 侧逐字；不 join 逐字（§4.4） |
| 已知最大风险 | park_timeout 精度（U-X1 消费者 ×2）+ shard 启动粘滞语义 | Gate 争用 + W 级唤醒放大 | 同 | owner 唯一观测者单点（panic 交接 §4.5 + D-Z1 裁决）+ R-Z1 残留窗 |

关系判定（承审计提案 §六 + 第四轮复核）：Z 保留 Y 的单 Gate 正确性骨架，把「全局 notify_all」改「定向 owner wake + 按工作量 handoff」；与 X 的差异 = 无协调者/shard/中继面（故无 hint 丢失面），代价 = 观测者单点 + 臂 B/R-Z1 界。Y 保留为正确性/复杂度基线；X r4 保留为对照、不因文字闭合自动获准实现；Z 现状 = **DESIGN CANDIDATE（非 PASS）**，过 §6/§7 正确性门后方可入 r5 预注册。

---

## §12 风险、证伪、开放问题

| # | 风险 | 证伪条件 |
|---|---|---|
| R-Z1 | 长 callback 场景下自然到期任务延迟不可接受（R-Z1 残留窗） | 维护者 workload 数据表明 callback 时长 p99 × 到期频率超容忍 ⇒ 启用 §3.4 备选 B/C 或退 Y |
| R-Z2 | owner 单点使多 worker 容错劣于现状（owner panic 窗） | §4.5 交接被证明不可达性不足 / Z8b flake ⇒ 重估 owner_state 细化或备选 C |
| R-Z3 | 半年后最疼处：Gate 成为全角色变化串行点（idle 进出频率随 worker 数线性） | U-Z4 数据超预算 ⇒ Gate 分片评估（Y §1.2 结论直接复用：分片不减少通知义务集合） |
| R-Z4 | 定向 unpark 在 W 极大时的 owner 热点（producer 全打同一线程） | unpark 到 RUNNING 线程 = 纯 token 置位（内核免唤醒），成本应近原子写；实测反例 ⇒ 重审 |

| 前置决策项 | 内容 | 归属 |
|---|---|---|
| D-Z1 | R-Z1 残留窗是否可接受（§3.4 三备选不默认采纳） | 维护者 |
| D-Z2 | #52 zero-lock 口径修订（承 U-4 裁决链：scheduler-level zero-lock 已立；Gate mutex 归入方案 2 同一修订流程） | 维护者（§13 流程） |
| D-Z3 | Z 的 waiters/timer_owner 功能性 worker 表与 #87「不引入 worker 账本」决策的边界 | 维护者 |
| D-Z-loom | 同 U-Z5 | 维护者 |

开放问题：①producer 端「是否新堆顶」过滤的墓碑交错反例（§9 register 行）——若 r5 数据表明非堆顶注册占比高，重估带墓碑口径的安全谓词；②close 的 Gate 广播与 State 清堆两段间的 register 交错已在 §2.2 P5 论证闭合，若审计要求更强原子性可评估 Gate 内快照堆引用（代价：析构纪律复杂化，默认不做）。

---

## §13 合同修订义务声明（零 diff 正文；实现波次工作清单）

| # | 对象 | 义务 |
|---|---|---|
| 1 | #52 zero-lock 措辞 | cancel 路径新增 Gate mutex ⇒ 按 U-4 既有裁决（scheduler-level zero-lock）与方案 2 同流程出修订草案（Y §C.1 形态）；Z 不在本文写 diff |
| 2 | #52 锚语义句 | 「park 锚 = 最近有效 deadline」的观测者由全员改 owner 单点；驱动面 rustdoc 同步（§1 C-3） |
| 3 | 模块 rustdoc | worker 循环描述改角色分离形态；stop 虚假醒登记句（C-16）改定向唤醒；新增 §2.3 不变量与劳动力界的披露段 |
| 4 | #87 边界确认 | D-Z3（功能性 worker 表 vs 诊断编号账本） |
| 5 | prereg r5 | Z 过正确性门后新增候选臂重新冻结；不事后塞入 r4（审计提案 §六 尾句原样） |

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
| P5 close | G→S→[锁外 retire] | G③④ closed_g + 广播（owner + 全 waiters 摘除并 unpark）；S⑥ closed=true + take heap + epoch 对齐（:887-905 形态）；retire/析构锁外 | G 段白名单（广播 = 循环 unpark）；S 段无 Clock 无回调；两段**顺序无持锁重叠**（P5⑤ 先释放）——§2.1「两段嵌套」为先后序措辞，本表以 P5 伪代码为准 |
| P6 exit 正常入口 | G | 继任选择/置空 + 自清槽 + role=Exited | 白名单 |
| P6 exit panic-L2 | [L2 catch]→G→return | panics++ → 交接（同上行）→ 线程正常结束 | §4.5b |
| P6 exit panic-L3 | [loop-step catch]→G→resume_unwind | 交接（同上）→ payload 重抛 | §4.5b |
| tick 内核（worker 自身，Z 保留形态） | S→[锁外 fire] | 时钟样本锁外（:737）→ S：peek/pop/终态裁决（:738-745）→ fire 锁外回调 + 短 S 段终态/重臂（:793/:818） | S 段无 Clock（:737 在锁外）；回调段零锁 |
| worker park 停靠 | S（wait_timeout 持引用等待，:1320） | 双检（stop/closed/堆顶/墓碑）+ condvar 等待 | 等待期间锁已让出（condvar 语义）⇒ 非持锁阻塞 |
| WorkerHandle::join | [P5 两段]→thread.join（无锁）→resume_unwind :1204 | join 等待零锁持有 | — |
| WorkerHandle::drop / TaskHandle::drop | G（P4 形态）/ [CAS]→G（P1b 形态） | 同上两行 | — |

**锁序全序判定**：唯一嵌套方向 G⊃S（P2④/P3②）；生产路径顺序两段方向一致（producer S→G；close G→S）；全表无任何 S→G 持锁嵌套 ⇒ 等待图无环（§2.1/§4.4 结论在本表逐行复核下成立）。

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

## 判定汇总

- 机制规格（§2）：Gate 保护域 + 六路径协议步 + 状态机，锁序单一嵌套方向 Gate⊃State，白名单纪律承 Y §B 形态。
- §2.3 全时闭合（§3）：INV-COVER（designated-waker 三臂）+ INV-PUBLISH（PM 修法）合取；无修法反例逐步推演（§3.2）；六窗封闭（§3.3）；残留窗 R-Z1 诚实披露并给三备选与裁决项（§3.4）。
- 正确性（§4）：lost-wakeup 四落点穷尽（mutex-HB 版 §6.2 同规格）、owner 唯一性、INV-SLOT、close 不 join 逐字、panic 死亡交接补齐（审计提案缺口，本文新增）。
- 及时性（§5）：Z1 对 Z 结构性消解；劳动力可用性界如实声明（非协议界）；与现状/X 的诚实对比不隐匿。
- 验收（§10）：7 项自检 + 6 项 UNVERIFIED 三列升级。
- **Z = DESIGN CANDIDATE**。前置决策 D-Z1/D-Z2/D-Z3 未裁决前不进入实现波次；正确性门（§6/§7）通过前不进 r5 预注册。
