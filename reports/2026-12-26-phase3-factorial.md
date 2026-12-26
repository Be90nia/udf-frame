# Phase 3 `C×P×B` 2³ 全因子复验报告（v2 修订版，唯一正文）

> **修订声明（2026-12-26 v2，响应 #344 联合复审 P0-1/P0-2/P0-3）**：v1 正文存在两处已被推翻的结论——
> ① `tp` 方向统计 bug 导致「B 的 makespan 代价 1.30–1.45× S_SLOWER」为方向读反的误判（修正后 L3 makespan 主效应 0.688–0.770 S_FASTER）；
> ② 「保底保护稀疏类字节份额」的机制归因越界：实际实现为**单共享池 + 单 participant（25% reserve）**（`runner.rs:147` `vec![RESERVE_PCT[0]]`、`pool_of_class` P0 全零），预注册文字「每类 [25,15,10]」未按字面落地，**class-level reserve 隔离 = NOT ESTABLISHED**。
> v1 原文存档：`reports/2026-12-26-phase3-factorial-v1-SUPERSEDED.md`（不覆盖历史）；统计修复过程：`verify/2026-12-26-phase3-factorial/results/formal/ERRATA.md` v2。
> 两轴分开验收：账本正确性/默认路径回归 = PASS；**B 的类别保底产品语义 Gate = INCONCLUSIVE**。

- 日期：2026-12-26；基线：`69927f9`（origin/main，含底座吞吐改造 + Min-Active 保底）
- 预注册：`verify/2026-12-26-phase3-factorial/PREREG.md`（冻结 sha256 `9da2a618…`，先冻结后采数，阈值/轮数/停止规则零改宽）
- 采数：机器独占窗口，10 cell（5 负载 × W∈{16,4}）× 8 臂平衡轮转，**全部 clean 轮、零编译污染**（L3 按停止规则 12/12 有效对 ×2）；总墙钟约 33 分钟
- 原始数据：`verify/2026-12-26-phase3-factorial/results/formal/`（summary.json / tables.md / 逐轮 CSV）
- 硬断言全绿：完成守恒、`held<=total` 零违反、静息账本回卷（全 80 个臂 run）

## 一、裁决总表（按预注册分层独立裁决，禁止全开默认栈）

| 层 | 预注册门 | 实测 | 产品建议 |
|---|---|---|---|
| **P** 本类池 | G-P：真实消费 L1/L2 主效应；无收益即写「不要启用」 | 四格全 NO_DIFF（点估计 0.998–1.012）；**L3 紧预算下灾难：C0P1B0 makespan 4.50×/3.97× S_SLOWER** | **不要启用本类池**（真实消费无收益 + 紧预算容量碎片化有害） |
| **B** Tiered 账本（单 participant） | G-B（修正口径）：L3 改善 + L4 无回退 | L3：makespan 主效应 **0.688/0.770 S_FASTER**、tp **1.453 S_FASTER**、`dropped_overflow` **0.42×** S_FASTER、稀疏类 p95 **0.64×/0.80× S_FASTER（观测，非保底隔离归因）**；L4 固定成本 NO_DIFF（C0P0B1 0.987/0.986） | **单 participant Tiered 账本可作紧预算争抢场景 opt-in**（溢出减半 + 稀疏 p95 改善 + 排空更快）；**跨类保底隔离 NOT ESTABLISHED，不得承诺** |
| **C** 类盆调度 | 表 2：C@P1 主效应 + S5 负对照（阈 CI_low>1.02） | L1/L2 真实消费全 NO_DIFF（点估计 1.0–3.4% 微负）；**S5 负对照 W4 1.063 / W16 1.192 显著回退**（阈 1.02）；另 L4_W16 轻载 C1 臂 1.21–1.42× S_SLOWER（执行器固定开销轻载放大） | **维持非默认**；启用面限定专用场景（洪泛公平保护、多类优先级——Phase 2 v2 已证的优势面），本 Phase 的通用混载不属于该面 |
| 交互项 | C×P / C×B / C×P×B | L1/L2/L4 全 NO_DIFF；**L3：CxB 0.610 / PxB 0.608 S_FASTER、CxP 1.761 S_SLOWER** | L1/L2 无增量；L3 的 B×单池组合增益真实，C×P 组合在紧预算下有害 |

## 二、关键机制解读

1. **L3 的赢家形态是「单共享池 + Tiered 账本（单 participant 25% reserve）」**：`C0P0B1` 0.866 [0.833,0.901] S_FASTER。注意：这是**单 participant 双来源账本路径的观测**，不是跨类保底隔离的证据（单 participant 下不存在其它 participant 侵占 reserve 的可能）；按类拆池（P1）碎片化 8MiB 预算导致恢复弹性骤降（4–13× S_SLOWER）依然成立。
2. **v1 的「B 吞吐代价 1.30–1.45×」撤回**：那是 `tp` 方向读反的统计误判；修正后 B 在 L3 makespan 主效应 **0.688/0.770 S_FASTER**（W16/W4），L4 NO_DIFF——**本轮未观测到单 participant Tiered 账本的排空吞吐代价**。
2b. **实现形态披露（P0-1）**：P0 实际落成「一个共享池 + 一个 participant」，三 workload class 只是任务标签；`dropped_overflow` 减半与稀疏 p95 改善的机制归因（账本结构差异？准入次序？）**未建立**，归 Wave 3 类 profile 拆解待办。
3. **C 的本 Phase 负载不是它的主场**：L1/L2 是通用混载（Phase 2 v2 已证明类盆在通用微任务吞吐上不占优）；S5 负对照在含真实池借还的负载形态下回退幅度（W16 1.19–1.29）大于 2026-12-24 A3/A0 PoC 的 W4 +3.3%——负载构造不同（本 Phase 每任务含池借还+读写），方向一致。**默认调度保持 FIFO 的结论再次加固**。
4. **关闭态纯净度**：C0 各臂在 L1/L2/L4/L5 对全关基线 NO_DIFF；B0/P0 关闭臂与基线全 NO_DIFF——opt-in 关闭零成本的产品承诺在全因子下成立。

## 三、五层最终产品口径（Phase 1/2/3 全部实测汇总）

- **默认**：`ThreadPool` + 单共享 `ObjectPool` + `ByteBudget`（C0P0B0）——一切通用负载的起点。
- **小内存/紧预算争抢场景（如 xray 限制机）**：加 `TieredByteBudget`（B1，单 participant 形态），**保持单池**；实测溢出减半、稀疏类 p95 降 20–36%、排空更快（非更慢——v1 误判已撤回）。**跨类保底隔离属未证实能力**（需「共享池多逻辑 participant」API，设计稿见 `reports/2026-12-26-path-b-multi-participant-design.md`，未经批准不实现）。
- **类盆执行器**：仅专用场景 opt-in（多类优先级/洪泛公平/上下文隔离，Phase 2 v2 数据面），绝不默认。
- **本类池对齐（P）**：不提供产品推荐；真实消费与紧预算双面均无正收益。
- **ADP 自适应**：shadow 已合入（开销 ≤3% 预算内），ADP-B 依离线仿真与 Phase 3 结论继续搁置——`q` 旋钮在真实 plant 上吞吐杠杆近零。

## 四、统计口径备注

- **v2 修订**：v1 聚合裁决的方向测试存在 `kind != "tp"` 缺陷（`kind` 恒为 `ratio`），`tp`（higher-better）被按 lower-better 误判；v2 正文全部数字取自方向修复后的 `summary.json`（复核脚本含逐对倒数一致性断言）。逐臂表（`pairs_vs_base`）方向一直正确，未受影响。
- 主指标 makespan 配对 log-ratio，2000 次 bootstrap 95% 百分位 CI（种子冻结）；`S_FASTER` CI_high<0.97，`S_SLOWER` CI_low>1.03，S5 回退阈 CI_low>1.02（全部预注册冻结）。
- L3 成立判据打在基线 B0 臂（dropped_overflow>0），12/12 有效对达标（台账见 tables.md）。
- `cache_hit_rate` 在 L3 为常数/全零指标无配对比，渲染为 NA（summarize 显示层已修，裁决逻辑 None-safe）。
- 样本为单机单轮次独立子进程，结论外推边界 = 预注册负载包络（K=3、对象 16/64/256KiB、8/64MiB 预算档）。

## 五、产物索引

- harness：`verify/2026-12-26-phase3-factorial/harness/`（selftest 15 测试 + SELFTEST PASS + smoke 管线）
- 正式数据：`verify/2026-12-26-phase3-factorial/results/formal/`（10 cell 全 clean，L3 停止规则台账内置）
- 逐格明细：`results/formal/tables.md`（含全部 8 臂 vs 基线的 CI 表）
- v1 历史存档：`reports/2026-12-26-phase3-factorial-v1-SUPERSEDED.md`
- ERRATA v2：`verify/2026-12-26-phase3-factorial/results/formal/ERRATA.md`
