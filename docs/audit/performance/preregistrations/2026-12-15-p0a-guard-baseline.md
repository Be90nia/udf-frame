# 预注册：P0-A 四组守护配对 + 首轮基线（G01/G03/G40/G41）

- 单 ID：2026-12-15-p0a-guard-baseline
- 日期：2026-12-15（采集前落定，模板 §0：先固定后采集）
- OLD SHA：`41b02ce4a1d1`；NEW SHA：`aa10063c43`（全量 diff = benches-only + docs/.gitignore，`git diff --stat 41b02ce..aa10063` 采集前复核）
- 关联：#276 P0-A；G06 首单（journal/41b02ce4a1d1_ef0125fb7725/）先例
- 测量层：infra（G01/G03）+ infra_observability/infra_allocs（G40/G41），纯计时臂 + allocs 计量臂分离（m276 口径）

## P-01..P-16 字段速览

- workload：见下方臂表（全部已在 main=NEW 落地， ArmsG01G03 618e301 + ArmsG40G41 aa10063）
- OS/CPU/Rust/allocator：Windows 11 x64 / 本机 CPU / +1.96.0 pinned / 系统分配器（计时臂）；CountingAllocator（计量臂）
- features：计时 infra=七并集；obs=runtime,log-fs,log,tracing；allocs=八并集（required-features 原文）
- 主指标：log(NEW/OLD) paired median（>0=NEW 劣化）；MDE：CPU 臂 10%、IO 臂 15%（沿 G06 实证分档）
- 采样：守护臂 10 pair；新臂首轮基线（descriptive，无 OLD 数据，不做判定只登记）
- 顺序：ABBA 轮换 + 每 pair 起止互斥检查（runbook 步 3）；CRITERION_HOME 逐 run 隔离
- 落盘：`docs/audit/performance/<组>/<old12>_<new12>/`（七件套契约同 G06；raw 不入库）

## 守护臂表（OLD↔NEW 同名臂，逐位/统计判定）

| 组 | 臂 | OLD 落点 | MDE | 备注 |
|---|---|---|---|---|
| G01 | g01_layer_boundary/contract/reduce_only_beat | infra.rs（41b02ce 同名） | 10% | 裸 reduce 未改 |
| G01 | g01_layer_boundary/infra/dispatch_beat | 同上 | 10% | dispatch 未改 |
| G03 | fxscope_spawn_gradient/spawn_join_n1/n2/n4 | 41b02ce 同名（4275+） | 10% | 逻辑未改，N=16 为 NEW 新增不参判定 |
| G40 | observability_log/filesink_write_line_128b | 41b02ce 同名 | 15% | **0700 修复改了建根方式**（create_dir_all→FileSink 自建）——预期中性：ROOT 权限位不进写路径；若红先归因建根差再判 |
| G40 | mask_secrets 两臂 | 同名 | 10% | 纯函数未改 |
| G41 | emit_unregistered_channel / emit_filtered_debug | 同名 | 10% | 未改 |
| allocs | log_alloc_accounting 3 既有臂（allocs/op） | 41b02ce 同名 | 逐位相等 | G06 C4 同款金丝雀 |

## 新臂首轮基线（descriptive，登记不判定）

- G01：contract|infra × small/large（4 臂，618e301）
- G03：spawn_join_n16（618e301）
- G40：4kib / sustained_8k / 128b_t4 / rotation_retention_64stale（aa10063）
- G41：full_fanout_3sinks / noop_sink_t4 / soft_fail_steady_128b（aa10063）
- allocs：emit_unregistered_channel allocs 维 + journal_alloc_accounting 9 臂（G06 已采，本单不重复）

## 判定规则（照模板 §2）

1. CI 跨 0 或未达 MDE ⇒ INCONCLUSIVE（守护比较用等价带：CI ⊆ ±MDE 带 = NO-CHANGE）
2. 显著但低于 MDE ⇒ 不得升分
3. >15% 回退 ⇒ 归因复测；IO/盘漂移哨兵沿用（pair 时长漂移 >15% ⇒ INCONCLUSIVE）
4. 新臂只登记不判定；rotation/soft_fail 断言（pruned==64 / reports==1）为臂内正确性闸

## 采集前门

- [ ] `git diff --stat 41b02ce..aa10063` 全部落在 benches/ + docs/ + .gitignore（无 src/）
- [ ] 双侧隔离 checkout + 独立 target；三套 feature 集与 required-features 原文一致
- [ ] 解析器用真实输出验证条目数断言（stderr 合看——runbook 坑 1）
- [ ] 本单 SHA256 入 manifest
