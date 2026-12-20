"""#334 门禁/held-out AB/BA 采样器（prereg §7 公式，按冻结 T 机械执行）。

- 臂集：G1（小 D 非劣）、G2a（大 D 收益）、G2b（边界非劣）、G5（workload 稳定面）。
- AB/BA 块级轮换：奇数轮先 hybrid 块后 linear 块，偶数轮反序；尝试 14 轮。
- 每轮原子落盘 gates/rounds/roundNN.json；全部 criterion 调用留 log。
"""
import json
import os
import subprocess
import sys
import time
from pathlib import Path

RUN = Path(__file__).resolve().parent
BENCH = RUN / "bench"
EXE = BENCH / "target" / "release" / "gh334_bench.exe"
CRIT = BENCH / "target" / "criterion" / "gh334"
ROUNDS_DIR = RUN / "gates" / "rounds"

HELDOUT_N1 = ["n1", "n65536"]
HELDOUT_N2 = ["n16", "n256", "n1k", "n10k", "n50k"]
HELDOUT_D_ALL = ["d1", "d2", "d4", "d8", "d16", "d32", "d64", "d256", "d1k", "d4096"]
HELDOUT_D_MID = ["d2", "d8", "d16", "d64"]
TRAIN_N = ["n16", "n256", "n1k", "n10k", "n50k"]
TRAIN_D = ["d1", "d4", "d32", "d256", "d1k", "d4096"]
N_VALS = {"n1": 1, "n16": 16, "n256": 256, "n1k": 1000, "n10k": 10000,
          "n50k": 50000, "n65536": 65536}
D_VALS = {f"d{k}": k for k in (1, 2, 4, 8, 16, 32, 64, 256, 1000, 4096)}

ATTEMPTS = 14
SAMPLE = 15
MEAS_MS = 800
WARM_MS = 300


def nxd(n_tok: str, d_tok: str) -> int:
    return N_VALS[n_tok] * D_VALS[d_tok]


def heldout_dense() -> list:
    out = [(n, d) for n in HELDOUT_N1 for d in HELDOUT_D_ALL]
    out += [(n, d) for n in HELDOUT_N2 for d in HELDOUT_D_MID]
    return out


def select_arms(freeze: dict) -> dict:
    t = freeze["T"]
    hd = heldout_dense()
    routed = [(n, d) for (n, d) in hd if nxd(n, d) >= t] if t > 0 else hd
    unrouted = [(n, d) for (n, d) in hd if (n, d) not in routed]

    # G1：D≤8 held-out（固定锚 + 最近边界补 8）。
    small = [(n, d) for (n, d) in hd if D_VALS[d] <= 8]
    anchors = [x for x in [("n65536", "d1"), ("n65536", "d2"), ("n65536", "d4"),
                           ("n65536", "d8"), ("n1", "d1")] if x in small]
    near = sorted([x for x in small if x not in anchors],
                  key=lambda x: abs(nxd(*x) - t))[:8]
    g1 = sorted(set(anchors + near))

    # G2a：routed-set held-out 按 N×D 最大取 4；G2b：按 |N×D−T| 最近取 4。
    g2a = sorted(routed, key=lambda x: -nxd(*x))[:4]
    g2b = sorted(routed, key=lambda x: abs(nxd(*x) - t))[:4]

    # G5：(a) routed-set held-out 最近边界 × 7 workload；(b) 训练网格最近边界 × {dense,first,dup1}。
    g5a = sorted(routed, key=lambda x: abs(nxd(*x) - t))[:1]
    train_all = [(n, d) for n in TRAIN_N for d in TRAIN_D]
    g5b = sorted(train_all, key=lambda x: abs(nxd(*x) - t))[:1]
    return {"g1": g1, "g2a": g2a, "g2b": g2b, "g5a": g5a, "g5b": g5b,
            "routed_heldout": sorted(routed), "unrouted_heldout": sorted(unrouted)}


def run_one(bench_id: str, t0: float, t: str) -> dict:
    p = subprocess.run(
        [str(EXE), "crit", "--filter", bench_id,
         "--sample-size", str(SAMPLE),
         "--measurement-time", str(MEAS_MS),
         "--warm-up-time", str(WARM_MS)],
        capture_output=True, text=True, cwd=str(BENCH),
        env={**os.environ, "GH334_T": t},
    )
    merged = (p.stdout or "") + (p.stderr or "")
    (ROUNDS_DIR / f"{bench_id}.log").write_text(merged, encoding="utf-8")
    cand = [CRIT / bench_id / "new" / "estimates.json",
            CRIT / bench_id / "estimates.json"]
    est = next((c for c in cand if c.exists() and c.stat().st_mtime >= t0), None)
    if est is None:
        return {"id": bench_id, "ok": False, "median_ns": None,
                "err": "estimates missing or stale"}
    med = json.loads(est.read_text(encoding="utf-8"))["median"]["point_estimate"]
    return {"id": bench_id, "ok": p.returncode == 0, "median_ns": med}


def atomic_write(path: Path, text: str) -> None:
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(text, encoding="utf-8")
    os.replace(tmp, path)


def main() -> int:
    assert EXE.exists(), "exe missing"
    freeze = json.loads((RUN / "freeze.json").read_text(encoding="utf-8"))
    if not freeze["shape_ok"]:
        print("NO candidate (shape_ok=False) — gates not run per prereg §6.3")
        return 0
    t = str(freeze["T"])
    arms = select_arms(freeze)
    plan = {
        "T": freeze["T"], "arms": {k: [list(x) for x in v]
                                   for k, v in arms.items()},
    }
    (RUN / "gates").mkdir(exist_ok=True)
    (ROUNDS_DIR.mkdir(exist_ok=True))
    (RUN / "gates" / "arm_plan.json").write_text(
        json.dumps(plan, indent=1), encoding="utf-8")
    print(f"G1={len(arms['g1'])} G2a={len(arms['g2a'])} G2b={len(arms['g2b'])} "
          f"G5a={arms['g5a']} G5b={arms['g5b']} T={t}", flush=True)

    # 展开为 (group, n, d, workload, arm) 运行项；同一 combo 的 hybrid/linear 两个块。
    items = []  # (bench_id, tag)
    for n, d in arms["g1"]:
        items.append((f"{n}_{d}_dense_hybrid", "G1"))
        items.append((f"{n}_{d}_dense_linear", "G1"))
    for n, d in arms["g2a"] + arms["g2b"]:
        items.append((f"{n}_{d}_dense_hybrid", "G2"))
        items.append((f"{n}_{d}_dense_linear", "G2"))
    for n, d in arms["g5a"]:
        for _, w in [("0", "dense"), ("1", "first"), ("2", "tail"), ("3", "miss"),
                     ("4", "sparse"), ("5", "hostile"), ("6", "dup1")]:
            items.append((f"{n}_{d}_{w}_hybrid", "G5"))
            items.append((f"{n}_{d}_{w}_linear", "G5"))
    for n, d in arms["g5b"]:
        for w in ("dense", "first", "dup1"):
            items.append((f"{n}_{d}_{w}_hybrid", "G5"))
            items.append((f"{n}_{d}_{w}_linear", "G5"))
    # 去重（G2b 与 G5a 最近边界可能同 combo 的 dense 臂重复）。
    seen = set()
    uniq = []
    for bid, tag in items:
        if bid in seen:
            continue
        seen.add(bid)
        uniq.append((bid, tag))
    print(f"unique criterion invocations per round: {len(uniq)}", flush=True)

    for r in range(1, ATTEMPTS + 1):
        t0r = time.time()
        order = ("hybrid", "linear") if r % 2 == 1 else ("linear", "hybrid")
        results, all_ok = {}, True
        for side in order:
            for bid, tag in uniq:
                if not bid.endswith(f"_{side}"):
                    continue
                t0 = time.time()
                rec = run_one(bid, t0, t)
                rec["dur_s"] = round(time.time() - t0, 1)
                rec["tag"] = tag
                results[bid] = rec
                if not rec["ok"]:
                    all_ok = False
                    print(f"ABORT round {r}: {bid} invalid: {rec.get('err')}",
                          flush=True)
                    break
            if not all_ok:
                break
        rec = {"round": r, "order": order, "ok": all_ok,
               "dur_s": round(time.time() - t0r, 1), "results": results}
        atomic_write(ROUNDS_DIR / f"round{r:02d}.json", json.dumps(rec, indent=1))
        print(f"ROUND {r:02d} ok={all_ok} arms={len(results)} "
              f"dur={rec['dur_s']}s", flush=True)
        if not all_ok:
            return 1
        time.sleep(1.0)
    print("GATE SAMPLING DONE", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
