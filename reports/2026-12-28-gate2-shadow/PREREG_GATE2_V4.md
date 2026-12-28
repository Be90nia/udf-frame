# Gate 2（#363 Rev.3 Observation/Qualification Shadow）正式采数预注册 v4

> 状态：**正式采数前冻结**（在 Rev.3 修订代码后的首次多区组正式计时运行之前写入并固化 sha256）。
> 取代此前 v1–v3 版（v1–v3 为旧 Gate 0 增补件下起草，均未开始正式采数，只有 smoke 运行；设计方 Rev.3 明确旧增补件作废、50ms/64/200‰ 降为初始候选）。

## 1. 契约与代码基线

- **设计契约**：#363 **Rev.3** 正文（唯一现行基线）+ PM Gate 0 Rev.3 复审 PASS 评论（`issuecomment-8143389426`）中的 R3-C1～R3-C4 精确化契约。独立审查报告 `review-report.md` 的适用 finding 全部修复。
- **参数定位（按 Rev.3.6）**：本预注册 Gate 2 首轮运行使用 Rev.3.6 指定的初始候选参数（`QShadowConfig::default()`）：
  - `window_ns = 50ms`（初始候选）、`min_pops = 64`（候选）、`min_arrivals = 64`（候选）、`B_min = 1`（Rev.3 固定）、`drift_threshold_pm = 200`（联合 tier×class L1 千分比初值）、`ring_capacity = 512`（R3-C1 默认，内存 ~4.2MB）。
  - 这些值在**本预注册对应的正式采数过程中冻结不得更改**。唯一允许的调整路径见 G2-B 重校准条款（且必须全新一轮数据文件）。

## 2. 实验臂

- `SHADOW_OFF`：不调用 `.with_q_shadow(...)`（其余 Builder 参数与 `SHADOW_ON` 逐项相同）。
- `SHADOW_ON`：`.with_q_shadow(QShadowConfig::default())`。

共同 Builder 参数：`k_tags=4`、`weight_tiers=1`、`max_batch_q=q_base`（见各格）、`max_slice_t=50ms`、`fairness_dispatch_cap(Some(64))`、`close_pool_policy=DropOnReturn`、`max_pending_tasks=2_000_000`、`metadata_budget=512MiB`。两臂除 `with_q_shadow` 外无任何配置差异。

## 3. 负载格与参数

| cell | kind | N_workers | q_base | N_tasks（formal 精确值） | 正式区组数 | spin_iters | 主用途 |
|---|---|---:|---:|---:|---:|---:|---|
| `sat_w16_q32` | 持续饱和背压 | 16 | 32 | 3,000,000 | 20 | 20 | G2-A 开销门主判据（~2.2s/块） |
| `sat_w16_q64` | 持续饱和背压 | 16 | 64 | 3,000,000 | 20 | 20 | G2-A 开销门辅判据（大静态 q） |
| `sat_w4_q32` | 持续饱和背压 | 4 | 32 | 3,000,000 | 20 | 20 | G2-A 开销门辅判据（少 worker） |
| `sat_w16_micro` | 极短微任务饱和 | 16 | 32 | 3,000,000 | 20 | 2 | G2-A **最严苛 per-pop 开销格** |
| `pulse_w16_q32` | 4s 周期（2.5s 洪峰 + 1.5s 停发排空） | 16 | 32 | 14,000,000 | 6 | 20 | G2-B 分类准确率判据（跨 ≥3 周期） |

机制细节：
- 饱和格背压水位 `outstanding <= N_workers * 512`：达上限**只 `yield_now()` 严禁 sleep/park_timeout**（避免 Windows 定时器粒度导致生产者睡死排空队列）；批次大小 `BATCH=256`。
- 脉冲格洪峰相位同样 `yield_now()` 背压，停发相位每次 `std::thread::sleep(20ms)`。
- 所有任务 `tag = (提交序号) % 4`、闭包内 `black_box` 整数工作 + `AtomicU64` Relaxed 完成计数（无外部锁竞争）；完成后先 `close(Drain)` → `join_timeout` 有界等收敛 → 读快照（`join` 前），关闭窗 `CloseFlush` 不混入正常窗统计。
- 每格先各跑 1 次 OFF / ON 预热（丢弃）。偶数区组 `OFF→ON`、奇数区组 `ON→OFF` 平衡交替。
- 机器独占：采数全程本机 `cargo`/`rustc` 进程数为 0。

## 4. 判据（冻结后不得放宽）

### G2-A 吞吐开销硬门
对 4 个 `sat_*` 格：以每对区组的 `wall_on / wall_off` 耗时比取对数 `ln(ratio)`，2000 次配对区组 bootstrap 95% CI：
- 点估计 `exp(mean(ln_ratio)) <= 1.01` **且** CI 上界 `<= 1.02`；
- 所有运行 `ring_dropped == 0`。
- 若有任一格未过：允许按 Rev.2/Rev.3「简化观测实现」修改代码后**另起预注册版本与全新原始数据文件**重测一次（旧数据完整归档保留）；第二次仍超标 → 判 `GATE2_FAIL_OVERHEAD` 止步，不进 Gate 3。

### G2-B 分类准确率硬门（分母严格按 Rev.3.6）
对每格导出的逐窗 CSV（**剔除 `close_flush == 1`**）：
1. **饱和格饱和识别**：统计「正常时长可分类窗口」集合（`qualification` 不在 `{Coalesced, Stale}` 且 `duration_ns >= window_ns` 且 `< 2*window_ns`）中的 `BacklogSaturated` 占比 **> 90%**，且全部 `BacklogSaturated` 窗口满足 `claim_empty == 0 && backlog_start >= 1 && backlog_end >= 1`；
2. **脉冲格供给不足识别**：筛选**有真实排空/供给不足证据**（`claim_empty > 0` 或 `backlog_start < 1` 或 `backlog_end < 1`）**且属于正常时长可分类集合**（非 `Coalesced`/`Stale`/短窗 `Insufficient`）的窗口为分母，其中判为 `SupplyLimited` 的比例 **> 90%**；若某类证据窗因分类器缺陷落入 `Insufficient` 则计入未识别（拉低识别率使其失败）；上述证据窗被标为 `BacklogSaturated` 的数量必须为 **0**；
3. **静态基线组成漂移误报**：4 个饱和格中（本实验 `weight_tiers=1` 且 `tag=(提交序号)%4` 类内占比稳定均匀），`CompositionChanged` 窗数占全部正常可分类窗比例 **< 5%**；
4. **一次性重校准条款（Rev.3.6 允许）**：若仅因第 3 项（静态误报 ≥5%，由联合稀疏桶抽样噪声导致）不过，允许取该轮静态基线各正常可分类窗 `drift_pm` 实测分布的**第 99 百分位**（用 Python 复算同一 drift 公式得出，不凭估计）作为新 `drift_threshold_pm`，另起预注册 `PREREG_GATE2_V5_CALIB.md` 写入校准依据并冻结新哈希，然后**全部 5 格重新采数重跑 G2-A 与 G2-B**（旧 `formal_ab.csv` 改名归档为 `formal_ab_precalib.csv` 保留备查，绝不混用数据）。若重校准后 G2-A 或 G2-B 任一仍失败 → 判 `GATE2_FAIL` 止步。

### G2-C 统计功效输入（报告 Gate 3 立项依据，非 Gate 2 通过硬门）
用 `power_calc.py` 对每格 `BacklogSaturated` 窗的 `pops/s` 速率序列计算 `rho1`、方差与 3% MDE（α=0.05 双侧，power=0.8）所需 `N_windows_per_arm` 及配对试次预估墙钟秒数，如实写进 Gate 2 报告与 #363/#344 评论，供用户与设计方决定是否立项 Gate 3。

## 5. 原始数据与归档

原始输出在 `verify/2026-12-28-rev2-gate2/ab/results/`（不入 git）；正式报告、汇总 JSON 与 SHA256SUMS 入库到 `reports/2026-12-28-gate2-shadow/`，SUMS 按 git blob 字节校验。
