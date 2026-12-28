# Gate 2（#363 Rev.3 Shadow）正式采数预注册 v5（简化重测版，唯一一次）

> 状态：**采数前冻结**（在瘦身代码后的第二次正式多区组计时运行之前写入并固化 sha256）。
> 依据：Rev.3 §7.7「任何…开销超预算，结论都是保留静态 q_base，不得通过放宽门槛强行推进」与 `PREREG_GATE2_V4.md` G2-A 中预先声明的唯一一次简化重测条款。

## 1. 第一轮正式结果与失败原因（完整归档，绝不覆盖）

- 第一轮原始数据与汇总已归档至 `verify/2026-12-28-rev2-gate2/ab/results_run1_fail_overhead/`（`formal_ab.csv`、逐窗 `formal_ab_windows_*.csv`、`summary.json`、`RUN_META.json`）。
- 第一轮代码 SHA：`06abffa3352b87e3402700fa0da1958e948fc03e`（PM 亲跑门禁全绿 + 独立 reviewer 复审 PASS）。
- **第一轮裁决 = GATE2_FAIL**：
  - G2-A 开销硬门 4 格全 FAIL（`wall_on/off` 点估计 1.0771 / 1.0967 / 1.0891 / 1.1609，CI 上界 1.0937～1.1808，远超 ≤1.01 / ≤1.02）；
  - G2-B 分类门部分 FAIL（两格 `bsat_frac` 恰为 0.9000 未满足严格 `>0.90`；脉冲供给识别 120/120 = 100% 全过、静态组成误报 0% 全过）；
  - G2-C 功效充足（稳态窗 cv 0.85%–2%，3% MDE 每臂仅需 2–7 窗）。
- **根因诊断（源码实证）**：`q_obs_note_pop_locked` 在每次 pop 都调用 `q_obs_check_window_locked` 执行 `checked_duration_since` 与两次 `as_nanos()`（u128 运算）——违反了 Rev.3.3.A.1「成功 pop 路径每 16 次摊销检查」的规定，在大锁临界区放大为全局吞吐损耗。

## 2. 本轮允许的唯一代码改动范围（简化观测热路径，不改判据逻辑）

1. **恢复 16-pop 摊销窗口检查**：`QObsState` 预计算 `win_due_at: Instant` 与 `pops_since_win_check` 计数；pop 热路径只做 `win_pops += 1` 与计数器自增，每满 16 pop 才做一次 `now >= win_due_at`（或 `close_state != Open`）比较——热路径零 `Duration::as_nanos()`、零 `checked_duration_since`、零额外读钟、pop 钩子内联；
2. **移除 Gate 2 无护栏消费的 `joint_pops` 热路径写与快照字段**（依据 Rev.3.5「**如需**用 pops 做服务份额/护栏才独立记录」的条件句——Gate 2 判据不使用 `joint_pops`；即 PM 向设计方提问 Q1 的默认简化项）。其余 `joint_arrivals` 512 联合画像完整保留；`QWindowSnapshot` 内存由约 8.28KB 减半到约 4.1KB，默认 ring 512 槽内存预算同步降为约 2.1MB；新增 `win_arrivals_sum` 标量在 submit 入桶时增量维护；
3. 独立审查 3 条 Minor 测试鲁棒性清理（`feed_until` 批界断言 `>= 200`、测试文件头注释改为 Rev.3），不改任何分类规则与优先级。

## 3. 实验臂、负载参数与区组

- 两臂、共同 Builder 参数、4 格饱和 `q_base`/spin、脉冲周期定义与 `PREREG_GATE2_V4.md` §2–3 完全一致（`SHADOW_ON` 用 `QShadowConfig::default()`：`window=50ms, min_pops=64, min_arrivals=64, drift_threshold_pm=200, ring_capacity=512`）。
- **区组数与任务数调整（仅样本量精度增强，判据阈值不动）**：
  - 4 个 `sat_*` 格 `N_tasks` 由 3,000,000 提高到 **6,000,000**（单块墙钟约 3.5–4.5 秒，产约 70–90 个窗口/块，20 区组共约 1500+ 正常可分类窗口/格）：第一轮实测发现单生产者偶发被 Windows OS 抢占排空导致的真 `SupplyLimited` 窗约占 5/50=10%，恰压 90% 边界；扩大样本窗数后该偶发排空占比可稳定反映真实值，避免单格小样本恰好 0.9000 临界抖动。**分类判据阈值仍严格为 `>90%` 不变**。
  - `pulse_w16_q32` 保持 `N_tasks = 14,000,000`、正式区组 **6** 对（首轮脉冲分类已达 100%）。
  - 每格仍先各跑 1 次 OFF/ON 预热，AB/BA 平衡交替；机器独占自检 `cargo/rustc` 为 0。

## 4. 判据（与 V4 完全一致的阈值，绝不放宽）

1. **G2-A 吞吐开销硬门**：4 个 `sat_*` 格 `wall_on/off` 配对 log-ratio 点估计 `<= 1.01` 且 2000 次 bootstrap 95% CI 上界 `<= 1.02`；全部运行 `ring_dropped == 0`。
   - **本轮为唯一一次简化重测机会**：本轮若 G2-A 仍任一未过，直接判 `GATE2_FAIL_OVERHEAD`，按 Rev.3 纪律停止进入 Gate 3（PR #365 不合并进默认推荐；是否作为纯实验观测工具保留由 PM 与用户如实定夺，绝不宣称 Gate 2 PASS）。
2. **G2-B 分类准确率硬门**：同 V4（分母严格排除 `Coalesced/Stale/CloseFlush` 及 `<window_ns` 短窗）：
   - 4 个饱和格 `BacklogSaturated` 占比 `> 0.90` 且全部 BSAT 窗满足 `claim_empty==0 && backlog_start>=1 && backlog_end>=1`；4 格 `CompositionChanged` 占比均 `< 0.05`；
   - 脉冲格具有真实排空证据（`claim_empty>0` 或起止 `backlog<1`）的正常时长可分类窗口中 `SupplyLimited` 占比 `> 0.90`，且误标 `BacklogSaturated` 数为 0。
   - 一次性漂移阈值重校准条款同 V4（仅针对组成误报 ≥5% 项，若触发须另写 V5b 校准参数并全格重跑）。
3. **G2-C 统计功效输出**：照旧输出逐窗 `pops/s` 的 `cv`、lag-1 自相关与 3% MDE 所需 `N_windows_per_arm` 和预估墙钟秒数，作为 Gate 3 立项评审输入。

## 5. 原始数据落盘与归档

本轮写入 `verify/2026-12-28-rev2-gate2/ab/results/formal_ab.csv` 与 `summary.json`（第一轮已安全备份在 `results_run1_fail_overhead/`）。最终报告连同两轮结果对照归档入库到 `reports/`。
