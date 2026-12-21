#!/usr/bin/env bash
# P3（G40-2 flush 策略）复现脚本——从冻结快照到判定的完整序列。
# 前提：仓库根 = E:/Projcet/udf-frame，HEAD/冻结 SHA = ee078abc4dee1c54…，
# 工具链 rustup 1.96.0 已装（cargo +1.96.0），磁盘余量 >5GB。
set -euo pipefail
cd "$(dirname "$0")"
ROOT="$(cd .. && pwd)"           # verify/2026-12-20-final
cd "$ROOT"

# 1) 冻结快照（本实验已存在 m2-iso/；复现时重建）。
mkdir -p m2-iso && (cd m2-iso && git archive --format=tar ee078ab -o ../head.tar && tar -xf ../head.tar && rm -f ../head.tar)
sha256sum m2-iso/skeleton-infra/benches/infra_g40_p3p4.rs   # 必须 = prereg 钉值 48bfce34…

# 2) 构建（TU 与 [[bench]] 声明已在快照内就位——复现脚本不携带源码，见 prereg）。
cd m2-iso
CARGO_TARGET_DIR="$ROOT/m2-iso/target-bench" cargo +1.96.0 bench -p udf-skeleton-infra \
  --no-default-features --features log --bench infra_g40_p3p4 --no-run

# 3) 采集（双面共用驱动；P3 face 36 run + P4 face 72 run，AB/BA 12 轮）。
cd "$ROOT" && python run_collect_m2.py

# 4) 统计与判定（判定序与 MDE 见 p3-flush/prereg.md）。
python analyze_m2.py
