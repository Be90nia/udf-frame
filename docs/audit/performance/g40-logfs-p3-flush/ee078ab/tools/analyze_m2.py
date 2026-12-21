# -*- coding: utf-8 -*-
"""#266 P3/P4 配对统计与判定（证据包 tools/analyze_m2.py；2026-12-21 gh-335
审计复核入库，两包同一套）。

上游：verify/2026-12-20-final/analyze_m2.py（原始采集会话脚本）。本副本仅三处
自适配：①布局——数据读 <包根>/logs/rotation.csv（原版为脚本目录下 face 子目录）；
②输出落点——无参数时重建件写 <包根>/repro/（归档判定件只读，跑完与其 cmp 应
逐字节一致）；带 <rerun_root> 参数时按 verify 侧布局读 <rerun_root>/<face>/
logs/rotation.csv，判定件写各 face 目录根（采集重跑链用）；③输出行尾钉 LF
（原版 Windows 默认 CRLF，归档件已归一 LF——钉 LF 才能逐字节可比）。统计与
判定逻辑逐行未动。

协议（prereg v1.1 判定序）：① 每臂首4 vs 末4 轮 median 漂移 >15% ⇒ 该臂参与的
比较 INCONCLUSIVE(io-drift)；② CI 完整落 ±MDE_log 带内 ⇒ NO-CHANGE；
③ CI 越带且 |median log| < MDE_log ⇒ INCONCLUSIVE(sub-MDE)；
④ |median log| >= MDE_log ⇒ CHANGE-CONFIRMED。
统计：paired log-ratio median / IQR / MAD / 95% bootstrap CI
（percentile 10,000 次，种子 20261220，逐比较独立实例化）。
"""
import csv
import json
import math
import os
import random
import statistics
import sys

BASE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))  # 包根
FACE_DIR = {"P3": "p3-flush", "P4": "p4-mask"}
ROUNDS = 12
SEED = 20261220
MDE_LOG = {"P3": {"C1": 0.13976, "C2": 0.13976, "C3": 0.13976},
           "P4": {"C1": 0.13976, "C2": 0.13976, "C3": 0.09531}}
COMPARISONS = {
    "P3": [("C1", "flushalways_line_128b", "flushauto_batch_128b", "产品逐行 flush ↔ 批量提交（耐久语义↔成本分账核心）"),
           ("C2", "flushauto_batch_128b", "flushnever_raw_128b", "批量提交屏障 ↔ 无耐久契约地板"),
           ("C3", "flushalways_line_128b", "flushnever_raw_128b", "总耐久溢价（C1/C2 交叉验证）")],
    "P4": [("C1", "maskon_commit_128b", "maskoff_commit_128b", "128B 事件端到端内联掩码成本"),
           ("C2", "maskon_commit_4kib", "maskoff_commit_4kib", "4KiB 事件端到端（掩码放大档）"),
           ("C3", "maskon_api_128b", "maskoff_api_128b", "隔离步成本锚（同 TU 配对）")],
}


def load_face(root):
    path = os.path.join(root, "logs", "rotation.csv")
    rows = list(csv.DictReader(open(path, encoding="utf-8")))
    vals = {}  # (pair, arm) -> median_ns，重试取最后一条有效
    for r in rows:
        if r["valid"] in ("OK", "OK-RETRY") and r["median_ns"]:
            vals[(r["pair"], r["arm"])] = float(r["median_ns"])
    return vals


def boot_ci(xs, n=10000, seed=SEED):
    rng = random.Random(seed)
    meds = []
    for _ in range(n):
        samp = [xs[rng.randrange(len(xs))] for _ in range(len(xs))]
        meds.append(statistics.median(samp))
    meds.sort()
    return meds[int(0.025 * n)], meds[int(0.975 * n)]


def analyze_face(fid, root, out_dir):
    vals = load_face(root)
    arm_stats = {}
    all_arms = []
    for c in COMPARISONS[fid]:
        for a in (c[1], c[2]):
            if a not in all_arms:
                all_arms.append(a)
    # 每臂 12 轮读数 + 漂移哨兵（首4 vs 末4）。
    for arm in all_arms:
        series = [vals.get((f"{fid}-r{i:02d}", arm)) for i in range(1, ROUNDS + 1)]
        have = [v for v in series if v is not None]
        drift = None
        if len(have) == ROUNDS:
            first, last = have[:4], have[-4:]
            mf, ml = statistics.median(first), statistics.median(last)
            drift = max(ml / mf, mf / ml) - 1.0
        arm_stats[arm] = dict(median_ns=statistics.median(have) if have else None,
                              n=len(have), drift=drift)
    results = []
    pair_rows = []
    for cid, a, b, question in COMPARISONS[fid]:
        ratios, pairs, missing = [], [], []
        orders = []
        for i in range(1, ROUNDS + 1):
            pid = f"{fid}-r{i:02d}"
            va, vb = vals.get((pid, a)), vals.get((pid, b))
            if va is None or vb is None:
                missing.append(pid)
                continue
            ratios.append(math.log(va / vb))
            orders.append("AB" if i % 2 == 1 else "BA")
            pair_rows.append(dict(comparison=cid, pair_id=pid, a_arm=a, b_arm=b,
                                  a_median_ns=round(va, 3), b_median_ns=round(vb, 3),
                                  log_ratio=round(math.log(va / vb), 5),
                                  round=i, order=orders[-1]))
        entry = dict(cid=cid, a=a, b=b, question=question, n=len(ratios),
                     missing_pairs=missing, ab=orders.count("AB"), ba=orders.count("BA"))
        if ratios:
            med = statistics.median(ratios)
            lo, hi = boot_ci(ratios)
            entry.update(median_log=med, ratio_pct=round((math.exp(med) - 1) * 100, 2),
                         ci=[round(lo, 5), round(hi, 5)],
                         iqr=[round(statistics.quantiles(ratios, n=4)[0], 5),
                              round(statistics.quantiles(ratios, n=4)[2], 5)],
                         mad=round(statistics.median([abs(x - med) for x in ratios]), 5),
                         a_median_ns=arm_stats[a]["median_ns"], b_median_ns=arm_stats[b]["median_ns"])
            mde = MDE_LOG[fid][cid]
            drift_bad = [arm for arm in (a, b) if arm_stats[arm]["drift"] is not None
                         and arm_stats[arm]["drift"] > 0.15]
            if drift_bad:
                entry["decision"] = "INCONCLUSIVE(io-drift)"
                entry["io_drift_arms"] = {arm: round(arm_stats[arm]["drift"], 4) for arm in drift_bad}
            elif lo >= -mde and hi <= mde:
                entry["decision"] = "NO-CHANGE"
            elif abs(med) < mde:
                entry["decision"] = "INCONCLUSIVE(sub-MDE)"
            else:
                entry["decision"] = "CHANGE-CONFIRMED"
        else:
            entry["decision"] = "INCOMPLETE"
        results.append(entry)
    out = dict(fid=fid, arms=arm_stats, comparisons=results)
    os.makedirs(out_dir, exist_ok=True)
    dest = os.path.join(out_dir, "analysis.json")
    with open(dest, "w", encoding="utf-8", newline="\n") as f:
        json.dump(out, f, indent=2, ensure_ascii=False)
    pdest = os.path.join(out_dir, "pairs.csv")
    with open(pdest, "w", encoding="utf-8", newline="") as f:
        w = csv.DictWriter(f, fieldnames=["comparison", "pair_id", "a_arm", "b_arm",
                                          "a_median_ns", "b_median_ns", "log_ratio",
                                          "round", "order"], lineterminator="\n")
        w.writeheader()
        w.writerows(pair_rows)
    return out


def detect_face(root):
    """包内归档布局：face 由 rotation.csv 的 face 列自证（每包只含一面）。"""
    with open(os.path.join(root, "logs", "rotation.csv"), encoding="utf-8") as f:
        for r in csv.DictReader(f):
            if r.get("face") in FACE_DIR:
                return r["face"]
    return None


def main():
    rerun_root = sys.argv[1] if len(sys.argv) > 1 else None
    if rerun_root:
        # 采集重跑布局：分析 <rerun_root>/<face>/ 中数据存在的一面或双面。
        jobs = []
        for fid in ("P3", "P4"):
            root = os.path.join(rerun_root, FACE_DIR[fid])
            if os.path.isfile(os.path.join(root, "logs", "rotation.csv")):
                jobs.append((fid, root, root, os.path.relpath(root, BASE)))
    else:
        # 包内归档布局：face 由数据自证，只分析本包一面；重建件落 <包根>/repro/
        # （归档判定件只读）。
        if not os.path.isfile(os.path.join(BASE, "logs", "rotation.csv")):
            jobs = []
        else:
            fid = detect_face(BASE)
            jobs = [(fid, BASE, os.path.join(BASE, "repro"), "包内归档 → 重建件 repro/")] if fid else []
    for fid, root, out_dir, where in jobs:
        out = analyze_face(fid, root, out_dir)
        print(f"=== {fid}（{where}）===")
        for arm, st in out["arms"].items():
            print(f"  {arm}: median={st['median_ns'] and round(st['median_ns'],1)}ns n={st['n']} drift={st['drift'] is not None and round(st['drift'],4)}")
        for c in out["comparisons"]:
            extra = ""
            if "median_log" in c:
                extra = (f" med_log={c['median_log']:.5f} ({c['ratio_pct']:+.2f}%) "
                         f"CI=[{c['ci'][0]:.5f},{c['ci'][1]:.5f}] a={c['a_median_ns']:.1f}ns b={c['b_median_ns']:.1f}ns")
            print(f"  {c['cid']} {c['a']} <-> {c['b']}: n={c['n']} ({c['ab']}AB/{c['ba']}BA){extra} => {c['decision']}")


if __name__ == "__main__":
    main()
