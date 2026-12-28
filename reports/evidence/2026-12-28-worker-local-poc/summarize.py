import json
import math
import random
import sys
from pathlib import Path

RAW = Path(__file__).resolve().parent / "formal_raw.jsonl"
SAT_CELLS = ["sat_w16_q4", "sat_w4_q4", "sat_w16_q32", "sat_w4_q32"]
PULSE_CELLS = ["pulse_w16_q4", "pulse_w4_q4"]
SCALE_CELLS = ["scale_w2_q32", "scale_w8_q32", "scale_w32_q32", "scale_w64_q32"]


def bootstrap_ci(vals, iters=2000, seed=20261228):
    if len(vals) < 2:
        return (None, None)
    rng = random.Random(seed)
    n = len(vals)
    means = []
    for _ in range(iters):
        s = sum(vals[rng.randrange(n)] for _ in range(n)) / n
        means.append(s)
    means.sort()
    return (means[int(0.025 * iters)], means[int(0.975 * iters)])


def median(vals):
    s = sorted(vals)
    n = len(s)
    if n == 0:
        return None
    return s[n // 2] if n % 2 else 0.5 * (s[n // 2 - 1] + s[n // 2])


def main():
    pairs = {}
    summaries = []
    kinds = {}
    scan_stats = {}
    for line in RAW.read_text(encoding="utf-8").splitlines():
        d = json.loads(line)
        if d.get("type") == "cell_summary":
            summaries.append(d)
        elif "clean" in d and d["clean"]:
            c = d["cell"]
            pairs.setdefault(c, []).append(d["ratio_tp_on_off"])
            kinds.setdefault(c, []).append(d["on"].get("obs_kind_counts", [0] * 6))
            scan_stats.setdefault(c, []).append((d["on"].get("obs_avg_scan_ns", 0), d["on"].get("obs_max_scan_ns", 0), d["on"].get("obs_windows", 0)))

    print("=== Gate Worker-Local PoC G2-A (ON/OFF throughput ratio, higher=faster) ===")
    all_pass = True
    for group_name, cells in [("SAT(main gate)", SAT_CELLS), ("PULSE(ref)", PULSE_CELLS), ("SCALE(O(N) curve)", SCALE_CELLS)]:
        print(f"\n-- {group_name} --")
        for c in cells:
            vals = pairs.get(c, [])
            m = median(vals)
            lo, hi = bootstrap_ci(vals)
            if m is None:
                print(f"{c:14s} NO_DATA")
                all_pass = False
                continue
            note = ""
            if group_name.startswith("SAT"):
                ok = (m >= 1.0 / 1.01) and (lo is not None and lo >= 1.0 / 1.02)
                note = "PASS" if ok else "FAIL"
                all_pass = all_pass and ok
            scan_str = ""
            if scan_stats.get(c):
                avgs = [x[0] for x in scan_stats[c] if x[0] > 0]
                maxs = [x[1] for x in scan_stats[c] if x[1] > 0]
                ws = [x[2] for x in scan_stats[c]]
                if avgs:
                    scan_str = f" avg_scan={median(avgs):.0f}ns max_scan={max(maxs)}ns avg_wins={median(ws):.0f}"
            ci_s = f"[{lo:.4f},{hi:.4f}]" if lo is not None and hi is not None else "[NA,n=1]"
            print(f"{c:14s} n={len(vals):2d} median={m:.4f} CI={ci_s} {note}{scan_str}")
            if kinds.get(c):
                tot = [0] * 6
                for k in kinds[c]:
                    for i in range(6):
                        tot[i] += k[i]
                labels = ["BSat", "SLim", "Insuf", "Stale", "Coal", "CloseF"]
                print("    ON kind sums:", ", ".join(f"{labels[i]}={tot[i]}" for i in range(6)))

    print("\nG2-A SAT GATE:", "PASS" if all_pass else "FAIL")
    Path(__file__).resolve().parent.joinpath("verdict.json").write_text(json.dumps({"gate_a_pass": all_pass}, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
