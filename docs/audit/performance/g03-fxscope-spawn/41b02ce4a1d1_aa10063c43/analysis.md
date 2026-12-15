# G03 P0-A 守护配对 + 首轮基线分析（41b02ce4a1d1 → aa10063c43）

符号约定（模板 §2.1 复述）：延迟 = log(NEW/OLD)，**>0 = NEW 侧劣化**。MDE_log：ln(1.10)=0.0953（CPU 臂 10%）、ln(1.15)=0.1398（IO 臂 15%）。Bootstrap：percentile 10000 次，种子 20261215（每比较独立实例化）。守护比较等价带判定：CI ⊆ ±MDE_log ⇒ NO-CHANGE；CI 越出带：|median| < MDE_log ⇒ INCONCLUSIVE(sub-MDE)（不得升分）；|median| ≥ MDE_log 或回退 >15% ⇒ UNEXPECTED-CHANGE（归因复测，新建修订版预注册单，禁就地改单）。IO 漂移哨兵（逐臂首 5 pair vs 末 5 pair 中位漂移，两侧取大）>15% ⇒ INCONCLUSIVE(IO-drift)，置于判定序最前。

预注册单：`docs/audit/performance/preregistrations/2026-12-15-p0a-guard-baseline.md`（SHA256 见 manifest.preregistration）；会话 S-20261215T112908，10 pair ABBA（2026-12-15T11:29:08 起）+ 基线三组 NEW 单跑；轮换与互斥记录见 `verify/2026-12-15-p0a/logs/`（rotation-log.csv）。

## G03 守护判定（3 臂，双侧同名 OLD↔NEW）

| 臂 | MDE | paired median log(NEW/OLD) | IQR | MAD | 95% CI（log） | OLD 中位 | NEW 中位 | 会话漂移 | 判定 |
|---|---|---|---|---|---|---|---|---|---|
| fxscope_spawn_gradient/spawn_join_n1 | 10% | -0.0015 | 0.0054 | 0.0032 | [-0.0048, +0.0009] | 5.152 us | 5.147 us | N/A(CPU) | NO-CHANGE |
| fxscope_spawn_gradient/spawn_join_n2 | 10% | +0.0004 | 0.0062 | 0.0020 | [-0.0004, +0.0066] | 9.781 us | 9.781 us | N/A(CPU) | NO-CHANGE |
| fxscope_spawn_gradient/spawn_join_n4 | 10% | +0.0019 | 0.0058 | 0.0033 | [-0.0004, +0.0046] | 18.999 us | 19.019 us | N/A(CPU) | NO-CHANGE |

> **判定序调和注**（模板 §2.3）：无变化守护比较等价带判定优先——CI 完整落在 ±MDE_log 带内即 NO-CHANGE（带内跨 0 是守护的正常形态，不适用「跨 0 ⇒ INCONCLUSIVE」）；CI 越出带时按规则 1 明文分派——|median| < MDE_log ⇒ INCONCLUSIVE(sub-MDE)，|median| ≥ MDE_log 或 >15% 回退 ⇒ UNEXPECTED-CHANGE/归因复测。IO 臂漂移哨兵无条件置于最前。

判定行：G03 守护 = **NO-CHANGE-CONFIRMED**。符号约定：log(NEW/OLD)>0 = NEW 劣化。

## G03 新臂首轮基线登记（descriptive，不判定）

| 臂 | 采样数 | 中位 | mean | MAD | p50 | p95 | p99 | 吞吐 | iter_kind |
|---|---|---|---|---|---|---|---|---|---|
| fxscope_spawn_gradient/spawn_join_n16 | 50 | 74.494 us | 74.583 us | 456.1 ns | 74.494 us | 75.660 us | 77.507 us | 214781.0 elem/s | iter |

## 判定汇总

| 比较 | 判定 |
|---|---|
| guard spawn_join_n1 | NO-CHANGE |
| guard spawn_join_n2 | NO-CHANGE |
| guard spawn_join_n4 | NO-CHANGE |
| baseline | 登记不判定（descriptive） |
