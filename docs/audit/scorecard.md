# 八维评分基线（scorecard）

> 对应 GH issue #244 交付物 2。行 id 对齐 `inventory.md`（G01–G54）。本波只定**初始基线分**：
> 证据存在的按现有证据打；证据缺失的维度封顶（Performance 无基准证据封顶 4，其余无专项证据封顶 5-6）并标 `evidence-missing`；
> **全表无 10/10**（issue 明文：Performance 无基准不得 10；证据未经独立评审不得改分）。
> 维度：Corr=Correctness，Conc=Concurrency&lifecycle，Perf=Performance，Res=Resource governance，
> API=API&composability，Obs=Observability，Test=Test evidence，Doc=Contract&docs。
> 缺陷引用 id 对齐 `defects.md`；skeleton 零 feature，std-ext/infra 门控见 inventory。

| id | 组（crate） | Corr | Conc | Perf | Res | API | Obs | Test | Doc | 证据（源码/测试/基准） | 扣分理由 | 状态 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| G01 | 核心状态契约（skeleton） | 7 | 7 | 3 | 7 | 8 | 6 | 7 | 8 | `skeleton/src/lib.rs`（reducer/Fragment 契约文档）；doctest（toy 环、compile_fail 分片作根）；`docs/reference.md` | Perf 无基准；「reducer 禁 IO」为实现/架构不变式非编译期保证（issue#136 已文档化，非缺陷） | baseline; evidence-missing(perf) |
| G02 | 效果词表（skeleton） | 8 | 7 | 4 | 7 | 8 | 7 | 8 | 8 | `skeleton/src/lib.rs`（EffectId 受控构造 compile_fail doctest）；`skeleton/tests/staging_multi_sibling.rs`；infra 侧 `tests/effect_namespace.rs`、`tests/bounded_staging*.rs`、`tests/effect_interrupted_identity.rs` | 效果 id 撞车观测面依赖实现方读侧（契约文档已写明组合纪律，issue#163） | baseline |
| G03 | 效果解释（skeleton） | 7 | 7 | 3 | 6 | 7 | 6 | 6 | 7 | `skeleton/src/lib.rs`（EffectRuntime/NoFx）；infra `tests/effect_two_tier.rs`、`tests/effect_forward_panic.rs` | Perf 无基准；解释器 panic 传播语义依赖实现方兑现 | baseline; evidence-missing(perf) |
| G04 | 回灌与订阅（skeleton） | 8 | 8 | 4 | 7 | 8 | 7 | 8 | 8 | `skeleton/src/lib.rs`（ActionSender/Subscription 契约表）；`skeleton/tests/subscription_teardown.rs`；infra `tests/subscribe_close_linearization.rs`、`tests/runtime_subscription_self_drop.rs`、`tests/ticket_removal_delivery.rs`、`tests/local_subs_reentrancy.rs` | Perf 无基准；闭门 subscribe「永无通知」为已文档化取舍 | baseline |
| G05 | Store/Driver（skeleton） | 8 | 8 | 4 | 7 | 8 | 7 | 8 | 8 | `skeleton/src/lib.rs`（闭门入口对照表/fail-visible 七条）；infra `tests/driver_port.rs`、`tests/conformance_lifecycle.rs`、`tests/robust_panic_recovery.rs`、`tests/store_behavior_gaps.rs` | Perf 无基准；快照一致性语义依赖实现方 | baseline |
| G06 | 持久化端口（skeleton） | 7 | 6 | 3 | 6 | 8 | 6 | 7 | 8 | `skeleton/src/lib.rs`（JournalPort 五条语义契约）；infra `tests/journal_port.rs` | 端口语义（append=缓冲接受）依赖实现方兑现；实现层恢复耐久缺口见 D-246-1/2（P0 在案） | baseline |
| G07 | 效果汇（skeleton） | 7 | 7 | 4 | 7 | 8 | 6 | 7 | 7 | `skeleton/src/sink.rs`；`skeleton/tests/staging_multi_sibling.rs`；infra `tests/bounded_staging_compose.rs` | Perf 无基准；Buffered 上限语义由实现方参数化 | baseline; evidence-missing(perf) |
| G08 | 时间源（skeleton） | 8 | 8 | N/A | 7 | 8 | 6 | 7 | 8 | `skeleton/src/clock.rs`（11 内联测 + doctest，含 `advance_overflow_fails_closed` :256）；std-ext scheduler/retry/ratelimit 消费面测试间接覆盖 | 「无 clock 专项测试文件」注记已过期（终审实锤，9545902 漏此行）；Perf=N/A-架构：契约直通无独立性能语义，由消费组 G27/G28/G29 承载（na-adjudication.md #276 裁决） | baseline→终审复核; perf=NA(arch) |
| G09 | 配置契约（skeleton） | 7 | 7 | 5 | 6 | 8 | 6 | 6 | 7 | `skeleton/src/config.rs`；infra `tests/config.rs`（契约侧） | D-252-1 已 confirmed-fixed；Perf 3→5=首轮基线在案（补录表，三轮，无配对维持 ≤5 上限） | baseline→Phase2 复核 |
| G10 | 可观测字段（skeleton） | 8 | 8 | 5 | 8 | 8 | 8 | 8 | 8 | `skeleton/src/fields.rs`；`skeleton/tests/fields.rs`、`tests/fields_alloc.rs`（有分配证据） | 克隆 O(1) 声明有 alloc 测试佐证，无吞吐基准 | baseline |
| G11 | 配置 lint 阶段表（skeleton） | 8 | 8 | 5 | 7 | 8 | 7 | 8 | 8 | `skeleton/src/lint.rs`；`skeleton/tests/lint.rs`、`tests/lint_alloc.rs` | 稳态零堆分配有 alloc 测试；无并发规模基准 | baseline |
| G12 | 日志路径契约（skeleton） | 8 | 8 | 4 | 7 | 8 | 6 | 6 | 8 | `skeleton/src/logpath.rs`；infra `tests/log_path_validation.rs`、`tests/log_resolver_home.rs` | 单 trait 小面；Perf 无基准 | baseline; evidence-missing(perf) |
| G13 | 变更通知（skeleton） | 7 | 7 | 4 | 6 | 8 | 7 | 7 | 8 | `skeleton/src/notify.rs`；infra `tests/async_notify.rs` | 丢拍可检出的端到端证据主要在实现侧；Perf 无基准 | baseline; evidence-missing(perf) |
| G14 | 解析端口（skeleton） | 7 | 7 | N/A | 6 | 8 | 6 | 7 | 7 | `skeleton/src/parse.rs`；infra `tests/`（parse_mock 消费面）+ doctest | 端口本身零实现；替身测试面在 G36 计分；Perf=N/A-架构（宿主/未来参考实现承载，解冻条件见 na-adjudication.md §3-R2） | baseline; perf=NA(arch) |
| G15 | 池契约（skeleton） | 8 | 8 | 4 | 7 | 8 | 7 | 8 | 8 | `skeleton/src/pool.rs`；`skeleton/tests/pool.rs`；infra `tests/pool_audit_concurrent_delivery.rs`、`tests/pool_weight_hook_cross_pool.rs` | 审计票据投递的丢弃可见性依赖实现方 | baseline |
| G16 | 视图契约（skeleton） | 8 | 7 | 4 | 7 | 8 | 6 | 7 | 8 | `skeleton/src/view.rs`（PROTOCOL_VERSION/BindingDecl）；infra `tests/view_region_wire.rs`（wire 契约） | golden vectors + TS 差分已落地（D-247-3 confirmed-fixed，终审复跑 15/15） | baseline→终审复核 |
| G17 | 退避延迟（std-ext） | 8 | 8 | 4 | 8 | 8 | 6 | 7 | 7 | `std-ext/src/backoff.rs`；infra `tests/`（retry 消费面）+ doctest | 溢出/饱和/deadline 后零重试等边界已由 D-251-4 confirmed-fixed（#251 波 fake-clock 测试）；Perf 无基准 | baseline; evidence-missing(perf) |
| G18 | 缓存（std-ext） | 7 | 6 | 4 | 5 | 7 | 6 | 7 | 7 | `std-ext/src/cache.rs`；`std-ext/tests/cache.rs`、`tests/cache_clone_outside_lock.rs`、`tests/cache_drop_outside_lock.rs`、`tests/alloc_anchors.rs` | 读路径 Hash/Eq/V::clone 在共享锁内（D-251-1，已文档化限制）；LRU 线性化下并发规模基准缺失 | baseline |
| G19 | 时间格式化（std-ext） | 8 | 8 | 4 | 8 | 8 | 6 | 7 | 7 | `std-ext/src/clock.rs`、`clock/rfc3339.rs`；dev-dep humantime 对照基线（Cargo.toml） | 大时长/浮点边界证据薄；Perf 无基准 | baseline; evidence-missing(perf) |
| G20 | 编码（std-ext） | 8 | 8 | 4 | 8 | 8 | 6 | 7 | 7 | `std-ext/src/encode.rs`（doctest 密集）；std-ext `tests/`（间接） | 无吞吐基准；BOM/UTF-16 病态输入专项矩阵薄 | baseline; evidence-missing(perf) |
| G21 | 文件系统（std-ext） | 6 | 7 | 3 | 6 | 8 | 6 | 7 | 7 | `std-ext/src/fsx.rs`、`fsx/atomic.rs`；`std-ext/tests/fsx.rs`；消费方 infra config 原子写测试 `tests/config_permissions.rs` | symlink/TOCTOU 威胁模型未显式化（D-252-2，path-check 后 open 非无竞态沙箱）；无规模基准 | baseline |
| G22 | 稳定哈希（std-ext） | 8 | 8 | 4 | 8 | 8 | 6 | 6 | 7 | `std-ext/src/hash.rs`（HASH_VERSION 版本面） | 跨版本稳定性回归向量缺失；Perf 无基准 | baseline; evidence-missing(perf) |
| G23 | ID 生成（std-ext） | 8 | 8 | 4 | 8 | 8 | 6 | 7 | 8 | `std-ext/src/id.rs`；`std-ext/tests/id.rs`；random 熵纪律 armor 文档（fail-closed） | RandomId（[random]）无专项测试证据；Perf 无基准 | baseline |
| G24 | 迭代器扩展（std-ext） | 8 | 8 | 4 | 8 | 8 | 6 | 7 | 7 | `std-ext/src/iter.rs`；`std-ext/tests/iter.rs`；`examples/iter_multidim.rs` | Perf 无基准（纯函数性质使微基准易被折叠，见 #245 方法论要求） | baseline; evidence-missing(perf) |
| G25 | JSON 双模解码（std-ext） | 8 | 8 | 4 | 8 | 8 | 6 | 7 | 7 | `std-ext/src/json.rs`（MAX_INPUT_BYTES 上限）；`std-ext/tests/json.rs`、`tests/json_strip_bounded.rs` | serde_json 底座性能不归本仓；借用面生命周期边界测试薄 | baseline |
| G26 | 路径工具（std-ext） | 8 | 8 | 4 | 8 | 8 | 6 | 8 | 7 | `std-ext/src/paths.rs`；`std-ext/tests/paths_io.rs`、`tests/paths_xdg.rs`、`tests/paths_alloc.rs` | Windows verbatim 剥除有平台双定义（已文档化）；无规模基准 | baseline |
| G27 | 限流（std-ext） | 7 | 6 | 4 | 6 | 7 | 6 | 7 | 7 | `std-ext/src/ratelimit.rs`；`std-ext/tests/ratelimit.rs` | 并发 refill/consume 竞态、时钟回拨、公平性表述未验证（D-251-5）；waiter 有界性未证 | baseline |
| G28 | 重试（std-ext） | 7 | 7 | 4 | 7 | 8 | 6 | 7 | 7 | `std-ext/src/retry.rs`；`std-ext/tests/retry.rs` | deadline 后重试/幂等责任显式化未验证（D-251-4）；fake-clock 测试面薄 | baseline |
| G29 | 定时调度器（std-ext） | 7 | 6 | 5 | 6 | 8 | 7 | 8 | 7 | `std-ext/src/scheduler.rs`；`std-ext/tests/scheduler.rs`、`tests/scheduler_bounded_admission.rs`、`tests/scheduler_handle_lifecycle.rs`；log-embed 14 埋点 | 取消墓碑保留/压实 O(寿命) 风险未验证（D-251-2）；timer 漂移/missed-wake 未验证（D-251-3） | baseline |
| G30 | 文本工具（std-ext） | 8 | 8 | 4 | 8 | 8 | 6 | 7 | 7 | `std-ext/src/text.rs`；`examples/text_multidim.rs` | 大输入边界矩阵薄；Perf 无基准 | baseline; evidence-missing(perf) |
| G31 | 埋点观测计数（std-ext） | 8 | 8 | 5 | 8 | 8 | 7 | 7 | 8 | `std-ext/src/lib.rs`（panic 边界 + 计数）；`std-ext/tests/log_embed.rs`、`tests/telemetry_isolation.rs` | 宏非 macro_export（文本作用域副本，跨 crate 各一份——维护性债，非缺陷） | baseline |
| G32 | 同步运行时核心（infra） | 8 | 8 | 5 | 7 | 8 | 7 | 9 | 8 | `skeleton-infra/src/runtime.rs`（+ close_wait/receipt/local_subs）；tests：`dispatch_outcome.rs`、`dispatch_receipts.rs`、`close_report_contract.rs`、`close_wait.rs`、`drain_handoff.rs`、`drain_regressions.rs`、`robust_panic_recovery.rs`、`run_id_diagnostics.rs` 等；bench `effect_steady_state`；`unsafe_evidence.rs` 差分证据 | 延迟恢复（DeferredResume）宽度预算在案（D-250-1）；Perf 分数受基准覆盖面限制（仅稳态臂） | baseline |
| G33 | 审计事件流（infra） | 8 | 8 | 4 | 7 | 8 | 7 | 8 | 7 | `skeleton-infra/src/audit.rs`；tests：`audit_dispatch_delivery.rs`、`audit_callback_reentrancy.rs`、`audit_gate_generation.rs`、`audit_no_subscriber_alloc.rs` | 已有 `infra_observability.rs` 四臂专项 Criterion；仍缺并发 emit、blocked callback/pending FIFO、reentrant ring-only、分配与尾延迟证据 | baseline |
| G34 | 异步效果作用域（infra） | 7 | 6 | 5 | 7 | 8 | 7 | 8 | 8 | `skeleton-infra/src/fx.rs`；tests：`fx_lifecycle.rs`、`fx_resource_axes.rs`、`fx_cancel_source_clone.rs`、`fx_default_token_cancel.rs`、`fx_join_timeout_semantics.rs`、`fx_self_shutdown.rs`、`deadline_guard_abort.rs`、`bounded_admission.rs`；bench `fxscope_spawn_join` | 关闭门线性化窗口在案（D-249-1，与文档化停机序冲突）；watchdog 容量耗尽的延迟退役证据待补 | baseline |
| G35 | 脚本化测试替身（infra） | 8 | 8 | N/A | 8 | 8 | 6 | 7 | 7 | `skeleton-infra/src/testing.rs`；tests：`combine_teststore.rs`、`minimal_loop.rs` | 测试替身自身无基准需求；错误注入面 Script 覆盖薄；Perf=N/A-架构（替身注入面，组合路径由 G51/G52 compat 臂承载） | baseline; perf=NA(arch) |
| G36 | 解析测试替身（infra） | 8 | 8 | N/A | 8 | 8 | 6 | 6 | 7 | `skeleton-infra/src/parse_mock.rs`；消费面 doctest | 替身无专项测试文件（经由 doctest/组合测试间接覆盖）；Perf=N/A-架构（同 G35；G14 解冻前无承载点） | baseline; evidence-missing(test); perf=NA(arch) |
| G37 | JSONL 账本（infra） | 5 | 5 | 5 | 6 | 7 | 5 | 6 | 7 | `skeleton-infra/src/journal.rs`；tests：`journal_hardening.rs`、`journal_port.rs`；bench `journal_append_line` | **P0 在案**：恢复截断耐久（D-246-1）、父目录持久性（D-246-2）；故障注入矩阵缺失 → Corr/Conc 封顶 5；#246 验收前 durability 维不得高分 | baseline; leads-unverified(#246) |
| G38 | 视图桥（infra） | 6 | 7 | 4 | 6 | 7 | 6 | 7 | 7 | `skeleton-infra/src/view.rs`；tests：`view_bridge_test.rs`、`view_bridge_two_phase.rs`、`view_cells_two_phase.rs`、`view_region_wire.rs`；bench 含 view 发布/通知臂 | O(N²) 重复 BindingId 检测（D-247-1）；TAG_BYTES→Value::Array 分配放大（D-247-2）；跨语言 golden vectors 缺失（D-247-3） | baseline; leads-unverified(#247) |
| G39 | 区域读器（infra） | 7 | 7 | 3 | 6 | 7 | 6 | 6 | 7 | `skeleton-infra/src/view/read.rs`（+ `docs/` TS 镜像读器，typed 结局以 Rust 参考为准） | 大区域线性扩展与越界矩阵见 #247 测试矩阵（未跑）；无基准 | baseline; evidence-missing(perf) |
| G40 | 日志落盘面（infra） | 6 | 7 | 3 | 5 | 7 | 7 | 8 | 7 | `skeleton-infra/src/logx.rs`；tests：`log_file.rs`、`log_redaction.rs`、`log_redaction_alloc.rs`、`log_retention.rs`、`log_event_framing.rs`、`log_path_validation.rs`、`logx_soft_failure.rs`、`logx_sink_recursion.rs` | #252 D-252-3/4 已交付（结构化/嵌套/错误链脱敏、事件上限/retention/丢弃可观测）；#266 paired 10 轮中 mask passthrough +16.2% UNEXPECTED-CHANGE，4KiB/t4/rotation 仅描述基线；Perf 证据不足 | #252 closed; #266 performance follow-up |
| G41 | 日志门面绑定（infra） | 6 | 6 | 3 | 5 | 7 | 7 | 7 | 7 | `skeleton-infra/src/logx.rs`；tests：`logx_channels.rs`、`log_channel_locking.rs`、`log_private_permissions.rs`、`log_root_ownership.rs`、`logx_sink_recursion.rs`、`log_disabled_path_alloc.rs` | #252 D-252-5/6 已交付（递归失败闸、锁外 sink 回调、disabled 零分配）；#266 filtered/unregistered guards NO-CHANGE，但 fanout/t4/soft-fail 仅 NEW 描述基线；Perf 证据不足 | #252 closed; #266 performance follow-up |
| G42 | tracing 桥（infra） | 7 | 7 | 5 | 6 | 7 | 7 | 8 | 7 | `skeleton-infra/src/tracingx.rs`；tests：`tracingx_bridge_branches.rs`（六分支桥级）、`tracingx_bridge_alloc.rs`（计量）；criterion/observability_tracing/ | 热路径失真已由三臂计量部分收口（桥面稳态零分配 on==off 硬断言）；余「无配对数据」（≤5 纪律） | baseline→#257+终审复核 |
| G43 | 内存治理（infra） | 8 | 8 | 4 | 8 | 8 | 7 | 8 | 7 | `skeleton-infra/src/memgov.rs`；tests：`memgov.rs`、`g43_leakguard_window_bounds.rs`（3）、`g43_registry_resource_edges.rs`（2） | Weak/Arc、realloc、LeakGuard 全进程窗口误报/漏报边界、BoundedRegistry capacity=1 eviction/drop 时点已有测试；Perf 仍缺 LeakGuard/BoundedRegistry 独立配对基准 | #319 closed; Perf=4（无专项配对） |
| G44 | 内存池（infra） | 7 | 7 | 5 | 7 | 7 | 6 | 7 | 7 | `skeleton-infra/src/memgov.rs` 内联 `memory_pool`；tests：`memory_pool.rs`、`g44_resize_inflight_barriers.rs`（5）、`pool_budget_axes.rs`（11 中 MemoryPool 轴）；example：`memory_pool_profile.rs` | shrink/expand×factory in-flight、panic rollback/wakeup、Drop 与 audit callback 锁外重入已有确定性测试；metrics 仍是非原子快照契约。Perf 缺对象 class/大小梯度与 t4 配对，Perf=5 保持 | #320 closed; performance evidence gap |
| G45 | 归还闸（testing-only） | 8 | 8 | N/A | 8 | 8 | 6 | 7 | 7 | `memgov.rs` `ReturnGate`（仅 `memgov+pool+testing`）；tests：`return_gate.rs`（3）、`g45_gate_raii_release.rs`（2）；feature-gated source 与 feature-isolation CI | testing-only fixture，无生产热路径/生产性能对象；N/A-架构只适用于 Perf 格，其余维度衡量 fixture 质量；Test 6→7 已有 RAII/deadline 判别测试 | #321 closed; Perf=N/A-架构（2026-12-20 独立裁决） |
| G46 | 分配位点（infra） | 8 | 8 | 4 | 8 | 8 | 7 | 7 | 7 | `skeleton-infra/src/alloc_site.rs`；tests：`alloc_site.rs`、`g46_alloc_site_gate_semantics.rs`（3） | Relaxed per-call sampled semantics、并发 toggle 与非事务边界已有测试；G46 on/off 汇总统计可复算，但 1,152 个 Criterion raw JSON 未入库，原始哈希不可独立核验，Perf=4 暂不调整 | #322 closed; #333 raw evidence pending |
| G47 | 线程池（infra） | 8 | 8 | 5 | 7 | 8 | 7 | 8 | 7 | `skeleton-infra/src/pool.rs`；tests：`thread_pool.rs`（34）、`thread_pool_interleave.rs`（4）、`g47_threadpool_lifecycle_results.rs`（8）、`pool_base.rs`、`pool_reject_shutdown.rs`、`pool_self_join.rs`、`threadpool_resize_reservation.rs`；bench 池组臂 | resize×shutdown 返回、join 逻辑退役屏障、CallerRuns/custom panic 边界已有专属测试和 reference；Perf 仍缺 queue-depth/worker-N 梯度及配对数据，Perf=5 保持 | #323 closed; performance evidence gap |
| G48 | 对象池（infra） | 7 | 7 | 5 | 6 | 7 | 6 | 8 | 7 | `skeleton-infra/src/objpool.rs`；tests：`object_pool.rs`（51）、`g48_callback_reentrancy.rs`（8）、`g48_insert_outcome.rs`（4）、`g48_resize_interleave.rs`（4）、`pool_budget_axes.rs`；examples：`object_pool_multidim.rs` | 同池/A→B→A hook 与 factory 重入、InsertOutcome 三态、resize×return 确定性交错已补；pool-depth 仍 INCONCLUSIVE，仍缺对象大小/weight hook 配对与尾延迟证据 | #324 closed; pool-depth INCONCLUSIVE |
| G49 | 池化线程池组合件（infra） | 8 | 8 | 4 | 7 | 8 | 6 | 7 | 7 | `skeleton-infra/src/pooled_thread_pool.rs`；tests：`pooled_thread_pool.rs`（9）、`g49_ptp_policy_resource_matrix.rs`（10）；examples：`pooled_thread_pool_multidim.rs` | 四种策略×shutdown、双池 resize 交错、CallerRuns 多提交者 degraded 峰值、wrapper Drop/Arc 生命周期、SpawnGate 失败所有权均有覆盖；仍无 PTP 专属 Criterion/OLD↔NEW 配对，Perf=4 保持 | #325 closed; performance evidence gap |
| G50 | 尺寸分类池（infra） | 7 | 7 | 5 | 5 | 6 | 6 | 7 | 6 | `skeleton-infra/src/size_class_pool.rs`；tests：`size_class_pool.rs`（8）、`g50_class_boundaries.rs`（3）、`g50_concurrency_budget.rs`（4）、`pool_budget_axes.rs`；mutation killer：`b5_mut_g50_duplicate_class.rs` | class 边界/档外 factory panic 计数、origin-class return、uniform/skew 多档并发、shared byte budget 争用/回收与 metrics mirror 已补；历史 scorecard↔phase2 八维分歧仍待统一 scoring review；Perf 仍仅首轮基线、无 OLD↔NEW 配对 | #326 closed; score discrepancy + performance evidence gap |
| G51 | 静态组合器（infra） | 7 | 7 | 4 | 6 | 8 | 6 | 8 | 7 | `skeleton-infra/src/compose.rs`（`combine!`/`combine_into!`）；tests：`g51_api_bounds.rs`（1）、`g51_fused_namespace.rs`（4）、`g51_route_miss.rs`（5）、`g5154_g51_parity_route_miss.rs`（2）、`compose_into.rs`、`effect_namespace.rs`、`compose_branch_budget.rs`、`bounded_staging_compose.rs` | fused namespace compile/semantic parity 与 per-instance route_miss 计数已有专项测试；复杂深度/fanout/Last-miss 的 OLD↔NEW 配对仍缺，Perf=4 保持 | #327 closed; performance evidence gap |
| G52 | 原地组合器（infra） | 7 | 7 | 4 | 6 | 8 | 6 | 7 | 7 | `skeleton-infra/src/compose_mut.rs`；tests：`compose_mut.rs`（6）、`g52_panic_layers.rs`（5）、`g52_panic_oracle.rs`（4）、`g52_state_clone_boundary.rs`（4）、`g5154_g52_tx_isolation.rs`（1）、`b4_g5152_cross_thread_budget.rs`（2）；bench：`compose_mut_gradient`（14 臂）、`compose_mut_panic_path`（非稳态） | panic/overflow effects 零执行 oracle、根 snapshot clone 与 nested clone 边界、跨线程预算账本和多层 panic 已有测试；direct helper 对 immediate EffectSink 不可回滚的契约已写清；历史 full-grid raw 仍不可独立复算，预算 with_branch_budget 专属配对臂仍缺，Perf=4 保持 | #328 closed; score discrepancy + performance evidence gap
| G53 | 停机编排（infra） | 8 | 8 | 4 | 7 | 8 | 7 | 9 | 8 | `skeleton-infra/src/shutdown.rs`；tests：`shutdown.rs`（15）、`shutdown_watchdog_bound.rs`（6）、`shutdown_interleave.rs`（3）、`g53_shutdown_contracts.rs`、`g53_watchdog_detach_matrix.rs`（2）、`g53_telemetry_blocking.rs`（1）、`log_embed.rs`（6 shutdown telemetry cases）；example：`shutdown_multidim.rs` | 注册序、per-coordinator watchdog cap、多个 detached closure 真实寿命/许可回收、同步 report subscriber 阻塞时 Done 已提交与并发读报告均有源码/测试/reference 证据；Perf=4 保留：低频生产停机仍有真实性能语义，不满足 N/A-架构 | #329 closed; Conc 7→8 / Test 8→9（独立复核）
| G54 | 配置组装与原子持久化（infra） | 6 | 7 | 5 | 5 | 7 | 6 | 7 | 7 | `skeleton-infra/src/config.rs`；tests：`config.rs`（9）、`config_limit.rs`（7）、`config_depth.rs`（12）、`config_permissions.rs`（5 Unix-gated）、`g54_config_semantics.rs`、`g5154_g54_config_fault.rs`；`std-ext/src/fsx/atomic.rs` 另含 5 个 `cfg(test)` fault/ownership tests；bench：`infra_config.rs` | 有界读取/逐层深度闸、递归 merge、TOML typed datetime、并发 save last-writer-wins、symlink destination 与 fault mapping 已补专项语义测试；Perf 仍是三轮 baseline 而非 OLD↔NEW 配对，原始历史 Criterion 不在 tracked tree，Perf=5 保持 | #330 closed; performance evidence gap

## 评分口径（本波基线）

1. **无基准证据 → Perf ≤ 4 且标 `evidence-missing(perf)`**（issue 明文禁止代码检视得 10）。有 bench 臂覆盖的组（G32/G34/G37/G38 + 池组）Perf 记 5，因基准覆盖面未达 #245 全矩阵。
2. **有 open audit lead 的维度封顶 6-5**，扣分理由引用 defects.md 条目；leads 裁决归各专项票，改分须独立评审后进行。
3. **Test 维**按测试文件存在性 + 断言针对性打分：专项密集测试 7-9，间接/doctest 6，缺失 ≤5 并标 `evidence-missing(test)`。
4. **全表无 10/10**；10 的门槛（issue 列七条）在本波证据条件下无一满足。
5. 改分规则：对应证据落地 + 独立评审通过后方可上调；下调无需评审。
6. **N/A 状态（2026-12-14，#276 尾节裁决；2026-12-20 G45 追加）**：评分格可置 `N/A`，只分两类——`N/A-架构`（无仓内实现载体/替身面/维度级契约排除，不进数值分母，解除须形态变化）与 `N/A-证据缺失`（载体存在仅缺测量，须带解冻动作）；N/A 禁当 0/低分惩罚或 10；矩阵形状 54×8 保留，当前适用评分位点 427、N/A=5，禁 N/A 入 432 满池比值；判据、逐格归类与归属规则见 `docs/audit/na-adjudication.md`。

## 汇总（非总分）

- 基线分布：Corr 5-8 / Conc 5-8 / Perf 3-5 / Res 5-8 / API 6-8 / Obs 6-7 / Test 6-9 / Doc 6-8。
- 最低分组：G37（journal，P0）、G38（view，O(N²)+分配放大）、G40/G41（logx，#252 族）、G50（size_class_pool，预算歧义）。
- evidence-missing 主因：基准覆盖率（#245 未落地）与跨语言 golden vectors（#247-7）。

## 终审改分（2026-12-12，#244 交付物 3；评审人=PM，证据=defects.md 台账 + 各票回执 + CI 绿 run 48913823475 及其后继绿 run）

基线行保留作历史。下表只列**证据落地后改分**的组（未列组=基线分维持）。全部改分组对应的 defects.md 行已翻 confirmed-fixed（D-251-1 为 fixed-partial，G18 相应维度只升到有证据的高度）。

| 组 | 改分（旧→新） | 证据锚 |
|---|---|---|
| G06 持久化端口 | Corr 7→8, Conc 6→7, Res 6→7 | D-246-1/2 confirmed-fixed：实现侧恢复耐久缺口消除（journal.rs 恢复事务+发布协议）；端口契约面本身未动 |
| G18 缓存 | Corr 7→8, Conc 6→7, Perf 4→5, Res 5→6, Test 7→8, Doc 7→8 | D-251-1 fixed-partial：键 Hash 移出锁（预哈希桶索引）+K::clone 结构性消除+重入不死锁新证据；Eq/V::clone 锁内否决记录如实；无竞争配对 0.98-1.00，contention 臂 INCONCLUSIVE 如实（Perf 只升 1） |
| G21 文件系统 | Corr 6→7, Test 7→8, Doc 7→8 | D-252-2 confirmed-fixed：威胁模型显式化（TOCTOU/大小写折叠声明面）+symlink/权限 3 测（unix 臂 CI 绿） |
| G27 限流 | Corr 7→8, Conc 6→7, Test 7→8, Doc 7→8 | D-251-5 confirmed-fixed：并发记账守恒+钟回拨确定性测试；公平性显式化 |
| G28 重试 | Corr 7→8, Test 7→8 | D-251-4 confirmed-fixed：预算投影修复（op 恒不越线） |
| G29 定时调度器 | Corr 7→8, Conc 6→7, Obs 7→8 | D-251-2/3 confirmed-fixed：墓碑上界 O(4) 摊还证明+2 万级测试+heap_len() 诊断+worker 重启测试 |
| G34 异步效果作用域 | Conc 6→8, Test 8→9 | D-249-1 confirmed-fixed：waker-seam 确定性复现红→五步线性化序修绿；准入×close 双线性化+watchdog 超时 panic 无残留 |
| G37 JSONL 账本 | Corr 5→9, Conc 5→8, Res 6→8, Obs 5→7, Test 6→8, Doc 7→8 | D-246-1/2 confirmed-fixed（P0）：9 边界故障注入矩阵+恢复事务 sync 屏障+发布协议（unix 目录 sync/回收路径/mac-Win 弱保证显式）；journal_append_line −4.1% 噪声内；Perf 维持 5（口径=七 feature，#245 manifest 在案） |
| G38 视图桥 | Corr 6→8, Perf 4→8, Res 6→7, Obs 6→7, Test 7→8, Doc 7→8 | D-247-1/2/3 confirmed-fixed：50k 中位 0.070×（9/9 臂同号 10 轮交替）；wire golden 字节钉住+TS 差分 15/15 |
| G39 区域读器 | Corr 7→8, Perf 3→7, Test 6→8, Doc 7→8 | O(N) 扫描+RawValue 旁路（64KiB/1MiB 峰值 33×→≈1×，allocs 4→3）；越界矩阵+golden 夹具 |
| G40 日志落盘面 | Corr 6→8, Res 5→7, Doc 7→8 | D-252-3/4 confirmed-fixed：脱敏正负矩阵+投递上界/溢出可观测/耐久词文档节 |
| G41 日志门面绑定 | Corr 6→8, Conc 6→7, Res 5→7, Test 7→8, Doc 7→8 | D-252-5/6 confirmed-fixed：递归屏障（50 失败恰 1 告警）+sink panic 不毒锁位+静默面零分配计量 |
| G44 内存池 | API 7→8, Obs 6→7, Doc 7→8 | D-248-2 confirmed-fixed：in_flight 读数+预留三态文档（快照语义保持未动） |
| G48 对象池 | Corr 7→8, Conc 7→8, Res 6→8, Obs 6→7, Perf 5→6, Test 8→9 | D-248-1 addressed：D-248-1 lead 确定性证伪+last-hit 提示（快路径零开销，0.97x 8/8 轮）+shard_quotas 诊断+11 新测（含钩子 panic 零泄漏）；偏斜判定归 perf.yml（臂已入库） |
| G50 尺寸分类池 | Res 5→7, API 6→8, Obs 6→7, Test 7→8, Doc 6→8 | D-248-2 confirmed-fixed：per_class_max 消歧+with_byte_budget 全局字节轴（opt-out 零成本证明） |
| G51 静态组合器 | Corr 7→8, Res 6→8, Test 8→9, Doc 7→8 | D-250-1 confirmed-fixed：分支预算轴（溢出=拒绝三态+嵌套传播）+panic 矩阵×3+预算收紧态峰值 −97% |
| G52 原地组合器 | Corr 7→8, Res 6→8, Test 7→8 | D-250-1（BufferedMut::with_branch_budget 同形） |
| G53 停机编排 | Conc 7→8, Test 8→9 | #249 附带：watchdog 超时 panic 无残留/许可至真退役归还（shutdown_watchdog_bound 6 测） |
| G54 配置文件读写 | Corr 6→9, Res 5→7, Test 7→9 | D-252-1 confirmed-fixed：50k 层 STATUS_STACK_OVERFLOW 实弹复现→深度闸 128（迭代式零递归）+12 测含判别力守卫 |

**终审后分布**：Corr 7-9 / Conc 7-8 / Perf 3-8（G38/G39 有配对基准支撑升 7-8；首轮基线组 ≤5；无配对不升 10）/ Res 6-8 / API 7-8 / Obs 6-8 / Test 6-9 / Doc 7-8。G45 Perf=N/A 不计入数值区间。
**仍无 10/10**：Perf 10 门槛（全矩阵基准+#245 覆盖）仅 G38/G39 接近；Test 10 需变异验证全覆盖；诚实上限，不虚高。
**遗留 evidence-missing**：G42 tracing 桥热路径、G13 notify 端到端、G35/G36 替身专项面、G22/G19 边界向量——不在本波 10 票范围，留待后续票。
**注记修正（2026-12-13，Gaps267 指派 PM 项）**：G17（D-251-4 已 fixed）、G54（#272 故障矩阵已落地）两处已按当前 main 证据更新；G19/G20/G23 的扣分理由经查仍与现状一致（相关 gap 无新证据落地），维持原文，批次执行时按锚复核。

## Perf 证据补录（#256 首轮基线，2026-12-13）

纪律：本轮**全部为首次基线、无 OLD↔NEW 配对**——按「无配对数据的组不得升至 10」，下表各组 **Perf 维持现有分值**，仅把证据面从 `evidence-missing(perf)` 升级为下列落点。数据落 `verify/2026-12-13-wave2/`（gitignored，随附 criterion 原始目录名供重跑定位）。

| 组 | 新证据（组/臂） | 落点 |
|---|---|---|
| G32 | syncstore_drain_saturation（满队排空 69µs/关闭竞争 168µs/空转 123ns） | criterion/syncstore_drain_saturation/ |
| G33 | observability_audit（关/开/历史环/环饱和） | criterion/observability_audit/ |
| G13/G34 | notify_dispatch 既有 + observability_tracing 桥接面 | criterion/observability_tracing/ |
| G35+/G48 | pool_depth_matrix（宇宙梯度/突发/长持有/resize×in-flight/prune；梯度差 INCONCLUSIVE 如实） | criterion/pool_depth_matrix/ |
| 线程池组 | thread_pool_scheduling/resize/retirement + reject discard 两臂 + 线程创建单列 102µs | criterion/thread_pool_*/ |
| G37 | journal_flush_replay_recovery（flush 含 sync 屏障 1.38ms/replay/残尾恢复 913µs/故障注入 819ns/冷文件 6.3ms） | criterion/journal_flush_replay_recovery/ |
| G38/G39 | view_malformed_inputs（失败路径 7 臂 8ns~54µs vs valid 基线 105µs；判别 assert 在计时区段外） | criterion/view_malformed_inputs/ |
| G18 | cache_contention_persistent（持久池竞争 237µs/1024get；V::clone 锁内串行化可见 110ns→382ns/get；Eq 边界 **INCONCLUSIVE**——LLVM 折叠，禁当达标证据） | criterion/cache_contention_persistent/ |
| 调度器组 | scheduler_depth（墓碑密度 208/217µs、deadline 分布 179/237µs、空转 tick 40ns） | criterion/scheduler_depth/ |
| G09/G54 配置域 | config_merge_load_save（merge 覆盖率 296/354µs、深层 39µs、load/save 288µs~2.76ms；并发读写显式 skip=契约无共享句柄；**基线新鲜度：三轮**（config-r1/r2/r3，跨轮 spread 0.9%~8.6%）；8 臂中 5 臂实为 G54 面（infra config.rs），G09 仅 merge/深层 3 臂） | criterion/config_merge_load_save/ |
| G40/G41 日志 | observability_log（emit 五态/FileSink 128B 行/mask 两臂） | criterion/observability_log/ |

## 批次 A 改分（2026-12-13，#267 P1 七格；评审=BatchA267 独立复认，PM 落分；证据=新测试实跑 + 缺口索引逐格对照）

| 格 | 改分（旧→新） | 证据锚 |
|---|---|---|
| G03 效果解释 | Test 6→7 | `skeleton/tests/nofx_direct.rs` 2/2（编译期形态断言 3 词表全量泛型 + Cancel 空转）；10 缺变异①+判别矩阵，如实不上 8 |
| G09 配置契约 | Test 6→8；Corr P4 扣分「Windows 非 UTF-8 env 实弹缺」消解 | `skeleton/src/config.rs` tests 9/9：MockEnv 字节精确+非 Unicode 双平台实弹（:358-389）+错误词表 4 变体 Display 逐字+source 链；10 缺变异①+env property⑥ |
| G22 稳定哈希 | Test 6→8 | `std-ext/src/hash.rs` tests 12/12：RFC 9923 官方向量+Go stdlib 交叉锚+XXH64 发布锚+独立第二实现 16 档差分；10 缺冻结快照+变异① |
| G45 归还闸 | Test 6→7 | `skeleton-infra/tests/return_gate.rs` 3/3（armed park→release 提交静止/负等待防旧痕迹/rearm 清位）；10 缺消费映射+变异① |
| G18 缓存 | Res 6→7 | `std-ext/tests/cache_retained_bound.rs` 3/3：峰值上界实测（payload 主导面 0.98–1.00 贴合 cap×(val+160B)+64B 诚实界）+pop_lru 排空 ≥80% 回收断言；#271 裁决链已引（D-251-1 现状契约维持）；Conc⑦/Obs⑤ 面不动 |

**新测试**：`skeleton/tests/logpath_contract.rs`（G12，hostile 8 形逐字透传+cfg(windows) 实弹+cfg(unix) 臂归 CI，变异红→绿 2/3 FAILED 抓归一）、`skeleton-infra/tests/parse_mock_contracts.rs`（G36，毒锁 fail-fast/恰耗一步/耗尽消息全表，期望级变异红→绿）、`std-ext/tests/cache_retained_bound.rs`（G18，上三行）。G12 Test 与 G36 Test 升分待其变异①（源级）落地后再议，本批不动。

## N/A 裁决改分（2026-12-14，#276 尾节；评审=NAAudit276，规则文件=docs/audit/na-adjudication.md）

| 格 | 改分（旧→新） | 证据锚 |
|---|---|---|
| G08 时间源 | Perf 4→N/A-架构 | ledger :46「整组 N/A」（契约直通/LLVM 折叠）；承载=消费组 G27/G28/G29 |
| G14 解析端口 | Perf 3→N/A-架构 | ledger :52 + §3-G14 小节（端口零实现）；解冻=引入仓内参考解析器 |
| G35 脚本化测试替身 | Perf 4→N/A-架构 | ledger :73 + §4 替身面条目（替身面）；承载=G51/G52 compat 臂 |
| G36 解析测试替身 | Perf 4→N/A-架构 | ledger :74 + §4 替身面条目（替身面）；G14 解冻前无承载点 |

四格合计 15 分移出数值池（4+3+4+4）：改前现值总分 3042/4320 → 数值和 3027 + N/A=4（Perf 维 232/54→217/50）；分母两案算术与 B 案推荐见 na-adjudication.md §4。其余 428 格不动。


## 独立评分对账追加（2026-12-20，G43–G54）

- **G45 Perf 4→N/A-架构**：ReturnGate 仅在 `memgov+pool+testing` 构建存在，无生产热路径；与 perf ledger 整组 N/A 判据一致。Test 6→7 依 #267 已落地的三项状态机测试与 #321 新增 RAII/deadline 两项测试维持 7。
- **G53 Conc 7→8、Test 8→9**：#329 新增的 detached watchdog 生命周期矩阵、同步 report subscriber 阻塞证明、shutdown contract 测试已进入 main；run 50432112160 的 Linux/macOS/Windows、MSRV、feature isolation、all-features、consumer-sim 均成功。Performance 仍为 4，不作 N/A。
- G43/G44/G46–G54 其余数值维度暂不调整：本轮补齐了多项语义测试，但缺少相应的 OLD↔NEW 配对性能证据，且 G50/G52/G54 存在历史评分冲突；后续统一评分必须逐维核对，不得直接抬到设计 ceiling。
- 本追加后数值和为 **3026**，N/A=5，适用位点=427；八维数值和：Corr 423 / Conc 409 / Perf 213（49 个数值格）/ Res 389 / API 421 / Obs 350 / Test 415 / Doc 406。
