# Z r5.4 定点修订（裁决 7943474573 §1–§4 兑付）——for-issue 自足版

【(1/5)】**总述、timeout 四句式合同与全文残留清单**

**票**：#337 · 候选 Z r5.4 定点修订 · 纯设计文档 · **零产品码 / 零采数 / 零 benchmark / #52 与 #109 冻结正文不动**。r5.1/r5.2/r5.3 历史章节编号原样保留，未列处 = r5.3 原文延续。
**裁决锚**：维护者裁决 comment `7943474573`（Z 继续唯一主候选，Y 保留配对基线，r5.3 仍 BLOCKED 的三项缺口 + §4 A–D）与 PM 承诺 `7943505479`。本稿只覆盖裁决要求的三项修订与 §4 A–D，不重写整套文档；正典采用「增量文件 vs 就地改写」的形态仍待维护者裁决，裁决前以本增量 + 残留清单为交付面。
**现码锚**：`std-ext/src/scheduler.rs` 与 `std-ext/src/lib.rs` @ `05ab7e5`（`git diff aedab60 05ab7e5 -- std-ext/src/scheduler.rs` 实测 0 字节；行号逐行实拍）。
**禁语与引用纪律**：本 for-issue 活性正文与对照表均**不照录**被废禁语与空堆已废常量名字面（被废原句唯一照录与检索词字面见增量工作稿 `z-r54-1-timeout-contract.md` §1.1/§1.3 的显式引用区）⇒ 本帖对空堆已废哨兵常量简称与两枚被废禁语字面**全文零命中**（grep 实测）。

### 1. deadline 及时性合同（r5.4 四句式；替代 r5.3 §3.2 旧两句式）

> **deadline 及时性合同（Z r5.4）**
> ① backup 根据最近有效 deadline（d_b）计算 park timeout，**超时目标不晚于该 deadline**（臂值 = max(0, d_b − now_s) 的有界 park_timeout；空堆 = 无限 park，正确性依赖 sticky 唤醒与四站点通知完备）。
> ② **timeout 到期后线程应重新检查 State；实际重新运行时间可能晚于 deadline**——park_timeout 只规定线程等待的超时目标；OS 调度与线程唤醒延迟可能使线程在 deadline 之后才重新获得运行机会，本合同不保证实际 park 返回时刻不晚于 deadline。
> ③ producer 锚变化**通过 generation 递增 + sticky unpark 使旧臂失效**（强制重采样）。
> ④ 实际 deadline overshoot **只按 observed_wall_clock_overshoot 实测**（p50 / p95 / p99 / p99.9 / max / 样本量 N / 负载分层 / 平台与 OS 版本），**不承诺数学墙钟上界**；max 一律标注「观测极值，非数学最坏界限」。
>
> 本合同**不是**「所有环境下任务必在某固定微秒数内执行」。Scheduler 现有 API 无硬实时承诺，本方案不新增；未来需要硬实时语义另立设计。及时性验收 = 可验证协议性质（①②③，测试面钉死）+ 实测 SLO。劳动力可用性披露不变：全部非 owner worker 忙时，到期条目执行延迟 ≤ 剩余 callback 时长——显式申报口径，非协议缺口。

废除理由：r5.3 旧①把「超时目标」写成了「实际 park 返回不晚于 deadline」的墙钟断言，即使附非硬实时声明仍过强（OS 调度延迟可使实际重运行晚于 deadline）。旧②内容并入新③。SLO 测试阈值保留，但一律不得解释成 park 的理论保证。

### 2. 点名落点逐处修正（r5.3 §3.2 / §3.4 / H-Z-r53 / T-ZB1..6）

| 落点 | r5.4 处置 |
|---|---|
| r5.3 §3.2 两句式 | 旧①废除，由上述四句式整体替代（臂值定义并入新①，原②并入新③） |
| r5.3 §3.4 有效性闸 | 补注：「工程阈值 = SLO 断言，非 park_timeout 理论保证（合同④）；断言红 = SLO 越限，非合同违反。」报告格式与统计纪律不变 |
| H-Z-r53（r5.3 §3.5） | **checked-no-change**：该节无两枚被废禁语（检索实测）；其「点火协议步 = W-obs（模型）；完成 = 点火 + callback 时长」与合同②④同向，无冲突 |
| T-ZB1..T-ZB6 | 对 r5.3 修订稿 5/5 六测试行统一补注：各行点火断言口径 = 工程测试阈值内点火（SLO 断言）；合同只给 ①超时目标 / ②到期重检 / ③失效传播，不给墙钟上界；时间断言红 = SLO 越限而非理论保证被违反 |
| r5.3 §3.6 规则 1 | 追加「……并恒不把 SLO 解释为 park 的理论保证（合同②④）」 |
| r5.3 §2.1 H4 注释 | 读法注记：「『立即返回』指超时目标到期后进入重检路径；实际重运行时刻不承诺（合同②）。」臂值与白名单不变 |
| `z-r53-for-issue.md:67` | 旧引用句由本帖 (1/5) 四句式替代（:64 属已声明的原文照录映射表，归入引用区保留） |

### 3. 残留清单 A–D（引用区外零活性残留）

检索词 = 两枚被废禁语（字面检索式见工作稿 1/4 §1.3），另查空堆已废哨兵常量简称。
- **A（r5.4 增量五文件）**：活性断言/合同正文区命中 = **0**。其中 `z-r54-1-timeout-contract.md` 全文因照录被废句、处置对照引称与检索式声明，字面命中恰 6 行（实测行号 23、25、31、33、41、51），已显式标定为「被废句引块 / 处置表引称单元格 / §1.3 引用登记与检索式说明区」；上述六行之外零命中。`z-r54-2/3/4` 与本 for-issue 对三检索词均全文 0 命中（grep 实测）。
- **B（r5.3 现行活性位点，恰两处，待正典形态裁决后替换）**：`z-r53-3-bound-downgrade.md:23`（§3.2 旧①句）与 `z-r53-for-issue.md:67`（同句引用）。两文件名相对 `verify/2026-12-22-wake-design/`；受跟踪正典目录 `docs/audit/design/337-wake-protocol/` 内六件 r5.3 文件经 `cmp` 与 verify 副本全部字节相同、行号一致——正典替换裁决落地时须同步处理两处（或归并单源）。
- **C（降格引用区，保留可追溯，非活性断言）**：`z-r53-3-bound-downgrade.md` :18（§3.1 映射表）、:74（§3.6-2 受影响行说明）、:89/:95/:97/:98（§3.7 修订落点索引摘录列）、:107/:109（§3.8 对照表摘录）；`z-r53-for-issue.md:64`（声明「原文照录仅此表」的词汇映射段）。
- **D（历史代文件）**：`z-candidate-r51-*`、`z-candidate-role-separated.md`、`z-candidate.for-issue.md`、`z-r52-*` 等历史代产物内的旧口径按「只做定点修订、不重写整套文档」保留，其新口径映射已由 r5.3 §3.7 索引逐处登记。

---

【(2/5)】**backup arm 三相生命周期、Gate 身份定向与 B2/B3/B4→B6 映射**

### 1. 三相定义（线程本地栈上相位，零生产字段）

r5.4 废除 r5.3 §2.3「H3 后离开 CS 且此后未消费 token ⇒ COMMITTED 仍成立」及其「当前有效性由 Gate 瞬时身份谓词 + token 唯一判定」的判定式，分解为事件 + 相位：

| 相 | 定义 | 物理段（统一口径） |
|---|---|---|
| **arm committed**（事件性标记） | LP-COMMIT 兑付：w 曾在持 Gate 的 H3 CS 内验证 `backup==Some(w.id) ∧ generation==g0 ∧ ¬closed_g ∧ ¬w.stop` 并已离开该 CS。标记「本轮已提交过」，**不承载仍在睡/仍有效语义** | H3 CS 出口时刻置位；对应相位变量 `phase=committed` 的区间 = **H3 CS 出口 → H5 进入点（含 H4 零锁臂值计算，对应矩阵 B3 已提交未睡）** |
| **arm pending**（相位） | 本轮已提交且 park 尚未返回——返回穷尽二因：token 消费 ∨ park_timeout 自然到期。`phase=pending` 专指 **H5 睡中段**；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 | **H5 进入点 → H5 返回点**（对应矩阵 B4 `armed`） |
| **arm discharged**（相位） | **本轮 park 已返回即 discharged——无论 token 消费还是 park_timeout 自然到期（timeout 返回零 token 消费也算）**；本轮观察义务已兑付 ⇒ 必须进入重检（循环顶分派 → P2b④ 或 H1 重臂），旧臂不得再当当前等待臂：禁按旧 d_b 续睡、禁携旧锚复用 | **H5 返回点（醒后第一语句）→ 循环顶分派消化** |

> 口径统一说明（对增量工作稿 2/4 §2.1 原 pending 行「覆盖 H4／物理段 H3 出口」字样的接管补注）：栈上 `phase` 变量取值 `{none, committed, pending, discharged}` 以本表物理段为准（H4 属 `phase=committed` 段），`arm committed` 事件事实自 H3 出口整轮为真；原表 pending 定义式中的 `committed` 按事件事实读。歧义零协议后果（producer 从不读 phase，discharged 迁移点不变）。

生命周期与判定式：
```text
none ──H3 全复核过──► committed ──进入 H5──► pending ──token 或 timeout 返回──► discharged
  ▲                                                                                 │
  └────────────── 循环顶分派消化（P2b④ 领取 / H1 重臂 / 自降 plain）◄────────────────┘
中断：H3 复核败 ⇒ 弃 d_b 回 H1（本轮未提交）；身份变更/closed/stop ⇒ discharged 语义下 EXIT 或弃臂承接
```
- **判定式替换**：`pending ⇔ 本轮已提交 ∧ ¬returned`，`returned ≡ token 消费 ∨ timeout 返回`——两者皆为 backup 本地可观测事件，判定不需任何 Gate 读。**Gate 瞬时身份谓词只承担通知资格判定（名册位存在性）；臂有效性由 backup 重检协议兑付**（H2 新鲜堆视图 ∨ H3 gen 复核 ∨ token 强制重采）。身份/关闸类与 producer 类两类事件都不直接「判定有效性」，只触发通知或同 CS 承接。`phase=discharged` 是两类返回共有相位；矩阵状态标签 **B6 特指 timeout 源返回**后的 discharged 窗（token 源走 B4 行离场 T 结论，义务同构）。

### 2. 生命周期内嵌 H1–H5（骨架语句不变，`[+]` 为增补）

```text
H1 身份确认与代读 [Gate 单锁→释放]：复核 ¬closed_g ∧ ¬w.stop ∧ backup==Some(w.id)；g0←generation；败 ⇒ 回循环顶分派
H2 锚采样 [State 单锁→释放]：d_b ← next_pending_deadline()（跳墓碑）；None ⇒ H5 用无限 park()；禁持 State 等 Gate
H3 复核与提交 [Gate 单锁]：复核身份 ∧ generation==g0 ⇒ 全过 arm 提交（LP-COMMIT = CS 出口）；败 ⇒ 弃 d_b 回 H1
[+] H3 CS 出口：phase ← committed
H4 臂值计算 [零锁]：now_s ← Clock.sample()；timeout ← d_b.saturating_sub(now_s)   // 此段 phase 仍 committed
[+]   · H0 前置不变式：仅 phase ∈ {none, discharged} 可达 H1；phase == pending 时线程在 H5 段内，结构上不在循环顶
H5 park [零锁；sticky token 唯一消费点]：park_timeout(timeout)（空堆 park()）
[+]   park 进入点：phase ← pending
[+]   park 返回点（先于循环顶分派）：phase ← discharged —— token / timeout / spurious 一律如此；未消费 token 经 sticky 存续兜底
醒后 → 回循环顶分派 → P2b④（ready ⇒ 清账+E3+claim；否则 ⇒ 回 H1 重臂）
[+] 分派禁令：phase == discharged ⇒ 必经 P2b④ 或 H1/H2 重臂后再睡；禁按旧 d_b 续睡（判别变异 = M-ZC-g）
```
初选快径（E1 当选 CS 兼作 H1）：CS 出口 `phase ← committed` 后走 H2–H5 同上。

### 3. Gate 侧 producer 为何只按 backup 身份定向 unpark、不依赖 arm phase

站点 Gate CS 只读 {`timer_owner.is_some()`, `backup.is_some()`, `closed_g`, 目标 `w.stop`}；`phase` 是 backup 栈上私有量，Gate 无载体、不可读也不必读（零字段的直接推论）。

| backup 相 / 矩阵态 | producer 站点 CS 相对序 | 结局 | 兑付机制 |
|---|---|---|---|
| none / B2（未提交） | 先 / 后 | 先：H1/H3 读新 gen ⇒ 复核败；后：提交照常且同 CS unpark 置 token | OK-R / OK-T |
| committed（含 H4）/ B3（已提交未睡） | 先于 H3 / 后于 H3 | 先：H3 复核败；后：token 必达（站点 Gate CS 无等待点） | OK-R / OK-T |
| pending / B4（睡中） | 任意 | token 使 park 返回 ⇒ 醒即 discharged ⇒ 重检 | OK-T |
| **discharged / B6（timeout 源醒后重检中）** | 任意 | unpark 打在已醒线程 ⇒ token 置位 sticky 存续：重检路径下一次 State 读（H2/④）按 mutex 全序见该提交，或 H3 见 `gen≠g0` ⇒ 弃臂重采；残留 token 使后续任何 park 立即返回 | OK-R ∨ OK-T |

失效三支穷尽：pending 的 producer 失效必以同 CS token 送达（四站点写点穷尽）；discharged **无臂可失效**（旧臂已兑付）；none/B2 无本轮臂、由 H1/H3 复核兜住。身份/关闸类事件全在 Gate CS（引理 D-串行）⇒ 下一个个 Gate 获取点（H1/H3/循环顶分派）必见新身份并同 CS 承接。**结论**：通知资格 = `backup.is_some()`，动作 = 同 CS `gen++ → unpark(backup)`；相位无关性由「通知按身份、判定按重检」分账保证。discharged 下 unpark 是站点无法预知 RUNNING 而发的无害冗余，协议由重检必经 State 读承重。

### 4. B2/B3/B4 对「timeout 返回 → 下一轮 H1/H2」窗口的逐格映射

该窗口物理载体唯一 = 已醒未重入 H1 的 discharged backup ⇒ 整体归属 **B6**；B2/B3/B4 各格归属如下：

| 源行各格 | timeout 边与落格映射 | 覆盖职责归属 |
|---|---|---|
| **B4**（主覆盖 O3×B4 × PR0/1/2/3；其余 O×B4 按 INV-BACKUP 不可达） | **timeout 出边唯一源**：`B4(O,PR) ──timeout──► B6(O',PR')`（PR 相位随时间只进不退，落列由着陆时刻 PR 决定；token∧timeout 竞态 timeout 获胜同样落 B6） | B4 格负责「睡中→timeout 醒」边（臂值源自最近有效 d_b 非无限睡）；窗口内部结论由落点 B6 各 (O',PR') 格给出 |
| **B3**（O3×B3；其余不可达） | **无 timeout 入边、无 B3→B6 直达**（未进 H5 无超时事件）。若 token/spurious 提前结束等待 ⇒ 非 timeout 源，走循环顶 P2b④ 重检，不贴 B6 | B3 格不冒充窗口载体；其既有 PR 格（B′ / T-待达·R / T）覆盖 H3→park 段，不欠 B6 格债 |
| **B2**（O3×B2；其余不可达） | **无 timeout 入边**；与窗口是**下游出口**关系：`B6 →（循环顶 H0 分派，仍 backup）→ H1 → B2` | B2 格承接 B6 的出口一侧（进入 H1/H2 后 B2 各 PR 格结论原样适用）；窗口内部停留覆盖归 B6 行 |

---

【(3/5)】**timeout-discharged 显式状态入矩阵与五点名交错**

### 1. B6 显式态与矩阵扩展（20 → 24 实格，选显式态）

- `B6` **timeout-discharged（醒后重检中）**：本轮 park 因 timeout 自然到期（或 token∧timeout 竞态 timeout 获胜）返回，`phase=discharged`；线程处于「park 返回 → 下一轮 H1 入口」之间；`backup==Some(w.id)` 仍在册，stop/closed 未触、身份未被移除。出场 = 进 H1（转 B2 语义）/ P2b④ 领取（转执行）/ 身份变更或 stop-close 承接（转 B5/EXIT）。与 B4（睡中）互斥，B3→B6 无直达、B2 无 timeout 入边。
- **选显式态而非折进 B2 等价证明**：B2 语义为「arm 未提交 ⇒ 无观察义务」，B6 刚兑付的 d_b 与当前堆顶关系未定（可能已过期、可能已变），把 B6 当 B2 需对既有全部矩阵格重推「B6-as-B2」并处理一格两义；加显式态只加 4 个 (O,B) 组合（其中 3 个不可达）+ 五交错格，成本差一个数量级。

**B6 行（O × B6 × PR；20→24 指 (O,B) 组合数；4 新组合中 3 个不可达）**：

| O \ B6 | PR0 | PR1 | PR2/3 |
|---|---|---|---|
| **O1 空缺** | 不可达（INV-BACKUP：B6 ⇒ backup==Some ⇒ owner 存在） | 同左 | 同左 |
| **O2 armed** | 不可达（owner armed ⇒ D1 已同 CS 清 backup ⇒ 与 B6 前提矛盾） | 同左 | 同左 |
| **O3 busy** | **B′（重检必达）**：循环顶复检 + H1/H2 按 mutex 全序读当前堆；旧臂已兑付，无臂债 | H2 未跑 ⇒ 直接见新值；H2 已跑 ⇒ H3 `gen≠g0` 复核败 ⇒ R ⇒ 重入 H2 必见（State CS 已提交）；token 站点 CS 程序序必达 | **T ∨ R**：token 已置 ⇒ 后续任何 park 立即返回；正处 H1–H3 者 gen 复核兜住 |
| **O4 臂握手窗** | 不可达（owner armed=true ⇒ D1 已清 backup） | 同左 | 同左 |

不可达判定依据复用既有不变式（INV-BACKUP + 引理 D-串行 + D1 同 CS 清账），零新公理。B2/B3/B4 行补注：B2 无 timeout 入边（B6 下游）；B3 无 timeout 事件、离场 {T,R,S,X}；B4 离场边增加 timeout 分支 `B4 → B6`，各行既有 PR 结论不变。

**B6 行结论句（裁决模板，逐格适用）**：旧臂已兑付，线程不会再次按旧 deadline park；新事件或被后续 State 快照看到（H2/循环顶采样，mutex 全序），或由 producer sticky token 保证重采样（token 置位存续至下次 park）。

### 2. 五点名交错逐格（与裁决 §3 五点一一对应）

1. **交错 1：timeout 返回后、H1 前 Register**
   时序：t1 timeout 返回（B6）→ t2 register State CS push（:708 形态）→ t3 Gate CS{gen++, unpark(owner), unpark(B)} → t4 B 到 H1 → H2。
   逐支：t3 先于 t4 H1 ⇒ H1 读新 g0、H2 按 mutex 全序（t2 State CS 先于 H2 获取）必见 t2 push ⇒ 臂含新注册；B 的 H1–H3 抢在 t2/t3 前 ⇒ H3 见 `gen≠g0` ⇒ R 弃臂 ⇒ 重入 H2 必见；t3 token 兜底其后任何 park。
   **结论**：旧臂已兑付，不再按旧 deadline park；新事件被后续 State 快照看到（H2 mutex 全序支），或由 sticky token 保证重采样（R 支与 token 支）。〔O3×B6 PR2/3〕

2. **交错 2：timeout 返回后、H1 前 Cancel**
   时序：t1 timeout 返回（B6）→ t2 cancel CAS（SeqCst 锁外，:428/:1125 形态）→ t3 站点 Gate CS{gen++, unpark×2} → B 重检。
   逐支：cancel 只消灭 deadline（早醒安全向）：B 在 H2 以 SeqCst 墓碑判定 + mutex 全序必跳过已取消项 ⇒ `d_b = next` 或 None（空堆无限 park 变体）⇒ 无「按已取消 deadline park」窗；t3 token 兜底。
   **结论**：旧臂已兑付，不再按旧 deadline park；新事件（有效性删除）被后续 State 快照看到（H2 墓碑跳过支），并由 sticky token 保证任何并发重检不遗漏。早醒安全向。〔O3×B6 PR2/3〕

3. **交错 3：timeout 返回后、H1/H2/H3 之间 stop / close**
   - stop：信标线性化（P4′② Gate CS）⇒ B 在 H1/H3 读 `w.stop` ⇒ 复核败 EXIT；backup 职责由 P4′③ 或 P6′③ 同 CS E3 重选承接（D-串行保证恰一者清账）。已过 H3 睡于 H5 者由 stop 定向 unpark 唤醒 → 循环顶 EXIT。
   - close：`closed_g=true` + 广播（P5′④，:910 形态）⇒ B 复核见 `closed_g` ⇒ EXIT；close 后四站点无新义务（观察义务整体消灭 X）。
   **结论**：旧臂已兑付，不再按旧 deadline park（零悬挂臂）；stop/close 由 H1/H3 Gate 复核（Gate 全序）+ 定向 unpark/广播看见并承接——归身份/关闸承接支（S/X，非 producer 锚失效支；stop/close 的 unpark 同样具 sticky 语义）。〔O3×B6 ×OV-S2/OV-S3 展开〕

4. **交错 4：timeout 返回后、H1/H2/H3 之间新 deadline 发布**
   来源 = register 站点或站点 4（rearm）。H2 前发布：站点 State CS 先于 H2 ⇒ `d_b` 含新 deadline ⇒ 臂新；H2 后 H3 前发布：H3 `gen≠g0` ⇒ R ⇒ 回 H1/H2 重读必含（State CS 已提交）；H3 后（已提交）：站点 Gate CS unpark(B) ⇒ token ⇒ H5 立即返回重采。三支 OK-R/OK-T 复合穷尽（与 H1–H5 相位表同构，timeout 返回只改变唤醒源不改变 handshake 代数保护）。
   **结论**：旧臂已兑付，不再按旧 deadline park；新事件或被后续 State 快照看到（H2 支），或由 sticky token 保证重采样（R 支与 T 支）。〔O3×B6 PR1/PR2/3〕

5. **交错 5：重检期间被选 owner 或被 E3 替换**
   - 被选 owner：P6′②/P3′④ 退位 pop 命中 B 或 `timer_owner=None` 后 B 循环顶 ③ 自任（首个 idle，Gate check-then-set）⇒ 同 CS `timer_owner=Some(B.id)`。B 后续分派见 `timer_owner==self` 走 owner 路径（④ State 重检 + ⑥′ 定稿，禁沿用旧锚）；B6 旧 backup 臂已兑付 ⇒ 无臂债随身份转移；单 CS 移交无双重身份窗。
   - 被 E3 替换：E3（stop/exit/claim/继任移除）同 CS 提升 C ⇒ `backup=Some(C.id)`。B 未过 H3 ⇒ H3 见 `backup≠Some(self)` 弃臂自降 plain；已过 H3（未在本 B6 timeout 支，属并行身份变更叠加）⇒ 身份变更在 B 下一 Gate 获取点必见，清账由承接者完成。B 的旧臂已兑付 ⇒ 无人按旧 deadline 再睡。
   **结论**：旧臂已兑付，不再按旧 deadline park；身份变更被后续 Gate 获取点（H1/H3/分派）看到并单 CS 承接——归承接支（OK-C，含 E3 对承接者 C 的 unpark）。〔O3×B6 各 PR × 身份变更叠加〕

---

【(4/5)】**T-ZB6/mutation 映射与 self-exclusion 三身份证明（上）**

### 1. T-ZB6 扩维与 mutation 映射（全部为测试规格，非已执行）

- **参数维与停靠**：新增 `wake_source ∈ {token, timeout}`（timeout 源 = MockClock 推过 d_b、无站点注入 ⇒ `park_timeout` 纯自然到期、零 token 消费）；新增停靠边 **τ0 = park 返回点**（phase←discharged 落点，先于循环顶复检，SettleGate 形态平移 :295–:362）。探针（cfg(test)，零生产字段）：`discharge_count`（与 `unpark_count` 分账，两者之和 = park 返回总数，账面自检）、`backup_phase` 快照。
- **格账 60 格**：既有 36 格（token 源，e0–e5 六边 × 6 操作）+ timeout 源新增 24 格（τ0 × 6 操作 = 6 + e0/e1/e2 三边 × 6 操作在 timeout 源下重跑 = 18）。e3/e4 不扩并如实注明：timeout 只发生于 H5 睡中（B4），H3 后未进 H5 无超时事件 ⇒ 对 e3/e4 语义不可达。
- **五必选必选用例 T-ZB6-τ1..τ5**：τ0-Register（交错 1）/ τ0-Cancel（交错 2）/ e1·e2-stop/close timeout 源（交错 3）/ e1·e2-新 deadline timeout 源（交错 4）/ τ0·e0 段身份变更（D2 pop 或 E3 提升，交错 5）。每格断言终态码 + 点火 SLO 断言（按 (1/5) T-ZB 统一补注口径）。对 `wake_source=timeout` 格另断言 `discharge_count` 增量=1 且经 τ0/B6；token 源断言由 token 唤醒（不贴 B6 标签）。

| 变异 | 改坏内容 | 停靠/注入 | 预期（变异态） | 断言与红点 |
|---|---|---|---|---|
| **M-ZC-g（新增）** | **discharge 后跳过重检**：timeout 返回后不回 H1/H2，按旧 d_b 直接重睡/复用旧锚 | τ0 停靠；τ0-Register 格注早锚 D | D 不入新臂视图 ⇒ 按 stale 臂睡满 | T-ZB6-τ1：D 迟点火超工程阈值红；`backup_phase` 不离开 discharged/none 循环为辅助判别。与 M-ZC-b（H3 复核失败点携带复用）正交，合取覆盖「错误保留旧 deadline」 |
| τ1（交错 1） | M-ZB-f（register 站点漏唤醒） | e0/τ0 | D 滞留 | 迟点火超工程阈值红 |
| τ2（交错 2） | M-ZC-d（cancel 账本被 gen 吞并，#109 向） | e1/τ0 | 墓碑滞留 | reclaim 后墓碑/驻留计数红（r5.3 §5.4 原样） |
| τ3（交错 3） | M-ZC-e（退出清账不交接 E3） | e1/e2 | C 无限 park | 早锚迟点火红 + INV-BACKUP-COVER 探针红 |
| τ4（交错 4） | M-ZC-a（跳 gen 复核）/ M-ZC-c（吞 token） | e1/e2/τ0 | 旧代数臂提交 / 长睡 | M-ZC-a：`backup_arm_gen` 簿记探针红（诚实注：liveness 被 token 掩护，簿记探针不冒充 liveness 证明）；M-ZC-c：迟点火红 |
| τ5（交错 5） | M-ZC-e（E3 缺席） | τ0/e0 | 幽灵账/无继任 | INV 探针与早锚点火双判别红 |

### 2. self-exclusion 结论与精确边界（裁决 §4.A）

**结论一句话**：在承重义务 R1/R2 与精确豁免边界下，owner、backup、plain worker 三身份的 self-exclusion **全部成立，站点 4 通知义务无需修正**；且 self-exclusion 只是省冗余 token 的优化而非正确性支点——删掉它（对 self 也 unpark）协议照样正确，代价只是 self 下次 park 前多重检一次（≤1 次/事件、无反馈环）。

- **承重义务 R1（禁跨回调沿用旧锚）**：callback 返回后禁止携旧 `d`/`d_b` 直接 park，必经 LP-1 循环顶分派，且进任何 park 前都有晚于本次提交的 State 重读（owner P2′④+⑥′；plain ④；backup P2b④ 或 H1→H2+H3）。既有测试钉：M-Z8b-b / M-ZC-b / M-ZC-g。
- **承重义务 R2（死前必交接）**：L2/L3 panic catch 先执行 P6′①–④（继任/E3/清账并 unpark 承接者）再 return/resume_unwind。测试钉：T-Z8b / M-Z8b-c。
- **豁免面**：仅四站点 Gate CS 内目标 unpark 按 `target_worker_id != self_worker_id` 筛选（`self_worker_id: Option<WorkerId>`：外部线程 `None` 恒不豁免，worker 自带 `Some(w.id)`，O(1) 字段比较）。**绝不豁免**：① `generation++`（站点 CS 无条件执行）；② 身份移交/任命 unpark（E3 对 C 的 unpark、P6′②/D2/P3′④/P2′④ 对继任者 `v` 的 `v.unpark()`）；③ stop 定向 unpark 与 close 广播（均非 producer 站点 self-exclusion 面）。

**实质判据（不以「RUNNING 线程 unpark 冗余」一语带过）**：P 跳过 self-unpark 不丢事件 ⇔ P 不需该 token 发现自己的提交 S。若 P 还会 park：其下次 park 前的 State 快照 R 满足程序序 `S ≺ R` 且同持 State mutex ⇒ R 按 release/acquire 全序**必含 S 的效果**（若 S 随后被并发 cancel 消灭则无须守）⇒ 基于 R 构造的臂对自提交不陈旧，而 P 回调返回后本无基于 S 之前快照的存活睡眠臂。若 P 不再 park（退出/终止/在 tick 内持续 fire 不 park）：self token 无消费者，名下职责由 P6′ 同 CS 移交（unpark 非 self 承接者）或 P5′ 清堆（义务 X）或 C-10 无 worker 态承接。对他人观察者：站点 `gen++` 保证 OK-R（H3 见新 gen/H3 败弃臂重采），非 self 槽 unpark 保证 OK-T。

### 3. LOOP 参与点枚举（现码行号 @05ab7e5 + Z 节点）

现码骨架：`worker_loop` :1246，`loop` 头 :1247 → `stop` :1249（真 return :1252）→ `is_closed` :1254（真 return :1256）→ `reclaim` :1259 → `next_pending_deadline` :1262（:853–:871）→ `match` :1264：到期臂 :1265 走 `catch_unwind(tick)` :1270（Err panics++ :1271 → return :1274；Z 增量为 return 前插 P6′）；定时臂 :1277 在 State 锁 :1287 复检 stop/closed（return :1289）+ 双检 continue（:1294/:1311）→ `wait_timeout` :1320；空堆臂 State 锁 :1326（return :1328 / continue :1333）→ `wait` :1338。
`tick` :730–:751：`loop` :735、now :737、State pop :739–:742、无到期 `return fired` :744、`fire` :747——**tick 内零 park**。`fire` :755：预检墓碑 :757–:759；Every callback `catch_unwind` :790（Err ⇒ panics++ :792 + retire DONE :794，**不 push**）；Ok ⇒ now :799 + `rearm_deadline` :800（:1068–:1077，均**在 push 前**）→ State 锁 :811 → 复核 :812（closed 或非 PENDING 则不 push，retire :816）→ **push :818–:822** → `drop(s)` :823 → 仅剩 `embed_event!`（:828/:834）与 `return true` :835。

push 后尾段 panic 隔离：`embed_event!`（lib.rs:143–:159）调 `emit_embedded_event`，内部 `catch_unwind` 在 **lib.rs:98**，subscriber panic 只增计数不外传 ⇒ 宿主 subscriber panic **不可能**在 push 后 unwind。`heap.push` OOM 为进程 abort（非线程可恢复 unwind）。

| Z LOOP 参与点 | 路径内容 | 进 park 前的 State 重读/闸 |
|---|---|---|
| **LP-1 循环顶分派** | 优先级：`stop/closed → P6′ EXIT` → `timer_owner==self → LP-2` → `backup==Some(self) → LP-4` → `wait_slot.is_some()` → ④ 重检后按 ⑥′/⑥″/⑧ 重决 → fresh publish（LP-3） | 无 LP-1→park 直达；全部经 LP-2/3/4 的 ④ 或 H2 |
| **LP-2 owner（P2′/P3′）** | ④ State CS：`top_ready` ⇒ claim+（表非空则交接 v 并 unpark v）→ callback → 回 LP-1；否则读 `d` → ⑥′ `owner_armed=true` 同 CS 定稿 → ⑧ | ④ 在自 push 后；callback 期间 `owner_armed=false` |
| **LP-3 plain/fresh（P2′）** | ① Gate ② closed/stop ③ `owner` 空则自任 ④ State CS ⑥″ E1（`owner` 非 self 且 `!owner_armed && backup.is_none()` ⇒ `backup=Some(self)`，快径兼 H1）→ ⑧ | ④ 或 E1 后 H2 State 读晚于自 push；plain `park()` 无观察臂 |
| **LP-4 backup（P2b / H1–H5）** | P2b④ ready ⇒ 同 CS `backup=None`+E3 提升 C（unpark C）+claim → callback（以普通 worker 身份）→ 回 LP-1；非 ready ⇒ H1(g0)→H2(d_b)→H3(gen==g0)→H5 | H2 State 读晚于自 push + H3 `gen==g0` 闸；`phase=discharged` 必经 P2b④/H1 重臂 |
| **LP-5 EXIT（P6′）** | owner==self ⇒ P6′② pop v（D2 移交或 v 任命，同 CS `unpark(v)`）或 `timer_owner=None`；backup==self ⇒ P6′③ `backup=None`+E3（unpark C）/摘槽 → `role=Exited` → 终止 | 不再 park；v/C（≠self）已 unpark 且首入口必过 ④ |

---

【(5/5)】**self-exclusion 逐身份/不回 LOOP 路径证明（下）与 A–D 口径收口**

### 1. 三身份逐路径证明（在站点 Gate CS 内按名册字段判身份）

三身份互斥：owner（`timer_owner==Some(self)`，此时 `owner_armed=false`）、backup（`backup==Some(self)`）、plain（两槽均非 self）。身份写点全在 Gate CS（引理 D-串行）。共同路径集 C1–C4（C1 回 LP-2 owner；C2 回 LP-3 plain/fresh；C3 回 LP-4 backup；C4 `tick` :735 内同轮续火暂不回外层 LOOP 但零 park）与退出集 C5/C6/C7（close / stop / L2·L3 panic）。

- **owner 身份（`timer_owner==Some(self)`）**：
  - C1：回 LP-1 → LP-2 ④ State 读（晚于自 push :818）→ ⑥′ 同 CS 定稿新臂后 park；无旧 owner 臂（Busy 期 `owner_armed=false`）。`top_ready` 为真时立即 claim 连火不 park ⇒ self token 纯冗余。
  - C4（续火/紧接着跑下一 callback）期间不 park、`owner_armed=false`；且站点 CS 中 **backup 槽 ≠ self**（若存在）⇒ `unpark(backup)` 不被豁免，备份观察者已醒守 T_next。backup 不存在（余表空）属已披露 L 条件句窗，owner 回 idle 即 ④ 自守。
  - 交接给 `v`：交接 CS 对 `v` 的 `v.unpark()` 属身份移交，不被豁免，`v` 首入口必 ④；self 按新身份走 ④/H2。
  - C5/C6/C7 退出支：见下表 N2/N3/N6/N7（线程不再 park + P5′ 清堆或 P6′ 移交）。**owner self-exclusion 成立。**

- **backup 身份（名册 `backup==Some(self)` 字面情形）**：
  - **Z 主路径事实**：backup 领取任务经 P2b④ 时，已在 claim 前同一 Gate CS 执行 `backup=None` + **E3** 提升余表末位 `C`（C≠self）并 `unpark(C)`，随后「w 以普通 worker 身份执行」callback。故到 :818 push 与站点 4 CS 时 self 名册实为 **plain**，而 backup 槽是 C≠self ⇒ `unpark(C)` 照发，self-exclusion 对 backup 槽**不触发**。
  - **字面 `backup==Some(self)` 情形**（变体或名册未改窗口）：本线程正在跑 callback ⇒ 不在 H5 ⇒ **无正在生效的睡眠臂**。回 LOOP 后走 C2 ④ 或 C3（P2b④ ④ / H1→H2→H3）：H2 State 读晚于自 push（视图含自提交），H3 另有 `gen==g0` 复核且站点 `gen++` 未被豁免 ⇒ 旧 g0 必 R 弃臂。若 C4 在 `tick` 内续火则不 park；若 self 仍在 backup 槽且 `timer_owner=A≠self`，A 槽 unpark 不被豁免。退出支见下表（P6′③ E3 换册 unpark C）。**backup self-exclusion 成立。**

- **plain worker 身份（两槽均非 self）**：
  - **恒等主证明**：站点 CS 的 unpark 目标只读 `timer_owner` 与 `backup` 两字段（O(1)，零遍历）。两字段都 ≠ self ⇒ **加不加 self-exclusion，两路 unpark 判定逐位相同**（两目标本来就不是 self）⇒ 零行为差异。
  - 自身闭环：回 LP-1 经 ④/H2（晚于自 push）决定 claim（ready 不 park）/ E1 / owner 臂 / plain `park()`；plain `park()` **不承载 deadline 观察臂**（INV-BACKUP-COVER 归 owner/backup 两槽）⇒ self 永不需被自己的重臂唤醒。**plain self-exclusion 成立。**

### 2. 「不回 LOOP」与 self 触发路径逐条处置（为何不需要 self-unpark）

| 编号 | 路径与触发锚 | push :818 / 站点 4？ | 去向与是否再 park | 覆盖/义务处置与不需 self-unpark 的理由 |
|---|---|---|---|---|
| **N1** | 用户 callback panic（L1：:790 catch → :792 panics++ → :794 retire DONE） | **否**（panic 分支不重臂） | worker 存活，回 `tick`/LOOP 正常路径 | 未产生新 deadline、无站点 4 事件，self-exclusion 无对象；非「rearm 后旧 arm 未兑付」形态 |
| **N2** | close 先于重臂 State CS（含回调内 self `close()`：:893 closed=true、:896 清堆、:910 唤醒 ⇒ :812 closed 成立） | **否**（:816 retire DONE） | 回 LP-1 见 closed → **P6′ EXIT，不再 park** | 新 deadline 未入堆；close 已清堆使旧义务整体 **X**；close 广播独立不被豁免 |
| **N3** | close 后于 :818 push 的 State CS（站点 4 已执行） | **是** | 回 LP-1 必见 `closed_g`/`closed`（P2′②/H1/P2b② 多闸）→ **EXIT，不再 park** | push 入堆项被 close 在同一 State 锁后于 :896 `mem::take` 清走并 retire CANCELLED（:907）⇒ 义务 **X** 物理消灭 ⇒ 无有效 deadline 可漏，self token 无用 |
| **N6** | stop 本 worker（P4′② 置 `w.stop` + P4′④ 定向 unpark self；现码 Drop :1229–:1232）。:812 不查 `w.stop` 故 push 可发生 | **可能** | self 已持 **stop 自带定向 unpark token**；回 LP-1 第一优先 `stop` → **P6′ EXIT 不再 park**（LP-2/3/4 ② 双检兜底） | ① self 的唤醒由 stop 路径发出，不靠站点 4 self-unpark；② P6′②/③ 同 CS 将 owner/backup 移交 v/C（≠self，其 unpark 不被豁免），承接者醒后 ④/H2 读于 push 后的 State 必见 T_next；③ 若 self 是最后退出 worker ⇒ `timer_owner=None` 无观察者，落入现码 rustdoc :1007–:1008 明文 **C-10 无 worker 态**（注册入堆但不再点火直到新起 worker 或 close；新 worker 首入口 P2③④ 自任并先 ④ 查 State）——合同明示非丢失 |
| **N7** | 框架步 panic（L2 :1270 或 L3 loop-step catch；push 后尾段本身因 lib.rs:98 catch 不含可外传 panic 源，源在后续框架段/LP-1） | 视时点可 **是** | **先 P6′①–④ Gate CS 交接，后 return/resume_unwind，线程终止不再 park**（R2 承重） | P6′ 在退出前同 CS unpark 非 self 承接者 v/C；对已死 handle 的 unpark std 安全但 token 无消费者（U-Z1「unpark 死 handle = token 无害」，仅作辅助说明，非承重依据） |
| **N8** | 越过 catch 的防御不可达态 / handler 二次 panic / `panic=abort` | 视时点 | 进程 abort 终止（或 r5.1 §4.5 已登记防御残余） | 进程消亡无进程内观察合同；r5.1 防御登记已声明构造不可达，与 self-exclusion 正交 |
| **N9** | `tick` 内同轮续火（C4：:747–:749 回 :735 → :737 重读 now → :739–:742 pop → 再 fire，暂不回外层 LOOP） | 每次重臂各自 **是** | `tick` 内**零 park**；:744 无到期返回后必回 LP-1（或转 N2/N6/N7 退出） | 「暂不回 LOOP」≠「带旧臂入睡」：期间本线程从不执行 park ⇒ self token 无消费点；其余观察者由各自非 self unpark/token 覆盖 |

补充 self 触发与边界：
- 回调内 **cancel 本任务**：CAS 使 `state≠PENDING` ⇒ :812 不 push（无重臂事件）；cancel 站点 2 自身通知独立存在（若也豁免 self，cancel 只删 deadline 属早醒安全且本线程仍回 LOOP ④/H2 重读）。
- 回调内**重入 register/cancel**：若统一用 `self_worker_id` 做豁免，重入期间本线程在外层 callback 内（RUNNING 不 park），返回外层后仍走 C1–C7 ⇒ 同一证明覆盖；若不豁免，仅多 1 枚 sticky token ⇒ 下次 park 早醒一次重采（安全向）。两种实现均安全。
- `rearm_deadline` 立即到期边界（period=0 退化 `now+period`）：push 后条目可能 `deadline≤now` 立即 ready ⇒ self 回 LP-1 ④ `top_ready` 立即 claim 不 park，其他观察者 ④/H2 亦立判 ready，无需周期臂。

### 3. 站点 4 通知义务终稿与证伪条件

```text
站点 4（Every 重臂 push :818 提交并释放 State 锁之后）：
  Gate CS {
      generation += 1;                                  // 无条件，绝不豁免
      if timer_owner 有值且 id != self_worker_id：unpark(timer_owner)
      if backup.is_some() 且 backup.id != self_worker_id：unpark(backup)
  }
  // E3 对 C 的 unpark 与交接对 v 的 unpark 独立于站点判定，全部照常
```
**证伪条件（任一成立 ⇒ self-exclusion 在该实现下不成立，必须撤回自豁免或先修结构）**：① callback 返回后携旧 `d`/`d_b` 不重读 ④/H2 直接 park（R1 破，M-ZC-b/M-Z8b-b/M-ZC-g 红线）；② 把豁免扩大到 `generation++` 或扩大到 E3/交接任命 unpark（豁免边界被破）；③ L2/L3 panic handler 漏 P6′ 死前交接（R2 破，M-Z8b-c/T-Z8b 红线）。

### 4. 裁决 §4 A–D 落点汇总与 UNVERIFIED 保持

| 项 | 落点与结论 | 口径状态 |
|---|---|---|
| **A** | 空堆周期哨兵常量删除维持（r5.3 §1.4 删除清单）；站点 4 保留；self-exclusion 三身份证明 = 本帖 (4/5) §2–3 + (5/5) §1–3（三身份全成立，站点 4 义务无需修正，R1/R2 承重前提与豁免边界已明文） | 控制流证明供审计独立攻击；未新增已执行测试声明 |
| **B** | 生命周期语义已补入算法与矩阵（非只补术语）：三相定义/判定式替换、H1–H5 `[+]` 内嵌注记与 H0 前置不变式见 (2/5) §1–2；Gate 身份定向论证见 (2/5) §3；B2/B3/B4→B6 逐格映射见 (2/5) §4；B6 入矩阵（20→24）+ 五交错见 (3/5)；T-ZB6 扩维见 (4/5) §1 | 已内嵌；测试规格未执行 |
| **C** | ① 四站点 ≤2 定向 unpark + worker self-exclusion + close 广播独立记账 = **设计目标，非已证明**（self-exclusion 证明成立 ≠ 双醒已实测）。② **#109 `cancel_epoch` 独立性保持**：`epoch++` 仍在 CAS 赢家锁外（:1125 形态），Gate `generation` 为独立 mutex 内计数器；reclaim 触发只读 `cancel_epoch−scanned_epoch`（:934–:937）不读 gen ⇒ 判别变异 M-ZC-d（吞并 epoch）保留钉账本轴。③ **W-obs/W-duo 仅为条件性 protocol_work_bound**（前提：锁最终授予、线程最终调度；显式排除 mutex 等待、OS 调度延迟、Clock 采样与 callback 时长——均无墙钟界限）。④ **实测分布禁预写 PASS**：observed_wall_clock_overshoot 按合同④与 r5.3 §3.4 格式出具，SLO 只是工程阈值非 park 理论保证，实现方不预标 PASS，判读归审计方 | 设计目标/条件模型口径保持；实测 UNVERIFIED |
| **D** | T-ZB2a/2b 拆分保持；M-ZC-a 诚实注保持（liveness 被 token 掩护，簿记探针不冒充功能性证明）；T-ZB6 60 格与 M-ZC-g 均为**规格 ≠ 通过**。**六项 UNVERIFIED 保持**：**U-ZB2**（overshoot 实测分布）、**U-ZB3**（停靠间指令级交错置信度/loom 缺位）、**U-ZB4**（停靠 flake 率/CI 压力窗）、**U-ZB5**（W 极大双醒热点增量）、**U-ZB6**（空堆零周期醒 + 转非空通知压力稳定性）、**U-ZC-1**（rearm 站点尾延迟/吞吐增量）全部维持 **UNVERIFIED**。任何测试绿或 CI 绿不得改标 PASS；PASS/FAIL 归审计方按交付清单独立出具 | 规格 ≠ 通过；六项零静默升级 |
