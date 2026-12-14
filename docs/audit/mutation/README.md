# Mutation audit（gh-270 / bd udf-frame-t4sv）

`#260` 的变异测试报告从 gitignored `verify/` 转正入库：tracked 工件 = 本目录的
`mutants.json`（清单）、`report-2026-12-13.md`（人类可读报告）、`results.json`
（报告的 machine-readable 镜像）、`patches/`（三只 survivor 的 kill-patch 快照，
对应评审期 PR #263/#264/#265）、以及 `scripts/mutation-runner.sh`（可复现 runner）。

## 工具版本（全部钉死）

| 项 | 值 |
|---|---|
| mutation 引擎 | `scripts/mutation-runner.sh` **v2.0.0**（git-archive 隔离副本 + 精确文本单点变异；非 cargo-mutants；v1 kill-patch 与 v2 `--direct` 双模式，见下） |
| Rust toolchain | **1.96.0**（本地经 `cargo +1.96.0`；CI job 用 dtolnay/rust-toolchain@1.96.0） |
| 依赖版本 | 随基线 `Cargo.lock`（`git archive` 快照自带） |
| 运行依赖 | bash、git、GNU timeout、python3（Windows 本机 = git-bash + 系统 python） |

## 测试面（target / features / timeout）

| 组 | package | features | 测试目标 | timeout |
|---|---|---|---|---|
| journal | udf-skeleton-infra | journal | `--lib --test journal_recovery --test journal_hardening` | 900s |
| fx | udf-skeleton-infra | tokio | `--test fx_close_order --test fx_cancel_and_shutdown_owner --test fx_lifecycle --test fx_self_shutdown` | 900s |
| cache | udf-std-ext | （无） | `--lib --test cache_hash_reentrant --test cache --test cache_clone_outside_lock --test cache_drop_outside_lock` | 900s |
| scheduler | udf-std-ext | （无） | `--lib --test scheduler_tombstone_bound --test scheduler` | 900s |

## exclude / allowlist 口径

- **allowlist = `mutants.json` 的 9 个变异点**（#260 的三个目标状态机 + 相邻高价值
  面）。targeted 口径：每变异精确文本锚、恰命中一次，不漫射全代码库。
- **exclude = 其余全部源码**（未列入清单即不变异）。G01–G54 全量漫射矩阵不在本
  工件范围（issue 第 7 条允许两档制；本仓取「runner+九变异矩阵」档，漫射矩阵
  由 cargo-mutants 类工具后续另立票实施）。
- 等价/不可达变异：本报告**零**（三只 survivor 均为非等价变异，逐条有盲区定位
  与非等价性论证，见报告「存活变异人工裁决」）。

## 复现命令（新环境）

```bash
bash scripts/mutation-runner.sh --help          # 用法
bash scripts/mutation-runner.sh --list          # 清单一览（不构建）
bash scripts/mutation-runner.sh --dry-run       # 预检：锚唯一性 + kill_patch 可应用性（秒级）
bash scripts/mutation-runner.sh --all           # 全 9 变异矩阵（串行，冷构建约几分钟）
bash scripts/mutation-runner.sh --group journal # 按功能组
bash scripts/mutation-runner.sh --only M-journal-03   # 单变异端到端
bash scripts/mutation-runner.sh --baseline journal    # 组基线（原码绿对照）
bash scripts/mutation-runner.sh --direct --only M-fx-03   # v2 无补丁直杀（补测已合入 HEAD 后用）
MUTATION_MANIFEST=<副本路径> bash scripts/mutation-runner.sh --direct --only M-journal-03  # 清单漂移时的临时修正清单（见 v2 节）
```

- 默认在 `--base HEAD` 上跑；复现历史报告用 `--base <sha>`（2026-12-13 报告的
  矩阵基线 = `b98a741`，survivor 验证跑 = `60ed9b5`）。
- runner 写入 `verify/mutation-work/`（gitignored）：`logs/<id>-{red,green}.log`、
  `results.json`、`entries/`。**主树零改动**（每变异新鲜 `git archive` 解压 +
  变异 + 测试 + 还原复跑，构建走共享独立 `CARGO_TARGET_DIR`，串行低 IO）。
- `--emit <PATH>` 把本次运行 JSON 另存一份（如归档到本目录时使用）。
- `--keep-work` 保留隔离副本与构建 target（默认收口清副本、留日志与结果）。

## v2 `--direct`（无补丁直杀）与 v1 kill-patch 的取舍

- **v1 kill-patch（默认）**：变异在 main 测试网下存活、靠未合入的补测杀时用。
  补测一经合入 main，补丁 `git apply` 必然失败（已应用）→ 该协议对该变异失效。
- **v2 `--direct`**：补测已合入 HEAD 后用。绿对照先行（fresh archive 副本 +
  原码同命令，必须绿，否则报协议错）→ fresh 副本应用 old→new 单点变异 →
  cd 进副本跑 HEAD 既有测试网（清单 `test_args_override` 可选收窄）→
  rc≠0=killed / rc=0=survived。kill_patch 块被忽略，锚一律取清单 old/new。
- **共同硬纪律（v2.0.0 起机器闸化）**：每次构建后日志必须 grep 到
  `Compiling <pkg> v`，缺失 = 指纹缓存空过（cargo 跳过重编译、跑的是旧二进制）
  → FAIL 该次运行。这是 manual-kill 复验「两轮空过」教训的固化（v1 三相与
  baseline 同样过闸；v2.0.0 同时给 baseline 补了 touch，堵住同一空过面）。
- **清单漂移**：源码重构后清单 old 锚可能失配（2026-12-14 实例：M-journal-03
  的 `let barrier = …` 锚在 RecoverySyncFile 重构后命中 0 次）。锚失配时
  runner 报 `锚命中失败` 并整体 FAIL——这是特性不是缺陷。临时处置：复制
  mutants.json 到 `verify/mutation-work/`（gitignored）修正该条 old/new，经
  `MUTATION_MANIFEST` 指入跑 v2；出厂清单的锚修正须回 PM 改 `mutants.json`。

## kill-patch（三只 survivor 的红→绿验证；补测已合入 main，本节协议仅存档）

`M-journal-03` / `M-fx-03` / `M-scheduler-02` 在 main 测试网下存活（存活裁决见
报告）。`patches/pr{263,264,265}.patch` 是对应补测 PR 的快照：runner 对这三条
自动先应用补丁再变异，红相 = 补丁测试集杀死变异，绿对照 = 同树去变异（补丁保留）。
补丁合并进 main 后：从清单删除对应 `kill_patch` 块并把 `expected` 改为 `killed`，
同时删除 `patches/` 快照（否则 `git apply` 因已应用而失败）。合入后的复验直接走
上方 v2 `--direct`（2026-12-14 三只复验：M-journal-03 / M-fx-03 / M-scheduler-02
全部 killed，与 `verify/mutation-work/manual-kill-results.md` 终裁决一致）。

## CI 档位（issue 第 7 条）

`.github/workflows/ci.yml` 的 `mutation` job（`workflow_dispatch` 手动触发，
`if: github.event_name == 'workflow_dispatch'`）在 ubuntu 上跑全 9 变异矩阵并
上传日志工件。push/PR 常规闸零影响；夜间档（schedule）如需再开，给该 job 加
schedule 触发即可。

## mtime 纪律（wave2 实测坑）

`git archive` 解压产物 mtime=提交时刻；还原会使 mtime 倒退，cargo 的「mtime 变旧
=未变更」启发式会跳过重编、复跑旧二进制（J1 首跑假红根因）。runner 在变异后与
还原后均强制 `touch` 目标文件。v2.0.0 起另有 Compiling 机器闸兜底（见 v2 节），
两道闸分别堵「mtime 倒退」与「指纹恰好匹配」两类空过。
