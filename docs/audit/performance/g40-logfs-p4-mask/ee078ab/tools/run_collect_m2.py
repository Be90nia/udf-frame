# -*- coding: utf-8 -*-
"""#266 P3/P4 补证臂采集驱动（证据包 tools/run_collect_m2.py；2026-12-21
gh-335 审计复核入库，两包同一套）。

上游：verify/2026-12-20-final/run_collect_m2.py（原始采集会话脚本）。本副本仅
改工作区定位：原版 ROOT=脚本目录，本副本 ROOT=<包根>/repro-collect/（重跑
工作区，verify 侧布局重建于其中，归档件零触碰）。其余（SHA 钉值断言、有效性
门、互斥检查、协议）逐行未动。采集依赖本机：Windows、rustup 1.96.0、
reproduce.sh 路径 B1-B4 已就位的快照与构建；重跑读数因机器/盘而异，不与归档
值比较。

双面共用（P3 flush 策略 / P4 mask on-off）。协议：#333 同二进制状态臂配对 +
#335 判定序。逐 run 单位置过滤器直调 exe（CRITERION_HOME env 逐 run 重定向，
探针已验证生效）；有效性门：rc==0 + stderr 含 Benchmarking/Analyzing +
estimates/sample json mtime >= run 起点 + 样本数==20；互斥检查
（cargo/rustc/clippy/被测 exe 残留 → 等待 → DEFERRED 补跑）。

预注册：p3-flush/prereg.md、p4-mask/prereg.md（v1.1，采集前冻结）。
"""
import csv
import datetime as dt
import glob
import hashlib
import json
import os
import shutil
import statistics
import subprocess
import time

BASE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))  # 包根
ROOT = os.path.join(BASE, "repro-collect")  # 重跑工作区：verify 侧布局重建于此
ISO = os.path.join(ROOT, "m2-iso")
PKG = os.path.join(ISO, "skeleton-infra")
CRIT_HOME = os.path.join(ISO, "crit-home")
TU = os.path.join(PKG, "benches", "infra_g40_p3p4.rs")
TU_SHA = "48bfce3422967d0689639669b0d56c150b093003d6a5fae161b1df6d98759cf6"
CARGO_TOML_SHA = "948a3d8a61baa6898e8bcc9d8829912b221e3e4a8e1d394f748f7aa02d57a149"
EXE_GLOB = os.path.join(ISO, "target-bench", "release", "deps", "infra_g40_p3p4-*.exe")
ROUND_ORDER_EVEN_P3 = ["flushalways_line_128b", "flushauto_batch_128b", "flushnever_raw_128b"]
ROUND_ORDER_EVEN_P4 = [
    "maskon_commit_128b", "maskoff_commit_128b",
    "maskon_commit_4kib", "maskoff_commit_4kib",
    "maskon_api_128b", "maskoff_api_128b",
]
# 固定批量 N（P3；sample.json per-op 自算的分母）。
FIXED_N = {"flushalways_line_128b": 64, "flushauto_batch_128b": 192, "flushnever_raw_128b": 384}
ROUNDS = 12
SAMPLES = 20

FACES = [
    dict(fid="P3", d=os.path.join(ROOT, "p3-flush"), arms=ROUND_ORDER_EVEN_P3, mode="custom"),
    dict(fid="P4", d=os.path.join(ROOT, "p4-mask"), arms=ROUND_ORDER_EVEN_P4, mode="std"),
]


def log(msg):
    print(f"[{dt.datetime.now().strftime('%H:%M:%S')}] {msg}", flush=True)


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def run(cmd, cwd=None, env=None, timeout=None):
    return subprocess.run(cmd, cwd=cwd, env=env, capture_output=True,
                          text=True, errors="replace", timeout=timeout)


def mutex_violations():
    out = run(["tasklist", "/FO", "CSV"], timeout=30).stdout.replace("\r", "")
    bad = []
    for pat in ("cargo.exe", "rustc.exe", "clippy.exe", "clippy-driver.exe", "infra_g40_p3p4"):
        for line in out.splitlines():
            if pat.lower() in line.lower():
                bad.append(line)
    return bad


def mutex_wait(cap_s=600):
    t0 = time.time()
    while True:
        bad = mutex_violations()
        if not bad:
            return True
        if time.time() - t0 > cap_s:
            return False
        log(f"  mutex busy, wait 30s: {bad[:1]}")
        time.sleep(30)


def parse_run(home_dir, face):
    """读一个 criterion home 全部臂；返回 {group/arm: dict}。

    criterion 0.5.1 布局 = <home>/<group>/<arm>/{base,new}/estimates.json；
    base/new 值相同（同 run 双写），任取其一。
    """
    out = {}
    for est in glob.glob(os.path.join(home_dir, "**", "estimates.json"), recursive=True):
        rel = os.path.relpath(os.path.dirname(est), home_dir).replace("\\", "/")
        parts = rel.split("/")
        if len(parts) < 2:
            continue
        grp, arm = parts[0], parts[-2]
        with open(est, "r", encoding="utf-8") as f:
            estimates = json.load(f)
        sj = os.path.join(os.path.dirname(est), "sample.json")
        with open(sj, "r", encoding="utf-8") as f:
            sample = json.load(f)
        out[f"{grp}/{arm}"] = dict(
            median=estimates["median"]["point_estimate"],
            mean=estimates["mean"]["point_estimate"],
            mad=estimates["median_abs_dev"]["point_estimate"],
            times_ns=sample["times"],
            est_path=est,
        )
    return out


def one_run(face, exe, arm, pair_id):
    """单 run：互斥 → 清 home 臂目录 → 直调 exe → 有效性 → 迁移产物。"""
    logs_dir = os.path.join(face["d"], "logs")
    raw_dir = os.path.join(face["d"], "raw")
    os.makedirs(logs_dir, exist_ok=True)
    os.makedirs(raw_dir, exist_ok=True)
    if not mutex_wait():
        return dict(ok=False, reason="mutex-cap")
    arm_dir = os.path.join(CRIT_HOME, "g40_flush_strategy" if face["mode"] == "custom" else "g40_mask_commit", arm)
    if os.path.isdir(arm_dir):
        shutil.rmtree(arm_dir)
    env = dict(os.environ)
    env["CRITERION_HOME"] = CRIT_HOME
    t_start = time.time()
    t0 = time.time()
    # cwd = 包根（TU 的 ../../target-iso 相对它解析）。
    p = run([exe, "--bench", "--noplot", "--", arm], cwd=PKG, env=env, timeout=180)
    wall = time.time() - t0
    log_name = os.path.join(logs_dir, f"{pair_id}_{arm}.log")
    with open(log_name, "w", encoding="utf-8", newline="") as f:
        f.write(f"$ {' '.join([exe, '--bench', '--noplot', '--', arm])}\n--- STDOUT ---\n{p.stdout}\n--- STDERR ---\n{p.stderr}")
    reasons = []
    if p.returncode != 0:
        reasons.append(f"rc={p.returncode}")
    both = (p.stdout or "") + "\n" + (p.stderr or "")
    if "Benchmarking" not in both or "Analyzing" not in both:
        reasons.append("missing Benchmarking/Analyzing")
    data = parse_run(CRIT_HOME, face)
    key = None
    for k in data:
        if k.endswith("/" + arm):
            key = k
    if key is None:
        reasons.append("no criterion data")
    else:
        if os.path.getmtime(data[key]["est_path"]) < t_start - 1:
            reasons.append("stale estimates (mtime < run start)")
        if len(data[key]["times_ns"]) != SAMPLES:
            reasons.append(f"samples={len(data[key]['times_ns'])}")
    if reasons:
        # 无效：home 臂目录改名留档，不迁移 raw。
        if key is not None and os.path.isdir(os.path.join(CRIT_HOME, *key.split("/"))):
            os.rename(os.path.join(CRIT_HOME, *key.split("/")),
                      os.path.join(CRIT_HOME, *key.split("/")) + ".discarded")
        return dict(ok=False, reason=";".join(reasons), wall=wall)
    dst = os.path.join(raw_dir, f"{pair_id}_{arm}", *key.split("/"))
    shutil.copytree(os.path.join(CRIT_HOME, *key.split("/")), dst)
    shutil.rmtree(os.path.join(CRIT_HOME, *key.split("/")))
    return dict(ok=True, key=key, data=data[key], wall=wall)


def median_per_op(face, entry, arm):
    """P3：sample times ÷ 固定 N 后取 median（ns）。P4：estimates median（ns）。"""
    if face["mode"] == "custom":
        n = FIXED_N[arm]
        return statistics.median(t / n for t in entry["times_ns"])
    return entry["median"]


def collect_face(face, exe):
    rot = os.path.join(face["d"], "logs", "rotation.csv")
    rows = []
    if os.path.exists(rot):
        os.remove(rot)
    deferred = []
    for rnd in range(1, ROUNDS + 1):
        order = face["arms"] if rnd % 2 == 1 else list(reversed(face["arms"]))
        for arm in order:
            pair_id = f"{face['fid']}-r{rnd:02d}"
            ok_run = False
            for attempt in range(3):
                r = one_run(face, exe, arm, pair_id)
                if r["ok"]:
                    med = median_per_op(face, r["data"], arm)
                    rows.append(dict(ts=dt.datetime.now().isoformat(timespec="seconds"),
                                     face=face["fid"], pair=pair_id, arm=arm,
                                     round=rnd, order="AB" if rnd % 2 == 1 else "BA",
                                     median_ns=round(med, 3), wall_s=round(r["wall"], 2),
                                     valid="OK"))
                    log(f"{pair_id} {arm}: {med:.1f} ns/op ({r['wall']:.1f}s)")
                    ok_run = True
                    break
                log(f"{pair_id} {arm} attempt{attempt}: INVALID ({r.get('reason')})")
                if r.get("reason") == "mutex-cap":
                    deferred.append((pair_id, arm))
                    break
                time.sleep(5)
            if not ok_run and (pair_id, arm) not in deferred:
                rows.append(dict(ts=dt.datetime.now().isoformat(timespec="seconds"),
                                 face=face["fid"], pair=pair_id, arm=arm,
                                 round=rnd, order="", median_ns="", wall_s="",
                                 valid="INVALID"))
                deferred.append((pair_id, arm))
    # DEFERRED/INVALID 补跑一轮（同 pair 替换不追加）。
    still = []
    for pair_id, arm in deferred:
        r = one_run(face, exe, arm, pair_id)
        if r["ok"]:
            med = median_per_op(face, r["data"], arm)
            rnd = int(pair_id.split("r")[1])
            rows.append(dict(ts=dt.datetime.now().isoformat(timespec="seconds"),
                             face=face["fid"], pair=pair_id, arm=arm,
                             round=rnd, order="RETRY",
                             median_ns=round(med, 3), wall_s=round(r["wall"], 2),
                             valid="OK-RETRY"))
            log(f"RETRY {pair_id} {arm}: {med:.1f} ns/op")
        else:
            still.append((pair_id, arm, r.get("reason")))
            rows.append(dict(ts=dt.datetime.now().isoformat(timespec="seconds"),
                             face=face["fid"], pair=pair_id, arm=arm,
                             round=0, order="", median_ns="", wall_s="",
                             valid="MISSING"))
    with open(rot, "w", encoding="utf-8", newline="") as f:
        w = csv.DictWriter(f, fieldnames=["ts", "face", "pair", "arm", "round",
                                          "order", "median_ns", "wall_s", "valid"])
        w.writeheader()
        w.writerows(rows)
    return still


def main():
    sid = f"S-{dt.datetime.now().strftime('%Y%m%dT%H%M%S')}"
    log(f"session={sid}")
    got = sha256(TU)
    assert got == TU_SHA, f"实验 TU SHA 不符: {got}"
    got2 = sha256(os.path.join(PKG, "Cargo.toml"))
    assert got2 == CARGO_TOML_SHA, f"iso Cargo.toml SHA 不符: {got2}"
    exes = glob.glob(EXE_GLOB)
    assert len(exes) == 1, f"被测 exe 不唯一: {exes}"
    exe = exes[0]
    log(f"exe={exe}")
    # 环境元数据（重跑工作区新快照；tools/env.json 为原始会话冻结件，只读）。
    env_info = dict(session=sid, head_ee078ab="ee078abc4dee1c5419a312f42a08169f3397de33",
                    tu_sha256=got, iso_cargo_toml_sha256=got2, exe=exe,
                    toolchain="cargo +1.96.0",
                    features="--no-default-features --features log",
                    os=f"{os.environ.get('OS', '?')} {os.environ.get('PROCESSOR_ARCHITECTURE', '')}",
                    cpu=os.environ.get("PROCESSOR_IDENTIFIER", "?"),
                    python=sys_version())
    with open(os.path.join(ROOT, "env.json"), "w", encoding="utf-8") as f:
        json.dump(env_info, f, indent=2, ensure_ascii=False)
    os.makedirs(CRIT_HOME, exist_ok=True)
    missing = {}
    for face in FACES:
        log(f"=== face {face['fid']} ({len(face['arms'])} 臂 × {ROUNDS} 轮) ===")
        miss = collect_face(face, exe)
        missing[face["fid"]] = miss
    log(f"COLLECT-DONE session={sid} 缺口={ {k: v for k, v in missing.items() if v} or '无' }")


def sys_version():
    import sys
    return sys.version.split()[0]


if __name__ == "__main__":
    main()
