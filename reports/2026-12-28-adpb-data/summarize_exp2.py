"""实验 2 汇总与预注册裁决。"""
import json, random, statistics, sys
from pathlib import Path

BASE = Path(__file__).resolve().parent
SUFFIX = sys.argv[1] if len(sys.argv) > 1 else "exp2_formal"
data = [json.loads(l) for l in open(BASE / "results" / f"{SUFFIX}.jsonl", encoding="utf-8") if l.strip()]
status_recs = {r["cell"]: r for r in data if r.get("status_rec")}
rows = [r for r in data if not r.get("status_rec")]
CELLS = ["ws_c0_w16", "ws_skew_w16", "ws_pulse_w16", "ws_c0_w4"]
ARMS = ["Q4", "Q16", "Q64", "SFIFO", "ADPB"]


def by_blocks(cell):
    blocks = {}
    for r in rows:
        if r["cell"] == cell:
            blocks.setdefault(r["block"], {})[r["arm"]] = r
    return [blocks[k] for k in sorted(blocks) if all(a in blocks[k] for a in ARMS)]


def median(v):
    return statistics.median(v) if v else float("nan")


def boot(blocks, fn, num, den, n=2000):
    if not blocks:
        return None
    st = lambda bs: median([fn(b[num]) for b in bs]) / max(1e-9, median([fn(b[den]) for b in bs]))
    pt = st(blocks)
    rng = random.Random(20261228)
    vals = sorted(st([blocks[rng.randrange(len(blocks))] for _ in range(len(blocks))]) for _ in range(n))
    return (round(pt, 4), round(vals[int(0.025 * n)], 4), round(vals[min(n - 1, int(0.975 * n))], 4))


def vh(r):
    return "NA" if not r else ("S_FASTER" if r[1] > 1 else ("S_SLOWER" if r[2] < 1 else "NO_DIFF"))


def vl(r):
    return "NA" if not r else ("S_LOWER" if r[2] < 1 else ("S_HIGHER" if r[1] > 1 else "NO_DIFF"))


out = {"status_recs": status_recs, "cells": {}}
for c in CELLS:
    bs = by_blocks(c)
    ci = {"n": len(bs), "status": status_recs.get(c, {}).get("status", "?"), "med": {}, "cmp": {}}
    print(f"\n[{c}] blocks={len(bs)} status={ci['status']}")
    for a in ARMS:
        tp = median([b[a]["tp"] for b in bs])
        sw = median([b[a]["sw_per_1k_pop"] for b in bs]) if bs else 0
        sp = median([max(b[a]["c1_p95"], b[a]["c2_p95"], b[a]["c3_p95"]) for b in bs]) if bs else 0
        ci["med"][a] = {"tp": round(tp, 1), "sw_per_1k": round(sw, 2), "sparse_p95_ms": round(sp / 1e6, 3) if sp else 0}
        if a == "ADPB" and bs:
            ci["med"][a].update({k: median([b[a][k] for b in bs]) for k in ("q_windows", "probe_started", "probe_committed", "probe_rolled_back", "pressure_downs", "redline_drops", "q_limit_end")})
        print(f"  {a:5s} tp={tp/1e6:.3f}M/s sw/1k={sw:.1f} sp95={sp/1e6:.2f}ms")
    if bs:
        for den in ["Q4", "Q16", "Q64", "SFIFO"]:
            r1 = boot(bs, lambda d: d["tp"], "ADPB", den)
            r2 = boot(bs, lambda d: d["sw_per_1k_pop"], "ADPB", den)
            ci["cmp"][f"tp_vs_{den}"] = {"r": r1, "v": vh(r1)}
            ci["cmp"][f"sw_vs_{den}"] = {"r": r2, "v": vl(r2)}
            print(f"  ADPB/{den:5s} tp={r1} ({vh(r1)})  sw={r2} ({vl(r2)})")
        # 静态 Q64/Q16 vs Q4 红利
        for s in ["Q16", "Q64", "SFIFO"]:
            rs = boot(bs, lambda d: d["tp"], s, "Q4")
            ci["cmp"][f"tp_{s}_vs_Q4"] = {"r": rs, "v": vh(rs)}
            print(f"  静态 {s}/Q4 tp={rs} ({vh(rs)})")
    out["cells"][c] = ci

(BASE / "results" / f"{SUFFIX}_summary.json").write_text(json.dumps(out, indent=2, ensure_ascii=False), encoding="utf-8", newline="\n")
