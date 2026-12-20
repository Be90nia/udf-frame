"""#334 门禁判定器（prereg §7 判据，采样后一次性执行）。

- 漂移哨兵：每臂（bench_id）跨轮中位数，单轮单臂偏离 >30% ⇒ 该轮整轮无效。
- 有效轮 ≥ 12 方可判读；不足 ⇒ INCONCLUSIVE（prereg 门5 ⇒ 维持线性）。
- G1/G2b/G5：每臂 hybrid/linear 逐轮比值中位数 ≤ 1.05。
- G2a：中位 ≤ 0.95 且 bootstrap 95% CI 上界 < 1.0；CI 跨 1.0 或中位 > 0.95 ⇒ 不达标。
- G4 由 probe_runner.py 产出（probes.json），此处只读取合并。
- 臂空缺（如 routed-set held-out 不足）⇒ G2a VACUOUS ⇒ 判不达标（候选退化为线性）。
"""
import json
import random
import statistics
import sys
from pathlib import Path

RUN = Path(__file__).resolve().parent
ROUNDS = RUN / "gates" / "rounds"

DRIFT = 0.30
MDE = 1.05
MIN_VALID = 12
BOOT_N = 10000


def boot_ci_upper(ratios, seed=20261219):
    rng = random.Random(seed)
    meds = []
    for _ in range(BOOT_N):
        s = [rng.choice(ratios) for _ in ratios]
        meds.append(statistics.median(s))
    meds.sort()
    return meds[int(0.975 * (BOOT_N - 1))]


def load_valid_rounds():
    rounds = {}
    for f in sorted(ROUNDS.glob("round*.json")):
        rec = json.loads(f.read_text(encoding="utf-8"))
        if rec.get("ok"):
            rounds[rec["round"]] = rec["results"]
    if not rounds:
        return {}
    # 漂移哨兵：per bench_id 跨轮中位。
    med = {}
    for bid in next(iter(rounds.values())):
        vals = [rounds[r][bid]["median_ns"] for r in rounds
                if bid in rounds[r] and rounds[r][bid].get("median_ns")]
        if vals:
            med[bid] = statistics.median(vals)
    valid = []
    for r, results in sorted(rounds.items()):
        bad = [bid for bid, v in results.items()
               if v.get("median_ns") and bid in med
               and abs(v["median_ns"] / med[bid] - 1.0) > DRIFT]
        if not bad:
            valid.append(r)
        else:
            print(f"round {r} invalid (drift): {bad}")
    return {r: rounds[r] for r in valid}


def arm_ratio(valid, bench_id):
    rs = []
    for r in sorted(valid):
        h = valid[r].get(bench_id.replace("_linear", "_hybrid"))
        l = valid[r].get(bench_id)
        if h and l and h.get("median_ns") and l.get("median_ns"):
            rs.append(h["median_ns"] / l["median_ns"])
    return rs


def main() -> int:
    plan = json.loads((RUN / "gates" / "arm_plan.json").read_text(encoding="utf-8"))
    probes_ok = None
    pj = RUN / "probes.json"
    if pj.exists():
        probes_ok = json.loads(pj.read_text(encoding="utf-8")).get("all_pass")
    valid = load_valid_rounds()
    print(f"valid rounds: {sorted(valid)} ({len(valid)}/{MIN_VALID} needed)")
    if len(valid) < MIN_VALID:
        print("VERDICT: INCONCLUSIVE (valid rounds < 12) => 维持线性")
        return 0

    t = plan["T"]
    lines = []
    gates = {}

    def noninf(name, combos, tag):
        ok = True
        for n, d in combos:
            bid = f"{n}_{d}_dense_linear" if tag == "G1G2" else None
            bids = ([f"{n}_{d}_{w}_linear"
                     for w in ("dense", "first", "tail", "miss", "sparse",
                               "hostile", "dup1")]
                    if tag == "G5" else [f"{n}_{d}_dense_linear"])
            for b in bids:
                if b not in {x for r in valid.values() for x in r}:
                    continue
                rs = arm_ratio(valid, b)
                if not rs:
                    continue
                m = statistics.median(rs)
                passed = m <= MDE
                ok = ok and passed
                lines.append(f"{'PASS' if passed else 'FAIL'} {b} "
                             f"n={len(rs)} med_ratio={m:.4f}")
        return ok

    g1 = noninf("G1", [tuple(x) for x in plan["arms"]["g1"]], "G1G2")
    g2b = noninf("G2b", [tuple(x) for x in plan["arms"]["g2b"]], "G1G2")

    g2a_ok, g2a_rows = True, []
    g2a = [tuple(x) for x in plan["arms"]["g2a"]]
    if not g2a:
        g2a_ok = False
        lines.append("FAIL G2a VACUOUS (no routed-set held-out combos)")
    for n, d in g2a:
        b = f"{n}_{d}_dense_linear"
        if b not in {x for r in valid.values() for x in r}:
            continue
        rs = arm_ratio(valid, b)
        if not rs:
            continue
        m = statistics.median(rs)
        up = boot_ci_upper(rs)
        passed = m <= 0.95 and up < 1.0
        g2a_ok = g2a_ok and passed
        g2a_rows.append({"arm": b, "med": m, "ci_upper": up, "pass": passed})
        lines.append(f"{'PASS' if passed else 'FAIL'} G2a {b} n={len(rs)} "
                     f"med={m:.4f} ci_upper={up:.4f}")

    g5 = noninf("G5", [tuple(x) for x in plan["arms"]["g5a"]]
                + [tuple(x) for x in plan["arms"]["g5b"]], "G5")

    g4 = probes_ok if probes_ok is not None else False
    if probes_ok is None:
        lines.append("FAIL G4 probes.json missing — run probe_runner.py first")

    gates = {"G1": g1, "G2a": g2a_ok, "G2b": g2b, "G3": g1 and g2a_ok and g2b,
             "G4": g4, "G5": g5}
    print("\n== per-arm ==")
    print("\n".join(lines))
    print("\n== gates ==")
    for k, v in gates.items():
        print(f"{k}: {'PASS' if v else 'FAIL'}")
    all_pass = all(gates.values())
    verdict = "HYBRID_CANDIDATE" if all_pass else "KEEP_LINEAR"
    print(f"\nVERDICT: {verdict} (T={t})"
          + (" —— hybrid 达标候选，产品化归审计批准" if all_pass
             else " —— 维持线性，不升 Perf"))
    (RUN / "judgment.json").write_text(json.dumps({
        "T": t, "gates": gates, "per_arm": lines,
        "g2a_rows": g2a_rows, "valid_rounds": sorted(valid),
        "verdict": verdict,
    }, ensure_ascii=False, indent=1), encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
