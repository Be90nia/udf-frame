#!/usr/bin/env bash
# G21 fsx 首轮基线复现脚本（实际执行于 2026-12-15 12:03:41+08:00，rc=0，~16s）
# 环境：Windows + git-bash；全程 cargo +1.96.0（stable ICE 纪律）
set -euo pipefail
SHA=2f42d5cc411a0f6f47dd914b152b7171f63bcacc

# 0. 前置：主仓 main=$SHA、树净（benches/docs 改动已入库）
git rev-parse HEAD   # 应输出 $SHA...

# 1. 编译门（host + unix cfg 面）
cargo +1.96.0 check -p udf-std-ext --features random --bench std_ext
cargo +1.96.0 check -p udf-std-ext --features random --bench std_ext --target x86_64-unknown-linux-gnu
cargo +1.96.0 check -p udf-std-ext --features random --bench std_ext --target aarch64-apple-darwin

# 2. 臂注册对账（host 面 7 臂；unix 加 symlink_metadata_read 共 8）
cargo +1.96.0 bench -p udf-std-ext --features random --bench std_ext -- --list

# 3. 采集（CRITERION_HOME 重定向；filter=fsx_paths）
export CRITERION_HOME="$PWD/verify/2026-12-15-g21/criterion-home"
cargo +1.96.0 bench -p udf-std-ext --features random --bench std_ext -- fsx_paths

# 4. manifest roundtrip（stdext/fsx_paths 条目恒等式）
cargo +1.96.0 test -p udf-skeleton-infra --test manifest_roundtrip

# 5. SHA256SUMS 复算（如需）
cd docs/audit/performance/g21-fsx/first-baseline-2f42d5cc411a
find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
