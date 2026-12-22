# Z r5.3 修订 5/5：测试与 mutation 验收口径（第三轮 §5 兑付）

**票**：#337 · 候选 Z r5.3 修订 · 纯设计文档 · 零产品码（测试基建全部 cfg(test)，生产构建零残留）
**裁决锚**：comment 7942364423 §5 逐字执行；时间断言口径遵修订稿 3/5 §3.6（一律「工程测试阈值/SLO」）。
**编号纪律**：T-ZB1/T-ZB3/T-ZB4/T-ZB5 构造与 mutation 判据零改动（仅断言口径换 SLO）；T-ZB2 按裁决拆分重写；新增 T-ZB6 套件与 M-ZC 变异族。

---

## §5.1 handshake 边注入点表（每步前后 × 六操作）

停靠 = SettleGate 形态平移（:295-362 先例）。CS **内部**注入不可行（mutex 原子性）——注入点恒为 CS 边界；「每步前后」由相邻 CS 出口边覆盖。边定义：`e0` 循环顶入 H1 前；`e1` H1 释放后；`e2` H2 释放后（= H3 前）；`e3` H3 提交释放后（= H4 前）；`e4` H4 后 park 前（= H5 前）；`e5` 醒后循环顶。操作：Register / Cancel / Reclaim / **Rearm（r5.3 站点 4，超出裁决五操作的新增列——新站点必须同样被注入）** / stop / close。

| 边＼操作 | Register | Cancel | Reclaim | Rearm | stop | close |
|---|---|---|---|---|---|---|
| e0 | PR0 格（§4.3） | PR0 | PR0 | PR0 | S→目标承接 | X |
| e1 | B2 格 PR1：R/T | R/T（早醒安全向） | 锚不变：B′ 照常 | B2 格 PR1：R/T | S | X |
| e2 | R（未过 H3）/ T-待达（已过） | R / 早醒安全 | 无效（d_b 口径含跳墓碑） | R / T-待达 | S（复核见 stop） | X（复核见 closed） |
| e3 | T-待达 → 醒重采 | T（token 同 CS 必达） | 无影响（A 保持） | T-待达 | T → 醒见 stop → EXIT | T → 醒见 closed → EXIT |
| e4 | token 保持至 H5 ⇒ 立即重采（M-ZC-c 红点边） | 同左 | A 保持 | 同左 | token ⇒ 醒 ⇒ EXIT | token ⇒ 醒 ⇒ EXIT |
| e5 | 新鲜重臂/领取 | 重臂 next | 重臂同值 | 重臂 next | EXIT 已定 | EXIT 已定 |

每格预期结局与 §4.3 矩阵/场景证明一一对应；UNVERIFIED：停靠钩间指令级交错不可穷举（U-ZB3 保持，案例表为终态口径）。

## §5.2 T-ZB2 拆分重写（裁决「空堆无限 park 与空堆转非空通知分开测试」）

| # | 名称 | 构造（确定性停靠） | 预期状态 | 断言（工程阈值/SLO 口径） | mutation 红点 |
|---|---|---|---|---|---|
| **T-ZB2a** | **空堆长期静止零周期醒** | owner busy 持住（callback_gate）；B 当选 backup，H2 读得 None ⇒ 无限 park（park_state 探针=睡）；固定墙钟窗 W（CI 档，SystemClock） | 全程零站点、零超时源 | 窗内 unpark_count 增量 == 0 ∧ B.park_state==睡 ∧ armed_count ≤1；**零周期醒为判据（非密度预算）** | 任何周期臂回归（如重引入有界哨兵臂）→ wake ≥1 → 红；M-ZB-h（双选举）→ armed 探针红 |
| **T-ZB2b** | **空堆转非空通知触发重采样**（两子场景） | (i) register 站点：同 T-ZB2a 基态，中途注册 D；(ii) rearm 站点（§1.3 判别场景）：B 领取到期 Every 任务 T（E3 提升 C，C 于 H2 读得 None ⇒ ∞ park），B 回调返回重臂 push | C 醒（token）→ H1-H5 重臂至 D/next → P2b④ 到期领取 | D/T@next 在 [deadline, deadline+工程阈值] 点火（SLO 断言）；owner 全程未返回（gate 仍持）；armed_count 恒 ≤1 | M-ZC-f（站点 4 漏唤醒）→ (ii) 滞留至 owner 返回 → 红；M-ZB-a/M-ZB-f → (i) 红 |

## §5.3 T-ZB6：handshake 边注入套件（§5.1 表的参数化实现）

基建增补（cfg(test)，SettleGate 形态平移）：`h1_dock/h2_dock/h3_dock/h4_dock`（对应 e1-e4 停靠，持锁态停靠与既有 reclaim_gate/register_gate 同形）；探针：`backup_arm_gen`（测试面快照：最近一次提交臂的 generation）、`park_state`（park 进入/返回旗）、`unpark_count`/`armed_count`（既有复用）。套件 = §5.1 六边 × 六操作共 36 格参数化用例：每格按表注入 → 释放 → 断言终态码 + 点火 SLO 断言；同一格内多操作按序注入（组合格），每格红点归 M-ZC/M-ZB 对应变异。CI 压力循环承 U-ZB4。

## §5.4 M-ZC 变异族（六类；每条：确定性停靠点 + 预期状态 + 断言 + 红点）

| # | 变异（改坏→红→还原） | 停靠点/注入 | 预期（变异态） | 断言与红点 |
|---|---|---|---|---|
| M-ZC-a | H3 复核跳过 `generation==g0` | h2_dock 停 B；e2 注入 register(早锚 D)；放行 | 提交携旧 d_b 而 gen 已进 ⇒ 「臂代数 ≥ 事件代数 ⇒ 臂含事件」簿记不变式破 | `backup_arm_gen` 探针：< 事件后 generation → 红。**诚实注**：liveness 轴被 token 掩护（早醒安全向，单事件重采自愈）⇒ 判别力在簿记轴——这正是 §4.3 PR1 格分析所依赖的前提，变异钉其成立 |
| M-ZC-b | 复核失败不弃旧 d_b（携带复用，跳 H2） | h3_dock 停 B；注入 register(D 早于 d_b) → gen 变 → 放行 | 重入 H1 后仍臂旧（晚）值 ⇒ D 无臂守；token 早醒循环但 d_b 恒旧 | D 迟点火超工程阈值 → 红；醒计数异常放大（重臂循环空转）辅助判别 |
| M-ZC-c | H3 提交后、H5 前插入 token 消费点（中间 park——裁决禁止形态） | h4_dock 停 B；e4 注入 register(D)；放行 | 中间 park 吞 token ⇒ H5 按旧 d_b 长睡 ⇒ D 漏守 | D 迟点火超工程阈值 → 红（liveness 直判）；§2.5 白名单 grep 闸为静态伴生闸 |
| M-ZC-d | cancel 站点 Gate CS 内以 gen++ 吞并 cancel_epoch++（取消账本被 Gate 机制破坏） | FLOOR 次 cancel 后触发 reclaim 断言（:1573/:1596/:1488 形态复用 + Gate 化后新用例） | epoch 不进 ⇒ snapshot−scanned 恒 < FLOOR ⇒ 不扫堆 ⇒ 墓碑滞留驻留 | reclaim 后堆内墓碑数/驻留计数断言红（账本轴直判）。**注**：「仅删 gen++ 保留 epoch++」向被 token 掩护（cancel 早醒安全向）⇒ 非判别变异，登记不采；判别向取账本吞并（裁决「#109 的取消账本不能被 Gate generation 机制破坏」对应） |
| M-ZC-e | backup 退出清账但不交接（P4′③/P6′③ 跳过 E3 提升） | backup_reelect_dock 停 E3 CS 前；stop(B) 注入；放行 | C 保持 plain 无限 park；owner busy ⇒ 早锚无人守 | 早锚迟点火超工程阈值 → 红（liveness）+ INV-BACKUP-COVER 探针（armed_count==0 ∧ owner busy ∧ 表非空）→ 红（invariant）双判别 |
| M-ZC-f | 站点 4（rearm）漏唤醒 backup（⑤′ 缺席） | T-ZB2b(ii) 场景构造 | C ∞ park 不醒 ⇒ T@next 滞留至 owner 返回（无界窗） | T@next 迟点火超工程阈值 → 红；register/cancel 站点对应变异 = M-ZB-f（既有，正交保留） |

与 r5.2 M-ZB 族关系：M-ZB-a..h 全部保留（E1/E3/清账/双醒/唯一性轴）；M-ZC-a..d 钉 handshake 代数轴、M-ZC-e/f 钉交接与站点 4 轴——两族合取覆盖裁决六类 + 既有八类。结构性变异（无运行时红）沿用 r5.2 口径如实登记：锁序不变项归 r5.1 附录 C；Gate 白名单违规 = grep 闸（含 §2.5 新增窗）。

## §5.5 prereg 增补修订（r5.3 版增量；本体文件不改，随 r5 冻结并入）

| 项 | r5.3 修订 |
|---|---|
| M-R52-1 | 两相位保留；判据改写：(a) 全闲 (b) owner-busy-堆空 = **零周期醒密度**（>0 即红，对应 M-ZC 类/站点缺陷）；删除三候选档采集 ⇒ 面积 4 短窗 |
| M-R52-2 | 站点枚举 +rearm（四站点）；每事件 ≤2 记账上限不变；close/stop 单列 |
| M-R52-3 | 闸与报告格式改修订稿 3/5 §3.4（p50/p95/p99/p99.9/max/N/分层/平台；s2 闸 = 工程阈值且非劣）；s3 含站点 4 传播形态 |
| M-R52-4 | 面扩四站点（register/rearm/cancel/reclaim）提交尾延迟；非劣门 D-Z2 不变 |
| FP-R52-1 | **删除**（随臂规则废除，无替代项） |
| FP-R52-2 | 改版：SLO 安全系数（候选 ×2 保留）× W-duo 先验 ⇒ 工程阈值，冻结后作 SLO 断言用（非界限兑现） |
| U-ZC-1（新增） | rearm 站点尾延迟/吞吐增量未测 ⇒ UNVERIFIED |

## §5.6 UNVERIFIED 登记簿（r5.3 版；一律视为未通过项，零静默升级）

| # | 项 | 状态 |
|---|---|---|
| U-ZB1 | 已删除（随空堆臂规则整体废除；无替代项） | — |
| U-ZB2 | observed_wall_clock_overshoot 分布（含 ρ 采样延迟面）实测 | **UNVERIFIED**（U-Z2/U-Z3 同池；r5 采集解锁） |
| U-ZB3 | 停靠钩间指令级交错置信度（loom 缺位） | **UNVERIFIED**（案例表为终态口径，永久有效） |
| U-ZB4 | 停靠 flake 率（CI 压力绿窗） | **UNVERIFIED** |
| U-ZB5 | W 极大双醒热点增量 | **UNVERIFIED** |
| U-ZB6 | 空堆长跑零周期醒 + 空堆转非空通知重采稳定性（T-ZB2a/2b 压力面） | **UNVERIFIED**（改写自原哨兵长跑项） |
| U-ZC-1 | rearm 站点尾延迟/吞吐增量 | **UNVERIFIED**（新增） |

**纪律声明（裁决原话兑付）**：以上各项不因设计闭合升级为已验证；任何测试绿**不得**使 UNVERIFIED 改标 PASS；PASS/FAIL 判定归审计方按交付清单出具。

## §5.7 与裁决原文逐条对照

| 裁决句 | 落点 |
|---|---|
| 「每个 handshake 步骤前后分别注入 Register、Cancel、reclaim、stop、close」 | §5.1 边注入表（+Rearm 列，站点 4 判别义务） |
| 「新增 mutation 至少覆盖：跳过 generation 复核/错误保留旧 deadline/arm 提交后吞 sticky token/Cancel CAS 与 generation 断链/backup 退出未交接/producer 漏唤醒 backup」 | §5.4 M-ZC-a/b/c/d/e/f 一一对应 |
| 「空堆无限 park 与空堆转非空通知分开测试」 | §5.2 T-ZB2a / T-ZB2b |
| 「每项列确定性停靠点、预期状态、断言和 mutation 红点」 | §5.2/§5.4 表四列齐备 |
| 「当前方法无法证明的交错继续标 UNVERIFIED，不得因 CI 通过改标 PASS」 | §5.6（U-ZB3 等保持）+ 纪律声明 |
| 「T-ZB2 改为验证空堆长期静止时没有周期醒来，以及空堆转非空时 producer 通知能唤醒并触发重采样」（第三轮 §1） | §5.2 |
