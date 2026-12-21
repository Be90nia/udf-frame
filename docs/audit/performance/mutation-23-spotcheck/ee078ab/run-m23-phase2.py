# -*- coding: utf-8 -*-
"""Phase 2: 修复 fsx-02（块提取 off-by-one）与 viewb-02（杀手在 view_bridge_test 目标），
复用 phase1 work 快照。配方/断言与 run-m23.py 一致。"""
import json, os, re, subprocess, time

ROOT = os.getcwd()
BASE = os.path.join(ROOT, "verify", "2026-12-20-final", "mutation-23")
WORK = os.path.join(BASE, "work")
MANUAL = os.path.join(BASE, "manual")
LOG = os.path.join(BASE, "driver.log")

def log(msg):
    line = f"[{time.strftime('%H:%M:%S')}] {msg}"
    print(line, flush=True)
    with open(LOG, "a", encoding="utf-8") as f:
        f.write(line + "\n")

inp = json.load(open(os.path.join(BASE, "inputs-23.json"), encoding="utf-8"))
MUTANTS = inp["mutants"]

def fsx_block():
    src = open(os.path.join(WORK, "std-ext", "src", "fsx.rs"), encoding="utf-8").read()
    impl_at = src.index("impl Drop for TempDir")
    start = src.index("        if let Err(failure) = rm_all(&self.path) {", impl_at)
    depth, i, end = 0, start, None
    while True:
        seg = src[i:]
        m = re.search(r"[{}]", seg)
        j = i + m.start()
        if src[j] == "{": depth += 1
        else:
            depth -= 1
            if depth == 0:
                end = j
                break
        i = j + 1
    return src[start:end+1]

HEAD_CONTENT = {}
for rel in ["std-ext/src/fsx.rs", "skeleton-infra/src/view.rs"]:
    HEAD_CONTENT[rel] = open(os.path.join(WORK, rel.replace("/", os.sep)),
                             encoding="utf-8", newline="").read()

def restore(rel):
    open(os.path.join(WORK, rel.replace("/", os.sep)), "w", encoding="utf-8", newline="").write(HEAD_CONTENT[rel])

def parse_log(t):
    ran = re.findall(r"^test\s+(\S+)\s+\.\.\.\s+(ok|FAILED)", t, re.M)
    nrun = re.search(r"running (\d+) tests?", t)
    return ran, (int(nrun.group(1)) if nrun else 0)

def run_case(rel, cmd, filt, phase, timeout=900):
    d = os.path.join(MANUAL, "PHASE2")
    os.makedirs(d, exist_ok=True)
    logp = os.path.join(d, f"{phase}-{filt}.log")
    env = dict(os.environ, CARGO_TARGET_DIR=os.path.join(WORK, "target"))
    t0 = time.time()
    p = subprocess.run(cmd, cwd=WORK, env=env, capture_output=True, text=True,
                       encoding="utf-8", errors="replace", timeout=timeout)
    rc, out = p.returncode, (p.stdout or "") + (p.stderr or "")
    dt = time.time() - t0
    open(logp, "w", encoding="utf-8").write(out)
    open(logp + ".rc", "w").write(str(rc))
    ran, nrun = parse_log(out)
    hit = [r for r in ran if filt in r[0]]
    status = ("FAIL" if any(r[1] == "FAILED" for r in hit)
              else "ok" if hit and all(r[1] == "ok" for r in hit)
              else "NO_MATCH" if not ran else "PARTIAL")
    log(f"  {phase} filt={filt} rc={rc} nrun={nrun} hit={len(hit)} {status} ({dt:.0f}s)")
    return {"rc": rc, "nrun": nrun, "hit": len(hit), "status": status,
            "log": os.path.relpath(logp, BASE).replace(os.sep, "/")}

res = {}
# ── fsx-02（修复后的整块剥除）─────────────────────────────────────────────
rel = "std-ext/src/fsx.rs"
restore(rel)
blk = fsx_block()
assert HEAD_CONTENT[rel].count(blk) == 1
open(os.path.join(WORK, rel.replace("/", os.sep)), "w", encoding="utf-8", newline="").write(
    HEAD_CONTENT[rel].replace(blk, "        let _ = &self.path;"))
log("fsx-02 applied (evolved block elided)")
red = run_case(rel, ["cargo", "+1.96.0", "test", "-p", "udf-std-ext", "--test", "fsx",
                     "temp_dir_drop_removes_tree"], "temp_dir_drop_removes_tree", "red")
restore(rel)
if red["status"] == "FAIL":
    green = run_case(rel, ["cargo", "+1.96.0", "test", "-p", "udf-std-ext", "--test", "fsx",
                           "temp_dir_drop_removes_tree"], "temp_dir_drop_removes_tree", "green")
    verdict = "killed" if green["rc"] == 0 and green["status"] == "ok" else "inconclusive"
else:
    green, verdict = None, "survived-candidate" if red["status"] == "ok" else "broken-run"
res["M-fsx-02"] = {"verdict": verdict, "anchor": "evolved(block)", "runs": [red, green]}

# ── viewb-02（杀手真身目标 view_bridge_test）─────────────────────────────
rel = "skeleton-infra/src/view.rs"
restore(rel)
x = MUTANTS["M-viewb-02"]
s = open(os.path.join(WORK, rel.replace("/", os.sep)), encoding="utf-8", newline="").read()
assert s == HEAD_CONTENT[rel] and s.count(x["old"]) == 1
open(os.path.join(WORK, rel.replace("/", os.sep)), "w", encoding="utf-8", newline="").write(
    s.replace(x["old"], x["new"]))
log("viewb-02 applied (projection_runs fetch_add 1→0)")
red = run_case(rel, ["cargo", "+1.96.0", "test", "-p", "udf-skeleton-infra",
                     "--features", "view,runtime", "--test", "view_bridge_test",
                     "narrow_input_leaks_stale_and_is_detectable"],
               "narrow_input_leaks_stale_and_is_detectable", "red")
restore(rel)
if red["status"] == "FAIL":
    green = run_case(rel, ["cargo", "+1.96.0", "test", "-p", "udf-skeleton-infra",
                           "--features", "view,runtime", "--test", "view_bridge_test",
                           "narrow_input_leaks_stale_and_is_detectable"],
                     "narrow_input_leaks_stale_and_is_detectable", "green")
    verdict = "killed" if green["rc"] == 0 and green["status"] == "ok" else "inconclusive"
else:
    green, verdict = None, "survived-candidate" if red["status"] == "ok" else "broken-run"
res["M-viewb-02"] = {"verdict": verdict, "anchor": "canonical", "runs": [red, green]}

# 并入总 summary.json
summary = json.load(open(os.path.join(BASE, "summary.json"), encoding="utf-8"))
summary.update(res)
json.dump(summary, open(os.path.join(BASE, "summary.json"), "w", encoding="utf-8"),
          ensure_ascii=False, indent=1)
log(f"PHASE2 DONE: " + ", ".join(f"{k}={v['verdict']}" for k, v in res.items()))
