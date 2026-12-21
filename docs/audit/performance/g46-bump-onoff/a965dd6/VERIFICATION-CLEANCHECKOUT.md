# G46 (#333) 干净 checkout 复现证据（2026-12-21 审计收尾）

回应审计 #333 复核对「可审查 artifact」的要求。执行：FinClosure（实现代理）。
执行环境：Windows 11（10.0.26200）、git-bash、Python 3.14.3（仅 stdlib）。

## 时序说明

本证据在 commit `9d03a8750b39a797588fc14eb4c6ef8a60ec6a80`（生成时 HEAD，树净）上生成；
证据文件本身（本文件）与 p95/p99 nearest-rank 修正（`analyze.py`、`analysis.md`）为同一批
未提交工作区改动，由**下一提交（9d03a87+1）收录**。因此 clean checkout 内容 = 修正前脚本 +
原始数据；修正后脚本的重建验证通过「把工作区修正版 `analyze.py` 复制进 clean 树重跑」
完成，两步分列如下，无混写。

## 精确命令与结果

```bash
# 1) 干净 checkout（verify/ 下 gitignore 临时区，验证后已删除，可按本节命令逐步重建）
mkdir -p verify/2026-12-20-final/clean-9d03a87
cd <repo>
git archive 9d03a8750b39a797588fc14eb4c6ef8a60ec6a80 | tar -x -C verify/2026-12-20-final/clean-9d03a87
#    → git archive rc=0

# 2) SHA 清单全量校验（本目录子树，9d03a87 内容）
cd verify/2026-12-20-final/clean-9d03a87/docs/audit/performance/g46-bump-onoff/a965dd6
sha256sum -c SHA256SUMS.staged
#    → 1742/1742 OK，FAILED=0，rc=0，无 WARNING 行

# 3) 修正前（commit 版）脚本复现基线
ANALYZE_ARCHIVE=1 python analyze.py
#    → rc=0，stderr 0 字节；stdout 首行：manifest 行数=288 有效 run=288 跳过=0
#    （ANALYZE_ARCHIVE=1 = 关闭归档树 mtime 陈旧闸，完整性由 SHA256SUMS.staged 逐文件见证，
#      见 analyze.py load_runs 内注释）
# Windows Python write_text 产出 CRLF → 二进制行尾归位为 LF 后比对（纯格式操作，不改内容）：
#    cmp pairs.csv   == 归档修正前原件 → 逐字节一致
#    cmp analysis.md == 归档修正前原件 → 逐字节一致
#    ⇒ 9d03a87 的脚本 + raw 样本可完整重建归档的原始两件（基线可复现性成立）

# 4) 修正后脚本重建（cp 工作区修正版 analyze.py 入 clean 树后重跑，同上 rc=0 / stderr 0 字节）
#    cmp pairs.csv   == 修正后归档件 → 逐字节一致
#    cmp analysis.md == 修正后归档件 → 逐字节一致
#    ⇒ 归档的修正后 analysis.md 恰为修正脚本对已归档 raw 数据的确定性输出
```

## 结果摘要

| 项 | 结果 |
|---|---|
| 干净 checkout 提取 | git archive rc=0 |
| SHA256SUMS.staged -c（9d03a87 内容） | 1742/1742 OK，FAILED=0，rc=0 |
| analyze.py 运行 rc / stderr | 0 / 0 字节（修正前后两次均然） |
| 有效 run | 288/288，跳过 0 |
| 修正前脚本复现 vs 归档修正前原件 | pairs.csv、analysis.md 均逐字节一致 |
| 修正后脚本复现 vs 修正后归档件 | pairs.csv、analysis.md 均逐字节一致 |

修正幅度核对：`analysis.md` 相对修正前原件的变化面 = 恰 25 行（新增 1 行方法节分位数定义
+ 各臂表 24 行的 p95/p99 两列单元格，p50 列与 ns/bump、Mops 列不变）；`pairs.csv`
（表头 + 144 数据行，对应审计复核口径 144/144 对）不受修正影响，逐字节不变。
分位数定义：nearest-rank 第 ⌈q·n⌉ 个次序统计量（`sorted(ns)[min(int(math.ceil(q*n)), n)-1]`；
n=50 → p95=第 48、p99=第 50 个）。prereg 未钉死分位数公式（仅将 p50/p95/p99 列为
「可稳定取得时」的次指标），故本次修正不构成对预注册的偏离；定义已在 `analysis.md`
方法节与 `analyze.py`（`nearest_rank`）双处明示。

## 最终内容提交全链复现（2026-12-21，commit 589d12f5a912298642bf3aa7f3d430fcca1450e0）

回应审计终核（#333 第三轮）：对**最终内容提交 589d12f5** 的干净提取树完整重跑。

1. `git archive 589d12f5a912298642bf3aa7f3d430fcca1450e0 | tar -x`（仓外 verify/2026-12-21-final/cleanX2）
2. `sha256sum -c SHA256SUMS.staged`：**1743/1743 OK，0 FAILED，rc=0**（清单口径与审计已验证的 1743 条范围一致；本提交同时修正了上一版清单中 390 个条目的工作树 CRLF 字节偏斜——上一版按工作树字节计算而入库 blob 为 LF，干净树校验本会红；现工作树=入库字节=清单三方一致并经干净树实证）
3. `ANALYZE_ARCHIVE=1 python analyze.py`：**rc=0，stderr=0 字节**
4. 重生成 `pairs.csv` / `analysis.md` 与归档基准 **cmp 逐字节一致**（重生成前后文件哈希相等：d320a9a8…/b22f25ec…——analyze.py 两处 write_text 已补 `newline='\n'`，消除 Windows CRLF 差异）

时序说明：本节证据生成于提交 589d12f5（=含 LF 修正的最终内容提交），由其后继提交收录。
