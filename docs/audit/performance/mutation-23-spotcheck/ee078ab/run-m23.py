# -*- coding: utf-8 -*-
"""M1 (#335 C-节): 23 只同源污染 survivor 逐只 --direct 复核。

配方沿用 b5（verify/2026-12-19-gaps/b5-mutation/run-b5.sh）：
git-archive HEAD 隔离快照 + 精确文本单点变异 + 登记杀手红相 + 还原绿对照。
差异：单一共享快照（apply 前后 assert 锚文本）替代每变异新鲜解压，
日志 guard = 杀手测试名必须实际 FAILED/ok（防过滤器错配假绿/假红）。
canonical mutants.json 冻结不动；产物只写 verify/2026-12-20-final/mutation-23/。
"""
import json, os, re, subprocess, sys, tarfile, time, io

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

# ── 输入：canonical 冻结文件的 23 只拷贝（inputs-23.json，只读参照）──────────
inp = json.load(open(os.path.join(BASE, "inputs-23.json"), encoding="utf-8"))
GROUPS, MUTANTS = inp["groups"], inp["mutants"]

# 每只的运行面：pkg/features/--lib|--test target；killer 过滤器取 killers 尾段
RUNFACE = {
    "M-skel-ns-02":   ("udf-skeleton-infra", "compose",       "test", "effect_namespace"),
    "M-skel-sub-02":  ("udf-skeleton",       "",              "test", "subscription_teardown"),
    "M-skel-sink-01": ("udf-skeleton",       "",              "test", "sink_lease_upto"),
    "M-skel-clock-02":("udf-skeleton",       "",              "lib",  None),
    "M-skel-config-02":("udf-skeleton",      "",              "lib",  None),
    "M-skel-lint-02": ("udf-skeleton",       "",              "test", "lint"),
    "M-skel-lint-03": ("udf-skeleton",       "",              "test", "lint"),
    "M-timefmt-02":   ("udf-std-ext",        "",              "lib",  None),
    "M-encode-01":    ("udf-std-ext",        "",              "lib",  None),
    "M-encode-02":    ("udf-std-ext",        "",              "lib",  None),
    "M-fsx-02":       ("udf-std-ext",        "",              "test", "fsx"),
    "M-hash-02":      ("udf-std-ext",        "",              "lib",  None),
    "M-id-03":        ("udf-std-ext",        "",              "test", "id"),
    "M-iter-02":      ("udf-std-ext",        "",              "lib",  None),
    "M-json-01":      ("udf-std-ext",        "json",          "test", "json"),
    "M-paths-02":     ("udf-std-ext",        "",              "lib",  None),
    "M-retry-02":     ("udf-std-ext",        "",              "test", "retry"),
    "M-text-02":      ("udf-std-ext",        "",              "lib",  None),
    "M-simrt-02":     ("udf-skeleton-infra", "testing",       "lib",  None),
    "M-pmock-02":     ("udf-skeleton-infra", "testing",       "test", "parse_mock_contracts"),
    "M-viewb-02":     ("udf-skeleton-infra", "view,runtime",  "test", "view_region_wire"),
    "M-rread-02":     ("udf-skeleton-infra", "view,runtime",  "test", "view_region_wire"),
    "M-logfac-02":    ("udf-skeleton-infra", "log",           "test", "logx_channels"),
}
# 组序执行（同 crate 连续跑共享 target 缓存）
ORDER = ["M-skel-sub-02","M-skel-sink-01","M-skel-clock-02","M-skel-config-02",
         "M-skel-lint-02","M-skel-lint-03",
         "M-timefmt-02","M-encode-01","M-encode-02","M-fsx-02","M-hash-02",
         "M-id-03","M-iter-02","M-json-01","M-paths-02","M-retry-02","M-text-02",
         "M-skel-ns-02","M-simrt-02","M-pmock-02","M-viewb-02","M-rread-02","M-logfac-02"]
assert sorted(ORDER) == sorted(RUNFACE) == sorted(MUTANTS)

# ── 锚点漂移覆写（HEAD ee078ab 演化形状；等值变异）─────────────────────────
EVOLVED = {}
# lint-02：return 剥除（ evolved 块多一行 stage_ordinal 归属）
EVOLVED["M-skel-lint-02"] = (
    "            err.stage_ordinal.get_or_insert(ordinal);\n            return Err(err);",
    "            err.stage_ordinal.get_or_insert(ordinal);",
    "lint.rs:704-708 evolved（G11-D3 归属行新增，等值剥除 return Err）",
)
# fsx-02：Drop 整块剥除（evolved 增 armed/NotFound-silent/Silent 诊断三守卫）
def _fsx_blocks():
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
EVOLVED["M-fsx-02"] = None  # 块文本在快照建好后程序化提取

head_sha = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True,
                          text=True, cwd=ROOT).stdout.strip()
log(f"HEAD={head_sha}  WORK={WORK}")

# ── 快照（git archive HEAD，不带 .git；HEAD 内容另存内存做还原基准）─────────
if not os.path.exists(os.path.join(WORK, "Cargo.toml")):
    os.makedirs(WORK, exist_ok=True)
    ps = subprocess.run(["git", "archive", "HEAD"], capture_output=True, cwd=ROOT)
    assert ps.returncode == 0, ps.stderr
    with tarfile.open(fileobj=io.BytesIO(ps.stdout)) as tf:
        tf.extractall(WORK)
    log("snapshot extracted")

HEAD_CONTENT = {}
for mid, (pkg, feats, face, target) in RUNFACE.items():
    rel = MUTANTS[mid]["file"]
    p = os.path.join(WORK, rel.replace("/", os.sep))
    HEAD_CONTENT.setdefault(rel, open(p, encoding="utf-8", newline="").read())
if EVOLVED["M-fsx-02"] is None:
    blk = _fsx_blocks()
    EVOLVED["M-fsx-02"] = (blk, "        let _ = &self.path;",
                           f"fsx.rs TempDir::drop evolved 块（{blk.count(chr(10))+1} 行）整体剥除，等值=Drop 不清理")
for mid, (o, n, note) in EVOLVED.items():
    txt = HEAD_CONTENT[MUTANTS[mid]["file"]]
    assert txt.count(o) == 1, f"{mid} evolved anchor count={txt.count(o)}"
    log(f"{mid}: evolved anchor OK — {note}")

def restore(rel):
    p = os.path.join(WORK, rel.replace("/", os.sep))
    open(p, "w", encoding="utf-8", newline="").write(HEAD_CONTENT[rel])

def apply_mut(mid):
    rel = MUTANTS[mid]["file"]
    old, new = EVOLVED.get(mid, (MUTANTS[mid]["old"], MUTANTS[mid]["new"]))[:2]
    p = os.path.join(WORK, rel.replace("/", os.sep))
    s = open(p, encoding="utf-8", newline="").read()
    assert s == HEAD_CONTENT[rel], f"{mid}: file not pristine before apply"
    assert s.count(old) == 1, f"{mid}: anchor count={s.count(old)}"
    open(p, "w", encoding="utf-8", newline="").write(s.replace(old, new))
    s2 = open(p, encoding="utf-8", newline="").read()
    assert s2 != s and old not in s2, f"{mid}: apply did not land"
    return True

def parse_log(t):
    ran = re.findall(r"^test\s+(\S+)\s+\.\.\.\s+(ok|FAILED)", t, re.M)
    nrun = re.search(r"running (\d+) tests?", t)
    return ran, (int(nrun.group(1)) if nrun else 0)

def run_case(mid, killer, phase, timeout=900):
    pkg, feats, face, target = RUNFACE[mid]
    filt = killer.split("::")[-1]
    d = os.path.join(MANUAL, mid)
    os.makedirs(d, exist_ok=True)
    logp = os.path.join(d, f"{phase}-{filt}.log")
    cmd = ["cargo", "+1.96.0", "test", "-p", pkg]
    if feats: cmd += ["--features", feats]
    cmd += ["--lib"] if face == "lib" else ["--test", target]
    cmd += [filt]
    env = dict(os.environ, CARGO_TARGET_DIR=os.path.join(WORK, "target"))
    t0 = time.time()
    try:
        p = subprocess.run(cmd, cwd=WORK, env=env, capture_output=True,
                           text=True, encoding="utf-8", errors="replace", timeout=timeout)
        rc, out = p.returncode, (p.stdout or "") + (p.stderr or "")
    except subprocess.TimeoutExpired as e:
        rc, out = 124, f"TIMEOUT after {timeout}s\n{(e.stdout or b'').decode(errors='replace') if isinstance(e.stdout, bytes) else (e.stdout or '')}"
    dt = time.time() - t0
    open(logp, "w", encoding="utf-8").write(out)
    open(logp + ".rc", "w").write(str(rc))
    ran, nrun = parse_log(out)
    # 命中断言：过滤器必须真实跑到该杀手测试（防错配假绿/假红）
    hit = [r for r in ran if filt in r[0]]
    compiled = "Compiling" in out
    status = ("FAIL" if any(r[1] == "FAILED" for r in hit)
              else "ok" if hit and all(r[1] == "ok" for r in hit)
              else "COMPILE_ERR" if rc not in (0, 101, 124) and not ran
              else "NO_MATCH" if not ran else "PARTIAL")
    log(f"  {mid} {phase} filt={filt} rc={rc} nrun={nrun} hit={len(hit)} {status} ({dt:.0f}s)")
    return {"killer": killer, "filter": filt, "phase": phase, "rc": rc,
            "nrun": nrun, "hit": len(hit), "status": status, "secs": round(dt),
            "log": os.path.relpath(logp, BASE).replace(os.sep, "/")}

summary = {}
for mid in ORDER:
    x = MUTANTS[mid]
    rel = x["file"]
    log(f"== {mid} ({x['group']}, {rel})")
    try:
        restore(rel)
        apply_mut(mid)
        results = []
        verdict = None
        killers = x.get("killers") or []
        first_red = None
        for k in killers:
            r = run_case(mid, k, "red")
            results.append(r)
            if r["status"] == "FAIL" and r["rc"] != 0 and first_red is None:
                first_red = r
            elif r["rc"] == 124:
                verdict = "timeout-uncertain" if first_red is None else verdict
        if first_red is not None:
            # 还原绿对照：同命令同 cwd，仅源还原——差值归因补丁
            restore(rel)
            assert open(os.path.join(WORK, rel.replace("/", os.sep)), encoding="utf-8", newline="").read() == HEAD_CONTENT[rel]
            g = run_case(mid, first_red["killer"], "green")
            verdict = "killed" if g["rc"] == 0 and g["status"] == "ok" else "inconclusive"
        else:
            verdict = ("survived-candidate" if all(r["status"] in ("ok", "PARTIAL") for r in results)
                       else "broken-run")
        restore(rel)
    except AssertionError as e:
        verdict, results = "anchor-error", [{"error": str(e)}]
        log(f"  !! {mid} ANCHOR ERROR: {e}")
    summary[mid] = {"verdict": verdict, "runs": results,
                    "anchor": "evolved" if mid in EVOLVED else "canonical"}
    json.dump(summary, open(os.path.join(BASE, "summary.json"), "w", encoding="utf-8"),
              ensure_ascii=False, indent=1)

log("=== PHASE1 DONE ===")
kc = sum(1 for v in summary.values() if v["verdict"] == "killed")
sc = sum(1 for v in summary.values() if v["verdict"] == "survived-candidate")
log(f"killed={kc} survived-candidate={sc} other={len(summary)-kc-sc}")
for mid, v in summary.items():
    log(f"{mid}: {v['verdict']}  runs={[(r.get('status'), r.get('rc'), r.get('filter')) for r in v['runs']]}")
