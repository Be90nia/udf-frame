# G06 配对实验分析（41b02ce4a1d1 → ef0125fb7725）

符号约定（模板 §2.1 复述）：延迟 = log(NEW/OLD)，**>0 = NEW 侧劣化**；吞吐 = log(OLD/NEW)；C1 同 SHA A/B = log(B/A)，B=flush 侧，>0 = B 更贵。MDE_log：ln(1.10)=0.0953（CPU 面 10%）、ln(1.15)=0.1398（IO 面 15%）。Bootstrap：percentile 10000 次，种子 20261215（每比较独立实例化）。

预注册单：`docs/audit/performance/preregistrations/2026-12-14-g06-journal-flush-replay.md`（SHA256 见 manifest.preregistration）；会话 S-20261215T095322，20 pair ABBA（2026-12-15T09:53:26 起）；轮换与互斥记录见 logs/（rotation-log.csv）。

## C1 sync 屏障表征（同 SHA A/B：flush vs noflush，逐记录大小）

| 档 | paired median log(flush/noflush) | IQR | MAD | 95% CI（log） | MDE_log | 会话漂移 | 判定 |
|---|---|---|---|---|---|---|---|
| small | 7.7937 | 0.6086 | 0.1545 | [7.5473, 7.7913] | 0.1398 | 58.3% | INCONCLUSIVE(IO-drift) |
| medium | 7.6204 | 0.6075 | 0.1279 | [7.3531, 7.6069] | 0.1398 | 81.3% | INCONCLUSIVE(IO-drift) |
| large | 7.3527 | 0.6084 | 0.0570 | [7.0712, 7.3164] | 0.1398 | 86.8% | INCONCLUSIVE(IO-drift) |

屏障成本原始单位（P-12：µs/ms 单独报告，非 log 唯一呈现）：

| 档 | flush 中位 | noflush 中位 | 屏障成本（逐对差中位） |
|---|---|---|---|
| small | 2.271 ms | 932.4 ns | 2.270 ms |
| medium | 2.376 ms | 1.146 us | 2.374 ms |
| large | 2.439 ms | 1.570 us | 2.438 ms |

判定行：C1 = **INCONCLUSIVE**（逐档 IO 会话漂移超出 IO 臂 MDE 15%，触发 PM 补记 3 的 INCONCLUSIVE 处置；flush↔noflush 同 run 共模消减使比值统计本身仍紧贴预期方向——中位 ≈2000×，MAD ≤0.16 log——但协议判定以漂移规则为准，如实记录）。

> **漂移操作化注**（补记 3「pair 时长漂移超出 IO 臂 MDE（15%）」）：实现为逐臂首 5 pair 中位 vs 末 5 pair 中位的相对漂移（同侧同臂时间趋势，含 fixture 种盘噪声的墙钟口径被排除）。本会话 flush 家族臂漂移 58–87%（两侧同趋势），replay 家族 0.2–1.3%（读为主，几乎无漂移）——机械盘在持续 fsync 负载下会话内变慢 ≈2×。

## C2 replay scaling 表征（NEW 侧，纯表征无升降分判定）

- 中位：replay_1k=1.060 ms，10k=7.979 ms，100k=77.484 ms
- 10k/1k 比值中位 = 7.520（log 空间 median 2.0175, CI [2.0148, 2.0235]，IQR 0.0137）
- 100k/10k 比值中位 = 9.716（log 空间 median 2.2738, CI [2.2690, 2.2774]，IQR 0.0069）
- ±15% 带（[8.70, 11.50]）：10k/1k 带外；100k/10k 带内
- 偏离归因（线性分解）：per-record ≈ 772.3 ns，open+驱动固定开销 ≈ 287.505 us（固定开销摊薄使比值随规模趋近 10；IO 缓存效应并入残差）
- **归因验证**：线性模型 med(N)=fixed+N×per 复现比值 7.56（实测 7.52）、9.68（实测 9.72）——偏离被 open 固定开销摊薄定量解释（残差 <1%），归因成立
- 会话漂移哨兵：replay_1k 0.4%，replay_100k 0.3%

判定行：C2 = **SCALING-DEVIATION-RECORDED**（近线性表征；带外偏离已记录归因）。

## C3 OLD↔NEW 无变化守护（8 双侧共有臂，等价假设）

| 臂 | MDE | paired median log(NEW/OLD) | IQR | MAD | 95% CI（log） | OLD 中位 | NEW 中位 | 会话漂移 | 判定 |
|---|---|---|---|---|---|---|---|---|---|
| journal_append_line | 10% | +0.0285 | 0.0061 | 0.0038 | [+0.0215, +0.0383] | 906.1 ns | 932.5 ns | N/A(CPU) | NO-CHANGE |
| journal_flush_replay_recovery/append_flush_small_hot | 15% | +0.0008 | 0.1105 | 0.0561 | [-0.1417, +0.0299] | 2.346 ms | 2.271 ms | 77.5% | INCONCLUSIVE(IO-drift) |
| journal_flush_replay_recovery/append_flush_batch_100 | 15% | +0.0034 | 0.1124 | 0.0640 | [-0.1097, +0.0264] | 2.724 ms | 2.733 ms | 80.0% | INCONCLUSIVE(IO-drift) |
| journal_flush_replay_recovery/replay_1k_small_records | 15% | +0.0013 | 0.0135 | 0.0071 | [-0.0030, +0.0060] | 1.058 ms | 1.060 ms | 0.4% | NO-CHANGE |
| journal_flush_replay_recovery/replay_1k_large_records | 15% | +0.0546 | 0.0118 | 0.0067 | [+0.0490, +0.0576] | 1.442 ms | 1.518 ms | 1.3% | NO-CHANGE |
| journal_flush_replay_recovery/recovery_tail_torn_1k | 15% | +0.0010 | 0.0075 | 0.0036 | [-0.0034, +0.0041] | 1.060 ms | 1.060 ms | 0.2% | NO-CHANGE |
| journal_flush_replay_recovery/append_record_too_large_err | 10% | -0.0653 | 0.0047 | 0.0034 | [-0.1233, -0.0649] | 866.9 ns | 811.4 ns | N/A(CPU) | INCONCLUSIVE(sub-MDE) |
| journal_flush_replay_recovery/cold_create_append_flush | 15% | -0.0045 | 0.0719 | 0.0362 | [-0.0984, +0.0184] | 11.650 ms | 11.638 ms | 72.8% | INCONCLUSIVE(IO-drift) |

> **判定序调和注**（模板 §2.3 规则 1 与规则 3 在守护比较上的交叠）：C3 为无变化守护比较，等价带判定（规则 3）优先——CI 完整落在 ±MDE_log 带内即 NO-CHANGE（带内跨 0 是守护的正常形态，不适用规则 1 的「跨 0 ⇒ INCONCLUSIVE」）；CI 越出带时按规则 1 明文分派——|median| < MDE_log（统计显著但低于 MDE，不得升分）⇒ INCONCLUSIVE(sub-MDE)，|median| ≥ MDE_log 或 >15% 回退（规则 4 独立触发）⇒ UNEXPECTED-CHANGE/归因复测。IO 臂补记 3 漂移触发无条件置于最前。

判定行：C3 = **INCONCLUSIVE**（INCONCLUSIVE 臂：journal_flush_replay_recovery/append_flush_small_hot, journal_flush_replay_recovery/append_flush_batch_100, journal_flush_replay_recovery/append_record_too_large_err, journal_flush_replay_recovery/cold_create_append_flush）。符号约定：log(NEW/OLD)>0 = NEW 劣化。

## C4 计量面（金丝雀逐位相等 + journal 臂 NEW 侧表征；PM 补记 2 承载面修订）

### 金丝雀（log/config 计量臂，OLD↔NEW per-op allocs 逐位相等）

| 臂 | OLD per-op（5 轮） | NEW per-op（5 轮） | 逐位相等 |
|---|---|---|---|
| config_alloc_accounting/load_json_2048keys | [2747, 2747, 2747] | [2747, 2747] | ✓ |
| config_alloc_accounting/load_toml_512keys | [696, 696, 696] | [696, 696] | ✓ |
| config_alloc_accounting/merge_deep_8layer_x2 | [458, 458, 458] | [458, 458] | ✓ |
| config_alloc_accounting/save_json_atomic_2048keys | [2262, 2262, 2262] | [2262, 2262] | ✓ |
| log_alloc_accounting/emit_noop_sink | [0, 0, 0] | [0, 0] | ✓ |
| log_alloc_accounting/filesink_write_line_128b | [0, 0, 0] | [0, 0] | ✓ |
| log_alloc_accounting/mask_secrets_8_rules_hit_128b | [3, 3, 3] | [3, 3] | ✓ |

### journal 计量臂（NEW 侧纯表征；OLD 41b02ce 无对应组）

| 臂 | allocs/op（5 轮） | bytes/op | peak retained（5 轮，字节） |
|---|---|---|---|
| journal_alloc_accounting/append_flush_large_hot | [11, 11] | 540.0 | [238645, 238645] |
| journal_alloc_accounting/append_flush_medium_hot | [11, 11] | 92.0 | [236571, 236571] |
| journal_alloc_accounting/append_flush_small_hot | [9, 9] | 33.0 | [235395, 235395] |
| journal_alloc_accounting/append_noflush_large_hot | [11, 11] | 540.0 | [240452, 240452] |
| journal_alloc_accounting/append_noflush_medium_hot | [11, 11] | 92.0 | [237634, 237634] |
| journal_alloc_accounting/append_noflush_small_hot | [9, 9] | 33.0 | [236994, 236994] |
| journal_alloc_accounting/replay_100000_small_records | [700011, 700011] | N/A | [247893, 247893] |
| journal_alloc_accounting/replay_10000_small_records | [70011, 70011] | N/A | [247493, 247493] |
| journal_alloc_accounting/replay_1000_small_records | [7011, 7011] | N/A | [247097, 247097] |

判定行：C4 = **NO-CHANGE-CONFIRMED**（金丝雀全部逐位相等——分配 profile 无变化，隔离成立）。计量面读数禁作延迟结论（§2.4 铁律）。

## 判定汇总

| 比较 | 判定 |
|---|---|
| C1 | INCONCLUSIVE |
| C2 | SCALING-DEVIATION-RECORDED |
| C3 | INCONCLUSIVE |
| C4 | NO-CHANGE-CONFIRMED |
