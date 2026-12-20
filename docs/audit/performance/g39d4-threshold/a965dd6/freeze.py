"""#334 阈值冻结器（prereg §6 规则，机械执行禁调参）。

T* = 1 + max{N×D : ratio = median(set)/median(linear) ≥ 1}（训练 dense 组合）。
形状一致性：存在 ratio < 1 且 N×D < T* ⇒ NO_STABLE_THRESHOLD。
无任何落败组合 ⇒ T=0（策略退化为恒路由 set，等价无条件 Set，交门禁判）。
"""
import json
import sys
import time
from pathlib import Path

RUN = Path(__file__).resolve().parent
TRAIN = RUN / "training"

N_VALS = {"n16": 16, "n256": 256, "n1k": 1000, "n10k": 10000, "n50k": 50000}
D_VALS = {"d1": 1, "d4": 4, "d32": 32, "d256": 256, "d1k": 1000, "d4096": 4096}


def main() -> int:
    ratios = {}
    for n in N_VALS:
        for d in D_VALS:
            lin = TRAIN / f"{n}_{d}_dense_linear.json"
            st = TRAIN / f"{n}_{d}_dense_set.json"
            if not lin.exists() or not st.exists():
                print(f"MISSING training data: {n}_{d}")
                return 1
            ml = json.loads(lin.read_text(encoding="utf-8"))["median_ns"]
            ms = json.loads(st.read_text(encoding="utf-8"))["median_ns"]
            ratios[f"{n}_{d}"] = {
                "linear_ns": ml, "set_ns": ms,
                "ratio": ms / ml, "nxd": N_VALS[n] * D_VALS[d],
            }
    lose = {k: v for k, v in ratios.items() if v["ratio"] >= 1.0}
    if lose:
        t_star_raw = max(v["nxd"] for v in lose.values())
        t = t_star_raw + 1
        shape_ok = all(v["nxd"] >= t for v in ratios.values() if v["ratio"] < 1.0)
    else:
        t_star_raw = None
        t = 0
        shape_ok = True
    out = {
        "frozen_at": time.strftime("%Y-%m-%dT%H:%M:%S"),
        "T": t, "t_star_raw": t_star_raw,
        "shape_ok": shape_ok,
        "n_lose_combos": len(lose),
        "ratios": ratios,
    }
    (RUN / "freeze.json").write_text(
        json.dumps(out, indent=1), encoding="utf-8")
    print(f"T = {t} (t_star_raw={t_star_raw}) shape_ok={shape_ok} "
          f"lose_combos={len(lose)}/{len(ratios)}")
    for k, v in sorted(ratios.items(), key=lambda kv: kv[1]["nxd"]):
        print(f"  {k:18s} N×D={v['nxd']:>9d} ratio={v['ratio']:.4f}")
    if not shape_ok:
        print("VERDICT: NO_STABLE_THRESHOLD (win/lose regions interleave)")
        return 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
