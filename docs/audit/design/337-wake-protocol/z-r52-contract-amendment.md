# #52/#109 + rustdoc + DAR 修订草案（Z r5.2；每处标注「待维护者确认」）

**票**：#337 · audit-latest 交付清单第 3 项 · **草案，冻结正文不动**
**边界**：本文只产替换条款草案；不提交 issue 编辑、不改仓库内 rustdoc/DAR 正文。逐句草案按「现有合同语义（据 r5.1 §1 C 系对表）→ 修订后条款」给出；**原文以 issue 当前正文为准，采纳时逐句比对替换**。全部标注「待维护者确认」；确认前不具合同效力。

---

## §1 #52 修订草案（zero-lock → O(1) cancel + bounded synchronization）

**修订 1-1【核心口径】**（待维护者确认）
- 现有语义（C-1/C-4 对表）：cancel 路径 zero-lock（不取任何调度锁）；park 锚由每个 worker 各自观测。
- 修订后条款草案：
  > Cancel 提交合同 = **O(1) 提交 + bounded synchronization**。同步段构成：TaskCell CAS（锁外，#109 语义原样）→ Gate mutex 临界区（generation 递增 + ≤2 次定向 unpark：Timer Owner 优先、已武装 Backup Observer 次之）。**无堆扫描/重建、无 worker 遍历、无分配、锁内无 callback 与用户析构。** 本合同不再声称 lock-free / zero-lock；Wake Gate mutex 的引入为 D-Z2 窄修订批准范围。
- 归属说明：本次修订非性能豁免——Y↔Z r5.2 预注册配对若显示 Cancel 吞吐/尾延迟越非劣界限，Z 不得以正确性理由合并，必须优化或回退（D-Z2 原文）。

**修订 1-2【锚语义与观察者集合】**（待维护者确认）
- 现有语义（C-3）：park 锚 = 最近有效 deadline（跳墓碑）；每个 worker 各自计算同一锚并 park_timeout。
- 修订后条款草案：
  > park 锚的**观察者集合** = {Timer Owner（主观察者，恒武装）, Backup Observer（仅 owner 忙/转换且存在空闲 waiter 时武装，恰一名）}。其余空闲 waiter 纯阻塞 park，其覆盖义务由 Backup 承担。任意 `PENDING` 条目到期后的**观察/领取上界** = B_duo = ρ_b + C_gate + C_state + C_tomb + C_claim（重选路径另加 ρ_wake + C_gate）——可测量协议界，见 overshoot 合同条目。仅当全部非 owner worker 均在执行 callback 时，上界退化为劳动力可用性界（≤ 剩余 callback 时长，显式披露口径，非协议缺口）。
- 「驱动不为墓碑多醒一拍」语义：由 owner/backup 的锚相逻辑（跳墓碑，`next_pending_deadline` :854 形态）单点继承，语义不变。

**修订 1-3【overshoot 合同条目（新增）】**（待维护者确认）
- 草案：
  > deadline overshoot 合同：①owner 武装路径 overshoot ≤ ρ + 交接链界（B_obs，r5.1 §4.5a）；②backup 路径 ≤ B_duo；③backup 身份交接（退出/stop/领取/接管）≤ B_duo + ρ_wake；④堆空哨兵节拍 = BACKUP_ARM_CAP（常量；默认值 ⧗FP-R52-1，经 idle-CPU 采集冻结）；⑤CAP 非锚缺陷兜底，锚新鲜度由 producer 双醒保证（变异钉 T-ZB5）。以上均为 scheduler 内部策略常量/公式，可测量、可解释；不存在「最终会醒」表述。

**修订 1-4【stop 虚假醒登记句更新】**（待维护者确认；r5.1 §13-3 细化）
- 草案：无关 worker 因 stop 虚假醒的登记成本消除（定向唤醒，C-16 收窄）；**新增披露**：Backup Observer 懒降级每 episode 至多 1 次冗余醒（有界、零领取），owner/backup 双醒使 producer 事件唤醒数上界 2。

## §2 #109 修订草案（取消契约）

**修订 2-1【锁面表述】**（待维护者确认）
- 现有语义（C-4）：CAS 锁外、cancel_epoch++、全程不取 state 锁；reclaim_gate 停靠测试钉死禁取消侧持 state 锁；O(1)、不扫堆。
- 修订后条款草案：
  > 取消侧新增**取 Gate（Wake Gate，非 State 锁）**：临界区动作 = cancel 站点通知路由（generation++ + ≤2 定向 unpark）。#109「锁外取消」语义保持为「不取 State 锁」：CAS、epoch 递增、退役额度（#58 恰好一次）全部仍在 Gate/State 之外锁外完成。reclaim_gate 停靠测试面保持；**新增 Gate 侧停靠测试义务**（禁取消侧在 Gate 内做堆访问/Clock/分配——同形停靠断言，测试规格见设计文档 §R5.2.3 基建）。
- O(1) 构成更新：CAS + epoch++ + Gate ×1 + ≤2 unpark。逐项非 O(1) 项披露义务同 r5.1 §8 口径（close O(W) 生命周期账单列，不入 Cancel 热路径）。

## §3 模块 rustdoc 义务清单（scheduler.rs 模块/worker_loop 文档面；实现波次执行）

| # | 落点 | 义务（草案要点，待维护者确认） |
|---|---|---|
| 3-1 | 模块头（:58-67 邻域） | 新增「角色分离与双观察者」段：Owner/Backup/Waiter 三角色、INV-DUAL 口径、B_duo overshoot 公式、CAP 常量与职责边界（非锚缺陷兜底） |
| 3-2 | worker_loop 文档（:1240-1245） | 循环描述改三臂 park（owner/backup/plain）+ 循环顶分派序（stop/closed → owner → backup → 在表重决 → pending_role） |
| 3-3 | WorkerHandle::drop 文档（:1232 邻域） | 定向唤醒语义 + backup 移除即席重选（E3）披露 |
| 3-4 | close 文档（:887） | Gate 广播含 backup 清账；不 join/不等在途回调逐字保持 |
| 3-5 | 锚语义句（#52 锚条目 rustdoc 映射） | 观察者集合句（修订 1-2 同文） |
| 3-6 | 懒降级披露 | 每 episode ≤1 冗余醒（修订 1-4 同文） |

## §4 #87 边界确认（D-Z3；补录 r5.1 §13-4 的裁决后形态）

- 草案（待维护者确认）：`waiters` 表 + `timer_owner` + `backup`（Gate 内 Option&lt;WorkerId&gt;）为**唤醒路由用功能性槽位**，非诊断编号账本：一 live worker 至多一槽、退出/stop/close 及时摘除（幽灵账由 T-ZB3/M-ZB-d 钉）、不累计 spawn 总数、无 reservation/phantom 计数、spawn 失败零残留语义不变（:279 注入缝原样）。驻留 O(W) 由 churn 测试（T-Z10 + backup 探针断言）证明不随累计 spawn/exit 增长。`owner_armed: bool` 为 Gate 内单字节标志，不入节点、不外泄。

## §5 DAR 草案（ADR 条目；重量级=跨模块合同修订，MADR-lite；状态 Proposed，不改既有 ADR 状态）

- **决策**：Wake 协议采用 Owner + 单 Backup Observer（Z r5.2）；#52 zero-lock 口径修订为「O(1) cancel + bounded synchronization」（Gate mutex 窄批准）。
- **决策驱动**：①callback 执行时间不得成为 deadline 观察上界（D-Z1）；②避免全员周期唤醒（W 级 wake amplification）；③Cancel O(1) 热路径与 Gate 白名单纪律保持；④不引入 loom（ADR-0007）。
- **被否决备选**：①全 waiter 有界重检（r5.1 备选 B 全员形态）：闭合 R-Z1 但 deadline 交叉唤醒回 W 级，违背 Z 头条主张——降级为证伪后退化条款（设计文档 §R5.2.3.4），非默认。②owner 忙自晋升（r5.1 备选 C）：闭合同窗但需 owner_state 细化 + 旧 owner 返回去重，协议面最大；B_duo 已闭合主窗，不采纳。③`min(deadline, now+CAP)` 周期哨兵：远 deadline 引入周期醒而无合同收益（锚新鲜度由双醒 + mutation T-ZB5 承担）。
- **后果（正）**：R-Z1 残留窗条件性闭合（B_duo 可测量）；waiter 纯 park 的覆盖义务有承担者；观察者单点故障（panic/stop）有原子承接（E3/D2）。
- **后果（负）/缓解**：producer 事件唤醒数 1→≤2（prereg M-R52-2 测量）；backup 空堆哨兵 1/CAP 节拍（M-R52-1 测量，CAP 冻结 FP-R52-1）；懒降级冗余醒 ≤1/episode（rustdoc 披露）；Gate 字段 +2（8B+1B，驻留不变）。
- **非劣门槛**：Y↔Z r5.2 配对（prereg 增补）Cancel/Register 尾延迟、wake amplification、overshoot 越界 ⇒ 优化或回退，禁以正确性理由合并（D-Z2）。
- **何时重审**：r5 采集显示 B_duo 兑现失败（ρ_b 超界）或 idle CPU 超预算 ⇒ CAP 重估/备选③重提/退化条款启动。

## §6 与 r5.1 §13 的关系

本文为 r5.1 §13 义务清单的实现草案（§13-1↔本文 §1；§13-2↔修订 1-2；§13-3↔修订 1-4+§3；§13-4↔§4；§13-5↔prereg 增补文件）。**确认流程**：维护者审阅本草案 → 批准后按原句逐字落 issue/rustdoc/DAR；确认前冻结正文零改动。
