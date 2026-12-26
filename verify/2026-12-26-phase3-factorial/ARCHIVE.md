# Phase 3 全因子归档说明（ARCHIVE）

**归档时间**：2026-12-26。**基线**：`69927f9`（origin/main @ PR #359 文档提交后）。
**目的**：响应 #344 整改设计 A4——原始逐轮采数、harness/汇总脚本、预注册与环境锁定信息进入仓库可长期读取位置，附 SHA-256 校验。

## 内容清单（全部收录于 SHA256SUMS，74 文件，约 1.4 MB）

| 路径 | 内容 |
|---|---|
| `results/formal/rounds_*.csv` / `pairs_*.csv` / `done_*.txt` | 10 cell 正式逐轮原始采数与逐臂配对（**未改写**，含 L3 停止规则轮次记录） |
| `results/formal/summary_v1_errata.json` / `tables_v1_errata.md` | **v1 历史版本**（tp 方向 bug 时期的派生统计，保留作对照） |
| `results/formal/summary.json` / `tables.md` | **修正版**（方向修复 + 交互全格收录后重算） |
| `results/formal/ERRATA.md` | 勘误说明（A1 根因/修复/条件切片/A3 补全） |
| `results/formal/meta.json` | 采数环境锁定（提交 SHA、工具链、时间窗、机器负载自检记录） |
| `results/smoke/*` | 冒烟采数（管线验证用，非裁决依据） |
| `harness/src/**`、`Cargo.toml`、`Cargo.lock`、`prereg_params.txt` | 采数 harness 源码与冻结参数（`target/`、`base-src/` 工作树不入档，可由 Cargo.toml + 基线 SHA 复原） |
| `tools/summarize.py`（含修复）+ `sync_verdict*.py` | 派生统计管线（修复后含倒数一致性断言） |
| `PREREG.md` / `PREREG.sha256` | 采数前冻结预注册（sha256 `9da2a618…`，未改动） |

## 复现指引

1. `git checkout <基线 69927f9>` 建 worktree，按 `meta.json` 的 rustc/cargo 版本装工具链；
2. harness `Cargo.toml` 的 path 依赖指向该 worktree 的 `skeleton-infra`；
3. `cargo run --release --bin bench -- formal <out> harness/prereg_params.txt`（ABBA 平衡轮转、停止规则内置）；
4. `python tools/summarize.py <out>` —— 输出应与本档 `results/formal/summary.json` 数值一致（bootstrap 种子已随参数冻结；计时数值本身受机器环境波动，属预期）。

## 完整性校验

```
cd 本目录 && sha256sum -c SHA256SUMS
```

（清单不含自身条目；本文件与 SHA256SUMS 本身在入库提交中由 git 对象哈希保障。）
