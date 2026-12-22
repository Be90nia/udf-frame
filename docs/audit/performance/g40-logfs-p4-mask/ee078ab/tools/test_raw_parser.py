# -*- coding: utf-8 -*-
"""raw_parser 负向测试（gh-335 审计 B 节第 6 条；本包 face=P4，11 场景）。

每场景断言解析链非零退出（或 RawChainError），且错误信息点名具体
comparison/round/arm/文件——禁静默跳过、禁自动补齐。夹具 = 本包 raw/ + 判定
件拷贝到 <包根>/repro-test/（finally RAII 自清），归档件零触碰。

树级场景（t01-t09）走真实 CLI（python tools/raw_parser.py --root <夹具>，
断言 rc≠0 + stderr 点名）；seam 场景（t10-t11）在记录层注入缺陷后直调
validate_records（目录名唯一性使树级无法构造重复轮次，seam 是唯一入口）。
运行：python tools/test_raw_parser.py。

t06 错误 face 注记：混入的 P3 前缀目录按排序先于全部 P4 目录参与 face 自证
（fid 翻转为 P3），故目录内部构造成合法 P3 run（group/arm 名与 P3 预注册一
致）让 face 闸成为触发点：随后首个 P4 目录被「错误 face」点名拒绝——混合
face 必然整体拒绝，具体条目进错误信息。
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

FID = "P4"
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


def run_json(pair_arm, arm, name):
    return os.path.join(new_path(pair_arm), GRP, arm, "new", name)


def read_json(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def write_json(path, obj):
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(obj, f)


def t01_missing_arm():
    fresh_fixture()
    shutil.rmtree(new_path("P4-r02_maskon_commit_4kib"))
    expect_fail("t01 缺 arm", ["P4-r02", "maskon_commit_4kib", "C2"])


def t02_missing_estimates_json():
    fresh_fixture()
    os.remove(run_json("P4-r05_maskoff_api_128b", "maskoff_api_128b", "estimates.json"))
    expect_fail("t02 缺 raw estimates", ["P4-r05", "maskoff_api_128b", "estimates.json"])


def t03_corrupt_json():
    fresh_fixture()
    with open(run_json("P4-r07_maskon_commit_128b", "maskon_commit_128b", "estimates.json"),
              "w", encoding="utf-8", newline="\n") as f:
        f.write("{")
    expect_fail("t03 损坏 JSON", ["P4-r07", "maskon_commit_128b", "损坏 JSON"])


def t04_missing_sample_json():
    fresh_fixture()
    os.remove(run_json("P4-r01_maskon_commit_128b", "maskon_commit_128b", "sample.json"))
    expect_fail("t04 缺 raw sample", ["P4-r01", "maskon_commit_128b", "sample.json"])


def t05_unknown_arm():
    fresh_fixture()
    shutil.copytree(new_path("P4-r01_maskon_commit_128b"),
                    new_path("P4-r01_maskbogus_128b"))
    expect_fail("t05 未知 arm", ["未知 arm", "maskbogus_128b"])


def t06_wrong_face():
    fresh_fixture()
    # 异 face 前缀 + 内部合法 P3 run 形（见模块头 t06 注记）。
    dst = new_path("P3-r09_flushnever_raw_128b")
    shutil.copytree(new_path("P4-r03_maskoff_api_128b"), dst)
    os.rename(os.path.join(dst, GRP), os.path.join(dst, "g40_flush_strategy"))
    os.rename(os.path.join(dst, "g40_flush_strategy", "maskoff_api_128b"),
              os.path.join(dst, "g40_flush_strategy", "flushnever_raw_128b"))
    expect_fail("t06 错误 face", ["错误 face", "P4-r01_maskoff_api_128b"])


def t07_sample_count():
    fresh_fixture()
    p = run_json("P4-r04_maskon_commit_128b", "maskon_commit_128b", "sample.json")
    d = read_json(p)
    d["times"].pop()
    write_json(p, d)
    expect_fail("t07 样本数≠20", ["P4-r04", "maskon_commit_128b", "样本数≠20"])


def t08_invalid_value():
    fresh_fixture()
    p = run_json("P4-r08_maskon_commit_4kib", "maskon_commit_4kib", "estimates.json")
    d = read_json(p)
    d["median"]["point_estimate"] = "corrupted"
    write_json(p, d)
    expect_fail("t08 无效数值", ["P4-r08", "maskon_commit_4kib", "无效数值", "point_estimate"])


def t09_unit_mismatch():
    fresh_fixture()
    # estimates median 人为 µs→ns 级错位（×1000）而 sample.json 未动 → 单位闸硬失败。
    p = run_json("P4-r10_maskoff_commit_128b", "maskoff_commit_128b", "estimates.json")
    d = read_json(p)
    d["median"]["point_estimate"] *= 1000
    write_json(p, d)
    expect_fail("t09 单位不匹配", ["P4-r10", "maskoff_commit_128b", "单位不一致"])


def t10_duplicate_round():
    fresh_fixture()
    _, records = raw_parser.scan_runs(os.path.join(FIX, "raw"), FID)
    dup = copy.deepcopy(next(r for r in records if (r["pair"], r["arm"]) ==
                             ("P4-r03", "maskoff_api_128b")))
    records.append(dup)
    expect_seam_fail("t10 重复轮次", records, ["重复轮次", "P4-r03", "maskoff_api_128b"])


def t11_direction_imbalance():
    fresh_fixture()
    _, records = raw_parser.scan_runs(os.path.join(FIX, "raw"), FID)
    bad = next(r for r in records if (r["pair"], r["arm"]) ==
               ("P4-r05", "maskon_commit_128b"))
    bad["order"] = "BA"  # 奇轮必须 AB（prereg P-15）
    expect_seam_fail("t11 AB/BA 方向破坏", records,
                     ["轮次方向不平衡", "P4-r05", "maskon_commit_128b"])


SCENARIOS = [t01_missing_arm, t02_missing_estimates_json, t03_corrupt_json,
             t04_missing_sample_json, t05_unknown_arm, t06_wrong_face, t07_sample_count,
             t08_invalid_value, t09_unit_mismatch, t10_duplicate_round,
             t11_direction_imbalance]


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
