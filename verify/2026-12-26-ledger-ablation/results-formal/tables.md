# Wave 1 账本形态消融（T0/T1/T2）汇总

## L3_W16 — status=OK rounds_used=16/16 l3_valid=16

| metric | M1 vs M0 | M2 vs M0 |
|---|---|---|
| makespan_ns | 1.022 [0.974,1.095] NO_DIFF (n=16) | 1.102 [1.054,1.181] S_SLOWER (n=16) |
| tp | 0.978 [0.917,1.026] NO_DIFF (n=16) | 0.908 [0.849,0.949] S_SLOWER (n=16) |
| dropped_overflow | 1.045 [0.977,1.165] NO_DIFF (n=16) | 1.136 [1.073,1.254] S_SLOWER (n=16) |
| constructed | 1.045 [0.976,1.168] NO_DIFF (n=16) | 1.136 [1.072,1.255] S_SLOWER (n=16) |
| held_read_ns_per_op | 0.958 [0.771,1.242] REPORT (n=16) | 0.878 [0.707,1.091] REPORT (n=16) |

guard: M0 peak/total=1.000, hit_med=0.931; M1 peak/total=1.000, hit_med=0.931; M2 peak/total=1.000, hit_med=0.924

## L3_W4 — status=OK rounds_used=16/16 l3_valid=16

| metric | M1 vs M0 | M2 vs M0 |
|---|---|---|
| makespan_ns | 0.996 [0.990,1.002] NO_DIFF (n=16) | 0.976 [0.968,0.985] NO_DIFF (n=16) |
| tp | 1.004 [0.998,1.010] NO_DIFF (n=16) | 1.025 [1.015,1.034] NO_DIFF (n=16) |
| dropped_overflow | 1.026 [0.997,1.052] NO_DIFF (n=16) | 0.998 [0.973,1.026] NO_DIFF (n=16) |
| constructed | 1.026 [0.998,1.051] NO_DIFF (n=16) | 0.998 [0.972,1.025] NO_DIFF (n=16) |
| held_read_ns_per_op | 0.958 [0.878,1.000] REPORT (n=16) | 0.958 [0.878,1.000] REPORT (n=16) |

guard: M0 peak/total=1.000, hit_med=0.718; M1 peak/total=1.000, hit_med=0.710; M2 peak/total=1.000, hit_med=0.721

## L4_W16 — status=OK rounds_used=16/16

| metric | M1 vs M0 | M2 vs M0 |
|---|---|---|
| makespan_ns | 0.970 [0.913,1.013] NO_DIFF (n=16) | 0.994 [0.979,1.010] NO_DIFF (n=16) |
| tp | 1.031 [0.987,1.097] NO_DIFF (n=16) | 1.006 [0.990,1.022] NO_DIFF (n=16) |
| dropped_overflow | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] NO_DIFF (n=16) |
| constructed | 1.050 [0.867,1.263] NO_DIFF (n=16) | 1.108 [0.904,1.343] NO_DIFF (n=16) |
| held_read_ns_per_op | 0.958 [0.878,1.000] REPORT (n=16) | 0.958 [0.878,1.000] REPORT (n=16) |

guard: M0 peak/total=0.500, hit_med=0.999; M1 peak/total=0.500, hit_med=0.999; M2 peak/total=0.500, hit_med=0.999

## L4_W4 — status=OK rounds_used=16/16

| metric | M1 vs M0 | M2 vs M0 |
|---|---|---|
| makespan_ns | 0.994 [0.987,1.003] NO_DIFF (n=16) | 1.004 [0.994,1.014] NO_DIFF (n=16) |
| tp | 1.006 [0.997,1.014] NO_DIFF (n=16) | 0.996 [0.986,1.006] NO_DIFF (n=16) |
| dropped_overflow | 1.000 [1.000,1.000] NO_DIFF (n=16) | 1.000 [1.000,1.000] NO_DIFF (n=16) |
| constructed | 0.989 [0.898,1.110] NO_DIFF (n=16) | 1.063 [0.965,1.202] NO_DIFF (n=16) |
| held_read_ns_per_op | 1.000 [1.000,1.000] REPORT (n=16) | 1.044 [1.000,1.139] REPORT (n=16) |

guard: M0 peak/total=0.125, hit_med=1.000; M1 peak/total=0.125, hit_med=1.000; M2 peak/total=0.125, hit_med=1.000

## T2 选型裁决（PREREG §4）

- **ESCALATE_GATE2** — M2 shows repeatable net benefit (throughput S_FASTER or held_read CI excludes 1)

