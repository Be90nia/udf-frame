# Z r5.3 修订稿（五项裁决兑付）——交付 issue 版

【(1/7)】**总述与对照索引**

**票**：#337 · 候选 Z r5.3 修订 · 纯设计文档。零产品码 / 零采数 / 零 benchmark；#52 与 #109 冻结正文不动；r5.1/r5.2 已验收章节历史编号原样保留，修订处标「r5.3 修订」。
**承兑**：维护者两轮裁决（comment 7941539725 D-Z5.2-1～4 + comment 7942364423 五项硬性修订），逐字执行。五项→本稿切分：①空堆规则重定与发布路径穷举→(2/7)；②generation handshake 规范算法→(3/7)；③及时性口径降格→(4/7)；④双醒状态矩阵与竞态证明→(5/7)；⑤测试/mutation 验收口径→(6/7)；UNVERIFIED 与配套修订要点→(7/7)。
**现码锚**（std-ext/src/scheduler.rs @ 881645e；产品面自 aedab60 零变更，行号实测）：register push :708 / 通知 :718；Every 重臂复核 :812 / push :818 / **无通知注释 :822-823**；claim pop :742；next_pending_deadline :854（墓碑 SeqCst 判定 :858-861）；cancel CAS→epoch++ :1125→通知 :1127；reclaim :930-976；close :887/:910；stop :1215-1232；SettleGate :295-362；join 重抛 :1202-1205。
**承重原语（r5.1 内联）**：Wake Gate（专用 mutex，保护 generation/timer_owner/backup/waiters/closed_g；锁序仅 Gate→State）；sticky token（unpark 先于 park ⇒ park 立即返回）；INV-OWNER（至多一 owner，任命/转移全在 Gate 内）；交接规则（owner 领取时表非空 ⇒ 先交接再执行，M-Z9/T-Z4 钉）；E1/E2/E3/D1/D2/D3 账目点（r5.2 定义原样）。
**新词汇表**（r5.3）：protocol_work_bound（协议工作量模型：步骤数/锁获取次数/堆操作复杂度 + 成立前提 + 显式排除项；owner 侧实例 W-obs，backup 侧实例 W-duo）；observed_wall_clock_overshoot（实测分布：p50/p95/p99/p99.9/max/N/分层/平台）。

【(2/7)】**空堆规则重定与发布路径穷举（裁决 ①）**

新臂规则（backup 臂；handshake 见 (3/7)）：
- **R1** 有最近有效 deadline ⇒ `park_timeout(max(0, deadline − now))`；饱和 0 = 已过期 ⇒ 立即醒重检。
- **R2** 空堆（next_pending_deadline()=None）⇒ **无限 park()**，正确性依赖 sticky unpark 与 R3 通知完备。空堆没有待观察 deadline，无须周期醒检。
- **R3** 任何能使有效 deadline 从无到有的**成功发布路径**，必须经 producer 通知协议（Gate CS：generation++ → unpark(owner) → unpark(backup)）唤醒当前 owner 与存在的 backup。
- **R4** 若发现漏通知路径 ⇒ 修复发布路径；**禁止恢复周期轮询**。

r5.3 修订：r5.2 空堆有界哨兵常量及其配套臂规则、哨兵测试断言、prereg 档位采集与冻结项**整体废除**（删除落点以章节号指认：z-r52-design §R5.2.0.2/P2b 空堆节拍段/T-ZB2(iii)/U-ZB1/U-ZB6；z-r52-prereg M-R52-1 三档/FP-R52-1；contract-amendment 修订 1-3 条目④⑤；for-issue 对应行）。

**发布路径穷举表**（R3 完备性；堆条目唯一创建原语 = heap.push，全库检索恰两处 :708/:818；reclaim 重建为 kept⊆原堆整体替换，非新增；cfg(test) 直推不在合同面）：

| 路径 | 空堆→非空？ | 通知点 | 判定 |
|---|---|---|---|
| register 成功（:564→:672→push :708） | **是** | unlock 后 :718 ⇒ Z 站点 1 | ✔ 覆盖 |
| register 失败（Full :700-704 / Err(Closed)） | 否（无堆变更） | — | 无义务 |
| **Every 重臂**（回调后复核 :812 → push :818） | **是（条件性：回调窗内堆可空）** | **无通知（:822-823 现码注释「不 notify」）** | ✘ **漏通知路径 ⇒ 修复** |
| reclaim>0（:930-976） | 否（墓碑口径有效性集不变） | :976（reclaimed>0） | ✔ 非空堆→非空；站点 3 保留为锚传播冗余 |
| cancel 赢家 / TaskHandle::drop（CAS/epoch++/：1127） | 否（只消灭 deadline） | :1127 | 无 R3 义务；锚变化传播归裁决 ④ |
| stop / WorkerHandle::drop（:1215-1232） | 否 | :1232 定向 | 无义务 |
| close（:887/:910） | 义务消灭 | 广播 | 无义务（此后 register Err(Closed)、重臂复核 :812 摘除） |

完备性：有效 deadline 从无到有 ⇔ 新 PENDING push 且此前口径为 None；push 站点穷尽 {:708,:818}；条目复活不存在（状态机单向，#58/#109）⇒ 漏通知路径恰一条。

**P-B 漏通知的成立与修复**：现码「不 notify」在现架构成立——每个空闲 worker 自主算锚（去中心观测），重臂线程回循环即自观察。Z 集中观察（owner+backup 恰两观察者）下失效：重臂线程回调后可能只是 plain waiter（owner Busy ∧ backup 已在 ⇒ E1 不触发），而 backup 若恰在堆空窗内武装（R2 ⇒ ∞ park）则睡到无限期——新 deadline 无人观察，直到 owner callback 返回才被 ④ 兜住（无界窗；r5.2 周期哨兵曾掩盖，废除后暴露）。
**修复（文档层）**：producer 通知站点三 → 四：register :718 / **Every 重臂 :818** / cancel 赢家 :1127 / reclaim>0 :976；四站点同构（Gate CS：gen++ + ≤2 定向 unpark），worker 侧站点（reclaim/重臂）加 self-exclusion（producer 自身为目标则跳过该路）。额度每站点 ≤2 不变；close 广播单独记账。成本披露：每次 Every fire +1 Gate CS + ≤2 unpark（回调主导路径）；#52 Cancel 合同零触碰；尾延迟增量未测 ⇒ U-ZC-1（UNVERIFIED）。

【(3/7)】**generation handshake 规范算法（裁决 ②；r5.2 「Gate⊃S 嵌套读堆」臂取样废除，改全程无嵌套五步）**

```text
H1 [Gate 单锁→释放] 复核 ¬closed_g ∧ ¬w.stop ∧ backup==Some(w.id)；g0 ← generation；任一败 → 回循环顶分派
H2 [State 单锁→释放] d_b ← next_pending_deadline()（跳墓碑 :854 形态；取消可见性 = SeqCst tombstone 判定 :858-861）
    d_b==None ⇒ 空堆臂变体：H5 用 park()（R2）
H3 [Gate 单锁] 复核 ¬closed ∧ ¬stop ∧ backup==Some(w.id) ∧ generation==g0
    任一败 → unlock → 弃 d_b（不得携带复用）→ 回 H1
    全部成立 ⇒ **arm 提交**（线性化点 = 本 Gate CS 出口）→ unlock
H4 [零锁] now_s ← Clock.sample()（C-12：Clock 禁入调度器锁）；timeout ← d_b.saturating_sub(now_s)
H5 [零锁] park_timeout(timeout) / 空堆变体 park()——sticky token 唯一消费点
醒后 → 循环顶分派 → P2b④（既有 Gate⊃S 白名单方向）：ready ⇒ 清账+E3+claim；否则 ⇒ 回 H1 重臂
```

初选快径：E1 当选发生在 P2′⑥″ Gate CS 内 ⇒ 选举 CS 兼作 H1（g0 同 CS 读取），随后释放进 H2——五步语义不变。锁序：H1–H5 顺序两段获取、零嵌套（「严禁持 State 等 Gate」构造性满足）；唯一保留嵌套 = 醒后 P2b④ 既有 Gate⊃S 方向。

**线性化**：LP-H1 身份/代快照；LP-H2 = d_b 采样（State 读集快照）；**LP-COMMIT = H3 CS 出口**（以「gen==g0 ∧ 身份在 ∧ 未关闸」一致视图武装）；LP-PARK 臂生效。单调性：generation 严格递增、只在四站点 Gate CS 写 ⇒ H3 读得 g0 ⇒ 一切先于 H3 的失效未发生；一切后于 H3 的失效必在更晚 Gate CS bump gen 并同 CS unpark(backup)（backup 身份仍在时；身份变更者自担同 CS 承接）——二支穷尽，无「失效已发生而臂既不新鲜也未被打断」状态。

**「arm 已提交」唯一定义（裁决二选一，选 (b) 零新增字段）**：`COMMITTED(w,g0)` ≡ w 曾在持 Gate 的 H3 CS 内验证四条件并已离开，且此后未消费 token。当前有效性由「Gate 瞬时读 + token 语义」唯一判定：失效原因穷尽二类——身份/关闸类（写点穷尽 = {E3,D1,D2,D3,P4′③}，全在 Gate CS，同 CS 承接 ⇒ Gate 瞬时读可判定）；producer 类（写点穷尽 = 四站点 gen++，每写同 CS unpark(backup) ⇒ 失效必以 token 送达，消费即醒脱离 armed 态）。方案 (a)（独立 armed 标志绑定身份+g0）被拒：producer 通知从不读它（通知资格 = backup.is_some()），零消费者簿记却给五个身份变更点各加清账义务——记入 DAR 被否决备选。

**通知资格（H1–H5 各阶段 producer 为何仍正确）**：producer 只读 Gate 瞬时事实（timer_owner.is_some / backup.is_some），从不读握手相位。逐阶段：H1/H2 阶段遇 producer 先行 ⇒ H3 读得新 gen ⇒ 弃臂重采（R）；遇后行 ⇒ 提交后 token 必达（T）。H3 在 Gate 内与站点 CS 互斥串行：站点先 ⇒ R；H3 先 ⇒ 站点 CS 内 backup.is_some() 为真 ⇒ unpark 必达（T；中间有身份变更 CS 则承接已完成，C）。H4/H5 ⇒ token 随站点 CS 送达 ⇒ park 立即返回（T）。每阶段结局 ∈ {R 弃臂重采, T token 重采, C 同 CS 承接} ⇒ 闭合。

**步骤 5 论证（Gate 释放→park 无 token 消费中间路径）**：窗口执行集白名单 = {Clock.sample（无同步无锁无 park）, saturating_sub（纯算术，栈上 Instant/Duration，零分配零用户代码）} ⇒ 窗内无任何阻塞原语 ⇒ token 不可能被提前消费；park(_timeout) 为唯一消费者，sticky 语义先置后睡必立即返回。stop/close 落窗：unpark 置 token ⇒ 醒 ⇒ 循环顶 stop/closed 最优先 ⇒ EXIT。机械闸：白名单 grep 闸（窗内禁 park(/recv/lock(/分配符号）+ M-ZC-c 停靠动态判别。内存序：M-R53-1 generation=Gate mutex 内普通 u64；M-R53-2 H2 task.state=SeqCst（现码形态）；M-R53-4 采样双锁外且在 COMMIT 后；M-R53-5 站点 CS 内 gen 先 unpark 后（拆序即 M-ZC-d 变异面）。owner 侧臂不变（r5.1 §4.1 四落点原样，owner 每轮同 CS 完成重检+臂定稿）。

【(4/7)】**及时性口径降格（裁决 ③）——本节含被废术语原文引用（降格说明区），其余各节零残留**

Gate mutex、State mutex 获取时长与 OS 调度延迟均无天然有限的墙钟最坏界限 ⇒ 一切「协议界=墙钟及时性承诺」写法废除。映射（原文照录仅此表）：B_duo（backup 路径观察上界）→ protocol_work_bound/W-duo；B_obs（owner 继任界）→ protocol_work_bound/W-obs；「overshoot ≤ ρ+…」类断言 → observed_wall_clock_overshoot 实测分布；测试「界内点火」口径 → 「工程测试阈值内点火（SLO 断言）」。

**合同句（两句式，裁决原文口径；替代 contract-amendment 修订 1-3 全部五条目）**：
> ① backup 的 park 不会跨过其采样到的最近有效 deadline（臂值 = max(0, d_b−now) 有界 park_timeout；空堆 = 无限 park，依赖 sticky 唤醒与四站点通知完备）；
> ② producer 锚变化会通过 generation 递增 + sticky unpark 使旧臂失效（强制重采样）。
> 本合同**不是**「所有环境下任务必在某固定微秒数内执行」。Scheduler 现有 API 无硬实时承诺，本方案不新增；未来需要硬实时语义另立设计。及时性验收 = 可验证协议性质（①②）+ 实测 SLO。劳动力可用性披露（继承 r5.1 §5）：全部非 owner worker 忙 ⇒ 执行延迟 ≤ 剩余 callback 时长（显式申报，非协议缺口）。

**W-obs（owner/继任路径协议步）**：token 臂醒 ×1（sticky 立即返回）+ Gate 获取 ×1（现持有者 CS=O(1) 白名单原语步）+ State 获取 ×1（持锁段零用户代码 :419-422 纪律）+ 墓碑跳过（每墓碑 lock+pop O(log n)，摊销 O(1)/墓碑 :854 形态）+ claim pop O(log n)（:742 形态）+ 交接链 episodes ≤ min(|ready|,|waiters|)+owner 自排空段（每 episode = Gate+State+claim+≤1 unpark+callback 时长）。
**W-duo（backup 路径，r5.3 版）**：token 臂醒 ×1 + Gate ×2（H1+H3；初选快径记 ×1）+ State ×1（H2 无嵌套）+ 墓碑跳过+claim 同 W-obs + E3 提升增量（+token 醒 ×1 +Gate ×1）+ **无交接链项**。
**成立前提（两路径同）**：每次锁获取最终被授予；线程最终被调度。**显式排除（无墙钟界限，不入模型）**：mutex 等待时长；OS 调度延迟；Clock 采样实现时长；callback 时长（归劳动力披露）。

**observed_wall_clock_overshoot 报告规格**：每（平台/OS × 负载分层 × 场景层 s1 owner 武装/s2 backup 领取 10ms/100ms 档/s3 锚传播含站点 4）单元报告 **p50/p95/p99/p99.9/max/N/分层标签/平台**；max 一律标注「观测极值，非数学最坏界限」；s2 有效性闸 = 工程阈值（FP-R52-2 改版 = SLO 安全系数 × W-duo 先验）且对 Y 同层非劣；统计纪律继承 r4 §6。

**引理 H-Z 降格重写（H-Z-r53；r5.1 §4.5a 历史编号保留）**：τ 为任一 owner 转移线性化点（P2③ 自任/P3④ 链交接/P6② 退位继任，覆盖 stop/自然退出/panic），若 τ 时堆内存在 PENDING ∧ deadline≤now(τ) 的 e，则 e 点火所需协议步序列 = W-obs，每步有界工作量、序列确定。**模型承诺到此为止**：墙钟及时性不在承诺范围，实测归 observed 分布（U-Z2/U-Z3，UNVERIFIED 保持）。「接管即检查」不变：继任者首入口必经 P2④ 先于任何 park，「任命→直接 park」仍为禁止形态。应用段（T-Z8/T-Z8b/T-Z11）断言口径改「工程测试阈值内点火」，构造与 mutation 判据零改动（M-Z8b-b 红 = 协议步缺失，非时延越限）。
**逐处修正**：r5.2/r5.1/contract-amendment/prereg/for-issue 全部相关站点已列修订落点索引（工作稿 3/5 §3.7，含每处原文摘录与替代文本；测试超时一律改标工程测试阈值/SLO；rustdoc 义务改「两句式合同 + W 模型存在性 + 空堆无限 park + 四站点通知」披露）。

【(5/7)】**双醒状态矩阵与并发竞态证明（裁决 ④）**

**四轴**：owner ∈ {O1 空缺, O2 armed, O3 busy, O4 臂握手窗（⑥′ 提交后未 park 的 r→p 窗）}；backup ∈ {B1 absent, B2 present-unarmed（当选 H1/H2 中）, B3 已提交未睡, B4 armed（含空堆 ∞ park）, B5 exiting-or-handoff}；scheduler ∈ {S1 open, S2 stop 已线性化, S3 close 已线性化}；producer 相位 ∈ {PR0 State 提交前, PR1 提交后 gen 前, PR2 gen 后 unpark 前（同 Gate CS）, PR3 unpark 后}——相位对四站点统一（定理 P-uni：PR2/PR3 对 Gate 外不可区分；PR1 结论仅依赖视图新旧与 token 在途）。

**全序图**：Cancel：TaskCell CAS(SeqCst 锁外) → cancel_epoch++(SeqCst 锁外 :1125 形态) → Gate{gen++ → unpark(owner*) → unpark(backup*)}；Register：State{push :708} → Gate{同构}；Rearm：State{复核 :812 → push :818} → Gate{同构，self-exclusion}；Reclaim：State{快照+重建} → Gate{同构}（* = 存在且 ≠ producer）。Observer：H1→H2→H3→H4→H5；Wake：token → 循环顶（stop/closed 最优先）→ P2b④。锁序：producer 全部「State 释放后才取 Gate」；观察者 claim/E3 = 既有 Gate⊃S 方向；握手零嵌套。

**结局代码**：A 覆盖成立 / T token 强制重采 / R 复核弃臂重采 / C 同 CS 承接 / B′ 有界转换义务 / L 条件句（全忙劳动力披露）/ X 义务消灭 / S stop 定向承接。

**20 实格 × 4 相位（S1；40×4 由 OV 规则逐格展开）**：
- OV-S2：S2 格 = 同 S1 结论 + （覆盖持有者=stop 目标 ⇒ P6′② 继任 pop（D2 移交/plain 保留）或 E3 同 CS 承接）；owner 不中断。OV-S3：一律 X（义务消灭；退出保证 r5.1 面不变；close 后四站点无新义务）。

| O\B | B1 | B2 | B3 | B4 | B5 |
|---|---|---|---|---|---|
| O1 | PR0/1: L∨B′（回归 worker 循环顶自任）；PR2/3 同 | INV-BACKUP 不可达 | 同左 | 同左 | 同左 |
| O2 | PR0: A；PR1: T-待达；PR2/3: T | 不可达（D1 同 CS 清账；冗余醒 ≤1/episode 披露） | 同左 | 同左 | 瞬态→C（armed ⇒ 只清账） |
| O3 | PR0/1: L∨B′（E1 窗）；PR2/3: owner token 置位 ⇒ 返回即重采 | PR0: B′；PR1: R∨T-待达；PR2/3: T∨R | PR0: B′；PR1: T-待达；PR2/3: T | **PR0: A**（主覆盖格；到期 ⇒ P2b④ claim）；PR1: A∨T-待达；PR2/3: T | PR0: C；PR1-3: C∨T |
| O4 | PR0: B′-owner（r5.1 §4.1）；PR1: T-待达；PR2/3: T | 不可达 | 同左 | 同左 | 同左 |

不可达格依据：INV-BACKUP + 引理 D-串行 + D1 同 CS 清账，任意交错前缀成立。

**记账**：register/rearm/cancel/reclaim 每站点 ≤2 定向 unpark（worker 侧 self-exclusion）；stop 定向 ×1（非 producer 额度）；**close 广播单独记账，不入额度**。无 worker 遍历（目标 = Gate 两字段 O(1) 读）；「正处于 arm handshake」不进站点判定（判定面零扩张）；唤醒不触发新站点事件 ⇒ 无自激反馈环。

**五点名场景**：
1. **Cancel CAS 前后读 State**：(a) CAS 先于 H2：SeqCst + mutex 全序 ⇒ 墓碑判定必见 ⇒ d_b 跳过 ⇒ A；(b) CAS 后于 H2：臂含将取消条目 ⇒ 早醒方向安全（cancel 只消灭 deadline）+ 站点 gen/unpark 必触发 R/T。CAS→gen++ 窗内 backup 要么读新要么被 token 打断。#109 账本独立：epoch++ 仍在 CAS 后锁外（:1125 原样），reclaim 触发只认 cancel_epoch−scanned_epoch ⇒ Gate generation 不污染（M-ZC-d 钉）。
2. **Cancel 已 CAS 未更 gen，backup 完成 H3 并准备 park**：CAS(t1)→H3 过(t2)→park(t3)→epoch++(t4)→Gate{gen++,unpark}(t5)：t2 读得 g0 ⇒ 站点 CS 未跑 ⇒ 提交有效；t5 token 必达（producer 程序序，Gate CS 无等待点）⇒ 醒/立即返回 ⇒ 重采见墓碑跳过。不变式 M-R53-5（unpark 紧随 gen++ 同 CS）⇒ 存活窗 ⊆(t2,t5) 且零丢失。红点：M-ZC-c/M-ZC-d。
3. **Register 与 Cancel 并发且 reclaim 次序相反**（State 提交序 ≠ gen 序）：臂先于两 gen ⇒ 两 token 依次重采；臂介于两 gen ⇒ H3 在后 gen 前则 token 打断（T）、在后则读得新 gen 弃臂（R，回 H2 必见已提交 push）；臂后于两 gen ⇒ H2 视图已含全部 ⇒ A。d_b 由 State 互斥单值快照 ⇒ 交错序无歧义。每站点失效独立满足 fresh-or-token，多站点复合不破坏。
4. **backup 双醒期间 stop/退出/接管**：stop 已线性化 ⇒ 醒见信标 EXIT，职责由 P4′③/P6′③ 之一同 CS E3 完成（两 Gate CS 串行，恰一者清账，无双清/双选）；handshake 中被 stop ⇒ token 提前醒 ⇒ 复核见 stop ⇒ EXIT 无悬挂；接管（P6′② pop 命中 backup）⇒ D2 单 CS 身份移交 ⇒ 睡者被继任 unpark 醒走 owner 分派、握手中者 H3 见身份变弃臂走 owner 分派，无双重身份窗；claim 竞争由 State 互斥串行、输者重检收敛。
5. **close 并发**：P5′ Gate CS（closed_g=true+广播清账含 backup）串行于全部身份 CS；已提交臂被广播醒 ⇒ EXIT；握手各阶段复核见 closed ⇒ EXIT；close 后 register Err(Closed)/重臂复核摘除/reclaim 无墓碑/cancel 无观察义务。stop/closed 循环顶同优先级，先线性化者定退出原因。
**披露残余**：producer「State 提交→Gate CS」间线程死亡（框架 bug 级）⇒ token 不达——现码同窗存在（push→:718 间），非新增暴露面；停靠面钉两段间零可 panic 原语；指令级语义归 U-ZB3（UNVERIFIED）。

【(6/7)】**测试与 mutation 验收口径（裁决 ⑤）**

时间断言一律「工程测试阈值/SLO」（构造与 mutation 判据零改动的继承行：T-ZB1/T-ZB3/T-ZB4/T-ZB5 及 r5.1 T-Z8/T-Z8b/T-Z11/T-Z12）。

**T-ZB2 拆分重写（空堆两态分开测试）**：
- **T-ZB2a 空堆长期静止零周期醒**：owner busy 持住（callback_gate）；B 当选 backup、H2 读得 None ⇒ ∞ park（park_state 探针=睡）；固定墙钟窗 W（SystemClock）。断言：窗内 unpark_count 增量 == 0 ∧ B.park_state==睡 ∧ armed_count ≤1。红点：任何周期臂回归 → wake≥1 红；M-ZB-h 双选举 → armed 探针红。
- **T-ZB2b 空堆转非空通知触发重采样**（两子场景）：(i) register 站点：同基态中途注册 D；(ii) rearm 站点判别场景：B 领取到期 Every 任务（E3 提升 C，C 于 H2 读得 None ⇒ ∞ park），B 回调返回重臂 push。断言：C 醒→重臂→D/T@next 在 [deadline, deadline+工程阈值] 点火；owner 全程未返回；armed_count ≤1。红点：M-ZC-f（站点 4 漏唤醒）→ (ii) 滞留至 owner 返回；M-ZB-a/M-ZB-f → (i)。

**边注入点表**（每步前后 × 六操作；CS 内注入不可行，注入恒在 CS 出口边；SettleGate 形态 :295-362 平移，h1-h4_dock + backup_arm_gen/park_state 探针）：e0 循环顶前 / e1 H1 后 / e2 H2 后 / e3 H3 提交后 / e4 H4 后 park 前 / e5 醒后循环顶 × {Register, Cancel, Reclaim, **Rearm（新增列，站点 4 判别义务）**, stop, close}。每格预期结局引用 (5/7) 矩阵格；例：e4×Register = token 保持至 H5 ⇒ 立即重采（M-ZC-c 红点边）；e2×stop = 复核见 stop ⇒ EXIT；e5×Reclaim = 重臂同值。36 格参数化套件 = T-ZB6，CI 压力循环承 U-ZB4。

**M-ZC 变异族（六类；停靠点+预期状态+断言+红点）**：
- **M-ZC-a 跳过 generation 复核**：h2_dock 停 B、e2 注 register(早锚)、放行 ⇒ 提交携旧 d_b 而 gen 已进 ⇒ `backup_arm_gen` 探针 < 事件后 generation → 红。诚实注：liveness 轴被 token 掩护（早醒安全向）⇒ 判别力在簿记轴——即 (5/7) PR1 格分析所依赖前提。
- **M-ZC-b 错误保留旧 deadline**（复核败不弃、携带复用跳 H2）：h3_dock + 注 register(D 早于 d_b) ⇒ D 无臂守 → 迟点火超工程阈值红 + 醒计数异常放大。
- **M-ZC-c arm 提交后吞 sticky token**（H3-H5 间插中间 park）：h4_dock + e4 注 register ⇒ token 被吞 ⇒ 旧臂长睡 ⇒ D 迟点火红（liveness 直判）；§白名单 grep 闸为静态伴生闸。
- **M-ZC-d Cancel CAS 与 generation 断链**：cancel 站点以 gen++ 吞并 epoch++ ⇒ reclaim 触发恒假 ⇒ 墓碑滞留 ⇒ :1573/:1596/:1488 形态断言红（账本轴直判）。「仅删 gen++ 保留 epoch++」向被 token 掩护 ⇒ 非判别变异登记不采（对应裁决「#109 取消账本不能被 Gate generation 机制破坏」）。
- **M-ZC-e backup 退出未交接**（P4′③/P6′③ 跳过 E3）：backup_reelect_dock + stop(B) ⇒ C 保持 plain ∞ park ⇒ 早锚迟点火红（liveness）+ INV-BACKUP-COVER 探针红（invariant）双判别。
- **M-ZC-f producer 漏唤醒 backup**（站点 4 ⑤′ 缺席）：T-ZB2b(ii) 构造 ⇒ T@next 滞留至 owner 返回红；register/cancel 站点对应 = M-ZB-f（既有正交保留）。
M-ZB-a..h 全保留；M-ZC 钉 handshake 代数轴与站点 4/交接轴，两族合取覆盖裁决六类+既有八类。结构性变异如实登记（锁序归 r5.1 附录 C；Gate 白名单违规 = grep 闸含新窗）。

【(7/7)】**UNVERIFIED、配套修订要点与残留声明**

**UNVERIFIED 登记簿（r5.3；一律视为未通过项，零静默升级；不因 CI 通过改标 PASS）**：U-ZB1 已删除（随空堆臂规则整体废除，无替代项）；U-ZB2 observed_wall_clock_overshoot 分布（含 ρ 采样延迟）——UNVERIFIED（U-Z2/U-Z3 同池，r5 采集解锁）；U-ZB3 停靠钩间指令级交错置信度（loom 缺位，案例表为终态口径永久有效）——UNVERIFIED；U-ZB4 停靠 flake 率——UNVERIFIED；U-ZB5 W 极大双醒热点——UNVERIFIED；U-ZB6 空堆长跑零周期醒+转非空通知重采稳定性（T-ZB2a/2b 压力面）——UNVERIFIED（改写）；U-ZC-1 rearm 站点尾延迟/吞吐增量——UNVERIFIED（新增）。PASS/FAIL 判定归审计方。

**prereg 增补修订要点**（本体不改，r5 冻结并入）：M-R52-1 判据改「零周期醒密度」（>0 即红），删三档采集（面积 4 短窗），FP-R52-1 删除；M-R52-2 站点枚举 +rearm（≤2 不变）；M-R52-3 闸改工程阈值 + 报告格式扩 p99.9/max/N/平台，s3 含站点 4；M-R52-4 面扩四站点尾延迟（非劣门 D-Z2 不变）；FP-R52-2 改版 = SLO 安全系数（非界限兑现）；U-ZC-1 新增。
**合同/DAR 修订要点**（草案待维护者确认，冻结正文不动）：#52 overshoot 条目改两句式合同（(4/7)）；观察者集合句改「协议性质 + 劳动力披露」；rustdoc 义务改两句式合同+W 模型+空堆无限 park+四站点披露；DAR 被否决备选③（周期哨兵）否决理由升级为维护者裁决、后果负行改站点 4 增量、重审触发 = SLO 越限或 idle 预算越限；#109 修订草案增补「Gate ≠ State 锁；cancel_epoch 与 Gate generation 独立计数，reclaim 触发判定只认 cancel_epoch（M-ZC-d 钉）」。

**残留声明**：空堆哨兵常量概念全文零引用（删除落点以章节号指认）；被废及时性术语仅存于 (4/7) 降格说明映射表；全文检索残留清单与现码锚抽检证据见交付回执（工作稿区 verify/2026-12-22-wake-design/，SHA256SUMS-r53 附）。
