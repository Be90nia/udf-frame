#!/usr/bin/env bash
# P0-A G01 守护配对 + 首轮基线复现脚本（runbook 步骤 1-5 固化；实际执行于 2026-12-15）
# 环境：Windows + git-bash；全程 cargo +1.96.0（stable 通道 ICE 纪律）
set -euo pipefail
EXP=verify/2026-12-15-p0a
OLD=41b02ce4a1d14453fdb8b50d8bc25dc6e37e0b1d
NEW=aa10063c43d8fc0532529609e99a99738108a644
PREREG=docs/audit/performance/preregistrations/2026-12-15-p0a-guard-baseline.md

# 0. 预注册单 SHA256（logs/prereg-sha256.txt 同值复核）
python -c "import hashlib;print(hashlib.sha256(open('$PREREG','rb').read()).hexdigest())"

# 1. 隔离解包（仓库根执行）+ 独立 target 双侧三面构建（禁 worktree/主仓 checkout）
mkdir -p $EXP/iso/old $EXP/iso/new
git archive $OLD | tar -x -C $EXP/iso/old
git archive $NEW | tar -x -C $EXP/iso/new
bash $EXP/build-side.sh old
bash $EXP/build-side.sh new
# 构建产物 exe 路径清单（--message-format=json executable 字段）
python - <<'PY'
import json
exes = {}
for side in ("old", "new"):
    exes[side] = {}
    for tgt in ("infra", "infra_observability", "infra_allocs"):
        exe = None
        for line in open(f"$EXP/logs/build-{side}-{tgt}.json", encoding="utf-8"):
            d = json.loads(line)
            if d.get("reason") == "compiler-artifact" and d.get("executable") \
                    and d.get("target", {}).get("name") == tgt:
                exe = d["executable"]
        exes[side][tgt] = exe
json.dump(exes, open("$EXP/exes.json", "w", encoding="utf-8"), indent=2)
PY

# 2. 计时采集：10 守护 pair ABBA（单臂 --exact）+ 新臂基线三组 NEW 单跑
cd $EXP && python collect.py

# 3. 计量轮 C4：5 轮 OLD/NEW 交替（a01=OLD 起），filter alloc_accounting
cd $EXP && python meter.py

# 4. 分析 + 四目录 artifact 组装（bootstrap 种子 20261215）
cd $EXP && python analyze.py

# 5. SHA256SUMS 重算（analyze.py 内已生成；如需重算）
cd docs/audit/performance/g01-layer-boundary/41b02ce4a1d1_aa10063c43
find . -type f ! -name SHA256SUMS -print0 | sort -z | xargs -0 sha256sum > SHA256SUMS
