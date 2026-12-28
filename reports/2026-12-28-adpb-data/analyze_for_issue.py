import json, random, statistics, collections, math

BASE = r"E:/Projcet/udf-frame/verify/2026-12-28-adpb-ab/results"

def load_blocks(path, need_arms=None):
    rows = [json.loads(l) for l in open(path, encoding="utf-8") if l.strip()]
    groups = collections.defaultdict(list)
    for r in rows:
        if r.get("status_rec"):
            continue
        groups[(r["cell"], r["block"])].append(r)
    by_cell = collections.defaultdict(list)
    for (cell, _), g in groups.items():
        m = {r["arm"]: r for r in g}
        if len(g) != len(m):
            continue
        if need_arms and not all(a in m for a in need_arms):
            continue
        by_cell[cell].append(m)
    return by_cell

def boot_ratio(vals, n=2000, seed=42):
    rng = random.Random(seed)
    means = []
    m = len(vals)
    for _ in range(n):
        s = sum(vals[rng.randrange(m)] for _ in range(m)) / m
        means.append(s)
    means.sort()
    return sum(vals) / m, means[int(0.025 * n)], means[int(0.975 * n)]

def report_set(title, path, refs):
    data = load_blocks(path, need_arms=["ADPB"])
    print("###", title, "| 完整ADPB区组格数:", len(data), {c: len(v) for c, v in sorted(data.items())})
    for cell in sorted(data):
        pairs = data[cell]
        arms = sorted(pairs[0].keys())
        tp_med = {a: statistics.median(p[a]["tp"] for p in pairs) / 1e6 for a in arms}
        sw_med = {a: statistics.median(p[a]["sw_per_1k_pop"] for p in pairs) for a in arms}
        print(f"\n[{cell}] n={len(pairs)}")
        print("  tp(M/s):", {a: round(v, 3) for a, v in tp_med.items()})
        print("  sw/1k  :", {a: round(v, 1) for a, v in sw_med.items()})
        for ref in refs:
            if ref not in arms:
                continue
            vals = [p["ADPB"]["tp"] / p[ref]["tp"] for p in pairs]
            mean, lo, hi = boot_ratio(vals)
            verdict = "FASTER" if lo > 1.03 else ("SLOWER" if hi < 0.97 else "NO_DIFF")
            print(f"  tp比 ADPB/{ref:5s} = {mean:.4f} [{lo:.4f}, {hi:.4f}] {verdict}")
        if "probe_started" in pairs[0]["ADPB"]:
            b = [p["ADPB"] for p in pairs]
            med = lambda k: statistics.median(x[k] for x in b)
            qend = dict(collections.Counter(x["q_limit_end"] for x in b))
            print(f"  ADPB内部: q_windows={med('q_windows')} 发起试次={med('probe_started')} 提交={med('probe_committed')} 回滚={med('probe_rolled_back')} 压力退={med('pressure_downs')} 红线={med('redline_drops')} 终态q={qend}")

report_set("实验1_初版正式(夹死q=16)", f"{BASE}/formal.jsonl", ["Q4", "Q32", "Q128", "SFIFO"])
report_set("实验1_修夹死后但未配平t_limit(1ms紧箍咒)", f"{BASE}/formal_fixed.jsonl", ["Q4", "Q32", "Q128", "SFIFO"])
report_set("实验1_配平t_limit=50ms重跑", f"{BASE}/formal_eqt.jsonl", ["Q4", "Q32", "Q128", "SFIFO"])
report_set("实验2_真L1工作集(统一t_limit=50ms)", f"{BASE}/exp2_formal.jsonl", ["Q4", "Q16", "Q64", "SFIFO"])
