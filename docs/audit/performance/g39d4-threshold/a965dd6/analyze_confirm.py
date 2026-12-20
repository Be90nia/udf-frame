"""#334 确认阶段分析器（prereg §10.1：配对 + bootstrap CI + 判定）。

独立于 judge.py（G1/G2/G4 门禁判定器，读 gates/rounds，与 confirm 无关）与
sample_confirm.py（仅采样）。从 confirm/rounds/（attempt3 判读集）重建确认
产物：pairs.csv、judgment.json、report.md。输出默认 <repo>/verify/
2026-12-20-final/confirm-repro/（可用 argv[1] 覆盖），不覆盖归档原件。

统计口径（2026-12-20 自归档件逐数值反推，原分析脚本未归档）：
- 配对比值 = 逐轮 set/linear（全精度）；median_ratio = 逐轮比值中位数
  （≠ 两臂中位数之比）；linear_med_ns/set_med_ns = 臂内跨轮中位数。
- ci95 上界 = judge.py boot_ci_upper 同款：random.Random(SEED)，BOOT_N 次
  逐元素重采样（rng.choice，重采样单位=逐轮配对比值），排序后取
  meds[int(0.975*(BOOT_N-1))]（经验分布序统计量，无插值）。
- ci95 下界 = 中位数的分布无关精确次序统计端点（Clopper–Pearson 型秩）：
  r = max{k≥1: P(Binom(n,0.5) ≤ k-1) ≤ 0.025}，取 sorted(ratios)[r-1]
  （n=14 → 第 3 序统计量；n=6 → 最小值）。
- 两端点约定经 attempt3（n=14）与 attempt1（n=6）共 8 枢轴逐位复现验证。
- 漂移哨兵同 judge.py（单轮单臂偏离臂间中位 >DRIFT ⇒ 整轮无效）。
- pairs.csv 的 phase 标签 confirm3 = 历史运行序号（attempt3），保留以逐字节
  复现归档件。
- 历史区间（judgment.json ci95）为混合口径：bootstrap percentile 上界 +
  事后反推的分布无关中位数精确次序端点（下界），非 prereg §10.1 所写的
  完整双侧 bootstrap 95% CI；历史下界属事后重建，非 prereg 细节。本脚本
  是归档后补建的分析重建，不是原始预注册分析脚本的恢复。
- 新增（2026-12-20 第四轮，回应 #334）：完整双侧 bootstrap percentile CI
  与精确中位数秩区间——均为从已记录逐轮比值事后计算的 prereg §10.1
  忠实方法（敏感性复核），非采样前冻结执行的记录；judge.py 历史上只抽
  上界单侧流，双侧两端出自同一流是新约定，如实披露。输出追加
  bootstrap-sensitivity.md；pairs.csv 与 judgment.json 逐字节不变。
"""
import json
import math
import random
import statistics
import sys
from pathlib import Path

RUN = Path(__file__).resolve().parent
ROUNDS = RUN / "confirm" / "rounds"
REPO = RUN.parents[4]
OUT = REPO / "verify" / "2026-12-20-final" / "confirm-repro"

PIVOTAL = ["n16_d4096", "n256_d256", "n50k_d4", "n1k_d32"]
PHASE = "confirm3"
MIN_VALID = 12
DRIFT = 0.30
BOOT_N = 10000
SEED = 20261219
ALPHA_HALF = 0.025


def median_ci_rank(n: int, alpha: float = ALPHA_HALF) -> int:
    # 中位数 CI 的精确次序统计秩：binomial(n, 0.5) 尾概率 ≤ alpha 的最大秩。
    r = 1
    for k in range(1, n + 1):
        if sum(math.comb(n, j) for j in range(k)) / 2**n <= alpha:
            r = k
        else:
            break
    return r


def boot_ci_upper(ratios: list[float]) -> float:
    rng = random.Random(SEED)
    meds = sorted(statistics.median([rng.choice(ratios) for _ in ratios])
                  for _ in range(BOOT_N))
    return meds[int(0.975 * (BOOT_N - 1))]


def boot_ci_two_sided(ratios: list[float]) -> tuple[float, float]:
    """完整双侧 bootstrap percentile CI（事后敏感性复核，非 prereg 冻结记录）。

    单一重采样流：每 pivot fresh random.Random(SEED)，BOOT_N 次逐轮配对
    ratio 重采样（与 boot_ci_upper 同单位同 seed 同次数），两端出自同一
    流，nearest-rank 序统计量无插值。judge.py 历史上只抽上界单侧流；双
    侧两端出自同一流为本脚本新约定，如实披露。
    """
    rng = random.Random(SEED)
    meds = sorted(statistics.median([rng.choice(ratios) for _ in ratios])
                  for _ in range(BOOT_N))
    return meds[int(0.025 * (BOOT_N - 1))], meds[int(0.975 * (BOOT_N - 1))]


def median_ci_exact(ratios: list[float]) -> tuple[float, float]:
    """分布无关精确中位数区间（Clopper–Pearson 型秩端点 [X_(r), X_(n-r+1)]，
    复用 median_ci_rank）。"""
    r = median_ci_rank(len(ratios))
    s = sorted(ratios)
    return s[r - 1], s[len(s) - r]


def crosses(lo: float, hi: float) -> str:
    return "跨" if lo <= 1.0 <= hi else "不跨"


DISCLOSURE = (
    "**诚实标注**：历史归档区间为混合口径——bootstrap percentile 上界 + "
    "事后反推的分布无关中位数精确次序端点（下界）；下界属事后重建，非 "
    "prereg 细节。本脚本是归档后补建的分析重建，**不是**原始预注册分析"
    "脚本的恢复，历史区间亦**不得**称为「预注册 bootstrap 95% CI」。完整"
    "双侧 bootstrap CI 与精确中位数秩区间均为从已记录逐轮比值**事后计算**"
    "的 prereg §10.1 忠实方法（敏感性复核），非采样前冻结执行的记录；"
    "judge.py 历史上只抽上界单侧流，双侧两端出自同一流是新约定，如实披露。"
    )


def sensitivity_lines(rat_by: dict, hist: dict) -> list[str]:
    # 四枢轴 × 三区间并列表 + 逐枢轴跨 1.0 判定；历史列原样引用归档 judgment.json。
    lines = ["", "## 三区间并列（敏感性复核，2026-12-20 第四轮）", "",
             "> " + DISCLOSURE, "",
             "| 枢轴 | 历史归档区间 [lo, hi] | 跨1.0 | 双侧 bootstrap [lo, hi]"
             " | 跨1.0 | 精确中位数秩 [lo, hi] | 跨1.0 |",
             "|---|---|---|---|---|---|---|"]
    all_clear = True
    for c in PIVOTAL:
        hlo, hhi = hist["pivots"][c]["ci95"]
        blo, bhi = boot_ci_two_sided(rat_by[c])
        elo, ehi = median_ci_exact(rat_by[c])
        marks = [crosses(hlo, hhi), crosses(blo, bhi), crosses(elo, ehi)]
        all_clear = all_clear and all(m == "不跨" for m in marks)
        lines.append(f"| {c} | [{hlo!r}, {hhi!r}] | {marks[0]} "
                     f"| [{blo!r}, {bhi!r}] | {marks[1]} "
                     f"| [{elo!r}, {ehi!r}] | {marks[2]} |")
    lines += ["", ("四枢轴 × 三方法均不跨 1.0 ⇒ 统计敏感性复核后维持 "
                   "NO_STABLE_THRESHOLD/线性裁决不变（prereg §6.3/§10.1）"
                   if all_clear else
                   "存在跨 1.0 判定 ⇒ 工程裁决需审计方重裁（见上表逐格标注）")]
    return lines


def load_valid_rounds() -> tuple[dict, list]:
    rounds = {}
    for f in sorted(ROUNDS.glob("round*.json")):
        rec = json.loads(f.read_text(encoding="utf-8"))
        if rec.get("ok"):
            rounds[rec["round"]] = rec["results"]
    if not rounds:
        return {}, []
    med = {}
    for bid in next(iter(rounds.values())):
        vals = [rounds[r][bid]["median_ns"] for r in rounds
                if bid in rounds[r] and rounds[r][bid].get("median_ns")]
        if vals:
            med[bid] = statistics.median(vals)
    valid, invalid = {}, []
    for r, results in sorted(rounds.items()):
        bad = [bid for bid, v in results.items()
               if v.get("median_ns") and bid in med
               and abs(v["median_ns"] / med[bid] - 1.0) > DRIFT]
        if bad:
            invalid.append(r)
        else:
            valid[r] = results
    return valid, invalid


def main() -> int:
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else OUT
    valid, invalid = load_valid_rounds()
    print(f"valid rounds: {sorted(valid)} ({len(valid)}/{MIN_VALID} needed)",
          flush=True)
    if len(valid) < MIN_VALID:
        print("valid rounds < 12 — 按 prereg §10.1 不判读", flush=True)
        return 1

    rows = []
    for r in sorted(valid):
        for c in PIVOTAL:
            lin = valid[r][f"{c}_dense_linear"]["median_ns"]
            st = valid[r][f"{c}_dense_set"]["median_ns"]
            rows.append(f"{PHASE},{r},{c},{lin},{st},{st / lin:.6f}")

    pivots = {}
    rat_by = {}
    for c in PIVOTAL:
        lin = [valid[r][f"{c}_dense_linear"]["median_ns"] for r in sorted(valid)]
        st = [valid[r][f"{c}_dense_set"]["median_ns"] for r in sorted(valid)]
        rat = [s / l for l, s in zip(lin, st)]
        rat_by[c] = rat
        lo = sorted(rat)[median_ci_rank(len(rat)) - 1]
        up = boot_ci_upper(rat)
        pivots[c] = {"median_ratio": statistics.median(rat), "ci95": [lo, up],
                     "linear_med_ns": statistics.median(lin),
                     "set_med_ns": statistics.median(st), "n_pairs": len(rat)}

    out.mkdir(parents=True, exist_ok=True)
    (out / "pairs.csv").write_text(
        "phase,round,combo,arm_linear_ns,arm_set_ns,ratio_set_vs_linear\n"
        + "\n".join(rows) + "\n",
        encoding="utf-8", newline="\n")
    judgment = {"valid_rounds": sorted(valid), "invalid_rounds": invalid,
                "pivots": pivots}
    (out / "judgment.json").write_text(
        json.dumps(judgment, ensure_ascii=False, indent=1),
        encoding="utf-8", newline="\n")

    crossed = [c for c in PIVOTAL
               if pivots[c]["ci95"][0] <= 1.0 <= pivots[c]["ci95"][1]]
    if crossed:
        verdict = ("任一枢轴 CI 跨 1.0 ⇒ 按 prereg §10.1 以确认后比值机械替换"
                   "该点重跑 freeze.py 形状规则再裁决: " + ", ".join(crossed))
    else:
        verdict = "无枢轴 CI 跨 1.0 ⇒ NO_STABLE_THRESHOLD 维持（§6.3/§10.1）"

    lines = [f"valid rounds: {sorted(valid)} ({len(valid)}/14)",
             "",
             "| 枢轴 | median_ratio | ci95 | n_pairs | 判定 |",
             "|---|---|---|---|---|"]
    for c in PIVOTAL:
        p = pivots[c]
        side = "LOSE（set 慢）" if p["median_ratio"] > 1.0 else "WIN（set 快）"
        lines.append(
            f"| {c} | {p['median_ratio']:.4f} "
            f"| [{p['ci95'][0]:.4f}, {p['ci95'][1]:.4f}] "
            f"| {p['n_pairs']} | {side} |")
    lines += ["", f"verdict: {verdict}", "",
              f"bootstrap: random.Random({SEED}), {BOOT_N} 次逐元素重采样"
              f"（重采样单位=逐轮配对比值），上界=meds[int(0.975*(N-1))]；"
              f"下界=中位数精确次序统计秩（alpha/2={ALPHA_HALF}）"]
    hist = json.loads((RUN / "confirm" / "judgment.json").read_text(
        encoding="utf-8"))
    sens = sensitivity_lines(rat_by, hist)
    lines += sens
    (out / "report.md").write_text("\n".join(lines) + "\n",
                                   encoding="utf-8", newline="\n")
    (out / "bootstrap-sensitivity.md").write_text(
        "# G39D4 阈值确认 — 三区间敏感性复核\n\n"
        "由 analyze_confirm.py 生成（2026-12-20 第四轮补充，回应 #334）。\n"
        + "\n".join(sens) + "\n",
        encoding="utf-8", newline="\n")
    print("\n".join(lines), flush=True)
    print(f"outputs: {out}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
