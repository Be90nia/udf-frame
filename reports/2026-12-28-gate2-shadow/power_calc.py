#!/usr/bin/env python3
"""Rev.2 (#363) Gate 2 统计功效计算器：从逐窗 CSV 计算吞吐方差、lag-1 自相关与所需配对试次数 N_min。

用法：
  python power_calc.py <windows.csv> <col_name> [--mde-pct 3.0] [--alpha 0.05] [--power 0.8]

输入 CSV 需包含列：col_name（例如 pops_per_s 或 pops）以及可选 window_ns, backlog_start, backlog_end, claim_empty。
仅统计调用方预筛过的连续合格窗口段（或在脚本内以连续 run 分段，避免跨阶段拼接算自相关）。
"""
import argparse
import csv
import math
from typing import List


def mean(xs: List[float]) -> float:
    return sum(xs) / len(xs) if xs else float("nan")


def sample_var(xs: List[float]) -> float:
    if len(xs) < 2:
        return float("nan")
    m = mean(xs)
    return sum((x - m) ** 2 for x in xs) / (len(xs) - 1)


def lag1_autocorr(xs: List[float]) -> float:
    if len(xs) < 3:
        return float("nan")
    m = mean(xs)
    denom = sum((x - m) ** 2 for x in xs)
    if denom == 0:
        return 0.0
    num = sum((xs[i] - m) * (xs[i + 1] - m) for i in range(len(xs) - 1))
    return num / denom


def runs(values: List[float], max_gap_indices: List[int]) -> List[List[float]]:
    out, cur = [], []
    gaps = set(max_gap_indices)
    for i, v in enumerate(values):
        if i in gaps and cur:
            out.append(cur)
            cur = []
        cur.append(v)
    if cur:
        out.append(cur)
    return out


def z_quantile(p: float) -> float:
    # Beasley-Springer/Moro 近似（纯标准库无 scipy 依赖）
    # 常规 p=0.975 -> 1.95996, p=0.8 -> 0.84162 误差 < 1e-4
    a = [-3.969683028665376e01, 2.209460984245205e02, -2.759285104469687e02,
         1.383577518672690e02, -3.066479806614716e01, 2.506628277459239e00]
    b = [-5.447609879822406e01, 1.615858368580409e02, -1.556989798598866e02,
         6.680131188771972e01, -1.328068155288572e01]
    c = [-7.784894002430293e-03, -3.223964580411365e-01, -2.400758277161838e00,
         -2.549732539343734e00, 4.374664141464968e00, 2.938163982698783e00]
    d = [7.784695709041462e-03, 3.224671290700398e-01, 2.445134137142996e00,
         3.754408661907416e00]
    plow, phigh = 0.02425, 1 - 0.02425
    if p < plow:
        q = math.sqrt(-2 * math.log(p))
        return (((((c[0]*q+c[1])*q+c[2])*q+c[3])*q+c[4])*q+c[5]) / ((((d[0]*q+d[1])*q+d[2])*q+d[3])*q+1)
    if p > phigh:
        q = math.sqrt(-2 * math.log(1 - p))
        return -(((((c[0]*q+c[1])*q+c[2])*q+c[3])*q+c[4])*q+c[5]) / ((((d[0]*q+d[1])*q+d[2])*q+d[3])*q+1)
    q = p - 0.5
    r = q * q
    return (((((a[0]*r+a[1])*r+a[2])*r+a[3])*r+a[4])*r+a[5])*q / (((((b[0]*r+b[1])*r+b[2])*r+b[3])*r+b[4])*r+1)


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("csv_path")
    ap.add_argument("col")
    ap.add_argument("--mde-pct", type=float, default=3.0)
    ap.add_argument("--alpha", type=float, default=0.05)
    ap.add_argument("--power", type=float, default=0.8)
    args = ap.parse_args()

    with open(args.csv_path, encoding="utf-8", newline="") as f:
        rows = list(csv.DictReader(f))
    vals = [float(r[args.col]) for r in rows]
    if len(vals) < 20:
        raise SystemExit(f"样本行数不足: {len(vals)}")

    # 分段：标称时长超过中位时长 2 倍或显式 stale=1 的行切断连续序列
    durs = [float(r.get("window_ns") or 0) for r in rows]
    med_d = sorted(durs)[len(durs) // 2] if any(durs) else 0
    breaks = []
    for i, r in enumerate(rows):
        stale = r.get("stale")
        if (stale is not None and stale.strip() in ("1", "true", "True")) or (med_d > 0 and durs[i] > 2 * med_d):
            breaks.append(i)

    segs = [s for s in runs(vals, breaks) if len(s) >= 20]
    overall_m = mean(vals)
    delta = overall_m * (args.mde_pct / 100.0)
    za = z_quantile(1 - args.alpha / 2)
    zb = z_quantile(args.power)

    print(f"file={args.csv_path} col={args.col} rows={len(vals)} overall_mean={overall_m:.4f} mde={args.mde_pct}% (delta={delta:.4f})")
    print(f"alpha={args.alpha} two-sided (z={za:.4f}), power={args.power} (z={zb:.4f})")
    total_need_pairs = 0
    for idx, seg in enumerate(segs):
        v = sample_var(seg)
        rho1 = max(0.0, lag1_autocorr(seg))  # 负自相关保守按 0 处理，防低估所需样本
        infl = (1.0 + rho1) / (1.0 - rho1) if rho1 < 0.999 else float("inf")
        # 配对相邻档试验（独立两段）：Var(mean_A - mean_B) ≈ 2 * v * infl / n_windows
        n_windows_per_arm = math.ceil(2.0 * (za + zb) ** 2 * v * infl / (delta * delta))
        med_seg_d = sorted(durs)[len(durs)//2] if any(durs) else 0
        est_secs = (2 * n_windows_per_arm * med_seg_d / 1e9) if med_seg_d > 0 else float("nan")
        total_need_pairs = max(total_need_pairs, n_windows_per_arm)
        print(f"seg {idx}: len={len(seg)} mean={mean(seg):.4f} var={v:.2f} cv={math.sqrt(v)/mean(seg):.4f} rho1={rho1:.4f} "
              f"variance_inflation={infl:.3f} -> N_windows_per_arm={n_windows_per_arm} "
              f"(paired wallclock ~{est_secs:.2f}s at median win)")
    print(f"CONSERVATIVE_MAX N_windows_per_arm = {total_need_pairs} (相邻 A/B 两档共需窗口约 {2*total_need_pairs})")


if __name__ == "__main__":
    main()
