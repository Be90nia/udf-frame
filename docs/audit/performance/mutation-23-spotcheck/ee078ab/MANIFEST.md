# MANIFEST — M1 mutation-23 抽查证据包（#335 索要归档）

> 本文件为**原始打包记录（2026-12-20）**；2026-12-21 裁决修订见文末。

- 归档位置：`docs/audit/performance/mutation-23-spotcheck/ee078ab/`
- 目录名：`ee078ab` = 产品冻结 SHA `ee078abc4dee1c5419a312f42a08169f3397de33` 7 位前缀（本单全程 git-archive 快照隔离、主树零接触，ledger.md 头部钉值；命名风格对齐 g46-bump-onoff / g39d4-threshold 先例）
- 来源：`verify/2026-12-20-final/mutation-23/`（gitignored 一次性夹具区）
- 索要方：审计方 #335（2026-12-20 11:43）点名索要 M1/M2 原始证据归档；打包机制 = gh-333 先例（g40-log-fs 同款：LF 归一 + 逐包 SHA256SUMS + MANIFEST）
- 台账摘要：`ledger.md`——23 只同源污染 survivor 全量 --direct 复核，翻案 21/23（killed，红绿差唯一归因补丁），保留 2 只真 survived（M-json-01 / M-rread-02，代码级证明等价变异）；E2E 抽查 3/3 复现

## 生成命令（从源重建本包）

1. 从 `verify/2026-12-20-final/mutation-23/` 拷贝保留集：顶件 8（ledger.md / inputs-23.json / run-m23.py / run-m23-phase2.py / run-m23-phase3.py / summary.json / phase3.json / driver.log）+ `manual/` 全部 + `e2e/{M-skel-lint-02,M-fsx-02,M-logfac-02}/reproduce-red.log(.rc)`。
2. 全部文本 CRLF→LF 归一（源区 64 件为 Windows cargo/python 输出 CRLF；归档后 128 件全部 LF，无二进制件）。
3. 追加本 MANIFEST.md；按归档树字节重生成 `SHA256SUMS`（清单相对包根、按路径排序、自排除——g40-log-fs 先例同口径；生成后归档内文件不再改动）。

## 包含清单

| 件 | 内容 |
| --- | --- |
| ledger.md | 台账正文：23 行逐只判决（face+filter+rc）、§三 等价变异证明、§四 E2E 抽查、§五 验收对照、§七 产物清单 |
| inputs-23.json | canonical `docs/audit/mutation/mutants.json`（冻结只读）中 23 只拷贝（groups+mutants 全字段） |
| run-m23.py / run-m23-phase2.py / run-m23-phase3.py | 三阶段执行器（phase1 21+2 broken；phase2 fsx-02/viewb-02 修复重跑；phase3 全目标电池 + E2E） |
| summary.json / phase3.json | 逐只判决与 run 明细（phase1+2 合并）；phase3 电池与 E2E 结果 |
| driver.log | 全程时间线日志 |
| manual/ | 逐只红绿日志（`<id>/red-<filter>.log(.rc)` / `green-<filter>.log(.rc)`）、等价变异全目标电池（`battery-*.log`）、`PHASE2/` 有效证据、phase1 两只 broken-run 无效日志诚实留痕 |
| e2e/<id>/reproduce-red.log(.rc) | §四 全新快照 E2E 复现日志 3/3（M-skel-lint-02 / M-fsx-02 / M-logfac-02） |

## 剔除清单与理由

| 剔除件 | 理由 |
| --- | --- |
| `work/`（约 11MB） | 共享隔离快照 = `git archive ee078ab` 等价树 + `target/` 构建缓存；变异为逐只 apply/restore 瞬态，可由 canonical mutants.json + inputs-23.json + run-m23.py 精确重现（ledger §五 断言链：apply 前 HEAD 一致 + 锚 count==1 → 红 → 还原逐字节恢复 → 绿） |
| `e2e/<id>/` 源码树（约 33MB） | 全新 `git archive HEAD` 快照 + 单点变异补丁；树本身 = HEAD 等价，变异定义在 canonical mutants.json，复现只需日志与本包脚本 |
| `target*/`（各树内） | 可再生构建缓存 |

## 审计方复算指引

1. 判决与证据链读 `ledger.md`（§二 命令模板：`cargo +1.96.0 test -p <PKG> [--features <F>] (--lib | --test <TARGET>) <FILTER>`，红相 rc=101 / 绿相 rc=0）；§五 验收对照 = 执行器断言链。
2. 红绿复现：`git archive ee078ab` 重建快照 → 按 ledger §二 行内命令直跑红相；还原 HEAD 同命令应绿（E2E 三行同理，日志见 `e2e/<id>/`）。
3. 等价变异两只（M-json-01 / M-rread-02）证明件 = ledger §三 + `manual/<id>/battery-*.log`。
4. 字节校验：包根执行 `sha256sum -c SHA256SUMS`。

## 2026-12-21 裁决修订

审计复核修正后，最终互斥口径统一为：**21 killed + 1 equivalent（M-json-01）+ 1 killed-by-new-test（M-rread-02）**（与 ledger.md §八、summary.json 一致；不采用合并总数口径，保持互斥类别）。

- M-rread-02：原等价证明遗漏 scan() 头部结构校验先于 odd 序列闸的顺序；定向测试补齐判别力后改判 killed-by-new-test（原打包记录中"2 只真 survived"的说法据此作废）。
- 本节为文字修订，包内其余文件（ledger.md / summary.json / canonical mutants.json / scorecard / e2e/ 日志）不动；`SHA256SUMS` 已按修订后归档树重算。
