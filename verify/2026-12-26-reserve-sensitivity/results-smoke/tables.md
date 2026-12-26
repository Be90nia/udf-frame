# Wave 2 reserve 比例敏感性（FLAT / TIERED-0 / TIERED-20 / TIERED-50）汇总

**SMOKE 数据（TRACKR_SMOKE=1）——不进正式统计**

## L3_W16 — status=INCONCLUSIVE rounds_used=2/2 l3_valid=2

| metric | TIERED-0 vs FLAT | TIERED-20 vs TIERED-0 | TIERED-20 vs FLAT | TIERED-50 vs TIERED-0 | TIERED-50 vs FLAT |
|---|---|---|---|---|---|
| makespan_ns | 0.949 [0.916,0.982] NO_DIFF (n=2) | 1.105 [1.085,1.125] S_SLOWER (n=2) | 1.048 [1.031,1.065] S_SLOWER (n=2) | 0.998 [0.934,1.067] NO_DIFF (n=2) | 0.947 [0.918,0.978] NO_DIFF (n=2) |
| tp | 1.054 [1.018,1.091] NO_DIFF (n=2) | 0.905 [0.889,0.922] S_SLOWER (n=2) | 0.954 [0.939,0.970] S_SLOWER (n=2) | 1.002 [0.937,1.070] NO_DIFF (n=2) | 1.056 [1.023,1.090] NO_DIFF (n=2) |
| dropped_overflow | 0.923 [0.897,0.950] S_FASTER (n=2) | 1.054 [1.049,1.059] S_SLOWER (n=2) | 0.973 [0.950,0.996] NO_DIFF (n=2) | 0.982 [0.904,1.065] NO_DIFF (n=2) | 0.906 [0.859,0.955] S_FASTER (n=2) |
| constructed | 0.923 [0.897,0.950] S_FASTER (n=2) | 1.054 [1.049,1.059] S_SLOWER (n=2) | 0.973 [0.950,0.996] NO_DIFF (n=2) | 0.982 [0.905,1.065] NO_DIFF (n=2) | 0.906 [0.859,0.955] S_FASTER (n=2) |
| c0_p95_ns | 0.959 [0.943,0.975] REPORT (n=2) | 1.107 [1.072,1.144] REPORT (n=2) | 1.061 [1.045,1.078] REPORT (n=2) | 1.000 [0.934,1.071] REPORT (n=2) | 0.959 [0.911,1.010] REPORT (n=2) |
| c1_p95_ns | 0.959 [0.943,0.975] REPORT (n=2) | 1.107 [1.072,1.144] REPORT (n=2) | 1.062 [1.045,1.078] REPORT (n=2) | 1.000 [0.934,1.071] REPORT (n=2) | 0.959 [0.911,1.010] REPORT (n=2) |
| c2_p95_ns | 0.961 [0.948,0.975] REPORT (n=2) | 1.107 [1.072,1.144] REPORT (n=2) | 1.064 [1.045,1.084] REPORT (n=2) | 1.000 [0.934,1.071] REPORT (n=2) | 0.962 [0.911,1.015] REPORT (n=2) |
| oldest_ready_ns | 0.946 [0.915,0.979] REPORT (n=2) | 1.109 [1.085,1.133] REPORT (n=2) | 1.049 [1.036,1.062] REPORT (n=2) | 1.002 [0.939,1.068] REPORT (n=2) | 0.948 [0.920,0.977] REPORT (n=2) |
| held_read_ns_per_op | 1.000 [1.000,1.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) |
| rss_peak_kb | 0.998 [0.930,1.071] REPORT (n=2) | 1.059 [0.961,1.168] REPORT (n=2) | 1.057 [1.030,1.086] REPORT (n=2) | 0.966 [0.877,1.065] REPORT (n=2) | 0.965 [0.939,0.991] REPORT (n=2) |

guard: FLAT peak/total=1.000, hit_med=0.923, rss=measured; TIERED-0 peak/total=1.000, hit_med=0.929, rss=measured; TIERED-20 peak/total=1.000, hit_med=0.925, rss=measured; TIERED-50 peak/total=1.000, hit_med=0.930, rss=measured

## L3_W4 — status=INCONCLUSIVE rounds_used=2/2 l3_valid=2

| metric | TIERED-0 vs FLAT | TIERED-20 vs TIERED-0 | TIERED-20 vs FLAT | TIERED-50 vs TIERED-0 | TIERED-50 vs FLAT |
|---|---|---|---|---|---|
| makespan_ns | 0.996 [0.992,1.001] NO_DIFF (n=2) | 0.962 [0.892,1.036] NO_DIFF (n=2) | 0.958 [0.893,1.028] NO_DIFF (n=2) | 1.008 [1.000,1.016] NO_DIFF (n=2) | 1.004 [1.000,1.009] NO_DIFF (n=2) |
| tp | 1.004 [0.999,1.008] NO_DIFF (n=2) | 1.040 [0.965,1.121] NO_DIFF (n=2) | 1.044 [0.972,1.120] NO_DIFF (n=2) | 0.992 [0.984,1.000] NO_DIFF (n=2) | 0.996 [0.992,1.000] NO_DIFF (n=2) |
| dropped_overflow | 1.045 [0.992,1.102] NO_DIFF (n=2) | 0.884 [0.842,0.929] S_FASTER (n=2) | 0.924 [0.921,0.928] S_FASTER (n=2) | 1.064 [1.020,1.110] NO_DIFF (n=2) | 1.112 [1.101,1.123] S_SLOWER (n=2) |
| constructed | 1.045 [0.992,1.102] NO_DIFF (n=2) | 0.884 [0.842,0.929] S_FASTER (n=2) | 0.924 [0.921,0.928] S_FASTER (n=2) | 1.064 [1.020,1.110] NO_DIFF (n=2) | 1.112 [1.101,1.123] S_SLOWER (n=2) |
| c0_p95_ns | 0.996 [0.992,1.001] REPORT (n=2) | 0.959 [0.894,1.029] REPORT (n=2) | 0.956 [0.894,1.021] REPORT (n=2) | 1.007 [0.998,1.015] REPORT (n=2) | 1.003 [0.999,1.007] REPORT (n=2) |
| c1_p95_ns | 0.996 [0.992,1.001] REPORT (n=2) | 0.959 [0.894,1.029] REPORT (n=2) | 0.956 [0.894,1.021] REPORT (n=2) | 1.007 [0.998,1.015] REPORT (n=2) | 1.003 [0.999,1.007] REPORT (n=2) |
| c2_p95_ns | 0.996 [0.992,1.001] REPORT (n=2) | 0.959 [0.894,1.029] REPORT (n=2) | 0.955 [0.894,1.020] REPORT (n=2) | 1.007 [0.998,1.015] REPORT (n=2) | 1.003 [0.999,1.007] REPORT (n=2) |
| oldest_ready_ns | 0.997 [0.992,1.001] REPORT (n=2) | 0.961 [0.892,1.037] REPORT (n=2) | 0.958 [0.893,1.029] REPORT (n=2) | 1.008 [1.000,1.016] REPORT (n=2) | 1.005 [1.001,1.009] REPORT (n=2) |
| held_read_ns_per_op | 1.000 [1.000,1.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) |
| rss_peak_kb | 1.007 [0.964,1.052] REPORT (n=2) | 0.994 [0.978,1.009] REPORT (n=2) | 1.000 [0.973,1.029] REPORT (n=2) | 1.016 [0.983,1.050] REPORT (n=2) | 1.023 [1.012,1.034] REPORT (n=2) |

guard: FLAT peak/total=1.000, hit_med=0.727, rss=measured; TIERED-0 peak/total=1.000, hit_med=0.714, rss=measured; TIERED-20 peak/total=1.000, hit_med=0.747, rss=measured; TIERED-50 peak/total=1.000, hit_med=0.696, rss=measured

## L4_W16 — status=OK(PARTIAL) rounds_used=2/2

| metric | TIERED-0 vs FLAT | TIERED-20 vs TIERED-0 | TIERED-20 vs FLAT | TIERED-50 vs TIERED-0 | TIERED-50 vs FLAT |
|---|---|---|---|---|---|
| makespan_ns | 1.141 [0.898,1.449] NO_DIFF (n=2) | 0.938 [0.763,1.152] NO_DIFF (n=2) | 1.070 [1.034,1.106] S_SLOWER (n=2) | 0.792 [0.623,1.007] NO_DIFF (n=2) | 0.904 [0.560,1.458] NO_DIFF (n=2) |
| tp | 0.877 [0.690,1.114] NO_DIFF (n=2) | 1.066 [0.868,1.310] NO_DIFF (n=2) | 0.935 [0.904,0.967] S_SLOWER (n=2) | 1.262 [0.994,1.604] NO_DIFF (n=2) | 1.107 [0.686,1.786] NO_DIFF (n=2) |
| dropped_overflow | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) |
| constructed | 1.000 [1.000,1.000] NO_DIFF (n=2) | 0.791 [0.625,1.000] NO_DIFF (n=2) | 0.791 [0.625,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) |
| c0_p95_ns | 1.838 [0.806,4.187] REPORT (n=2) | 0.897 [0.645,1.246] REPORT (n=2) | 1.648 [1.005,2.703] REPORT (n=2) | 0.679 [0.465,0.992] REPORT (n=2) | 1.248 [0.375,4.155] REPORT (n=2) |
| c1_p95_ns | 1.837 [0.807,4.186] REPORT (n=2) | 0.897 [0.645,1.246] REPORT (n=2) | 1.648 [1.005,2.702] REPORT (n=2) | 0.679 [0.465,0.992] REPORT (n=2) | 1.248 [0.375,4.154] REPORT (n=2) |
| c2_p95_ns | 1.840 [0.807,4.191] REPORT (n=2) | 0.896 [0.645,1.245] REPORT (n=2) | 1.649 [1.005,2.705] REPORT (n=2) | 0.679 [0.465,0.993] REPORT (n=2) | 1.249 [0.375,4.160] REPORT (n=2) |
| oldest_ready_ns | 1.526 [0.809,2.878] REPORT (n=2) | 0.890 [0.639,1.240] REPORT (n=2) | 1.358 [1.003,1.839] REPORT (n=2) | 0.679 [0.466,0.991] REPORT (n=2) | 1.036 [0.377,2.851] REPORT (n=2) |
| held_read_ns_per_op | 0.707 [0.500,1.000] REPORT (n=2) | 1.414 [1.000,2.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) | 1.414 [1.000,2.000] REPORT (n=2) | 1.000 [0.500,2.000] REPORT (n=2) |
| rss_peak_kb | 1.007 [1.003,1.011] REPORT (n=2) | 0.982 [0.965,1.000] REPORT (n=2) | 0.989 [0.968,1.011] REPORT (n=2) | 0.997 [0.978,1.016] REPORT (n=2) | 1.004 [0.989,1.019] REPORT (n=2) |

guard: FLAT peak/total=0.500, hit_med=0.999, rss=measured; TIERED-0 peak/total=0.500, hit_med=0.999, rss=measured; TIERED-20 peak/total=0.500, hit_med=0.999, rss=measured; TIERED-50 peak/total=0.500, hit_med=0.999, rss=measured

## L4_W4 — status=OK(PARTIAL) rounds_used=2/2

| metric | TIERED-0 vs FLAT | TIERED-20 vs TIERED-0 | TIERED-20 vs FLAT | TIERED-50 vs TIERED-0 | TIERED-50 vs FLAT |
|---|---|---|---|---|---|
| makespan_ns | 1.130 [1.015,1.258] NO_DIFF (n=2) | 0.979 [0.975,0.983] NO_DIFF (n=2) | 1.106 [0.997,1.227] NO_DIFF (n=2) | 0.834 [0.693,1.004] NO_DIFF (n=2) | 0.942 [0.703,1.263] NO_DIFF (n=2) |
| tp | 0.885 [0.795,0.986] NO_DIFF (n=2) | 1.021 [1.017,1.025] NO_DIFF (n=2) | 0.904 [0.815,1.003] NO_DIFF (n=2) | 1.199 [0.996,1.443] NO_DIFF (n=2) | 1.061 [0.792,1.422] NO_DIFF (n=2) |
| dropped_overflow | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) |
| constructed | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) | 1.000 [1.000,1.000] NO_DIFF (n=2) | 0.866 [0.750,1.000] NO_DIFF (n=2) | 0.866 [0.750,1.000] NO_DIFF (n=2) |
| c0_p95_ns | 1.137 [1.014,1.275] REPORT (n=2) | 0.983 [0.980,0.986] REPORT (n=2) | 1.118 [1.000,1.250] REPORT (n=2) | 0.829 [0.682,1.007] REPORT (n=2) | 0.943 [0.692,1.284] REPORT (n=2) |
| c1_p95_ns | 1.137 [1.015,1.275] REPORT (n=2) | 0.983 [0.981,0.986] REPORT (n=2) | 1.119 [1.001,1.250] REPORT (n=2) | 0.829 [0.682,1.007] REPORT (n=2) | 0.943 [0.692,1.284] REPORT (n=2) |
| c2_p95_ns | 1.137 [1.014,1.275] REPORT (n=2) | 0.984 [0.981,0.987] REPORT (n=2) | 1.118 [1.000,1.251] REPORT (n=2) | 0.829 [0.683,1.007] REPORT (n=2) | 0.943 [0.692,1.285] REPORT (n=2) |
| oldest_ready_ns | 1.140 [1.013,1.282] REPORT (n=2) | 0.982 [0.977,0.987] REPORT (n=2) | 1.120 [1.001,1.252] REPORT (n=2) | 0.828 [0.684,1.003] REPORT (n=2) | 0.944 [0.693,1.287] REPORT (n=2) |
| held_read_ns_per_op | 1.000 [1.000,1.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) | 1.000 [1.000,1.000] REPORT (n=2) | 1.414 [1.000,2.000] REPORT (n=2) | 1.414 [1.000,2.000] REPORT (n=2) |
| rss_peak_kb | 0.999 [0.991,1.007] REPORT (n=2) | 1.016 [1.011,1.021] REPORT (n=2) | 1.015 [1.002,1.028] REPORT (n=2) | 0.985 [0.982,0.989] REPORT (n=2) | 0.984 [0.980,0.989] REPORT (n=2) |

guard: FLAT peak/total=0.125, hit_med=1.000, rss=measured; TIERED-0 peak/total=0.125, hit_med=1.000, rss=measured; TIERED-20 peak/total=0.125, hit_med=1.000, rss=measured; TIERED-50 peak/total=0.125, hit_med=1.000, rss=measured

## 分解裁决口径（PREREG §4，无跨臂混合门）

- TIERED-0 vs FLAT = 分层账本实现开销；
- TIERED-20/50 vs TIERED-0 = 保底语义成本；TIERED-x vs FLAT = 端到端净值（只报告）；
- per-class p95 与拒收 = 保底是否真保护目标类（证据列）；held_read/RSS 只报告不设门；
- W4/W16 分开裁决不外推。

