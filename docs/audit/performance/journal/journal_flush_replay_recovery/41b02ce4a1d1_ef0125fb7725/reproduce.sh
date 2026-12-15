#!/usr/bin/env bash
# G06 配对实验复现脚本（runbook 步骤 1-5 固化；实际执行于 2026-12-15）
# 环境：Windows + git-bash；全程 cargo +1.96.0（stable 通道 ICE 纪律）
set -euo pipefail
EXP=verify/2026-12-14-g06
OLD=41b02ce4a1d14453fdb8b50d8bc25dc6e37e0b1d
NEW=ef0125fb7725a15ea89eb3b67e2728066fce5b1f

# 0. 环境预检：机器无并发构建/基准/重 IO；预注册单 SHA256 已算（logs/prereg-sha256.txt）
python -c "import hashlib;print(hashlib.sha256(open('docs/audit/performance/preregistrations/2026-12-14-g06-journal-flush-replay.md','rb').read()).hexdigest())" 2>/dev/null || true

# 1. 隔离解包 + 独立 target 构建（禁 worktree/主仓 checkout）
mkdir -p $EXP/iso/{old,new}
git archive $OLD | tar -x -C $EXP/iso/old
git archive $NEW | tar -x -C $EXP/iso/new
FEAT_T="tokio,journal,memgov,testing,pool,view,compose"          # infra required-features 原文
FEAT_A="runtime,log-fs,log,tracing,config-json,config-toml,memgov,journal"  # infra_allocs 原文
for side in old new; do
  ( cd $EXP/iso/$side && CARGO_TARGET_DIR=$PWD/target-bench \
      cargo +1.96.0 bench -p udf-skeleton-infra --no-default-features --features $FEAT_T \
      --bench infra --no-run && \
    CARGO_TARGET_DIR=$PWD/target-bench \
      cargo +1.96.0 bench -p udf-skeleton-infra --no-default-features --features $FEAT_A \
      --bench infra_allocs --no-run )
done

# 2. 计时采集：20 pair ABBA（collect.py：互斥检查 + 逐 run CRITERION_HOME 重定向 +
#    解析断言 --list 条目数 == 预期集合 + estimates.json 存在判定 + 原子落盘）
cd $EXP && python collect.py

# 3. 计量轮 C4：5 轮 OLD/NEW 交替（a01=OLD 起），filter alloc_accounting
cd $EXP && python meter.py

# 4. 分析 + artifact 组装（bootstrap 种子 20261215；manifest/pairs.csv/accounting/
#    analysis.md/reproduce.sh/SHA256SUMS 全套）
cd $EXP && python analyze.py

# 5. SHA256SUMS 重算（analyze.py 内已生成；如需重算）
cd docs/audit/performance/journal/journal_flush_replay_recovery/41b02ce4a1d1_ef0125fb7725
find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
