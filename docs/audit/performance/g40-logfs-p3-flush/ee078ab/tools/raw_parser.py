# -*- coding: utf-8 -*-
"""#266 P3/P4 raw-to-result 完整重建链（证据包 tools/raw_parser.py；2026-12-22
gh-335 审计 B 节追加，两包同一套）。

analyze_m2.py 只读汇总后的 logs/rotation.csv，只能证明 rotation→pairs→analysis；
本脚本从 raw/ 的 Criterion 原生件独立重建全链：raw → rotation.csv（派生输出）
→ pairs.csv → analysis.json，并与归档件比对。

口径（严格按 prereg v1.1，禁回退 rotation.csv 当数据源）：
- P3（flush 面）主指标 = per-op ns = sample.json times[i] ÷ 固定 N
  （prereg P-10：N_always=64 / N_batch=192 / N_never=384，TU 固定批量、
  criterion iters 被忽略）；每 invocation 取 20 样本 per-op 的 median，
  round(·, 3)（Python 银行家舍入）——与采集器 run_collect_m2.py
  median_per_op 逐位同口径（归档 36 行已实证零偏差）。
- P4（mask 面）主指标 = estimates.json median.point_estimate（ns；prereg
  P-11「标准 b.iter」；criterion 0.5.1 Linear 采样下该值 = 纯 median of
  times[i]/iters[i]，无单位换算、无缩放），round(·, 3)（归档 72 行已实证
  零偏差）。
- base/ 与 new/ 为 criterion 同 run 双写（值相同）；采集器 parse_run glob 后
  字典覆盖实际取 new/，本解析器同样只读 new/。

完整性闸（逐条硬失败、非零退出、错误信息点名 comparison/round/arm；不静默
跳过、不自动补齐）：
1. raw/ 只允许 <face>-r01..r12_<预注册 arm> 目录；未知 arm、未知条目、
   轮次越界、混入另一 face 前缀均拒绝并点名目录。
2. 每 arm × 12 轮必须恰好一次；缺 arm/缺轮点名 pair+arm 及其参与的比较。
3. 轮次方向（order）逐条与奇偶（prereg P-15）核对，每比较 AB=BA=6
   （奇偶派生+完备性下恒真，防御性保留以满足强制配对闸）。
4. 数值闸：times/iters/estimates 必须存在、可解析、20 样本、正有限数。
5. 单位一致性闸：estimates.json median.point_estimate 与 median(times[i]/
   iters[i]) 相对偏差 ≤ 1e-9（criterion 0.5.1 两者精确相等，归档 108 run
   实证偏差 0.0）——样本与估计量被钉在同一 run 同一单位，任何 64×/192×/
   384×/1000× 级单位错位或跨 run 拼接在此硬失败。

派生完整性边界（如实声明）：rotation.csv 的 ts/wall_s 两列是采集墙钟元数据
（采集时刻 / 进程耗时），raw 数据不可推导——重建件两列置空，比对按其余 7 列
逐行（含行序）进行；pairs.csv 与 analysis.json 不含这两列，与归档件逐字节
比对。禁把 rotation 派生列一致表述为 rotation 逐字节一致。

用法：python tools/raw_parser.py [--root <包根>]（缺省 = 本文件目录的上级）。
成功：打印逐步判定与 SHA256，exit 0；任何失败：stderr 以 RAW-CHAIN FAIL
点名具体 comparison/round/arm，exit 2。
"""
import argparse
import csv
import hashlib
import json
import math
import os
import re
import statistics
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import analyze_m2  # noqa: E402  同包 tools/ 内共用判定链（rotation→pairs→analysis 腿）

ROUNDS = 12
SAMPLES = 20
UNIT_GATE_REL = 1e-9
RUN_RE = re.compile(r"^P([34])-r(\d{2})_(.+)$")

FACE_SPEC = {
    "P3": dict(group="g40_flush_strategy",
               arms=["flushalways_line_128b", "flushauto_batch_128b", "flushnever_raw_128b"],
               # prereg P-10 固定批量（TU 常量；criterion iters 被忽略，分母只能来自 prereg）。
               fixed_n={"flushalways_line_128b": 64, "flushauto_batch_128b": 192,
                        "flushnever_raw_128b": 384}),
    "P4": dict(group="g40_mask_commit",
               arms=["maskon_commit_128b", "maskoff_commit_128b", "maskon_commit_4kib",
                     "maskoff_commit_4kib", "maskon_api_128b", "maskoff_api_128b"]),
}
# (face, arm) -> 参与的比较 ID（错误信息点名用；与 analyze_m2.COMPARISONS 单一来源）。
ARM_COMPARISONS = {}
for _fid, _comps in analyze_m2.COMPARISONS.items():
    for _cid, _a, _b, _q in _comps:
        ARM_COMPARISONS.setdefault((_fid, _a), []).append(_cid)
        ARM_COMPARISONS.setdefault((_fid, _b), []).append(_cid)


class RawChainError(Exception):
    """完整性/一致性失败——非零退出，禁止任何静默回退。"""


def fail(msg):
    raise RawChainError(msg)


def comps_of(fid, arm):
    return ",".join(ARM_COMPARISONS.get((fid, arm), ["?"]))


def sha256_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def load_json(path, pair, arm):
    if not os.path.isfile(path):
        fail(f"缺 raw 件: pair={pair} arm={arm}（参与 {comps_of(pair.split('-')[0], arm)}） "
             f"file={path}")
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except (json.JSONDecodeError, UnicodeDecodeError, OSError) as e:
        fail(f"损坏 JSON: pair={pair} arm={arm} file={path}: {e}")


def _finite_pos(v):
    return (isinstance(v, (int, float)) and not isinstance(v, bool)
            and math.isfinite(v) and v > 0)


def read_run(raw_root, name, fid):
    """读一个 run 目录 → 记录 dict；结构/数值/单位闸任一失败即点名硬失败。"""
    spec = FACE_SPEC[fid]
    m = RUN_RE.match(name)
    rnd = int(m.group(2))
    arm = m.group(3)
    pair = f"{fid}-r{rnd:02d}"
    base = os.path.join(raw_root, name)
    subs = sorted(os.listdir(base))
    if subs != [spec["group"]]:
        fail(f"raw/{name}: group 层期望恰好 [{spec['group']}]，实际 {subs}")
    arm_dir = os.path.join(base, spec["group"], arm)
    if not os.path.isdir(arm_dir):
        actual = sorted(os.listdir(os.path.join(base, spec["group"])))
        fail(f"raw/{name}: 内层 arm 目录期望 {arm}，实际 {actual}")
    new_dir = os.path.join(arm_dir, "new")
    if not os.path.isdir(new_dir):
        fail(f"raw/{name}: 缺 new/（criterion 双写目录，采集器口径取 new/）")
    sample = load_json(os.path.join(new_dir, "sample.json"), pair, arm)
    est = load_json(os.path.join(new_dir, "estimates.json"), pair, arm)
    times, iters = sample.get("times"), sample.get("iters")
    lens = [len(x) if isinstance(x, list) else None for x in (times, iters)]
    if lens != [SAMPLES, SAMPLES]:
        fail(f"样本数≠{SAMPLES}: pair={pair} arm={arm}（参与 {comps_of(fid, arm)}） "
             f"times={lens[0]} iters={lens[1]}")
    for label, arr in (("times", times), ("iters", iters)):
        for i, v in enumerate(arr):
            if not _finite_pos(v):
                fail(f"无效数值: pair={pair} arm={arm}（参与 {comps_of(fid, arm)}） "
                     f"sample.json {label}[{i}]={v!r}")
    med = est.get("median", {}).get("point_estimate") if isinstance(est.get("median"), dict) else None
    if not _finite_pos(med):
        fail(f"无效数值: pair={pair} arm={arm}（参与 {comps_of(fid, arm)}） "
             f"estimates.json median.point_estimate={med!r}")
    per_iter = statistics.median(t / i for t, i in zip(times, iters))
    dev = abs(med / per_iter - 1.0)
    if dev > UNIT_GATE_REL:
        fail(f"单位不一致: pair={pair} arm={arm}（参与 {comps_of(fid, arm)}） "
             f"estimates.median={med} vs median(times/iters)={per_iter} "
             f"相对偏差 {dev:.3g} > {UNIT_GATE_REL:g}")
    if fid == "P3":
        n = spec["fixed_n"][arm]
        median_ns = round(statistics.median(t / n for t in times), 3)
    else:
        median_ns = round(med, 3)
    return dict(pair=pair, arm=arm, round=rnd,
                order="AB" if rnd % 2 == 1 else "BA",
                median_ns=median_ns, source=name)


def scan_runs(raw_root, fid=None):
    """扫描 raw/ 全部条目 → (face, 记录列表)；条目级结构闸逐条硬失败。"""
    if not os.path.isdir(raw_root):
        fail(f"缺 raw/ 目录: {raw_root}")
    entries = sorted(os.listdir(raw_root))
    prefixes = sorted({"P" + m.group(1) for m in map(RUN_RE.match, entries) if m})
    if not prefixes:
        fail(f"raw/ 无可识别 run 条目（期望 <P3|P4>-rNN_<arm> 目录）: {raw_root}")
    if fid is None:
        fid = prefixes[0]
    records = []
    for name in entries:
        m = RUN_RE.match(name)
        if not m or not os.path.isdir(os.path.join(raw_root, name)):
            fail(f"未知 raw 条目（期望 <face>-rNN_<arm> 目录）: raw/{name}")
        pre, rnd, arm = "P" + m.group(1), int(m.group(2)), m.group(3)
        if pre != fid:
            fail(f"错误 face: raw/{name} 属 face {pre}，本链 face={fid}")
        if arm not in FACE_SPEC[fid]["arms"]:
            fail(f"未知 arm（face {fid} 预注册集合外）: raw/{name} arm={arm}")
        if not 1 <= rnd <= ROUNDS:
            fail(f"轮次越界（预注册 r01..r{ROUNDS:02d}）: raw/{name}")
        records.append(read_run(raw_root, name, fid))
    return fid, records


def validate_records(fid, records):
    """完整性验证（审计第 3 条）→ 派生 rotation 行（含行序）。

    重复轮次、方向不平衡、缺失 arm/轮在此硬失败；不静默跳过、不自动补齐。
    """
    spec = FACE_SPEC[fid]
    recs = {}
    for r in records:
        key = (r["pair"], r["arm"])
        if key in recs:
            fail(f"重复轮次: pair={r['pair']} arm={r['arm']}（参与 {comps_of(fid, r['arm'])}） "
                 f"条目 {r['source']} 与 {recs[key]['source']}")
        recs[key] = r
        expect = "AB" if r["round"] % 2 == 1 else "BA"
        if r["order"] != expect:
            fail(f"轮次方向不平衡: pair={r['pair']} arm={r['arm']}（参与 {comps_of(fid, r['arm'])}） "
                 f"order={r['order']}，prereg P-15 奇偶规定 {expect}")
    missing = []
    for arm in spec["arms"]:
        for rnd in range(1, ROUNDS + 1):
            pair = f"{fid}-r{rnd:02d}"
            if (pair, arm) not in recs:
                missing.append(f"{pair} arm={arm}（参与 {comps_of(fid, arm)}）")
    if missing:
        fail(f"缺失 arm/轮次（{len(missing)} 项，不自动补齐）: " + "; ".join(missing))
    # 每比较 AB/BA 各 6 轮（奇偶逐条闸+完备性闸下恒 6/6；防御性保留强制配对闸）。
    for cid, a, b, _q in analyze_m2.COMPARISONS[fid]:
        ab = sum(1 for i in range(1, ROUNDS + 1) if recs[(f"{fid}-r{i:02d}", a)]["order"] == "AB")
        ba = ROUNDS - ab
        if (ab, ba) != (ROUNDS // 2, ROUNDS // 2):
            fail(f"AB/BA 不平衡: {cid} {a}<->{b} AB={ab} BA={ba}（prereg P-15 规定 6/6）")
    rows = []
    for rnd in range(1, ROUNDS + 1):
        arms = spec["arms"] if rnd % 2 == 1 else list(reversed(spec["arms"]))
        for arm in arms:
            r = recs[(f"{fid}-r{rnd:02d}", arm)]
            rows.append(dict(ts="", face=fid, pair=r["pair"], arm=arm, round=r["round"],
                             order=r["order"], median_ns=str(r["median_ns"]),
                             wall_s="", valid="OK"))
    return rows


def write_rotation(pkg_root, rows):
    logs_dir = os.path.join(pkg_root, "repro-raw", "logs")
    os.makedirs(logs_dir, exist_ok=True)
    dest = os.path.join(logs_dir, "rotation.csv")
    with open(dest, "w", encoding="utf-8", newline="") as f:
        w = csv.DictWriter(f, fieldnames=["ts", "face", "pair", "arm", "round", "order",
                                          "median_ns", "wall_s", "valid"], lineterminator="\n")
        w.writeheader()
        w.writerows(rows)
    return dest


def compare_rotation(pkg_root, repro_root):
    """rotation 派生列（含行序）比对；ts/wall_s 非派生列不参与（见模块头）。"""
    def load(path):
        with open(path, encoding="utf-8", newline="") as f:
            return list(csv.DictReader(f))
    arch = load(os.path.join(pkg_root, "logs", "rotation.csv"))
    rebn = load(os.path.join(repro_root, "logs", "rotation.csv"))
    if len(arch) != len(rebn):
        fail(f"rotation 行数不一致: 归档 {len(arch)} vs 重建 {len(rebn)}")
    cols = ("face", "pair", "arm", "round", "order", "median_ns", "valid")
    diffs = []
    for idx, (a, b) in enumerate(zip(arch, rebn)):
        if a["pair"] != b["pair"] or a["arm"] != b["arm"]:
            diffs.append(f"行序不一致@行{idx + 2}: 归档 {a['pair']}/{a['arm']} vs 重建 {b['pair']}/{b['arm']}")
            continue
        for col in cols:
            if a[col] != b[col]:
                diffs.append(f"{a['pair']}/{a['arm']} 列 {col}: 归档={a[col]!r} 重建={b[col]!r}")
    if diffs:
        fail(f"rotation.csv 派生列比对不一致（{len(diffs)} 处，前 5 处）: " + " | ".join(diffs[:5]))


def compare_bytes(archived, built):
    a = open(archived, "rb").read()
    b = open(built, "rb").read()
    if a != b:
        off = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
        fail(f"逐字节不一致: {archived} vs {built}（首个差异偏移 {off}，归档 {len(a)}B vs 重建 {len(b)}B）")


def run_chain(pkg_root):
    raw_root = os.path.join(pkg_root, "raw")
    if not os.path.isfile(os.path.join(pkg_root, "logs", "rotation.csv")):
        fail(f"包布局不完整（需 raw/ 与 logs/rotation.csv）: {pkg_root}")
    fid, records = scan_runs(raw_root)
    rows = validate_records(fid, records)
    repro = os.path.join(pkg_root, "repro-raw")
    rot_built = write_rotation(pkg_root, rows)
    analyze_m2.analyze_face(fid, repro, repro)  # rotation → pairs.csv + analysis.json（同判定链）
    label = os.path.basename(os.path.normpath(pkg_root))
    print(f"=== raw-to-result 重建（{label}，face={fid}，{len(records)} run）===")
    compare_rotation(pkg_root, repro)
    print("  rotation.csv: 派生列一致（face,pair,arm,round,order,median_ns,valid，含行序；"
          "ts/wall_s 非派生列不比对，见模块头边界声明）")
    for name in ("pairs.csv", "analysis.json"):
        archived = os.path.join(pkg_root, name)
        built = os.path.join(repro, name)
        compare_bytes(archived, built)
        print(f"  {name}: BIT-FOR-BIT IDENTICAL  sha256={sha256_file(built)}")
    print(f"  rotation.csv(重建) sha256={sha256_file(rot_built)}（派生列与归档一致；"
          f"ts/wall_s 置空故与归档非逐字节同物）")
    print(f"  重建件目录: {os.path.relpath(repro, pkg_root)}/")
    return fid, len(records)


def main():
    ap = argparse.ArgumentParser(description="raw-to-result 完整重建链（gh-335 审计 B 节）")
    ap.add_argument("--root", default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))),
                    help="包根（含 raw/ logs/ pairs.csv analysis.json）；缺省=本文件上级目录")
    args = ap.parse_args()
    try:
        run_chain(os.path.abspath(args.root))
    except RawChainError as e:
        print(f"RAW-CHAIN FAIL: {e}", file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
