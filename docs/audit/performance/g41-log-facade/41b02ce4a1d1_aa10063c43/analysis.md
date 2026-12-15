# G41 P0-A 守护配对 + 首轮基线分析（41b02ce4a1d1 → aa10063c43）

符号约定（模板 §2.1 复述）：延迟 = log(NEW/OLD)，**>0 = NEW 侧劣化**。MDE_log：ln(1.10)=0.0953（CPU 臂 10%）、ln(1.15)=0.1398（IO 臂 15%）。Bootstrap：percentile 10000 次，种子 20261215（每比较独立实例化）。守护比较等价带判定：CI ⊆ ±MDE_log ⇒ NO-CHANGE；CI 越出带：|median| < MDE_log ⇒ INCONCLUSIVE(sub-MDE)（不得升分）；|median| ≥ MDE_log 或回退 >15% ⇒ UNEXPECTED-CHANGE（归因复测，新建修订版预注册单，禁就地改单）。IO 漂移哨兵（逐臂首 5 pair vs 末 5 pair 中位漂移，两侧取大）>15% ⇒ INCONCLUSIVE(IO-drift)，置于判定序最前。

预注册单：`docs/audit/performance/preregistrations/2026-12-15-p0a-guard-baseline.md`（SHA256 见 manifest.preregistration）；会话 S-20261215T112908，10 pair ABBA（2026-12-15T11:29:08 起）+ 基线三组 NEW 单跑；轮换与互斥记录见 `verify/2026-12-15-p0a/logs/`（rotation-log.csv）。

## G41 守护判定（2 臂，双侧同名 OLD↔NEW）

| 臂 | MDE | paired median log(NEW/OLD) | IQR | MAD | 95% CI（log） | OLD 中位 | NEW 中位 | 会话漂移 | 判定 |
|---|---|---|---|---|---|---|---|---|---|
| observability_log/emit_filtered_debug | 10% | +0.0003 | 0.0011 | 0.0007 | [-0.0003, +0.0039] | 13.7 ns | 13.7 ns | N/A(CPU) | NO-CHANGE |
| observability_log/emit_unregistered_channel | 10% | -0.0000 | 0.0017 | 0.0011 | [-0.0005, +0.0014] | 13.7 ns | 13.7 ns | N/A(CPU) | NO-CHANGE |

> **判定序调和注**（模板 §2.3）：无变化守护比较等价带判定优先——CI 完整落在 ±MDE_log 带内即 NO-CHANGE（带内跨 0 是守护的正常形态，不适用「跨 0 ⇒ INCONCLUSIVE」）；CI 越出带时按规则 1 明文分派——|median| < MDE_log ⇒ INCONCLUSIVE(sub-MDE)，|median| ≥ MDE_log 或 >15% 回退 ⇒ UNEXPECTED-CHANGE/归因复测。IO 臂漂移哨兵无条件置于最前。

判定行：G41 守护 = **NO-CHANGE-CONFIRMED**。符号约定：log(NEW/OLD)>0 = NEW 劣化。

## G41 新臂首轮基线登记（descriptive，不判定）

| 臂 | 采样数 | 中位 | mean | MAD | p50 | p95 | p99 | 吞吐 | iter_kind |
|---|---|---|---|---|---|---|---|---|---|
| observability_log/emit_full_fanout_3sinks | 20 | 117.6 ns | 117.6 ns | 0.8 ns | 117.6 ns | 119.0 ns | 119.5 ns | 25506578.4 elem/s | iter |
| observability_log/emit_noop_sink_t4 | 20 | 59.099 us | 59.974 us | 1.874 us | 59.099 us | 67.770 us | 68.321 us | 4331735.1 elem/s | iter |
| observability_log/filesink_soft_fail_steady_128b | 20 | 164.952 us | 164.853 us | 4.988 us | 164.952 us | 169.586 us | 171.805 us | 6062.4 elem/s | iter |

> 臂内正确性闸（bench 源内 assert，采集全程 rc==0 = 通过）：observability_log/filesink_soft_fail_steady_128b（reports==1）。

### allocs 维新臂登记：log_alloc_accounting/emit_unregistered_channel

- allocs/op（NEW 2 轮 C4-a02/C4-a04）：[0, 0]（逐位一致）
- peak retained bytes：[0, 0]
- 计量面读数禁作延迟结论（计时/计量分离铁律）；纯计时形态见本文件基线表 observability_log/emit_unregistered_channel 行。

## 判定汇总

| 比较 | 判定 |
|---|---|
| guard emit_filtered_debug | NO-CHANGE |
| guard emit_unregistered_channel | NO-CHANGE |
| baseline | 登记不判定（descriptive） |
