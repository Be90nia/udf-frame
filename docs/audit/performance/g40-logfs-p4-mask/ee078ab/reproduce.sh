#!/usr/bin/env bash
# P4（G40-6 mask on/off）复现脚本——与 p3-flush/reproduce.sh 共享快照/构建/驱动，
# 判定口径差异（MDE/比较集合）见 p4-mask/prereg.md。
set -euo pipefail
cd "$(dirname "$0")"
ROOT="$(cd .. && pwd)"           # verify/2026-12-20-final
cd "$ROOT"
python run_collect_m2.py   # 双面一次采齐（P4 face 72 run 在后半段）
python analyze_m2.py
