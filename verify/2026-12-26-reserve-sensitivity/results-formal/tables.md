# Wave 2 reserve 比例敏感性（FLAT / TIERED-0 / TIERED-20 / TIERED-50）汇总

## L3_W16 — status=OK rounds_used=16/16 l3_valid=16

| metric | TIERED-0 vs FLAT | TIERED-20 vs TIERED-0 | TIERED-20 vs FLAT | TIERED-50 vs TIERED-0 | TIERED-50 vs FLAT |
|---|---|---|---|---|---|
| makespan_ns | 0.970 [0.849,1.112] NO_DIFF (n=16) | 0.930 [0.833,1.046] NO_DIFF (n=16) | 0.902 [0.809,1.004] NO_DIFF (n=16) | 0.855 [0.748,0.982] NO_DIFF (n=16) | 0.829 [0.737,0.925] S_FASTER (n=16) |
| tp | 1.031 [0.908,1.172] NO_DIFF (n=16) | 1.075 [0.951,1.210] NO_DIFF (n=16) | 1.108 [1.000,1.233] NO_DIFF (n=16) | 1.170 [1.017,1.347] NO_DIFF (n=16) | 1.206 [1.082,1.368] S_FASTER (n=16) |
| dropped_overflow | 0.917 [0.762,1.080] NO_DIFF (n=16) | 0.923 [0.791,1.087] NO_DIFF (n=16) | 0.846 [0.729,0.962] S_FASTER (n=16) | 0.798 [0.652,0.998] NO_DIFF (n=16) | 0.732 [0.624,0.854] S_FASTER (n=16) |
| constructed | 0.917 [0.772,1.081] NO_DIFF (n=16) | 0.923 [0.792,1.081] NO_DIFF (n=16) | 0.846 [0.736,0.969] S_FASTER (n=16) | 0.798 [0.654,0.987] NO_DIFF (n=16) | 0.732 [0.624,0.852] S_FASTER (n=16) |
| c0_p95_ns | 0.968 [0.835,1.110] REPORT (n=16) | 0.931 [0.832,1.046] REPORT (n=16) | 0.901 [0.806,0.997] REPORT (n=16) | 0.849 [0.739,0.982] REPORT (n=16) | 0.822 [0.730,0.933] REPORT (n=16) |
| c1_p95_ns | 0.968 [0.840,1.111] REPORT (n=16) | 0.931 [0.831,1.046] REPORT (n=16) | 0.901 [0.808,1.006] REPORT (n=16) | 0.849 [0.745,0.983] REPORT (n=16) | 0.822 [0.728,0.925] REPORT (n=16) |
| c2_p95_ns | 0.968 [0.837,1.114] REPORT (n=16) | 0.931 [0.827,1.053] REPORT (n=16) | 0.901 [0.810,0.997] REPORT (n=16) | 0.849 [0.742,0.975] REPORT (n=16) | 0.822 [0.729,0.921] REPORT (n=16) |
| oldest_ready_ns | 0.968 [0.844,1.120] REPORT (n=16) | 0.930 [0.829,1.055] REPORT (n=16) | 0.901 [0.807,1.000] REPORT (n=16) | 0.851 [0.742,0.982] REPORT (n=16) | 0.824 [0.730,0.927] REPORT (n=16) |
| held_read_ns_per_op | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.044 [1.000,1.139] REPORT (n=16) | 1.044 [1.000,1.139] REPORT (n=16) |
| rss_peak_kb | 1.037 [0.974,1.101] REPORT (n=16) | 0.972 [0.913,1.030] REPORT (n=16) | 1.007 [0.953,1.069] REPORT (n=16) | 0.968 [0.902,1.052] REPORT (n=16) | 1.003 [0.947,1.063] REPORT (n=16) |

guard: FLAT peak/total=1.000, hit_med=0.925, rss=measured; TIERED-0 peak/total=1.000, hit_med=0.930, rss=measured; TIERED-20 peak/total=1.000, hit_med=0.934, rss=measured; TIERED-50 peak/total=1.000, hit_med=0.951, rss=measured

## L3_W4 — status=OK rounds_used=16/16 l3_valid=16

| metric | TIERED-0 vs FLAT | TIERED-20 vs TIERED-0 | TIERED-20 vs FLAT | TIERED-50 vs TIERED-0 | TIERED-50 vs FLAT |
|---|---|---|---|---|---|
| makespan_ns | 1.030 [1.018,1.043] NO_DIFF (n=16) | 1.003 [0.995,1.012] NO_DIFF (n=16) | 1.034 [1.017,1.052] NO_DIFF (n=16) | 1.007 [0.995,1.017] NO_DIFF (n=16) | 1.037 [1.026,1.048] NO_DIFF (n=16) |
| tp | 0.971 [0.958,0.983] NO_DIFF (n=16) | 0.997 [0.988,1.005] NO_DIFF (n=16) | 0.968 [0.951,0.982] NO_DIFF (n=16) | 0.993 [0.983,1.005] NO_DIFF (n=16) | 0.964 [0.953,0.975] NO_DIFF (n=16) |
| dropped_overflow | 1.048 [1.012,1.084] NO_DIFF (n=16) | 0.984 [0.951,1.018] NO_DIFF (n=16) | 1.030 [0.993,1.074] NO_DIFF (n=16) | 0.981 [0.946,1.016] NO_DIFF (n=16) | 1.027 [0.988,1.067] NO_DIFF (n=16) |
| constructed | 1.048 [1.009,1.086] NO_DIFF (n=16) | 0.984 [0.952,1.019] NO_DIFF (n=16) | 1.030 [0.994,1.071] NO_DIFF (n=16) | 0.981 [0.947,1.015] NO_DIFF (n=16) | 1.027 [0.990,1.070] NO_DIFF (n=16) |
| c0_p95_ns | 1.030 [1.016,1.042] REPORT (n=16) | 1.004 [0.995,1.013] REPORT (n=16) | 1.034 [1.020,1.049] REPORT (n=16) | 1.007 [0.996,1.018] REPORT (n=16) | 1.037 [1.028,1.048] REPORT (n=16) |
| c1_p95_ns | 1.030 [1.017,1.042] REPORT (n=16) | 1.004 [0.995,1.013] REPORT (n=16) | 1.034 [1.021,1.049] REPORT (n=16) | 1.007 [0.996,1.017] REPORT (n=16) | 1.037 [1.028,1.048] REPORT (n=16) |
| c2_p95_ns | 1.030 [1.017,1.042] REPORT (n=16) | 1.004 [0.994,1.012] REPORT (n=16) | 1.034 [1.020,1.050] REPORT (n=16) | 1.007 [0.997,1.018] REPORT (n=16) | 1.037 [1.028,1.048] REPORT (n=16) |
| oldest_ready_ns | 1.030 [1.017,1.043] REPORT (n=16) | 1.003 [0.995,1.012] REPORT (n=16) | 1.034 [1.018,1.052] REPORT (n=16) | 1.007 [0.995,1.017] REPORT (n=16) | 1.037 [1.026,1.048] REPORT (n=16) |
| held_read_ns_per_op | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) |
| rss_peak_kb | 0.986 [0.964,1.009] REPORT (n=16) | 1.013 [0.986,1.044] REPORT (n=16) | 0.999 [0.972,1.026] REPORT (n=16) | 1.012 [0.984,1.039] REPORT (n=16) | 0.998 [0.973,1.022] REPORT (n=16) |

guard: FLAT peak/total=1.000, hit_med=0.717, rss=measured; TIERED-0 peak/total=1.000, hit_med=0.695, rss=measured; TIERED-20 peak/total=1.000, hit_med=0.706, rss=measured; TIERED-50 peak/total=1.000, hit_med=0.701, rss=measured

## L4_W16 — status=OK rounds_used=16/16

| metric | TIERED-0 vs FLAT | TIERED-20 vs TIERED-0 | TIERED-20 vs FLAT | TIERED-50 vs TIERED-0 | TIERED-50 vs FLAT |
|---|---|---|---|---|---|
| makespan_ns | 1.031 [0.911,1.167] NO_DIFF (n=16) | 0.983 [0.868,1.111] NO_DIFF (n=16) | 1.013 [0.927,1.110] NO_DIFF (n=16) | 0.948 [0.854,1.056] NO_DIFF (n=16) | 0.977 [0.854,1.098] NO_DIFF (n=16) |
| tp | 0.970 [0.854,1.099] NO_DIFF (n=16) | 1.017 [0.894,1.151] NO_DIFF (n=16) | 0.987 [0.903,1.084] NO_DIFF (n=16) | 1.055 [0.945,1.163] NO_DIFF (n=16) | 1.024 [0.911,1.154] NO_DIFF (n=16) |
| dropped_overflow | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] NO_DIFF (n=16) |
| constructed | 1.047 [0.842,1.276] NO_DIFF (n=16) | 0.906 [0.718,1.170] NO_DIFF (n=16) | 0.949 [0.781,1.165] NO_DIFF (n=16) | 0.938 [0.709,1.227] NO_DIFF (n=16) | 0.981 [0.787,1.210] NO_DIFF (n=16) |
| c0_p95_ns | 1.099 [0.904,1.332] REPORT (n=16) | 0.971 [0.811,1.162] REPORT (n=16) | 1.067 [0.901,1.260] REPORT (n=16) | 0.919 [0.802,1.068] REPORT (n=16) | 1.010 [0.832,1.229] REPORT (n=16) |
| c1_p95_ns | 1.099 [0.912,1.324] REPORT (n=16) | 0.971 [0.815,1.146] REPORT (n=16) | 1.067 [0.897,1.260] REPORT (n=16) | 0.919 [0.807,1.063] REPORT (n=16) | 1.010 [0.822,1.246] REPORT (n=16) |
| c2_p95_ns | 1.099 [0.907,1.314] REPORT (n=16) | 0.971 [0.814,1.165] REPORT (n=16) | 1.067 [0.899,1.263] REPORT (n=16) | 0.919 [0.799,1.060] REPORT (n=16) | 1.010 [0.824,1.233] REPORT (n=16) |
| oldest_ready_ns | 1.098 [0.913,1.319] REPORT (n=16) | 0.971 [0.816,1.157] REPORT (n=16) | 1.065 [0.896,1.257] REPORT (n=16) | 0.920 [0.804,1.061] REPORT (n=16) | 1.010 [0.826,1.241] REPORT (n=16) |
| held_read_ns_per_op | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 1.091 [1.000,1.242] REPORT (n=16) | 1.091 [1.000,1.242] REPORT (n=16) |
| rss_peak_kb | 1.000 [0.956,1.049] REPORT (n=16) | 0.980 [0.931,1.029] REPORT (n=16) | 0.980 [0.927,1.035] REPORT (n=16) | 0.993 [0.951,1.038] REPORT (n=16) | 0.993 [0.951,1.031] REPORT (n=16) |

guard: FLAT peak/total=0.500, hit_med=0.999, rss=measured; TIERED-0 peak/total=0.500, hit_med=0.999, rss=measured; TIERED-20 peak/total=0.500, hit_med=0.999, rss=measured; TIERED-50 peak/total=0.500, hit_med=0.999, rss=measured

## L4_W4 — status=OK rounds_used=16/16

| metric | TIERED-0 vs FLAT | TIERED-20 vs TIERED-0 | TIERED-20 vs FLAT | TIERED-50 vs TIERED-0 | TIERED-50 vs FLAT |
|---|---|---|---|---|---|
| makespan_ns | 0.972 [0.864,1.103] NO_DIFF (n=16) | 0.934 [0.784,1.103] NO_DIFF (n=16) | 0.907 [0.792,1.042] NO_DIFF (n=16) | 1.043 [0.932,1.172] NO_DIFF (n=16) | 1.013 [0.903,1.129] NO_DIFF (n=16) |
| tp | 1.029 [0.907,1.167] NO_DIFF (n=16) | 1.071 [0.917,1.266] NO_DIFF (n=16) | 1.102 [0.968,1.267] NO_DIFF (n=16) | 0.959 [0.856,1.079] NO_DIFF (n=16) | 0.987 [0.880,1.095] NO_DIFF (n=16) |
| dropped_overflow | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] NO_DIFF (n=16) |
| constructed | 1.055 [0.927,1.224] NO_DIFF (n=16) | 1.044 [0.931,1.202] NO_DIFF (n=16) | 1.102 [0.972,1.250] NO_DIFF (n=16) | 1.007 [0.914,1.122] NO_DIFF (n=16) | 1.063 [0.965,1.172] NO_DIFF (n=16) |
| c0_p95_ns | 0.970 [0.852,1.101] REPORT (n=16) | 0.930 [0.783,1.097] REPORT (n=16) | 0.902 [0.784,1.041] REPORT (n=16) | 1.044 [0.929,1.180] REPORT (n=16) | 1.013 [0.902,1.145] REPORT (n=16) |
| c1_p95_ns | 0.970 [0.863,1.099] REPORT (n=16) | 0.930 [0.783,1.091] REPORT (n=16) | 0.902 [0.780,1.036] REPORT (n=16) | 1.044 [0.923,1.182] REPORT (n=16) | 1.013 [0.899,1.140] REPORT (n=16) |
| c2_p95_ns | 0.970 [0.857,1.102] REPORT (n=16) | 0.930 [0.778,1.092] REPORT (n=16) | 0.902 [0.786,1.036] REPORT (n=16) | 1.044 [0.925,1.180] REPORT (n=16) | 1.013 [0.905,1.137] REPORT (n=16) |
| oldest_ready_ns | 0.971 [0.852,1.109] REPORT (n=16) | 0.929 [0.779,1.099] REPORT (n=16) | 0.902 [0.786,1.039] REPORT (n=16) | 1.044 [0.920,1.186] REPORT (n=16) | 1.013 [0.908,1.135] REPORT (n=16) |
| held_read_ns_per_op | 1.091 [1.000,1.242] REPORT (n=16) | 0.917 [0.805,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) | 0.917 [0.805,1.000] REPORT (n=16) | 1.000 [1.000,1.000] REPORT (n=16) |
| rss_peak_kb | 0.996 [0.981,1.012] REPORT (n=16) | 1.012 [1.000,1.025] REPORT (n=16) | 1.008 [0.996,1.021] REPORT (n=16) | 1.010 [0.999,1.021] REPORT (n=16) | 1.006 [0.996,1.017] REPORT (n=16) |

guard: FLAT peak/total=0.125, hit_med=1.000, rss=measured; TIERED-0 peak/total=0.125, hit_med=1.000, rss=measured; TIERED-20 peak/total=0.125, hit_med=1.000, rss=measured; TIERED-50 peak/total=0.125, hit_med=1.000, rss=measured

## 分解裁决口径（PREREG §4，无跨臂混合门）

- TIERED-0 vs FLAT = 分层账本实现开销；
- TIERED-20/50 vs TIERED-0 = 保底语义成本；TIERED-x vs FLAT = 端到端净值（只报告）；
- per-class p95 与拒收 = 保底是否真保护目标类（证据列）；held_read/RSS 只报告不设门；
- W4/W16 分开裁决不外推。

