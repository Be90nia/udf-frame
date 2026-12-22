# -*- coding: utf-8 -*-
"""raw_parser 负向测试（gh-335 审计 B 节第 6 条；本包 face=P3，10 场景）。

每场景断言解析链非零退出（或 RawChainError），且错误信息点名具体
comparison/round/arm/文件——禁静默跳过、禁自动补齐。夹具 = 本包 raw/ + 判定
件拷贝到 <包根>/repro-test/（finally RAII 自清），归档件零触碰。

树级场景（t01-t08）走真实 CLI（python tools/raw_parser.py --root <夹具>，
断言 rc≠0 + stderr 点名）；seam 场景（t09-t10）在记录层注入缺陷后直调
validate_records（目录名唯一性使树级无法构造重复轮次，seam 是唯一入口）。
运行：python tools/test_raw_parser.py。
"""
import copy
import json
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PKG = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import raw_parser  # noqa: E402
from raw_parser import RawChainError  # noqa: E402

FID = "P3"
FIX = os.path.join(PKG, "repro-test")
RAW_PARSER = os.path.join(HERE, "raw_parser.py")
GRP = raw_parser.FACE_SPEC[FID]["group"]


def fresh_fixture():
    if os.path.exists(FIX):
        shutil.rmtree(FIX)
    os.makedirs(FIX)
    shutil.copytree(os.path.join(PKG, "raw"), os.path.join(FIX, "raw"))
    shutil.copytree(os.path.join(PKG, "logs"), os.path.join(FIX, "logs"))
    for name in ("pairs.csv", "analysis.json"):
        shutil.copy2(os.path.join(PKG, name), os.path.join(FIX, name))
    return FIX


def expect_fail(label, tokens):
    """CLI 全链负向：非零退出 + stderr 点名 tokens。"""
    p = subprocess.run([sys.executable, RAW_PARSER, "--root", FIX],
                       capture_output=True, text=True, errors="replace")
    assert p.returncode != 0, f"{label}: 期望非零退出，实际 rc={p.returncode}\n{p.stdout}"
    assert "RAW-CHAIN FAIL" in p.stderr, f"{label}: stderr 缺 RAW-CHAIN FAIL 标记:\n{p.stderr}"
    for t in tokens:
        assert t in p.stderr, f"{label}: stderr 缺点名 {t!r}:\n{p.stderr}"
    print(f"  PASS {label}: rc={p.returncode} 点名{tokens}")


def expect_seam_fail(label, records, tokens):
    """validator seam 负向：记录级注入缺陷后 validate 硬失败并点名。"""
    try:
        raw_parser.validate_records(FID, records)
    except RawChainError as e:
        for t in tokens:
            assert t in str(e), f"{label}: 错误信息缺点名 {t!r}:\n{e}"
        print(f"  PASS {label}: 点名{tokens}")
        return
    raise AssertionError(f"{label}: 期望 RawChainError，实际验证通过")


def new_path(pair_arm):
    return os.path.join(FIX, "raw", pair_arm)


def sample_json(pair_arm, arm):
    return os.path.join(new_path(pair_arm), GRP, arm, "new", "sample.json")


def read_json(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def write_json(path, obj):
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(obj, f)


def t01_missing_arm():
    fresh_fixture()
    shutil.rmtree(new_path("P3-r07_flushauto_batch_128b"))
    expect_fail("t01 缺 arm", ["P3-r07", "flushauto_batch_128b", "C1"])


def t02_missing_sample_json():
    fresh_fixture()
    os.remove(sample_json("P3-r05_flushnever_raw_128b", "flushnever_raw_128b"))
    expect_fail("t02 缺 raw sample", ["P3-r05", "flushnever_raw_128b", "sample.json"])


def t03_corrupt_json():
    fresh_fixture()
    with open(sample_json("P3-r02_flushauto_batch_128b", "flushauto_batch_128b"),
              "w", encoding="utf-8", newline="\n") as f:
        f.write("{")
    expect_fail("t03 损坏 JSON", ["P3-r02", "flushauto_batch_128b", "损坏 JSON"])


def t04_unknown_arm():
    fresh_fixture()
    shutil.copytree(new_path("P3-r01_flushalways_line_128b"),
                    new_path("P3-r01_flushbogus_128b"))
    expect_fail("t04 未知 arm", ["未知 arm", "flushbogus_128b"])


def t05_wrong_face():
    fresh_fixture()
    # 混入另一 face 前缀目录（内容取本包 run，face 闸先于内容闸触发并点名目录）。
    shutil.copytree(new_path("P3-r03_flushnever_raw_128b"),
                    new_path("P4-r03_maskoff_commit_128b"))
    expect_fail("t05 错误 face", ["错误 face", "P4-r03_maskoff_commit_128b"])


def t06_sample_count():
    fresh_fixture()
    p = sample_json("P3-r09_flushauto_batch_128b", "flushauto_batch_128b")
    d = read_json(p)
    d["times"].pop()
    write_json(p, d)
    expect_fail("t06 样本数≠20", ["P3-r09", "flushauto_batch_128b", "样本数≠20"])


def t07_invalid_value():
    fresh_fixture()
    p = sample_json("P3-r03_flushalways_line_128b", "flushalways_line_128b")
    d = read_json(p)
    d["times"][3] = "corrupted"
    write_json(p, d)
    expect_fail("t07 无效数值", ["P3-r03", "flushalways_line_128b", "无效数值", "times[3]"])


def t08_unit_mismatch():
    fresh_fixture()
    # times 预除固定 N（per-op 化，64×错位）而 estimates.json 未动 → 单位闸硬失败。
    p = sample_json("P3-r06_flushalways_line_128b", "flushalways_line_128b")
    d = read_json(p)
    d["times"] = [t / 64 for t in d["times"]]
    write_json(p, d)
    expect_fail("t08 单位不匹配", ["P3-r06", "flushalways_line_128b", "单位不一致"])


def t09_duplicate_round():
    fresh_fixture()
    _, records = raw_parser.scan_runs(os.path.join(FIX, "raw"), FID)
    dup = copy.deepcopy(next(r for r in records if (r["pair"], r["arm"]) ==
                             ("P3-r03", "flushauto_batch_128b")))
    records.append(dup)
    expect_seam_fail("t09 重复轮次", records, ["重复轮次", "P3-r03", "flushauto_batch_128b"])


def t10_direction_imbalance():
    fresh_fixture()
    _, records = raw_parser.scan_runs(os.path.join(FIX, "raw"), FID)
    bad = next(r for r in records if (r["pair"], r["arm"]) ==
               ("P3-r04", "flushalways_line_128b"))
    bad["order"] = "AB"  # 偶轮必须 BA（prereg P-15）
    expect_seam_fail("t10 AB/BA 方向破坏", records,
                     ["轮次方向不平衡", "P3-r04", "flushalways_line_128b"])


SCENARIOS = [t01_missing_arm, t02_missing_sample_json, t03_corrupt_json, t04_unknown_arm,
             t05_wrong_face, t06_sample_count, t07_invalid_value, t08_unit_mismatch,
             t09_duplicate_round, t10_direction_imbalance]


def main():
    print(f"raw_parser 负向测试（face={FID}，{len(SCENARIOS)} 场景；夹具 repro-test/ RAII）")
    failed = []
    try:
        for fn in SCENARIOS:
            try:
                fn()
            except AssertionError as e:
                failed.append((fn.__name__, str(e)))
    finally:
        if os.path.exists(FIX):
            shutil.rmtree(FIX)
    if failed:
        for name, msg in failed:
            print(f"  FAIL {name}: {msg}", file=sys.stderr)
        print(f"FAILED {len(failed)}/{len(SCENARIOS)}", file=sys.stderr)
        return 1
    print(f"ALL {len(SCENARIOS)} SCENARIOS PASSED")
    return 0


if __name__ == "__main__":
    sys.exit(main())
