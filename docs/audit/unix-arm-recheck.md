# unix 实弹臂复认台账（#267 批次 E 1/2）

> 日期：2026-12-14。性质：文献型归档——不跑本机 unix 面（本机 Windows 不可证），全部结论以 CI 三平台 run 日志逐测名为锚。
> 输入：`docs/audit/seven-dim-gap-index.md` 批次 E 行（§3 表 + §3 依赖约束第 6 条）标「unix 臂归 CI」的格；仓库全量 `cfg(unix)/cfg(not(windows))/cfg(target_os=…)` 测试清单盘点。
> 方法：`gh run view <run> --job <job> --log` 取原始测试 harness 输出，逐测名 grep `test <name> ... ok`。每条证据 = run ID + job ID + 测名 + 原始行。
> 边界：只复认既有 unix 臂的执行证据；不改代码、不改其它文档；禁 commit/push。

## 0. 权威证据源

| 项 | 值 |
|---|---|
| 权威 run | **49196721226**（head `12d72b9e`，push main，2026-12-14T02:11Z，conclusion=**success**，24 jobs 全绿） |
| ubuntu job | `fmt / test / bench / clippy (ubuntu-latest)`，job ID **151344343354**（原始日志 808 KB，行号下记 U:NNNN） |
| macos job | `fmt / test / bench / clippy (macos-latest)`，job ID **151344343152**（原始日志 630 KB，行号下记 M:NNNN） |
| 复取命令 | `gh run view 49196721226 --job 151344343354 --log`（macos 同法换 job ID） |
| 步骤→目标映射 | U:773/M:776 起=`Test std-ext`；U:1456/M:1459 起=`Test std-ext (all features)`；U:2214/M:2228 起=`Test skeleton-infra (all features)` lib 单测；U:2406 起=infra 集成测试序列；U:4639/M:4133 起=`Test skeleton-infra (release gates)`（`target/release/deps/log_file`） |
| 归档佐证 | `verify/2026-12-13-wave2/ci-run-*.log`（8 份 `gh run watch` 步级归档，含 49192371623=success@`7d736275` 等，均为 main 绿 run；watch 快照只有步级粒度，逐测名证据以本台账 raw 日志为准） |
| 判读规则 | `test <name> ... ok` 行 = 该测在该平台真实执行且通过。同名双臂（`#[cfg(unix)]`/`#[cfg(windows)]` 互斥同名测）在对应平台日志出现即该臂证据。「已验」= ubuntu+macos 双面逐测名 ok；仅单面出现 = 单面已验并标注。 |

## 1. 缺口索引 unix 臂格清单（批次 E 范围）

缺口索引标「unix 臂/归 CI」的格：**G21 Corr**（symlink/权限 3 测「unix 臂 CI 绿」）、**G21 Test**（45+ 测含 unix 臂）、**G37 Corr**（「unix/mac 真平台臂归 CI」）、**G37 Test**（「unix 实弹臂（本机不可证，CI 权威闸）」）、**G40 Test**（「2 文件 unix 门控归 CI」）、**G54 Test**（「unix 臂归 CI」）。另：派单重点点了 async_notify unix 分支——盘点证实**该项不存在**（§4）。

## 2. 逐格复认表

三态：**已验**（双面逐测名 ok）/ **部分验** / **无证据**。

### G21 文件系统（std-ext）— Corr 7 / Test 8

| unix 臂测试 | 文件 | ubuntu | macos | 结论 |
|---|---|---|---|---|
| copy_preserve_keeps_dangling_link_on_unix | tests/fsx.rs | U:1030,1723 ok | M:1035,1730 ok | 已验 |
| atomic_preserve_existing_rejects_non_file_destination（symlink 目标臂） | tests/fsx.rs | U:1012,1704 ok | M:1017,1708 ok | 已验 |
| create_new_collision_with_symlink_touches_nothing（预置临时名符号链接不穿透不误删） | src/fsx/atomic.rs 单测 | U:773,1456 ok | M:776,1459 ok | 已验 |
| copy_partial_failure_reports_processed_counts（unix 臂=chmod 000 触发） | tests/fsx.rs | U:1029,1721 ok | M:1036,1729 ok | 已验（windows 同名臂另在 windows job） |
| rm_all_readonly_dir_surfaces_error_no_silent_chmod | tests/fsx.rs | U:1038,1737 ok | M:1042,1740 ok | 已验 |
| temp_dir_drop_failure_records_and_leaves（unix 臂） | tests/fsx.rs | U:1042,1741 ok | M:1746-1748 ok | 已验 |
| temp_dir_is_private_0700_on_unix | tests/fsx.rs | U:1044,1744 ok | M:1048,1748 ok | 已验 |
| atomic_private_keeps_group_and_other_bits_zero | tests/fsx.rs | U:1015,1707 ok | M:1018,1710 ok | 已验 |
| atomic_preserve_existing_keeps_target_mode | tests/fsx.rs | U:1013,1705 ok | M:1015,1709 ok | 已验 |
| atomic_preserve_existing_missing_target_falls_back_to_inherit | tests/fsx.rs | U:1014,1706 ok | M:1016,1707 ok | 已验 |
| atomic_and_tempdir_modes_under_umask_000（子进程自重跑，umask 000 下 0600/0700） | tests/fsx.rs | U:1022,1715 ok | M:1022,1715 ok | 已验 |
| copy_partial_failure_emits_warn_with_copied_count（log_embed 模块） | tests/fsx.rs | U:1728 ok | M:1733 ok | 已验 |
| copy_partial_failure_survives_panicking_subscriber（unix 臂，log_embed 模块） | tests/fsx.rs | U:1729 ok | M:1734 ok | 已验 |
| fsx_copy_partial_failure_warns（log-embed 门控文件） | tests/log_embed.rs | U:1835 ok | M:1837 ok | 已验 |
| xdg_unix_alloc_anchors_match_doc（CI ubuntu/mac 实测校准的分配锚） | tests/paths_alloc.rs | U:1114,1867 ok | M:1116,1870 ok | 已验 |
| xdg_trio_reads_real_vars / xdg_trio_unset_defaults_from_home | tests/paths_xdg.rs | U:1131-1132,1882-1884 ok | M:1133,1136,1886,1888 ok | 已验 |
| paths::tests::case_insensitive_distinct_invalid_utf8_not_equal | src/paths.rs 单测 | U:835,1518 ok | M:837,1523 ok | 已验 |
| paths::tests::xdg_matrix::\*（8 测，not(windows) 门控模块，含 xdg_non_utf8_value_lossless） | src/paths.rs 单测 | U:860-867,1542-1549 ok | M:863-865,1549-1551 ok | 已验 |

**格结论**：G21 Corr「symlink/权限 3 测（unix 臂 CI 绿）」注记成立——实际 unix 臂 ≈18 测（超过所述 3 测），ubuntu+macos 双面全绿，**已验**。G21 Test「45+ 测含 unix 臂」的 unix 臂面，**已验**。本机 Windows 永远编不到/跑不到的 unix 臂已在 CI 权威闸闭环；剩余缺口（跨平台矩阵+故障注入扩展、变异）与本复认无关，维持索引原判。

### G37 JSONL 账本（infra）— Corr 9 / Test 8【journal fsync 臂】

| unix 臂测试 | 文件 | ubuntu | macos | 结论 |
|---|---|---|---|---|
| journal::tests::j246_create_fault_matrix_every_boundary_cleans_up（5 注入点全谱：create-open/write/flush/sync/publish-link） | src/journal.rs 单测 | U:2214 ok | M:2228 ok | 已验（跨平台主矩阵） |
| journal::tests::j246_publish_dir_sync_failure_leaves_no_artifact（**unix 非 mac 独占臂**：`sync_parent_dir` 注入点 `publish-sync-dir` 仅 cfg(all(unix, not(macos)) 存在） | src/journal.rs 单测 | U:2216 ok | **macos 无此测**（cfg 编除，by design：macOS `fsync(目录)` 无 POSIX 保证，弱保证直通，M:2228 起同模块无该名） | ubuntu 已验；macos/windows 面 N/A（设计如此，无证据缺口） |
| new_journal_is_private_under_permissive_umask（umask 000 下账本 0600） | tests/journal_hardening.rs `mod unix_umask` | U:3047 ok | M:3048 ok | 已验 |
| open_rejects_group_readable_existing_journal | tests/journal_hardening.rs | U:3043 ok | M:3045 ok | 已验 |
| jr246_\* 10 测（recovery_end_to_end / repeated_idempotent / replay_never_observes_unflushed / complete_malformed / invalid_utf8 / oversized / limit_arithmetic / empty_header_only / publish_leaves_no_temp_orphan / publish_leaves_no_temp_orphan 之外的恢复面；夹具经 unix write_private 0600 走 `check_private` 真 arm） | tests/journal_recovery.rs | U:3085-3093 全 ok | M:3087-3095 全 ok | 已验 |
| journal_hardening 主矩阵（record_limit/oversized/tag/replay/open_requires_newline/create_preserves） | tests/journal_hardening.rs | U:3044-3055 ok | M:3046-3054 ok | 已验 |

**格结论**：G37 Corr「10 需跨平台实弹注入全谱（unix/mac 真平台臂归 CI）」与 G37 Test「10 需 unix 实弹臂（CI 权威闸）」——unix 面（ubuntu：真目录 sync 注入臂+隐私校验真 arm）与 mac 面（弱保证直通分支下全矩阵绿）双面**已验**。fsync 臂的**可执行故障注入**仅 ubuntu 有（macos 无注入面=设计文档已声明，非证据缺口）；「缺磁盘满/权限突变中途态扩展注入」维持索引原判，不因本复认消解。

### G40 日志落盘面（infra）— Test 8

| unix 臂测试 | 文件 | ubuntu | macos | 结论 |
|---|---|---|---|---|
| new_root_and_day_file_are_private_under_permissive_umask（umask 000 下根 0700/当日件 0600） | tests/log_private_permissions.rs（整文件 cfg(log-fs, unix)） | U:3188 ok | M:3184 ok | 已验 |
| existing_group_readable_root_rejected_without_chmod | 同上 | U:3185 ok | M:3185 ok | 已验 |
| existing_group_readable_day_file_rejected_before_any_byte | 同上 | U:3186 ok | M:3187 ok | 已验 |
| **preset_symlink_at_day_file_refused_by_private_check（预置符号链接穿透后被私有校验拒：零字节落盘、目标不污染）** | 同上 | U:3184 ok | M:3189 ok | 已验 |
| init_failure_preserves_preexisting_roots_and_reclaims_created_one（经 unix private_dir 0700 helper 走真实权限面） | tests/log_root_ownership.rs | U:3234 ok | M:3236 ok | 已验 |
| release_resolver_roots_at_mock_home_never_manifest（release 门控，unix 臂） | tests/log_file.rs | U:4643 ok（release 步 U:4639 起） | M:4133 ok | 已验 |
| **relative_home_anchor_is_typed_error（#179 条 4：release 相对 $HOME ⇒ typed Err）** | tests/log_resolver_home.rs（整文件 cfg(log-fs, not(debug_assertions))） | **无 ok 行**——debug 步 U:3213 只 `Running`（0 tests，门控编译为空）；release 步只选 `--test log_file`，本目标从未被选择 | 同（M:3212 Running 0 tests） | **无证据：CI 从未执行** |

**格结论**：G40 Test「29 测（2 文件 unix 门控归 CI）」——**部分验**。log_private_permissions（含 symlink 预置重点项）、log_root_ownership、log_file release unix 臂全部双面已验；但 `tests/log_resolver_home.rs` 的 `relative_home_anchor_is_typed_error` 是**CI 盲区**：debug 面文件门控 `not(debug_assertions)` 恒假（目标 0 tests），唯一 release 步 `cargo test --release --features log --test log_file` 只选择 log_file 目标，且 `--features log` 也不满足该文件的 log-fs 门。
**需补 CI 轮次**：release 步扩为 `cargo test -p udf-skeleton-infra --release --features log,log-fs --test log_file --test log_resolver_home`（一行 ci.yml 改动；三平台自动全跑）。补跑后本格可翻「已验」。

### G54 配置文件读写（infra）— Test 9【config permissions unix 臂】

| unix 臂测试 | 文件 | ubuntu | macos | 结论 |
|---|---|---|---|---|
| new_config_files_are_private | tests/config_permissions.rs（整文件 cfg(config-json, unix)） | U:2751 ok | M:2754 ok | 已验 |
| new_config_files_are_private_under_permissive_umask（umask 000 下仍 0600） | 同上 | U:2750 ok | M:2752 ok | 已验 |
| replacing_private_file_keeps_it_private | 同上 | U:2754 ok | M:2756 ok | 已验 |
| replacing_group_readable_file_narrows_to_private | 同上 | U:2752 ok | M:2755 ok | 已验 |
| replace_publishes_new_value_and_leaves_no_old_bytes（短→长/长→短原子替换） | 同上 | U:2753 ok | M:2753 ok | 已验 |

**格结论**：G54 Test「26 测…（unix 臂归 CI）」的 unix 权限臂 5/5 双面**已验**（与 fsx atomic_private/preserve 系列互为上下层证据）。索引维持的缺口（save 中途失败注入、变异）与本复认无关。

### 补充盘点（索引未标 unix 臂但盘点中发现的 unix 门控面）

| 测试 | 文件 | 证据 | 结论 |
|---|---|---|---|
| config::tests::stdenv_non_unicode_is_not_missing（unix 臂：0xFF 字节 OsString ⇒ NotUnicode≠Missing） | skeleton/src/config.rs 单测 | U:387 ok / M:392 ok（`Test skeleton` 步） | 已验。G09 索引格写「缺 OsString 保真平台实弹向量（Windows 非 UTF-8 env）」——unix 臂其实已在 CI 绿；真缺的是 **windows 臂**（同名测 `#[cfg(windows)]` 只在 windows job 执行，属批次 E 另一切片「Windows 实弹」范围，不在此裁决） |
| examples（paths_multidim.rs `#[cfg(not(windows))]` 臂等） | examples/ | CI `cargo test` 只**构建** example 不执行 ⇒ 无运行时证据可言 | 不适用（设计如此，非缺口） |

## 3. 无证据格汇总（需何种 CI 轮次补验）

| 格/测试 | 缺口性质 | 补验轮次 |
|---|---|---|
| G40 面的 `log_resolver_home.rs::relative_home_anchor_is_typed_error` | release-only 测试文件没有任何 CI 步选择该目标（debug 空 target；release 步只跑 `--test log_file` 且 feature 集不含 log-fs） | 任一下次 CI 改动时把 release 步扩为 `--features log,log-fs --test log_file --test log_resolver_home` 即一次补齐，三平台顺带全跑；无需专门轮次 |

其余全部格=已验或 N/A-by-design（j246 macos 注入面、examples），无第三类。

## 4. 派单重点项澄清：async_notify「unix 分支」不存在

- `skeleton-infra/tests/async_notify.rs` 全文件**零 cfg(unix)/signal/libc**（仅 `#![cfg(feature = "runtime")]`）。
- 实现面 `skeleton-infra/src/runtime/`（notify.rs 等）**零 cfg(unix)**；ADR-0008 的「signal」是**状态水位信号**（版本号），非 OS 信号，纯 std 无平台分支。
- CI 证据：10 测在 ubuntu（U:2409-2420 ok）与 macos（M:2419 等 ok）双面绿，windows job 同绿（job conclusion success）。
- 裁决：G13/G47 通知域**没有 unix 臂格**；本项不产生台账行，索引/后续派单不应把 async_notify 列入 unix 臂批次。

## 5. Side-effects

- 新建本文件 `docs/audit/unix-arm-recheck.md`（唯一新文件，契约内）。
- 临时产物：`%TEMP%/batchE/ubuntu-main.log`、`%TEMP%/batchE/macos-main.log`（gh 原始日志抓取缓存，系统 TEMP，不入仓；复核命令见 §0）。
- 未 commit/push；未改任何代码、测试、CI 或其它文档。
- 本机验证面：无（Windows 本机不可证 unix 臂，遵守「CI 权威」口径）。
