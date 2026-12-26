# Path B 多 participant 隔离实验（FLAT / SINGLE-T0 / MULTI-T0-R / MULTI-T0-ZERO）汇总

## L3_W16 — status=OK rounds_used=16/16 l3_valid=16

| metric | MULTI-T0-R vs MULTI-T0-ZERO | MULTI-T0-ZERO vs SINGLE-T0 | MULTI-T0-ZERO vs FLAT | SINGLE-T0 vs FLAT |
|---|---|---|---|---|
| c0_hit_rate | 0.976 [0.967,0.986] NO_DIFF (n=16) | 1.001 [0.992,1.011] REPORT (n=16) | 1.034 [1.025,1.044] REPORT (n=16) | 1.033 [1.023,1.043] REPORT (n=16) |
| c0_p95_ns | 1.113 [1.081,1.150] S_SLOWER (n=16) | 0.982 [0.957,1.007] REPORT (n=16) | 0.912 [0.885,0.940] REPORT (n=16) | 0.928 [0.897,0.960] REPORT (n=16) |
| rsv0_peak_bytes | 1095001.437 [1048577.000,1194107.464] S_FASTER (n=16) | 0.000 [0.000,0.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 2097153.000 [2097153.000,2097153.000] REPORT (n=16) |
| makespan_ns | 1.109 [1.078,1.143] REPORT (n=16) | 0.986 [0.961,1.009] REPORT (n=16) | 0.912 [0.887,0.938] REPORT (n=16) | 0.925 [0.898,0.957] REPORT (n=16) |
| tp | 0.902 [0.876,0.928] REPORT (n=16) | 1.014 [0.990,1.040] REPORT (n=16) | 1.096 [1.065,1.126] REPORT (n=16) | 1.081 [1.045,1.115] REPORT (n=16) |
| dropped_overflow | 1.183 [1.151,1.216] REPORT (n=16) | 0.995 [0.963,1.027] REPORT (n=16) | 0.889 [0.866,0.912] REPORT (n=16) | 0.893 [0.869,0.918] REPORT (n=16) |
| constructed | 1.182 [1.147,1.216] REPORT (n=16) | 0.995 [0.961,1.028] REPORT (n=16) | 0.889 [0.866,0.912] REPORT (n=16) | 0.893 [0.869,0.918] REPORT (n=16) |
| c1_p95_ns | 1.114 [1.081,1.149] REPORT (n=16) | 0.982 [0.958,1.008] REPORT (n=16) | 0.911 [0.886,0.940] REPORT (n=16) | 0.928 [0.896,0.961] REPORT (n=16) |
| c2_p95_ns | 1.113 [1.081,1.151] REPORT (n=16) | 0.982 [0.958,1.007] REPORT (n=16) | 0.911 [0.886,0.940] REPORT (n=16) | 0.928 [0.897,0.959] REPORT (n=16) |
| c1_hit_rate | 0.984 [0.982,0.987] REPORT (n=16) | 1.000 [0.998,1.003] REPORT (n=16) | 1.011 [1.008,1.013] REPORT (n=16) | 1.010 [1.008,1.013] REPORT (n=16) |
| c2_hit_rate | 0.984 [0.982,0.987] REPORT (n=16) | 1.001 [0.998,1.004] REPORT (n=16) | 1.011 [1.008,1.013] REPORT (n=16) | 1.010 [1.008,1.013] REPORT (n=16) |
| oldest_ready_ns | 1.110 [1.077,1.145] REPORT (n=16) | 0.986 [0.961,1.011] REPORT (n=16) | 0.912 [0.886,0.940] REPORT (n=16) | 0.925 [0.895,0.956] REPORT (n=16) |
| held_read_ns_per_op | 0.958 [0.805,1.139] REPORT (n=16) | 0.917 [0.805,1.000] REPORT (n=16) | 1.610 [1.354,1.834] REPORT (n=16) | 1.756 [1.477,2.000] REPORT (n=16) |
| rss_peak_kb | 1.001 [0.951,1.051] REPORT (n=16) | 1.018 [0.973,1.065] REPORT (n=16) | 1.017 [0.954,1.083] REPORT (n=16) | 0.999 [0.959,1.038] REPORT (n=16) |

guard: FLAT peak/total=1.000, hit0_med=0.765, rsv0_peak_max=0, rss=measured; SINGLE-T0 peak/total=1.000, hit0_med=0.792, rsv0_peak_max=2097152, rss=measured; MULTI-T0-R peak/total=1.000, hit0_med=0.772, rsv0_peak_max=2097152, rss=measured; MULTI-T0-ZERO peak/total=1.000, hit0_med=0.790, rsv0_peak_max=0, rss=measured

## L3_W4 — status=OK rounds_used=16/16 l3_valid=16

| metric | MULTI-T0-R vs MULTI-T0-ZERO | MULTI-T0-ZERO vs SINGLE-T0 | MULTI-T0-ZERO vs FLAT | SINGLE-T0 vs FLAT |
|---|---|---|---|---|
| c0_hit_rate | 0.585 [0.562,0.607] S_SLOWER (n=16) | 1.021 [0.992,1.066] REPORT (n=16) | 1.068 [1.031,1.125] REPORT (n=16) | 1.045 [1.023,1.067] REPORT (n=16) |
| c0_p95_ns | 1.388 [1.321,1.493] S_SLOWER (n=16) | 0.935 [0.872,0.989] REPORT (n=16) | 0.951 [0.864,1.025] REPORT (n=16) | 1.017 [0.965,1.058] REPORT (n=16) |
| rsv0_peak_bytes | 1095001.437 [1048577.000,1194107.464] S_FASTER (n=16) | 0.000 [0.000,0.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 2097153.000 [2097153.000,2097153.000] REPORT (n=16) |
| makespan_ns | 1.387 [1.321,1.498] REPORT (n=16) | 0.936 [0.873,0.992] REPORT (n=16) | 0.952 [0.865,1.026] REPORT (n=16) | 1.017 [0.964,1.059] REPORT (n=16) |
| tp | 0.721 [0.671,0.757] REPORT (n=16) | 1.068 [1.011,1.154] REPORT (n=16) | 1.051 [0.974,1.157] REPORT (n=16) | 0.983 [0.946,1.038] REPORT (n=16) |
| dropped_overflow | 1.399 [1.340,1.488] REPORT (n=16) | 0.947 [0.891,0.988] REPORT (n=16) | 0.966 [0.903,1.016] REPORT (n=16) | 1.020 [1.001,1.042] REPORT (n=16) |
| constructed | 1.399 [1.340,1.491] REPORT (n=16) | 0.947 [0.894,0.987] REPORT (n=16) | 0.966 [0.903,1.014] REPORT (n=16) | 1.020 [1.000,1.042] REPORT (n=16) |
| c1_p95_ns | 1.388 [1.322,1.495] REPORT (n=16) | 0.936 [0.867,0.989] REPORT (n=16) | 0.951 [0.861,1.024] REPORT (n=16) | 1.017 [0.962,1.059] REPORT (n=16) |
| c2_p95_ns | 1.388 [1.322,1.491] REPORT (n=16) | 0.936 [0.870,0.989] REPORT (n=16) | 0.951 [0.866,1.027] REPORT (n=16) | 1.017 [0.966,1.059] REPORT (n=16) |
| c1_hit_rate | 0.857 [0.842,0.869] REPORT (n=16) | 1.017 [1.004,1.035] REPORT (n=16) | 1.010 [0.994,1.030] REPORT (n=16) | 0.993 [0.985,1.000] REPORT (n=16) |
| c2_hit_rate | 0.853 [0.837,0.867] REPORT (n=16) | 1.021 [1.006,1.041] REPORT (n=16) | 1.011 [0.994,1.033] REPORT (n=16) | 0.991 [0.982,0.999] REPORT (n=16) |
| oldest_ready_ns | 1.389 [1.322,1.500] REPORT (n=16) | 0.935 [0.869,0.990] REPORT (n=16) | 0.951 [0.860,1.023] REPORT (n=16) | 1.017 [0.964,1.060] REPORT (n=16) |
| held_read_ns_per_op | 1.044 [1.000,1.139] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 0.934 [0.814,1.000] REPORT (n=16) | 0.934 [0.814,1.000] REPORT (n=16) |
| rss_peak_kb | 1.012 [0.983,1.041] REPORT (n=16) | 1.017 [0.992,1.044] REPORT (n=16) | 1.013 [0.985,1.044] REPORT (n=16) | 0.996 [0.974,1.019] REPORT (n=16) |

guard: FLAT peak/total=1.000, hit0_med=0.516, rsv0_peak_max=0, rss=measured; SINGLE-T0 peak/total=1.000, hit0_med=0.541, rsv0_peak_max=2097152, rss=measured; MULTI-T0-R peak/total=1.000, hit0_med=0.326, rsv0_peak_max=2097152, rss=measured; MULTI-T0-ZERO peak/total=1.000, hit0_med=0.539, rsv0_peak_max=0, rss=measured

## L4_W16 — status=OK rounds_used=16/16

| metric | MULTI-T0-R vs MULTI-T0-ZERO | MULTI-T0-ZERO vs SINGLE-T0 | MULTI-T0-ZERO vs FLAT | SINGLE-T0 vs FLAT |
|---|---|---|---|---|
| c0_hit_rate | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) |
| c0_p95_ns | 1.322 [1.044,1.683] S_SLOWER (n=16) | 0.865 [0.709,1.036] REPORT (n=16) | 0.826 [0.661,1.008] REPORT (n=16) | 0.954 [0.779,1.182] REPORT (n=16) |
| rsv0_peak_bytes | 1776174.474 [1570446.999,1967048.049] S_FASTER (n=16) | 0.000 [0.000,0.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 2097153.000 [2097153.000,2097153.000] REPORT (n=16) |
| makespan_ns | 1.194 [1.007,1.421] REPORT (n=16) | 0.933 [0.823,1.055] REPORT (n=16) | 0.889 [0.783,1.025] REPORT (n=16) | 0.953 [0.823,1.099] REPORT (n=16) |
| tp | 0.838 [0.702,0.991] REPORT (n=16) | 1.072 [0.950,1.212] REPORT (n=16) | 1.124 [0.980,1.280] REPORT (n=16) | 1.049 [0.906,1.208] REPORT (n=16) |
| dropped_overflow | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) |
| constructed | 1.120 [0.919,1.365] REPORT (n=16) | 0.930 [0.753,1.167] REPORT (n=16) | 0.810 [0.688,0.957] REPORT (n=16) | 0.870 [0.746,1.008] REPORT (n=16) |
| c1_p95_ns | 1.322 [1.043,1.688] REPORT (n=16) | 0.865 [0.706,1.027] REPORT (n=16) | 0.826 [0.666,1.025] REPORT (n=16) | 0.954 [0.782,1.165] REPORT (n=16) |
| c2_p95_ns | 1.322 [1.050,1.700] REPORT (n=16) | 0.865 [0.716,1.038] REPORT (n=16) | 0.826 [0.667,1.013] REPORT (n=16) | 0.955 [0.777,1.178] REPORT (n=16) |
| c1_hit_rate | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) |
| c2_hit_rate | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) |
| oldest_ready_ns | 1.322 [1.039,1.698] REPORT (n=16) | 0.865 [0.708,1.030] REPORT (n=16) | 0.826 [0.663,1.009] REPORT (n=16) | 0.954 [0.781,1.180] REPORT (n=16) |
| held_read_ns_per_op | 0.841 [0.707,0.958] REPORT (n=16) | 1.063 [0.779,1.354] REPORT (n=16) | 1.242 [1.044,1.477] REPORT (n=16) | 1.168 [1.000,1.526] REPORT (n=16) |
| rss_peak_kb | 1.027 [0.972,1.081] REPORT (n=16) | 0.981 [0.938,1.024] REPORT (n=16) | 0.997 [0.957,1.040] REPORT (n=16) | 1.016 [0.964,1.071] REPORT (n=16) |

guard: FLAT peak/total=0.500, hit0_med=0.999, rsv0_peak_max=0, rss=measured; SINGLE-T0 peak/total=0.500, hit0_med=0.999, rsv0_peak_max=2097152, rss=measured; MULTI-T0-R peak/total=0.500, hit0_med=0.999, rsv0_peak_max=2097152, rss=measured; MULTI-T0-ZERO peak/total=0.500, hit0_med=0.999, rsv0_peak_max=0, rss=measured

## L4_W4 — status=OK rounds_used=16/16

| metric | MULTI-T0-R vs MULTI-T0-ZERO | MULTI-T0-ZERO vs SINGLE-T0 | MULTI-T0-ZERO vs FLAT | SINGLE-T0 vs FLAT |
|---|---|---|---|---|
| c0_hit_rate | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) |
| c0_p95_ns | 0.922 [0.821,1.010] NO_DIFF (n=16) | 1.085 [0.982,1.199] REPORT (n=16) | 1.040 [0.969,1.125] REPORT (n=16) | 0.959 [0.873,1.053] REPORT (n=16) |
| rsv0_peak_bytes | 876019.358 [815227.936,941343.987] S_FASTER (n=16) | 0.000 [0.000,0.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 924569.772 [860409.191,993514.798] REPORT (n=16) |
| makespan_ns | 0.927 [0.831,1.012] REPORT (n=16) | 1.079 [0.982,1.192] REPORT (n=16) | 1.039 [0.970,1.122] REPORT (n=16) | 0.963 [0.880,1.057] REPORT (n=16) |
| tp | 1.079 [0.989,1.198] REPORT (n=16) | 0.927 [0.840,1.014] REPORT (n=16) | 0.963 [0.895,1.034] REPORT (n=16) | 1.039 [0.950,1.137] REPORT (n=16) |
| dropped_overflow | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) |
| constructed | 1.018 [0.931,1.114] REPORT (n=16) | 0.982 [0.898,1.075] REPORT (n=16) | 0.982 [0.882,1.114] REPORT (n=16) | 1.000 [0.914,1.094] REPORT (n=16) |
| c1_p95_ns | 0.922 [0.823,1.008] REPORT (n=16) | 1.085 [0.983,1.195] REPORT (n=16) | 1.040 [0.972,1.122] REPORT (n=16) | 0.959 [0.876,1.051] REPORT (n=16) |
| c2_p95_ns | 0.922 [0.827,1.021] REPORT (n=16) | 1.085 [0.984,1.195] REPORT (n=16) | 1.040 [0.971,1.122] REPORT (n=16) | 0.959 [0.874,1.056] REPORT (n=16) |
| c1_hit_rate | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) |
| c2_hit_rate | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) |
| oldest_ready_ns | 0.923 [0.826,1.016] REPORT (n=16) | 1.086 [0.986,1.197] REPORT (n=16) | 1.041 [0.969,1.124] REPORT (n=16) | 0.959 [0.874,1.050] REPORT (n=16) |
| held_read_ns_per_op | 1.126 [0.872,1.495] REPORT (n=16) | 0.917 [0.684,1.147] REPORT (n=16) | 0.982 [0.841,1.177] REPORT (n=16) | 1.071 [0.878,1.399] REPORT (n=16) |
| rss_peak_kb | 0.999 [0.988,1.010] REPORT (n=16) | 1.002 [0.993,1.011] REPORT (n=16) | 1.003 [0.991,1.016] REPORT (n=16) | 1.001 [0.989,1.014] REPORT (n=16) |

guard: FLAT peak/total=0.125, hit0_med=1.000, rsv0_peak_max=0, rss=measured; SINGLE-T0 peak/total=0.125, hit0_med=1.000, rsv0_peak_max=1048576, rss=measured; MULTI-T0-R peak/total=0.125, hit0_med=1.000, rsv0_peak_max=1048576, rss=measured; MULTI-T0-ZERO peak/total=0.125, hit0_med=1.000, rsv0_peak_max=0, rss=measured

## 裁决口径（PREREG §4，唯一设门配对）

- 主裁决 = MULTI-T0-R vs MULTI-T0-ZERO（纯 reserve 保护效应），主判据 =
  c0_hit_rate（higher）/ c0_p95_ns（lower）/ rsv0_peak_bytes（higher, smooth）；
- MULTI-T0-ZERO vs SINGLE-T0 = 多 claimant 账本结构差；SINGLE-T0 vs FLAT = 分层
  账本实现开销；其余端到端列只报告不设门；
- L4 负对照：性能主判据预期 NO_DIFF（rsv0_peak_bytes 属账目落位结构性差异，排除）；
- W4/W16 分开裁决不外推。

