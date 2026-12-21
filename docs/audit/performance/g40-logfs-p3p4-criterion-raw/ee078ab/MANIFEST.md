# MANIFEST — M2 P3/P4 criterion 原始件旁证包（#335 索要归档）

- 归档位置：`docs/audit/performance/g40-logfs-p3p4-criterion-raw/ee078ab/`
- 目录名：`ee078ab` = 产品冻结 SHA `ee078abc4dee1c5419a312f42a08169f3397de33` 7 位前缀（与 p3/p4 两包同冻结）
- 来源：`verify/2026-12-20-final/m2-iso/`（隔离快照，gitignored）下 `crit-home/` 与 `probe-crit/` 两目录

## 内容

- `crit-home/g40_mask_commit/maskoff_commit_128b.discarded/`：P4-r11 maskoff_commit_128b attempt0 INVALID 弃样存档（base/new 各 benchmark/estimates/sample/tukey 共 8 件），对应 `g40-logfs-p4-mask/ee078ab/results.md`「协议执行」节与 prereg P-14「旧产物 .discarded 留档」处置。
- `probe-crit/`：探针 run（8 臂各 1 次）criterion 原生 JSON（64 件），对应 `g40-logfs-p3-flush/ee078ab/prereg.md` v1.1 修订记录 3（探针全 rc=0、装置闸全绿）。

## 剔除与说明

- m2-iso 其余全部剔除：HEAD 快照树 + `target-bench/`（约 238MB）= `git archive ee078ab` + `g40-logfs-p3-flush/ee078ab/reproduce.sh` 步骤 1 可重建；空目录不复制。
- 本包为判定旁证原始件；P3/P4 主判定证据（每 run raw/ criterion JSON + 判定链）分别在 `g40-logfs-p3-flush/ee078ab/` 与 `g40-logfs-p4-mask/ee078ab/`。
- 全部 LF 归一（源区即 LF，0 件转换）；包根执行 `sha256sum -c SHA256SUMS` 校验。
