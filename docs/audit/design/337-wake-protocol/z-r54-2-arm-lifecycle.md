# Z r5.4 修订 2/4：backup arm 三相生命周期与 Gate 侧身份定向论证（裁决 7943474573 §2 兑付）

**票**：#337 · 候选 Z r5.4 修订 · 纯设计文档 · 零产品码 / 零生产字段
**裁决锚**：comment 7943474573 §2（「COMMITTED 的生命周期遗漏自然 timeout 返回」）+ PM 承诺 7943505479 §2，逐字执行。
**修订落点**：r5.3 修订稿 2/5 §2.3「COMMITTED 唯一定义」的「且此后未经历 token 消费」后缀废除；其位置由本稿 §2.1 三相定义取代。r5.3 §2.1 H1–H5 算法骨架保留，生命周期语义按本稿 §2.2 内嵌（裁决 B 项：补入算法，非只补术语）。
**现码锚**：std-ext/src/scheduler.rs @ 05ab7e5（零变更声明见修订稿 1/4 头部）。

---

## §2.1 三相定义（backup 线程本地态；零生产字段，裁决明示不要求）

r5.4 修订：r5.3 §2.3 的单态 `COMMITTED` 分解为**事件 + 两相位**；载体 = backup 线程本地相位变量（栈上），Gate/State 零新增字段。

| 相 | 定义 | 物理段 |
|---|---|---|
| **arm committed**（事件性标记） | LP-COMMIT 兑付：w 曾在持 Gate 的 H3 CS 内验证 `backup==Some(w.id) ∧ generation==g0 ∧ ¬closed_g ∧ ¬w.stop` 并已离开该 CS。只标记「本轮已提交过」，**不承载「仍有效/仍在睡」语义** | H3 CS 出口时刻置位 |
| **arm pending**（相位） | committed ∧ 本轮 park 尚未返回——「返回」穷尽二因：token 消费 ∨ park_timeout 自然到期。覆盖 H4（臂值计算）与 H5（park 睡中）全程；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 | H3 出口 → H5 返回点 |
| **arm discharged**（相位） | **本轮 park 已返回即 discharged——无论返回原因是 token 消费还是 park_timeout 自然到期（timeout 返回即 discharged，零 token 消费也算）**；本轮观察义务已兑付 ⇒ 线程必须进入重检路径（循环顶分派 → P2b④ 或 H1 重臂），旧臂不得再被当作当前等待臂：禁按旧 d_b 续睡、禁携带旧锚复用（r5.1「禁止携带旧锚直接入睡」禁令平移到 backup） | H5 返回点 → 循环顶分派消化 |

> **接管补（pending 相位边界与 H4 归属的口径统一——只补注，原表行保留）**：本表 `pending` 行写「覆盖 H4 与 H5／物理段 H3 出口 → H5 返回点」，而 §2.1 生命周期图、§2.2 `[+]` 内嵌注记（H3 出口 `phase←committed`、H4 注「phase 仍 committed」、H5 进入点 `phase←pending`）与 §2.3 表（`committed / B3` 对 `pending / B4`）把 **H4 归入 `committed` 相位段**。两者并存会使栈上 `phase` 变量在 H4 段的取值产生歧义。**统一口径（后文与 3/4、4/4 一律以此为准）**：栈上相位变量 `phase` 取值域 = {`none`, `committed`, `pending`, `discharged`}，其中 **`phase=committed` 段 = H3 CS 出口 → H5 进入点（含 H4 零锁臂值计算，对应矩阵 B3「已提交未睡」）**；**`phase=pending` 段 = H5 进入点 → H5 返回点（park 睡中全程，对应矩阵 B4 `armed`）**；`phase=discharged` 段 = H5 返回点 → 循环顶分派消化（P2b④／H1 重臂／自降）。`arm committed` 作为「本轮已提交过」的事件性事实在 H3 出口成立并保持整轮为真，它不与 `phase` 变量的 committed 段冲突——上表 `pending` 定义式中的 `committed` 按「事件事实已发生」读，物理段一栏按上段统一后的 committed/pending 分界（H5 进入点）读。H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回的结论不受影响（白名单论证不变）。该歧义零协议后果：producer 从不读 `phase`（§2.3），discharged 迁移点（H5 返回点醒后第一语句）在两种读法下完全相同。

生命周期图（单线程顺序推进；中断路径单列）：

```text
none ──H3 全复核过──► committed ──进入 H5 park──► pending ──token 或 timeout 返回──► discharged
  ▲                                                                    │
  └────────────── 循环顶分派消化（P2b④ 领取 / H1 重臂 / 自降 plain）◄────┘
中断：H3 复核败 ⇒ 回 H1（本轮无 committed，无相）；身份变更（E3/D2/stop 摘除）/closed ⇒ discharged
      + EXIT 或弃臂（按 r5.3 §4.5 场景 4/5 承接，r5.4 §3.3 交错 5 逐格）
```

**判定式替换（裁决点名废除项）**：

- 废除（r5.3 §2.3）：「COMMITTED 的当前有效性可由 Gate 瞬时读 + token 语义唯一判定」。
- 替代（r5.4 修订）：**pending ⇔ committed ∧ ¬returned**，其中 returned ≡ token 消费 ∨ timeout 返回——两者都是 backup 线程本地可观测事件，判定不需要任何 Gate 读。**Gate 瞬时身份谓词只承担通知资格判定（名册位存在性），不承担当前臂有效性判定**；有效性由 backup 自身重检协议兑付（H2 新鲜堆视图 ∨ H3 gen 复核 ∨ token 强制重采）。两职责分账——r5.3 把「通知义务」与「有效性判定」混在一条判定式里，是三相混一态的根源（「已提交过」「仍在等待」「已由 timeout 兑付」三义共用一态）。
- r5.3 §2.3 方案 (b) 的「零新增字段」结论保留（本稿同样零字段）；其论证中失效二分类（身份/关闸类、producer 失效类）保留，但归属改为：二类事件**都不判定有效性**，只触发通知或承接；判定一律在 backup 重检路径完成。

## §2.2 生命周期语义内嵌 H1–H5（裁决 B 项：补入算法及矩阵，非只补术语）

r5.4 修订：在 r5.3 修订稿 2/5 §2.1 五步骨架上增补相位迁移注记（骨架语句零改动；`[+]` 行为本稿新增）：

```text
H3 复核与提交
│   全部成立 ⇒ arm 提交（LP-COMMIT = 本 Gate CS 出口）   // r5.3 原样
[+] │   CS 出口：phase ← committed
│
H4 臂值计算（零锁）                                        // r5.3 原样；phase 仍 committed
H5 park（零锁；sticky token 唯一消费点）
[+] │   park 进入点：phase ← pending
    park_timeout(timeout)                 // 空堆变体：park()（无限；r5.3 R2）
[+] │   park 返回点（醒后第一语句，先于循环顶分派）：phase ← discharged —— 不分返回原因
[+] │     · token 消费 / timeout 自然到期 / spurious 返回一律 discharged；
[+] │       spurious = 多付一次重检，安全向；token∧timeout 竞态归因不重要——
[+] │       返回即 discharged，未消费 token 经 sticky 存续兜底（其后任何 park 立即返回）
│
醒后 → 回循环顶分派 → P2b④（ready ⇒ 清账 + E3 + claim；否则 ⇒ 回 H1 重臂）   // r5.3 原样
[+] H0 分派前置（单线程顺序性推论）：仅 phase ∈ {none, discharged} 可达 H1；
[+]   phase == pending ⇒ 线程必处于 H3–H5 段，结构上不在循环顶 ⇒ H1 不可达
[+] 分派禁令：phase == discharged ⇒ 必经 P2b④ 或 H1 重臂后再睡；禁按旧 d_b 续睡/复用
[+]   （变异判别面 = M-ZC-g，r5.4 修订稿 3/4 §3.4）
```

初选快径（E1 当选兼作 H1）不变：当选 CS 出口 phase ← none（本轮尚无提交），随后走 H2–H5 与上同。

## §2.3 Gate 侧论证：producer 为何只需按 backup 身份定向 unpark、不依赖 arm phase（裁决点名必答）

**输入集事实**：四站点 Gate CS 只读 {`timer_owner.is_some()`, `backup.is_some()`, `closed_g`, 目标 `w.stop`}（r5.3 §2.4/§4.4 原样）。arm phase 是 backup 私有线程本地量，Gate 内无载体，**不可读也不必读**——这是零字段选择的直接推论，而非巧合。

**正确性不依赖 phase 的论证（按相枚举；承接 r5.3 §2.4 相位表并补 discharged 行）**：

| backup 相 | producer 站点 CS 相对序 | 结局 | 兑付机制 |
|---|---|---|---|
| none / B2（未提交） | 先 | H1/H3 读得新 gen ⇒ 复核败 | OK-R 弃臂重采 |
| | 后 | 提交照常；同 CS unpark ⇒ token | OK-T |
| committed / B3（已提交未睡） | 先于 H3 | H3 复核败 | OK-R |
| | 后于 H3 | token 必达（站点 Gate CS 无等待点） | OK-T |
| pending / B4（睡中） | 任意 | token 使 park 返回 ⇒ 醒即 discharged ⇒ 重检 | OK-T |
| **discharged / B6（r5.4 新增，醒后重检中）** | 任意 | unpark 打在 RUNNING 线程 = token 置位（sticky 存续）：重检路径上的下一次 State 读（H2 或循环顶采样）按 mutex 全序必见该提交，或 H3 见 gen≠g0 ⇒ R 弃臂重采；置位 token 在其后任何 park 立即返回 | OK-R ∨ OK-T |

**失效事件覆盖（三支穷尽）**：任何使已提交臂失效的 producer 事件 ∈ 四站点（写点穷尽，r5.3 §2.3 引理 A 承接）⇒ pending 相位的失效必以同 CS token 送达；discharged 相位**无臂可失效**（旧臂已兑付）；none/B2 相位无本轮臂，失效由 H1/H3 复核兜住。身份/关闸类事件（E3/D1/D2/D3/P4′③）全在 Gate CS（引理 D-串行）⇒ 任何相位的线程在下一个 Gate 获取点（H1/H3/循环顶分派）必见新身份，同 CS 承接完成。

**结论**：producer 通知资格 = `backup.is_some()`（瞬时名册位），通知动作 = 同 CS `gen++ → unpark(backup)`；**相位无关性由「通知按身份、判定按重检」的分账结构保证**，不依赖对 backup 内部相的任何知识。discharged 相位下站点 unpark 是无害冗余（协议正确性由重检必经 State 读承重，r5.4 修订稿 4/4 §4.5）——但站点不读相位、无法知道对方 RUNNING，故保持身份定向不变。

## §2.4 B2/B3/B4 对「timeout 返回 → 下一轮 H1/H2 之间」窗口的覆盖（裁决点名必答）

| 态 | timeout 语义 | 有向边 |
|---|---|---|
| B4 armed（pending 载体段） | **timeout 事件唯一发生段**：park_timeout(d_b) 到期返回 ⇒ 醒，phase←discharged | B4 →（timeout 返回）→ **B6**（r5.4 修订稿 3/4 显式状态） |
| B3 hs（committed 未 park） | **无 timeout 事件**——未 park 即无超时可言；B3 的离场穷尽 = token（T）/ 复核失败（R）/ stop-close 承接（S/X）。r→p 窗由 sticky token 封闭（r5.3 §2.5 白名单） | B3 → {T, R, S, X}；**B3 → B6 直达边不存在** |
| B2 present-unarmed | **无 timeout 入边**——B2 线程未持有本轮臂；discharged 线程不是 B2 | B2 是 B6 的**下游**：B6 →（循环顶 H0）→ B2/H1 重入 |

窗口归属结论：「timeout 返回 → 下一轮 H1/H2 之间」整体 = **B6**；B2/B3/B4 行的矩阵覆盖按上述有向边补注（落格见修订稿 3/4 §3.2）。该窗口内事件（Register/Cancel/stop/close/新 deadline/身份变更）逐格结论见修订稿 3/4 §3.3 五点名交错。

**接管补：B2/B3/B4 各格到 B6 的显式映射段（裁决「矩阵中的 B2/B3/B4 如何覆盖 timeout 返回到下一轮 H1/H2 之间的窗口」逐格对应）**

审验结论：前驱「窗口整体归属 B6」的方向**满足裁决实质**——timeout 返回后的窗口只有一个物理载体（已醒未重入 H1 的 discharged 线程），B2 未持臂、B3 未进 park 均不可能身处该窗口；但为消除「裁决字面问 B2/B3/B4 如何覆盖，答复只给了 B6」的字面落差，补下列逐行逐格映射（每格 = 一个 (O,B) 组合 × PR0/PR1/PR2/3 相位；O = owner 四态，PR 相位随时间单调前进、不因本线程 timeout 返回而后退）：

| 源行各格（r5.3 §4.3 + r5.4 B6 行） | timeout 入/出边及落格映射 | 该格在窗口内的覆盖归属 |
|---|---|---|
| **B4（armed，phase=pending 睡中段）各实格**：主覆盖 = O3×B4（PR0/PR1/PR2/3）；其余 O×B4 格按 INV-BACKUP 等判不可达（见 §4.3） | **timeout 出边唯一源**：`B4(O, PR) ──timeout 返回──► B6(O', PR')`，其中 `PR' ≥ PR`（全序格偏序意义下 PR 相位不后退；具体落列由着陆时刻 PR 实测决定），`O'` 为着陆时刻 owner 态。例如 O3×B4 PR1 在 timeout 返回瞬间若 producer 仍在 PR1 ⇒ 落 `B6(O3, PR1)`；若窗口内 producer 已完成 gen++/unpark ⇒ 落 `B6(O3, PR2/3)`（token 已置，H5 已返或下次 park 立即返） | timeout 窗口**不在 B4 行内停留**，B4 格只负责「睡中→timeout 醒」边（保证从 park_timeout 正常返回到达 discharge 点，且 timeout 臂值来自最近有效 d_b ⇒ 非无限漏睡）；落点 B6 各 (O', PR') 格结论 = 修订稿 3/4 §3.2 B6 行 + §3.3 模板句 |
| **B3（已提交未睡，含 H4，phase=committed）各实格**：O3×B3（PR0/PR1/PR2/3）；其余 O×B3 不可达 | **无 timeout 入边、无 B3→B6 直达边**（未进 H5 即无超时事件；timeout 事件结构上只能发生于 H5 = B4 段）。B3 若因 token/spurious 提前返回（或提前结束等待）⇒ 进 discharged 相但属非 timeout 源，走循环顶 P2b④/重检，不归 B6 标签 | 在「timeout 返回 → H1/H2」窗口内，B3 格的职责是**不冒充窗口载体**：其既有各 PR 格结论（PR0 B′、PR1 T-待达/R、PR2/3 T）覆盖 H3→park 段；timeout 一旦真正发生，必先已离开 B3 经 B4，落点仍归 B6 行 |
| **B2（present-unarmed，H1/H2 中）各实格**：O3×B2（PR0/PR1/PR2/3）；其余 O×B2 不可达 | **无 timeout 入边**（B2 线程本轮无已提交等待臂可 timeout）。与窗口的方向关系是**下游出口**：`B6 ──循环顶 H0 分派（非 owner/非 stop/非 closed 且仍 backup）──► H1 ──► B2`；若 B6 内已 claim/身份变则转执行或 B5/B1，不经 B2 | B2 格承接 **B6 窗口的出口一侧**（B6 线程完成循环顶分派进入 H1/H2 后即落 B2 语义，B2 既有各格 PR0 B′ / PR1 R∨T-待达 / PR2/3 T∨R 原样适用）；「窗口内部」的覆盖结论由 B6 行承担，B2 不承担窗口内部停留态 |

补充一致性说明（phase 与矩阵状态标签的分工）：`phase=discharged` 是**所有** park 返回（token／timeout／spurious）后共有的线程本地相位；矩阵标签 **B6 特指 timeout 源返回后的 discharged 重检窗**（承接裁决「timeout-discharge 窗」命名与 T-ZB6 `wake_source=timeout` 维度）。token 源返回后的 discharged 线程同样不回旧臂续睡、必经 P2b④/H1-H2 重检，其矩阵覆盖已由 B4 行各 PR 格的 T/A 结论与循环顶分派规则给出；两源在「旧臂兑付、必须重检」上的义务完全同构，仅测试注入的 wake_source 标签不同。

## §2.5 与裁决原文逐条对照

| 裁决句（7943474573 §2） | 本稿落点 |
|---|---|
| 「backup 的 park 有两种正常返回方式：producer unpark 导致 token 消费；park_timeout 自然到期返回——没有 token 消费」 | §2.1 discharged 定义（二因穷尽）+ §2.2 H5 返回点注记 |
| 「明确区分三个概念：arm committed / arm pending / arm discharged」 | §2.1 三相表 + 生命周期图 |
| 「arm discharged：token 唤醒或 timeout 返回后，本轮观察义务已兑付，线程必须进入重检，旧 arm 不得再被当作当前等待臂」 | §2.1 discharged 行（逐字语义）+ §2.2 分派禁令 |
| 「不要求立即增加生产字段，可由 backup 线程本地状态表达」 | §2.1 头部（栈上相位变量，零 Gate/State 字段） |
| 「必须说明 Gate 侧 producer 为什么只需按 backup 身份定向 unpark，不依赖其 arm phase」 | §2.3（输入集事实 + 按相枚举 + 三支穷尽 + 分账结论） |
| 「矩阵中的 B2/B3/B4 如何覆盖 timeout 返回到下一轮 H1/H2 之间的窗口」 | §2.4（窗口归属 B6 + 有向边表） |
| 「不能再用『Gate 瞬时读 + 未消费 token』声称能判定当前 arm 有效性」 | §2.1 判定式替换（通知资格与有效性判定分账） |
| （裁决 B 项）「生命周期语义补入算法及矩阵，不能只补术语」 | §2.2 H1–H5 内嵌 `[+]` 注记；矩阵落点 = 修订稿 3/4 §3.2 |
