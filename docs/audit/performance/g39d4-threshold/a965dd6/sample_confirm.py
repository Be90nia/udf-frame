"""#334 确认采样器（prereg §10.1：4 枢轴组合 × {linear,set}，dense，14 尝试轮）。

非门禁——加固 NO_STABLE_THRESHOLD 判定证据到 ≥12 组 AB/BA 有效配对强度。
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
ROUNDS = RUN / "confirm" / "rounds"

PIVOTAL = ["n16_d4096", "n256_d256", "n50k_d4", "n1k_d32"]
ATTEMPTS = 14
SAMPLE = 15
MEAS_MS = 800
WARM_MS = 300


def atomic_write(path: Path, text: str) -> None:
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(text, encoding="utf-8")
    os.replace(tmp, path)


def run_one(bench_id: str, t0: float) -> dict:
    p = subprocess.run(
        [str(EXE), "crit", "--filter", bench_id,
         "--sample-size", str(SAMPLE),
         "--measurement-time", str(MEAS_MS),
         "--warm-up-time", str(WARM_MS)],
        capture_output=True, text=True, cwd=str(BENCH),
        env={**os.environ, "GH334_T": str(2**63 - 1)},
    )
    merged = (p.stdout or "") + (p.stderr or "")
    (ROUNDS / f"{bench_id}.log").write_text(merged, encoding="utf-8")
    cand = [CRIT / bench_id / "new" / "estimates.json",
            CRIT / bench_id / "estimates.json"]
    est = next((c for c in cand if c.exists() and c.stat().st_mtime >= t0), None)
    if est is None:
        return {"id": bench_id, "ok": False, "median_ns": None,
                "err": "estimates missing or stale"}
    med = json.loads(est.read_text(encoding="utf-8"))["median"]["point_estimate"]
    return {"id": bench_id, "ok": p.returncode == 0, "median_ns": med}


def main() -> int:
    assert EXE.exists(), "exe missing"
    ROUNDS.mkdir(parents=True, exist_ok=True)
    jobs = [f"{c}_dense_{a}" for c in PIVOTAL for a in ("linear", "set")]
    print(f"confirm jobs/round: {len(jobs)}", flush=True)
    for r in range(1, ATTEMPTS + 1):
        t0r = time.time()
        order = ("linear", "set") if r % 2 == 1 else ("set", "linear")
        results, all_ok = {}, True
        for side in order:
            for bid in jobs:
                if not bid.endswith(f"_{side}"):
                    continue
                t0 = time.time()
                rec = run_one(bid, t0)
                rec["dur_s"] = round(time.time() - t0, 1)
                results[bid] = rec
                if not rec["ok"]:
                    all_ok = False
                    print(f"ABORT round {r}: {bid} {rec.get('err')}", flush=True)
                    break
            if not all_ok:
                break
        rec = {"round": r, "order": order, "ok": all_ok,
               "dur_s": round(time.time() - t0r, 1), "results": results}
        atomic_write(ROUNDS / f"round{r:02d}.json", json.dumps(rec, indent=1))
        print(f"ROUND {r:02d} ok={all_ok} dur={rec['dur_s']}s", flush=True)
        if not all_ok:
            return 1
        time.sleep(1.0)
    print("CONFIRM SAMPLING DONE", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
