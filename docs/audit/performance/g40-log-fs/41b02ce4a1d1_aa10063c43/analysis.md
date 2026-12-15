# G40 P0-A 守护配对 + 首轮基线分析（41b02ce4a1d1 → aa10063c43）

符号约定（模板 §2.1 复述）：延迟 = log(NEW/OLD)，**>0 = NEW 侧劣化**。MDE_log：ln(1.10)=0.0953（CPU 臂 10%）、ln(1.15)=0.1398（IO 臂 15%）。Bootstrap：percentile 10000 次，种子 20261215（每比较独立实例化）。守护比较等价带判定：CI ⊆ ±MDE_log ⇒ NO-CHANGE；CI 越出带：|median| < MDE_log ⇒ INCONCLUSIVE(sub-MDE)（不得升分）；|median| ≥ MDE_log 或回退 >15% ⇒ UNEXPECTED-CHANGE（归因复测，新建修订版预注册单，禁就地改单）。IO 漂移哨兵（逐臂首 5 pair vs 末 5 pair 中位漂移，两侧取大）>15% ⇒ INCONCLUSIVE(IO-drift)，置于判定序最前。

预注册单：`docs/audit/performance/preregistrations/2026-12-15-p0a-guard-baseline.md`（SHA256 见 manifest.preregistration）；会话 S-20261215T112908，10 pair ABBA（2026-12-15T11:29:08 起）+ 基线三组 NEW 单跑；轮换与互斥记录见 `verify/2026-12-15-p0a/logs/`（rotation-log.csv）。

## G40 守护判定（3 臂，双侧同名 OLD↔NEW）

| 臂 | MDE | paired median log(NEW/OLD) | IQR | MAD | 95% CI（log） | OLD 中位 | NEW 中位 | 会话漂移 | 判定 |
|---|---|---|---|---|---|---|---|---|---|
| observability_log/filesink_write_line_128b | 15% | -0.0090 | 0.0173 | 0.0094 | [-0.0170, -0.0005] | 1.680 us | 1.664 us | 2.2% | NO-CHANGE |
| observability_log/mask_secrets_8_rules_hit_128b | 10% | -0.0068 | 0.0201 | 0.0099 | [-0.0160, -0.0019] | 198.5 ns | 197.6 ns | N/A(CPU) | NO-CHANGE |
| observability_log/mask_secrets_passthrough_128b | 10% | +0.1500 | 0.0218 | 0.0115 | [+0.1429, +0.1623] | 176.2 ns | 203.7 ns | N/A(CPU) | UNEXPECTED-CHANGE |

> **判定序调和注**（模板 §2.3）：无变化守护比较等价带判定优先——CI 完整落在 ±MDE_log 带内即 NO-CHANGE（带内跨 0 是守护的正常形态，不适用「跨 0 ⇒ INCONCLUSIVE」）；CI 越出带时按规则 1 明文分派——|median| < MDE_log ⇒ INCONCLUSIVE(sub-MDE)，|median| ≥ MDE_log 或 >15% 回退 ⇒ UNEXPECTED-CHANGE/归因复测。IO 臂漂移哨兵无条件置于最前。

> **0700 建根差条款**（预注册臂表备注）：filesink_write_line_128b OLD 侧 create_dir_all 预建根 + FileSink::new；NEW 侧 FileSink::new 自建根（0700）。ROOT 权限位不进写路径（写面 = 既有打开句柄），预期中性；本会话该臂判定：NO-CHANGE，未触发归因条款。

判定行：G40 守护 = **UNEXPECTED-CHANGE**（UNEXPECTED 臂：observability_log/mask_secrets_passthrough_128b）。符号约定：log(NEW/OLD)>0 = NEW 劣化。

### UNEXPECTED-CHANGE 归因记录（本单证据面；复测须新建修订版预注册单，runbook 步骤 6，分数变动归 PM）

**observability_log/mask_secrets_passthrough_128b**：paired median log(NEW/OLD) = +0.1500 （+16.2%），95% CI [+0.1429, +0.1623]，MAD 0.0115——越出等价带且 |median| ≥ MDE_log。

- 逐 pair 中位（OLD）：177.1, 173.8, 178.5, 176.0, 176.4, 173.3, 176.7, 175.0, 175.1, 177.8 ns（会话内波动 ≤3.0%）；逐 pair 中位（NEW）：203.3, 206.5, 203.3, 202.9, 204.1, 203.0, 203.0, 204.1, 206.1, 212.9 ns（≤5.0%）——两侧各自稳定、台阶式系统位移，非会话漂移。
- 同源码证据：`git diff 41b02ce..aa10063` 无 src/（唯一改动 = benches/docs/.gitignore + Cargo.toml bench target required-features）；该臂 bench 体两侧逐字相同（OLD :293-296 / NEW :307-310）。
- 归因候选（按本单证据排序）：①**同源码不同二进制的 codegen/布局位移**——NEW 侧 bench TU 新增 ≈300 行（g40g41 臂装置），LLVM 对最小热循环（空表透传 ≈176ns）的对齐/内联决策位移；旁证：同函数 8-rule 命中路径（mask_secrets_8_rules_hit_128b，长循环）NO-CHANGE（-0.7%，带内），位移只打在最小的路径上；②分配面无差（C4 金丝雀 mask 臂 allocs/op 逐位相等）——排除数据结构变化。
- 处置：UNEXPECTED-CHANGE 如实登记；归因复测须新建修订版预注册单（禁就地改单）；执行代理不动 scorecard。

## G40 新臂首轮基线登记（descriptive，不判定）

| 臂 | 采样数 | 中位 | mean | MAD | p50 | p95 | p99 | 吞吐 | iter_kind |
|---|---|---|---|---|---|---|---|---|---|
| observability_log/emit_sink_overloaded_sustained_8k | 20 | 2.746 us | 2.756 us | 16.5 ns | 2.746 us | 2.827 us | 2.829 us | 2983737508.5 B/s | iter |
| observability_log/filesink_rotation_retention_64stale | 20 | 13.788 ms | 14.665 ms | 429.435 us | 13.788 ms | 18.875 ms | 20.173 ms | 72.5 elem/s | iter_custom |
| observability_log/filesink_write_line_128b_t4 | 20 | 927.466 us | 999.100 us | 16.824 us | 927.466 us | 1.117 ms | 2.062 ms | 276020.8 elem/s | iter |
| observability_log/filesink_write_line_4kib | 20 | 4.770 us | 5.136 us | 776.3 ns | 4.770 us | 5.964 us | 11.114 us | 858717001.3 B/s | iter |

> 臂内正确性闸（bench 源内 assert，采集全程 rc==0 = 通过）：observability_log/filesink_rotation_retention_64stale（pruned==64）。

## C4 计量金丝雀（log_alloc_accounting 3 既有臂 + config 4 臂副证，逐位相等）

| 臂 | OLD per-op（3 轮） | NEW per-op（2 轮） | 逐位相等 |
|---|---|---|---|
| config_alloc_accounting/load_json_2048keys | [2747, 2747, 2747] | [2747, 2747] | ✓ |
| config_alloc_accounting/load_toml_512keys | [696, 696, 696] | [696, 696] | ✓ |
| config_alloc_accounting/merge_deep_8layer_x2 | [458, 458, 458] | [458, 458] | ✓ |
| config_alloc_accounting/save_json_atomic_2048keys | [2262, 2262, 2262] | [2262, 2262] | ✓ |
| log_alloc_accounting/emit_noop_sink | [0, 0, 0] | [0, 0] | ✓ |
| log_alloc_accounting/filesink_write_line_128b | [0, 0, 0] | [0, 0] | ✓ |
| log_alloc_accounting/mask_secrets_8_rules_hit_128b | [3, 3, 3] | [3, 3] | ✓ |

判定行：C4 = **NO-CHANGE-CONFIRMED**（金丝雀全部逐位相等——分配 profile 无变化，隔离成立）。计量面读数禁作延迟结论（计时/计量分离铁律）。journal_alloc_accounting 9 臂由 G06 单承载（journal/41b02ce4a1d1_ef0125fb7725），本单不重复登记（预注册明确）。

## 判定汇总

| 比较 | 判定 |
|---|---|
| guard filesink_write_line_128b | NO-CHANGE |
| guard mask_secrets_8_rules_hit_128b | NO-CHANGE |
| guard mask_secrets_passthrough_128b | UNEXPECTED-CHANGE |
| C4 canary | NO-CHANGE-CONFIRMED |
| baseline | 登记不判定（descriptive） |
