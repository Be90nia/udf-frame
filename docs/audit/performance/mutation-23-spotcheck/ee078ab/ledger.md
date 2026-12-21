# M1：#335 C-节治理——其余域 23 只同源污染 survivor 全量 --direct 复核台账

- 日期：2026-12-20；HEAD：`ee078abc4dee1c5419a312f42a08169f3397de33`（git-archive 快照隔离，主树零接触）
- 输入：`docs/audit/mutation/mutants.json`（**冻结只读**，108 只）中 `expected=survived` 29 只，剔除 b5 已翻案 6 只（M-memgov-02/M-mempool-02/M-ptp-02/M-sclass-02/M-comp-02/M-cfg-02）后 **23 只**，清单拷贝见 `inputs-23.json`
- 工具链：`cargo +1.96.0`（本机 pinned）；配方沿用 b5（`verify/2026-12-19-gaps/b5-mutation/run-b5.sh`）：git-archive HEAD 快照 + 精确文本单点变异 + 登记杀手红相 + 还原绿对照
- 与 b5 的方法差异：单一共享快照 `work/` 逐只 apply/restore（每只 apply 前后 assert 锚文本唯一性与 HEAD 一致性）替代每变异新鲜解压；日志 guard 从「编译路径含快照目录」升级为**杀手测试名必须实际 FAILED/ok**（`hit≥1` + `running N tests` 断言），直接免疫 batchF 的「跑错过滤器」缺陷类
- 执行器：`run-m23.py`（phase1）+ `run-m23-phase2.py`（fsx-02/viewb-02 修复重跑）+ `run-m23-phase3.py`（等价变异电池 + E2E 抽查）；全程日志 `driver.log`

## 一、结论

**翻案 21/23（killed），保留 1/23（真 survived：M-json-01，等价变异，非测试欠账）。**
**最终口径（2026-12-21 审计复核修正后）：21 killed + 1 equivalent（M-json-01）+ 1 killed-by-new-test（M-rread-02），见 §八。**

| 判决 | 只数 | 说明 |
|---|---|---|
| **killed（翻案）** | **21** | 登记杀手在正确 feature 面 + 隔离快照下全红（rc=101）；还原 HEAD 复跑同杀手全绿（rc=0）——红绿差唯一归因补丁 |
| **killed-by-new-test（2026-12-21 修正）** | **1** | M-rread-02：原等价证明遗漏 scan 头部结构校验（Truncated/BadMagic 等）先于其 odd 序列闸的顺序——「odd 原子序列 + 损坏背衬」窗口判别路径真实存在；定向测试补齐判别力后改判，见 §三.2 修正横幅与 §八 |
| **真 survived（保留）** | **1** | M-json-01：登记杀手绿 + **全测试目标电池绿** + 代码级证明**行为等价变异**（剥除的闸是纵深冗余，存在产出完全同型 typed 错误的第二道闸）——无行为路径可判别，杀手缺口=结构性不存在，非测试欠账 |

原 batchF「23 只同源污染」的说法**部分成立**：20 只确系复核跑错过滤器（组过滤器 = 同组已 killed 姊妹变异的杀手，本变异登记杀手从未被执行）；2 只系 runner 只跑组过滤器（=登记杀手 #1），登记杀手 #2 从未执行且 #2 才有判别力（M-skel-sink-01、M-encode-01）；1 只（M-json-01）batchF 绿是忠实执行——它本来就不可判别（等价变异）。M-rread-02 属第一类（跑错过滤器），复核时先判等价，2026-12-21 经审计复核改判 killed-by-new-test（§八）。

## 二、23 行逐只台账

命令模板（cwd=隔离快照 `work/`，`CARGO_TARGET_DIR=<work>/target`）：
`cargo +1.96.0 test -p <PKG> [--features <F>] (--lib | --test <TARGET>) <FILTER>`
红相=变异 apply 后（apply 前 assert 锚 count==1、HEAD 内容一致）；绿相=还原 HEAD 后同命令同 cwd。rc 与完整输出落 `manual/<id>/{red,green}-<filter>.log(.rc)`。

| # | id | 域 | 变异文件 | face（pkg/features/target） | 判别杀手（红相证据） | 红 rc | 绿 rc | 判决 | 与原证据差异点 |
|---|---|---|---|---|---|---|---|---|---|
| 1 | M-skel-sub-02 | skel-sub | skeleton/src/lib.rs | udf-skeleton / subscription_teardown | `explicit_unsubscribe_returns_original_panic_payload` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=sub-01 杀手 `drop_contains…`（错过滤器）；本番跑登记杀手即红 |
| 2 | M-skel-sink-01 | skel-sink | skeleton/src/sink.rs | udf-skeleton / sink_lease_upto | 杀手#1 `upto_clamps…` **绿**（rc=0）；杀手#2 `upto_takes_less_than_remaining_and_keeps_parent_headroom` **红** | #1=0 ok；#2=101 FAIL | #2→0 ok | **killed** | 原只跑组过滤器=登记杀手#1（无判别腿）；杀手#2（min 钳制腿判别）从未被执行——「杀手集不完整」污染类 |
| 3 | M-skel-clock-02 | skel-clock | skeleton/src/clock.rs | udf-skeleton / --lib | `mock_advance_moves_system_face_from_epoch` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=clock-01 杀手 `mock_unix_offset…` |
| 4 | M-skel-config-02 | skel-config | skeleton/src/config.rs | udf-skeleton / --lib | `mock_env_is_byte_exact_case_sensitive` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=config-01 杀手 `stdenv_non_unicode…` |
| 5 | M-skel-lint-02 | skel-lint | skeleton/src/lint.rs | udf-skeleton / lint | `first_error_short_circuits_and_keeps_prior_mutations` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=lint-01 杀手 `stages_run_in_registration_order`；锚点漂移→等值演化锚（G11-D3 归属行后剥 `return Err`），E2E 复现 ✓ |
| 6 | M-skel-lint-03 | skel-lint | skeleton/src/lint.rs | udf-skeleton / lint | `nested_error_keeps_its_own_stage_attribution` | 101 FAIL | 0 ok | **killed** | 同上错过滤器（组过滤器恒 lint-01 杀手） |
| 7 | M-timefmt-02 | timefmt | std-ext/src/clock.rs | udf-std-ext / --lib | `format_compound_omits_zero_components` + `format_subsecond_units`（双红） | 101/101 FAIL | 0 ok | **killed** | 原跑组过滤器=timefmt-01 杀手 `format_zero_is_zero_s` |
| 8 | M-encode-01 | encode | std-ext/src/encode.rs | udf-std-ext / --lib | 杀手#1 `hex_encode_rfc4648_base16_vectors` **绿**；杀手#2 `hex_roundtrip` **红** | #1=0 ok；#2=101 FAIL | #2→0 ok | **killed** | 与 #2 同类：原只跑杀手#1（RFC 向量不判别 nibble 反转）；roundtrip 腿才判别——「杀手集不完整」 |
| 9 | M-encode-02 | encode | std-ext/src/encode.rs | udf-std-ext / --lib | `base64_decode_rejects_non_canonical_tail` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=encode-01 杀手 `hex_encode_rfc4648…` |
| 10 | M-fsx-02 | fsx | std-ext/src/fsx.rs | udf-std-ext / fsx | `temp_dir_drop_removes_tree` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=fsx-01 杀手 `atomic_write…`；锚点漂移→TempDir::drop 现行块（armed/NotFound-silent/Silent 三守卫）整体剥除等值；phase1 块提取截断致编译红（`manual/M-fsx-02/` 旧 log 无效），phase2 修复后本行证据有效（`manual/PHASE2/`） |
| 11 | M-hash-02 | hash | std-ext/src/hash.rs | udf-std-ext / --lib | `xxh64_published_anchors` + `xxh64_differential_ladder…`（双红） | 101/101 FAIL | 0 ok | **killed** | 原跑组过滤器=hash-01 杀手 `stable64_is_fnv1a…` |
| 12 | M-id-03 | id | std-ext/src/id.rs | udf-std-ext / id | `layout_matches_rfc9562` + `string_form_is_rfc_hyphenated`（双红） | 101/101 FAIL | 0 ok | **killed** | 原跑组过滤器=id-01 杀手 `same_ms_strictly_increasing…` |
| 13 | M-iter-02 | iter | std-ext/src/iter.rs | udf-std-ext / --lib | `minmax_regular_and_unsorted` + `minmax_matches_std_two_pass`（双红） | 101/101 FAIL | 0 ok | **killed** | 原跑组过滤器=iter-01 杀手 `interleave_longer_tail_appends` |
| 14 | M-json-01 | json | std-ext/src/json.rs | udf-std-ext,json / json | 登记杀手 `input_over_limit_is_error_not_truncation` **绿**；全目标电池 `--test json` 12/12 绿 + `--test g25_json_priority` 6/6 绿 | 0 ok | — | **真 survived（等价变异）** | 原绿=忠实执行（组过滤器=其唯一登记杀手）；非污染、非测试欠账，见 §三.1 |
| 15 | M-paths-02 | paths | std-ext/src/paths.rs | udf-std-ext / --lib | `equal_paths_yield_dot` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=paths-01 杀手 `absolute_root_absorbs_parent` |
| 16 | M-retry-02 | retry | std-ext/src/retry.rs | udf-std-ext / retry | `non_retryable_error_stops_immediately` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=retry-01 杀手 `exhaustion_reports…` |
| 17 | M-text-02 | text | std-ext/src/text.rs | udf-std-ext / --lib | `edit_distance_classic_vectors` + `edit_distance_is_byte_level`（双红） | 101/101 FAIL | 0 ok | **killed** | 原跑组过滤器=text-01 杀手 `truncate_respects_char_boundaries` |
| 18 | M-skel-ns-02 | skel-ns | skeleton/src/lib.rs | udf-skeleton-infra,compose / effect_namespace | `inverted_range_rejected` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=ns-01 杀手 `overlapping_ranges_rejected` |
| 19 | M-simrt-02 | simrt | skeleton-infra/src/testing.rs | udf-skeleton-infra,testing / --lib | `emit_script_feeds_action_back` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=simrt-01 杀手 `panic_script_yields_panicked` |
| 20 | M-pmock-02 | pmock | skeleton-infra/src/parse_mock.rs | udf-skeleton-infra,testing / parse_mock_contracts | `doubles_inject_through_generic_consumers` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=pmock-01 杀手 `doubles_inject_through_dyn_port_objects` |
| 21 | M-viewb-02 | viewb | skeleton-infra/src/view.rs | udf-skeleton-infra,view,runtime / **view_bridge_test** | `narrow_input_leaks_stale_and_is_detectable` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=viewb-01 杀手 `seqlock_interleavings…`；登记杀手真身在 `tests/view_bridge_test.rs`（非组参数的 view_region_wire 目标）——phase1 目标错配 0 tests（无效 log 留 `manual/M-viewb-02/`），phase2 纠正后本行证据有效（`manual/PHASE2/`） |
| 22 | M-rread-02 | rread | skeleton-infra/src/view/read.rs | udf-skeleton-infra,view,runtime / view_region_wire | 登记杀手 `lock_free_reader_reports_writer_in_progress_from_odd_atomic` 绿；全目标电池 view_region_wire 20/20 绿 + view_bridge_test 21/21 绿；**2026-12-21 定向测试** `lock_free_reader_reports_writer_in_progress_before_scan_structure_errors` 红（rc=101，变异版返回 `Truncated{need:32, got:16}`） | 101 FAIL | 0 ok（HEAD 原实现两场景绿） | **killed-by-new-test（2026-12-21 修正）** | 原跑组过滤器=rread-01 杀手 `snapshot_reader_rejects_odd_and_flags`（错过滤器，但结论恰巧不变）；复核先判等价、审计复核改判；见 §三.2 与 §八 |
| 23 | M-logfac-02 | logfac | skeleton-infra/src/logx.rs | udf-skeleton-infra,log / logx_channels | `secrets_masked_at_single_choke_point_for_every_channel` | 101 FAIL | 0 ok | **killed** | 原跑组过滤器=logfac-01 杀手 `per_channel_level_filters…`；E2E 复现 ✓ |

killed 21 只明细：19 只由**首个**登记杀手红（单杀手翻案）；6 只有第二登记杀手的（#2/#7/#8/#11/#12/#13/#17）双杀手皆红（#2/#8 首杀手绿、次杀手红——正是「runner 只跑组过滤器」漏掉的判别腿）。

## 三、原判真 survived 的缺口分析（当时上报口径：不写测试、不修产品码；M-rread-02 已于 2026-12-21 改判 killed-by-new-test，见 §八）

### 三.1 M-json-01：`decode()` 超限闸剥除（std-ext/src/json.rs:96 `if buf.len() > MAX_INPUT_BYTES` → `if false`）

**等价变异证明**：`decode()`（:92-99）经 `.take(MAX_INPUT_BYTES+1)` 限读后 `buf.len() ≤ MAX+1`；闸剥除后任何 `buf.len() == MAX+1` 的输入原会在此报 `JsonParseError::over_limit`，现流入 `decode_str(&buf)`（:109）——而 `decode_str` **首行有同参数同构造的同一道闸**（:107-109 `if s.len() > MAX_INPUT_BYTES { return Err(JsonParseError::over_limit(s.len())) }`），产出完全相同的 typed 错误。`buf.len() ≤ MAX` 时两版都直通 parser。⇒ 经 `decode()` 公开契约**不存在可区分输入**；:96 闸是纯纵深冗余（fail-visible 语义由 :93 take + :107 decode_str 双保险共同兑现，剥一道不改变任何可观测行为）。

**实证**：登记杀手绿（rc=0，error message 断言 `contains("exceeds")` 两种来源同文）+ 全目标电池 `--test json` 12/12、`--test g25_json_priority` 6/6 全绿（`manual/M-json-01/battery-*.log`）。

**处置建议**：不是测试欠账——任何黑盒测试都不可能判别（判别即测试实现细节而非行为契约）。建议 PM/审计方在 #260 模式与 defects 台账把该只 reclassify 为**等价变异（equivalent mutant）/ 冗余防御闸**，从「杀手不判别=补测材料」改挂「N/A：无行为路径」；若嫌冗余可另票讨论删闸（属产品码简化，非本单范围）。

### 三.2 M-rread-02：lock-free 读入口 odd 序列拒收闸剥除（skeleton-infra/src/view/read.rs:289-291 `if before % 2 != 0 { continue; }` → `if false`）

> **【2026-12-21 改判：killed-by-new-test】下述等价变异证明不成立，原文留档。** 它遗漏了 `scan` 的头部结构校验（`len < HEADER_LEN → Truncated`、`magic → BadMagic`、`major → UnsupportedVersion`、`flags → Malformed`）位于其 odd 序列闸（read.rs:388-391）**之前**：odd 原子序列 + 损坏背衬（seqlock 写事务窗口内真实存在的字节形态）在变异版会进 `scan` 报结构错误，原实现 odd 不进 scan、耗尽后报 `WriterInProgress`——判别路径真实存在。定向测试 `lock_free_reader_reports_writer_in_progress_before_scan_structure_errors`（主树 `skeleton-infra/tests/view_region_wire.rs:528-554`）红绿日志见 `e2e/M-rread-02/`；全程叙述见 §八。

**等价变异证明**：`read_lock_free`（:279-317）剥除循环闸后，`before` 为 odd 时不再跳过而直接 `scan::<Value>(bytes, decls, Some(before))`——但 `scan` 内部**首道一致性判定就是同一道闸**（:388-391：`authoritative_seq % 2 != 0 ⇒ return Err(RegionError::WriterInProgress { sequence })`，同 variant 同 sequence 值）。扫描期不解释字节序列（判定权只在原子参数），故 odd 参数必然在此被拒，随后 `after == before`（序列稳定 odd）⇒ 原样返回该 `WriterInProgress`——与非变异版「跳过→耗尽→last_seen odd ⇒ WriterInProgress{sequence}」逐字段相同。even 序列两版行为一致；瞬时 odd（真写者在途）两版都经 after≠before 重试或同型拒绝，且 scan 在解释任何条目字节**之前**已拒，无撕裂读暴露面。⇒ 可观测行为逐 case 相同，:289 循环闸是省一次空 scan 的快路径（纯纵深冗余）。

**实证**：登记杀手绿（rc=0：SplitBacking 稳定 odd 下变异版返回 `WriterInProgress{INITIAL_SEQ+1}`，与断言逐字段吻合）+ 全目标电池 `--test view_region_wire` 20/20、`--test view_bridge_test` 21/21 全绿（`manual/M-rread-02/battery-*.log`）。

**处置建议（已失效，2026-12-21）**：原建议 reclassify 为等价变异/N-A；审计复核后改判 killed-by-new-test（§八）。M-json-01（三.1）的处置建议不受影响。

## 四、E2E 抽查（3/3 复现）

每只全新 `git archive HEAD` 快照（`e2e/<id>/`），按台账行命令直跑红相：

| id | 锚形态 | 命令（cwd=e2e/<id>） | rc | 结果 |
|---|---|---|---|---|
| M-skel-lint-02 | evolved | `cargo +1.96.0 test -p udf-skeleton --test lint first_error_short_circuits_and_keeps_prior_mutations` | 101 | REPRODUCED（1 ran / FAILED） |
| M-fsx-02 | evolved-block | `cargo +1.96.0 test -p udf-std-ext --test fsx temp_dir_drop_removes_tree` | 101 | REPRODUCED（1 ran / FAILED） |
| M-logfac-02 | canonical | `cargo +1.96.0 test -p udf-skeleton-infra --features log --test logx_channels secrets_masked_at_single_choke_point_for_every_channel` | 101 | REPRODUCED（1 ran / FAILED） |

## 五、验收对照

- **code-level**：§二 23 行全覆盖，每行含命令参数（face+filter）、红/绿 rc、判别杀手名与日志路径；每只红相均有 `running 1 test` + 杀手名 `FAILED` 命中断言（免疫过滤器错配假绿/假红）；killed 只均有还原 HEAD 同命令绿对照（rc=0）。
- **end-to-end**：§四 3/3 全新快照 reproduce 直跑通（覆盖 evolved 锚 ×2 + infra feature 面 ×1）。
- 执行器断言链：apply 前「HEAD 内容一致 + 锚 count==1」→ apply 后「内容变更 + 锚消失」→ 红相「杀手命中 + FAILED」→ 还原「HEAD 内容逐字节恢复」→ 绿相「同杀手 ok」。任何环节断言失败即落 `anchor-error/broken-run` 不进判决（phase1 fsx-02 块提取截断即被该链捕获，零假判决）。

## 六、边界与归属

- **零产品码/测试改动**：主树 tracked 零改动（`git status` 仅他人 in-flight 的 `std-ext/src/retry.rs`，本单未触碰）；全部产物在 gitignored `verify/2026-12-20-final/mutation-23/`。
- **canonical 冻结遵守**：`docs/audit/mutation/mutants.json` 只读；survived/killed 字段与 note_verdict 的同步归 PM/审计方（含 §三两只 reclassify 动议）。
- 原 b5 台账（`verify/2026-12-19-gaps/b4-g4354/LEDGER.md` §二.1）「其余域 23 只复核证据同源」的判断：20 只属实（错过滤器）；2 只为杀手集不完整（#2/#8）；1 只（json-01）原绿忠实——同源污染说法对其不成立。
- phase1 两只 broken-run（fsx-02 块提取截断、viewb-02 目标错配）的无效日志原样保留于 `manual/M-fsx-02/`、`manual/M-viewb-02/`（诚实留痕），有效证据分别在 `manual/PHASE2/`。

## 七、产物清单

```
verify/2026-12-20-final/mutation-23/
├── ledger.md                  # 本台账
├── inputs-23.json             # canonical 冻结文件 23 只拷贝（groups+mutants 全字段）
├── run-m23.py                 # phase1 执行器（21 只 + 2 broken）
├── run-m23-phase2.py          # phase2 修复执行器（fsx-02/viewb-02）
├── run-m23-phase3.py          # phase3 电池 + E2E 执行器
├── summary.json               # 23 只逐只判决与 run 明细（phase1+2 合并）
├── phase3.json                # 电池与 E2E 结果
├── driver.log                 # 全程时间线日志
├── work/                      # 共享隔离快照（HEAD ee078ab；target/ 构建缓存已清，复跑自动重编）
├── e2e/{M-skel-lint-02,M-fsx-02,M-logfac-02}/   # 全新快照（target/ 缓存已清）+ reproduce-red.log(.rc)
└── manual/
    ├── <id>/red-<filter>.log(.rc) [+ green-<filter>.log(.rc)]   # phase1 逐只证据
    ├── <id>/battery-*.log(.rc)                                    # 等价变异全目标电池（json-01/rread-02）
    └── PHASE2/{red,green}-*.log(.rc)                              # fsx-02/viewb-02 有效证据
```

## 八、审计复核修正（2026-12-21）

- **反驳成立（审计方 #335 12-21 12:36）**：§三.2 原等价证明遗漏 `scan` 的前置校验顺序——`bytes.len() < HEADER_LEN → Truncated`、`magic → BadMagic`、`major → UnsupportedVersion`、`flags → Malformed` 全部位于 `scan` 的 odd 序列闸（read.rs:388-391）**之前**。M-rread-02 剥除的是入口循环闸 `if before % 2 != 0 { continue; }`（read.rs:289-291）：原实现 odd 时 continue 不进 scan，耗尽后 `last_seen` odd ⇒ `WriterInProgress{sequence}`；变异版（闸改 `if false`）odd 时进入 `scan`，对损坏背衬（短于 HEADER_LEN / magic 畸形）返回 `Truncated` / `BadMagic`。「odd 原子序列 + 损坏背衬」在 seqlock 写事务进行中真实存在 ⇒ 判别路径存在，等价证明不成立。
- **Step1 定向行为测试**（tracked，主树 `skeleton-infra/tests/view_region_wire.rs:528-554`，与登记杀手同目标同 face `view,runtime`）：`lock_free_reader_reports_writer_in_progress_before_scan_structure_errors`，两场景均断言 `WriterInProgress{INITIAL_SEQ+1}`：① odd 原子序列 + truncated 背衬（`vec![0u8; HEADER_LEN/2]`）；② odd + bad-magic 背衬（`vec![0xABu8; HEADER_LEN]`）。夹具复用本目标既有 `SplitBacking`（字节镜像与原子序列解耦）。
- **Step2 红绿日志**（`e2e/M-rread-02/`，与既有 E2E 日志同位；LF 归一）：
  - 绿相（HEAD 原实现，rc=0）：`green-lock_free_reader_reports_writer_in_progress_before_scan_structure_errors.log(.rc)`——`1 passed; 0 failed; 20 filtered out`，两场景均 `WriterInProgress`；
  - 红相（入口闸临时改 `if false`，rc=101）：`red-lock_free_reader_reports_writer_in_progress_before_scan_structure_errors.log(.rc)`——FAILED 于 view_region_wire.rs:541，`region truncated: need 32, got 16`（变异版返回 Truncated，审计预测的判别路径被行为证实）。跑完 `serena undo` 还原主树，`git diff` 对 read.rs 零残留（锚 `if before % 2 != 0 {` 复位 :289）。
- **Step3/4 裁决与口径**：M-rread-02 改判 **killed-by-new-test**（本文件 §一/§二行 22/§三.2 同步）；summary.json 同步（verdict=killed-by-new-test + 定向测试红/绿 run 记录）。**M1 最终结论 = 21 killed + 1 equivalent（M-json-01）+ 1 killed-by-new-test（M-rread-02）**。PM 交付帖的「20 假 survived + 2 等价 + 1 忠实执行」是复核阶段的过程口径：20 只错过滤器、2 只杀手集不完整当场翻案为 killed，M-json-01 忠实执行维持等价，M-rread-02 当时判等价、本日经定向测试改判 killed——台账本节为最终口径。
- **归档件变更**：新增 `e2e/M-rread-02/` 4 件（LF）；ledger.md、summary.json 修改；`SHA256SUMS` 按包根相对路径排序、自排除口径重算。MANIFEST.md 为原始打包记录未改动（其「生成命令」节描述 2026-12-20 原始打包，不覆盖本修正）。
