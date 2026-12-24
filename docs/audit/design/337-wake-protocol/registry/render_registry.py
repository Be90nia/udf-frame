#!/usr/bin/env python3
"""Deterministic renderer and drift checker for #337 wake-protocol Master Registry.

Single source of truth: canonical_registry.json in this directory.
Pure Python stdlib; no third-party packages; production code untouched.

Usage (run from anywhere):
  python docs/audit/design/337-wake-protocol/registry/render_registry.py
      Offline deterministic drift check (exit 0 on pass, non-zero on mismatch).
  python docs/audit/design/337-wake-protocol/registry/render_registry.py --check --live-pr
      Also fetches PR #338 body via `gh` and verifies its marked registry block.
  python docs/audit/design/337-wake-protocol/registry/render_registry.py --write
      Regenerates the marked blocks in z-s12, z-337 and pr338-registry-block.md,
      then runs the offline check.
"""

import argparse
import hashlib
import json
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DOC_DIR = HERE.parent

MR_BEGIN = "<!-- MASTER-REGISTRY:BEGIN -->"
MR_END = "<!-- MASTER-REGISTRY:END -->"
CT_BEGIN = "<!-- CLOSURE-TABLE:BEGIN -->"
CT_END = "<!-- CLOSURE-TABLE:END -->"


def load_data():
    raw = (HERE / "canonical_registry.json").read_bytes()
    if b"\r" in raw:
        raise SystemExit("canonical_registry.json must use LF line endings")
    return json.loads(raw.decode("utf-8")), hashlib.sha256(raw).hexdigest()


def md_table(header, rows):
    lines = ["| " + " | ".join(header) + " |", "|" + "---|" * len(header)]
    for r in rows:
        if len(r) != len(header):
            raise SystemExit(f"Row width mismatch for table {header[0]}: {len(r)} != {len(header)}")
        clean = [str(c).replace("\r", " ").replace("\n", " ") for c in r]
        lines.append("| " + " | ".join(clean) + " |")
    return "\n".join(lines)


def render_closure_table_md(data):
    return md_table(
        ["复核项（编号与问题）", "修订落点（章节 / 正典位置）", "证明与机制要点", "验证方法与判据", "当前状态"],
        data["closure_rows"],
    )


def render_mr_inner(data):
    test_rows = data["test_rows"]
    other_groups = data["other_test_groups"]
    w_rows = data["workload_rows"]
    s_rows = data["supersession_rows"]
    mw_rows = data["mw_rows"]

    t_table = md_table(
        ["分组", "测试函数全名 / 唯一 ID", "对应验收项", "子实例 / 锁步要点摘要", "实例数", "定向变异映射"],
        test_rows,
    )
    def grp(r):
        tid = r[1]
        if tid.startswith("rcc_s"):
            return "A"
        if tid.startswith("wrc_"):
            return "B"
        if tid.startswith("rcc_"):
            return "BASE"
        raise SystemExit(f"Unexpected test_id prefix: {tid}")
    n_base_f = sum(1 for r in test_rows if grp(r) == "BASE")
    n_a_f = sum(1 for r in test_rows if grp(r) == "A")
    n_b_f = sum(1 for r in test_rows if grp(r) == "B")
    n_base_i = sum(int(r[4]) for r in test_rows if grp(r) == "BASE")
    n_a_i = sum(int(r[4]) for r in test_rows if grp(r) == "A")
    n_b_i = sum(int(r[4]) for r in test_rows if grp(r) == "B")
    tot_f = len(test_rows)
    tot_i = sum(int(r[4]) for r in test_rows)
    if (n_b_f, n_b_i) != (9, 15) or (n_a_f, n_a_i) != (6, 11) or n_base_f != 9:
        raise SystemExit(f"Unexpected test group counts: base={n_base_f} A=({n_a_f},{n_a_i}) B=({n_b_f},{n_b_i})")

    other_md = md_table(["组", "测试函数与计数口径", "规范出处", "当前状态"], other_groups)
    w_md = md_table(
        [
            "负载层 / 子负载",
            "冻结 Profile ID 与参数",
            "关键参数与线程核算摘要",
            "证据角色（性能门 vs 诊断/结构审计）",
            "样本量与统计口径",
            "有效性地板 / 机器可读作废规则",
        ],
        w_rows,
    )
    s_md = md_table(["旧 ID / 旧口径（已被取代）", "新权威 ID / 新口径（以此为准）", "取代理由", "生效文档版本", "当前状态"], s_rows)
    mw_md = md_table(["变异 ID", "注入改动", "杀死它的测试"], mw_rows)
    cl_md = render_closure_table_md(data)

    return f"""### 4.6 跨文档唯一测试与工作负载总登记表（Master Registry）与取代/闭环对照表

> **唯一正典与可复现校验（Item 7）**：本节由已入库的 `registry/canonical_registry.json` 经 `registry/render_registry.py` 渲染，非手工维护。PR #338 描述中的注册表块、本文件 §4.6 块与 `pr338-registry-block.md` 在 `<!-- MASTER-REGISTRY:BEGIN/END -->` 标记之间**逐字节相等**；`z-337` 末尾闭环表与下文 §4.6.4 同出自 `closure_rows`。
> **离线复现命令**：`python docs/audit/design/337-wake-protocol/registry/render_registry.py`（校验所有标记块字节一致与 CD-4 状态一致并打印 SHA-256）；加 `--check --live-pr` 可额外经 `gh` 拉取线上 PR #338 正文做逐字节比对。本表内 RCC 基准矩阵测试/负载 harness 均 **`PENDING / NOT IMPLEMENTED`（RCC 未实现、未合入）**；候选 Z Wake Gate 本体与 CD 确定性测试已实现并通过。CD-1..CD-4 已由维护者于 2026-12-24 逐项 **`APPROVED`**（见 `z-s9` §6）；macOS CI 按豁免记 `WAIVED_NOT_RUN_RESOURCE_LIMITATION`。

#### 4.6.1 计划测试函数与实例唯一登记表

{t_table}

**交叉引用的其它组（独立维护在 `z-337` 正典章节，不混入上方 {tot_f} 条目 / {tot_i} 实例合计以免重复计数）**：

{other_md}

- **计数与命名硬约束**：① B 组合矩阵严格为 `wrc_1`..`wrc_9` 共 9 个测试函数、15 个独立实例（`wrc_9` 内含 `wrc_9_variant_stop_close` 与 `wrc_9_variant_close` 两个内部实例变体，全文不存在其它 `wrc` 编号）；② A 组 `rcc_s1`..`rcc_s5` 为 5 个验收测试函数，外加性能外诊断压测 `rcc_s6_w4_lockstep_diagnostic_stress` 共 6 个函数 / 11 实例；③ `rcc_1`..`rcc_9` 共 9 个编号，其中 `rcc_3` 唯一有效名为 `rcc_3_single_real_contender_survives_repeated_stale`，`rcc_9` 作为映射条目实例计 0。④ 全部新增测试均为 `PENDING / UNVERIFIED`（未实现、未验收），在获批后的独立测试 commit 落地并通过门禁前不得标绿。

#### 4.6.2 预注册负载与工作负载唯一登记表（全部未实现、未采数、采数 `BLOCKED-BY-AUTH`）

{w_md}

#### 4.6.3 跨文档取代与状态对照表（旧表述一律作废，以此表新口径为准）

{s_md}

> 上述 `M-W1`..`M-W7` 变异定义（与 §4.3 `M-R*` 编号互不重复）：

{mw_md}

#### 4.6.4 最新合并复核闭环对照表（R10 三项：W4 P2 人口预算、W6B/W3 资源护栏与清理、macOS CI 豁免；R9 七项已获复核接受归档）

{cl_md}
"""


def render_closure_block_inner(data):
    return (
        "## 附 R10：最新合并复核闭环对照表（W4 P2 人口预算、W6B/W3 资源护栏与部分 spawn 清理、macOS CI 豁免）\n\n"
        "> 本表与 `z-s12` §4.6.4 同出自 `registry/canonical_registry.json` 的 `closure_rows`，由 `render_registry.py` 确定性渲染。上一轮 R9 的 7 项已在审计方对 `c787f88` 的复核中明确接受（归档不重复展开）；本表仅覆盖其后提出的 2 项新设计修正与维护者 macOS CI 豁免策略。RCC 提案未实现、未合入（RCC 测试/基准 `PENDING / NOT IMPLEMENTED`），候选 Z 已实现并实测；CD-1..CD-4 已于 2026-12-24 逐项 `APPROVED`；macOS CI 按豁免记 `WAIVED_NOT_RUN_RESOURCE_LIMITATION`。\n\n"
        + render_closure_table_md(data)
        + "\n"
    )


def wrap_marked(begin, inner, end):
    return f"{begin}\n{inner.rstrip(chr(10))}\n{end}"


def extract_marked(text, begin, end, label):
    if text.count(begin) != 1 or text.count(end) != 1:
        raise AssertionError(f"{label}: expected exactly 1 pair of markers {begin}, got {text.count(begin)}")
    i0 = text.index(begin)
    i1 = text.index(end, i0) + len(end)
    return text[i0:i1]


def replace_or_insert_marked(text, begin, end, block, fallback_start=None, fallback_end=None):
    if begin in text or end in text:
        if text.count(begin) != 1 or text.count(end) != 1:
            raise SystemExit(f"Duplicate markers {begin}/{end}")
        i0 = text.index(begin)
        i1 = text.index(end, i0) + len(end)
        return text[:i0] + block + text[i1:]
    if fallback_start is None:
        return text.rstrip("\n") + "\n\n---\n\n" + block + "\n"
    i0 = text.index(fallback_start)
    i1 = text.index(fallback_end, i0) if fallback_end else len(text)
    return text[:i0] + block + "\n\n---\n\n" + text[i1:].lstrip("\n")


def read_lf(path):
    raw = path.read_bytes()
    if b"\r" in raw:
        raise AssertionError(f"{path.name} contains CR bytes (must be LF)")
    return raw.decode("utf-8")


def run_checks(live_pr=False):
    data, json_sha = load_data()
    expected_mr = wrap_marked(MR_BEGIN, render_mr_inner(data), MR_END)
    expected_ct = wrap_marked(CT_BEGIN, render_closure_block_inner(data), CT_END)

    z12_path = DOC_DIR / "z-s12-gate-capacity-supplement.md"
    z337_path = DOC_DIR / "z-337-design-closure-supplement.md"
    zs9_path = DOC_DIR / "z-s9-contract-review-52-109.md"
    pr_mirror_path = HERE / "pr338-registry-block.md"

    z12 = read_lf(z12_path)
    z337 = read_lf(z337_path)
    zs9 = read_lf(zs9_path)
    pr_mirror = read_lf(pr_mirror_path)

    actual_mr_s12 = extract_marked(z12, MR_BEGIN, MR_END, "z-s12")
    actual_mr_pr_file = extract_marked(pr_mirror, MR_BEGIN, MR_END, "pr338-registry-block.md")
    assert actual_mr_s12 == expected_mr, "z-s12 §4.6 registry block drifted from canonical_registry.json"
    assert actual_mr_pr_file == expected_mr, "pr338-registry-block.md drifted from canonical_registry.json"

    actual_ct_z337 = extract_marked(z337, CT_BEGIN, CT_END, "z-337")
    assert actual_ct_z337 == expected_ct, "z-337 closure table block drifted from canonical_registry.json"

    # Item 6: CD-4 status consistency machine check
    assert data["cd4_status_line"] in zs9, "z-s9 missing canonical CD-4 status line"
    assert "随本提案整体批准而生效" not in zs9, "z-s9 still has stale implicit CD-4 approval wording"

    # Item 5 / old symbols outside marked supersession region
    z12_outside_mr = z12.replace(actual_mr_s12, "", 1)
    assert "T_process_os_hwm_observed" not in z12_outside_mr, "Deprecated field T_process_os_hwm_observed outside supersession"
    assert "T_total" not in z12_outside_mr.replace("取代旧 `T_total`", ""), "Legacy T_total outside supersession"
    assert "wrc_10" not in z12_outside_mr and "wrc_10" not in z337, "wrc_10 found"
    assert "依靠预注册 16 波 latch 持续释放新 worker 提供 refill" not in z12_outside_mr, "Deprecated W4 latch wave population claim still present"
    assert "只能靠后续 latch 波次的新释放人口接力完成" not in z12_outside_mr, "Deprecated W4 P2 wave replenishment clause still present"
    for blob_name, blob in (("z-s12", z12), ("z-337", z337), ("pr338-mirror", pr_mirror)):
        assert "WAIVED_NOT_RUN_RESOURCE_LIMITATION" in blob, f"{blob_name} missing macOS waiver classification"
    for token in ("INCONCLUSIVE_RESOURCE_LIMIT", "PROFILE_INVALID_RESOURCE_BUDGET", "C_STAGE_MAX", "stale_event_ledger", "stale_eligible_sum", "outstanding_unjoined_after_cleanup"):
        assert token in z12, f"z-s12 missing R10 token {token}"
    assert "rcc_3_one_worker_survival_after_stale" not in z12_outside_mr and "rcc_3_one_worker_survival_after_stale" not in z337, "old rcc_3 full name outside supersession"

    mr_sha = hashlib.sha256(expected_mr.encode("utf-8")).hexdigest()
    ct_sha = hashlib.sha256(expected_ct.encode("utf-8")).hexdigest()
    print("REGISTRY DRIFT CHECK: PASS (offline)")
    print(f"  canonical_registry.json sha256 : {json_sha}")
    print(f"  master-registry block sha256   : {mr_sha} (identical in z-s12 and pr338-registry-block.md)")
    print(f"  closure-table block sha256     : {ct_sha} (identical source as z-s12 §4.6.4)")
    print(f"  test entries / instances       : {len(data['test_rows'])} entries, {sum(int(r[4]) for r in data['test_rows'])} instances")
    print(f"  workload rows / supersession   : {len(data['workload_rows'])} workload rows, {len(data['supersession_rows'])} supersession rows")
    print(f"  CD-4 status canonical check    : PASS in z-s9")

    if live_pr:
        r = subprocess.run(["gh", "pr", "view", "338", "--json", "body", "--jq", ".body"], capture_output=True, text=True, encoding="utf-8")
        if r.returncode != 0:
            raise SystemExit(f"gh pr view failed: {r.stderr}")
        pr_body = r.stdout.replace("\r\n", "\n")
        live_block = extract_marked(pr_body, MR_BEGIN, MR_END, "live PR #338 body")
        assert live_block == expected_mr, "Live PR #338 body registry block differs from canonical_registry.json"
        print("  live PR #338 body block check  : PASS (byte-identical to canonical render)")


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--write", action="store_true", help="Write rendered marked blocks into docs and PR mirror file")
    ap.add_argument("--check", action="store_true", help="Run drift checks (default when --write is absent)")
    ap.add_argument("--live-pr", action="store_true", help="Also verify live PR #338 body via gh")
    args = ap.parse_args()

    data, _ = load_data()
    if args.write:
        z12_path = DOC_DIR / "z-s12-gate-capacity-supplement.md"
        z337_path = DOC_DIR / "z-337-design-closure-supplement.md"
        z12 = z12_path.read_bytes().decode("utf-8").replace("\r\n", "\n")
        z337 = z337_path.read_bytes().decode("utf-8").replace("\r\n", "\n")

        mr_block = wrap_marked(MR_BEGIN, render_mr_inner(data), MR_END)
        ct_block = wrap_marked(CT_BEGIN, render_closure_block_inner(data), CT_END)

        z12_new = replace_or_insert_marked(
            z12, MR_BEGIN, MR_END, mr_block, fallback_start="### 4.6 ", fallback_end="## 5. 门禁与验收状态矩阵"
        )
        z337_new = replace_or_insert_marked(z337, CT_BEGIN, CT_END, ct_block, fallback_start=None)

        z12_path.write_bytes(z12_new.encode("utf-8"))
        z337_path.write_bytes(z337_new.encode("utf-8"))
        (HERE / "pr338-registry-block.md").write_bytes((mr_block + "\n").encode("utf-8"))
        print("Registry blocks written.")

    run_checks(live_pr=args.live_pr or (args.write and False))


if __name__ == "__main__":
    main()
