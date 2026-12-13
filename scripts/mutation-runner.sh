#!/usr/bin/env bash
# scripts/mutation-runner.sh — targeted semantic mutation runner (gh-270 / bd udf-frame-t4sv)
#
# 引擎（版本钉死于此头）：每变异 `git archive` 新鲜解压隔离副本（主树零改动）→
# 精确文本单点变异（锚必须恰命中一次）→ 指定测试集跑红 → 单文件还原 + touch →
# 同命令复跑绿对照。绿对照即「恢复原码后通过」的红→绿记录后两相。
# mtime 纪律：解压产物 mtime=提交时刻，变异/还原后必须 touch，否则 cargo 的
# 「mtime 变旧=未变更」启发式会复跑旧二进制（wave2 J1 首跑假红根因）。
# 低 IO：串行构建、共享独立 CARGO_TARGET_DIR（默认 $REPO/verify/mutation-work/target）。
#
# 工具版本固定：本脚本 v1.0.0 + toolchain 1.96.0 + Cargo.lock（随基线走）。
# 任何引擎语义变更必须升版本号并在 docs/audit/mutation/ 报告中记录。
#
# 用法：
#   mutation-runner.sh --help
#   mutation-runner.sh --list                    # 列出清单，不构建
#   mutation-runner.sh --dry-run                 # 预检：锚唯一性 + kill_patch 可应用性
#   mutation-runner.sh --all                     # 全矩阵（写 $WORK/results.json）
#   mutation-runner.sh --only M-journal-03       # 单变异端到端
#   mutation-runner.sh --group journal           # 按功能组
#   mutation-runner.sh --baseline journal        # 组基线（原码绿，零变异）
# 选项：--base REF（默认 HEAD）、--work-dir DIR、--timeout S、--emit PATH（运行
# JSON 另存一份到 PATH）、--keep-work（保留隔离副本与构建 target）。
set -euo pipefail

MUTRUNNER_VERSION="1.0.0"
TOOLCHAIN="${MUTATION_TOOLCHAIN:-+1.96.0}"
REPO="$(git rev-parse --show-toplevel)"
MANIFEST="${MUTATION_MANIFEST:-$REPO/docs/audit/mutation/mutants.json}"
WORK="$REPO/verify/mutation-work"
BASE="HEAD"
MODE="run"
SELECTOR=""            # "", "only:ID", "group:NAME", "baseline:GROUP"
TIMEOUT_S="900"
EMIT=""
KEEP_WORK=0

die() { echo "mutation-runner: ERROR: $*" >&2; exit 2; }
need() { command -v "$1" >/dev/null 2>&1 || die "缺少依赖命令: $1"; }

usage() {
  sed -n '2,32p' "$0" | sed 's/^# \{0,1\}//'
  exit 0
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --help|-h) usage ;;
    --list) MODE=list ;;
    --dry-run) MODE=dryrun ;;
    --all) MODE=run; SELECTOR="" ;;
    --only) MODE=run; SELECTOR="only:$2"; shift ;;
    --group) MODE=run; SELECTOR="group:$2"; shift ;;
    --baseline) MODE=baseline; SELECTOR="baseline:$2"; shift ;;
    --base) BASE="$2"; shift ;;
    --work-dir) WORK="$2"; shift ;;
    --timeout) TIMEOUT_S="$2"; shift ;;
    --emit) EMIT="$2"; shift ;;
    --keep-work) KEEP_WORK=1 ;;
    *) die "未知参数: $1（--help 看用法）" ;;
  esac
  shift
done

need git; need cargo; need timeout
PY="$(command -v python3 || command -v python || true)"
[[ -n "$PY" ]] || die "缺少 python（用于清单解析与精确文本替换）"
[[ -f "$MANIFEST" ]] || die "清单不存在: $MANIFEST"

BASE_SHA="$(git rev-parse "$BASE")"
mkdir -p "$WORK/logs" "$WORK/entries"

# —— 用 python 从清单选出条目，展开组命令，落成逐条目 JSON（含解析后字段）——
select_entries() {
  "$PY" - "$MANIFEST" "$WORK/entries" "$SELECTOR" "$MODE" <<'PYEOF'
import json, sys, pathlib
manifest, outdir, selector, mode = sys.argv[1], pathlib.Path(sys.argv[2]), sys.argv[3], sys.argv[4]
m = json.loads(pathlib.Path(manifest).read_text(encoding="utf-8"))
groups, mutants = m["groups"], m["mutants"]
if mode == "baseline":
    name = selector.split(":", 1)[1]
    sel = [x for x in mutants if x["group"] == name] or sys.exit(f"组 {name} 无条目")
else:
    if selector.startswith("only:"):
        ids = set(selector[5:].split(","))
        sel = [x for x in mutants if x["id"] in ids]
        missing = ids - {x["id"] for x in sel}
        if missing: sys.exit(f"清单中不存在: {sorted(missing)}")
    elif selector.startswith("group:"):
        g = selector[6:]
        sel = [x for x in mutants if x["group"] == g]
        if not sel: sys.exit(f"组 {g} 无条目")
    else:
        sel = mutants
for p in outdir.glob("*.json"): p.unlink()
for x in sel:
    g = groups[x["group"]]
    e = dict(x)
    e["_package"] = g["package"]
    e["_features"] = x.get("features", g["features"])
    kp = x.get("kill_patch")
    e["_patch"] = kp["patch"] if kp else ""
    e["_anchor_old"] = (kp.get("patched_old") or x["old"]) if kp else x["old"]
    e["_anchor_new"] = (kp.get("patched_new") or x["new"]) if kp else x["new"]
    e["_args"] = " ".join((kp.get("test_args_override") if kp else None) or x.get("args") or g["args"])
    e["_timeout_s"] = x.get("timeout_s", m["meta"].get("timeout_default_s", 900))
    (outdir / f"{x['id']}.json").write_text(json.dumps(e, ensure_ascii=False, indent=1), encoding="utf-8")
print(f"selected {len(sel)} mutant(s)")
PYEOF
}

# —— 精确文本替换：锚必须恰命中一次 ——
apply_mutation() { # $1=target file  $2=old file  $3=new file
  "$PY" - "$1" "$2" "$3" <<'PYEOF'
import sys, pathlib
t, o, n = (pathlib.Path(a) for a in sys.argv[1:4])
text = t.read_text(encoding="utf-8", newline="")
old = o.read_text(encoding="utf-8", newline="")
new = n.read_text(encoding="utf-8", newline="")
c = text.count(old)
if c != 1:
    print(f"mutation-runner: 锚命中 {c} 次（要求恰 1 次）: {t}", file=sys.stderr)
    sys.exit(3)
t.write_text(text.replace(old, new, 1), encoding="utf-8", newline="")
PYEOF
}

snapshot_text() { # $1=json entry  $2=key → 临时文件路径（stdout）
  "$PY" - "$1" "$2" <<'PYEOF'
import json, sys, pathlib, tempfile, os
e = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
text = e[sys.argv[2]]
fd, p = tempfile.mkstemp(dir=os.environ.get("TMPDIR", None), suffix=".txt")
pathlib.Path(p).write_text(text, encoding="utf-8", newline="")
os.close(fd)
print(p)
PYEOF
}
# 同上：路径尾部 \r 剥净（CRLF stdout 翻译）。
snapshot_text() { _snapshot_text_impl "$@" | tr -d '\r'; }
_snapshot_text_impl() { # $1=json entry  $2=key → 临时文件路径（stdout）
  "$PY" - "$1" "$2" <<'PYEOF'
import json, sys, pathlib, tempfile, os
e = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
text = e[sys.argv[2]]
fd, p = tempfile.mkstemp(dir=os.environ.get("TMPDIR", None), suffix=".txt")
pathlib.Path(p).write_text(text, encoding="utf-8", newline="")
os.close(fd)
print(p)
PYEOF
}

# Windows 原生 python 的 print 产出 CRLF；命令替换剥 \n 留 \r，必须出口剥净。
read_field() { "$PY" -c 'import json,sys;print(json.loads(open(sys.argv[1],encoding="utf-8").read())[sys.argv[2]])' "$1" "$2" | tr -d '\r'; }

extract_tree() { # $1=dest
  mkdir -p "$1"
  git -C "$REPO" archive "$BASE" | tar -x -C "$1"
}

# 统一测试执行：$1=run dir  $2=entry json  $3=log path → rc
run_tests() {
  local d="$1" e="$2" log="$3" rc
  local pkg features args
  pkg="$(read_field "$e" _package)"; features="$(read_field "$e" _features)"
  args="$(read_field "$e" _args)"; local t; t="$(read_field "$e" _timeout_s)"
  local featargs=""
  [[ -n "$features" ]] && featargs="--features $features"
  set +e
  (cd "$d" && CARGO_TARGET_DIR="$WORK/target" timeout "$t" \
    cargo $TOOLCHAIN test -p "$pkg" $featargs $args) >"$log" 2>&1
  rc=$?
  set -e
  echo "$rc"
}

classify() { # $1=rc  $2=log → verdict
  local rc="$1" log="$2"
  if [[ "$rc" == "0" ]]; then echo "not_killed";
  elif [[ "$rc" == "124" ]]; then echo "timeout";
  elif grep -qE 'could not compile|error\[E[0-9]+\]' "$log" 2>/dev/null; then echo "compile_error";
  else echo "killed"; fi
}

# —— 组装运行结果 JSON ——
assemble() { # $1=out path
  "$PY" - "$1" "$WORK/entries" "$WORK/logs" "$BASE_SHA" "$MUTRUNNER_VERSION" "$TOOLCHAIN" <<'PYEOF'
import json, sys, pathlib
out, entries, logs, sha, ver, tc = sys.argv[1], pathlib.Path(sys.argv[2]), pathlib.Path(sys.argv[3]), *sys.argv[4:]
mutants = []
for e in sorted(entries.glob("*.json")):
    d = json.loads(e.read_text(encoding="utf-8"))
    i = d["id"]
    r = {}
    for phase in ("red", "green"):
        rcfile = logs / f"{i}-{phase}.rc"
        if rcfile.exists():
            r[phase] = {"rc": int(rcfile.read_text().strip()),
                        "log": str(logs / f"{i}-{phase}.log")}
    mutants.append({"id": i, "group": d["group"], "expected": d["expected"],
                    "patch_applied": bool(d["_patch"]), "result": r})
doc = {"meta": {"runner_version": ver, "toolchain": tc, "base_sha": sha,
                "manifest": "docs/audit/mutation/mutants.json"},
       "mutants": mutants}
p = pathlib.Path(out)
p.write_text(json.dumps(doc, ensure_ascii=False, indent=1), encoding="utf-8", newline="")
print(f"results → {p}")
PYEOF
}

case "$MODE" in
  list)
    "$PY" - "$MANIFEST" <<'PYEOF'
import json, sys, pathlib
m = json.loads(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8"))
print(f"{'ID':<16} {'grp':<9} {'exp':<8} patch  description")
for x in m["mutants"]:
    kp = "pr" + str(x["kill_patch"]["pr"]) if x.get("kill_patch") else "-"
    print(f"{x['id']:<16} {x['group']:<9} {x['expected']:<8} {kp:<6} {x['description']}")
PYEOF
    ;;

  dryrun)
    echo "== 预检 base=$BASE_SHA（清单锚唯一性 + kill_patch 应用）=="
    select_entries
    PRE="$WORK/preflight"
    rm -rf "$PRE"; extract_tree "$PRE"
    fail=0
    count_anchor() { "$PY" - "$1" "$2" <<'PYEOF' | tr -d '\r'
import sys, pathlib
print(pathlib.Path(sys.argv[1]).read_text(encoding="utf-8", newline="").count(pathlib.Path(sys.argv[2]).read_text(encoding="utf-8", newline="")))
PYEOF
}
    for e in "$WORK"/entries/*.json; do
      id="$(basename "$e" .json)"
      file="$(read_field "$e" file)"
      [[ -f "$PRE/$file" ]] || { echo "FAIL $id: 文件不存在 $file"; fail=1; continue; }
      oldf="$(snapshot_text "$e" old)"
      c="$(count_anchor "$PRE/$file" "$oldf")" || c=ERR
      if [[ "$c" == "1" ]]; then st="ok"; elif [[ "$c" == "ERR" ]]; then st="READ-FAIL"; fail=1; else st="命中${c}次"; fail=1; fi
      printf "%-16s %s:%s 锚 %s\n" "$id" "$file" "$(read_field "$e" line)" "$st"
      rm -f "$oldf"
    done
    # kill_patch 预检：把补丁逐个应用到预检树，再验 patched 锚
    declare -A SEEN_PATCH=()
    for e in "$WORK"/entries/*.json; do
      id="$(basename "$e" .json)"
      patch="$(read_field "$e" _patch)"
      [[ -n "$patch" ]] || continue
      patchfile="$REPO/$patch"
      [[ -f "$patchfile" ]] || { echo "FAIL $id: patch 缺失 $patch"; fail=1; continue; }
      if [[ -z "${SEEN_PATCH[$patch]:-}" ]]; then
        git -C "$REPO" apply --directory "${PRE#"$REPO"/}" --whitespace=nowarn "$patch" \
          || { echo "FAIL: patch 应用失败 $patch"; fail=1; continue; }
        SEEN_PATCH[$patch]=1
        echo "patch 应用成功: $patch"
      fi
      file="$(read_field "$e" file)"
      aoldf="$(snapshot_text "$e" _anchor_old)"; anewf="$(snapshot_text "$e" _anchor_new)"
      c="$(count_anchor "$PRE/$file" "$aoldf")"
      if [[ "$c" == "1" ]]; then st="ok"; else st="命中${c}次"; fail=1; fi
      printf "%-16s patched 锚 %s\n" "$id" "$st"
      rm -f "$aoldf" "$anewf"
    done
    [[ "$KEEP_WORK" == 1 ]] || rm -rf "$PRE"
    [[ "$fail" == 0 ]] && echo "== 预检通过 ==" || die "预检失败"
    ;;

  baseline)
    name="${SELECTOR#baseline:}"
    select_entries
    e="$(ls "$WORK"/entries/*.json | head -1)"
    d="$WORK/run-baseline-$name"
    echo "== 组基线 $name（原码绿对照）base=$BASE_SHA =="
    rm -rf "$d"; extract_tree "$d"
    rc="$(run_tests "$d" "$e" "$WORK/logs/baseline-$name.log")"
    echo "$rc" > "$WORK/logs/baseline-$name.rc"
    echo "rc=$rc（$(classify "$rc" "$WORK/logs/baseline-$name.log")）→ $WORK/logs/baseline-$name.log"
    [[ "$rc" == "0" ]] || { tail -30 "$WORK/logs/baseline-$name.log"; die "组基线应为绿"; }
    [[ "$KEEP_WORK" == 1 ]] || rm -rf "$d"
    ;;

  run)
    select_entries
    echo "== mutation-runner v$MUTRUNNER_VERSION base=$BASE_SHA toolchain=$TOOLCHAIN target=$WORK/target =="
    overall_fail=0
    for e in "$WORK"/entries/*.json; do
      id="$(basename "$e" .json)"
      file="$(read_field "$e" file)"
      patch="$(read_field "$e" _patch)"
      d="$WORK/run/$id"
      echo "---- [$id] $(read_field "$e" description)"
      rm -rf "$d"; extract_tree "$d"
      if [[ -n "$patch" ]]; then
        git -C "$REPO" apply --directory "${d#"$REPO"/}" --whitespace=nowarn "$REPO/$patch" \
          || { echo "FAIL $id: kill_patch 应用失败"; overall_fail=1; continue; }
        echo "  patch: $patch 已应用（kill-patch 验证跑）"
      fi
      oldf="$(snapshot_text "$e" _anchor_old)"; newf="$(snapshot_text "$e" _anchor_new)"
      apply_mutation "$d/$file" "$oldf" "$newf" || { echo "FAIL $id: 锚命中失败"; overall_fail=1; continue; }
      touch "$d/$file"
      rc="$(run_tests "$d" "$e" "$WORK/logs/$id-red.log")"
      echo "$rc" > "$WORK/logs/$id-red.rc"
      verdict="$(classify "$rc" "$WORK/logs/$id-red.log")"
      # 绿对照 = 全新解压 + 补丁单次应用 + touch（mtime 纪律）：与红相同树、只差
      # 变异。不能在红相树上原地还原——若补丁不碰被变异文件，原地还原后再 apply
      # 会把补丁打两次（wave2 后续实测 E0428 重复定义）。
      rm -rf "$d"; extract_tree "$d"
      if [[ -n "$patch" ]]; then
        git -C "$REPO" apply --directory "${d#"$REPO"/}" --whitespace=nowarn "$REPO/$patch"
      fi
      touch "$d/$file"
      rc2="$(run_tests "$d" "$e" "$WORK/logs/$id-green.log")"
      echo "$rc2" > "$WORK/logs/$id-green.rc"
      verdict2="$(classify "$rc2" "$WORK/logs/$id-green.log")"
      red_summary="$("$PY" -c "import sys,re;ls=[l.strip() for l in open(sys.argv[1],encoding='utf-8',errors='replace') if re.match(r'(test .*(FAILED|ok))|test result:|error(\[|:)',l.strip())];print(' | '.join(ls[-6:])[:400])" "$WORK/logs/$id-red.log" 2>/dev/null || true)"
      printf "  红 rc=%s（%s）  绿对照 rc=%s（%s）\n" "$rc" "$verdict" "$rc2" "$verdict2"
      [[ -n "$red_summary" ]] && printf "  红摘要: %s\n" "$red_summary"
      [[ "$verdict2" == "not_killed" ]] || { echo "  WARN: 绿对照异常（应为 not_killed）"; overall_fail=1; }
      [[ "$KEEP_WORK" == 1 ]] || rm -rf "$d"
      rm -f "$oldf" "$newf"
    done
    assemble "$WORK/results.json"
    [[ -n "$EMIT" ]] && { assemble "$EMIT"; } || true
    echo "== 完成。logs=$WORK/logs results=$WORK/results.json（--emit 已另存）=="
    exit "$overall_fail"
    ;;
esac
