# G01 P0-A 守护配对 + 首轮基线分析（41b02ce4a1d1 → aa10063c43）

符号约定（模板 §2.1 复述）：延迟 = log(NEW/OLD)，**>0 = NEW 侧劣化**。MDE_log：ln(1.10)=0.0953（CPU 臂 10%）、ln(1.15)=0.1398（IO 臂 15%）。Bootstrap：percentile 10000 次，种子 20261215（每比较独立实例化）。守护比较等价带判定：CI ⊆ ±MDE_log ⇒ NO-CHANGE；CI 越出带：|median| < MDE_log ⇒ INCONCLUSIVE(sub-MDE)（不得升分）；|median| ≥ MDE_log 或回退 >15% ⇒ UNEXPECTED-CHANGE（归因复测，新建修订版预注册单，禁就地改单）。IO 漂移哨兵（逐臂首 5 pair vs 末 5 pair 中位漂移，两侧取大）>15% ⇒ INCONCLUSIVE(IO-drift)，置于判定序最前。

预注册单：`docs/audit/performance/preregistrations/2026-12-15-p0a-guard-baseline.md`（SHA256 见 manifest.preregistration）；会话 S-20261215T112908，10 pair ABBA（2026-12-15T11:29:08 起）+ 基线三组 NEW 单跑；轮换与互斥记录见 `verify/2026-12-15-p0a/logs/`（rotation-log.csv）。

## G01 守护判定（2 臂，双侧同名 OLD↔NEW）

| 臂 | MDE | paired median log(NEW/OLD) | IQR | MAD | 95% CI（log） | OLD 中位 | NEW 中位 | 会话漂移 | 判定 |
|---|---|---|---|---|---|---|---|---|---|
| g01_layer_boundary/contract/reduce_only_beat | 10% | +0.0004 | 0.0018 | 0.0012 | [-0.0009, +0.0022] | 1.2 ns | 1.2 ns | N/A(CPU) | NO-CHANGE |
| g01_layer_boundary/infra/dispatch_beat | 10% | +0.0031 | 0.0185 | 0.0079 | [-0.0176, +0.0270] | 249.9 ns | 251.6 ns | N/A(CPU) | NO-CHANGE |

> **判定序调和注**（模板 §2.3）：无变化守护比较等价带判定优先——CI 完整落在 ±MDE_log 带内即 NO-CHANGE（带内跨 0 是守护的正常形态，不适用「跨 0 ⇒ INCONCLUSIVE」）；CI 越出带时按规则 1 明文分派——|median| < MDE_log ⇒ INCONCLUSIVE(sub-MDE)，|median| ≥ MDE_log 或 >15% 回退 ⇒ UNEXPECTED-CHANGE/归因复测。IO 臂漂移哨兵无条件置于最前。

判定行：G01 守护 = **NO-CHANGE-CONFIRMED**。符号约定：log(NEW/OLD)>0 = NEW 劣化。

## G01 新臂首轮基线登记（descriptive，不判定）

| 臂 | 采样数 | 中位 | mean | MAD | p50 | p95 | p99 | 吞吐 | iter_kind |
|---|---|---|---|---|---|---|---|---|---|
| g01_layer_boundary/contract/large | 50 | 107.9 ns | 107.9 ns | 0.7 ns | 107.9 ns | 109.3 ns | 110.0 ns | N/A | iter |
| g01_layer_boundary/contract/small | 50 | 6.0 ns | 6.0 ns | 0.0 ns | 6.0 ns | 6.1 ns | 6.4 ns | N/A | iter |
| g01_layer_boundary/infra/large | 50 | 1.284 us | 1.293 us | 7.4 ns | 1.284 us | 1.317 us | 1.471 us | N/A | iter |
| g01_layer_boundary/infra/small | 50 | 328.3 ns | 330.1 ns | 1.7 ns | 328.3 ns | 338.3 ns | 360.1 ns | N/A | iter |

## 判定汇总

| 比较 | 判定 |
|---|---|
| guard reduce_only_beat | NO-CHANGE |
| guard dispatch_beat | NO-CHANGE |
| baseline | 登记不判定（descriptive） |
