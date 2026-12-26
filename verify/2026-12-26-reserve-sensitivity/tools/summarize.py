#!/usr/bin/env python3
"""Wave 2 reserve 比例敏感性（FLAT / TIERED-0 / TIERED-20 / TIERED-50）汇总与裁决
（纯 Python 标准库，不重跑计时；范式照抄 ledger-ablation tools/summarize.py，简化版）。

输入：results/ 下 bench 产出的 rounds_{cell}.csv，以及 ../harness/prereg_params.txt
（冻结阈值：S_FASTER iff CI_high<0.970、S_SLOWER iff CI_low>1.030、bootstrap 2000 次）。

口径（PREREG §3/§4）：
- 分解裁决（无跨臂混合门，实现开销与语义成本分开报告）：
  * TIERED-0 vs FLAT  = 分层账本实现开销；
  * TIERED-20/50 vs TIERED-0 = 保底语义成本；
  * TIERED-20/50 vs FLAT = 端到端净值（上述两者叠加，只报告不单独立裁决）；
  * per-class p95 与拒收 = 保底是否真保护目标类（证据列，REPORT）。
- 配对口径：按轮配对 log-ratio，2000 次 bootstrap 95% 百分位 CI；方向映射按指标
  元组（tp=higher 镜像阈值 2−θ，makespan/constructed/p95=lower）。
- 裁决指标（设门）：makespan_ns(lower)/tp(higher)/dropped_overflow(ratio_smooth,lower)/
  constructed(lower)；held_read_ns_per_op、rss_peak_kb、per-class p95、oldest_ready_ns
  只报点估计+CI，不设门（verdict=REPORT）。rss_peak_kb 全 0 = Not captured。
- L3 停止规则：有效轮（全臂 clean 且 FLAT 臂 dropped_overflow>0）≥16，最多 24 轮，
  不足 = INCONCLUSIVE；W4/W16 分开裁决不外推。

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

ARMS = ["FLAT", "TIERED-0", "TIERED-20", "TIERED-50"]
BASE = "FLAT"
CELLS = ["L3_W16", "L3_W4", "L4_W16", "L4_W4"]
# 分解裁决配对（PREREG §4）：(num, den, 标签)。
PAIRS = [
    ("TIERED-0", "FLAT", "TIERED-0 vs FLAT"),
    ("TIERED-20", "TIERED-0", "TIERED-20 vs TIERED-0"),
    ("TIERED-20", "FLAT", "TIERED-20 vs FLAT"),
    ("TIERED-50", "TIERED-0", "TIERED-50 vs TIERED-0"),
    ("TIERED-50", "FLAT", "TIERED-50 vs FLAT"),
]

# (metric, kind, better, gated)  kind: ratio | ratio_smooth
# 方向映射按指标元组：tp=higher（镜像阈值 2−θ）；其余 gated 指标 lower。
# REPORT 组：held_read/RSS 只报告不设门（PREREG §3）；per-class p95 与
# oldest_ready 是「保底是否真保护目标类」证据列，同样不设门。
METRICS = [
    ("makespan_ns", "ratio", "lower", True),
    ("tp", "ratio", "higher", True),
    ("dropped_overflow", "ratio_smooth", "lower", True),
    ("constructed", "ratio", "lower", True),
    ("c0_p95_ns", "ratio", "lower", False),
    ("c1_p95_ns", "ratio", "lower", False),
    ("c2_p95_ns", "ratio", "lower", False),
    ("oldest_ready_ns", "ratio", "lower", False),
    ("held_read_ns_per_op", "ratio", "lower", False),
    ("rss_peak_kb", "ratio", "lower", False),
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
    优先取全 4 臂 clean 的轮；无任何 clean 轮时（冒烟在 cargo run 父进程下产生，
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
    # P1-4 修复（#344 联合复审）：只接受完整四臂 clean 轮，缺臂轮不得混入配对统计。
    by_round_full = {rnd: arms for rnd, arms in by_round_clean.items()
                     if len(arms) == len(ARMS)}
    if by_round_full:
        return by_round_full, rounds_total, False
    return by_round_all, rounds_total, True


def _num(r: dict, col: str) -> float:
    v = r[col]
    return float(v) if col in FLOAT_COLS else float(int(v))


def cell_report(cell: str) -> dict:
    rounds_map, rounds_total, unclean = load_cell(cell)
    out: dict = {"rounds_total": rounds_total, "rounds_used": len(rounds_map),
                 "unclean_fallback": unclean, "pairs": {}}
    # L3 有效轮口径：全臂 clean 且 FLAT（基线）dropped_overflow>0。
    if cell.startswith("L3"):
        valid = [rnd for rnd, arms in rounds_map.items()
                 if len(arms) == len(ARMS)
                 and float(arms[BASE]["dropped_overflow"]) > 0]
        out["l3_valid_rounds"] = len(valid)
        out["status"] = "OK" if len(valid) >= L3_MIN_VALID else "INCONCLUSIVE"
    else:
        out["l3_valid_rounds"] = None
        # P1-4 修复：rounds_map 现已只含完整四臂 clean 轮；不足预注册轮数即
        # INCONCLUSIVE（不再有 OK(PARTIAL) 中间态）。
        out["status"] = ("OK" if out["rounds_used"] >= P["rounds"]
                         else "INCONCLUSIVE" if out["rounds_used"] > 0 else "NO_DATA")
    if not out["rounds_used"]:
        out["status"] = "NO_DATA"
        return out
    # L3 配对/护栏只使用有效轮（完整 clean 且 FLAT dropped>0，PREREG §3）；
    # 其余格使用全部完整四臂 clean 轮。
    if cell.startswith("L3"):
        used = {rnd: arms for rnd, arms in rounds_map.items()
                if len(arms) == len(ARMS)
                and float(arms[BASE]["dropped_overflow"]) > 0}
    else:
        used = rounds_map
    out["rounds_used"] = len(used)
    for num_arm, den_arm, label in PAIRS:
        res: dict = {}
        for metric, kind, better, gated in METRICS:
            nums, dens = [], []
            for rnd in sorted(used):
                arms = used[rnd]
                if num_arm in arms and den_arm in arms:
                    nums.append(_num(arms[num_arm], metric))
                    dens.append(_num(arms[den_arm], metric))
            res[metric] = paired_stats(
                nums, dens, metric, kind, better, gated,
                stable_seed(f"{cell}:{label}:{metric}"))
        out["pairs"][label] = res
    # 护栏：峰值驻留/预算比、命中率中位、拒收与保底观测（每臂，按所用轮）。
    guard: dict = {}
    for arm in ARMS:
        peaks, hits = [], []
        for arms in used.values():
            if arm in arms:
                r = arms[arm]
                total = float(r["total_bytes"])
                if total > 0:
                    peaks.append(float(r["peak_held_bytes"]) / total)
                hits.append(float(r["cache_hit_rate"]))
        guard[arm] = {
            "max_peak_held_over_total": max(peaks) if peaks else float("nan"),
            "median_cache_hit_rate": statistics.median(hits) if hits else float("nan"),
            "rss_peak_kb_all_zero": all(v == 0 for v in (
                float(arms[arm]["rss_peak_kb"]) for arms in used.values()
                if arm in arms)) if any(arm in arms for arms in used.values()) else True,
        }
    out["guard"] = guard
    return out


def _fmt(res: dict) -> str:
    gm, lo, hi = res["gm_ratio"], res["ci_lo"], res["ci_hi"]
    return f"{gm:.3f} [{lo:.3f},{hi:.3f}] {res['verdict']} (n={res['n_pairs']})"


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
    summary = {
        "results_dir": str(RESULTS),
        "smoke": (RESULTS / "SMOKE").exists(),
        "thresholds": {"faster_high": FASTER_HI, "slower_low": SLOWER_LO,
                       "bootstrap_iters": B_BOOT, "l3_min_valid": L3_MIN_VALID},
        "cells": cells,
        "ruling": {
            "implementation_overhead_pairs": ["TIERED-0 vs FLAT"],
            "semantic_cost_pairs": ["TIERED-20 vs TIERED-0", "TIERED-50 vs TIERED-0"],
            "report_only": ["c0_p95_ns", "c1_p95_ns", "c2_p95_ns", "oldest_ready_ns",
                            "held_read_ns_per_op", "rss_peak_kb"],
            "no_cross_arm_mixing_gate": True,
            "separate_ruling_per_worker_count": True,
        },
    }
    (RESULTS / "summary.json").write_text(
        json.dumps(summary, indent=2, ensure_ascii=False) + "\n",
        encoding="utf-8", newline="\n")
    lines = ["# Wave 2 reserve 比例敏感性（FLAT / TIERED-0 / TIERED-20 / TIERED-50）汇总", ""]
    if summary["smoke"]:
        lines += ["**SMOKE 数据（TRACKR_SMOKE=1）——不进正式统计**", ""]
    for cell, rep in cells.items():
        lines.append(f"## {cell} — status={rep['status']} "
                     f"rounds_used={rep['rounds_used']}/{rep['rounds_total']}"
                     + (f" l3_valid={rep.get('l3_valid_rounds')}" if rep.get("l3_valid_rounds") is not None else "")
                     + (" [unclean_fallback]" if rep["unclean_fallback"] else ""))
        lines.append("")
        header = "| metric | " + " | ".join(lbl for _, _, lbl in PAIRS) + " |"
        lines.append(header)
        lines.append("|---|" + "---|" * len(PAIRS))
        for metric, _kind, _better, _gated in METRICS:
            row = [metric]
            for _num_a, _den_a, lbl in PAIRS:
                r = rep.get("pairs", {}).get(lbl, {}).get(metric)
                row.append(_fmt(r) if r else "-")
            lines.append("| " + " | ".join(row) + " |")
        if rep.get("guard"):
            g = rep["guard"]
            lines.append("")
            lines.append("guard: " + "; ".join(
                f"{a} peak/total={g[a]['max_peak_held_over_total']:.3f}, "
                f"hit_med={g[a]['median_cache_hit_rate']:.3f}, "
                f"rss={'Not captured' if g[a]['rss_peak_kb_all_zero'] else 'measured'}"
                for a in ARMS if a in g))
        lines.append("")
    lines += [
        "## 分解裁决口径（PREREG §4，无跨臂混合门）", "",
        "- TIERED-0 vs FLAT = 分层账本实现开销；",
        "- TIERED-20/50 vs TIERED-0 = 保底语义成本；TIERED-x vs FLAT = 端到端净值（只报告）；",
        "- per-class p95 与拒收 = 保底是否真保护目标类（证据列）；held_read/RSS 只报告不设门；",
        "- W4/W16 分开裁决不外推。", "",
    ]
    (RESULTS / "tables.md").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
    print(f"[summarize] wrote {RESULTS / 'summary.json'} and {RESULTS / 'tables.md'}")
    for cell, rep in cells.items():
        print(f"[cell] {cell} status={rep['status']} rounds={rep['rounds_used']}/{rep['rounds_total']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
