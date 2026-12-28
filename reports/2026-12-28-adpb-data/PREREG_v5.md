# ADP-B 预注册配对 A/B 实验（PREREG v5，采数前冻结）

冻结时点：正式采数开始前（v2 取代 v1，修订原因见文末，v1 从未跑过任何正式数据）。
本文 SHA256 记录于 `PREREG.sha256`。所有 5 臂在**同一 Rust 二进制内运行期切换**（零跨编译差异）。

## 1. 实验臂（全部 `StaticWeightTier`、`k=4`、`weight_tiers=1`、OS 线程数 = `W`、`fairness_dispatch_cap=Some(64)`、`initial_queue_capacity_per_bucket=256`）
- `Q4`：`BoundedStickyImmersion { max_batch_q: 4, max_slice_t: 1ms }`（短批静态）
- `Q32`：`BoundedStickyImmersion { max_batch_q: 32, max_slice_t: 5ms }`（中批静态，经典甜点位）
- `Q128`：`BoundedStickyImmersion { max_batch_q: 128, max_slice_t: 20ms }`（长批静态）
- `SFIFO`：`StickyFIFO`（无粘滞上限静态）
- `ADPB`：`BoundedStickyImmersion { max_batch_q: 4, max_slice_t: 1ms }` + `.adaptive_q_control(AdaptiveQControlConfig::new(vec![4,8,16,32,64,128]))`（**完全默认参数，不为任何负载单独调参**）
  - `new()` 冻结默认（v2 修订后）：`window_ns=10ms`、`min_samples=16`、`persist_down=2`、`redline_windows=2`、`cooldown_valid_windows=2`、`min_dwell_valid_windows=2`、`trial_valid_windows=3`、`probe_gap_base_windows=6`、`probe_gap_jitter_windows=4`、`switch_budget_per_epoch=8`、`epoch_valid_windows=64`、`pressure_fair_ratio_permille=5`、`q_bind_switch_permille_min=20`。

## 2. 负载模型与 8 个负载格
**稳态有界积压模型**：主线程用 `submit_batch`（每批 128 任务）提交；当在途未完成任务数 ≥ `backlog_cap = max(W*64, 512)` 时，主线程在 `TaskHandle::wait` 的 Condvar 上阻塞等待最老任务完成（不占 CPU、不持 `sched_mu`）再放下一批。任务完成延迟用预分配 `AtomicU64` 槽位直写（无互斥锁、无 Vec 扩容）。末批提交后全部 `wait` 完成为止计 `wall_ns`，`tp = n_tasks / wall_s`（makespan 吞吐）。
- 每类任务在 worker TLS 维护 scratch 缓冲：当当前任务类别与上一次处理的类别不同时执行 `ctx_cost_iters` 次伪随机依赖访存（模拟类别上下文切换/重装开销），随后执行固定小计算体（ctx 负载 160 iters，flood 类 0 为 240 iters 稀疏类 160 iters）。
- 8 格：
  1. `ctx_c0_w16`（类均匀伪随机，ctx=0，W=16，1.5M 任务）：纯计算零上下文成本对照。
  2. `ctx_c2_w16`（ctx=600 iters，W=16，1.5M 任务）：中等局部性。
  3. `ctx_c10_w16`（ctx=3000 iters，W=16，900k 任务）：强局部性。
  4. `ctx_c2_w4`（ctx=600 iters，W=4，1M 任务）：低并发局部性。
  5. `flood_c0_w16`（类 0 占 75%、类 1..3 各 ~8.3%，ctx=0，W=16，1.2M 任务）：纯公平护栏对照。
  6. `flood_c2_w16`（同上但 ctx=600，W=16，1.2M 任务）：局部性+公平主战场。
  7. `flood_c2_w4`（同上但 ctx=600，W=4，600k 任务）：低并发洪泛。
  8. `pulse_c2_w16`（4 个突发段，段内 75% 为轮换热点类，段间提交端停 40ms，ctx=600，W=16，1.2M 任务）：相位突变稳定性。

## 3. 顺序、样本量与剔除规则
- 每格 **20 个完整区组**（4 套 5×5 拉丁方，固定种子），每区组 5 臂各跑一次独立子进程。
- 剔除规则：仅当运行区组前后检测到 `rustc.exe` 或 `cargo.exe` 进程（外部编译污染）或子进程非零退出时丢弃整区组重跑；不设按指标好坏剔除。
- 每格最多尝试 `4*20+20=100` 个区组；不足 20 但 ≥10 干净区组则按实际数出数并标注样本量，<10 标 `INCONCLUSIVE`。

## 4. 统计方法
- 每格每臂求 20 个区组值的**中位数**；ADPB vs 静态臂比值用**区组 bootstrap**（2000 次有放回重抽区组，每次在抽中区组上算「ADPB 中位数 / 静态臂中位数」，取 2.5%/97.5% 分位作 95% CI，种子 20261228）。只取 5 臂齐全的完整区组。
- `tp` 比值 >1 为 ADPB 更快；CI 下限 >1.00 判显著胜、上限 <1.00 判显著负、跨 1 判 `NO_DIFF`。
- `sparse_p95 = max(c1_p95, c2_p95, c3_p95)`，比值 <1 为 ADPB 尾延迟更低；CI 上限 <1 判显著更低、下限 >1 判显著更高、跨 1 判 `NO_DIFF`。

## 5. 预注册假设与判据
- **H1（局部性收益 vs 短批 Q4）**：`ctx_c2_w16` 与 `ctx_c10_w16` 上 `ADPB/Q4` 吞吐比值中位估计 ≥1.05 且 95% CI 下限 >1.00。
- **H2（跨负载稳健接近最优静态 q*）**：每格 `q*` = 4 个静态臂中吞吐中位最高者，8 格 `ADPB_tp / q*_tp` 几何均值 GM ≥ 0.97 且最低一格比值 ≥ 0.90。
- **H3（洪泛公平 vs 长批 + 吞吐护栏）**：在 `flood_c0_w16` 与 `flood_c2_w16` 上，对 `sparse_p95` 对比吞吐更优的长批臂（`Q128`/`SFIFO` 中位 tp 较高者）与对 `tp` 对比 `Q32` 分别出数并如实列两维结果。
- **H4（机制真实行使）**：ADPB `q_windows` 中位数 >0；`ctx` 格 `probe_started` 中位数 >0 或如实说明 q 未绑定；`flood` 格 `pressure_downs/redline_drops` 或试次活动如实报计数。

## 6. 决策纪律
- 原样汇报赢/平/输，不改阈值、不藏输格。
- ADP-B 是 opt-in 新 API、默认关：默认关闭零回归是合入的底线条件；性能收益结论按实测如实写。

## 附：v1 → v2 修订说明（均在正式采数前完成，未接触正式数据）
1. 负载模型由「单线程无上限灌 40–60 万任务」改为「有界积压块提交 + Condvar 背压 + 无锁原子槽位延迟测量」：v1 smoke 发现旧模型把 5 个静态臂全部压死在 ~0.16M/s 的提交端 `sched_mu` 准入锁争抢瓶颈（四静态臂 tp 几乎一字不差），且每任务全局 Mutex 记录延迟造成二次锁瓶颈，测不出调度器差异。
2. ADP-B `new()` 默认探测节奏参数（`cooldown=3→2`、`probe_gap_base=16→6`、`probe_gap_jitter=8→4`）在 smoke 后提前调整：10ms 窗口下原值使一次升档周期 ~220ms、5 档爬升超 1 秒，控制器在秒级任务内卡在阶梯底部。同时实现侧在正式采数前削除了 ADP-B-only 模式白背的 ADP-A 利用率账本逐 pop settle 与逐 submit latch 开销。

## 附2：v2 → v3 修订（正式采数前）
1. 默认  250→80：smoke 显示 4→8 档 Commit 后自然换盆率已降到 ~137‰，250‰ 门槛在 q>=8 后永久锁死升档；80‰ 仍要求 ≥8% 换盆活动但不再截断上升空间。
2. 各格任务数放大 ~3.5×（至 ~1.5–2s/轮、150–200 窗口），保证足够爬完 5 档阶梯。同时修正 harness 内层循环误用外层  导致洪泛类全落类 0 的夹具 bug。

## 附3：v3 → v4 修订（正式采数前）
1. 默认 `q_bind_switch_permille_min` 80→20：v3 smoke 显示升到 q=16 后自然换盆率降至 ~52–88‰，80‰ 门限在 q>=16 后提前截断上升空间；20‰ 只排除换盆极少的非绑定情形，真正收益交由试次期「换盆率降 ≥5% 且吞吐降幅 ≤3%」裁决。
2. 洪泛格观测事实申报：开启 `fairness_dispatch_cap=Some(64)` 后 floor 每 ≤64 次派发兜底服务全局最老任务，10ms 窗口内稀疏类通常获得数百次兜底 pop，因此洪泛格 `pressure_downs`/`redline_drops` 为 0 属公平护栏已兜底的真实行为（H4 据此如实申报，不硬凑非零）。

## 附4：v4 → v5 修订（修复产品控制器楔死缺陷后重跑正式，v4 正式结果保留于 results/formal.* 不覆盖）
实验 1 首版正式数据显示 ADPB 在全部 8 格停滞于 q=16（probe_started 中位 2、pressure_downs 0），根因查明为控制器逻辑缺陷：原 `under_served` 含窗末新到未服务伪影，交替压力窗使 `down_streak` 永不到 2 而 `codel_quiet_streak` 永不到 3，双计数夹死使探测永久无法启动。修复：① 压力/红线判定增加 `tag_backlog_start[c] > 0`（窗口起点即已有积压）+ `pressure_fair_ratio_permille` 250→5（约 1.25% 公平份额以下的真服务剥夺）；② 探测启动改 `codel_quiet_streak >= 1`（当前无压力且冷却已过即可，间歇单窗压力只顺延一窗 Hold，绝不永久楔死）；新增 `qcfg_intermittent_pressure_never_wedges_probes` 判别单测。

## 附4：v4 → v5 修订（修复产品控制器楔死缺陷后重跑正式，v4 正式结果保留于 results/formal.* 不覆盖）
实验 1 首版正式数据显示 ADPB 在全部 8 格停滞于 q=16（probe_started 中位 2、pressure_downs 0），根因查明为控制器逻辑缺陷：原 `under_served` 含窗末新到未服务伪影，交替压力窗使 `down_streak` 永不到 2 而 `codel_quiet_streak` 永不到 3，双计数夹死使探测永久无法启动。修复：① 压力/红线判定增加 `tag_backlog_start[c] > 0`（窗口起点即已有积压）+ `pressure_fair_ratio_permille` 250→5（约 1.25% 公平份额以下的真服务剥夺）；② 探测启动改 `codel_quiet_streak >= 1`（当前无压力且冷却已过即可，间歇单窗压力只顺延一窗 Hold，绝不永久楔死）；新增 `qcfg_intermittent_pressure_never_wedges_probes` 判别单测。
