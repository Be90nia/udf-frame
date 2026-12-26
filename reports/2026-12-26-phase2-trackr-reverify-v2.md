# Phase 2 正式复验 v2 报告（新底座 `29efbb9`，Track R 同判据重采）

- **日期**：2026-12-26；**采数窗口**：机器独占（启动前 cargo/rustc 进程=0；全程 `overlap_rustc_pairs=0`）
- **基线**：`29efbb9`（= PR #357 底座锁外几何扩容 + PR #358 Min-Active 保底合入后的 main；产品 `src/` 零额外改动）
- **复验补丁**：`b3a00eb`（F0S `testing` 臂 + T-36/37/38）cherry-pick 适配，冲突唯一（floor 记账插入点）按「保留 floor 函数 + 取 `pub(crate)`」合并，staged diff 与原补丁同构（`12 +-`）；`fifo_ref.rs` 补 `floor: None`；T-37 摊销断言常数余量 8→24（Wave 3 驻车路径读时钟面，每-pop 判别断言不变）
- **预注册**：`verify/2026-12-26-trackr-reverify/harness/prereg.md`（v2，判据/阈值/reps 逐字继承 v1，仅事实更新）；sha256 冻结于 `prereg.sha256` 后才启动计时
- **T-36/37/38**：3/3 过，10 轮连跑稳定
- **耗时**：正式全段 434.8s（v1 同判据 11.84 分钟 → 本次 7.25 分钟，底座提速旁证）

## 一、机器裁决（原阈值 8.0/16.0 零改宽）

| 裁决字段 | v1（旧底座 `3454b8b`+补丁） | **v2（新底座 `29efbb9`）** |
|---|---|---|
| `PHASE2_FAIRNESS_VERDICT_ORIG_RULE` | `FAIRNESS_GUARDRAILS_FAIL` | **`FAIRNESS_GUARDRAILS_PASS`** |
| `PHASE2_FAIRNESS_VERDICT_U2` | `FAIL` | **`FAIRNESS_GUARDRAILS_PASS`** |
| `PHASE2_BASIN_MICRO_VERDICT_F0S` | `BASIN_NET_WIN` | `BASIN_NET_LOSS(0/2/5)` |
| `PHASE2_BASIN_MICRO_VERDICT_F0` | `BASIN_NET_LOSS` | `BASIN_NET_LOSS(0/0/7)` |
| `PHASE2_K_EXT_K2_SUMMARY`（U2 vs F0S） | 18 快 / 10 平 / 2 慢 | **0 快 / 0 平 / 30 慢（F0S 全格快）** |
| `PHASE2_K1_APPLICABILITY` | `RECOMMEND_DEFAULT_THREAD_POOL` | `RECOMMEND_DEFAULT_THREAD_POOL`（不变） |

公平 7 配置全部 `n_clean=16` 满额、守恒零违例、零编译重叠对。

## 二、护栏 b 明细（p95 倍率，阈值 8.0；max 16.0）

| 配置 | F0S | U1 | U2 | U2 max | 结论 |
|---|---|---|---|---|---|
| flood_mp_w16 | 1.08 | 4.55 | **0.19** | 0.27 | 全过 |
| flood_mp_w4 | 1.25 | 1.61 | **0.35** | 0.36 | 全过 |
| flood_sp_w16 | 0.67 | 2.32 | **0.17** | 0.25 | 全过 |
| hotspot_switch | 0.80 | 1.62 | 1.55 | 1.81 | 全过 |
| mix_a_long_b_short | 1.11 | 1.19 | 1.11 | 1.18 | 全过 |
| mix_a_short_b_long | 1.00 | 1.11 | 1.13 | 1.14 | 全过 |
| thundering_herd | 2.05 | 4.01 | 2.74 | 2.78 | 全过 |

v1 唯一败项 `flood_mp_w16`（F0S 18.06 / U1 17.20 / U2 15.11）在新底座降至 1.08 / 4.55 / **0.19**——底座锁内零余量扩容根因修复后，洪泛下稀疏类保护不但达标，U2 还实现了「稀疏 p95 比理想排空时间还短」的碾压级保护（对稀疏类的公平性优于契约纯 FIFO 5.7 倍、优于 U1 24 倍）。

## 三、吞吐诚实面（必须如实报告的翻转）

- 公平 7 配置吞吐比值：`U2/F0S = 0.909～0.999`、`U2/F0 = 0.287～0.988`；K 扩展 30 格 U1/U2 对 F0/F0S **全部 F0(F0S) 更快**（CI 判据）。
- **与 v1 的翻转及机制解释**：v1 的 `BASIN_NET_WIN` 产生于「契约底座被锁内扩容拖垮」的病态基座——F0S 与 U 臂同受其害，类盆的选盆收益相对显出来。底座修复后 F0S 消费路径变得极轻（submit 提速 3.5×），类盆每认领的选盆/粘滞簿记常量开销在合成微任务负载上转为净开销（约 0～9%）。这不是回退，是基座健康后开销结构的真实显形。
- **产品推荐口径（据此更新）**：
  1. 微任务纯吞吐场景（无论 K 多大）：默认 `F0S` 级契约执行器或裸 FIFO/`ThreadPool`，**不要为吞吐开类盆**；
  2. 类盆 opt-in 的真实价值 = 多类别**隔离与公平**（洪泛下稀疏类 p95 保护 0.17～0.35× vs F0S 0.67～1.25×）、优先级档位、上下文粘滞——按场景选，不按吞吐选；
  3. K=1：维持默认 `ThreadPool`（选项 B 口径不变）。
- 历史记录（`PHASE2_K1_GATE_FAIL`、v1 `FAIRNESS_GUARDRAILS_FAIL`、v1 `BASIN_NET_WIN`、Gate 0 35/35）原样保留，本轮只追加。

## 四、对后续阶段的解锁

- **Phase 2 验收状态：`Acceptance PASS`（v2，本报告）** → #344 顶部状态表更新。
- **Phase 3 解锁**：C 轴（类盆调度）已过 Gate → `C×P×B` 交互项可进入产品推荐裁决（V4.0 §4.5 两层表口径）。
- Phase 3（`C×P×B` 2³=8 臂 × 5 场景）另起预注册执行，本轮不含。
