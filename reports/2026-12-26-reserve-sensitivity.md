# Wave 2 单 participant 账本布局/比例敏感性诊断（FLAT / TIERED-0 / TIERED-20 / TIERED-50）

**日期**：2026-12-26 · **账本**：T0 GlobalCap（Wave 1 KEEP_T0 裁决）· **形态**：P0 单共享池单 participant（C0P0 产品口径）、C0 默认 ThreadPool、K=3

> **口径修订（2026-12-26，响应 #344 联合复审 P0-2）**：本 Wave 与 Phase 3 P0 同为**单 participant** 形态（本 Wave TIERED-50 = 50% reserve；Phase 3 C0P0B1 = 25% reserve，比例不同）。二者可互证的只是「单 participant Tiered 账本形态的端到端观测可重复」，**不是 reserve 保护语义/跨类隔离的交叉验证**——class-level reserve isolation 在两个实验中均 NOT ESTABLISHED。v1 标题中的「reserve 保护」框架按此收窄。
**预注册**：sha256 `8f88768d…`（采数前冻结）· **采数**：机器独占窗口，4 格 × 16 干净轮满额（4 臂平衡轮转、重叠剔除零污染）· 总耗时 5.8 分钟

## 核心结果

### 1. 分层账本实现开销（TIERED-0 vs FLAT，保底语义隔离）

| cell | makespan | 结论 |
|---|---|---|
| L3_W16 | 0.970 [0.849,1.112] | NO_DIFF——账本开销在热争抢下不可辨 |
| **L3_W4** | **1.030 [1.018,1.043]** | 点估 **+3% 方向真实**（CI 全在 1.0 上方），低于 1.03 显著阈 |
| L4_W16/W4 | 全 NO_DIFF | 非争抢零成本 |

### 2. reserve 比例剂量-响应（L3_W16 热争抢主格，端到端 vs FLAT）

| 臂 | makespan | tp | dropped_overflow | hit_med |
|---|---|---|---|---|
| TIERED-0 | 0.970 NO_DIFF | 1.031 NO_DIFF | 0.917 NO_DIFF | 0.930 |
| TIERED-20 | 0.902 NO_DIFF（tp lo=1.000 贴线） | 1.108 NO_DIFF | **0.846 S_FASTER** | 0.934 |
| **TIERED-50** | **0.829 S_FASTER** | **1.206 S_FASTER** | **0.732 S_FASTER** | 0.951 |

单调剂量-响应、CI 紧、16 轮满额。**W4 上 reserve 档位无影响**（T20/T50 vs T0 全 NO_DIFF）；L4 全部 NO_DIFF。

### 3. 同族观测可重复性（非语义互证）

TIERED-50 vs FLAT makespan 0.829（本 Wave，单 participant 50%）与 Phase 3 条件切片 C0P0B1 0.866 S_FASTER（单 participant 25%，独立采样器/独立日期）方向一致——可重复的是「**单 participant Tiered 账本形态在紧预算争抢下端到端更快**」这一观测；由于两者比例不同且均为单 participant，**不能作为 reserve 保护语义或跨类隔离的交叉验证**（见 §4 归因缺口与顶部口径修订）。

### 4. 诚实披露：机制归因缺口

单 participant 下 reserve/elastic 只是同一容量的记账拆分，**理论上不应产生任何容量语义差异**；但实测呈单调剂量-响应且 hit_med 随 reserve 单调升（0.930→0.951）。可重复但不明机制——假说：双账本 admit 把 CAS 负载分流到两条 cache line（`reserved_held`+`held` 交替 vs FLAT 单行），改变了争用拓扑并耦合复用率。**在 Wave 3 profile 证实前，不得把「reserve 越高越好」写进产品建议**；本数据仅支持「TIERED-50 形态在该画像可复现地优于 FLAT」。另据 P0-1/P0-2：**本 Wave 不构成任何跨类别保底隔离证据**；真正验证 class-level reserve 需「共享物理池 + 多逻辑 participant」API（设计稿 `reports/2026-12-26-path-b-multi-participant-design.md`，待批准）。

### 5. B 产品画像裁决（按 PREREG 分解口径）

- **实现开销通道**：W16 争抢 0、非争抢 0、W4 争抢 ~3%（方向真实、低于显著阈）——不构成弃用理由；
- **语义成本通道**：W16 上未观察到保底压缩容量的代价（反而端到端更快，见机制归因缺口）；W4 上 reserve 档位无关；
- **建议**：B 维持 opt-in 于紧预算争抢驻留画像（与 Phase 2v2/3 结论一致）；reserve 配置按「保护需要」定（ADR 0013 既有默认建议 Σreserve ≤ 50% 仍成立），**不基于本数据的未解释剂量-响应调高建议值**；
- `held_read`/RSS 全程无差异（held_read 1.0±0.09、RSS 比值全跨 1）；硬护栏 `peak/total=1.000` 四臂全格零违反。

## 产物

- `results-formal/`（4 格 × 64 行 rounds、16 对 pairs、done/meta）+ `summary.json`/`tables.md`
- harness 与 PREREG：同目录（SHA256SUMS 入库）
- 门禁：bench/smoke 双向哨兵、summarize --allow-smoke 门保留

## 路线状态（整改设计 Wave 0–4）

- Wave 0 ✅ / Wave 1 ✅（KEEP_T0）/ **Wave 2 ✅（本报告）**
- Wave 3（padding/计数器分片/池路径 profile）：两个待解释机制（Wave 1 T2 伪共享、本 Wave 剂量-响应）归此票，按设计「仅当 profile 指向才逐项」排队待批
- Wave 4（默认路径零回归终验）：下一执行项——最终 main 上跑默认面全量门禁 + 引用 Phase B 前后对比（F0 平价）与 Phase 2v2 复验作 NO_DIFF 证据链收口
