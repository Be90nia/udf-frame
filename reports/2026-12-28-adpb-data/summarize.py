"""ADP-B A/B 汇总与预注册裁决（区组 bootstrap 2000 次）。"""
import json
import random
import statistics
import sys
from pathlib import Path

BASE = Path(__file__).resolve().parent
SUFFIX = sys.argv[1] if len(sys.argv) > 1 else "formal"
data = [json.loads(l) for l in open(BASE / "results" / f"{SUFFIX}.jsonl", encoding="utf-8") if l.strip()]
status_recs = {r["cell"]: r for r in data if r.get("status_rec")}
rows = [r for r in data if not r.get("status_rec")]

CELLS = ["ctx_c0_w16", "ctx_c2_w16", "ctx_c10_w16", "ctx_c2_w4", "flood_c0_w16", "flood_c2_w16", "flood_c2_w4", "pulse_c2_w16"]
ARMS = ["Q4", "Q32", "Q128", "SFIFO", "ADPB"]


def by_cell_blocks(cell):
    sub = [r for r in rows if r["cell"] == cell]
    blocks = {}
    for r in sub:
        blocks.setdefault(r["block"], {})[r["arm"]] = r
    # 只保留 5 臂齐全的完整区组（P1-4 教训）
    full = [blocks[k] for k in sorted(blocks) if all(a in blocks[k] for a in ARMS)]
    return full


def median(vals):
    return statistics.median(vals) if vals else float("nan")


def ratio_boot(blocks, metric_fn, num_arm, den_arm, n_boot=2000, seed=20261228):
    if not blocks:
        return None
    def stat(bks):
        num = median([metric_fn(b[num_arm]) for b in bks])
        den = median([metric_fn(b[den_arm]) for b in bks])
        return num / den if den else float("nan")
    point = stat(blocks)
    rng = random.Random(seed)
    vals = []
    for _ in range(n_boot):
        sample = [blocks[rng.randrange(len(blocks))] for _ in range(len(blocks))]
        vals.append(stat(sample))
    vals.sort()
    lo = vals[int(0.025 * n_boot)]
    hi = vals[min(n_boot - 1, int(0.975 * n_boot))]
    return (round(point, 4), round(lo, 4), round(hi, 4))


def verdict_higher(r):
    if r is None:
        return "NA"
    _, lo, hi = r
    if lo > 1.0:
        return "S_FASTER"
    if hi < 1.0:
        return "S_SLOWER"
    return "NO_DIFF"


def verdict_lower(r):
    if r is None:
        return "NA"
    _, lo, hi = r
    if hi < 1.0:
        return "S_LOWER"
    if lo > 1.0:
        return "S_HIGHER"
    return "NO_DIFF"


def sparse_p95(d):
    return max(d["c1_p95"], d["c2_p95"], d["c3_p95"])


out = {"status_recs": status_recs, "cells": {}}
print("== ADP-B A/B 汇总 ==")
for cell in CELLS:
    blocks = by_cell_blocks(cell)
    st = status_recs.get(cell, {})
    cinfo = {"clean_blocks": len(blocks), "status": st.get("status", "NO_RUN"), "med": {}, "cmp": {}}
    print(f"\n[{cell}] status={cinfo['status']} full_blocks={len(blocks)}")
    for arm in ARMS:
        tp = median([b[arm]["tp"] for b in blocks])
        sw = median([b[arm]["sw_per_1k_pop"] for b in blocks]) if blocks else 0
        sp95 = median([sparse_p95(b[arm]) for b in blocks]) if blocks else 0
        cinfo["med"][arm] = {"tp": round(tp, 1), "sw_per_1k": round(sw, 2), "sparse_p95_ms": round(sp95 / 1e6, 3) if sp95 else 0}
        if arm == "ADPB" and blocks:
            cinfo["med"]["ADPB"].update({
                "q_windows": median([b["ADPB"]["q_windows"] for b in blocks]),
                "probe_started": median([b["ADPB"]["probe_started"] for b in blocks]),
                "probe_committed": median([b["ADPB"]["probe_committed"] for b in blocks]),
                "probe_rolled_back": median([b["ADPB"]["probe_rolled_back"] for b in blocks]),
                "pressure_downs": median([b["ADPB"]["pressure_downs"] for b in blocks]),
                "redline_drops": median([b["ADPB"]["redline_drops"] for b in blocks]),
                "q_end_med": median([b["ADPB"]["q_limit_end"] for b in blocks]),
            })
        print(f"  {arm:5s} tp={tp/1e6:7.3f}M/s  sw/1k={sw:7.2f}  sparse_p95={sp95/1e6:7.2f}ms")
    if blocks:
        for den in ["Q4", "Q32", "Q128", "SFIFO"]:
            r_tp = ratio_boot(blocks, lambda d: d["tp"], "ADPB", den)
            r_sp = ratio_boot(blocks, sparse_p95, "ADPB", den)
            cinfo["cmp"][f"tp_vs_{den}"] = {"ratio": r_tp, "verdict": verdict_higher(r_tp)}
            cinfo["cmp"][f"sparsep95_vs_{den}"] = {"ratio": r_sp, "verdict": verdict_lower(r_sp)}
            print(f"  ADPB/{den:5s} tp ratio={r_tp} ({verdict_higher(r_tp)})   sparse_p95 ratio={r_sp} ({verdict_lower(r_sp)})")
    out["cells"][cell] = cinfo

# 预注册假设 H1–H4
h = {}
h1_cells = {}
for c in ["ctx_c2_w16", "ctx_c10_w16"]:
    cc = out["cells"][c]
    h1_cells[c] = cc["cmp"].get("tp_vs_Q4", {}).get("ratio")
h["H1_pass"] = all(
    r is not None and r[0] >= 1.05 and r[1] > 1.0 for r in h1_cells.values()
)
h["H1_detail"] = h1_cells

# H2: GM of ADPB / best_static over all 8 cells
gm_terms = []
min_ratio = None
for c in CELLS:
    cc = out["cells"][c]
    if cc["med"]["Q4"]["tp"] == 0:
        continue
    best_static_tp = max(cc["med"][a]["tp"] for a in ["Q4", "Q32", "Q128", "SFIFO"])
    r = cc["med"]["ADPB"]["tp"] / best_static_tp if best_static_tp else 0
    cc["vs_best_static_tp"] = round(r, 4)
    gm_terms.append(r)
    min_ratio = r if min_ratio is None else min(min_ratio, r)
gm = 1.0
for r in gm_terms:
    gm *= r
gm = gm ** (1.0 / len(gm_terms)) if gm_terms else 0
h["H2_gm_vs_best_static"] = round(gm, 4)
h["H2_min_vs_best_static"] = round(min_ratio, 4) if min_ratio is not None else None
h["H2_pass"] = gm >= 0.97 and (min_ratio is not None and min_ratio >= 0.90)

# H3: 洪泛稀疏尾 vs 长批最优者 + 吞吐代价 vs Q32
h3_detail = {}
for c in ["flood_c0_w16", "flood_c2_w16"]:
    blocks = by_cell_blocks(c)
    q128_tp = out["cells"][c]["med"]["Q128"]["tp"]
    sfifo_tp = out["cells"][c]["med"]["SFIFO"]["tp"]
    best_long = "Q128" if q128_tp >= sfifo_tp else "SFIFO"
    r_sp = ratio_boot(blocks, sparse_p95, "ADPB", best_long)
    r_tp_q32 = ratio_boot(blocks, lambda d: d["tp"], "ADPB", "Q32")
    h3_detail[c] = {
        "best_long_arm": best_long,
        "sparse_vs_best_long": r_sp,
        "sparse_verdict": verdict_lower(r_sp),
        "tp_vs_Q32": r_tp_q32,
        "tp_vs_Q32_verdict": verdict_higher(r_tp_q32),
    }
h["H3_detail"] = h3_detail

# H4: 机制行使
h4_detail = {}
for c in CELLS:
    m = out["cells"][c]["med"].get("ADPB", {})
    h4_detail[c] = {k: m.get(k) for k in ("q_windows", "probe_started", "probe_committed", "probe_rolled_back", "pressure_downs", "redline_drops")}
h["H4_detail"] = h4_detail

out["hypotheses"] = h
(BASE / "results" / f"{SUFFIX}_summary.json").write_text(json.dumps(out, indent=2, ensure_ascii=False), encoding="utf-8", newline="\n")
print("\n== 预注册假设 ==")
print(json.dumps(h, indent=2, ensure_ascii=False))
