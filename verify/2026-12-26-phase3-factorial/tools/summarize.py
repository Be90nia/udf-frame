#!/usr/bin/env python3
"""Phase 3 `C×P×B` 2³ 全因子汇总与裁决（纯 Python 标准库，不重跑计时）。

输入：results/ 下 bench/smoke 产出的 rounds_{cell}.csv / pairs_{cell}.csv，
以及 ../harness/prereg_params.txt（冻结阈值：S_FASTER iff CI_high<0.970、
S_SLOWER iff CI_low>1.030、S5 回退阈 CI_low>1.020、bootstrap 2000 次）。

口径（PREREG §3/§4）：
- 臂 vs `C0P0B0` 按轮配对 log-ratio，2000 次 bootstrap 95% 百分位 CI；
- 因子主效应 = 含该因子=1 的 4 臂 geomean / =0 的 4 臂 geomean（按轮配对）；
- 二阶交互 = 比值 of 比值（层内主效应差），三阶 = 二阶交互的层间差；
- L3 停止规则：有效对（全臂 clean 且 C0P0B0 dropped_overflow>0）≥12，最多 24 轮，
  不足 = 该 cell INCONCLUSIVE；
- 表1 = G-P（L1/L2 P 主效应）与 G-B（L3 改善 + L4 无回退）；表2 = C 主效应
  （L1/L2 P1 真实局部性层）+ C×P、C×B、C×P×B 交互 + S5 负对照（含 W=4）。

输出：results/summary.json、results/tables.md；裁决字段全量输出（数值有效性
由数据量决定，冒烟 1 轮数据 CI 退化为点估计、判 NO_DIFF，仅验管线）。
"""
from __future__ import annotations

import csv
import json
import math
import random
import statistics
import sys
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent          # tools/
ROOT = HERE.parent
RESULTS = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "results"


def read_params(path: Path) -> dict[str, int]:
    out = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        k, v = line.split("=", 1)
        out[k.strip()] = int(v.strip())
    return out


P = read_params(ROOT / "harness" / "prereg_params.txt")
B_BOOT = P["bootstrap_iters"]
SEED = P["seed"]
FASTER_HI = P["ci_faster_high_pm"] / 1000.0   # 0.970
SLOWER_LO = P["ci_slower_low_pm"] / 1000.0    # 1.030
S5_LO = P["s5_regress_low_pm"] / 1000.0       # 1.020

ARMS = [
    ("C0P0B0", 0, 0, 0), ("C0P0B1", 0, 0, 1), ("C0P1B0", 0, 1, 0), ("C0P1B1", 0, 1, 1),
    ("C1P0B0", 1, 0, 0), ("C1P0B1", 1, 0, 1), ("C1P1B0", 1, 1, 0), ("C1P1B1", 1, 1, 1),
]
BASE = "C0P0B0"
LOADS = ["L1", "L2", "L3", "L4", "L5"]
WORKERS = [16, 4]
CELLS = [f"{l}_W{w}" for l in LOADS for w in WORKERS]

# (metric, kind, better)  kind: ratio | ratio_smooth | ppdiff
METRICS = [
    ("makespan_ns", "ratio", "lower"),
    ("tp", "ratio", "higher"),
    ("c0_p95_ns", "ratio", "lower"),
    ("c1_p95_ns", "ratio", "lower"),
    ("c2_p95_ns", "ratio", "lower"),
    ("oldest_ready_ns", "ratio", "lower"),
    ("cache_hit_rate", "ppdiff", "higher"),
    ("dropped_overflow", "ratio_smooth", "lower"),
    ("constructed", "ratio", "lower"),
    ("streak_max", "ratio", "lower"),
]
INTERACTION_METRICS = [
    ("makespan_ns", "ratio"),
    ("tp", "ratio"),
    ("c0_p95_ns", "ratio"), ("c1_p95_ns", "ratio"), ("c2_p95_ns", "ratio"),
    ("oldest_ready_ns", "ratio"),
    ("dropped_overflow", "ratio_smooth"),
    ("constructed", "ratio"),
]


def stable_seed(s: str) -> int:
    return zlib.crc32(s.encode("utf-8"))


def bootstrap_ci(logs: list[float], seed: int) -> tuple[float, float]:
    """2000 次重采样均值的 95% 百分位 CI（log 域）。"""
    n = len(logs)
    if n == 0:
        return (float("nan"), float("nan"))
    if n == 1:
        return (logs[0], logs[0])
    rng = random.Random(seed)
    stats = []
    for _ in range(B_BOOT):
        stats.append(statistics.fmean(logs[rng.randrange(n)] for _ in range(n)))
    stats.sort()
    return (stats[int(0.025 * B_BOOT)], stats[min(B_BOOT - 1, int(0.975 * B_BOOT))])


def verdict_ratio(lo: float, hi: float, better: str) -> str:
    if math.isnan(lo):
        return "UNDEFINED"
    if better == "lower":
        faster, slower = hi < FASTER_HI, lo > SLOWER_LO
    else:
        faster, slower = lo > 2.0 - FASTER_HI, hi < 2.0 - SLOWER_LO
    return "S_FASTER" if faster else ("S_SLOWER" if slower else "NO_DIFF")


def verdict_pp(lo_pp: float, hi_pp: float) -> str:
    return "S_FASTER" if lo_pp > 0 else ("S_SLOWER" if hi_pp < 0 else "NO_DIFF")


def paired_stats(vals_num: list[float], vals_den: list[float], key: str, kind: str,
                 better: str, seed: int) -> dict:
    out: dict = {"metric": key, "n_pairs": min(len(vals_num), len(vals_den))}
    if kind == "ppdiff":
        diffs = [(a - b) * 100.0 for a, b in zip(vals_num, vals_den)]
        mean = statistics.fmean(diffs) if diffs else float("nan")
        lo, hi = bootstrap_ci(diffs, seed)
        out.update({
            "kind": "ppdiff", "mean_pp_diff": mean,
            "ci_lo_pp": lo, "ci_hi_pp": hi,
            "num_median": statistics.median(vals_num) if vals_num else float("nan"),
            "den_median": statistics.median(vals_den) if vals_den else float("nan"),
            "verdict": verdict_pp(lo, hi),
        })
        return out
    if kind == "ratio_smooth":
        pairs = [(a + 1.0) / (b + 1.0) for a, b in zip(vals_num, vals_den)]
    else:
        pairs = [a / b for a, b in zip(vals_num, vals_den) if a > 0 and b > 0]
    logs = [math.log(x) for x in pairs if x > 0 and math.isfinite(x)]
    gm = math.exp(statistics.fmean(logs)) if logs else float("nan")
    lo, hi = bootstrap_ci(logs, seed)
    lo_r = math.exp(lo) if logs else float("nan")
    hi_r = math.exp(hi) if logs else float("nan")
    out.update({
        "kind": kind, "gm_ratio": gm,
        "ci_lo": lo_r, "ci_hi": hi_r,
        "verdict": verdict_ratio(lo_r, hi_r, better),
    })
    return out


def load_cell(cell: str) -> tuple[dict[int, dict[str, dict]], int, int, bool]:
    """读 rounds_{cell}.csv → (全 8 臂 clean 的轮, rounds 总数, L3 有效对数,
    unclean 回退标志)。无任何 clean 轮时（如冒烟在 cargo run 父进程下产生，
    进程表必然含 cargo）回退到全部轮并打上 unclean_fallback 标记——正式采数
    永远走 clean 口径，回退仅供管线验证。"""
    path = RESULTS / f"rounds_{cell}.csv"
    if not path.exists():
        return {}, 0, 0, False
    with path.open(newline="", encoding="utf-8") as f:
        rows = list(csv.DictReader(f))
    seen: set[int] = set()
    by_round_all: dict[int, dict[str, dict]] = {}
    by_round_clean: dict[int, dict[str, dict]] = {}
    for r in rows:
        rd = int(r["round"])
        seen.add(rd)
        by_round_all.setdefault(rd, {})[r["arm"]] = r
        if r["clean"] == "1":
            by_round_clean.setdefault(rd, {})[r["arm"]] = r
    rounds_total = len(seen)
    clean = {rd: arms for rd, arms in by_round_clean.items() if len(arms) == 8}
    unclean_fallback = False
    if not clean and by_round_all:
        clean = {rd: arms for rd, arms in by_round_all.items() if len(arms) == 8}
        unclean_fallback = True
    valid_l3 = 0
    if cell.startswith("L3"):
        for rd, arms in clean.items():
            base = arms.get(BASE)
            if base and float(base["dropped_overflow"]) > 0:
                valid_l3 += 1
    return clean, rounds_total, valid_l3, unclean_fallback


def cell_effects(clean_rounds: dict[int, dict[str, dict]], cell: str) -> dict:
    """因子主效应与交互（按轮配对，log 域均值 ± bootstrap CI）。"""
    out: dict = {}
    rounds = sorted(clean_rounds)
    seed_base = SEED + stable_seed(cell) % 1_000_000
    for key, kind in INTERACTION_METRICS:
        eff: dict = {}
        for fi, fac in enumerate(("C", "P", "B")):
            logs = []
            for rd in rounds:
                arms = clean_rounds[rd]
                one = [math.log(float(arms[a][key]) + 1.0) if kind == "ratio_smooth"
                       else math.log(float(arms[a][key]))
                       for a, c, p, b in ARMS if (c, p, b)[fi] == 1]
                zero = [math.log(float(arms[a][key]) + 1.0) if kind == "ratio_smooth"
                        else math.log(float(arms[a][key]))
                        for a, c, p, b in ARMS if (c, p, b)[fi] == 0]
                if not one or not zero:
                    continue
                logs.append(statistics.fmean(one) - statistics.fmean(zero))
            lo, hi = bootstrap_ci(logs, seed_base + fi)
            eff[fac] = {
                "gm_ratio": math.exp(statistics.fmean(logs)) if logs else float("nan"),
                "ci_lo": math.exp(lo), "ci_hi": math.exp(hi),
                "n_rounds": len(logs),
                # 方向按指标名判定：tp 是吞吐（越高越好），其余 ratio 指标越低越好。
                # 修复记录：旧版误用 kind != "tp"（kind 恒为 "ratio"），导致 tp 方向恒反。
                "verdict": verdict_ratio(math.exp(lo), math.exp(hi),
                                         "higher" if key == "tp" else "lower"),
            }
        # 二阶：层内主效应差。
        for (fa, fb) in (("C", "P"), ("C", "B"), ("P", "B")):
            ia = ("C", "P", "B").index(fa)
            ib = ("C", "P", "B").index(fb)
            logs = []
            for rd in rounds:
                arms = clean_rounds[rd]
                # 明确写出 4 个角（ia/fa 层内）。
                def corner(x: int, y: int) -> float:
                    sel = [float(arms[a][key]) + 1.0 if kind == "ratio_smooth" else float(arms[a][key])
                           for a, c, p, b in ARMS
                           if ((c, p, b)[ia] == x and (c, p, b)[ib] == y)]
                    if not sel:
                        return float("nan")
                    return statistics.fmean(math.log(v) for v in sel)
                a11, a10 = corner(1, 1), corner(1, 0)
                a01, a00 = corner(0, 1), corner(0, 0)
                if not any(math.isnan(v) for v in (a11, a10, a01, a00)):
                    logs.append(a11 - a10 - a01 + a00)
            lo, hi = bootstrap_ci(logs, seed_base + 10 + ia * 3 + ib)
            eff[f"{fa}x{fb}"] = {
                "gm_ratio": math.exp(statistics.fmean(logs)) if logs else float("nan"),
                "ci_lo": math.exp(lo), "ci_hi": math.exp(hi),
                "n_rounds": len(logs), "order": 2,
                "verdict": verdict_ratio(math.exp(lo), math.exp(hi),
                                         "higher" if key == "tp" else "lower"),
            }
        # 三阶 C×P×B。
        logs = []
        for rd in rounds:
            arms = clean_rounds[rd]
            def corner3(c1: int, p1: int, b1: int) -> float:
                sel = [float(arms[a][key]) + 1.0 if kind == "ratio_smooth" else float(arms[a][key])
                       for a, c, p, b in ARMS if (c == c1 and p == p1 and b == b1)]
                if not sel:
                    return float("nan")
                return statistics.fmean(math.log(v) for v in sel)
            g = [corner3(c, p, b) for c in (0, 1) for p in (0, 1) for b in (0, 1)]
            if not any(math.isnan(v) for v in g):
                # g 索引 = c*4 + p*2 + b；CPB 交互 = CP|B1 − CP|B0。
                logs.append((g[7] - g[5] - g[6] + g[4]) - (g[3] - g[1] - g[2] + g[0]))
        lo, hi = bootstrap_ci(logs, seed_base + 30)
        eff["CxPxB"] = {
            "gm_ratio": math.exp(statistics.fmean(logs)) if logs else float("nan"),
            "ci_lo": math.exp(lo), "ci_hi": math.exp(hi),
            "n_rounds": len(logs), "order": 3,
            "verdict": verdict_ratio(math.exp(lo), math.exp(hi), "higher" if key == "tp" else "lower"),
        }
        out[key] = eff
    # 倒数一致性断言：tp 与 makespan 主效应互为倒数（errata A1 回归钉）。
    for fac in ("C", "P", "B", "CxP", "CxB", "PxB", "CxPxB"):
        m = out.get("makespan_ns", {}).get(fac)
        t = out.get("tp", {}).get(fac)
        if m and t and not math.isnan(m["gm_ratio"]) and not math.isnan(t["gm_ratio"]):
            prod = m["gm_ratio"] * t["gm_ratio"]
            assert abs(prod - 1.0) < 1e-6, f"tp*makespan != 1 for {fac}: {prod}"
    return out


def cell_pairs(clean_rounds: dict[int, dict[str, dict]], cell: str) -> list[dict]:
    rounds = sorted(clean_rounds)
    out = []
    for name, _, _, _ in ARMS:
        if name == BASE:
            continue
        for key, kind, better in METRICS:
            num = [float(clean_rounds[rd][name][key]) for rd in rounds]
            den = [float(clean_rounds[rd][BASE][key]) for rd in rounds]
            out.append(paired_stats(num, den, key, kind, better,
                                    SEED + stable_seed(cell + name) % 1_000_000 + 7))
            out[-1]["arm"] = name
        # 倒数一致性断言（errata A1 回归钉）：逐臂 tp 与 makespan 比值互为倒数。
        tp = next(p for p in out if p["arm"] == name and p["metric"] == "tp")
        mk = next(p for p in out if p["arm"] == name and p["metric"] == "makespan_ns")
        if not math.isnan(tp["gm_ratio"]) and not math.isnan(mk["gm_ratio"]):
            prod = tp["gm_ratio"] * mk["gm_ratio"]
            assert abs(prod - 1.0) < 1e-6, f"{cell}/{name}: tp*makespan != 1: {prod}"
    return out


def c_effect_within_p1(clean_rounds: dict[int, dict[str, dict]]) -> dict | None:
    """C 主效应（P1 真实局部性层）：gm(C1P1*) / gm(C0P1*)，主指标 makespan。"""
    rounds = sorted(clean_rounds)
    logs = []
    for rd in rounds:
        arms = clean_rounds[rd]
        one = [math.log(float(arms[a]["makespan_ns"])) for a, c, p, b in ARMS if c == 1 and p == 1]
        zero = [math.log(float(arms[a]["makespan_ns"])) for a, c, p, b in ARMS if c == 0 and p == 1]
        if not one or not zero:
            continue
        logs.append(statistics.fmean(one) - statistics.fmean(zero))
    if not logs:
        return None
    lo, hi = bootstrap_ci(logs, SEED + 77)
    gm = math.exp(statistics.fmean(logs))
    return {
        "gm_ratio": gm, "ci_lo": math.exp(lo), "ci_hi": math.exp(hi),
        "n_rounds": len(logs),
        "verdict": verdict_ratio(math.exp(lo), math.exp(hi), "lower"),
    }


def main() -> int:
    if not RESULTS.exists():
        print(f"results dir missing: {RESULTS}")
        return 2
    cells: dict[str, dict] = {}
    for cell in CELLS:
        clean, rounds_total, valid_l3, unclean_fallback = load_cell(cell)
        if not clean:
            cells[cell] = {"status": "MISSING"}
            continue
        status = "OK"
        if cell.startswith("L3") and not unclean_fallback:
            status = "OK" if valid_l3 >= P["l3_min_valid"] else (
                "INCONCLUSIVE" if rounds_total >= P["l3_max_rounds"] else "SHORT")
        elif cell.startswith("L3"):
            status = "OK_SMOKE_PIPE_ONLY"
        entry: dict = {
            "status": status,
            "unclean_fallback": unclean_fallback,
            "rounds_total": rounds_total,
            "rounds_clean": len(clean),
            "valid_l3": valid_l3 if cell.startswith("L3") else None,
            "pairs_vs_base": cell_pairs(clean, cell),
            "effects": cell_effects(clean, cell),
        }
        if cell.startswith(("L1", "L2", "L5")):
            cpl = c_effect_within_p1(clean)
            if cpl:
                entry["c_effect_p1"] = cpl
        cells[cell] = entry

    gates = build_gates(cells)
    summary = {"thresholds": {"faster_ci_high": FASTER_HI, "slower_ci_low": SLOWER_LO,
                              "s5_regress_ci_low": S5_LO, "bootstrap": B_BOOT, "seed": SEED},
               "cells": cells, "gates": gates}
    # LF 落盘纪律：显式 newline="\n"，Windows 默认翻译会产 CRLF。
    with (RESULTS / "summary.json").open("w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(summary, indent=1, ensure_ascii=False) + "\n")
    write_tables(cells, gates)
    n_ok = sum(1 for c in cells.values()
               if c.get("status") not in ("MISSING",) and not c.get("unclean_fallback"))
    n_fallback = sum(1 for c in cells.values() if c.get("unclean_fallback"))
    print(f"[summarize] cells_clean={n_ok} cells_unclean_fallback={n_fallback} "
          f"-> {RESULTS / 'summary.json'}, {RESULTS / 'tables.md'}")
    return 0


def build_gates(cells: dict[str, dict]) -> dict:
    gates: dict = {}

    def eff(cell: str, fac: str, metric: str = "makespan_ns") -> dict | None:
        e = cells.get(cell, {}).get("effects")
        return e.get(metric, {}).get(fac) if e else None

    def pair(cell: str, arm: str, metric: str) -> dict | None:
        for p in cells.get(cell, {}).get("pairs_vs_base", []):
            if p["arm"] == arm and p["metric"] == metric:
                return p
        return None

    # 表1 G-P：L1/L2 P 主效应 + 护栏。
    gp = {}
    for cell in ("L1_W16", "L1_W4", "L2_W16", "L2_W4"):
        main = eff(cell, "P")
        if not main:
            continue
        guard_metrics = ["c0_p95_ns", "c1_p95_ns", "c2_p95_ns", "oldest_ready_ns",
                         "cache_hit_rate", "streak_max"]
        guards = {m: eff(cell, "P", m)["verdict"] for m in guard_metrics
                  if eff(cell, "P", m)}
        green = all(v != "S_SLOWER" for v in guards.values())
        if main["verdict"] == "S_FASTER" and green:
            rec = "推荐：启用本类池（P1）"
        else:
            rec = "不要启用本类池（P1）（不为凑数强推）"
        gp[cell] = {"p_main": main, "guardrails": guards, "guardrails_green": green,
                    "recommendation": rec}
    gates["G-P"] = gp

    # 表1 G-B：L3 争抢改善 + L4 固定成本无回退。
    gb: dict = {}
    for cell in ("L3_W16", "L3_W4"):
        e = cells.get(cell, {})
        if e.get("status") != "OK":
            gb[cell] = {"verdict": e.get("status", "MISSING"),
                        "note": "L3 停止规则未凑满有效对（<12），停手不裁决"}
            continue
        drop = eff(cell, "B", "dropped_overflow")
        hit = eff(cell, "B", "cache_hit_rate")
        tp = eff(cell, "B", "tp")
        p95 = eff(cell, "B", "c2_p95_ns")
        improved = (drop and drop["verdict"] == "S_FASTER") or (
            (hit and hit["verdict"] == "S_FASTER")
            or (tp and tp["verdict"] == "S_FASTER")
            or (p95 and p95["verdict"] == "S_FASTER"))
        gb[cell] = {"dropped_overflow_B": drop, "cache_hit_B": hit, "tp_B": tp,
                    "c2_p95_B": p95, "improved": bool(improved)}
    l4_ok = []
    for cell in ("L4_W16", "L4_W4"):
        main = eff(cell, "B")
        if main:
            l4_ok.append(main["verdict"])
    l3_improved = [v.get("improved") for v in gb.values() if isinstance(v, dict) and "improved" in v]
    if any(l3_improved) and all(v == "NO_DIFF" for v in l4_ok) and l4_ok:
        verdict = "推荐：仅紧预算争抢场景启用（B1）"
    elif any(v == "S_SLOWER" for v in l4_ok):
        verdict = "固定成本超预期：L4 出现 S_SLOWER，启用面收窄并如实披露"
    else:
        verdict = "不推荐启用（L3 无改善证据或 L4 缺数据）"
    gb["verdict"] = verdict
    gates["G-B"] = gb

    # 表2：C 主效应（P1 层）+ 交互 + S5 负对照。
    t2: dict = {"c_main_p1": {}}
    for cell in ("L1_W16", "L1_W4", "L2_W16", "L2_W4"):
        c = cells.get(cell, {}).get("c_effect_p1")
        if c:
            t2["c_main_p1"][cell] = c
    t2["c_main_p1_recommendation"] = (
        "支持类盆推荐面（C1 在 P1 真实局部性配置 S_FASTER）"
        if any(v["verdict"] == "S_FASTER" for v in t2["c_main_p1"].values())
        else "不支持类盆推荐面")
    # errata A3：交互项覆盖全部 10 格（此前只列 L1/L2，L3/L4 缺报）。
    inter: dict = {}
    for cell in CELLS:
        e = cells.get(cell, {}).get("effects")
        if not e:
            continue
        for term in ("CxP", "CxB", "PxB", "CxPxB"):
            inter[f"{cell}.{term}"] = e["makespan_ns"][term]
    t2["interactions_makespan"] = inter
    t2["interaction_reading"] = (
        "CI_high<1 = 叠加有额外收益；CI_low>1 = 叠加有害；否则叠加无明确增量")
    s5: dict = {}
    for cell in ("L5_W16", "L5_W4"):
        c = cells.get(cell, {}).get("c_effect_p1")
        if not c:
            continue
        regressed = c["ci_lo"] > S5_LO
        s5[cell] = {
            **c,
            "regressed_over_2pct": regressed,
            "recommendation": ("不推荐、保留默认 FIFO（CI_low>1.02 显著回退）"
                               if regressed else "无 ≥2% 显著回退（阈 1.02）"),
        }
    t2["s5_negative_control"] = s5
    gates["G-C-table2"] = t2
    return gates


def fmt(res: dict) -> str:
    if res is None:
        return "NA（常数/全零指标无配对比）"
    if res.get("kind") == "ppdiff":
        return f"{res['mean_pp_diff']:+.2f}pp [{res['ci_lo_pp']:+.2f},{res['ci_hi_pp']:+.2f}] {res['verdict']}"
    gm, lo, hi = res.get("gm_ratio", float("nan")), res.get("ci_lo"), res.get("ci_hi")
    if lo is None:
        lo, hi = res.get("ci_lo_pp"), res.get("ci_hi_pp")
    return f"{gm:.3f} [{lo:.3f},{hi:.3f}] {res['verdict']}"


def write_tables(cells: dict[str, dict], gates: dict) -> None:
    lines: list[str] = ["# Phase 3 `C×P×B` 全因子汇总（表1/表2 + 护栏）", ""]
    lines.append("## 表 1（P 与 B 主效应，独立裁决）")
    lines.append("")
    lines.append("### G-P（真实消费 L1/L2，P 主效应 = gm(P1 4臂)/gm(P0 4臂)，makespan）")
    lines.append("")
    lines.append("| cell | P 主效应 (makespan) | 护栏 | 建议 |")
    lines.append("|---|---|---|---|")
    for cell, g in gates["G-P"].items():
        guards = ", ".join(f"{m}={v}" for m, v in g["guardrails"].items())
        lines.append(f"| {cell} | {fmt(g['p_main'])} | {'绿' if g['guardrails_green'] else guards} | {g['recommendation']} |")
    lines.append("")
    lines.append("### G-B（L3 争抢 + L4 固定成本，B 主效应）")
    lines.append("")
    for cell, g in gates["G-B"].items():
        if cell == "verdict":
            lines.append(f"")
            lines.append(f"**G-B 裁决：{g}**")
            continue
        if "improved" in g:
            lines.append(f"- {cell}: dropped_overflow {fmt(g['dropped_overflow_B'])}; "
                         f"cache_hit {fmt(g['cache_hit_B'])}; tp {fmt(g['tp_B'])}; c2_p95 {fmt(g['c2_p95_B'])} "
                         f"→ improved={g['improved']}")
        else:
            lines.append(f"- {cell}: {g['verdict']} — {g.get('note','')}")
    lines.append("")
    lines.append("## 表 2（C×P×B 交互项产品推荐 + S5 负对照）")
    lines.append("")
    lines.append("### C 主效应（L1/L2 P1 真实局部性层，makespan）")
    lines.append("")
    lines.append("| cell | C@P1 gm_ratio [CI] | verdict |")
    lines.append("|---|---|---|")
    for cell, c in gates["G-C-table2"]["c_main_p1"].items():
        lines.append(f"| {cell} | {c['gm_ratio']:.3f} [{c['ci_lo']:.3f},{c['ci_hi']:.3f}] | {c['verdict']} |")
    lines.append("")
    lines.append(f"**推荐面：{gates['G-C-table2']['c_main_p1_recommendation']}**")
    lines.append("")
    lines.append("### 交互项（makespan，比值 of 比值）")
    lines.append("")
    lines.append("| cell.term | gm_ratio [CI] | verdict |")
    lines.append("|---|---|---|")
    for k, v in gates["G-C-table2"]["interactions_makespan"].items():
        lines.append(f"| {k} | {v['gm_ratio']:.3f} [{v['ci_lo']:.3f},{v['ci_hi']:.3f}] | {v['verdict']} |")
    lines.append("")
    lines.append(f"{gates['G-C-table2']['interaction_reading']}")
    lines.append("")
    lines.append("### S5 负对照（无类局部性，阈 CI_low>1.02 冻结）")
    lines.append("")
    for cell, s in gates["G-C-table2"]["s5_negative_control"].items():
        lines.append(f"- {cell}: {s['gm_ratio']:.3f} [{s['ci_lo']:.3f},{s['ci_hi']:.3f}] "
                     f"{s['verdict']} → {s['recommendation']}")
    lines.append("")
    lines.append("## 逐 cell 臂 vs `C0P0B0`（主指标 makespan，按轮配对）")
    lines.append("")
    lines.append("| cell | status | rounds(clean/total) | " + " | ".join(a for a, _, _, _ in ARMS if a != BASE) + " |")
    lines.append("|---|---|---|" + "---|" * 7)
    for cell in CELLS:
        e = cells.get(cell, {})
        if e.get("status") in (None, "MISSING"):
            lines.append(f"| {cell} | MISSING | - | - |")
            continue
        per = {}
        for p in e["pairs_vs_base"]:
            if p["metric"] == "makespan_ns":
                per[p["arm"]] = fmt(p)
        lines.append(f"| {cell} | {e['status']} | {e['rounds_clean']}/{e['rounds_total']} | "
                     + " | ".join(per.get(a, "-") for a, _, _, _ in ARMS if a != BASE) + " |")
    lines.append("")
    lines.append("## L3 停止规则台账")
    lines.append("")
    for cell in ("L3_W16", "L3_W4"):
        e = cells.get(cell, {})
        if e.get("status") in (None, "MISSING"):
            lines.append(f"- {cell}: MISSING")
        else:
            lines.append(f"- {cell}: valid_l3={e['valid_l3']} clean={e['rounds_clean']} "
                         f"total={e['rounds_total']} status={e['status']}")
    lines.append("")
    with (RESULTS / "tables.md").open("w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")


if __name__ == "__main__":
    sys.exit(main())
