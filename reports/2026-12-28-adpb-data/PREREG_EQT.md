# PREREG_EQT：实验 1 配平 t_limit 补充复验（采数前冻结）

## 动因（发现并披露夹具不对等）
复核实验 1（`formal_fixed.jsonl`）发现 `harness/src/main.rs` 中各静态臂的 `max_slice_t` 按手配递增：
`Q4=1ms`、`Q32=5ms`、`Q128=20ms`，而实验臂 `ADPB` 的 `max_slice_t` 固定写死为 `1ms`。
`claim_locked` 按 `limit_hit = (consumed_in_sticky >= q_limit) || (sticky_elapsed >= max_slice_t)` 触发重选。
因此 ADPB 即使把 `q_limit` 调到高档，也被 `1ms` 时间片先行截断，而 `Q32/Q128` 未受此约束——**实验 1 测到的不是纯粹的 `q_limit` 自适应对照，而是「动态 q + 1ms 紧时间片」对「固定 q + 宽松时间片」**。

## 唯一变更
将实验 1 全部 5 个臂（Q4 / Q32 / Q128 / SFIFO / ADPB）的 `max_slice_t` 统一设为 `Duration::from_millis(50)`（50ms 远大于本负载单批执行耗时，t_limit 不触发），使 `max_batch_q` / 动态 `q_limit` 成为唯一变量（与实验 2 口径完全一致）。

## 冻结不变项
- 代码提交：`feature/adpb-control` @ `50ba4c2`（产品代码零改动，仅改 `verify/` 夹具 `main.rs`）。
- 8 格负载、每格 `n_tasks`、W、20 区组、5 臂全排列平衡轮转（120 排列）、区组内顺序随机种子生成与 `run_ab.py` 完全一致；
- 干净区组判据（5 臂齐全、与外部 cargo/rustc 重叠的区组剔除并补跑至满 20 区组）与区组配对 bootstrap 2000 次 95% CI 完全沿用 `summarize.py`；
- 结果输出到独立文件 `results/formal_eqt.jsonl`，不覆盖既有 `formal.jsonl` / `formal_fixed.jsonl` / `exp2_formal.jsonl`；
- 裁决口径沿用实验 1 预注册（H1：ADPB 在常态格不劣于最优静态；H2：脉冲/偏斜格尾延迟护栏；H3：总体追平最优静态），并同时诚实报告对 Q32/Q128/Q4/SFIFO 四静态臂各自胜率。

冻结时间：采数进程启动之前。
