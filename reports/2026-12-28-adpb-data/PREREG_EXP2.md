# ADP-B 实验 2 预注册（真实每类 L1 工作集局部性 × 纯 `q_limit` 单变量）

冻结时点：正式采数开始前（本文 SHA256 记录于 `PREREG_EXP2.sha256`）。
与实验 1 的区别（为何做实验 2）：实验 1 模拟上下文切换时所有类共享同一块 32KB TLS scratch，工作集常驻 L1d，切类几乎无缓存代价，局部性红利前提不成立；且实验 1 中静态各臂 `max_slice_t` 不一致（1/5/20ms）混入了 `t_limit` 差异。实验 2 同时修正这两点，直接回答「存在真实工作集局部性时，调 `q` 能带来多少吞吐收益，ADP-B 能否自动拿到」。

## 1. 臂（5 臂，`k=4`、`weight_tiers=1`、`fairness_dispatch_cap=Some(64)`、BoundedSticky 各臂统一 `max_slice_t = 50ms` 使 `t_limit` 不绑定）
- `Q4`：`max_batch_q = 4`（固定 `max_slice_t = 50ms`）
- `Q16`：`max_batch_q = 16`（固定 `max_slice_t = 50ms`）
- `Q64`：`max_batch_q = 64`（固定 `max_slice_t = 50ms`）
- `SFIFO`：`StickyFIFO`（无 q/t 上限）
- `ADPB`：builder `max_batch_q = 4` + `max_slice_t = 50ms` + `.adaptive_q_control(AdaptiveQControlConfig::new(vec![4,8,16,32,64,128]))`（默认参数，`q_bind_switch_permille_min=20`）

## 2. 负载模型与 4 格
- 每 worker TLS 为 4 个类各维护独立 32KB 工作集（4×32KB=128KB，超过 L1d 容量）：任务对本类工作集做 2048 次 xorshift 伪随机下标读改写；同类连续执行命中 L1d，切类导致其它类工作集把缓存逐出。
- 提交：块式 `submit_batch`（128/批）+ 有界积压（`backlog_cap = max(W*64,512)`），Condvar 等待空位；延迟预分配原子槽直写；makespan 计吞吐 `tp`。
- 4 格：
  1. `ws_c0_w16`：均匀 4 类混合，W=16，300k 任务。
  2. `ws_skew_w16`：偏斜（类 0 ~70%，类 1..3 各 ~10%），W=16，300k 任务。
  3. `ws_pulse_w16`：4 段热点类轮换脉冲（段内 80% 热点类，段间停 30ms），W=16，300k 任务。
  4. `ws_c0_w4`：均匀 4 类混合，W=4，100k 任务。

## 3. 顺序、样本与统计
- 每格 20 完整区组（4 套 5×5 拉丁方），剔除仅因 `cargo.exe`/`rustc.exe` 环境编译重叠或子进程非零退出。
- 中位数 + 区组 bootstrap（2000 次，种子 20261228）95% CI，口径同实验 1（`tp` 高好、`sw_per_1k_pop` 低好、稀疏类 `sparse_p95` 低好）。

## 4. 预注册判据
- **G1（q 局部性红利存在性证明）**：静态对照组内部，`Q64`（或 `Q16`/`Q64` 中吞吐更高者）相对 `Q4` 在 `ws_c0_w16` 上吞吐比值 > 1.05（CI 下限 >1）→ 证明该负载确实存在「同盆长批→缓存局部性→吞吐」红利；若静态臂自身都无红利（`NO_DIFF` 或负），则 ADP-B 在该负载无红利可拿属物理必然，如实报告。
- **G2（ADP-B 捕获红利）**：ADP-B 在 `ws_c0_w16`/`ws_c0_w4` 上 `ADPB / Q4` 吞吐比值 CI 下限 > 1.00（比最短批静态更快），同时报告 `ADPB / q*`（静态 4 臂最优吞吐中位者）比值（看离最优静态多远）。
- **G3（公平代价边界）**：`ws_skew_w16` 上报告 ADPB 对 Q4、Q16、Q64、SFIFO 的吞吐与 `sparse_p95` 全部比值（不藏偏斜负载上的输赢）。
- **G4（机制行使）**：报告各格 ADPB 的 `probe_started/committed/rolled_back/pressure_downs/redline_drops` 中位计数与 `q_limit_end` 中位数。

附：`AdaptiveQControlConfig::new` 在 PREREG_EXP2 冻结后同步了与 PREREG v5 相同的楔死缺陷修复（`pressure_fair_ratio_permille` 250→5、探测启动 `codel_quiet_streak>=1`、窗起点积压门），正式 exp2 采数使用该修复后代码与全新 `0d90b01+fix` 提交，本注记写于正式 exp2 采数之前。
