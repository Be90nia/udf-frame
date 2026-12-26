# 正式采数环境记录（Wave 0 归档）

- 日期：2026-12-26
- OS：Windows 11（Windows build 10.0.26300）
- CPU：Intel64 Family 6 Model 158 Stepping 12, GenuineIntel；物理/逻辑核见下
- Python：3.14.3（驱动/汇总脚本）
- rustc：rustc 1.96.0 (ac68faa20 2026-05-25)（本机一律 cargo +1.96.0，默认 stable 有 ICE 记录）
- 机器纪律：正式采数为 PM 独占窗口，每轮前后 tasklist 校验 cargo/rustc==0，重叠轮丢弃重采
- 基线：Phase 2 v2 = `3454b8b`（detached）；Phase 3 = `69927f9`（origin/main）
- feature：Phase 2 v2 harness = testing+class-basin（F0/F0S/U1/U2 臂）；Phase 3 harness = pool+class-basin（8 臂 C×P×B）
- 原始逐轮 CSV 未入库（体积原因），完整保留于 `verify/2026-12-26-phase3-factorial/results/formal/` 与 `verify/2026-12-26-trackr-reverify/results/`（gitignored 一次性夹具区）
- 复现命令：见各 data 目录旁报告 §产物索引；harness 三入口 selftest/smoke/bench
