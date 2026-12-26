# Path B 多 participant 隔离实验 · 正式裁决（2026-12-26）

**基线**：origin/main `8d4590f`（含 PR #360 多 participant 池 + 全部前序）。
**口径**：预注册冻结（`verify/2026-12-26-pathb-isolation/PREREG.md`，sha 自校验一致）；
4 格 × 4 臂 × **16/16 干净轮**（cargo/rustc 双零硬剔除），机器独占窗口采数，
`held ≤ total` 与 `peak/total=1.000` 守恒护栏全臂通过，L4 负对照性能主判据全部 NO_DIFF。
**裁决规则**：唯一设门配对 = MULTI-T0-R vs MULTI-T0-ZERO（纯 reserve 保护效应），
主判据 c0_hit_rate（higher）/ c0_p95_ns（lower）/ rsv0_peak_bytes（higher）。

## 裁决：RESERVE_PROTECTION_NOT_ESTABLISHED（本预注册画像下保护效应不成立）

| 判据（R vs ZERO） | L3_W16 | L3_W4 | 判 |
|---|---|---|---|
| c0_hit_rate | 0.976 [0.967,0.986] | **0.585 [0.562,0.607] S_SLOWER** | FAIL |
| c0_p95_ns | **1.113 [1.081,1.150] S_SLOWER** | **1.388 [1.321,1.493] S_SLOWER** | FAIL |
| rsv0_peak_bytes | 1.095M（=A 的 reserve 落位） | 1.095M | 机制 OK |
| makespan / tp / dropped | 1.109 / 0.902 / 1.183 | 1.387 / 0.721 / 1.399 | 净损失 |

**机制归因（与冒烟预警一致）**：reserve 机制本身真实工作（`reserved_held(0)` 轨迹精确落位
1MiB），但本画像的重借还翻滚（归还波 36 件 > 8MiB shared elastic）把 A 类驻留槽挤进
reserve 又被翻滚稀释——L3_W4 守护栏显示 R 臂 A 类命中率中位 0.326，显著低于其它臂
（~0.53）：**多 participant + 高频 churn 下 reserve 是负资产**。

## 交叉发现（REPORT 列，不设门但 CI 扎实，如实记录）

- **多 participant 记账本身（ZERO 形态）在 L3_W16 优于 FLAT**：makespan 0.912
  [0.887,0.938]、tp 1.096 [1.065,1.126]、dropped 0.889 [0.866,0.912]（W4 上 CI 跨 1，
  REPORT 不外推）；`held()` 冷路径读数成本 ~1.6×（O(P) 聚合，仅观测面，热路径零新增）。
- **单 participant 25% reserve（SINGLE-T0）维持既有结论**：L3_W16 makespan 0.925 /
  hit 1.033（W4 中性）——此前 Track R / 小内存 PoC 的单 participant 结论不被本轮推翻。
- L4 非争抢负对照：四臂 hit 全部精确 1.000、dropped 全零，W4 R 臂 makespan 0.927
  REPORT（CI 跨 1），W16 R 臂 p95 1.322 S_SLOWER（无争抢下 reserve 无收益、有尾延迟税）。

## 产品建议（按画像分流，全部 opt-in 不变）

1. **要按类记账/归因** → `with_tiered_byte_budget_multi` + reserve 全 0（W16 争抢下
   白拿 ~9% 吞吐 + ~11% 少丢弃 + 冷路径归因读数）；
2. **要 reserve 保底** → 单 participant `with_tiered_byte_quota`（25% 档已两轮实验复证）
   或多 participant **低翻滚**画像（高 churn 画像禁用，见上）；
3. 教程 `docs/tutorials/five-layer-basin.md` §参数表已同步此边界。

## 产物

- 原始数据：`verify/2026-12-26-pathb-isolation/results-formal/`（rounds_*.csv 4×64 行、
  pairs_*.csv 4×16、summary.json、tables.md；gitignored，SUMS 见仓库内归档）
- harness + 冻结预注册：`verify/2026-12-26-pathb-isolation/{harness,PREREG.md,PREREG.sha256}`
- 本裁决归档：`reports/2026-12-26-pathb-isolation/`（tables.md 全文 + summary.json + 本文件）
