# PR #365 Gate 2 增量复审报告（Rev.3 / R3-C，b21f8a6 → 06abffa）

- 审查人：EldestBeaver（独立静态复审，全程未运行 cargo/rustc/测试二进制）
- 范围：上轮 9 项 finding 核销 + Rev.3.2/R3-C2 新契约符合性 + 新引入改动正确性
- 方法：通读 06abffa 全部差异（q_obs.rs 重写 749 行、q_shadow.rs +283、core.rs 4 处挂点、tiered_basin.rs 文档），交叉审计 `pending_total` 全部 5 个变更点、close_core/WorkerExitGuard 全路径、分类器纯函数逐行、全部新增测试判别力推演

## Critical

无。

## Important

无。

### 重点审查项裁决（PM 指定的守恒恒等式逐行推演）

**「先记账后闭窗」顺序核实：正确且必要，守恒恒等式在生产路径严格成立。**

恒等式 `backlog_start + arrivals == backlog_end + pops`（q_obs.rs:314-318，u128 全程）逐变更点审计：

1. `pending_total` 全 crate 恰 5 个变更点（grep 全源树穷尽）：core.rs:574（pop −1）、1378（批提交 +1）、1650（单提交 +1）、1969（退出守卫孤儿清理 −1）、2024（close(Cancel) 摘除 −1）。
2. **Open 态内每一笔变更均与计数器同临界区配对**：pop 的 −1（:574）与 pops/joint_pops 计数（q_obs.rs:405-410）在同一 `sched_mu` 临界区；提交的 +1 与 joint_arrivals 计数（core.rs:1664-1667 / :1399-1403）在同一临界区（批次 B1 循环到挂点之间无窗口闭合插入点——闭合只发生在 pop/claim-None 挂点，需同一把锁）。
3. **闭合时序**：pop 路径 pending 扣减（:574）→ 先计数（q_obs.rs:405-410）→ 后闭窗（:411 → :485）→ `backlog_end = pending_total` 读取（:486）——触发闭合的这笔 pop 同时进入扣减与计数，两侧同窗配对，恒等式精确成立。反证核实：若保留 Rev.2 的先闭窗后计数，则闭合窗 `backlog_end` 已含本笔扣减而 `pops` 缺本笔 → burst 中段闭合窗恒差 1 → 在新增规则 1 守恒闸下每个突发窗都被误判 `Stale`、吞掉 `BacklogSaturated` 主标签——实现者注释（q_obs.rs:406-409）所述机制属实，该重排是新增守恒闸的**必要前置**而非可选修饰。
4. **不配对扣减只发生于 Closing 态**：孤儿清理（:1969）仅在 WorkerExitGuard 最后 worker 退出置 `Closing(Drain)` 之后；close(Cancel) 摘除（:2024）在 `close_state = Closing(mode)` 赋值（core.rs:2007 区域）之后——两者均被守恒判据的作用域条件 `closed_while_open && !close_flush`（q_obs.rs:320，closed_while_open 定义 :490）正确排除，且测试 `classify_backlog_conservation_violation_stale`（q_obs.rs:630）把「同一失真数据 Closing 下不判 Stale」钉死。PM 担心的「submit 后未 pop 即闭窗 / 下窗初即 pop」交错：前者 arrivals 与 backlog_end 同向入账（恒等式两端同加）、后者计入新窗并与新窗 backlog_start 衔接——逐场景推演恒等式均成立，**无误标 Stale 风险**。
5. 个别任务取消不摘队列（`CancelledBeforeStart` 走 pop 路径结算，tiered_basin.rs:208 文档确证摘除仅在 close(Cancel)）——Open 态无第三类不配对扣减。

## 上轮 finding 核销（9/9 全部到位）

- **I-1 ✅**：分类器严格实现 Rev.3.2 + R3-C2 8 级顺序（q_obs.rs:304-400）：1 失真（overflow/rollback/守恒）→ 2 CloseFlush → 3 Coalesced（`≥2×window`）→ 4 `duration<window` Insufficient → 5 SupplyLimited（`claim_empty>0 || backlog_start<1 || backlog_end<1`，B_min 固定 1）→ 6 CompositionChanged（`s0>0 && arrivals≥min_arrivals && s>0` 且严格 `>`）→ 7 `pops<min_pops || arrivals<min_arrivals` Insufficient → 8 BacklogSaturated。与契约逐字一致。纯空闲窗回归单测 `classify_supply_limited_pure_idle_window`（q_obs.rs:691-714）**有判别力**：覆盖 backlog=0 与 backlog>0 两种纯空转形态，正向断言 SupplyLimited，且 `classify_supply_limited_beats_insufficient_low_pops`（:737）/`classify_composition_changed_beats_insufficient_low_pops`（:749）/`classify_insufficient_low_pops_without_supply_signals`（:772）把第 5/6/7 级相邻竞争全部钉死。
- **I-2 ✅**：`q_shadow_coexists_with_adp_a`（tests/q_shadow.rs:443+）先逐 handle `assert_eq!` 非超时终态 `WaitOutcome::Completed(i)`（:511-517，M-7 同点修复）→ `close(Drain)`（:518）→ `wait_until` 有界轮询双影记录（:519-523）→ 断言 + close-flush 快照存在（:529-532）。时序假设已消除，15 轮连绿可信（等待为事件驱动 + 20s 有界上界，双影闭合路径均确定：q_obs claim-None flush、ADP-A 限时 park 闭合 + 退出守卫兜底）。
- **M-1 ✅**：模块 rustdoc 明示「close-flush 后 drain 尾窗」契约（q_obs.rs:35-39），行为未改（符合上轮建议）。
- **M-2 ✅**：WorkerExitGuard 内 q_obs 兜底闭合与 ADP-A 块相邻（core.rs:1936-1943），独立读钟、只触 `s.q_obs`（零串账）；非最后 worker 退出时被 `close_flushed` 防重幂等短路；unwind 路径（close_state 刚被守卫置 Closing）产出 close_flush 终端中性快照，终窗不丢。
- **M-3 ✅**（超出建议强度）：drift 全链路 checked 化——`num.checked_add`、`checked_mul(1_000)`、`s.checked_mul(s0)` 任一溢出即保守返回 `CompositionChanged`（q_obs.rs:355-381），饱和低估残余角消除；`classify_u64_max_inputs_no_panic` 双形态覆盖。
- **M-4 ✅**：双影分支注释明示 idle 冷路径 3 次读钟、非调度输入（core.rs:1833-1835）。
- **M-5 ✅**：`claim_empty` rustdoc 与函数注释明示「含限时 park 超时唤醒后的真实重查认领」（q_obs.rs:127-129、417-421）。
- **M-6 ✅**：漂移测试注释算术已修正（980‰ = 19600·1000/20000，q_obs.rs:841-845），并补 2000‰ 上界用例（:856-861）。
- **M-7 ✅**：见 I-2。

## Rev.3 新契约符合性（逐项）

- `WindowQualification`：移除 `ExecutionSlotLimited`、新增 `TransitionContaminated`、保留 `Washout`（q_obs.rs:129-150）；分类器生产路径仅产生 7 个变体，两个保留位零产生点（逐行核对无构造）✅。同 PR 周期内未发布，无 semver 破坏。
- `QWindowSnapshot` 16 字段含 `joint_arrivals`/`joint_pops` `[u64;512]`（idx=`t*64+c`，`W_MAX=8 × K_MAX=64`，tiered_basin.rs:117/119）与 `transition_claims`（唯一写点为字面量 0，q_obs.rs:515）✅；`snapshot_size_budget` 测试把 8.2-8.4KB/槽、512 槽 ≈4.2-4.3MB、1024 槽 ≈8.5MB、基线滑环 64KB 留档闸死（q_obs.rs:1043-1063）✅。
- `QShadowConfig`：`min_arrivals`（三参构造取 `min_pops`，doc 如实）与 `ring_capacity`（默认 512，域 64..=1024）、drift 域 1..=2000（L1 距离 permille 上界论证写入 doc）全部入 `validate_ranges`（q_obs.rs:101-108）；`#[non_exhaustive]` + `Default` + `new` + `with_ring_capacity` 保留 ✅；builder 校验复用既有 `ConfigError` 变体不变 ✅。
- **批次跨 tier 入桶计数**：`q_obs_note_batch_arrivals_locked` 按 `cnt` 表逐 `(t,c)` 真实桶坐标累加 `joint_arrivals[t*K_MAX+c]`（q_obs.rs:426-442），`cnt` 在 submit_items_core 阶段 A' 与 B1 用同一 `(t,c)` 决议表达式且其间无状态变更（上轮已核）——多 tier 批次按桶精确、不混加 ✅；lib 守恒测试以跨 tier 单/批混合流断言 `joint_arrivals[0]==6`、`joint_arrivals[K_MAX+1]==5`（q_obs.rs:1246-1252），具判别力 ✅；单任务路径 idx 同布局（core.rs:1664-1667）✅。
- **小容量环形**：`q_shadow_small_ring_capacity_rejects_and_latches`（tests/q_shadow.rs:569+）ring_capacity=64 实测：恰存 64 份、窗序号 1..=64 互异、`ring_dropped` 持续增长、已存快照无锁存位不判 Stale、空闲窗 SupplyLimited——与 lib 单测 `ring_full_rejects_and_latches_stale` 分工清晰（执行器级看不见带锁存位的快照）✅；`push_snapshot` 满拒写 + `VecDeque::with_capacity` 一次预分配 ⇒ 运行期零扩容分配 ✅。
- **滚动基线**：`[[u64;512];16]` 定长滑环 + 运行和出栈，零分配（q_obs.rs:270-285）；均值 `sum/count` 除法无溢出（sum 为 u64 饱和和，见 Minor m-2）；全零基线返回 `None` 不判 drift（`baseline_all_zero_mean_returns_none`）✅。
- **隔离复审**：生产 q_obs.rs 零 `adp`/`ledger`/`q_limit=` 写点（grep 全文仅注释与同开测试）✅；`sticky.q_limit` 仍为闭合时只读（:494）✅；结算路径未动 ✅。
- 供给不足/饱和/joint 组成漂移集成测试三件套：`feed_until` 跨窗持续供给设计使饱和窗 arrivals 恰为一整批（mix 按类精确）；`q_shadow_joint_composition_detects_class_mix_change` 两阶段 [50,50]→[95,5] 同 tier 总量 6000 不变、联合向量 900‰ 判变——Rev.3 joint profile 核心验收点有真实端到端判别力（tier 级聚合在该场景 drift 恒 0，对照成立）✅。

## Minor

### m-1 `feed_until` 窗-批对齐假设在主线程 >5ms 停顿下退化（响亮失败，非静默）

- 位置：`skeleton-infra/tests/q_shadow.rs:82-114`（feed_until）+ :607-612（`changed.arrivals == 200` / joint sum == 200 断言）
- 场景：读 `windows_before` 与完成 `submit_batch` 之间若停顿超过窗长（5ms，加载 CI 下可能），该批落入下一窗与前批残留合并成双批窗。核心验收不受影响——已推演 L1 drift 对同 mix 缩放不变（基线 [100,100]/[200,200] 混合下相位 B 仍 900‰ 判变），但「最后一个 CompositionChanged 窗恰含一整批」的断言会响亮红（非假通过）。饱和测试各断言（≥8/≥1）对双批窗天然稳健不受影响。
- 最小修改：:607 放宽为 `assert!(changed.arrivals >= 200)` 或改断言 mix 比例（`joint_arrivals[0] >= 190 * arrivals / 200` 形态），消除批界耦合。

### m-2 基线运行和的饱和出栈残余角（理论不可达，与前轮 M-3 同族）

- 位置：`skeleton-infra/src/tiered_basin/q_obs.rs:279-284`（`record_baseline` 的 `saturating_add`/`saturating_sub`）
- 场景：单槽入桶持续 ≥~2^57/窗跨 16 窗才可能饱和 `baseline_sum`，此后滑出旧槽无法精确回减 → 均值高估 → drift 分母偏大可能压低判变敏感度。现实计数器不可达；drift 计算本体已全 checked 化（M-3 修复），此为仅存同族理论角。
- 最小修改：可不改；如求完备可注释注明，或 baseline_sum 升 u128（+64B 静态成本）。

### m-3 集成测试文件头版本标记滞后

- 位置：`skeleton-infra/tests/q_shadow.rs:1`（仍写「Rev.2」）
- 内容已为 Rev.3（joint/守恒闸/新配置域），头注滞后一版。一行修正。

## 复核确认项（无 finding）

- 双影同开 park 分支 `min(rem_adp, rem_q)`、唤醒后回循环顶重查退出谓词、`should_worker_exit_locked` 不丢（逻辑未动，逐行复核）✅；close-flush 幂等恰 1 条（`close_flushed` 防重）✅；claim-None 分支 `continue` 于退出检查之前的顺序保证 close 后最后一轮 flush ✅；close_core 末尾 `notify_all` 确证 worker 必被唤醒执行 flush ✅；`feed_until` 供给上限 64×200=12800 ≪ `DEFAULT_MAX_PENDING` 65,536、元数据 64MB 预算余量充足，无提交失败扰动 ✅；PM 门禁证据（lib 124 / all-features 352、q_shadow 7/8、Gate 1 12/12、clippy all-features 0 告警，全非 0 测试）与本审查的静态结构一致。

## VERDICT: PASS

上轮 9 项 finding 全部核销且质量高于建议（M-3 全 checked 化、I-1 配齐三级竞争单测）；Rev.3.2 + R3-C2 新契约逐项符合；重点守恒恒等式经 5 变更点全量审计在生产路径严格成立，「先记账后闭窗」为新增守恒闸的必要前置且实现正确。3 项 Minor（m-1 测试批界耦合放宽、m-2 理论角注释、m-3 头注版本）均不阻塞，可随后续批次顺手处理。
