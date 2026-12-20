"""#334 训练矩阵采样器（prereg §3：训练集 30 组合 × {linear,set}，dense，单轮单臂）。

纪律（prereg §5 + #276/#315 runbook）：
- 直接调用 exe（禁 cargo 触发重建）；stdout+stderr 双流合看留档。
- estimates.json 按 mtime ≥ 调用起点取鲜（拒陈旧顶替）；new/ 优先于根路径。
- 每调用条目数先验 = 1；原子落盘（tmp→os.replace）。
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
TRAIN = RUN / "training"

TRAINING_N = ["n16", "n256", "n1k", "n10k", "n50k"]
TRAINING_D = ["d1", "d4", "d32", "d256", "d1k", "d4096"]
T = os.environ.get("GH334_T", str(2**63 - 1))

SAMPLE = 20
MEAS_MS = 1000
WARM_MS = 300


def atomic_write(path: Path, text: str) -> None:
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(text, encoding="utf-8")
    os.replace(tmp, path)


def run_one(bench_id: str, t0: float) -> dict:
    out_log = TRAIN / f"{bench_id}.log"
    p = subprocess.run(
        [str(EXE), "crit", "--filter", bench_id,
         "--sample-size", str(SAMPLE),
         "--measurement-time", str(MEAS_MS),
         "--warm-up-time", str(WARM_MS)],
        capture_output=True, text=True, cwd=str(BENCH),
        env={**os.environ, "GH334_T": T},
    )
    merged = (p.stdout or "") + (p.stderr or "")
    out_log.write_text(merged, encoding="utf-8")
    # 解析：new/ 优先，根路径兜底；mtime 必须晚于本次调用起点。
    cand = [CRIT / bench_id / "new" / "estimates.json",
            CRIT / bench_id / "estimates.json"]
    est = next((c for c in cand if c.exists() and c.stat().st_mtime >= t0), None)
    if est is None:
        return {"id": bench_id, "rc": p.returncode, "ok": False,
                "err": "estimates missing or stale", "median_ns": None}
    med = json.loads(est.read_text(encoding="utf-8"))["median"]["point_estimate"]
    return {"id": bench_id, "rc": p.returncode, "ok": p.returncode == 0,
            "median_ns": med, "est_path": str(est.relative_to(CRIT))}


def main() -> int:
    assert EXE.exists(), "exe missing — build first"
    TRAIN.mkdir(exist_ok=True)
    jobs = [f"{n}_{d}_dense_{arm}"
            for n in TRAINING_N for d in TRAINING_D for arm in ("linear", "set")]
    print(f"training jobs: {len(jobs)} (T={T})", flush=True)
    fails = []
    for i, bench_id in enumerate(jobs):
        t0 = time.time()
        rec = run_one(bench_id, t0)
        rec["t0"] = t0
        rec["dur_s"] = round(time.time() - t0, 1)
        atomic_write(TRAIN / f"{bench_id}.json", json.dumps(rec, indent=1))
        mark = "ok" if rec["ok"] else "FAIL"
        print(f"[{i+1}/{len(jobs)}] {bench_id} {mark} "
              f"median={rec['median_ns']} dur={rec['dur_s']}s", flush=True)
        if not rec["ok"]:
            fails.append(bench_id)
    if fails:
        print(f"TRAINING INCOMPLETE: {fails}", flush=True)
        return 1
    print("TRAINING DONE", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
