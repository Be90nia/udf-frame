# Phase 3 `C×P×B` 全因子汇总（表1/表2 + 护栏）

## 表 1（P 与 B 主效应，独立裁决）

### G-P（真实消费 L1/L2，P 主效应 = gm(P1 4臂)/gm(P0 4臂)，makespan）

| cell | P 主效应 (makespan) | 护栏 | 建议 |
|---|---|---|---|
| L1_W16 | 1.154 [1.154,1.154] S_SLOWER | c0_p95_ns=S_SLOWER, c1_p95_ns=S_SLOWER, c2_p95_ns=S_SLOWER, oldest_ready_ns=S_SLOWER | 不要启用本类池（P1）（不为凑数强推） |
| L1_W4 | 1.003 [1.003,1.003] NO_DIFF | 绿 | 不要启用本类池（P1）（不为凑数强推） |
| L2_W16 | 1.034 [1.034,1.034] S_SLOWER | c0_p95_ns=S_SLOWER, c1_p95_ns=S_SLOWER, c2_p95_ns=S_SLOWER, oldest_ready_ns=S_SLOWER | 不要启用本类池（P1）（不为凑数强推） |
| L2_W4 | 1.003 [1.003,1.003] NO_DIFF | 绿 | 不要启用本类池（P1）（不为凑数强推） |

### G-B（L3 争抢 + L4 固定成本，B 主效应）

- L3_W16: OK_SMOKE_PIPE_ONLY — L3 停止规则未凑满有效对（<12），停手不裁决
- L3_W4: OK_SMOKE_PIPE_ONLY — L3 停止规则未凑满有效对（<12），停手不裁决

**G-B 裁决：不推荐启用（L3 无改善证据或 L4 缺数据）**

## 表 2（C×P×B 交互项产品推荐 + S5 负对照）

### C 主效应（L1/L2 P1 真实局部性层，makespan）

| cell | C@P1 gm_ratio [CI] | verdict |
|---|---|---|
| L1_W16 | 1.030 [1.030,1.030] | NO_DIFF |
| L1_W4 | 1.010 [1.010,1.010] | NO_DIFF |
| L2_W16 | 1.124 [1.124,1.124] | S_SLOWER |
| L2_W4 | 0.999 [0.999,0.999] | NO_DIFF |

**推荐面：不支持类盆推荐面**

### 交互项（makespan，比值 of 比值）

| cell.term | gm_ratio [CI] | verdict |
|---|---|---|
| L1_W16.CxP | 0.745 [0.745,0.745] | S_FASTER |
| L1_W16.CxB | 1.340 [1.340,1.340] | S_SLOWER |
| L1_W16.CxPxB | 0.554 [0.554,0.554] | S_FASTER |
| L1_W4.CxP | 0.996 [0.996,0.996] | NO_DIFF |
| L1_W4.CxB | 0.982 [0.982,0.982] | NO_DIFF |
| L1_W4.CxPxB | 1.026 [1.026,1.026] | NO_DIFF |
| L2_W16.CxP | 1.075 [1.075,1.075] | S_SLOWER |
| L2_W16.CxB | 0.916 [0.916,0.916] | S_FASTER |
| L2_W16.CxPxB | 0.859 [0.859,0.859] | S_FASTER |
| L2_W4.CxP | 0.988 [0.988,0.988] | NO_DIFF |
| L2_W4.CxB | 1.010 [1.010,1.010] | NO_DIFF |
| L2_W4.CxPxB | 1.011 [1.011,1.011] | NO_DIFF |

CI_high<1 = 叠加有额外收益；CI_low>1 = 叠加有害；否则叠加无明确增量

### S5 负对照（无类局部性，阈 CI_low>1.02 冻结）

- L5_W16: 1.195 [1.195,1.195] S_SLOWER → 不推荐、保留默认 FIFO（CI_low>1.02 显著回退）
- L5_W4: 0.983 [0.983,0.983] NO_DIFF → 无 ≥2% 显著回退（阈 1.02）

## 逐 cell 臂 vs `C0P0B0`（主指标 makespan，按轮配对）

| cell | status | rounds(clean/total) | C0P0B1 | C0P1B0 | C0P1B1 | C1P0B0 | C1P0B1 | C1P1B0 | C1P1B1 |
|---|---|---|---|---|---|---|---|---|---|
| L1_W16 | OK | 1/1 | 0.557 [0.557,0.557] S_FASTER | 0.998 [0.998,0.998] NO_DIFF | 0.997 [0.997,0.997] NO_DIFF | 1.030 [1.030,1.030] S_SLOWER | 1.033 [1.033,1.033] S_SLOWER | 1.030 [1.030,1.030] NO_DIFF | 1.026 [1.026,1.026] NO_DIFF |
| L1_W4 | OK | 1/1 | 1.011 [1.011,1.011] NO_DIFF | 1.003 [1.003,1.003] NO_DIFF | 1.017 [1.017,1.017] NO_DIFF | 1.030 [1.030,1.030] NO_DIFF | 1.009 [1.009,1.009] NO_DIFF | 1.016 [1.016,1.016] NO_DIFF | 1.025 [1.025,1.025] NO_DIFF |
| L2_W16 | OK | 1/1 | 1.006 [1.006,1.006] NO_DIFF | 0.997 [0.997,0.997] NO_DIFF | 1.003 [1.003,1.003] NO_DIFF | 1.052 [1.052,1.052] S_SLOWER | 1.045 [1.045,1.045] S_SLOWER | 1.217 [1.217,1.217] S_SLOWER | 1.038 [1.038,1.038] S_SLOWER |
| L2_W4 | OK | 1/1 | 0.996 [0.996,0.996] NO_DIFF | 1.014 [1.014,1.014] NO_DIFF | 1.001 [1.001,1.001] NO_DIFF | 1.009 [1.009,1.009] NO_DIFF | 1.009 [1.009,1.009] NO_DIFF | 1.005 [1.005,1.005] NO_DIFF | 1.007 [1.007,1.007] NO_DIFF |
| L3_W16 | OK_SMOKE_PIPE_ONLY | 1/1 | 0.935 [0.935,0.935] S_FASTER | 4.718 [4.718,4.718] S_SLOWER | 4.315 [4.315,4.315] S_SLOWER | 1.012 [1.012,1.012] NO_DIFF | 0.955 [0.955,0.955] S_FASTER | 12.891 [12.891,12.891] S_SLOWER | 4.766 [4.766,4.766] S_SLOWER |
| L3_W4 | OK_SMOKE_PIPE_ONLY | 1/1 | 1.047 [1.047,1.047] S_SLOWER | 4.106 [4.106,4.106] S_SLOWER | 2.915 [2.915,2.915] S_SLOWER | 1.020 [1.020,1.020] NO_DIFF | 1.063 [1.063,1.063] S_SLOWER | 4.201 [4.201,4.201] S_SLOWER | 2.216 [2.216,2.216] S_SLOWER |
| L4_W16 | OK | 1/1 | 0.984 [0.984,0.984] NO_DIFF | 0.990 [0.990,0.990] NO_DIFF | 0.964 [0.964,0.964] S_FASTER | 1.166 [1.166,1.166] S_SLOWER | 1.182 [1.182,1.182] S_SLOWER | 1.131 [1.131,1.131] S_SLOWER | 1.175 [1.175,1.175] S_SLOWER |
| L4_W4 | OK | 1/1 | 0.502 [0.502,0.502] S_FASTER | 1.048 [1.048,1.048] S_SLOWER | 1.051 [1.051,1.051] S_SLOWER | 0.958 [0.958,0.958] S_FASTER | 1.093 [1.093,1.093] S_SLOWER | 0.953 [0.953,0.953] S_FASTER | 1.091 [1.091,1.091] S_SLOWER |
| L5_W16 | OK | 1/1 | 0.712 [0.712,0.712] S_FASTER | 1.197 [1.197,1.197] S_SLOWER | 1.180 [1.180,1.180] S_SLOWER | 1.415 [1.415,1.415] S_SLOWER | 1.388 [1.388,1.388] S_SLOWER | 1.434 [1.434,1.434] S_SLOWER | 1.407 [1.407,1.407] S_SLOWER |
| L5_W4 | OK | 1/1 | 1.002 [1.002,1.002] NO_DIFF | 0.998 [0.998,0.998] NO_DIFF | 0.999 [0.999,0.999] NO_DIFF | 1.052 [1.052,1.052] S_SLOWER | 1.125 [1.125,1.125] S_SLOWER | 0.895 [0.895,0.895] S_FASTER | 1.076 [1.076,1.076] S_SLOWER |

## L3 停止规则台账

- L3_W16: valid_l3=1 clean=1 total=1 status=OK_SMOKE_PIPE_ONLY
- L3_W4: valid_l3=1 clean=1 total=1 status=OK_SMOKE_PIPE_ONLY

