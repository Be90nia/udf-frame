#!/usr/bin/env bash
# P4（G40-6 mask_secrets on/off）复现脚本——2026-12-22 gh-335 审计 B 节修订
# （raw-to-result 全链；自足化）。与 p3-flush 包 reproduce.sh 同构（双面共用
# 同一快照/驱动，本包路径 B 亦会重采 P3 face）；判定口径差异（MDE/比较集合）
# 见本包 prereg.md。原始采集会话（S-20261220T092831）按 verify/2026-12-20-
# final/ 布局运行；本修订后三条复现路径在本包内自足（tools/ 携带全部外部件）：
#   路径 A0：raw-to-result 完整重建链（审计底线，最强）——仅靠归档 raw/ +
#           tools/，任何装有 Python 3 的机器可跑：SHA256SUMS 全包校验 →
#           raw Criterion 原生件独立重建 rotation.csv（派生列）→ pairs.csv →
#           analysis.json 并与归档件比对（pairs/analysis 逐字节一致；
#           rotation 的 ts/wall_s 为采集墙钟元数据非派生列，重建件置空）；
#           随跑 raw_parser 负向测试（11 场景全非零退出+点名）。
#   路径 A：判定复算（rotation→pairs→analysis 腿）——tools/analyze_m2.py。
#   路径 B：完整采集复现（可选）——需本机 Windows + rustup 1.96.0 + 本仓
#           checkout（git archive 用）+ 磁盘 >5GB；重跑读数因机器/盘而异，
#           不与归档值比较，判定协议/MDE/比较集合见 prereg.md。
# 约定：归档件（raw/ logs/ pairs.csv analysis.json prereg.md results.md）一律
# 只读；全部重跑产物落 repro-raw/ repro/ repro-test/（测试夹具 RAII 自清）——
# 在本仓工作树内直接跑会留下未跟踪目录，复现请在干净提取树或包副本内执行，
# 或跑完自行清理。
set -euo pipefail
cd "$(dirname "$0")"
export PYTHONDONTWRITEBYTECODE=1  # 禁 __pycache__ 污染 tracked 包目录

# ── 路径 A0：raw-to-result 完整重建链 + 负向测试 ─────────────────────
echo "== [A0] SHA256SUMS 全包校验 =="
sha256sum --quiet -c SHA256SUMS
echo "SHA256SUMS: OK（$(wc -l < SHA256SUMS) 条，相对包根、按路径排序、自排除）"
echo "== [A0] raw → rotation.csv → pairs.csv → analysis.json =="
python tools/raw_parser.py
echo "== [A0] raw_parser 负向测试（缺 arm/缺件/损坏 JSON/未知 arm/错 face/样本数/无效值/单位/重复轮/方向）=="
python tools/test_raw_parser.py

# ── 路径 A：判定复算 ─────────────────────────────────────────────────
# 输入 = logs/rotation.csv（归档）；重建件 = repro/{pairs.csv,analysis.json}。
# 预期与归档判定件逐字节一致（bootstrap 种子 20261220 确定性；python 3.14.3
# 实证）。cmp 失败 = 环境差异或脚本损坏：如实报告差异，禁改归档件。
python tools/analyze_m2.py
cmp repro/pairs.csv pairs.csv && echo "pairs.csv rebuild = IDENTICAL"
cmp repro/analysis.json analysis.json && echo "analysis.json rebuild = IDENTICAL"

# ── 路径 B：完整采集复现（可选）──────────────────────────────────────
# 默认不执行（防误触发 108 run 采集）；显式启用：RUN_FULL_COLLECT=1 bash reproduce.sh
# 前提：本机 Windows + rustup 1.96.0 + 本仓 checkout（git archive 用）+ 磁盘 >5GB。
if [ "${RUN_FULL_COLLECT:-0}" != "1" ]; then
  echo "路径 B 未执行（默认关闭）：RUN_FULL_COLLECT=1 bash reproduce.sh 启用完整采集复现。"
  exit 0
fi
# B1) 重跑工作区（verify 侧布局重建于 repro-collect/，产物零污染包外）：
mkdir -p repro-collect
PKGROOT="$(pwd)"
REPO="$(git rev-parse --show-toplevel)"   # 需在本仓 checkout 内执行
# B2) 冻结快照（prereg 钉值 ee078ab；快照不含实验 TU 与 [[bench]] 声明）：
mkdir -p repro-collect/m2-iso
git -C "$REPO" archive --format=tar ee078ab | tar -x -C repro-collect/m2-iso
# B3) 实验 TU 与 [[bench]] 声明节回植（快照原件见 tools/；结果 SHA 必须命中
#     prereg 钉值，B5 驱动内断言强制）：
cp tools/infra_g40_p3p4.rs repro-collect/m2-iso/skeleton-infra/benches/
python - <<'EOF'
# [[bench]] 声明节快照原位插回（[lints.clippy] 前 = 原始会话落点；错位或增删
# 字节都会被 B5 的 SHA 断言拦下）
ct = "repro-collect/m2-iso/skeleton-infra/Cargo.toml"
decl = open("tools/cargo-bench-decl.toml", encoding="utf-8", newline="").read()
src = open(ct, encoding="utf-8", newline="").read()
assert src.count("[lints.clippy]") == 1 and 'name = "infra_g40_p3p4"' not in src
open(ct, "w", encoding="utf-8", newline="").write(
    src.replace("[lints.clippy]", decl + "[lints.clippy]", 1))
EOF
sha256sum repro-collect/m2-iso/skeleton-infra/benches/infra_g40_p3p4.rs   # 48bfce34…（prereg 钉值）
sha256sum repro-collect/m2-iso/skeleton-infra/Cargo.toml                  # 948a3d8a…（prereg 钉值）
# B4) 构建（独立 target；工具链/feature 与 prereg 一致）：
cd repro-collect/m2-iso
CARGO_TARGET_DIR="$PKGROOT/repro-collect/m2-iso/target-bench" \
  cargo +1.96.0 bench -p udf-skeleton-infra \
  --no-default-features --features log --bench infra_g40_p3p4 --no-run
# B5) 采集（驱动双面共用：P3 face 36 run + P4 face 72 run，AB/BA 12 轮；本机
#     环境快照随跑写入 repro-collect/env.json——tools/env.json 是原始会话冻结
#     快照仅存档取证，勿按本机改它）：
cd "$PKGROOT" && python tools/run_collect_m2.py
# B6) 重采数据统计（判定件落 repro-collect/{p3-flush,p4-mask}/）：
python tools/analyze_m2.py repro-collect
