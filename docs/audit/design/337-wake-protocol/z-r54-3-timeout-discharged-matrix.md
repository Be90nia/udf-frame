# Z r5.4 修订 3/4：timeout-discharged 显式状态入矩阵与五点名交错（裁决 7943474573 §3 兑付）

**票**：#337 · 候选 Z r5.4 修订 · 纯设计文档 · 零产品码
**裁决锚**：comment 7943474573 §3（「状态矩阵要显式包含 timeout-discharge 窗」）+ PM 承诺 7943505479 §3，逐字执行。
**修订落点**：r5.3 修订稿 4/5 §4.1 backup 轴 5 态 → 6 态（新增 `B6`）；§4.3 矩阵 20 实格 → 24 实格（B6 行 4 格，其中 3 格不可达论证复用既有不变式）；§5.1/T-ZB6 套件按本稿 §3.4 扩维。历史章节编号原样保留，增量以「r5.4 修订：」标记。
**现码锚**：std-ext/src/scheduler.rs @ 05ab7e5（零变更声明见修订稿 1/4 头部）。

---

## §3.1 B6 显式状态定义（r5.4 修订：§4.1 backup 轴扩为 6 态）

- `B6` **timeout-discharged（醒后重检中）**：本轮 park 已因 **timeout 自然到期**（或 token∧timeout 竞态下 timeout 获胜返回）而返回，phase = discharged（r5.4 修订稿 2/4 §2.1）；线程处于「park 返回 → 下一轮 H1 入口」之间，执行循环顶分派/重检路径；backup 名册位仍在（`backup==Some(w.id)`），stop/closed 未触、身份未被移除。出场 = 进入下一轮 H1（转 B2 语义）/ P2b④ 领取（转执行）/ 身份变更或 stop-close 承接（转 B5/EXIT）。
- 与 r5.3 §4.1 既有五态互斥：B4 = pending（睡中）；B6 = 已醒未重入 H1。B3→B6 无直达边、B2 无 timeout 入边（论证见修订稿 2/4 §2.4）。

> **接管补（B6 标签与 discharged 相位的作用域对齐）**：`phase=discharged` 是 backup 线程本地相位，覆盖 token 返回与 timeout 返回两类（2/4 §2.1）；状态矩阵新增的显式标签 **B6 仅标注 timeout 源返回（含 token∧timeout 竞态中 timeout 获胜返回）后的 discharged 窗**。token 源返回后线程虽同处 `phase=discharged`，矩阵归属仍走 B4 行离场边（T 结局：token 醒 ⇒ 循环顶分派 ⇒ P2b④／H1-H2 重检）而不贴 B6 标签——这样 B6 与 B4 保持状态标签互斥，T-ZB6 的 `wake_source` 参数维（§3.4）才有一一对应的停靠断言（`wake_source=timeout` 断言 `discharge_count` 增量=1 且进 τ0/B6；`wake_source=token` 断言由 unpark token 唤醒）。两源在 discharged 相的协议义务（旧臂已兑付、禁按旧 d_b 续睡、必经 P2b④ 或 H1/H2 重检）完全同一，B2/B3/B4 到 B6 的逐格映射另见 2/4 §2.4 接管补表。相位变量 `phase` 在 H4 段的取值按 2/4 §2.1 接管补统一为 `committed`（H5 进入点才转 `pending`），与本稿 B3/B4 边界一致。

**显式态 vs 等价性论证的成本比较（裁决给二选一；选显式态）**：若把 B6 折进 B2，须改写 B2 的「arm 未提交 ⇒ 无观察义务」语义——B2 无锚、B6 有「刚兑付的 d_b」且其锚值仍是活跃堆事实（该 deadline 可能已过、堆顶可能已变），等价性证明需对 §4.3 全部 240 格重推一遍 B6-as-B2 语义并处理「同一格两义」的判定歧义；加显式态只加一行（4 实格 + 不可达论证复用）+ 五点名格。**成本差一个数量级，选显式态**（与 PM 承诺预期一致）。

## §3.2 §4.3 矩阵 B6 行（r5.4 修订：20 实格 → 24 实格）

**B6 行（4 owner 态 × PR0–PR3；不可达论证全部复用 §4.3 既有不变式，零新公理）**：

| O \ B6 | PR0 | PR1 | PR2/3 |
|---|---|---|---|
| **O1 空缺** | 不可达（INV-BACKUP：B6 ⇒ backup==Some ⇒ owner 存在，同 §4.3 O1 列论证） | 同左 | 同左 |
| **O2 armed** | 不可达（owner armed ⇒ D1 已同 CS 清 backup ⇒ backup==None，与 B6 前提 backup==Some 矛盾，同 §4.3 O2 行论证） | 同左 | 同左 |
| **O3 busy** | **B′（重检必达）**：循环顶复检 + H1/H2 按 mutex 全序读当前堆；旧臂已兑付，无臂债 | H2 未跑：H2 直接见新值 ⇒ 臂新；H2 已跑：H3 gen 复核败 ⇒ R ⇒ 重入 H2 必见（站点 State CS 已提交）；token-待达（站点 Gate CS 程序序必达） | **T ∨ R**：token 已置/已发 ⇒ 后续任何 park 立即返回；正处 H1–H3 者 gen 复核兜住 |
| **O4 臂握手窗** | 不可达（⑥′ 已过 ⇒ armed=true ⇒ D1 已清 backup，同 §4.3 O4 行「不可达（D1 已清）」论证原样） | 同左 | 同左 |

**B6 行结论句（裁决模板，逐格适用）**：旧臂已兑付，线程不会再次按旧 deadline park；新事件或被后续 State 快照看到（H2/循环顶采样，mutex 全序），或由 producer sticky token 保证重采样（token 置位存续至下次 park）。

**B2/B3/B4 行补注（r5.4 修订：裁决 B 项「矩阵覆盖」兑付）**：

| 行 | 补注 |
|---|---|
| B2 | 无 timeout 入边；作为 B6 下游：B6 →（循环顶 H0）→ B2。B2 各格结论不变 |
| B3 | 无 timeout 事件（未 park）；离场穷尽 {T, R, S, X}；B3→B6 直达边不存在。各格结论不变 |
| B4 | timeout 返回 = B4 的离场边之一（另一离场 = token）：B4 →（timeout）→ B6。PR 各格结论不变，新增出口边如左 |

不可达格判定依据（继承 §4.3 尾注）：INV-BACKUP + 引理 D-串行 + D1 同 CS 清账，任意交错前缀上成立。

## §3.3 五点名交错逐格（裁决逐项；每格结论句 = §3.2 模板句 + 适用支名）

### 交错 1：timeout 返回后、H1 前 Register
时序：t1 park_timeout 到期返回（phase←discharged，进 B6）→ t2 register 站点 State CS（push，r5.3 P-A 形态）→ t3 站点 Gate CS{gen++, unpark(owner), unpark(backup=B)} → t4 B 到达 H1 → H2 读堆。
逐支：t3 先于 t4 的 H1 ⇒ H1 读得新 gen（g0 已新），H2 按 mutex 全序必见 t2 提交（State CS 先于 H2 获取）⇒ 臂含新注册 ⇒ 覆盖成立；B 的 H2/H3 抢在 t2/t3 前 ⇒ H3 见 gen≠g0 ⇒ R 弃臂 ⇒ 重入 H2 必见 ⇒ 覆盖；t3 置位的 token 兜底其后任何 park。
**结论**：旧臂已兑付，不再按旧 deadline park；新事件被后续 State 快照看到（H2，mutex 全序支），或由 sticky token 保证重采样（R 支 + token 支）。〔矩阵格：O3×B6 PR2/3〕

### 交错 2：timeout 返回后、H1 前 Cancel
时序：t1 timeout 返回（B6）→ t2 cancel CAS（锁外，SeqCst，:428/:1125 形态）→ t3 站点 Gate CS{gen++, unpark(owner), unpark(B)} → B 重检。
逐支：cancel 只消灭 deadline（早醒安全向，r5.3 §4.5 场景 1b 承接）⇒ B 重检 H2 墓碑判定（SeqCst + mutex 全序，M-R53-2）跳过被取消条目 ⇒ d_b = next 或 None ⇒ 臂新或空堆臂；t3 token 兜底。无「按已取消 deadline park」窗。
**结论**：旧臂已兑付，不再按旧 deadline park；新事件（此处 = 有效性删除）被后续 State 快照看到（H2 墓碑跳过支），或由 sticky token 保证重采样。〔矩阵格：O3×B6 PR2/3；早醒安全向〕

### 交错 3：timeout 返回后、H1/H2/H3 之间 stop / close
stop：B6 段或 H1–H3 段 stop 信标线性化（P4′② Gate CS）⇒ B 在 H1/H3 复核读 `w.stop` ⇒ 失败 → EXIT；B 的 backup 职责由 P4′③ 同 CS E3 重选或 P6′③ 承接（恰一者清账，引理 D-串行）；B 已过 H3（B3 段）者由 stop 定向 unpark 醒 → 循环顶 EXIT（r5.3 §4.5 场景 4 承接）。
close：`closed_g=true` + 广播（P5′④，:910 形态）⇒ B 复核见 closed_g ⇒ EXIT；观察义务整体消灭 X（r5.3 §4.5 场景 5 承接：close 后四站点无新义务）。
**结论**：旧臂已兑付，不再按旧 deadline park（零悬挂臂）；stop/close 事件被 H1/H3 复核（Gate 全序）看到并由定向 unpark/广播兜底——不属 producer sticky token 支，属身份/关闸承接支（S/X）。〔矩阵格：O3×B6 ×OV-S2/OV-S3 展开〕

### 交错 4：timeout 返回后、H1/H2/H3 之间新 deadline 发布
register/rearm 站点（含站点 4，r5.3 P-B 修复形态）。H2 前：站点 State CS 先于 H2 获取 ⇒ d_b 含新 deadline ⇒ 臂新；H2 后 H3 前：H3 gen 复核败 ⇒ R ⇒ 回 H1/H2 重读必含（该站 State CS 已提交）；H3 后（已提交）：站点 Gate CS unpark(B) ⇒ token ⇒ H5 立即返回重采。三支 = OK-R/OK-T 复合穷尽（r5.3 §2.4 相位表原样平移到 timeout 唤醒源）。
**结论**：旧臂已兑付，不再按旧 deadline park；新事件或被后续 State 快照看到（H2 支），或由 sticky token 保证重采样（R 支与 T 支）。〔矩阵格：O3×B6 PR1/PR2/3〕

### 交错 5：重检期间被选 owner 或被 E3 替换
**被选 owner**：D2/P6′② 退位 pop 命中 B，或 P6′② owner 置空后 B 循环顶 ③ 自任（首个 idle，Gate 串行 check-then-set）⇒ 同 CS `timer_owner=Some(B.id)`。B 后续分派读 timer_owner==self ⇒ 走 owner 路径（④ State 重检 + ⑥′ 重臂，禁沿用旧锚——r5.1 P2⑨）；B6 旧 backup 臂已兑付 ⇒ 无臂债随身份转移；单 CS 移交 ⇒ 无双重身份窗（r5.3 §4.5 场景 4 承接）。
**被 E3 替换**：E3（stop/exit/claim/继任移除，r5.2 E3 行触发点集）同 CS 提升 C ⇒ `backup=Some(C.id)`。B 未过 H3 ⇒ H3 复核 `backup≠Some(self)` ⇒ 弃臂自降 plain（H1 第三支）；B 已过 H3 ⇒ 其臂随身份移交作废：站点/E3 的 Gate CS 事件在 B 的下一个 Gate 获取点必被看见（D-串行），清账由承接者完成。B 的旧臂已兑付 ⇒ 无人按旧 deadline 再睡。
**结论**：旧臂已兑付，不再按旧 deadline park；身份变更被后续 Gate 获取点（H1/H3/分派）看到并单 CS 承接——不属 token 支，属承接支（OK-C）。〔矩阵格：O3×B6 各 PR × 身份变更叠加；r5.3 §2.4「OK-C」编码复用〕

## §3.4 T-ZB6 扩展与 mutation 映射（裁决：「把这组状态纳入 T-ZB6 和 mutation 映射」）

**T-ZB6 套件扩维（r5.4 修订：r5.3 修订稿 5/5 §5.1/§5.3 之上增补）**：

- 新增参数维 **wake_source ∈ {token, timeout}**。timeout 源的确定性构造：MockClock 推进越过 d_b、无站点注入 ⇒ park_timeout 自然到期（纯 timeout 返回，零 token）。
- 新增停靠边 **τ0 = park 返回点**（discharge 事件边，phase←discharged 落点，先于循环顶复检；SettleGate 形态平移）。
- 格账：既有 36 格（token 源）+ 新增 24 格 = **60 格**：τ0 × 6 操作（6 格）+ e0/e1/e2 三边 × 6 操作在 timeout 源下重跑（18 格）。e3/e4 **不扩**（如实注明：timeout 事件只发生于 park 内 = B4 段；H3 后未 park 无超时，timeout 源对 e3/e4 语义不可达）。
- **五点名格 = 必选用例 T-ZB6-τ1..τ5**：τ0-Register（交错1）/ τ0-Cancel（交错2）/ e1·e2-stop-close timeout 源（交错3）/ e1·e2-新 deadline timeout 源（交错4）/ τ0·e0 段身份变更（D2 pop 或 E3 提升，交错5）。每格断言终态码 + 点火 SLO 断言（口径遵修订稿 1/4 §1.2 补注）。
- 探针增补（cfg(test)）：`discharge_count`（timeout 返回计数，与 `unpark_count` 分账——两者之和 = park 返回总数，账面自检）；`backup_phase`（测试面相位快照，零生产字段）。

**mutation 映射（新增 M-ZC-g + 既有五格映射）**：

| # | 变异（改坏→红→还原） | 停靠点 | 预期（变异态） | 断言与红点 |
|---|---|---|---|---|
| **M-ZC-g**（新增） | **discharge 后跳过重检**：timeout 返回后不回 H1/H2，按旧 d_b 直接重睡/复用旧锚 | τ0 停靠；τ0-Register 格注入早锚 D | D 不入新臂视图 ⇒ 按 stale 臂睡满 | T-ZB6-τ1：D 迟点火超工程阈值 → 红；`backup_phase` 快照恒 discharged/none 不翻 → 辅助判别。与 M-ZC-b 正交（b 在 H3 复核失败点携带复用，g 在醒后分派点跳过重检），合取覆盖「错误保留旧 deadline」全形态（裁决 mutation 清单第 2 类补全） |
| τ1（交错1） | M-ZB-f（register 站点漏唤醒） | e0/τ0 | D 滞留 | 迟点火红（r5.3 §5.4 原样） |
| τ2（交错2） | M-ZC-d（cancel 账本吞并；#109 独立性判别向） | e1/τ0 | 墓碑滞留 | 驻留计数红（r5.3 §5.4 原样） |
| τ3（交错3） | M-ZC-e（退出清账不交接） | e1/e2 | C 无限 park | 早锚迟点火 + INV-BACKUP-COVER 红（r5.3 §5.4 原样） |
| τ4（交错4） | M-ZC-a（跳 gen 复核）/ M-ZC-c（吞 token） | e1/e2/τ0 | 旧臂携过期视图提交 / 长睡 | 簿记探针红 / 迟点火红（r5.3 §5.4 原样） |
| τ5（交错5） | M-ZC-e（E3 缺席） | τ0/e0 | 幽灵账 | 双判别红（r5.3 §5.4 原样） |

**D 项纪律（裁决 §4-D 兑付声明）**：本节全部为**测试规格，非已执行**；T-ZB6 60 格与 M-ZC-g 均属规格面。**U-ZB2 / U-ZB3 / U-ZB4 / U-ZB5 / U-ZB6 / U-ZC-1 六项保持 UNVERIFIED**；任何套件存在性或 CI 绿**不得**使 UNVERIFIED 改标 PASS；PASS/FAIL 判定归审计方按交付清单出具（r5.3 §5.6 纪律声明原样承继，覆盖面自动含 r5.4 扩展格）。

## §3.5 与裁决原文逐条对照

| 裁决句（7943474573 §3） | 本稿落点 |
|---|---|
| 「缺少一个明确状态：timeout 已返回、backup 正在醒后重检，但还未进入下一轮 H1/H2」 | §3.1 B6 定义（显式态） |
| 「作为独立状态或明确证明它与现有状态等价」 | §3.1 成本比较（选显式态，附等价路线成本量化） |
| 「timeout 返回后、H1 前发生 Register」 | §3.3 交错 1 |
| 「timeout 返回后、H1 前 Cancel」 | §3.3 交错 2 |
| 「timeout 返回后、H1/H2/H3 之间 stop/close」 | §3.3 交错 3 |
| 「timeout 返回后、H1/H2/H3 之间新 deadline 发布」 | §3.3 交错 4 |
| 「该 backup 在重检期间被选为 owner 或被 E3 替换」 | §3.3 交错 5 |
| 「结论必须说明旧臂已经兑付，线程不会再次按旧 deadline park；新事件要么被后续 State 快照看到，要么由 producer sticky token 保证重采样」 | §3.2 结论句模板 + §3.3 每格（逐支名适用机制） |
| 「把这组状态纳入 T-ZB6 和 mutation 映射」 | §3.4（60 格账 + M-ZC-g + τ1–τ5 映射表） |
