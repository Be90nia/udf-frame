# Z r5.3 修订 2/5：Backup arm 的 generation handshake 规范算法（裁决 D-Z5.2-2 / 第三轮 §2 兑付）

**票**：#337 · 候选 Z r5.3 修订 · 纯设计文档 · 零产品码
**裁决锚**：comment 7941539725 D-Z5.2-2 + comment 7942364423 §2，逐步伪代码按裁决五步逐字落形。
**修订落点**：r5.2 §R5.2.0.2（臂取样规则）与 §R5.2.0.3 P2b⑥「重臂」段由本稿 §2.1 取代——r5.2 的「Gate⊃S 嵌套段读堆」臂取样废除，改为**全程无嵌套**的五步握手；owner 侧臂不变（r5.1 §4.1 四落点原样，见 §2.7）。

---

## §2.1 规范算法：H1–H5（裁决五步逐步伪代码）

记号：`lock_gate()/unlock_gate()` = Wake Gate mutex；`lock_state()/unlock_state()` = 任务堆 State mutex；`w.stop` = 该 worker 信标（原子量，Gate 内读属白名单原语）；`generation` = Gate 内普通 u64。每步右侧标注 **[持锁集 → 释放序 | 内存序]**。

```text
H0（循环顶分派入backup路径：backup == Some(w.id)）
│
H1 身份确认与代读 [Gate 单锁 → H1 尾即释放 | mutex acquire/release 全序；无原子量]
│   lock_gate()
│   复核：¬closed_g ∧ ¬w.stop ∧ backup == Some(w.id)
│   g0 ← generation                       // ── 裁决步骤 1
│   任一复核失败 → unlock_gate() → 回循环顶分派（closed→EXIT / stop→EXIT / 非 backup→第三支自降 plain）
│   unlock_gate()
│
H2 锚采样 [State 单锁 → H2 尾即释放 | mutex 全序；堆内 task.state 读 = SeqCst load（:858-861 形态）]
│   lock_state()
│   d_b ← next_pending_deadline()         // 跳墓碑（:854 形态）——裁决步骤 2 的「最近有效 deadline + 取消可见性」
│   unlock_state()                        // 禁持 State 等 Gate（裁决禁令）
│   // d_b == None ⇒ 空堆臂变体：跳 H4 定时计算，H5 用 park()（无限；修订稿 1/5 R2）
│
H3 复核与提交 [Gate 单锁 → 复核失败先释放 | mutex 全序]
│   lock_gate()
│   复核：¬closed_g ∧ ¬w.stop ∧ backup == Some(w.id) ∧ generation == g0   // ── 裁决步骤 3
│   任一失败 → unlock_gate() → **弃 d_b（不得携带复用）** → 回 H1        // 裁决步骤 4 前半
│   全部成立 ⇒ **arm 提交**（线性化点 = 本 Gate CS 出口；定义见 §2.3）    // 裁决步骤 4 后半
│   unlock_gate()
│
H4 臂值计算 [零锁 | Clock 采样为无同步普通读（C-12：Clock 禁入调度器锁）]
│   now_s ← Clock.sample()
│   timeout ← d_b.saturating_sub(now_s)   // 饱和 0 = 已过期 ⇒ H5 的 park_timeout(0) 立即返回
│
H5 park [零锁；sticky token 唯一消费点]
│   park_timeout(timeout)                 // 空堆变体：park()（无限）
│   // ── 裁决步骤 5：H3 释放 Gate 到此处之间 sticky unpark 保持可消费；
│   //    中间路径白名单 = {Clock 采样, saturating_sub 纯算术}——零 token 消费（论证 §2.5）
│
醒后 → 回循环顶分派 → P2b④（State（Gate⊃S 嵌套，既有白名单方向）：ready ⇒ 清账 + E3 + claim；否则 ⇒ 回 H1 重臂）
```

**初选快径**：E1 当选发生在 P2′⑥″ 的 Gate CS 内（入表 + `backup=Some` 同 CS）。当选线程已在 Gate 内 ⇒ 选举 CS 直接兼作 H1（身份确认与 g0 读取同 CS 兑付），随后释放 Gate 进 H2——避免一次冗余 Gate 获取。**五步语义不变**：快径只是 H1 与 E1 同 CS 的合并形式，H2–H5 逐字相同。

**锁序声明**：H1–H5 全程**顺序两段获取**（Gate→释放→State→释放→Gate→释放），零嵌套——比 r5.2 的 Gate⊃S 嵌套读堆更强（裁决「严禁持有 State 锁等待 Gate」的构造性满足）。唯一保留的 Gate⊃S 嵌套 = 醒后 P2b④ 的 claim/E3 段（既有白名单方向 Gate→State，r5.1 附录 C 原样；本稿不新增嵌套形态）。

## §2.2 线性化说明

| 线性化点 | 时刻 | 语义 |
|---|---|---|
| LP-H1 | H1 CS 内读 `generation=g0` | 身份与代快照；此后任何身份变更/失效事件在 Gate 全序上要么先于此点（H1 已见新值），要么后于此点（见下两行） |
| LP-H2 | H2 CS 的 State 读集 | `d_b` = 该 mutex 持有窗内堆的最近有效 deadline（含取消可见性：tombstone 判定 SeqCst load） |
| **LP-COMMIT** | **H3 CS 出口** | **arm 提交点**：backup 以「generation==g0 ∧ 身份在 ∧ 未关闸」的一致视图武装。此后任何使 `d_b` 失效的 producer 事件必线性化于更晚的 Gate CS 且伴随同 CS unpark(backup)（§2.3 引理 A） |
| LP-PARK | H5 进入 park | 臂生效；token 已置 ⇒ 立即返回（sticky 封闭 r→p 窗，r5.1 M-5 同构） |

**单调性论证**：`generation` 严格递增、只在四站点（register / 重臂 / cancel 赢家 / reclaim>0——站点 4 为修订稿 1/5 新增）的 Gate CS 内写。备份在 H3 持 Gate 读得 `generation==g0` ⇒ 一切**先于** H3 CS 线性化的站点失效**都未发生**（gen 仍 g0 ⇒ 无站点穿越）；一切后于 H3 的站点失效必在更晚 Gate CS 内 bump gen 并 unpark(backup)（若 backup 身份仍在——身份变更者自担同 CS 承接，修订稿 4/5）。二支穷尽 ⇒ 不存在「失效已发生而臂既不新鲜也未被打断」的状态。

## §2.3 「arm 已提交」的唯一定义（裁决二选一：选 (b)，零新增字段）

**定义**：`COMMITTED(w, g0)` ≡ w 曾在持有 Gate 的 H3 CS 内验证 `backup==Some(w.id) ∧ generation==g0 ∧ ¬closed_g ∧ ¬w.stop` 并已离开该 CS，且此后未经历 token 消费。

**选择论证（Gate 状态唯一判定，方案 (b)）**：COMMITTED 的**当前有效性**由「Gate 瞬时读 + token 语义」唯一判定，无需第三字段——失效原因穷尽二类：

1. **身份/关闸类**（Gate 字段变更）：写点穷尽 = {E3, D1, D2, D3, P4′③ stop 摘除}（引理 D-串行：全在 Gate CS）。每个变更 CS 内完成承接（重选 / 移交 / 消灭）⇒ Gate 瞬时读（`backup` 字段 / `closed_g` / `w.stop`）即可判定失效。
2. **producer 失效类**：写点穷尽 = 四站点的 `generation++`。每写伴随**同 CS** unpark(backup)（backup 身份仍在时）⇒ 失效必以 sticky token 送达；backup 消费 token 即醒，醒后脱离「armed 有效」态进入 B′ 有界转换（重采样必达）。

二类并集 = 全部失效事件（写点穷尽 + 四站点枚举）⇒ 「armed 且有效 ⇔ 身份谓词（Gate 瞬时）∧ 未消费 token」为完备判定。**方案 (a)（Gate 内独立 armed 标志绑定 backup 身份+g0）被拒**：producer 通知从不读该标志（通知资格 = `backup.is_some()`，§2.4），该字段是零消费者的簿记面，却给 E3/D1/D2/D3/P4′③ 各增一行清账义务并扩 INV 面——纯成本无收益，记入 DAR 被否决备选。

## §2.4 通知资格：H1–H5 各阶段 producer 为何仍能正确通知（裁决 §2 尾句兑付）

producer 规则（四站点同构）：Gate CS 内只读**瞬时事实** `timer_owner.is_some()` / `backup.is_some()`，从不读 handshake 相位。相位无关性逐阶段：

| backup 相位 | producer 站点 CS 相对序 | 结局 | 闭合机制 |
|---|---|---|---|
| H1 前后（已读/将读 g0） | producer 先 | H1/H3 读得新 gen ⇒ 复核败 | 弃臂重采（OK-R） |
| | producer 后 | 提交照常；producer 同 CS unpark ⇒ token | token 强制重采（OK-T） |
| H2（State 读，Gate 外） | producer 先 | H3 复核 gen≠g0 ⇒ 弃臂 | OK-R |
| | producer 后 | H3 过 ⇒ 提交；随后 token 必达 | OK-T |
| H3（Gate 内复核） | producer CS 先于 H3 | 复核读得新 gen ⇒ 弃臂 | OK-R |
| | H3 先于 producer CS | 提交成立；producer CS 内 `backup.is_some()` 为真 ⇒ unpark 必达（中间若有身份变更 CS，承接已同 CS 完成，见修订稿 4/5 场景 2） | OK-T ∨ OK-C |
| H4/H5（提交后，零锁→park） | 任意 | token 先于/伴随 park ⇒ 立即返回重采 | OK-T |

每阶段结局 ∈ {OK-R 弃臂重采, OK-T token 重采, OK-C 同 CS 承接}，并集闭合 ⇒ producer 在步骤 1–5 任一阶段通知皆正确，无需知道相位。

## §2.5 步骤 5 论证：Gate 释放→park 之间无 token 消费中间路径

H3 `unlock_gate()` 到 H5 `park` 之间执行集 = **{Clock.sample(), saturating_sub}**（§2.1 白名单）。逐项：
- Clock 采样：无同步原语、无锁、无 park（C-12 纪律：Clock 禁入调度器锁；采样实现为普通读）。
- saturating_sub：纯算术，`Instant`/`Duration` 栈上值，零分配、零用户代码（无 callback/Drop/IO）。
- 故窗口内**不存在任何阻塞原语**（无 park / 无 condvar / 无 channel recv / 无锁获取）⇒ token 不可能被提前消费；park(_timeout) 是唯一消费者，sticky 语义下先置后睡必立即返回（r5.1 §4.1 同构论证直接继承）。
- stop/close 落入该窗：站点/targeted unpark 置 token ⇒ H5 立即返回 ⇒ 循环顶 stop/closed 最优先分派 ⇒ EXIT，不丢。
- **机械核查闸**：该窗口形态入 Gate 白名单 grep 闸（H3 unlock 与 park 之间禁出现 `park(` / `recv` / `lock(` / 分配调用符号——测试面静态断言，修订稿 5/5 M-ZC-c 的停靠构造为其动态判别）。

## §2.6 Gate 白名单与内存序总表（M-R53 系）

白名单核对：H1/H3 只做布尔/id/u64 读比（原语族内）；H2 的堆读在 State 锁下（非 Gate）；H4 零锁零分配；**Gate CS 内零 Clock、零堆访问、零分配、零析构、零 callback、零 IO**——比 r5.2 更强（r5.2 允许 Gate⊃S 嵌套读堆，本稿臂路径完全去嵌套；P2b④ claim/E3 段的既有嵌套不变、不在本稿修改面）。

| 编号 | 访问点 | 序 | 理由 |
|---|---|---|---|
| M-R53-1 | `generation` 读/写 | Gate mutex 内普通 u64 | 全序由 mutex（M-2 同构）；写点 = 四站点 Gate CS（穷尽） |
| M-R53-2 | H2 `task.state` SeqCst load | SeqCst（现码 :858-861 形态原样） | 取消可见性：CAS（SeqCst，锁外）先于 H2 获取 State mutex ⇒ H2 必见 |
| M-R53-3 | `w.stop` / `closed_g` / `backup` 读 | Gate CS 内 | 白名单原语 + mutex 全序（M-R52-1/2 延续） |
| M-R53-4 | `now_s` 采样 | Gate/State **双锁外** | C-12；采样时点在 LP-COMMIT 之后 ⇒ 臂值不早于提交视图 |
| M-R53-5 | 站点 `generation++` 与双 unpark | 同一 Gate CS，gen 先、unpark 后 | 裁决全序要求（修订稿 4/5 §4.1）；拆序即 M-ZC-d 变异面 |

## §2.7 owner 侧对称性与修订落点索引

- **owner 臂不改**：owner 每轮 Gate CS 内完成 ④ State 重检 + ⑥′ 臂定稿（同一 CS）→ unlock → 锁外取样 → park——窗口语义与 r5.1 §4.1 四落点一致，站点双醒覆盖其 r→p 窗；本稿零修订（禁扩写）。
- **r5.2 → r5.3 落点索引**：§R5.2.0.2 臂规则→本稿 §2.1（+修订稿 1/5 R1-R4）；§R5.2.0.3 P2b⑥ 重臂段→H1–H5；M-R52-4 → M-R53-4；§R5.2.3.1 基建增 `handshake_dock`（H1/H2/H3 CS 出口停靠钩，修订稿 5/5）。其余章节编号原样保留。

## §2.8 与裁决原文逐步对照

| 裁决步骤句 | 本稿落点 |
|---|---|
| 「1. Gate 内确认 backup 身份及未 stop/close，读取 g0，释放 Gate」 | H1 |
| 「2. State 内读取最近有效 deadline（跳过 tombstone）及必要的取消可见性信息，释放 State」 | H2（取消可见性 = SeqCst tombstone 判定） |
| 「3. 重新获取 Gate，复核 backup 身份、未 stop/close、generation==g0」 | H3 前半 |
| 「4. 任一不成立→丢弃 deadline 回步骤 1；全部成立→在 Gate 内完成 arm 提交，再释放 Gate」 | H3 后半（弃臂不携带复用；LP-COMMIT = CS 出口） |
| 「5. Gate 释放到 park 之间 sticky unpark 保持可消费 token；不得存在消费 token 的中间路径」 | H4/H5 + §2.5 白名单论证 |
| 「『arm 已提交』定义清楚；无需新增字段须说明 Gate 状态如何唯一判定 + producer 各阶段为何仍能正确通知」 | §2.3 方案 (b) + 引理 A；§2.4 相位表 |
| 「严禁持 State 等 Gate；严禁 Clock 采样/堆操作入 Gate 临界区」 | §2.1 锁序声明 + §2.6 白名单核对 |
