import json
import os
import subprocess
import sys
import time
from pathlib import Path

BASE = Path(__file__).resolve().parent
BIN = BASE / "ab" / "target" / "release" / "wlocal_bench.exe"
OUT_DIR = BASE / "results_formal"
RAW = BASE / "formal_raw.jsonl"

SAT_CELLS = ["sat_w16_q4", "sat_w4_q4", "sat_w16_q32", "sat_w4_q32"]
PULSE_CELLS = ["pulse_w16_q4", "pulse_w4_q4"]
SCALE_CELLS = ["scale_w2_q32", "scale_w8_q32", "scale_w32_q32", "scale_w64_q32"]


def running_rustc():
    r = subprocess.run(["tasklist", "/FI", "IMAGENAME eq rustc.exe", "/FO", "CSV", "/NH"], capture_output=True)
    txt = r.stdout.decode("gbk", errors="ignore").lower()
    return txt.count('"rustc.exe"')


def run_one(cell_id, on, tag):
    out = OUT_DIR / f"{tag}_{cell_id}_{'on' if on else 'off'}_{os.getpid()}_{time.time_ns()}.json"
    t0 = time.time()
    p = subprocess.run([str(BIN), "--run-cell", cell_id, "1" if on else "0", str(out)], capture_output=True, text=True)
    dt = time.time() - t0
    if p.returncode != 0 or not out.exists():
        raise RuntimeError(f"bench failed rc={p.returncode}: {p.stderr[-800:]}")
    d = json.loads(out.read_text(encoding="utf-8"))
    out.unlink()
    d["elapsed_s"] = round(dt, 3)
    return d


def probe_once_s():
    # C 速度整数旋回探针（固定计算量，耗时短）
    t0 = time.perf_counter()
    s = 0
    for i in range(300000):
        s = (s + i) & 0xFFFFFFFF
    return time.perf_counter() - t0


def probe_median_s():
    ts = sorted(probe_once_s() for _ in range(5))
    return ts[2]


def main():
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    n_sat = int(sys.argv[1]) if len(sys.argv) > 1 else 20
    n_pulse = int(sys.argv[2]) if len(sys.argv) > 2 else 20
    n_scale = int(sys.argv[3]) if len(sys.argv) > 3 else 8

    cells_plan = (
        [(c, n_sat, True) for c in SAT_CELLS]
        + [(c, n_pulse, False) for c in PULSE_CELLS]
        + [(c, n_scale, False) for c in SCALE_CELLS]
    )

    open(RAW, "w", encoding="utf-8").close()
    t_start = time.time()
    for cell_id, target, is_main in cells_plan:
        clean_pairs = []
        attempts = 0
        max_attempts = target * 8
        pattern_idx = 0
        while len(clean_pairs) < target and attempts < max_attempts:
            attempts += 1
            order = [(0, 1), (1, 0), (1, 0), (0, 1)][pattern_idx % 4]
            pattern_idx += 1
            nr0 = running_rustc()
            r_first = run_one(cell_id, bool(order[0]), f"a{attempts}")
            # 第一臂结束后立即测机器算力探针（覆盖两个运行的交界状态）
            p_mid1 = probe_median_s()
            r_second = run_one(cell_id, bool(order[1]), f"b{attempts}")
            p_end = probe_median_s()
            p_mid2 = probe_median_s()
            nr1 = running_rustc()

            by_arm = {order[0]: r_first, order[1]: r_second}
            off, on = by_arm[0], by_arm[1]

            # 编译重叠：只要两次运行期间有 rustc 出现则硬剔除
            overlap = (nr0 + nr1) > 0
            # 配对内算力漂移：run1 窗口算力估计 ((t0+p_mid1)/2) vs run2 窗口算力估计 ((p_mid1+p_end)/2)
            # 直接用前后两个中位数探针速度 p_mid1 vs (p_end+p_mid2)/2 衡量第二臂内是否发生负载突变
            drift_mid = abs(p_mid1 - p_end) / ((p_mid1 + p_end) / 2.0)
            drift_end = abs(p_end - p_mid2) / ((p_end + p_mid2) / 2.0)
            max_drift = max(drift_mid, drift_end)
            clean = (not overlap) and (max_drift <= 0.06)

            ratio = (on["tp"] / off["tp"]) if (on.get("tp") and off.get("tp")) else (off["wall_ms"] / on["wall_ms"])
            rec = {
                "cell": cell_id,
                "attempt": attempts,
                "clean": clean,
                "overlap": overlap,
                "max_drift": round(max_drift, 4),
                "off": off,
                "on": on,
                "ratio_tp_on_off": ratio,
            }
            with open(RAW, "a", encoding="utf-8", newline="\n") as f:
                f.write(json.dumps(rec, ensure_ascii=False) + "\n")
            if clean:
                clean_pairs.append(rec)
            if len(clean_pairs) > 0 and (len(clean_pairs) % 4 == 0) and clean:
                rs = sorted(r["ratio_tp_on_off"] for r in clean_pairs)
                med = rs[len(rs) // 2]
                print(f"[{time.time()-t_start:7.1f}s] {cell_id}: clean={len(clean_pairs)}/{target} att={attempts} med_ratio={med:.4f}", flush=True)
            elif not clean and attempts % 5 == 0:
                print(f"[{time.time()-t_start:7.1f}s] {cell_id}: dirty att={attempts} overlap={overlap} drift={max_drift:.3f}", flush=True)

        status = "OK" if len(clean_pairs) >= target else f"INCONCLUSIVE({len(clean_pairs)})"
        ratios = sorted(r["ratio_tp_on_off"] for r in clean_pairs)
        med = ratios[len(ratios) // 2] if ratios else None
        summary_rec = {
            "type": "cell_summary",
            "cell": cell_id,
            "target": target,
            "clean": len(clean_pairs),
            "attempts": attempts,
            "status": status,
            "median_ratio_on_off": round(med, 5) if med is not None else None,
        }
        with open(RAW, "a", encoding="utf-8", newline="\n") as f:
            f.write(json.dumps(summary_rec, ensure_ascii=False) + "\n")
        print("CELL_DONE", summary_rec, flush=True)

    print("ALL_DONE elapsed_s=", round(time.time() - t_start, 1), flush=True)


if __name__ == "__main__":
    main()
