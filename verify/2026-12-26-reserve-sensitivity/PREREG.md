# Wave 2 reserve 比例敏感性 FLAT/TIERED-0/TIERED-20/TIERED-50 预注册（采数前冻结）

冻结时刻: 2026-12-26（采数开始前）。基线: `verify/2026-12-26-wavelab/wt` @ `a77f76d3794ab6fbb16509c9e84f345f8435b130`（branch feature/tiered-ledger-modes）。
本文件 sha256 于冻结时写入 `PREREG.sha256`；冻结后禁改负载/阈值/轮数/停止规则/裁决规则。
整改设计 #344 §D 冻结口径；P0 单参与者形态换算由 PM 裁定（无 [25,15,10] 多层分配问题）。

## 1. 目的与四臂

目的（Wave 2 敏感性）：区分 **reserve 保底比例** 对 TieredByteBudget 路径的影响，并把
「分层账本本身的实现开销」与「保底语义的成本」**分解开**——

- **FLAT**：共享 `ByteBudget` 先到先得（Phase 3 B0 形态，`with_shared_byte_quota`，无分层账本）；
- **TIERED-0**：`TierSpec{reserved_bytes:0, elastic_enabled:true}`——全走 elastic，
  分层账本固定开销对照（与 FLAT 只差账本形态，无保底语义）；
- **TIERED-20**：reserve_pct=20（总预算 20% 保底给该 participant，`floor` 到整件）；
- **TIERED-50**：reserve_pct=50（设计 §D 产品形态原值）。

三 TIERED 臂共用同一构造代码（`TieredByteBudget::with_ledger_mode(total, &specs,
LedgerMode::GlobalCap)`），仅 reserve_pct 档位分叉。**账本模式冻结
`LedgerMode::GlobalCap`**（Wave 1 裁决 KEEP_T0）。

固定面（逐行照抄 Phase 3 C0P0B1）：C0 产品默认 `ThreadPool`；P0 单共享池（单
participant，对象 256KiB）；K=3 类；总预算/对象分布/到达序列/worker 数/基准代码
与 Phase 3 C0P0B1 一致（pool_caps/batch 折算/L3/L4 负载逐行照抄）。

排除项：设计里的 TIERED-20-ALT-DISTRIBUTION 属 P1 形态研究臂，本轮**排除**。

## 2. 负载与单元格（照抄 Phase 3 / Wave 1 消融）

| cell | 场景 | 冻结参数 |
|---|---|---|
| L3_W16 / L3_W4 | 紧内存争抢 | 总预算 8 MiB < 峰值需求，持续超额申领；N=18000/轮；类占比 [70,20,10]%；统一 1KiB 轻触摸；每任务借满本类 9 MiB（36×256KiB）持有至任务末归还 |
| L4_W16 / L4_W4 | 紧内存非争抢 | 同 8 MiB 预算但需求低于预算（预期 NO_DIFF 主导）；N=12000；`dropped_overflow` 预期全臂 0 |

工作档：L3 全中档 80µs、L4 全轻档 20µs（spin 校准；Phase 3 冻结档 [20,80,300] 照抄）。W∈{16,4}。
进程纪律（照抄 Phase 3）：每轮前后进程表快照（CreateToolhelp32Snapshot/tasklist）校验 cargo/rustc==0，发现重叠轮丢弃重采并计入台账。

## 3. 采样与统计（冻结）

- 每格目标 **16 干净轮**；轮内 **4 臂按预生成平衡随机序**执行（4!=24 排列空间，种子化 Fisher-Yates，轮内每臂恰一次）；臂间配对按轮下标。
- L3 争抢成立判据（沿用，基线臂 = FLAT）：该轮 **FLAT 臂 `dropped_overflow>0`** 才算有效轮；≥16 个有效轮，最多 24 轮，凑不满 = 该 cell `INCONCLUSIVE` 停手。
- 配对口径：**按轮配对 log-ratio，bootstrap 2000 次 95% 百分位 CI**；`S_FASTER` iff CI_high<0.970，`S_SLOWER` iff CI_low>1.030，否则 `NO_DIFF`（better=higher 指标按镜像阈值 2−θ）。无交互项、无主效应，纯两两配对。
- 裁决指标（设门）：makespan→吞吐（主，lower better）、tp（higher better）、`dropped_overflow`（ratio_smooth，+1 平滑，lower better）、`constructed`（lower better）；护栏照抄 CSV 全列（每类 ready p50/p95/p99/max、`cache_hit_rate`、峰值 held、close/join 时间等）。
- **held_read 观测列**：负载完成静息后，循环 `held_read_iters=100000` 次 `budget.held()` 取墙钟均值 ns/op（`Instant` 计时；累加值喂 `std::hint::black_box` 防优化）。**只报点估计（几何均值 ratio）+ bootstrap CI，不设裁决门槛**。
- **RSS 列（新增，只报不设门）**：子进程轮采集——父进程 spawn 子进程后对其 PID 按 `rss_poll_ms=10` 轮询 `GetProcessMemoryInfo`（K32，kernel32），取运行期峰值 working set（KB）回填 `rss_peak_kb`。0 = 未捕获哨兵（进程内轮、首采样前退出、非 Windows），summarize 报 `Not captured`，**不冒充测量值**。若冒烟显示采样不可行，正式报告写明 `Not measured` 及原因（本 harness 已实现子进程 PID 采样，预期可行）。

## 4. 裁决规则（冻结）

- **分解裁决（无跨臂混合门，实现开销与语义成本分开报告）**：
  - **TIERED-0 vs FLAT = 分层账本实现开销**；
  - **TIERED-20/50 vs TIERED-0 = 保底语义成本**；
  - TIERED-20/50 vs FLAT = 端到端净值（上述两者叠加，只报告不单独立裁决）；
  - **per-class p95 与拒收 = 保底是否真保护目标类**（证据列，REPORT 不设门）。
- 判据按格按配对（上列配对各出 verdict 表）：makespan/tp/dropped_overflow/constructed 各自 S_FASTER/S_SLOWER/NO_DIFF。
- **held_read / RSS 只报告不设门**。
- **W4/W16 分开裁决不外推**（单 worker 档的结论不迁移到另一档）。
- 硬断言（全臂全轮，任一违反 = 该 cell 判 FAIL 停报，产品 bug 不进统计裁决）：`held<=total` 零违反、完成守恒（completed==N/类、零丢零重）、静息 `held()==Σ idle×size`；TIERED 臂另加 reserve 零隔离违反、elastic/reserved 子账各受顶。

## 5. 产物

- 原始 CSV/JSON：`verify/2026-12-26-reserve-sensitivity/results/`；汇总与裁决：同目录 `summary.json` + `tables.md`（`tools/summarize.py`）。
- 冒烟数据（`TRACKR_SMOKE=1` 环境门，`results-smoke/`，带 SMOKE 哨兵文件）**永不进统计**；summarize 遇 SMOKE 哨兵拒绝出正式表（除非显式 `--allow-smoke`）。
- 正式门禁反向生效：`TRACKR_SMOKE=1` 在环境里时 bench（正式）拒绝启动。
