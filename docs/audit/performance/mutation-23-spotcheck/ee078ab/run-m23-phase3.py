# -*- coding: utf-8 -*-
"""Phase 3: ①两个等价变异候选的全测试目标电池（全绿=现有套件无人判别，实证）；
②E2E 抽查 3 只：全新 git-archive 快照按台账 reproduce 命令直跑（红=复现 killed）。"""
import json, os, re, subprocess, tarfile, io, time

ROOT = os.getcwd()
BASE = os.path.join(ROOT, "verify", "2026-12-20-final", "mutation-23")
WORK = os.path.join(BASE, "work")
E2E = os.path.join(BASE, "e2e")
MANUAL = os.path.join(BASE, "manual")
LOG = os.path.join(BASE, "driver.log")

def log(msg):
    line = f"[{time.strftime('%H:%M:%S')}] {msg}"
    print(line, flush=True)
    with open(LOG, "a", encoding="utf-8") as f:
        f.write(line + "\n")

inp = json.load(open(os.path.join(BASE, "inputs-23.json"), encoding="utf-8"))
MUTANTS = inp["mutants"]

def parse_log(t):
    ran = re.findall(r"^test\s+(\S+)\s+\.\.\.\s+(ok|FAILED)", t, re.M)
    res = re.search(r"test result: (\w+)\. (\d+) passed; (\d+) failed", t)
    return ran, (res.groups() if res else None)

def run(work, cmd, logp, timeout=900):
    env = dict(os.environ, CARGO_TARGET_DIR=os.path.join(work, "target"))
    t0 = time.time()
    p = subprocess.run(cmd, cwd=work, env=env, capture_output=True, text=True,
                       encoding="utf-8", errors="replace", timeout=timeout)
    out = (p.stdout or "") + (p.stderr or "")
    dt = time.time() - t0
    os.makedirs(os.path.dirname(logp), exist_ok=True)
    open(logp, "w", encoding="utf-8").write(out)
    open(logp + ".rc", "w").write(str(p.returncode))
    ran, res = parse_log(out)
    log(f"  rc={p.returncode} result={res} ran={len(ran)} ({dt:.0f}s) -> {os.path.relpath(logp, BASE)}")
    return p.returncode, out, ran, res

def load(work, rel):
    return open(os.path.join(work, rel.replace("/", os.sep)), encoding="utf-8", newline="").read()

def save(work, rel, s):
    open(os.path.join(work, rel.replace("/", os.sep)), "w", encoding="utf-8", newline="").write(s)

results = {}

# ── ①a rread-02 全目标电池 ────────────────────────────────────────────────
rel = MUTANTS["M-rread-02"]["file"]
head = load(WORK, rel)
assert head.count(MUTANTS["M-rread-02"]["old"]) == 1
save(WORK, rel, head.replace(MUTANTS["M-rread-02"]["old"], MUTANTS["M-rread-02"]["new"]))
log("rread-02 battery: mutation applied")
rc1, _, ran1, res1 = run(WORK, ["cargo", "+1.96.0", "test", "-p", "udf-skeleton-infra",
                                "--features", "view,runtime", "--test", "view_region_wire"],
                         os.path.join(MANUAL, "M-rread-02", "battery-view_region_wire.log"))
rc2, _, ran2, res2 = run(WORK, ["cargo", "+1.96.0", "test", "-p", "udf-skeleton-infra",
                                "--features", "view,runtime", "--test", "view_bridge_test"],
                         os.path.join(MANUAL, "M-rread-02", "battery-view_bridge_test.log"))
save(WORK, rel, head)
log("rread-02 battery done; work restored")
results["M-rread-02"] = {"view_region_wire": {"rc": rc1, "result": res1, "ran": len(ran1)},
                         "view_bridge_test": {"rc": rc2, "result": res2, "ran": len(ran2)}}

# ── ①b json-01 全目标电池 ────────────────────────────────────────────────
rel = MUTANTS["M-json-01"]["file"]
head = load(WORK, rel)
assert head.count(MUTANTS["M-json-01"]["old"]) == 1
save(WORK, rel, head.replace(MUTANTS["M-json-01"]["old"], MUTANTS["M-json-01"]["new"]))
log("json-01 battery: mutation applied")
rc3, _, ran3, res3 = run(WORK, ["cargo", "+1.96.0", "test", "-p", "udf-std-ext",
                                "--features", "json", "--test", "json"],
                         os.path.join(MANUAL, "M-json-01", "battery-json.log"))
rc4, _, ran4, res4 = run(WORK, ["cargo", "+1.96.0", "test", "-p", "udf-std-ext",
                                "--features", "json", "--test", "g25_json_priority"],
                         os.path.join(MANUAL, "M-json-01", "battery-g25_json_priority.log"))
save(WORK, rel, head)
log("json-01 battery done; work restored")
results["M-json-01"] = {"json": {"rc": rc3, "result": res3, "ran": len(ran3)},
                        "g25_json_priority": {"rc": rc4, "result": res4, "ran": len(ran4)}}

# ── ② E2E 抽查：全新快照 × 3 ────────────────────────────────────────────
E2E_IDS = ["M-skel-lint-02", "M-fsx-02", "M-logfac-02"]
FACES = {"M-skel-lint-02": (["cargo", "+1.96.0", "test", "-p", "udf-skeleton", "--test", "lint"],
                            "first_error_short_circuits_and_keeps_prior_mutations"),
         "M-fsx-02":       (["cargo", "+1.96.0", "test", "-p", "udf-std-ext", "--test", "fsx"],
                            "temp_dir_drop_removes_tree"),
         "M-logfac-02":    (["cargo", "+1.96.0", "test", "-p", "udf-skeleton-infra",
                             "--features", "log", "--test", "logx_channels"],
                            "secrets_masked_at_single_choke_point_for_every_channel")}

def fsx_block_from(src):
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

EV = {
    "M-skel-lint-02": ("            err.stage_ordinal.get_or_insert(ordinal);\n            return Err(err);",
                       "            err.stage_ordinal.get_or_insert(ordinal);"),
}

os.makedirs(E2E, exist_ok=True)
for mid in E2E_IDS:
    d = os.path.join(E2E, mid)
    if not os.path.exists(os.path.join(d, "Cargo.toml")):
        ps = subprocess.run(["git", "archive", "HEAD"], capture_output=True, cwd=ROOT)
        assert ps.returncode == 0
        with tarfile.open(fileobj=io.BytesIO(ps.stdout)) as tf:
            tf.extractall(d)
    rel = MUTANTS[mid]["file"]
    head = load(d, rel)
    if mid in EV:
        old, new = EV[mid]
        assert head.count(old) == 1, f"{mid} evolved anchor count={head.count(old)}"
        note = "evolved"
    elif mid == "M-fsx-02":
        old, new = fsx_block_from(head), "        let _ = &self.path;"
        assert head.count(old) == 1
        note = "evolved-block"
    else:
        old, new = MUTANTS[mid]["old"], MUTANTS[mid]["new"]
        assert head.count(old) == 1
        note = "canonical"
    save(d, rel, head.replace(old, new))
    cmd, filt = FACES[mid]
    rc, out, ran, res = run(d, cmd + [filt],
                            os.path.join(E2E, mid, "reproduce-red.log"))
    hit = [r for r in ran if filt in r[0]]
    ok = (rc != 0 and any(r[1] == "FAILED" for r in hit))
    results.setdefault(mid, {})["e2e"] = {"anchor": note, "rc": rc, "ran": len(ran),
                                          "hit": len(hit),
                                          "verdict": "REPRODUCED-killed" if ok else "MISMATCH"}
    log(f"E2E {mid} [{note}]: {'REPRODUCED (red rc=%d)' % rc if ok else 'MISMATCH'}")

json.dump(results, open(os.path.join(BASE, "phase3.json"), "w", encoding="utf-8"),
          ensure_ascii=False, indent=1)
log("=== PHASE3 DONE ===")
