# Wave 1 账本形态消融 T0/T1/T2 预注册（采数前冻结）

冻结时刻: 2026-12-26（采数开始前）。基线: `verify/2026-12-26-wavelab/wt` @ `a77f76d3794ab6fbb16509c9e84f345f8435b130`（branch feature/tiered-ledger-modes，含 `LedgerMode` 三形态与 `TieredByteBudget::with_ledger_mode`）。
本文件 sha256 于冻结时写入 `PREREG.sha256`；冻结后禁改负载/阈值/轮数/停止规则/裁决规则。

## 1. 目的与三臂

目的（Wave 1 消融）：区分全局 `held` 总账三种维护形态的热路径成本——

- **T0 双 CAS**（M0 = `LedgerMode::GlobalCap`）：源账本 CAS 过顶后，再以 `held<=total` 过滤 CAS 确认（Phase 3 产品形态，默认）；
- **T1 计数写争用**（M1 = `LedgerMode::CounterOnly`）：源账本 CAS 即准入，`held` 仅以无条件 `fetch_add`/checked `fetch_sub` 维护 O(1) 观测计数；
- **T2 零全局 RMW**（M2 = `LedgerMode::Aggregated`）：热路径零全局读改写，`held()` 改为 Σ源账本聚合读数（静息精确、并发近似）。

冻结配置 = Phase 3 产品形态 **C0P0B1** 口径：C0 产品默认 `ThreadPool`；P0 单共享池（单 participant，对象 256KiB）；reserve 比例 = Phase 3 `RESERVE_PCT[0]`=25%（`floor(total*25%/256KiB)*256KiB` = 2MiB）；`elastic_enabled=true`（elastic 容量 = total−reserve = 6MiB）；L3/L4 负载定义与 pool_caps/batch 折算**逐行照抄** phase3 模板（改轴不改负载）。三臂唯一差异 = `TieredByteBudget::new(total, &specs)` → `with_ledger_mode(total, &specs, mode)` 一处。

三臂 = M0/M1/M2，每臂独立子进程运行；进程内先跑 1 轮预热（不采数）再采数。
硬断言（全臂全轮，任一违反 = 该 cell 判 FAIL 停报，产品 bug 不进统计裁决）：`held<=total` 零违反、完成守恒（completed==N/类、零丢零重）、静息 `held()==Σ idle×size`、reserve 零隔离违反、M1/M2 `rejected_global_cap()==0`（结构性不可达，C1 证明）。

## 2. 负载与单元格（照抄 Phase 3）

| cell | 场景 | 冻结参数 |
|---|---|---|
| L3_W16 / L3_W4 | 紧内存争抢 | 总预算 8 MiB < 峰值需求，持续超额申领；N=18000/轮；类占比 [70,20,10]%；统一 1KiB 轻触摸；每任务借满本类 9 MiB（36×256KiB）持有至任务末归还 |
| L4_W16 / L4_W4 | 紧内存非争抢 | 同 8 MiB 预算但需求低于预算（测账本形态固定成本，预期 NO_DIFF）；N=12000；`dropped_overflow` 预期全臂 0 |

工作档：L3 全中档 80µs、L4 全轻档 20µs（spin 校准；Phase 3 冻结档 [20,80,300] 照抄）。W∈{16,4}。
进程纪律（照抄 Phase 3）：每轮前后进程表快照（CreateToolhelp32Snapshot/tasklist）校验 cargo/rustc==0，发现重叠轮丢弃重采并计入台账。

## 3. 采样与统计（冻结）

- 每格目标 **16 干净轮**；轮内 3 臂按**预生成平衡随机序**执行（3!=6 排列，轮内每臂恰一次）；臂间配对按轮下标。
- L3 争抢成立判据（沿用 Phase 3，基线臂改 M0）：该轮 **M0 臂 `dropped_overflow>0`** 才算有效轮；≥16 个有效轮，最多 24 轮，凑不满 = 该 cell `INCONCLUSIVE` 停手。
- 配对口径：**M1/M2 vs M0 按轮配对 log-ratio，2000 次 bootstrap 95% 百分位 CI**；`S_FASTER` iff CI_high<0.970，`S_SLOWER` iff CI_low>1.030，否则 `NO_DIFF`（better=higher 指标按镜像阈值 2−θ）。无交互项、无主效应，纯两两配对。
- 指标：makespan→吞吐（主，lower better）、tp（higher better）、`dropped_overflow`（ratio_smooth，+1 平滑，lower better）、`constructed`（lower better）；护栏照抄 phase3 CSV 全列（每类 ready p50/p95/p99/max、`cache_hit_rate`、峰值 held、close/join 时间等）。
- **held_read 观测列（新增）**：负载完成静息后，循环 `held_read_iters=100000` 次 `budget.held()` 取墙钟均值 ns/op（`Instant` 计时；累加值喂 `std::hint::black_box` 防优化）。只报点估计（几何均值 ratio）+ bootstrap CI，**不设裁决门槛**。
- 预注册明示省略 RSS 采集（Windows 子进程模型），以逻辑字节账本为内存护栏（`held<=total` 硬断言）。

## 4. 裁决规则（冻结）

- 判据按格按臂（M1 vs M0、M2 vs M0 两两配对）：makespan/tp/dropped_overflow/constructed 各自 S_FASTER/S_SLOWER/NO_DIFF；held_read 只报 CI。
- **目标裁决（T2 选型）**：M2 相对 M0 **无可重复净收益**（吞吐方向指标 CI 跨 1 **且** held_read 热路径 CI 跨 1）⇒ **保留 T0**（`LedgerMode::GlobalCap`）为默认。反之若 M2 吞吐 `S_FASTER` 或 held_read CI 不跨 1，且护栏全绿 ⇒ 数据升级 Gate 2 讨论。
- M1 仅为机理对照（分离「源 CAS 争用 vs 全局过滤 CAS」归因），不单独触发选型；M1 若 S_SLOWER（观测计数写反成净负担）如实披露。
- L4 出现 S_SLOWER = 账本形态固定成本超预期，如实写并限定（沿用 Phase 3 G-B 纪律）。
- 硬断言违反（§1）→ 停报走产品修复流程，不进统计。

## 5. 产物

- 原始 CSV/JSON：`verify/2026-12-26-ledger-ablation/results/`；汇总与裁决：同目录 `summary.json` + `tables.md`（`tools/summarize.py`）。
- 冒烟数据（`TRACKR_SMOKE=1` 环境门，`results-smoke/`，带 SMOKE 哨兵文件）**永不进统计**；summarize 遇 SMOKE 哨兵拒绝出正式表（除非显式 `--allow-smoke`）。
- 正式门禁反向生效：`TRACKR_SMOKE=1` 在环境里时 bench（正式）拒绝启动。
