# G39-D4 (#334) 干净 checkout 复现证据（2026-12-21 审计收尾）

回应审计 #334 第三轮复核关票前收尾要求：在精确提交 9d03a87（敏感性脚本与
`bootstrap-sensitivity.md` 完整落地、清单 704 条的首个提交）上重建复现证据。
执行：FinClosure（实现代理）。执行环境：Windows 11（10.0.26200）、git-bash、
Python 3.14.3（仅 stdlib）。

## 时序说明

本证据在 commit `9d03a8750b39a797588fc14eb4c6ef8a60ec6a80`（生成时 HEAD，树净）上生成；
证据文件本身（本文件）与 GENERATION.md 产物位置口径修订为同一批未提交工作区改动，由
**下一提交（9d03a87+1）收录**。前一轮复现证据引用旧提交 51d66ee（703 条清单，敏感性
件未落地），已由本证据（9d03a87 / 704 条）取代。

## 精确命令与结果

```bash
# 1) 干净 checkout（verify/ 下 gitignore 临时区，验证后已删除，可按本节命令逐步重建）
mkdir -p verify/2026-12-20-final/clean-9d03a87
cd <repo>
git archive 9d03a8750b39a797588fc14eb4c6ef8a60ec6a80 | tar -x -C verify/2026-12-20-final/clean-9d03a87
#    → git archive rc=0

# 2) SHA 清单全量校验（本目录子树，9d03a87 内容，704 条口径）
cd verify/2026-12-20-final/clean-9d03a87/docs/audit/performance/g39d4-threshold/a965dd6
sha256sum -c SHA256SUMS.staged
#    → 704/704 OK，FAILED=0，rc=0，无 WARNING 行

# 3) 确认判定重建（脚本默认输出 = <clean>/verify/2026-12-20-final/confirm-repro/，
#    归档树外，防覆盖归档原件；可用 argv[1] 覆盖）
python analyze_confirm.py
#    → rc=0，stderr 0 字节；stdout 摘要：
#      valid rounds: [1,2,...,14] (14/12 needed)（attempt3 判读集 14/14 有效）
#      | n16_d4096 | 3.5778 | [3.4275, 3.6635] | 14 | LOSE（set 慢） |
#      | n256_d256 | 0.4564 | [0.4393, 0.4727] | 14 | WIN（set 快） |
#      | n50k_d4   | 1.9921 | [1.9497, 2.0145] | 14 | LOSE（set 慢） |
#      | n1k_d32   | 0.9432 | [0.9206, 0.9667] | 14 | WIN（set 快） |
#      verdict: 无枢轴 CI 跨 1.0 ⇒ NO_STABLE_THRESHOLD 维持（§6.3/§10.1）
#      三区间并列（历史/双侧 bootstrap/精确秩）4 枢轴 × 3 方法 12 格全部「不跨」
#      outputs: <clean>\verify\2026-12-20-final\confirm-repro

# 4) 历史文件不被覆盖证据：运行前后对真实归档树两件做 sha256 对比
#    pairs.csv              pre  = 2aa1b75a6f6fa18584eadd8d04e730486565423fc02c953d947a6920b317e868
#                           post = 2aa1b75a6f6fa18584eadd8d04e730486565423fc02c953d947a6920b317e868 （相等）
#    confirm/judgment.json  pre  = 07c5a09adfc3f9f323d87cb51adf20ee85fff2070152db0bd234441bf4c626b4
#                           post = 07c5a09adfc3f9f323d87cb51adf20ee85fff2070152db0bd234441bf4c626b4 （相等）

# 5) 重建件与归档原件逐字节比对（确定性：SEED=20261219，newline="\n"）
#    cmp <clean>/.../confirm-repro/pairs.csv      == 归档树根 pairs.csv         → 逐字节一致
#    cmp <clean>/.../confirm-repro/judgment.json  == 归档 confirm/judgment.json → 逐字节一致
```

## 结果摘要

| 项 | 结果 |
|---|---|
| 干净 checkout 提取 | git archive rc=0 |
| SHA256SUMS.staged -c（9d03a87 内容） | 704/704 OK，FAILED=0，rc=0 |
| analyze_confirm.py 运行 rc / stderr | 0 / 0 字节 |
| 有效轮 | 14/14（attempt3 判读集） |
| 三区间（历史/双侧 bootstrap/精确秩） | 4 枢轴 × 3 方法全部不跨 1.0，维持 NO_STABLE_THRESHOLD |
| 重建输出位置 | `<clean>/verify/2026-12-20-final/confirm-repro/`（归档树外，防覆盖） |
| 归档原件 pre/post 哈希 | 相等（未被覆盖） |
| 重建件 vs 归档原件 | pairs.csv、judgment.json 均逐字节一致 |

脚本输出的位置语义（归档原件 vs 重建输出）见 GENERATION.md「产物位置口径」节；
本证据第 3/5 步即为该口径的实测兑现：重建产物全部落在仓外临时区，归档树零写入。

## 最终内容提交全链复现（2026-12-21，commit 589d12f5a912298642bf3aa7f3d430fcca1450e0）

回应审计终核（#334 第三轮收尾项 2 的最终化）：对**最终内容提交 589d12f5**（= 9d03a87 + GENERATION 完整性口径更正 489 + g46 侧 LF 修正）的干净提取树完整重跑（同一提取树覆盖两归档）。

1. `git archive 589d12f5a912298642bf3aa7f3d430fcca1450e0 | tar -x`（仓外 verify/2026-12-21-final/cleanX2）
2. `sha256sum -c SHA256SUMS.staged`：**705/705 OK，0 FAILED，rc=0**
3. `python analyze_confirm.py`：**rc=0，stderr=0 字节**；14/14 轮有效，三区间 12 格全不跨 1.0（NO_STABLE_THRESHOLD 维持）
4. **归档历史产物不被覆盖实证**：`pairs.csv` / `confirm/judgment.json` 运行前后哈希相等（`2aa1b75a6f6fa185…` / `07c5a09adfc3f9f3…`，与审计独立复算记录的正典值一致）；重建输出实测落在干净树内 verify/ 区（仓外相对归档）

时序说明：本节证据生成于提交 589d12f5，由其后继提交收录。
