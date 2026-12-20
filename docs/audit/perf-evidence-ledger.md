# 性能证据总账（GH #266 Phase A / bd udf-frame-v8ck 前置）

> 编制：2026-12-13，Ledger266（只读测绘；本文件为本次唯一写入的 docs 产物）。
> 输入：`docs/audit/scorecard.md`（G01–G54）、`skeleton-infra/benches/manifest.toml`（42 条逻辑 ID / 21 个 criterion 组 / 9 域全 implemented）、`verify/2026-12-13-wave2/`（#256 首轮基线与 criterion 原始目录）、bench 源码（`skeleton-infra/benches/{infra,infra_config,infra_observability}.rs`、`std-ext/benches/std_ext.rs`）。
> 每组源码范围与测试证据不在此重复，见 scorecard 证据列；本账只回答「Perf 维证据在哪一层、覆盖了什么维度、缺什么」。

## 0. 测量口径与 artifact 分层

三个 bench target（`skeleton-infra/Cargo.toml:117-143`）：

| target | required-features | 分配器口径 | 说明 |
|---|---|---|---|
| `infra` | tokio,journal,memgov,testing,pool,view,compose | **CountingAllocator**（计时恒含每分配 2 次 Relaxed 原子加；分配计量恒开） | manifest 对账正典面 |
| `infra_config` | config-json,config-toml | 系统全局分配器（**纯计时**，无分配计量） | #256 新增 |
| `infra_observability` | runtime,log-fs,log,tracing | 系统全局分配器（**纯计时**，无分配计量） | #256 新增 |

另有 `std-ext` 自有 bench target `std_ext`（`std-ext/Cargo.toml:78-79`，无 required-features；`random_id_v4`/`random_fill_8x8` 两臂 `#[cfg(feature="random")]`）。**该 target 不在 manifest 对账范围内**（见 §6 发现 F1）。

artifact 分层（本账引用格式）：
- **A** = `verify/2026-12-13-wave2/criterion/<组>/`——2026-12-13 新鲜产物（commit 6ca6fcf，env 见 `env.json`/`run-context.txt`），14 组。
- **A′** = `verify/2026-12-13-wave3/criterion/<组>/`——#266 批次 1 首轮（G52/G03/G01 补臂 + multi_producer×2 D 层补跑，7 组 67 臂，`summary.json` 解析器对账 7/7 全中；B 层同步落 `reports/2026-12-11-roadmap/baseline/syncstore/<组>.json`）。同会话漂移锚：dispatch_per_beat hit 254ns / effect_steady_state 271ns（历史注记 82ns 为异会话读数，Δ≈3× 属会话漂移非代码效应——本批次未动 src）。
- **B** = `reports/2026-12-11-roadmap/baseline/<域>/<id>.json`——manifest baseline_root，runner 仅落盘过 3 组（journal_append_line / effect_steady_state / fxscope_spawn_join，含 rounds 多轮）。
- **C** = `target/criterion/<组>/`——本机陈旧残留（约 2026-11-19～12-12 各波次，未跟踪、非权威、仅本机存在）。
- **D** = 本地无 criterion 产物——证据 = bench 源码注册 + `--list` 对账（`verify/2026-12-13-wave2/reconciliation.json`，42/42 命中）+ 各波次日志/CI（如 view_region_scan 配对数据在 `verify/2026-12-11-roadmap/bench-247/{paired,old-r1-view_region_scan}`）。

环境元数据（A/B 层）：i9-9900K ×16 逻辑核 / Windows 10.0.26200 / rustc-cargo 1.96.0 / x86_64-pc-windows-msvc（`verify/2026-12-13-wave2/env.json`）。

## 1. 维度图例与覆盖标记

七个 workload 维度（对齐 #266 Phase A 第 2 条）：
**规**=输入规模梯度；**并**=并发/超额订阅；**生**=生命周期（cold/steady/resize/close/recovery）；**竞**=竞争与偏斜；**分**=分配/峰值内存/保留量；**吞**=延迟分位与吞吐；**缩**=N/2N/4N scaling。

标记：**✓** 有臂覆盖；**＋** 单点/单层覆盖（不成梯度）；**✗** missing（建议 workload 见注记或 §3/§4）；**N/A** 不适用（契约理由见注记）。

## 2. 主表（G01–G54 逐组）

| id | 组 | manifest 逻辑 ID（criterion 组 @ 源码行） | artifact | feature 口径 | 测量层 | 规 并 生 竞 分 吞 缩 | 注记（缺口建议 / N-A 契约理由） |
|---|---|---|---|---|---|---|---|
| G01 | 核心状态契约 | effect_steady_state@infra.rs:145、dispatch_per_beat:336、multi_producer_admission/dispatch:见 D、syncstore_drain_saturation:2783、state_layout_update:1023(+scope:1073/retention:1126)、effect_compose_matrix:2299（reduce_only 层=纯 Reducer 面）、g01_layer_boundary:contract/infra 分层锚（A′） | A+B+C+A′+D | infra 七-feature 含计量 | **infra**（SyncStore 执行 skeleton 契约；纯契约锚=g01_layer_boundary/contract 臂） | ✓ ✓ ✓ ✓ ✓ ✓ ✓ | 全维在 infra 层覆盖（p1..p32 为严格 2× 配比、k 梯度、留存窗口）。**fresh**：分层已立账——`g01_layer_boundary` 臂名内嵌层边界（contract/reduce_only_beat=裸 reduce+空 EffectBuf 双 black_box 1.2ns；infra/dispatch_beat=同形 dispatch 249.6ns，同 run 相邻计时，差=框架执行层每拍成本）；multi_producer×2 D 层 artifact 已补跑落盘（A′，21+21 臂）。effect_push/compose_forms 等 11 条 D 层缺口仍在 |
| G02 | 效果词表 | syncstore/effect_push_forms:1990（push_range/batch_range/push_vec/batch_vec/push_fresh/batch_fresh × k1..1024）、effect_batch_forward:187 | D+C | infra 含计量 | infra（EffectBuf/Effect 经 SyncStore） | ✓ ✗ ＋ ✗ ✓ ✓ ＋ | k 梯度与 fresh（含 reserve/分配差分）在案。缺：EffectId 受控构造与 staging sibling 成本无臂（建议 EffectId::new + N-sibling staging 微臂，注意折叠纪律）；并发 staging 面缺 |
| G03 | 效果解释 | syncstore/effect_steady_state:145、effect_batch_forward:187、fxscope_spawn_join:255、effect_interpreter_faces:work_sink/panic 两面（A′）、fxscope_spawn_gradient:N=1/2/4（A′） | B+C+A′ | infra 含计量 | infra（EffectRuntime 解释器 / NoFx 直通 / FxScope tokio） | ✓ ✗ ＋ ✗ ＋ ✓ ✗ | **fresh**（#266 P0 三条已补）：①解释器 **panic/forward 分支**负载臂=effect_interpreter_faces（panic/sole_effect 9.3µs=每拍纯 panic 传播+毒锁恢复；panic/last_of_16 10.2µs=15 转发+1 panic；稳态可测形态：每拍拍尾 panic ⇒ 队列归零不无界增长）；②fxscope spawn+join **并发 N 梯度**=fxscope_spawn_gradient N=1/2/4（5.2/10.0/19.2µs，线性）；③真实负载形态=work_sink/k1 4.2µs、k16 62.4µs（每效果 1KiB×8pass mix+原子 sink 写回，任务体同形态——非 toy loop）。16 档与 watchdog/准入饱和臂仍缺 |
| G04 | 回灌与订阅 | observability/notify_dispatch:371（no/one_subscriber）、multi_producer_* 的 causal_feedback_p4 臂 | C+D | infra 含计量 | infra（skeleton Notify/ActionSender 契约经 SyncStore） | ✗ ＋ ✗ ✗ ✓ ✓ ✗ | 稳态零净分配闸在案（infra.rs:386 断言）。缺：订阅者 N 梯度（1/8/64）、订阅建立/拆除（teardown）成本臂、闭门后 dispatch（「永无通知」语义）成本臂 |
| G05 | Store/Driver | syncstore/dispatch_per_beat:336（hit/cancel_unknown_id）、multi_producer_dispatch（receipt 端到端 p1..p32）、syncstore_drain_saturation:2783（close_wait 竞争/空转） | C+D+A | infra 含计量 | infra（runtime.rs driver 闭门入口） | ＋ ✓ ✓ ✓ ＋ ✓ ✓ | p1..p32 严格 2× 配比；close 生命周期两态在案。缺：fail-visible 错误路径计时臂（robust_panic_recovery 仅测试）；pending_actions/快照读侧成本无臂 |
| G06 | 持久化端口 | journal/journal_append_line:239、journal/journal_flush_replay_recovery:3274（7 臂） | B+C+A | infra 含计量 | **infra 参考实现**（JsonlJournal 实现 skeleton JournalPort；端口层零实现） | ＋ N/A ✓ N/A ✗ ✓ ✗ | 并发/竞争 **N/A**：JournalPort 契约为单写者顺序语义（append=缓冲接受、replay 顺序重放），并发面归宿主/实现。缺：①**sync 屏障独立臂**（现「flush 增量」=跨组差分 append_flush_small_hot − journal_append_line，非同组同形臂）；②记录大小梯度仅两档（small/large）；③文件规模 scaling（10 万条/MB 级 replay）；④分配计量臂 |
| G07 | 效果汇 | —（无臂；相邻面仅 effect_push_forms 的 EffectBuf push，非 sink/staging） | — | — | — | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | 全缺：建议 staging sink N-sibling × 满载（Buffered 上限溢出）push 臂 + 多 sibling 组合臂（bounded_staging_compose 测试面为正确性锚） |
| G08 | 时间源 | —（经 scheduler/retry/ratelimit 消费面间接计时） | — | — | 契约（零依赖 trait） | N/A N/A N/A N/A N/A N/A N/A | **整组 N/A**：契约直通调用，无状态、零分配、零 IO——独立微臂必然被 LLVM 折叠（#245 方法论），性能语义由消费面（G27/G28/G29 bench）承载 |
| G09 | 配置契约 | config/merge_load_save@infra_config.rs:50（仅 merge_disjoint/overlap_2layer、merge_deep_8layer 3 臂归 G09 面；load/save 5 臂实为 G54 面） | A | infra_config 纯计时 | infra（ConfigFile::merge 执行 skeleton config 契约） | ✓ N/A ✗ N/A ✗ ✓ ＋ | 并发/竞争 **N/A**：ConfigFile 一次性 builder 契约无共享句柄（manifest 显式 skip，非静默缺）。缺：分配计量（纯计时口径无 allocs/op）、2048 键级 merge 梯度 |
| G10 | 可观测字段 | — | — | — | — | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | alloc 证据（fields_alloc，O(1) 克隆）在案非基准。缺：字段数 N 梯度构造/克隆吞吐臂（可同时钉 O(1) 声明） |
| G11 | lint 阶段表 | — | — | — | — | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | 稳态零堆分配测试在案。缺：规则数×层数 N 梯度 lint 扫描吞吐臂 |
| G12 | 日志路径契约 | —（observability_log 是 G40/G41 面，不含 skeleton logpath resolver） | — | — | — | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | 小面（单 trait）。缺：resolver/验证调用 N 级路径深度梯度臂（轻量） |
| G13 | 变更通知 | observability/notify_dispatch:371 | C | infra 含计量 | infra（skeleton notify 契约经 SyncStore subscribe_notify/Latest） | ✗ ✗ ✗ ✗ ✓ ✓ ✗ | 缺：订阅者 N 梯度、订阅增删生命周期、跨线程投递臂（#266 P2 亦列 notify 端到端） |
| G14 | 解析端口 | — | — | — | 契约（端口零实现） | N/A N/A N/A N/A N/A N/A N/A | **整组 N/A**：skeleton/src/parse.rs 只有契约类型，仓内无 Rust 参考解析器；任何基准测的都是宿主解析器或替身（G36），不能冒充端口语义。若后续引入参考解析器，按 #266 P0 清单补成功/失败/边界/大小梯度/分配峰值臂 |
| G15 | 池契约 | pools/object_pool_acquire_drop:409 | C | infra 含计量 | infra（ObjectPool 实现 skeleton pool 契约） | ✗ ✓ ＋ ✓ ＋ ✓ ✗ | 缺：对象大小/权重借还梯度（weight hook 开销臂）、审计票据投递成本臂（Res 维语义） |
| G16 | 视图契约 | viewbridge/view_publish:1893、view_notify:1909 | D | infra 含计量 | infra（ViewBridge 序列化 + skeleton region_layout） | ✓ ✗ ✗ ✗ ＋ ✓ ＋ | changed 1/16/256、all/filtered 1..256 梯度在案（--list 注册；本地无产物）。缺：并发 publish（多写者桥）臂；D-247-2 分配放大修复已有配对（归 G38 守护） |
| G17 | 退避延迟 | —（std-ext bench retry_async_first_attempt@std_ext.rs:134 未入 manifest） | C | std_ext 无门控 | std-ext | ✗ ✗ ✗ ✗ ✓ ＋ ✗ | 缺：backoff N 步序列（1/2/4/…饱和）、溢出饱和路径、deadline 截断成本臂（fake clock，folding 纪律） |
| G18 | 缓存 | cache/hit_miss_insert_evict_ttl:2554（hit_u32_t1/insert_evict_t1/ttl_hit_t1/expensive_key_get_t1+t4）、cache/cache_contention_persistent:3523（6 臂）；另有 std-ext sync_cache@std_ext.rs:64 | D+A+C | infra 含计量 | **std-ext**（SyncLru/SyncTtl 在 infra bench 内测） | ✗ ✓ ＋ ✓ ✓ ✓ ✗ | 容量 N 梯度缺（256/4k/64k 条臂）。**INCONCLUSIVE 保持显式**：Eq 锁内归因（slow_eq_get_t1=59ns 为 LLVM 折叠，#256 如实标注；重做探针需 data-dependent 长链，另立票）；V::clone 锁内串行化 t4 3.5× 成立 |
| G19 | 时间格式化 | — | — | — | std-ext | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | dev-dep humantime 对照基线在 Cargo.toml 但无臂。缺：rfc3339 format/parse 吞吐 × 大时长梯度臂（含对照） |
| G20 | 编码 | — | — | — | std-ext | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | 缺：encode 吞吐 × 输入规模 + BOM/UTF-16 病态输入矩阵臂 |
| G21 | 文件系统 | —（唯一间接单点：config save_json_atomic 走 fsx 原子写） | A（间接） | infra_config 纯计时 | **std-ext**（fsx 适配层；host FS 责任在宿主 OS） | ✗ N/A ✗ N/A ✗ ✗ ✗ | #266 P0 组。缺：路径规范化 N 深度、元数据/权限/symlink 检查负载、热/冷缓存对比、行大小梯度。并发/竞争 **N/A**：原子写为 fail-visible 单写者语义，TOCTOU 安全边界不以吞吐换正确性（D-252-2 已显式化）。平台分层（unix 臂）归 CI |
| G22 | 稳定哈希 | — | — | — | std-ext | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | 缺：吞吐 × 输入 1B/1KiB/1MiB 梯度臂（输出 black_box 防折叠） |
| G23 | ID 生成 | —（std-ext bench random_id_v4:153 / random_fill_8x8:158，#[cfg(feature="random")]） | C | std-ext + feature=random | std-ext | ✗ ✗ ✗ ✗ ＋ ＋ ✗ | 生成吞吐单点在案（陈旧）。缺：并发生成 t4 臂（熵源竞争面） |
| G24 | 迭代器扩展 | — | — | — | std-ext | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | 纯函数微基准易被折叠（#245 注明）。缺：大输入多维迭代臂（输入+输出双 black_box） |
| G25 | JSON 双模解码 | — | — | — | std-ext（底座=serde_json） | ✗ ✗ ✗ ✗ ✗ ＋ ✗ | serde_json 底座吞吐 **N/A 归 host**。缺：本仓借用/持有双模与 MAX_INPUT_BYTES 上限路径负载臂（512KiB 级输入） |
| G26 | 路径工具 | — | — | — | std-ext | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | alloc 证据（paths_alloc）在案。缺：规范化吞吐 × 路径深度/长度梯度臂 |
| G27 | 限流 | — | — | — | std-ext | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | 缺：refill/consume 并发 t4、时钟回拨路径成本、waiter 有界性面（D-251-5 修复后有正确性测试，无计时臂） |
| G28 | 重试 | —（std-ext bench retry_async_first_attempt:134） | C | std-ext 无门控 | std-ext | ✗ ✗ ✗ ✗ ✓ ＋ ✗ | 首次尝试热路径+alloc 探针在案。缺：N 步重试序列、deadline 中断路径臂 |
| G29 | 定时调度器 | scheduler/scheduler_depth:3747（5 臂）、scheduler/register_cancel_tick:2637（register_cancel_burst_1k/fire_burst_1k）、scheduler/worker_mode:2700（enqueue_with_live_worker_1k）；另有 std-ext scheduler@std_ext.rs:376（register/cancel/cancel_reclaim/pending_control × 1k/10k/100k） | A+D+C | infra 含计量；std-ext 无门控 | **std-ext**（Scheduler）+ infra（worker 面） | ✓ ✓ ✗ ✓ ＋ ✓ ✓ | 1k/10k/100k scaling 与墓碑密度/deadline 分布在案。缺：worker 重启/停机生命周期臂（lifecycle 维空）；严格 N/2N/4N 配比档（现 10×/100× 跳档） |
| G30 | 文本工具 | — | — | — | std-ext | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | 缺：normalize/indent 类大输入梯度臂（folding 纪律） |
| G31 | 埋点观测计数 | —（std-ext bench 内 alloc 探针输出 std_ext.rs:695-706，非 Criterion 臂） | — | — | std-ext | ✗ ✗ ✗ ✗ ✓ ✗ ✗ | 零分配断言以探针形式在案。缺：带/不带埋点对拍臂（增量成本量化） |
| G32 | 同步运行时核心 | syncstore/effect_steady_state:145、dispatch_per_beat:336、multi_producer_admission/dispatch、syncstore_drain_saturation:2783、effect_batch_forward:187 | A+B+C+D | infra 含计量 | infra（runtime.rs） | ✓ ✓ ✓ ✓ ✓ ✓ ✓ | 最全覆盖面：p1..p32 2× 配比、bounded_saturated/slow_reducer/causal_feedback、满队排空/关闭竞争、k1..4096 批转发。缺：p>32 超额订阅臂（轻）；DeferredResume 宽度预算记账面已由 compose_branch_budget 覆盖 |
| G33 | 审计事件流 | observability/audit_faces@infra_observability.rs:72（audit_off/on_one_subscriber/take_history_256/ring_saturated_take_64） | A | infra_observability 纯计时 | infra（SyncStore 事件环，audit.rs 面） | ＋ ✗ ✓ ✗ ✗ ✓ ✗ | 关/开/环排空/环饱和（cap 64 vs 4096 两档）在案。缺：多订阅回调 N、事件体大小梯度、分配计量（纯计时口径） |
| G34 | 异步效果作用域 | syncstore/fxscope_spawn_join:255 | B+C | infra 含计量 | infra（fx.rs，tokio） | ✗ ✗ ＋ ✗ ＋ ＋ ✗ | 缺：in-flight N 梯度（N=1/4/64 并发 fx）、watchdog 超时臂、fx 面准入 bounded 饱和臂（测试在案无计时） |
| G35 | 脚本化测试替身 | — | — | — | 测试替身 | N/A N/A N/A N/A N/A N/A N/A | **整组 N/A**：替身是测试注入面，自身无性能语义（scorecard 明文「替身自身无基准需求」）；其承载的组合路径已由 effect_compose_forms/matrix（compat 臂）覆盖 |
| G36 | 解析测试替身 | — | — | — | 测试替身 | N/A N/A N/A N/A N/A N/A N/A | **整组 N/A**：同 G35；解析端口语义零实现见 G14，替身测速只会误导 |
| G37 | JSONL 账本 | journal/journal_append_line:239、journal/journal_flush_replay_recovery:3274（flush 含 sync 屏障 1.38ms/replay 小大/残尾恢复/超限拒绝/冷文件） | B+C+A | infra 含计量 | infra 参考实现（真实文件 IO） | ＋ N/A ✓ N/A ✗ ✓ ✗ | 并发 **N/A**：单写者顺序契约（同 G06）。缺：①**OLD↔NEW 配对对象**（首次基线无对比，升分硬门槛）；②replay 大文件 scaling（10 万条/MB 级）；③flush 批量梯度（100→10k）；④分配计量臂；⑤unix/mac fsync 语义差异归 CI |
| G38 | 视图桥 | viewbridge/view_publish:1893、view_notify:1909、view_malformed_inputs:3148（7 臂）、view_bytes_payload:1966 | A+D+bench-247 | infra 含计量 | infra（view.rs 桥 + skeleton region_layout） | ✓ ✗ ＋ ✗ ✓ ✓ ✓ | 配对证据在案（见 §5）。缺：并发 publish 臂（多写者）；其余维度配对后覆盖良好 |
| G39 | 区域读器 | viewbridge/region_scan:1938（dense/sparse/hostile × 1k/10k/50k）、view_malformed_inputs:3148、view_bytes_payload:1966 | bench-247+A+D | infra 含计量 | infra（view/read.rs，RawValue 旁路） | ✓ ✗ ＋ ✗ ✓ ✓ ✓ | 配对证据在案（64KiB/1MiB 峰值 33×→≈1×）。缺：并发读写面（读器×写者同时）臂 |
| G40 | 日志落盘面 | observability/log_faces@infra_observability.rs:235-308；P0-A guard observability_log（10 pairs/arm，3 guard arms） | A | infra_observability 纯计时；C4 独立 allocs 计量 | infra 参考实现（logx log-fs 面，真实文件行） | ＋ ✗ ✗ ✗ ✗ ✓ ✗ | P0-A pairs.csv 可独立复算：filesink -0.89%、mask-8-hit -0.68%（均 NO-CHANGE）；mask-passthrough +16.16%（UNEXPECTED-CHANGE，95% bootstrap CI log≈[0.1430,0.1620]）。OLD/NEW src 零差异，bench/docs/Cargo target 改动；当前归类为 harness/codegen-layout 位移候选，不是已证实产品回退。C4 7 个既有 canary allocs/op 逐位相等。详细见 docs/audit/phase2/G40-P0A-review-2026-12-20.md。
| G41 | 日志门面绑定 | observability/log_faces@infra_observability.rs:235-308（emit_unregistered/filtered/noop/overloaded） | A | infra_observability 纯计时 | infra（logx Channel/Registry/ChannelSink） | ✗ ✗ ✗ ✗ ✗ ✓ ✗ | #266 P0 组，缺口清单见 §3-G41 |
| G42 | tracing 桥 | observability/tracing_bridge@infra_observability.rs:154（bridge_no_subscriber/bridge_sink_subscriber） | A | infra_observability 纯计时 | infra（tracingx.rs 兴趣缓存桥） | ✗ ✗ ✗ ✗ ✗ ＋ ✗ | 无订阅早退/有订阅者（fmt+io::sink 隔离 IO）两臂在案（单轮 obs-r1）。缺：无配对数据（≤5 纪律维持）、高频事件饱和、格式化字段数梯度 |
| G43 | 内存治理 | pools/memory_pool_acquire_drop:431、alloc_atomics:1761 | C | infra 含计量 | infra（memgov.rs） | ✗ ✗ ＋ ✗ ✓ ✓ ✗ | #319 补 LeakGuard 全进程窗口误报/漏报与 BoundedRegistry eviction/drop 边界测试；性能仍缺 LeakGuard/BoundedRegistry 专属配对基准 |
| G44 | 内存池 | pools/memory_pool_acquire_drop:431 | C | infra 含计量 | infra（memgov.rs memory_pool） | ✗ ✗ ＋ ✗ ✓ ✓ ✗ | #320 已补 MemoryPool 自身 resize×in-flight 确定性 barrier、factory panic rollback/wakeup、Drop/callback 锁外重入；指标快照非原子语义维持。性能仍缺 class/size 与 t4 配对梯度 |
| G45 | 归还闸 | — | — | — | 测试面（[memgov+pool+testing]） | N/A N/A N/A N/A N/A N/A N/A | **Performance workload 全维 N/A**：testing-only gate，无生产热路径；仅表示无生产性能对象，不表示 scorecard 八维整组 N/A |
| G46 | 分配位点 | pools/alloc_atomics:1761（relaxed_rmw=计量原子开销隔离臂） | C + #333 submitted | infra 含计量 | infra（alloc_site.rs） | ✗ ✗ ✗ ✗ ✓ ＋ ✗ | #333 真实 bump on/off 统计汇总可复算；tracked archive 缺 1,152 个 raw Criterion JSON，manifest rawdir 仍为绝对路径，raw hash 无法独立核验；保持 Perf=4，待原始证据闭环 |
| G47 | 线程池 | threadpool/thread_pool_reject:513（abort/caller_runs/discard/discard_oldest 四策略）、thread_pool_scheduling:2920（idle/busy/saturating_batch_256/thread_spawn_join_cost）、thread_pool_resize:2997（idle/busy×扩缩 2×2）、thread_pool_retirement:3089（idle/drained） | A | infra 含计量 | infra（pool.rs） | ✓ ✓ ✓ ＋ ＋ ✓ ＋ | 全策略拒绝、resize 2×2、retirement 两态、线程创建成本单列（102µs/215µs×4 形态）在案。缺：队列深度梯度、worker N 梯度（臂固定形态） |
| G48 | 对象池 | pools/object_pool_acquire_drop:410、object_pool_shard_skew:2450、byte_budget_contention:600、pool_depth_matrix:3719 | C+D+A | infra 含计量 | infra（objpool.rs） | ＋ ✓ ✓ ✓ ✓ ✓ ＋ | #324 已补 hook/factory 重入、InsertOutcome 与 resize×return 确定性交错语义测试；pool-depth 仍 INCONCLUSIVE，仍缺对象大小/weight hook 配对与 skew 尾延迟证据 |
| G49 | 池化线程池组合件 | —（无 PTP Criterion；邻接：thread_pool_scheduling/thread_spawn_join_cost、ObjectPool pool_depth/shard_skew；手动七维采集见 pooled_thread_pool_multidim.rs） | A（邻接） | infra 示例含 CountingAllocator | infra（pooled_thread_pool.rs；examples/pooled_thread_pool_multidim.rs） | ✗ ＋ ＋ ✗ ✗ ＋ ✗ | 缺：组合态 Criterion + OLD↔NEW；手动 example 为单轮 std::Instant 诊断器，非 Criterion artifact；CountingAllocator 有 Relaxed 原子测量扰动。需分离纯计时/分配计量，并覆盖策略、CallerRuns 并发、两池 resize 顺序与 end-to-end 延迟 |
| G50 | 尺寸分类池 | pools/size_class_acquire_drop:2496（unbudgeted_round_trip / budgeted_round_trip） | D | infra 含计量 | infra（size_class_pool.rs） | ＋ ✗ ✗ ✗ ✓ ✓ ✗ | #326 已补 class 边界、档外 factory panic 计数、多档并发/skew、共享 byte budget 争用与回收、metrics mirror 语义；性能仍仅两档首轮基线，无 OLD↔NEW 配对，原始 artifact 未定位 |
| G51 | 静态组合器 | syncstore/effect_compose_forms:2252（compat/legacy/fused × k1..1024）、effect_compose_matrix:2299（三路径 × reduce_only/dispatch × 13 screening configs = 78 arms；depth 1/2/4、width 1/4/16、output 1/16/64/256/1024、fanout 0/1/3、payload 8B/4KiB/64KiB，target First）、compose_branch_budget:2397（unbounded/budgeted × k1/16/256） | C+D | infra 含计量 | infra（compose.rs combine!/combine_into!） | ✓ ✗ ＋ ✓ ✓ ✓ ✓ | #250 D-250-1：预算收紧 w=64 staging peak 约 -97%，opt-out 六格 allocation/peak 逐字节相同，steady 偏移 ≤3.4%；#235 fused 数字仅单层单 child 1:1 fixture。仍缺复杂深度/多 sibling/fanout/Last-miss 的有效 OLD↔NEW latency、allocation 与 tail 配对；G51 Perf achieved 维持 4 |
| G52 | 原地组合器 | syncstore/compose_mut_gradient:4031（Mut d{1,2,4}×w{4,16}，固定 o16/f1/s8/First，reduce_only+dispatch 12 臂；baseline d2w4 fused/compat dispatch 锚 2 臂）、compose_mut_panic_path（panic_any+catch_unwind，非稳态） | A′ | infra 七-feature 含计量 | infra（compose_mut.rs transactional_reduce/MutRoot/MutNode/BufferedMut） | ✗ ✗ ✗ ✗ ＋ ✗ ✓ | 首轮 fresh 14 臂；ledger 记录 reduce_only d1≈391ns、d2w4≈704ns、d4w4≈6.9µs、d4w16≈331µs；d2w4 dispatch 同 run fused≈1.0µs/compat≈1.7µs/mut≈1.3µs；panic path≈2.9µs（非稳态）。预算 with_branch_budget 未测同形臂。#238 full-grid historical summary: mut recommendation envelope d≥2, f≥1, not(w≥16&Last), 200 paired configs no regression + Ubuntu/macOS direction; raw verify directory is gitignored, not independently recomputable from tracked repo. Keep Perf=4 until reproducible artifacts/re-run and budget arms |
| G53 | 停机编排 | —（#245 低频生命周期域，不登记 Criterion 热路径臂；相邻 SyncStore close/drain 基准不是 shutdown.rs） | N/A | examples/shutdown_multidim.rs 含 CountingAllocator/Instant 单轮粗测，非 Criterion | infra（shutdown.rs） | ✗ ✗ ✗ ✗ ✗ ✗ ✗ | 不以缺少 Criterion 判作优化缺口：手动示例覆盖注册分配、N=0/Done/watchdog 锚、组件数 10/100/1000、N=0 p50/p99；不测真实组件停机耗时，也不是配对性能证据。任何新 SLO 应另做 end-to-end 停机测量 |
| G54 | 配置组装 / ConfigFile | skeleton-infra/benches/infra_config.rs: config_merge_load_save（8 arms；G54 归属 5 臂：load_json_512、load_json_2048、save_json_atomic_2048、load_toml_512、save_toml_512；另 3 merge arms 为 G09/G54 联合面） | C | infra bench / Criterion | infra（config.rs + std-ext/fsx/atomic.rs） | ✓ ✗ ✗ ＋ ✓ ✓ ＋ | config-r1/r2/r3 三轮 median 波动/差异约 0.9%–8.6%，是 baseline 稳定性观察，不是预注册 OLD↔NEW AB/BA。历史原始 parsed-medians/log artifact 未定位在当前 tracked tree，不能声称本轮独立复算；保留 Perf achieved=5，不从三轮基线推导优化收益 |

## 3. Perf=3 组逐组缺口清单（P0，数值组六组；原第七组 G14 已裁决整组 N/A-架构，小节保留作解冻指引）

### G01 核心状态契约（Perf=3）
1. **契约/实现分层未立账**——**fresh（#266 批次 1）**：分层已立账，`g01_layer_boundary` 组臂名内嵌层边界（contract/*=裸 `Reducer::reduce`+空 EffectBuf 双 black_box；infra/*=同形动作 dispatch 端到端，同 run 相邻计时）；「G01 Perf 证据 = infra 层执行契约面」声明已入本账 G01 行测量层列与组头注（benches/infra.rs G01 节）。
2. **D 层 artifact 补跑**——**G01 面 fresh（#266 批次 1）**：multi_producer_admission/dispatch 已补跑落盘（A′ criterion 快照 + baseline_root B 层 JSON，21+21 臂全对账）；其余 11 条（effect_push_forms、effect_compose_forms、view_publish/notify、view_bytes_payload、scheduler_register_cancel_tick/worker_mode、cache_hit_miss_insert_evict_ttl、size_class_acquire_drop、object_pool_shard_skew）仍缺，待后续批次。

### G03 效果解释（Perf=3）
1. 解释器 **panic/forward 分支**负载臂——**fresh（#266 批次 1）**：effect_interpreter_faces 的 panic/sole_effect（9.3µs，每拍纯 panic 传播+毒锁恢复）与 panic/last_of_16（10.2µs，15 次成功转发+1 次 panic）两稳态可测形态（每拍拍尾 panic ⇒ 队列每拍归零、不无界增长；鉴别力预热断言 runtime_panic_count 跟上、每拍必 panic）。
2. **fxscope_spawn_join 并发 N 梯度**——**fresh（#266 批次 1）**：fxscope_spawn_gradient N=1/2/4（5.2/10.0/19.2µs，线性）；N=16 档未做。
3. **真实负载形态**——**fresh（#266 批次 1）**：work_sink/k1 4.2µs、k16 62.4µs（每效果确定性 1KiB×8pass mix + 原子 sink 写回，非 toy loop）；fxscope_spawn_gradient 任务体同形态。

### G06 持久化端口（Perf=3）
1. **sync 屏障独立成臂**：同组同形 append-with-flush vs append-without-flush（现 flush 增量靠跨组差分 journal_append_line − append_flush_small_hot，会话/轮次不可配对）。
2. 记录大小梯度补档（现仅 small/large 两档）。
3. 文件规模 scaling：replay 10 万条/MB 级文件（现 replay 1k）。
4. 分配/峰值计量臂（infra 含计量口径已具备，仅缺报告 allocs/op）。
5. 端口层本体 N/A（零实现）——已按契约理由声明，不补基准。

### G14 解析端口（Perf=N/A-架构，2026-12-14 #276 裁决）
- **整组 N/A 成立**：端口零实现、无 Rust 参考解析器；替身（G36）测速不能冒充端口语义。#266 P0 的 workload 清单（成功/失败/边界/大小梯度/分配峰值）仅在引入参考解析器后适用——届时按清单补，并显式区分「Rust 参考面」与「宿主实现面」。
- 归类与归属规则见 `docs/audit/na-adjudication.md` §2/§3（N/A-架构·端口零实现型；宿主/未来参考实现承载）。原小节题「（Perf=3）」为与 scorecard 的口径冲突残留，已按裁决移除；scorecard G14 Perf 已同步 3→N/A。

### G21 文件系统（Perf=3）
1. 路径规范化/检查负载 × N 深度梯度臂（fsx 纯 CPU 面）。
2. 元数据/权限/symlink 检查负载臂（unix 臂归 CI 平台矩阵）。
3. 热/冷缓存对比（同路径重复 vs 新路径首查）。
4. 原子写大小梯度（复用 config save_json_atomic 形态，512B/64KiB/1MiB）。
5. 并发面 N/A（单写者 fail-visible 契约）已声明。

### G40 日志落盘面（Perf=3）
1. **文件轮转/retention**：filesink_rotation_retention_64stale 已有 20-sample NEW-only descriptive baseline；没有 OLD↔NEW 配对，不能判性能收益/回退。
2. **flush/sync 周期策略对比**：每行 sync vs 批量 flush 仍缺（耐久语义与性能成本分账，#266 P0 明文）。
3. **行大小梯度**：128B guard + 4KiB NEW-only baseline 已登记；4KiB 缺 OLD 对照与配对，梯度未闭环。
4. **持续满载吞吐**：emit_sink_overloaded_sustained_8k 已有 NEW-only descriptive baseline；需 OLD 对照和稳定持续负载配对，不能把单轮登记算完成。
5. **并发 emit t4**：filesink_write_line_128b_t4 已有 NEW-only baseline，缺 OLD↔NEW 配对。
6. **脱敏成本**：8-rule hit 与 passthrough 两 guard 已测；hit 为 NO-CHANGE，passthrough +16.16% UNEXPECTED-CHANGE。OLD/NEW 产品 src 零差异，bench-only harness 新臂可能改变布局/codegen；此为测量装置位移候选，须固定同一 harness 后复测，不能记成已证实产品回退。嵌套字段/错误链仍缺。
7. **分配计量**：C4 7 个既有 canary（config 4 + log 3）allocs/op 逐位相等；新臂（passthrough/rotation/t4/4KiB/sustained）无完整 allocs/op 覆盖，不能宣称 G40 allocation matrix 完成。

### G41 日志门面绑定（Perf=3）
1. **多 sink 扇出梯度**（1/4 sink；现单 sink 面）。
2. 递归失败屏障 perf 臂（50 失败恰 1 告警路径的成本，D-252-5 修复后）。
3. disabled 路径 criterion 级臂（现「静默面零分配」为测试计量非基准臂，D-252-6）。
4. 锁竞争臂（log_channel_locking 测试面无计时对应）。
5. 分配计量（同 G40 口径问题）。

## 4. Perf=4 组缺口摘要（30 组，按主题）

- **std-ext 工具组（G17/G19/G20/G22/G23/G24/G25/G26/G27/G28/G30）——系统性缺臂**：除 G17/G23/G28 有陈旧单点臂、G25 归 host 外，全部无 criterion 臂；且 std-ext bench 未入 manifest 对账（§6 F1）。建议按各自 API 选 1–2 个 N 梯度臂（folding 纪律：输入+输出双 black_box / fake clock），并入 manifest 或显式声明非对账面。
- **订阅/通知/词汇族（G02/G04/G07/G13/G15/G16）**：单线程热路径有臂或相邻面，缺的是**并发 N 梯度与生命周期**（订阅者 N、teardown、staging 上限溢出、weight 借还梯度、并发 publish）。建议每族补 1 个 N 梯度臂 + 1 个生命周期臂。
- **infra 尾组（G33/G43/G44/G46/G49/G51/G52/G53）**：G33 缺并发/事件体梯度；G43/G44 缺 resize×in-flight 与并发 t4（MemoryPool 侧）；G46 缺 on/off 对拍；G49 缺双池组合专用臂；G52 原地路径——**fresh（#266 批次 1 已补）**：compose_mut_gradient 梯度矩阵 + compose_mut_panic_path（非稳态 panic 面）首轮落盘（A′）；G53 缺编排器梯度臂。G51 覆盖最好（矩阵+预算配对），仅缺并发嵌套深档。
- **替身/测试面（G35/G36/G45）**：N/A 成立（契约理由见表），无缺口。

## 5. 已有配对组回归守护（G38/G39/G48）

| 组 | 配对证据 | 守护指针 |
|---|---|---|
| G38 视图桥 | 50k 中位 **0.070×**（9/9 臂同号，10 轮 OLD↔NEW 交替，D-247-1/2/3 收口） | `verify/2026-12-11-roadmap/bench-247/{paired/,old-r1-view_region_scan/,old-baseline-full.txt,run_paired.py}` + #247 收尾评论；原始统计不得被单轮复测覆盖 |
| G39 区域读器 | 64KiB/1MiB 峰值 **33×→≈1×**（allocs 4→3，O(N) 扫描+RawValue 旁路） | 同上 bench-247 配对档 + view_malformed_inputs 判别 assert（计时区段外）纪律 |
| G48 对象池 | D-248-1 确定性证伪 + last-hit 提示 **0.97×（8/8 轮同号，快路径零开销）** | #248 收尾评论与报告；偏斜判定归 perf.yml（object_pool_shard_skew 臂已入库）；pool_depth_matrix 梯度差 17.6% spread 保持 **INCONCLUSIVE** |

守护纪律（#266 Phase C）：三组原始报告保留，回归守护以 perf.yml 滚动基线 + 上述配对档为准；任何单轮复测不得改写原始统计结论。

## 6. 总账级发现（Phase A 附带产出）

- **F1（manifest 覆盖缺口）**：std-ext bench `std_ext` 的 5 个组/单点（sync_cache、retry_async_first_attempt、random_id_v4、random_fill_8x8、scheduler 1k/10k/100k）不在 manifest 42 条对账内——G17/G18(std-ext 面)/G23/G28/G29(std-ext 梯度) 的证据无 manifest 逻辑 ID 与 artifact 恒等路径。建议：manifest 增补 std-ext 条目或在头注声明「std_ext target 非对账面」。
- **F2（artifact 缺口）**：manifest 42 条 implemented 中 **13 条本地无 criterion 产物**（multi_producer×2、effect_push_forms、effect_compose_forms、view_publish、view_notify、view_bytes_payload、scheduler_register_cancel_tick、scheduler_worker_mode、cache_hit_miss_insert_evict_ttl、size_class_acquire_drop、object_pool_shard_skew；view_region_scan 有 bench-247 配对档）；B 层 baseline_root 仅 3 组。建议 runner 补跑落盘（Phase A 第 4 条「artifact 追踪」的硬缺口）。
- **F3（口径性 M 维缺口）**：infra_config / infra_observability 两个 target 为系统分配器纯计时口径 ⇒ G09/G33/G40/G41/G42/G54 的分配/峰值维度系统性无读数。建议：为 P0 组（G40/G41）补含计量口径变体臂，其余组按需。
- **F4（INCONCLUSIVE 保持显式）**：G18 Eq 锁内归因（LLVM 折叠，探针重做另立票）；G48 pool_depth_matrix 池宇宙梯度（跨轮 spread 17.6%）。两项在 scorecard/本账均为显式状态，不因本账关闭而改分。
- **F5（占位口径更正）**：派单文所称 manifest「21 组基准+4 显式占位」为 #245 时点旧态；当前 HEAD 实态 = **42 条逻辑 ID（21 个 criterion 组）/ 9 域全 implemented / status=missing 清零**（#256 后），4 处显式 skip/占位以注记形式存在（如 config 并发读写显式 skip）。

## 7. 环境与追踪元数据

- A 层产物：commit `6ca6fcf051af038877e7d4d357f20be39a6d1cb2`（wave2 运行时 HEAD）、env `verify/2026-12-13-wave2/env.json`、--list 对账 `reconciliation.json`（42/42）。
- 本账编制时工作树 HEAD：`b2f76ce`（#256 后续 docs 波次）。
- 本机纪律：机械盘（ST2000LM015）低 IO——所有本地 artifact 只读测绘，未重跑任何基准。
- 本账为只读测绘产物，不改 manifest/代码；改分与派单归 #266 Phase B/C（PM 主导）。例外（2026-12-14）：#276 尾节裁决授权的口径冲突修正直接落账。例外（2026-12-20）：审计方依据 #319–#330 已进入 main 的源码/测试更新，同步 G43/G44/G46/G48/G50 证据描述，并将 G45 的 Performance workload 范围明确为 N/A；不改 benchmark manifest、不宣称新性能结果。scorecard 的 N/A 改分另记于其文末与 na-adjudication.md。
