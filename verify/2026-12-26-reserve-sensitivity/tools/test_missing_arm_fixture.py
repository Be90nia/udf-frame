#!/usr/bin/env python3
"""P1-4 回归夹具（#344 联合复审）：验证 summarize.py 在「某轮缺一臂」与
「完整轮不足预注册样本数」时的行为——缺臂轮必须被剔除、不足即 INCONCLUSIVE。

纯标准库；临时目录 RAII；不触碰真实 results-*。用法：python test_missing_arm_fixture.py
"""
from __future__ import annotations

import csv
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
SUMMARIZE = HERE / "summarize.py"
REAL_ROUNDS = HERE.parent / "results-formal" / "rounds_L3_W16.csv"
ARMS = ["FLAT", "TIERED-0", "TIERED-20", "TIERED-50"]


def synth_rounds(dst: Path, cell: str, n_full: int, broken_round: int | None) -> None:
    """生成 n_full 个完整四臂轮；broken_round 指定轮缺 TIERED-50 臂。
    全部 clean=1；FLAT 臂 dropped_overflow=5（L3 有效性判据成立）。"""
    with REAL_ROUNDS.open(newline="", encoding="utf-8") as f:
        header = next(csv.reader(f))
    rows: list[dict[str, str]] = []
    total_rounds = n_full + (1 if broken_round is not None else 0)
    for rnd in range(1, total_rounds + 1):
        arms = ARMS if rnd != broken_round else ARMS[:-1]
        for i, arm in enumerate(arms):
            r = {c: "0" for c in header}
            r.update({
                "round": str(rnd), "arm": arm, "clean": "1",
                "makespan_ns": str(1_000_000 + i * 1000 + rnd),
                "tp": str(1000 + i),
                "dropped_overflow": "5" if arm == "FLAT" else "0",
                "total_bytes": "8000000", "peak_held_bytes": "8000000",
            })
            rows.append(r)
    with (dst / f"rounds_{cell}.csv").open("w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=header)
        w.writeheader()
        w.writerows(rows)


def run(dirpath: Path) -> dict:
    p = subprocess.run([sys.executable, str(SUMMARIZE), str(dirpath)],
                       capture_output=True, text=True)
    if p.returncode != 0:
        raise SystemExit(f"summarize rc={p.returncode}\n{p.stdout}\n{p.stderr}")
    return json.loads((dirpath / "summary.json").read_text(encoding="utf-8"))


def main() -> int:
    tmp = Path(tempfile.mkdtemp(prefix="p14_fixture_"))
    try:
        # 用例 1（回归目标）：L3 17 轮，第 17 轮缺 TIERED-50 → 剔除该轮，
        # 16 个完整有效轮 → OK，配对 n=16，rounds_total=17。
        d1 = tmp / "a"; d1.mkdir()
        synth_rounds(d1, "L3_W16", n_full=16, broken_round=17)
        s1 = run(d1)["cells"]["L3_W16"]
        assert s1["status"] == "OK", s1["status"]
        assert s1["rounds_total"] == 17 and s1["rounds_used"] == 16, (
            s1["rounds_total"], s1["rounds_used"])
        assert s1["l3_valid_rounds"] == 16, s1["l3_valid_rounds"]
        n = s1["pairs"]["TIERED-50 vs FLAT"]["makespan_ns"]["n_pairs"]
        assert n == 16, n
        print("case1 OK: broken round excluded, 16 valid pairs")

        # 用例 2：L3 仅 15 个完整轮（第 16 轮缺臂）→ INCONCLUSIVE。
        d2 = tmp / "b"; d2.mkdir()
        synth_rounds(d2, "L3_W16", n_full=15, broken_round=16)
        s2 = run(d2)["cells"]["L3_W16"]
        assert s2["status"] == "INCONCLUSIVE", s2["status"]
        assert s2["l3_valid_rounds"] == 15, s2["l3_valid_rounds"]
        print("case2 OK: L3 below min valid -> INCONCLUSIVE")

        # 用例 3（非 L3）：L4 15 个完整轮 + 1 缺臂轮 → INCONCLUSIVE
        #（P1-4 前该形态会被误判 OK(PARTIAL)）。
        d3 = tmp / "c"; d3.mkdir()
        synth_rounds(d3, "L4_W16", n_full=15, broken_round=16)
        s3 = run(d3)["cells"]["L4_W16"]
        assert s3["status"] == "INCONCLUSIVE", s3["status"]
        print("case3 OK: non-L3 below prereg rounds -> INCONCLUSIVE")

        # 用例 4：全部轮完整 → 16/16 OK（防修过头）。
        d4 = tmp / "d"; d4.mkdir()
        synth_rounds(d4, "L3_W16", n_full=16, broken_round=None)
        s4 = run(d4)["cells"]["L3_W16"]
        assert s4["status"] == "OK" and s4["rounds_used"] == 16, s4
        print("case4 OK: full data unaffected")
        print("FIXTURE PASS")
        return 0
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
