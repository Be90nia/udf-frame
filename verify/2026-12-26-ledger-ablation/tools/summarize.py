#!/usr/bin/env python3
"""Wave 1 账本形态消融（T0/T1/T2）汇总与裁决（纯 Python 标准库，不重跑计时）。

输入：results/ 下 bench 产出的 rounds_{cell}.csv，以及 ../harness/prereg_params.txt
（冻结阈值：S_FASTER iff CI_high<0.970、S_SLOWER iff CI_low>1.030、bootstrap 2000 次）。

口径（PREREG §3/§4）：
- M1/M2 vs M0 按轮配对 log-ratio，2000 次 bootstrap 95% 百分位 CI；无交互项、
  无主效应，纯两两配对；
- 裁决指标：makespan_ns(lower)/tp(higher)/dropped_overflow(ratio_smooth,lower)/
  constructed(lower)；held_read_ns_per_op 只报点估计+CI，不设门（verdict=REPORT）；
- L3 停止规则：有效轮（全臂 clean 且 M0 臂 dropped_overflow>0）≥16，最多 24 轮，
  不足 = INCONCLUSIVE；
- T2 选型裁决：M2 吞吐 CI 跨 1 且 held_read CI 跨 1 ⇒ 保留 T0（PREREG §4）。

输出：results/summary.json、results/tables.md。冒烟数据（SMOKE 哨兵）需 --allow-smoke。

用法：summarize.py [RESULTS_DIR] [--allow-smoke]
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
_args = [a for a in sys.argv[1:]]
RESULTS = Path(_args[0]) if _args and not _args[0].startswith("--") else ROOT / "results"
ALLOW_SMOKE = "--allow-smoke" in _args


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
FASTER_HI = P["ci_faster_high_pm"] / 1000.0   # 0.970
SLOWER_LO = P["ci_slower_low_pm"] / 1000.0    # 1.030
L3_MIN_VALID = P["l3_min_valid"]

ARMS = ["M0", "M1", "M2"]
BASE = "M0"
COMP = ["M1", "M2"]
CELLS = ["L3_W16", "L3_W4", "L4_W16", "L4_W4"]

# (metric, kind, better, gated)  kind: ratio | ratio_smooth
METRICS = [
    ("makespan_ns", "ratio", "lower", True),
    ("tp", "ratio", "higher", True),
    ("dropped_overflow", "ratio_smooth", "lower", True),
    ("constructed", "ratio", "lower", True),
    ("held_read_ns_per_op", "ratio", "lower", False),
]
FLOAT_COLS = {"tp", "cache_hit_rate"}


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
    stats = sorted(
        statistics.fmean(logs[rng.randrange(n)] for _ in range(n)) for _ in range(B_BOOT)
    )
    return (stats[int(0.025 * B_BOOT)], stats[min(B_BOOT - 1, int(0.975 * B_BOOT))])


def verdict_ratio(lo: float, hi: float, better: str, gated: bool) -> str:
    if not gated:
        return "REPORT"
    if math.isnan(lo):
        return "UNDEFINED"
    if better == "lower":
        faster, slower = hi < FASTER_HI, lo > SLOWER_LO
    else:
        faster, slower = lo > 2.0 - FASTER_HI, hi < 2.0 - SLOWER_LO
    return "S_FASTER" if faster else ("S_SLOWER" if slower else "NO_DIFF")


def paired_stats(vals_num: list[float], vals_den: list[float], key: str, kind: str,
                 better: str, gated: bool, seed: int) -> dict:
    out: dict = {"metric": key, "n_pairs": min(len(vals_num), len(vals_den))}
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
        "kind": kind, "gated": gated, "gm_ratio": gm,
        "ci_lo": lo_r, "ci_hi": hi_r,
        "verdict": verdict_ratio(lo_r, hi_r, better, gated),
    })
    return out


def load_cell(cell: str) -> tuple[dict[int, dict[str, dict]], int, bool]:
    """读 rounds_{cell}.csv → (按轮分组的轮集, rounds 总数, unclean 回退标志)。
    优先取全 3 臂 clean 的轮；无任何 clean 轮时（冒烟在 cargo run 父进程下产生，
    进程表必然含 cargo）回退到全部轮并打上 unclean_fallback 标记——正式采数
    永远走 clean 口径，回退仅供管线验证。"""
    path = RESULTS / f"rounds_{cell}.csv"
    if not path.exists():
        return {}, 0, False
    with path.open(newline="", encoding="utf-8") as f:
        rows = list(csv.DictReader(f))
    by_round_all: dict[int, dict[str, dict]] = {}
    by_round_clean: dict[int, dict[str, dict]] = {}
    for r in rows:
        rnd = int(r["round"])
        bucket_all = by_round_all.setdefault(rnd, {})
        bucket_all[r["arm"]] = r
        if r["clean"] == "1":
            by_round_clean.setdefault(rnd, {})[r["arm"]] = r
    rounds_total = len(by_round_all)
    if by_round_clean:
        return by_round_clean, rounds_total, False
    return by_round_all, rounds_total, True


def _num(r: dict, col: str) -> float:
    v = r[col]
    return float(v) if col in FLOAT_COLS else float(int(v))


def cell_report(cell: str) -> dict:
    rounds_map, rounds_total, unclean = load_cell(cell)
    out: dict = {"rounds_total": rounds_total, "rounds_used": len(rounds_map),
                 "unclean_fallback": unclean, "arms": {}}
    for rnd, arms in rounds_map.items():
        if cell.startswith("L3"):
            base = arms.get(BASE)
            out["l3_valid_last"] = bool(base and float(base["dropped_overflow"]) > 0
                                        and len(arms) == len(ARMS))
            break
    # L3 有效轮口径：全臂 clean 且 M0 dropped_overflow>0（load_cell 已取 clean 组）。
    if cell.startswith("L3"):
        valid = [rnd for rnd, arms in rounds_map.items()
                 if len(arms) == len(ARMS)
                 and float(arms[BASE]["dropped_overflow"]) > 0]
        out["l3_valid_rounds"] = len(valid)
        out["status"] = "OK" if len(valid) >= L3_MIN_VALID else "INCONCLUSIVE"
    else:
        out["l3_valid_rounds"] = None
        full = [rnd for rnd, arms in rounds_map.items() if len(arms) == len(ARMS)]
        out["status"] = "OK" if len(full) >= P["rounds"] else (
            "OK(PARTIAL)" if out["rounds_used"] > 0 else "NO_DATA")
    if not out["rounds_used"]:
        out["status"] = "NO_DATA"
        return out
    for arm in COMP:
        res: dict = {}
        for metric, kind, better, gated in METRICS:
            nums, dens = [], []
            for rnd in sorted(rounds_map):
                arms = rounds_map[rnd]
                if arm in arms and BASE in arms:
                    nums.append(_num(arms[arm], metric))
                    dens.append(_num(arms[BASE], metric))
            res[metric] = paired_stats(
                nums, dens, metric, kind, better, gated,
                stable_seed(f"{cell}:{arm}:{metric}"))
        out["arms"][arm] = res
    # 护栏：峰值驻留/预算比、命中率中位（每臂，按所用轮）。
    guard: dict = {}
    for arm in ARMS:
        peaks, hits = [], []
        for arms in rounds_map.values():
            if arm in arms:
                r = arms[arm]
                total = float(r["total_bytes"])
                if total > 0:
                    peaks.append(float(r["peak_held_bytes"]) / total)
                hits.append(float(r["cache_hit_rate"]))
        guard[arm] = {
            "max_peak_held_over_total": max(peaks) if peaks else float("nan"),
            "median_cache_hit_rate": statistics.median(hits) if hits else float("nan"),
        }
    out["guard"] = guard
    return out


def _fmt(res: dict) -> str:
    gm, lo, hi = res["gm_ratio"], res["ci_lo"], res["ci_hi"]
    return f"{gm:.3f} [{lo:.3f},{hi:.3f}] {res['verdict']} (n={res['n_pairs']})"


def t2_decision(cells: dict[str, dict]) -> dict:
    """PREREG §4：M2 无可重复净收益（吞吐 CI 跨 1 且 held_read CI 跨 1）⇒ KEEP_T0。"""
    throughput_faster, held_sig, cells_seen = [], [], 0
    for cell, rep in cells.items():
        m2 = rep.get("arms", {}).get("M2")
        if not m2:
            continue
        cells_seen += 1
        thr = m2["makespan_ns"], m2["tp"]
        throughput_faster.append(any(r["verdict"] == "S_FASTER" for r in thr))
        h = m2["held_read_ns_per_op"]
        held_sig.append(not (h["ci_lo"] < 1.0 < h["ci_hi"]))
    if cells_seen == 0:
        return {"decision": "NO_DATA", "rule": "PREREG §4"}
    if any(throughput_faster) or any(held_sig):
        return {"decision": "ESCALATE_GATE2",
                "reason": "M2 shows repeatable net benefit (throughput S_FASTER or held_read CI excludes 1)",
                "rule": "PREREG §4"}
    return {"decision": "KEEP_T0",
            "reason": "M2 no repeatable net benefit: throughput CI crosses 1 and held_read CI crosses 1",
            "rule": "PREREG §4"}


def main() -> int:
    if not RESULTS.exists():
        print(f"results dir missing: {RESULTS}")
        return 2
    if (RESULTS / "SMOKE").exists() and not ALLOW_SMOKE:
        print("refusing to summarize: SMOKE sentinel present (smoke data never enters "
              "formal statistics, PREREG §5). Pass --allow-smoke for pipeline checks.")
        return 3
    cells: dict[str, dict] = {}
    for cell in CELLS:
        cells[cell] = cell_report(cell)
    decision = t2_decision(cells)
    summary = {
        "results_dir": str(RESULTS),
        "smoke": (RESULTS / "SMOKE").exists(),
        "thresholds": {"faster_high": FASTER_HI, "slower_low": SLOWER_LO,
                       "bootstrap_iters": B_BOOT, "l3_min_valid": L3_MIN_VALID},
        "cells": cells,
        "decision": decision,
    }
    (RESULTS / "summary.json").write_text(
        json.dumps(summary, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    lines = ["# Wave 1 账本形态消融（T0/T1/T2）汇总", ""]
    if summary["smoke"]:
        lines += ["**SMOKE 数据（TRACKR_SMOKE=1）——不进正式统计**", ""]
    for cell, rep in cells.items():
        lines.append(f"## {cell} — status={rep['status']} "
                     f"rounds_used={rep['rounds_used']}/{rep['rounds_total']}"
                     + (f" l3_valid={rep.get('l3_valid_rounds')}" if rep.get("l3_valid_rounds") is not None else "")
                     + (" [unclean_fallback]" if rep["unclean_fallback"] else ""))
        lines.append("")
        lines.append("| metric | M1 vs M0 | M2 vs M0 |")
        lines.append("|---|---|---|")
        for metric, _kind, _better, _gated in METRICS:
            m1 = rep["arms"].get("M1", {}).get(metric)
            m2 = rep["arms"].get("M2", {}).get(metric)
            lines.append(f"| {metric} | {_fmt(m1) if m1 else '-'} | {_fmt(m2) if m2 else '-'} |")
        if rep.get("guard"):
            g = rep["guard"]
            lines.append("")
            lines.append("guard: " + "; ".join(
                f"{a} peak/total={g[a]['max_peak_held_over_total']:.3f}, "
                f"hit_med={g[a]['median_cache_hit_rate']:.3f}" for a in ARMS if a in g))
        lines.append("")
    lines += ["## T2 选型裁决（PREREG §4）", "",
              f"- **{decision['decision']}** — {decision.get('reason', decision.get('rule'))}", ""]
    (RESULTS / "tables.md").write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"[summarize] wrote {RESULTS / 'summary.json'} and {RESULTS / 'tables.md'}")
    for cell, rep in cells.items():
        print(f"[cell] {cell} status={rep['status']} rounds={rep['rounds_used']}/{rep['rounds_total']}")
    print(f"[decision] {decision['decision']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
