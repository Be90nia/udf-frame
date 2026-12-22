# r5 预注册增补：Z r5.2 Backup Observer 测量面（Y↔Z 配对）

> **状态：FROZEN-PENDING**——纯设计/协议文本；零采数、零产品码。
> **基础**：`unified-prereg-r4.md`（FROZEN-PENDING；**本增补不改其本体**，r5 冻结时并入并重新冻结）。格式对齐 r4：指标块五列、FROZEN-PENDING 集中登记、统计纪律继承。
> **承兑**：audit-latest 交付清单第 4 项（backup timeout 对 idle CPU、wake amplification、deadline overshoot、Cancel/Register 尾延迟的测量）。
> **诚实纪律**：零预写数字；所有「预期」为先验非读数；正式采数解锁继承 r4 FP-8 三层序（§10 正确性 7 项 + r5.2 正确性门 T-Z1..Z12/T-ZB1..5 + mutation 面全绿 + 维护者验收 + 实现 SHA 回填）。

## 1. 臂定义增补（冻结待 r5 并入）

| 臂 | 本增补后定义 | 状态 |
|---|---|---|
| Z | Z **r5.2**（Owner + 单 Backup Observer；D-Z1 强制形态；P1′ 双醒/P2′ 三臂 park/P2b/E1-E3-D1-D3 全协议面） | FP-R52-0 ⧗FROZEN-PENDING（正确性门未过；r5.1 臂定义作废，历史 r5.1 记录仅供追溯） |
| Y | 对照臂原样（r4 冻结定义） | 不变 |

比较族：本增补只新增/修订 **Y↔Z(r5.2)** 族格；R/X 族格不触碰。W 矩阵、负载维度、环境冻结全部继承 r4 §2-§4。

## 2. 采集前门增量（在 r4 G1-G8 之上追加；全绿方可采 Z 臂）

| 门 | 内容 | 继承 |
|---|---|---|
| G-R52-1 | r5.2 正确性门：T-Z1..Z12 + T-ZB1..5 全绿 + M-Z1..M-Z11/M-Z8b-a..c/M-ZB-a..h 逐条「改坏→红→还原」归档 | 新增 |
| G-R52-2 | 双醒/停靠钩装置自检：backup_elect_dock/backup_reelect_dock 停靠可复现、armed_count 探针零生产残留 | 新增（形态承 G7） |
| G-R52-3 | pilot 2 blocks：Y↔Z log-ratio MAD ≤ MDE_log/2 | r4 G5 同款 |
| G-R52-4 | 补丁面等价（F4/P_state）±MDE 带内 | r4 G6 同款 |
| G-R52-5 | C-14 配对合规：worker 面 = SystemClock + 真实 OS 线程；禁虚拟钟+worker | G29-D11 继承 |

## 3. 指标增补（§5 格式；M-R52 系命名空间避免与 r4 M 系冲突）

| # | 指标 | 测量方法 | 面 | 臂 |
|---|---|---|---|---|
| M-R52-1 | **idle CPU / 哨兵节拍**：两相位 wake 计数密度——(a) 全闲（无任务）：(b) owner-busy-heap-empty（callback_gate 持住固定窗 60s）。读数 = worker_passes/unpark_count 探针差分 ÷ 窗长；辅以进程 CPU 时间差分（OS API，非 criterion） | 测试面探针（cfg(test) 基准 runner，非生产码计数器——零产品码纪律）；每档 W ∈ {2, 8}；CAP 三候选档 {1s,10s,60s} 各采（产出冻结 FP-R52-1 依据） | 测试面 | Y↔Z 配对 |
| M-R52-2 | **wake amplification**：每次 producer 操作（register/cancel）的 unpark 事件数，分层 owner Armed/Busy。读数 = per-node unpark_count 差分总和 ÷ 操作数 | 同 M-R52-1 探针面；分层由停靠钩相位控制（确定性，非概率采样） | 测试面 | Y↔Z 配对（Y 侧 = 其全员广播/锚臂形态同口径计数）；生产面结构上界 = ≤2/事件（设计账，非读数） |
| M-R52-3 | **deadline overshoot**：fire_time − deadline 分布（P50/P95/P99/max），三层：(s1) owner 武装到期；(s2) owner 忙、backup 领取（callback 时长分层 10ms/100ms 固定档）；(s3) 锚更新传播（T-ZB5 形态：早锚注册晚臂场景） | 事件级时戳：注册点 t0（锁外取样）→ 点火可观察点 t_f（读侧契约：**回调效果可见与 retire 落账为两个独立观察事件，分别时戳，禁假设原子**——Flake5bDiag 反哺）；OS 时钟；≥12 pairs × 层 | 测试面（SystemClock） | Y↔Z 配对；有效性闸：s2 层 p99 ≤ B_duo×安全系数（⧗FP-R52-2）且对 Y 同层非劣 |
| M-R52-4 | **Cancel/Register 提交尾延迟**：CAS 起点 → Gate CS 出口（含双醒）p50/p99/max | 锁外双 rdtsc 类时戳（中毒恢复 lock 前后），预分配环（r4 M2 同构，写成本 ≪ MDE 论证入 manifest）；≥12 blocks × log-ratio 95% CI | 计时面 | Y↔Z 配对；**非劣门 = D-Z2**：CI 越上界 ⇒ 优化或回退，禁正确性理由合并 |

## 4. 统计纪律（全部继承 r4 §6，本节零新增自由参数）

- 符号/方向、MDE_log = ln(1.05) = 0.04879、12 blocks、配对 log-ratio 95% CI、INCONCLUSIVE 处置（CI 跨 0 或 |median| < MDE ⇒ 不计胜出证据、禁宣称无回归）、>15% 回退规则、pilot 前置（G-R52-3）——逐条原样继承。
- M-R52-1/M-R52-2 为计数密度（非延迟）：比值类同用 log-ratio；计数零膨胀格（两侧皆 0）记 NO-EVENT，不入 CI（登记 manifest）。

## 5. 非劣界限与预期方向（在 §3 冻结后定；零预写数字）

- Y↔Z：M-R52-4 两侧非劣预期（Z 增量 = Gate ×1 + ≤2 unpark vs Y 现有 Gate 面）；M-R52-2 预期 Z ≤ Y（定向 vs 广播/全员）——**预期非读数**；M-R52-3 s2 层为 Z 新能力层（Y 无 backup，s2 在 Y 侧退化为「callback 剩余时长」劳动力界——该格为能力对照格，非劣判据不适用，如实报告两侧界形态）；M-R52-1 (a) 相位预期两侧同（owner 武装时 backup 不存在）；(b) 相位为 Z 独有账目（Y 侧同窗 = 无哨兵，如实报告为能力成本格）。
- 越界处置：任一非劣格 REGRESSED ≥MDE ⇒ 按 r4 §8 评判流程 + D-Z2 硬条款（优化或回退）。

## 6. FROZEN-PENDING 登记簿（本增补新增项；接 r4 §11 编号续段）

| # | 项 | owner | 解锁条件 |
|---|---|---|---|
| FP-R52-0 | Z 臂定义换版（r5.1→r5.2） | 本设计单已交付 | r5.2 正确性门（G-R52-1）+ 维护者验收 |
| FP-R52-1 | BACKUP_ARM_CAP 默认值（{1s,10s,60s} 候选） | perf 波次 + 维护者 | M-R52-1 (b) 相位采集 + idle 预算裁决；冻结后不可变 |
| FP-R52-2 | M-R52-3 s2 层 overshoot 安全系数（候选 ×2，先验论证待 ρ_b 先验回收） | prereg 持有人 | U-ZB2 ρ_b 分布回收；采集前校准入 manifest |
| FP-R52-3 | r4 §9 对照矩阵 Z 列回填（≤2 unpark 行、backup 行、驻留行） | 本设计单已交付草案（设计文档 §R5.2.5/§8 增量） | r5 冻结并入 |
| FP-R52-4 | G-R52 系门实现（正确性门归 CI 面；探针归装置票） | 实现波次 | 装置自检可跑；正式读数仍锁 |

## 7. 预算与未验证（诚实估算，零读数）

- 增量采集面积：M-R52-1 三 CAP 档 × 两相位 × W 两档 ≈ 12 短窗（分钟级/窗）；M-R52-2 分层 ≈ 8 窗；M-R52-3 12 pairs × 3 层；M-R52-4 12 blocks × 2 操作类。合计 ≈ **4-6h**（继承 r4 环境冻结；block 内 Y/Z 同会话）。
- 未验证：本增补全部为设计文本；MDE 功效未经 pilot（G-R52-3 前置）；B_duo 之 ρ_b 分布未测（U-ZB2）；CAP 档位 idle 成本未测（U-ZB1）；计数探针在 CI 压力下的 flake 率未测（U-ZB4）。以上不得视为已验证。
