# Phase 2 逐组重审：G43–G54（infra 尾段）

> 对应 GH issue #254 Phase 2（54 组逐项重新审计与整改）的 D 切片。
> 审计日：2026-12-13。基线：main HEAD `112d916`（与 C 切片同基线；#246–#253
> 专项 + #244 终审 / #255 trait 审计 / #256 基准补录均在 HEAD 内）。
> 切片映射（按 inventory 实际归属，全部 `udf-skeleton-infra`）：G43/G44/G45 =
> `memgov.rs`（G44 为内联私有模块 `memory_pool`:410 起；G45 re-export 在
> :1020-1021——inventory 写「L1003」为行漂移，非缺陷，同 #255 T18/T19 漂移
> 处理口径），G46 = `alloc_site.rs`，G47 = `pool.rs`，G48 = `objpool.rs`，
> G49 = `pooled_thread_pool.rs`，G50 = `size_class_pool.rs`，G51 = `compose.rs`，
> G52 = `compose_mut.rs`，G53 = `shutdown.rs`，G54 = `config.rs`。
> 方法：**只读审计**。trait 面按 `docs/audit/trait-contract-audit.md`（#255，
> 32 trait × 八项 = 256 格，covered/not-applicable/gap = 0）直接引用不重做
> ——本切片命中：T24（`FragmentMut`，G52，compose_mut.rs:32）、T28
> （`SpawnGate`，G47，pool.rs:766）、T29（`RejectPolicy`，G47，pool.rs:849），
> 三者全 covered 无 gap。
> 缺陷四分类：`confirmed-bug` / `validation-gap` / `design-tradeoff` /
> `needs-verification`（无实证禁拍定级）。scorecard 改分不归本审计；本文件给
> 现分（= scorecard 基线 + 2026-12-12 终审改分 + #256 Perf 补录后现值）+
> 目标分（附达标所需证据）。
> 测试矩阵证据（本审计实跑，非转抄）：
> - `cargo +1.96.0 test -p udf-skeleton-infra --all-features`：**exit 0**，
>   107 个 target / **1040 passed + 0 failed** + 1 ignored（doctest），日志
>   `verify/2026-12-13-wave2/phase2d-test.log`。⚠️ C 切片记录的
>   `fx_telemetry_isolation` AV 拦截环境例外**本轮未复现**（该 exe 正常执行
>   1 passed）——进一步佐证 phase2c 判定「拦截为时序竞争，非代码缺陷」。
>   本切片相关 target 计数：memgov 16 / memory_pool 27 / byte_budget 19 /
>   pool_budget_axes 11 / alloc_site 10 / object_pool 51 /
>   drop_contract_unwind 1 / thread_pool 35 / pool_base 15 /
>   pool_reject_shutdown 2 / pool_self_join 3 / threadpool_resize_reservation 4 /
>   pool_acquire_timeout_overflow 2 / pooled_thread_pool 8 / size_class_pool 8 /
>   compose_matrix_equivalence 28 / compose_into 3 / combine_teststore 11 /
>   causal_budget 13 / compose_branch_budget 8 / compose_mut 4 /
>   compose_matrix_mut_equivalence 28 / shutdown 15 / shutdown_watchdog_bound 6 /
>   config 7 / config_limit 7 / config_depth 12 / config_permissions 0
>   （unix-gated 文件，Windows 本地 0 收集；unix 臂归 CI 三平台矩阵）。
> 审计范围声明：G48/G47/G54 为强证据组（#248/#252/#256 刚收口），按「证据
> 复核 + 抽样」降耗执行（如实标注）；其余组 ≤15 分钟全量读码。已知的跨切片
> evidence-missing 项（G35/G36 替身专项面、G22/G19 边界向量）**不在本切片**，
> 不在本文件补——列于文末缺口总表引用。

---

## G43 内存治理（skeleton-infra/src/memgov.rs 主体，`[memgov]`）

**公开面**（7/7 与 inventory 一致）：`Eviction`（memgov.rs:20）、`BoundError`
（:33）、`BoundedRegistry`（:57）、`CountingAllocator`（:188）、`LeakGuard`
（:293）、`LeakReport`（:374）、`expect_empty`（:383）。

1. **功能边界**：有界容器族 + 进程级 counting allocator + 泄漏断言三判据；
   零外部依赖纯 std（memgov.rs:1-3 doc）。LRU/TTL 精确语义显式让位
   `std_ext::cache`（:5-7 doc 分工成文）。
2. **关键不变量**：①「上限+策略必填」由构造签名类型强制（Eviction doc
   :3-12，无默认无界构造）；`max==0` 构造期 panic（:91-95 assert fail-fast）；
   ②insert 满：Reject → `Err(BoundError)` fail-closed 原内容不动 / EvictOldest
   → `pop_first` 再插（:107-121）；已存在 key 覆盖不触发淘汰（:104-106）；
   ③`get_mut` 只回 `&mut V`，键面类型级不可达（compile_fail doctest :113-118
   钉死键序不可篡改）；④`CountingAllocator` realloc 同块扩缩=live 面不动、
   churn 面 +1/+1（:280-283）；⑤`LeakGuard::arm` 探针读**累计面**防并发净额
   假阴性（:313-320 doc，LIVE_ALLOCS 单调不减）；`is_enabled` 诚实降级闸
   ——「未观测」≠「无泄漏」（:307-312、:318-323 doc）；Drop 兜底绝不 panic、
   best-effort stderr（:365-374）；⑥`expect_empty` panic 带 len/capacity 现场
   （:383-386）。
3. **调用/状态图**：`arm()` 记基线 → 作用域内分配/释放走全局
   `CountingAllocator`（LIVE_ALLOCS/LIVE_BYTES/TOTAL_* 原子账）→ `check()`
   双 delta 判据 / Drop 兜底 stderr；`BoundedRegistry` 独立（BTreeMap + 上限 +
   策略，深拷贝 Clone 语义 :66-69 doc）。
4. **缺陷**：无 confirmed-bug、无新线索。scorecard 既有备注「泄漏报告的
   误报/漏报边界（Weak 存活形态）无专项测试」复核后**仍成立**（tests/memgov.rs
   16 测无 Weak/Arc 形态专项）＝ validation-gap（低，scorecard 在案，非新）。
5. **设计取舍**：K 单调指派契约（乱序如实退化为 EvictMinKey，禁静默补偿，
   :8-11 doc）＝ design-tradeoff（文档化，接受）；Clone=深拷贝非共享句柄
   （:66-69 doc）；Relaxed 原子序（计数无跨变量因果，doc 同 alloc_site 纪律）。
6. **建议修改**：无必须项。可选（低优先级）：Weak/Arc 存活形态下泄漏断言
   边界补 1-2 专项测试（归后续测试票，不阻塞）。
7. **测试矩阵**（今日全绿）：`tests/memgov.rs` 16 测——计数/峰值/reset
   （:61）、churn 单调（:96）、LeakGuard clean/leak-exact-delta/并发波动存活
   （:132/:147/:174）、expect_empty panic 现场（:224）、realloc live bytes
   （:235）、borrow 查找/删除零分配（:281/:358）。
8. **性能矩阵**：无本组专属 criterion 臂。邻接证据：`pools/alloc_atomics`
   （#248 期臂数计数分配器原子开销，manifest:implemented）——归 pools 域
   资产、非 G43 专项；按「无基准 → Perf ≤4」纪律 Perf 维持 4。

**八维评分**（现分 = scorecard 现值；G43 无终审改分记录）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | fail-closed/覆盖不淘汰/max0 panic/键面不可达全钉死（:91-121 + compile_fail）；9 需 Weak 形态泄漏边界矩阵（缺陷④） |
| Conc | 8 | 8 | 累计面探针防假阴性（:313-320）+ 测试串行纪律（tests:26）；无锁面，无缺口 |
| Perf | 4 | 5 | 无臂；5 需 registry insert/evict/LeakGuard check 臂入 #256 式 criterion 面 |
| Res | 8 | 8 | 上限+策略签名强制=结构性资源上界（:3-12、:57-63）；无缺口 |
| API | 8 | 9 | 零依赖手写 Display/Error 同形纪律（:29-38）+ Borrow 借用形查找（:127+）；9 需 consumer-sim 正反例面扩充 |
| Obs | 7 | 7 | LeakReport 双 delta + expect_empty 现场文案即本组观测面；小面不适用升分 |
| Test | 8 | 9 | 16 测含并发波动与零分配锚；9 需 Weak 边界 + 多线程窗口扩展 |
| Doc | 7 | 8 | 类型级 doc 详（LeakGuard 三段语义成文）；模块头偏简；8 需模块头补三判据对照表 |

---

## G44 内存池（memgov.rs 内联私有模块 `memory_pool`:410 起，`[memgov+pool]`）

**公开面**（5/5 与 inventory 一致，经 :1017 re-export）：`MemoryPool`、
`MemoryPoolMetrics`、`MemoryTuning`（:429）、`PoolAcquireTimeout`（:467）、
`PoolGuard`。

1. **功能边界**：字节预算池化（含 `with_byte_budget` opt-in 全局字节轴，
   D-248-2）；池深+闲槽上限两参封顶 + 逐调用必填超时（D21 签名强制，
   :429-437 doc「无默认无限等」）。
2. **关键不变量**：①`MemoryTuning.max` = idle+borrowed 总量上限（:431-434）；
   ②`PoolAcquireTimeout` typed 超时面（:465-481，Copy 零分配、Display 仅错误
   路径）；`Duration::MAX` = 无实际期限不 panic（issue#116 修复语义，测试
   `pool_acquire_timeout_overflow.rs` 2 测钉死，表示范围边界先于取锁）；
   ③`MemoryPoolMetrics.in_flight` = created−(idle+已交付) 饱和减法
   （:450-459，issue#248 D 五轴「in-flight」轴显式化）；**逐面快照口径**与
   core 相同、与 idle/borrowed 非同一时刻复合快照——诊断读数不作裁决
   （:455-459 doc，**已文档化语义，本审计未动**）；④`CachePad` align(64)
   账本锁/槽位锁伪共享隔离（:423-428）；⑤毒锁 fail-fast `lock` helper
   （:418-421，同 pool.rs 纪律）；⑥resize 与在途预留竞态=预留席位存活收敛
   （`pool_budget_axes.rs::memory_pool_resize_racing_in_flight_factory_seat_survives_and_converges`
   :305 钉死）；⑦工厂 panic 原样传播+配额回滚（同 objpool 纪律交叉引用）。
3. **调用/状态图**：acquire（期限窗内：闲槽→复用 / 配额空位→工厂新建（in_flight
   窗口）→ 超时 `Err(PoolAcquireTimeout)`）→ PoolGuard RAII 归还 → idle/裁剪；
   resize（PoolBase::validate 纯校验先行，pub(crate) pool.rs:50 同源复用）。
4. **缺陷**：无 confirmed-bug。D-248-2（预算轴歧义/快照指标）confirmed-fixed
   @ main（defects.md：per_class_max 消歧同款纪律 + `in_flight` 读数 + 预留
   三态文档；快照语义未动）。快照非原子＝ design-tradeoff（文档化，#248 明文
   不得误改）。
5. **设计取舍**：超时逐调用必填（D21）；`with_byte_budget` opt-in 全局字节轴
   opt-out 零成本（`size_class_without_byte_budget_has_zero_byte_axis`
   pool_budget_axes.rs:236 钉死——字节轴缺省零开销）。
6. **建议修改**：无必须项。口径备注（不改分）：本组 `pools/
   memory_pool_acquire_drop`、`pools/byte_budget_contention` criterion 臂自
   #245/#248 期已在案（manifest:implemented），按 scorecard 评分口径「有
   bench 臂覆盖的组 Perf 记 5」现表仍为 4——差异如实记录，改分归 PM 独立评审。
7. **测试矩阵**（今日全绿）：`tests/memory_pool.rs` 27 测（acquire 复用/
   非法配置 fail-fast/超时/零超时=非阻塞 try-acquire/竞争下 max 硬上界/
   resize 三面：非法拒绝不动状态、扩容解等待不耗满超时、缩容裁 idle 且 created
   配额跟随，:75-:251+）+ `pool_budget_axes.rs` in-flight/resize-race 2 测 +
   `byte_budget.rs` 19 测（共享）+ `pool_acquire_timeout_overflow.rs` 2 测；
   examples `memory_pool_profile.rs` 在案。
8. **性能矩阵**：既有臂 `pools/memory_pool_acquire_drop`、
   `pools/byte_budget_contention`、`pools/alloc_atomics`（邻接）；#256
   `pool_depth_matrix` 为 **ObjectPool 面**（G48 证据，不覆盖本组）。全部无
   OLD↔NEW 配对 → 按铁门不升分，Perf 维持 4。

**八维评分**（现分 = 基线 + 终审改分：API 7→8、Obs 6→7、Doc 7→8）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 7 | 9 | 超时面/硬上界/工厂 panic 回滚/resize 竞态收敛全测；9 需饱和+取消+Drop 三态故障注入矩阵化（现散在 27 测内） |
| Conc | 7 | 8 | resize×in-flight 竞态收敛测试（pool_budget_axes:305）+ CachePad 隔离；8 需跨核争用确定性测试面 |
| Perf | 4 | 6 | 两臂在案（无配对）；6 需配对测量 + 多容量/多容量×线程矩阵 |
| Res | 7 | 8 | max 硬上界竞争测 + 字节轴 opt-in + in_flight 可观测；8 需饱和/溢出路径量化证据 |
| API | 8 | 8 | 三参封顶 + 逐调用必填超时（D21）+ Borrow<PoolMetrics> 统一核心读数（:462-465）；trait-audit T17 关联面 covered |
| Obs | 7 | 7 | in_flight 五轴显式化 + 快照口径如实声明；已达小面诚实上限 |
| Test | 8 | 9 | 27+2+19+2 四面覆盖；9 需 Drop/析构序专项（现靠 objpool 侧 drop_contract_unwind 交叉） |
| Doc | 8 | 9 | in_flight/三态/快照口径 doc 详（:445-459）；9 需 acquire 四路径对照表化 |

---

## G45 归还闸（memgov.rs:482-489 定义，:1020-1021 re-export，`[memgov+pool+testing]`）

**公开面**（1/1 与 inventory 一致；inventory 写「L1003」＝行漂移，实际
:1020-1021）：`ReturnGate`。定义处 `#[cfg(feature = "testing")]` +
`#[doc(hidden)]`（:481-483）——**生产构建无本类型、热路径无任何检查**
（:478-480 doc，issue#98）。

1. **功能边界**：测试专用确定性竞态缝——把归还线程挂在「core 已裁决、槽位
   未提交/配额未回吐」窗口，供测试确定性复现跨锁提交竞态。
2. **关键不变量**：①armed/entered 两态（:487-495）；②仅 testing 构建存在
   （cfg 门=结构性保证非纪律约束）；③doc(hidden) 非公开承诺面（脱文档即
   显式声明非 API 契约）。
3. **调用/状态图**：测试 arm gate → 归还路径进窗口挂起 → 测试线程注入并发
   观察 → release 放行（tests/memory_pool.rs:544 起 `ReturnGate` 消费面）。
4. **缺陷**：无 confirmed-bug。scorecard「无独立证据文件」备注复核后仍成立
   ＝ validation-gap（低）：专项消费面仅在 tests/memory_pool.rs（:544+），
   无 `tests/return_gate.rs` 类独立文件。
5. **设计取舍**：cfg(testing) 门控 + doc(hidden)＝ design-tradeoff（测试缝
   不进生产面，文档化，接受）。
6. **建议修改**：无必须项。可选：若未来 MemoryPool 归还路径改动，把 gate
   消费测试显式列出清单防漂移（注释级，无需新文件）。
7. **测试矩阵**（今日全绿）：消费面在 `tests/memory_pool.rs` 27 测内的
   ReturnGate 模块（:544-:642，ReleaseOnDrop RAII 放行纪律）。
8. **性能矩阵**：无臂（生产零检查=结构性零成本，无需测量；testing 构建本
   就非 perf 面）。

**八维评分**（现分 = 基线，无改分记录）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 8 | 生产零检查 cfg 结构性保证（:481-483）；测试面本身正确性由消费测试隐证；8 已达小面诚实上限 |
| Conc | 8 | 8 | 两态 Mutex+Condvar，窗口语义=测试缝专用；无缺口 |
| Perf | 4 | 4 | 生产面结构性零成本（cfg 门）；不适用基准 |
| Res | 8 | 8 | 无资源持有（仅状态机）；无缺口 |
| API | 8 | 8 | doc(hidden)+cfg 门双保险封死误用面 |
| Obs | 6 | 6 | 诊断语义=测试自身断言；不适用升分 |
| Test | 6 | 8 | 消费面真实存在（memory_pool.rs:544+）但无独立证据文件；8 需独立 return_gate 测试文件 |
| Doc | 7 | 8 | 窗口语义 doc 成文（:478-486）；8 需把「测试→gate」映射表写进 doc |

---

## G46 分配位点（skeleton-infra/src/alloc_site.rs，`[memgov]`）

**公开面**（5/5 与 inventory 一致）：`AllocSite`（:96）、
`set_global_enabled`（:147）、`global_enabled`（:152）、`find`（:178）、宏
`alloc_sites!`（:214，macro_rules 文本作用域）。

1. **功能边界**：按站点归集的资源计数**机制层**（:1-3 doc）；阈值判定/上报/
   序列化等策略层显式不做（「收窄声明」:39-41 doc）；与 CountingAllocator
   （进程级）/log-embed（tracing 埋点）三种口径分工成文（:36-38 doc）。
2. **关键不变量**（模块头 8 条 armor，:18-35 doc，逐条对表测试）：①Relaxed
   原子序（无跨变量因果）；②开关检查序先全局后站点；③禁用路径零写入、
   「开关≠清零」（历史计数保留）；④枚举序=宏声明序（const 数组编译期定死）；
   ⑤同表重名无编译期校验、`find` 返回首个命中（采用方纪律如实声明）；
   ⑥伪共享不预付（升级路径 align(64) 登记在案）；⑦全路径零堆分配；
   ⑧每宏调用独立静态表（表间互不干扰，测试隔离天然成立）。
3. **调用/状态图**：`alloc_sites!` → 常量静态表（无 ctor 无惰性初始化）→
   `bump`（两级闸）→ `count`/`reset`/`set_enabled`/`find` 全 `&self`/纯读。
4. **缺陷**：无 confirmed-bug、无新线索。scorecard 备注「全局开关的并发
   可见性测试薄」复核：Relaxed 语义+串行测试纪律（tests:46 serial Mutex）下
   该备注为**口径性备注而非缺口**（本件无跨变量因果需求，doc armor①已声明
   语义边界）——不改分类，如实记录。
5. **设计取舍**：重名不做编译期校验（armor⑤）；伪共享不预付（armor⑥）＝
   design-tradeoff（文档化，接受）。
6. **建议修改**：无必须项。
7. **测试矩阵**（今日全绿）：`tests/alloc_site.rs` 10 测（bump/全局闸关停
   恢复/站点闸/表序与名/命中未命中/重名首个/双表独立/reset 只清计数/窗口
   计数/热路径零分配 :247）+ doctest 2 处（:55-69 宏形态、:88-94 手工形态）
   + examples `alloc_site_multidim.rs`。
8. **性能矩阵**：无 criterion 臂（bump 双闸成本未测）；邻接
   `pools/alloc_atomics` 计量计数分配器（不同口径）。Perf 维持 4。

**八维评分**（现分 = 基线，无改分记录）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 8 条 armor 逐条对表测试+收窄声明；9 需表间/跨平台布局向量（armor④ 跨平台断言已部分覆盖） |
| Conc | 8 | 8 | Relaxed 语义边界如实成文+串行测试纪律；无锁竞争面（独立 static），无缺口 |
| Perf | 4 | 5 | 无臂；5 需 bump 双闸/check 读侧臂数量级锚 |
| Res | 8 | 8 | 静态表零堆、零惰性初始化（结构性）；无缺口 |
| API | 8 | 9 | 宏+手工双登记口+find 反查；9 需 consumer-sim 反例面（重名/独立表语义） |
| Obs | 7 | 8 | 本组即观测机制层；8 需与 log-embed/CountingAllocator 三口径对照表落 docs/reference.md |
| Test | 7 | 8 | 10 测+2 doctest+example；8 需并发 bump 窗口饱和计数测试 |
| Doc | 7 | 8 | 模块头心智模型+armor+收窄三段式已很完整；8 需 example 目录交叉引用补齐 |

---

## G47 线程池（skeleton-infra/src/pool.rs，`[pool]`）【证据复核+抽样口径】

**公开面**（18/18 与 inventory 一致）：`AUDIT_RING_DEFAULT_CAP`（pool.rs:38）、
`PoolBase`（:415）、`Task`（:702）、`ThreadSpawnError`（:711）、`RejectCause`
（:743）、`SpawnGate`（:766）、`AllowAllSpawns`（:773）、`RejectedTask`
（:787）、`ThreadPoolTuning`（:821）、`RejectPolicy`（:849）、`PoolHandle`
（:857）、`AbortPolicy`（:936）、`CallerRunsPolicy`（:939）、`DiscardPolicy`
（:942）、`DiscardOldestPolicy`（:945）、`ThreadPoolMetrics`（:1064）、
`SelfJoinError`（:1108）、`ThreadPool`（:1144，`G: SpawnGate = AllowAllSpawns`
默认单态化零开销）。trait 面：T28/T29 全 covered（trait-contract-audit.md，
引用不重做）。

1. **功能边界**：`PoolManaged` 的 worker 调度特化；管理面委托 `PoolBase`
   （组合件不是池：校验/水位/审计/计数，:1-10 doc）；创建闸泛型 seam
   （:1149-1152 doc，测试/仿真注入确定性失败）。
2. **关键不变量**（抽样复核，doc/test 双锚）：①四策略全谱+typed 现场：
   Abort 退还（:936）、CallerRuns 内联+panic 按普通调用传播（T29 covered，
   pool.rs:918-923 引用）、Discard 计数、DiscardOldest 单临界区原子换血
   （issue#118，T29 covered）；②PoolHandle 封死「策略再提交」自指递归
   （pool.rs:859-862 引用）；③`ReservationGuard` 回滚：worker 创建 unwind 中
   **恢复毒锁**而非二次 panic（:1178-1198，模块 doc 明示为 Drop 期毒锁例外，
   不违反 fail-fast 纪律）+ `reconcile_shrink` 防 stale shrink token 退役
   core worker（tests :929/:1016 两守卫）；④SelfJoinError 带出口文案
   （:1108-1121）；⑤审计槽 pending FIFO 有界+投递丢弃与 ring 溢出分账
   （:148-158，issue#75）；⑥resize：`validate` 纯函数先行（:50）+ 非法入口
   拒绝不动状态。
3. **调用/状态图**：execute → 队列/worker 判定 → 拒绝策略 →（策略消化 |
   退还 `Err(RejectedTask)`）；shutdown → 闸关 → 排空 → join；resize →
   validate → 扩（spawn 立即）/缩（exit token，busy worker 完成当前任务）。
4. **缺陷**：无 confirmed-bug。scorecard 备注「shard/配额语义同 D-248 族
   风险面」复核：D-248-1 已由 #248 对 ObjectPool 确定性证伪+addressed
   （defects.md），本组的 resize×配额面有
   `threadpool_resize_reservation.rs` 4 测钉死——备注**部分过期**（D-248 族
   风险已收口，scorecard 行未随翻）；「resize 与拒绝策略交互的故障矩阵薄」
   仍成立＝ validation-gap（低）：无「resize 缩容 × 队列满 × 拒绝策略」
   组合注入测试（resize/拒绝各自有测，交互面未构造）。
5. **设计取舍**：单权威 Mutex 起步 + 账本锁/审计锁分离 + 回调锁外
   （:24-27 doc，「接口形态不堵无锁演进」）＝ design-tradeoff（文档化）。
6. **建议修改**：无必须项。可选：补 resize×reject 交互注入 1-2 测（归
   后续测试票）。
7. **测试矩阵**（今日全绿，35+15+2+3+4+2+3+2=66 测）：`thread_pool.rs` 35
   （构造校验×4/生命周期×3/drop-drain/resize×5/四策略+自定义×5/metrics×3/
   audit 流/task panic 不砖池/并发压力/SpawnGate 注入×8：构造失败 typed、
   partial resize 失败现场、任务退还、join 后 live 数、rollback 双守卫）；
   `pool_base.rs` 15 / `pool_reject_shutdown.rs` 2 / `pool_self_join.rs` 3 /
   `threadpool_resize_reservation.rs` 4 / `pool_acquire_timeout_overflow.rs`
   2（注：该文件实为 MemoryPool 面（issue#116），scorecard G47 行列入属
   跨组登记，实归 G44 证据）；`pool_audit_concurrent_delivery.rs` 3 /
   `pool_weight_hook_cross_pool.rs` 2（池契约共享证据，G15/G47 分账）。
8. **性能矩阵**（#256 新增，`verify/2026-12-13-wave2/criterion/thread_pool_*/`）：
   `thread_pool_scheduling`（idle 229ns / busy 290ns / saturating_batch_256
   6.84µs）、`thread_pool_resize`（idle_up 201.9µs / idle_down 2.3µs /
   busy_up 128.7µs / busy_down 332ns）、`thread_pool_retirement`
   （shutdown_join_idle 96.1µs / drained 34.1µs）、`thread_pool_reject` 补
   discard 68ns / discard_oldest 86ns（abort 25ns / caller_runs 23ns 既有）、
   `thread_spawn_join_cost` 102.1µs 单列（协议第 4 条）。全部首轮基线**无
   配对** → Perf 维持 5 纪律不变。

**八维评分**（现分 = 基线，无终审改分记录）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 35 测含 SpawnGate 注入全谱+rollback 双守卫；9 需 resize×reject 交互注入（缺陷④） |
| Conc | 8 | 9 | 单权威锁+账本/审计分锁+回调锁外+审计在途 FIFO；9 需跨核争用确定性测试面 |
| Perf | 5 | 7 | #256 六组臂首轮基线在案（无配对）；7 需配对测量+竞争轴矩阵 |
| Res | 7 | 8 | 队列 cap+core/max 上界+审计 pending FIFO 有界分账（:148-158）；8 需饱和路径专项证据 |
| API | 8 | 9 | 泛型 gate 默认零开销+typed 现场族+T28/T29 covered；9 需 consumer-sim 反例面 |
| Obs | 7 | 8 | 池域审计环全谱（gate 快路径+代次+pending 分账）；8 需审计饱和消费侧端到端 |
| Test | 8 | 9 | 66 测七文件；9 需交互矩阵（缺陷④） |
| Doc | 7 | 9 | 模块头性能纪律四条+组合件边界（:1-27）；9 需四策略语义对照表化（现散于各类型 doc） |

---

## G48 对象池（skeleton-infra/src/objpool.rs，`[pool]`）【证据复核+抽样口径】

**公开面**（8/8 与 inventory 一致）：`ResetPhase`（objpool.rs:279）、
`ObjectPoolTuning`（:293）、`ObjectPoolMetrics`（:313）、`ShardQuotaSnapshot`
（:361，D-248-1 诊断面）、`ByteBudget`（:443）、`ObjectPool`（:703）、
`Pooled`（:1676）、`Owned`（:1738）。

1. **功能边界**：有状态对象池（reset 钩子/有界降级/分片槽位），主能力
   `Pooled::DerefMut` 捞出改参即用（:1-5 doc，ADR 0010）。
2. **关键不变量**（模块 doc :7-65 全谱复核）：①acquire 四路径固定序永不
   阻塞永不失败：本片有货 → last-hit 提示片起轮转（快路径零 TLS 写/零原子
   ——issue#248 B，:13-16 doc）→ 工厂新建（配额回滚后 panic 原样传播）→
   降级直构（不入宇宙、归还即释放，:16-22 doc）；②`degraded` 与
   `constructed` 两计数独立不得混账（:24-29 doc）；③reset 钩子锁外+独占
   借用，OnReturn 相 catch_unwind 兜底（丢弃+计数，禁 abort），OnAcquire 相
   原样传播（:31-47 doc，双测试钉死）；④新构造对象不调 reset（:45-47）；
   ⑤`dropped_overflow` 与 `reset_panicked` 三因分账（容量因/钩子因，
   :49-54 doc）；⑥unwind 感知归还：Drop 首查 `panicking()`，不回池直接销毁
   + `panic_dropped`（r2d2 #31 防御，:56-65 doc）；⑦归还重入=明确 panic
   （thread_local 在途标记，:63-65 doc）。
3. **调用/状态图**：acquire（四路径）→ Pooled（DerefMut）→ Drop（unwind
   检查 → reset → idle/裁剪/降级释放）→ 审计发射（PoolAuditSink 共享抽取件，
   pool.rs:161-165）；`shard_quotas()` 读侧快照（D-248-1 诊断）。
4. **缺陷**：无 confirmed-bug。D-248-1 状态 lead-partially-disproven &
   addressed（defects.md：跨片配额机制 main 已存在，单线程 12 件确定性证伪
   「配额不可用」；真实成本=扫片锁步与争用尾 → last-hit 提示 + shard_quotas
   诊断；**偏斜改进本机噪声地板 INCONCLUSIVE，criterion 偏斜臂已入库交
   perf.yml 判定**——本审计复核：偏斜臂 `object_pool_shard_skew` +
   `pool_depth_matrix` 梯度 6 臂在案，其中宇宙梯度 max16_t8 448µs vs
   max1024_t8 482µs 的 7% 差在跨轮 spread 17.6% 内＝ **INCONCLUSIVE 不得当
   达标证据**（bench256-receipt §二如实标注）；scorecard G48 行「偏斜判定归
   perf.yml」口径与本审计一致）。
5. **设计取舍**：降级直构（永不丢工作，borrow_timeout 语义退役）＝
   design-tradeoff（文档化+G49 交叉引用）；last-hit 提示正确性不依赖提示值
   （最坏=全扫，:13-16 doc）。
6. **建议修改**：无必须项；偏斜/梯度判定按既有口径归 perf.yml 滚动基线
   （非本审计范围）。
7. **测试矩阵**（今日全绿，51+19+1=71 测 + 跨组共享文件分账）：
   `object_pool.rs` 51（doc 引用的五钉子：factory_panic_rolls_back…、
   degraded_when_universe_full…、reset_panic_on_return…、
   reset_on_acquire_panic_propagates…、unwind_return_destroys…全部在内）；
   `byte_budget.rs` 19（字节轴饱和/释放/回收，与 G44 字节轴共享证据）；
   `drop_contract_unwind.rs` 1。`pool_budget_axes.rs`（11 测）为 **G44/G48/
   G50 三组共享证据文件**（#248 交付）：本组净锚=weight 钩子 panic 零泄漏
   :73、insert 相传播 :123、pool_drop 释放共享预算 :153、shard_quotas 有界
   :375（其余 in-flight/size_class 面归 G44/G50 行）。examples
   `object_pool_multidim.rs`。
8. **性能矩阵**：既有 `pools/object_pool_acquire_drop`、
   `object_pool_shard_skew`、`byte_budget_contention`；#256
   `pool_depth_matrix` 6 臂（梯度 max16_t8 448µs / max1024_t8 482µs——
   **梯度差 INCONCLUSIVE**；burst_acquire_64 7.47µs/64 件 /
   round_trip_near_full 85ns / resize_inflight_16 126ns / prune_idle_64
   2.91µs/64 件）；#248 快路径锚 0.97x 8/8 轮（scorecard G48 行）。
   首轮基线无配对 → Perf 6 维持（终审已给分，本审计不升不降）。

**八维评分**（现分 = 终审后：Corr 8、Conc 8、Res 8、Obs 7、Perf 6、Test 9）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 四路径+双计数分账+钩子两相+unwind 防御全测（51 测）；9 需跨片转移故障注入矩阵（D-248-1 真实成本面的行为钉子） |
| Conc | 8 | 9 | 分片+TLS last-hit+锁外钩子；9 需跨核争用确定性测试面 |
| Perf | 6 | 8 | 梯度/突发/长持有/resize×in-flight/prune 六臂在案（首轮无配对，梯度 INCONCLUSIVE）；8 需 perf.yml 配对判定落地 |
| Res | 8 | 8 | 宇宙硬上界+字节预算+降级轴不计两轴+prune 回收臂；已达现证据上限 |
| API | 7 | 8 | ByteBudget/Tuning/Metrics+Pooled/Owned 双形态；8 需 consumer-sim 反例面（重入/降级语义） |
| Obs | 7 | 8 | shard_quotas 快照+双计数分账；8 需审计饱和消费侧端到端（同 G47 缺口） |
| Test | 9 | 9 | 82 测四面+五钉子引用名实核对一致；升 10 需变异验证全覆盖 |
| Doc | 7 | 9 | 模块 doc 四节全谱（借还/钩子/unwind/重入）极详；9 需四路径状态图化+ShardQuotaSnapshot 语义节 |

---

## G49 池化线程池组合件（skeleton-infra/src/pooled_thread_pool.rs，`[pool]`）

**公开面**（1/1 与 inventory 一致）：`PooledThreadPool`（pooled_thread_pool.rs:78）。

1. **功能边界**：`ObjectPool` × `ThreadPool` 互喂时序封装（:1-2 doc）——
   借还发生在 worker 闭包内（`Pooled` 非 `'static` ⇒ 自引用结构封死，
   :5-12 doc）。
2. **关键不变量**：①panic unwind 同样覆盖归还（句柄=栈上局部量，unwind
   照常 Drop，宇宙记账必回卷；`task_panic_returns_buffer_and_pool_stays_usable`
   tests:121 钉死「panic 后零在借+池可继续用」）；②借空=降级直构，**不存在
   「借不到缓冲丢工作」路径**（:20-27 doc，`acquire(borrow_timeout)` 超时
   丢弃语义已退役）；③提交侧唯一拒绝档：默认 Abort / `with_caller_runs`
   内联（:33-38 doc）；④两计数不得混账：`threads().rejected`（提交侧策略）
   vs `buffer_pool().degraded`（缓冲侧降级）（:39-41 doc）；⑤三轴口径：
   alive 轴=idle+正常借出受 max、字节轴=仅 idle 常驻、降级轴两轴皆不计
   （:29-31 doc）。
3. **调用/状态图**：submit（闭包入队）→ worker 认领 → acquire → f → Drop
   归还；拒绝路径仅提交侧。
4. **缺陷**：无 confirmed-bug、无新线索。scorecard 备注「双池组合的饱和
   交互矩阵薄」复核：`concurrent_submits_all_return_with_zero_overflow`
   （tests:173）+ `borrow_exhaustion_degrades_and_task_runs`（tests:211）
   已覆盖「饱和+降级」主交互面；**深饱和×resize×caller_runs 组合仍无**＝
   validation-gap（低）。
5. **设计取舍**：0.1.0 未发布直迁 MemoryPool→ObjectPool（borrow_timeout
   参数退役、`mem_pool()`→`buffer_pool()`、borrow_rejected 计数退役，
   :43-49 doc 全记录）＝ design-tradeoff（迁移面完整成文）。
6. **建议修改**：无必须项。
7. **测试矩阵**（今日全绿）：`tests/pooled_thread_pool.rs` 8 测（借还往返
   /panic 归还池可用/并发全归还零溢出/借空降级任务照跑 + 门控夹具）；
   examples `pooled_thread_pool_multidim.rs`。
8. **性能矩阵**：无本组专属臂；邻接 #256 `thread_pool_*` 与 `pool_depth_matrix`
   为组件面证据。Perf 维持 4。

**八维评分**（现分 = 基线，无改分记录）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | panic/降级/并发归还三主面有测；9 需饱和×resize×caller_runs 组合注入（缺陷④） |
| Conc | 8 | 9 | 组件面并发由 ObjectPool/ThreadPool 各自保证+组合面并发归还测试；9 需组合层竞争确定性测试 |
| Perf | 4 | 5 | 无专属臂；5 需组合层端到端臂数量级锚（借还+派发） |
| Res | 7 | 8 | 三轴口径成文+零溢出测试；8 需饱和上界量化证据 |
| API | 8 | 8 | 迁移面全记录（:43-49）+ 复用 RejectPolicy 不造第二套；小面已达诚实上限 |
| Obs | 6 | 7 | degraded/rejected 双读数经组件 metrics 可达（:29-41）；7 需组合层读数汇总口 |
| Test | 7 | 8 | 8 测覆盖主交互面；8 需缺陷④组合注入 |
| Doc | 7 | 8 | 模块 doc 五节（时序/降级/拒绝/计数/迁移）完整；8 需三轴口径图示化 |

---

## G50 尺寸分类池（skeleton-infra/src/size_class_pool.rs，`[pool]`）

**公开面**（4/4 与 inventory 一致）：`SizeClassStat`（size_class_pool.rs:60）、
`SizeClassMetrics`（:72）、`SizeClassPool`（:142）、`SizeClassHandle`（:331）。

1. **功能边界**：选档组合层——一张档位表 + 每档一个 `ObjectPool`（:1-8 doc，
   sing-box 十二级 sync.Pool 对标；**不复制第二套池机制**，档内借还全走
   ObjectPool 四路径）。
2. **关键不变量**：①向上取整选档：取第一个 `>= need` 档，反向（少给）结构
   上不可能——档位表严格递增+选档单调（:12-14 doc）；②每档池深相同，
   **聚合宇宙 = 档数 × `per_class_max`**（issue#248 C 命名消歧，:112-115 doc
   ——「全池总数上限」误读封死）；③对象轴逐档独立、字节轴（`with_byte_budget`
   :203）全档共享（:154/:187 doc 双口径成文）；④`byte_budget == 0` 走
   `ByteBudget::new` 纪律（:202 doc）；⑤`class_degraded` 独立计数（:100）+
   handle `is_over_max_degraded`（:361）——降级轴显式。
3. **调用/状态图**：`acquire(need)` → 二分/线性选档 → 档内 ObjectPool.acquire
   → `SizeClassHandle`（origin class 固定，归还回原档 :348-353）。
4. **缺陷**：无 confirmed-bug。D-248-2 confirmed-fixed @ main（defects.md：
   per_class_max 消歧 + with_byte_budget 全局字节轴 + opt-out 零成本臂 +
   五轴表 docs/reference.md）。类间不平衡驱逐策略未定义＝既有设计边界
   （对象轴逐档独立 ⇒ 不平衡天然不跨档挤占，字节轴共享面饱和即
   `Err`——语义显式，非静默）＝ design-tradeoff（文档化，接受）。
5. **设计取舍**：每档池深同参（差异化需求改单池调参面，:115-117 doc）；
   字节轴 opt-in（opt-out 零成本测试钉死 pool_budget_axes.rs:236）。
6. **建议修改**：无必须项。可选：字节轴饱和时的跨档淘汰策略若未来有需求，
   显式开票定义（现为 fail-closed 显式错，无需预防性设计）。
7. **测试矩阵**（今日全绿，8+3=11 测）：`size_class_pool.rs` 8（向上取整
   :60/lent≥request :90/归还回原档 :141/grown 回原档 :159/超 max 档降级不碰
   档位表 :191/每档容量张力可观测 :220/非法档位表 fail-fast :244）+
   `pool_budget_axes.rs` 3（全局字节预算跨档饱和释放 :184、opt-out 零字节轴
   :236、类满他档闲置=对象轴隔离 :251）。
8. **性能矩阵**：既有 `pools/size_class_acquire_drop`（manifest:implemented，
   #245/#248 期）。首轮基线无配对 → Perf 维持 4。口径备注（不改分，同 G44）：
   有臂覆盖按评分口径或应 ≥5，差异如实记录归 PM 评审。

**八维评分**（现分 = 终审后：Res 7、API 8、Obs 7、Test 8、Doc 8）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 7 | 8 | 选档单调+降级不碰档位+非法表 fail-fast 全测；8 需深档表/重复档值边界向量 |
| Conc | 7 | 8 | 组合层无自有锁（档内 ObjectPool 保证）；8 需跨档并发饱和测试面 |
| Perf | 4 | 6 | 一臂在案（无配对）；6 需配对+档数×容量矩阵 |
| Res | 7 | 8 | 聚合宇宙公式成文+字节轴共享饱和显式错；8 需字节轴饱和回收量化证据 |
| API | 8 | 8 | 双构造（对象轴/字节轴）+handle origin 固定+降级显式；已达小面诚实上限 |
| Obs | 7 | 8 | per-class 张力+byte_budget/idle_bytes 快照（:279-300）；8 需与 D-248-2 五轴表交叉引用落 docs/reference.md（已落，本行复核在案） |
| Test | 8 | 9 | 11 测含预算三面；9 需故障注入矩阵（档内 panic 传播已由 ObjectPool 侧覆盖） |
| Doc | 8 | 9 | 语义契约节+消歧 doc 齐全；9 需选档算法复杂度声明 |

---

## G51 静态组合器（skeleton-infra/src/compose.rs，`[compose]`）

**公开面**（10/10 与 inventory 一致）：根 re-export
`skeleton::{EffectNamespace, validate_effect_namespaces}`（compose.rs:15）、
`combine`（:133）、`assert_effect_free`（:176）、宏 `combine!`（:381）、
`Combine`（:494）、`MapSink`（:616）、`CombineInto`（:669）、`combine_into`
（:692）、宏 `combine_into!`（:798）。（第 10 项=根 re-export 两符号按
inventory 口径计一处。）

1. **功能边界**：六参样板收口（:1-3 doc）——父子分片组合器；协作=显式
   结构（字符串路由组合封死形态）；`combine!` 宏在**采用方 crate 展开**，
   命名空间校验函数经 `$crate::compose::` 公开可达（:17-19 doc，issue#163）。
2. **关键不变量**：①`unwrap` 返 None=本层不路由，状态克隆原样返回零效果
   ——miss **不再纯静默**：计入 `Combine::route_misses`（:22 doc、:501/:518
   读侧、:555 留痕点；CombineInto 同款 :684-685/:744）；②子效果 Emit 自动
   上浮，`lift_fx` 只收 Run/Cancel 两形（:24-27 doc，词表上提与 action 上浮
   分工参数零死位）；③零效果子件（Op=Infallible）经 `assert_effect_free`
   编译期钉死（:29-32 doc + :176）——「显式丢弃」必须可见；④编译期命名
   空间断言臂（:17-19）。
3. **调用/状态图**：combine（12 泛型参具名）→ Fragment/FragmentInto 实现 →
   父 reduce 内子 reduce + 镜头闭包；`combine!`/`combine_into!` 从切片表达式
   生成六闭包。
4. **缺陷**：无 confirmed-bug。D-250-1 confirmed-fixed @ main（defects.md：
   修前基线实锤 w=64 峰值 2×；修后 `with_branch_budget` 三态+嵌套+panic
   矩阵 8 测 + 预算收紧态峰值 −97% + opt-out 六格逐字节恒等）。scorecard
   备注「clone 成本随深度/宽度递归放大（memory 实测教训）」为**历史事实
   记录**，其性能面已由 `compose_branch_budget` 臂 + D-250-1 数据收口；
   G52 的原地路径（opt-in）为既定出口＝ design-tradeoff（ADR 0012，文档化）。
5. **设计取舍**：miss 克隆原样返回（旧语义保留）+ route_misses 读侧留痕
   （:22 doc）；宽度内存风险出口=预算轴（D-250-1）+ 原地路径（G52）双轨。
6. **建议修改**：无必须项。
7. **测试矩阵**（今日全绿，28+3+11+13+3+8=66 测）：`compose_matrix_
   equivalence.rs` 28（矩阵等价性）、`compose_into.rs` 3、
   `combine_teststore.rs` 11（完整含效果词表形态，doc :35 引用）、
   `causal_budget.rs` 13（回灌预算）、`bounded_staging_compose.rs` 3、
   `compose_branch_budget.rs` 8（拒绝三态界 :230/嵌套传播 :292/子填充 panic
   释放全额度 :382/父决策 panic fail-visible :419/合并转移 panic 释放 :444/
   BufferedMut 桥接 :479）。
8. **性能矩阵**：既有 `syncstore/effect_compose_forms`、
   `effect_compose_matrix`（#245 面）+ `compose_branch_budget`（#250 面，
   unbounded/budgeted 两臂）；D-250-1 数据（峰值 −97%、opt-out 恒等、稳态
   偏移 ≤3.4%）在案（reports/ 波3回执）。首轮无配对 → Perf 维持 4。

**八维评分**（现分 = 终审后：Corr 8、Res 8、Test 9、Doc 8）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 矩阵等价 28 测+预算 8 测全谱；9 需跨层命名空间冲突向量（compile_fail 面）扩展 |
| Conc | 7 | 8 | 组合器为纯委托+route_misses 原子计数（:501）；8 需多线程组合写入面测试（现状=单写者模型依赖 store 侧） |
| Perf | 4 | 7 | 三组臂在案+D-250-1 数据；7 需配对测量（旧路径 vs 原地路径 A/B 须按 2026-11-30 测量纪律做单变量臂） |
| Res | 8 | 8 | 分支预算轴三态+嵌套传播+panic 释放全测（compose_branch_budget 8 测）；已达现证据上限 |
| API | 8 | 9 | 12 参具名+宏双形态+编译期断言；9 需 consumer-sim 反例面（分片作根 E0277 归 G01 面，本组补组合层反例） |
| Obs | 6 | 7 | route_misses 读侧留痕（:518/:685）；7 需把 miss 留痕接入 embed 事件面的文档化决策（现为纯读侧） |
| Test | 9 | 9 | 66 测六文件含等价矩阵+预算矩阵；升 10 需变异验证全覆盖 |
| Doc | 8 | 9 | 模块 doc 详+doctest 完整可运行；9 需宏展开形态对照表 |

---

## G52 原地组合器（skeleton-infra/src/compose_mut.rs，`[compose]`）

**公开面**（5/5 与 inventory 一致）：`FragmentMut`（compose_mut.rs:32，T24
trait 面 covered 全 8 格——trait-contract-audit.md 引用不重做）、
`transactional_reduce`（:53）、`BufferedMut`（:76）、`CombineMut`（:134）、
`combine_mut`（:157）。

1. **功能边界**：原地 reduce 路径（**opt-in，不动 `combine`/`combine_into`**，
   :1 doc；取舍与实测包络见 ADR 0012）：根边界 clone 一次作事务，向下传工作
   副本——每拍框架层只做一次根快照（旧路径每层 clone，miss 再乘宽度）。
2. **关键不变量**（:8-19 doc 全谱）：①工作副本隔离：`get_mut` 只借本层切片，
   兄弟切片类型级不可达（借用检查器证明）；已提交快照从未被借为 `&mut`；
   ②无部分提交：reduce panic ⇒ 工作副本随栈展开丢弃，已提交状态不动；
   预算溢出 ⇒ 副本不可发布（全有或全无，store 侧既有契约）；③无逐层
   clone：miss=什么都不做；④`FragmentMut::State` 只要求 `Send` 不要求
   `Clone`（只有根快照要 Clone，:44-46 doc）——与旧 `&S -> S` 形状的本质
   差别；⑤纯函数纪律同旧路径（禁 IO/时钟/随机/写共享态，:48 doc，T24
   Blocking 格 covered）。
3. **调用/状态图**：`transactional_reduce`（:53，clone committed →
   reduce_mut → 整体返回=提交点）；`BufferedMut` 桥接旧 `Reducer`（&CS->CS
   构造照旧，:20-21 doc）；`CombineMut` = 组合层同形。
4. **缺陷**：无 confirmed-bug。D-250-1 对本组同形收口
   （`BufferedMut::with_branch_budget`，defects.md confirmed-fixed；测试
   `compose_branch_budget.rs::buffered_adapter_branch_budget_marks_root_overflow`
   :479 钉死桥接面）。scorecard 备注「事务性 rollback 的 panic 矩阵薄」
   复核：`compose_mut.rs::panic_leaves_committed_state_intact_and_store_alive`
   （:246）+ `snapshot_readers_never_see_intermediate_state`（:373）已覆盖
   panic 与快照隔离主面——备注**部分过期**；真正缺的=**嵌套多层 panic 矩阵**
   （单层有测、嵌套链 panic 无）＝ validation-gap（低）。
5. **设计取舍**：opt-in 双轨（旧路径保留）＝ design-tradeoff（ADR 0012，
   文档化+实测包络）；无逐层 clone 的代价=根快照 Clone 必须存在（State
   根层仍需 Clone，:44-46 doc）。
6. **建议修改**：无必须项。可选：嵌套链 panic 矩阵 1-2 测（归后续测试票）。
7. **测试矩阵**（今日全绿，4+28=32 测）：`compose_mut.rs` 4（工作副本隔离
   兄弟/父字段 :121、panic 提交态不动+store 存活 :246、预算溢出整转拒绝
   :308、快照读者不见中间态 :373）；`compose_matrix_mut_equivalence.rs` 28
   （与旧路径矩阵等价性）。
8. **性能矩阵**：无本组专属 criterion 臂。adjacency：D-250-1 修前基线
   实锤（旧缓冲路径 w=64 峰值 201,671B）即本组动机的量化锚；每拍单根快照
   的 clone 计数结构上可推导（S(d,w) 递归式，memory 实测教训在案）。
   Perf 维持 4（评分口径备注同 G44：有动机量化无配对臂）。

**八维评分**（现分 = 终审后：Corr 8、Res 8、Test 8）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 隔离/panic/溢出/快照四主面+28 测等价矩阵；9 需嵌套链 panic 矩阵（缺陷④） |
| Conc | 7 | 8 | T24 Concurrency 格 covered（State: Send+工作副本 Clone，compose_mut.rs:34-38 引用）；8 需跨线程事务边界测试（现状单写者模型） |
| Perf | 4 | 7 | 动机有量化（D-250-1 修前峰值）但无本组配对臂；7 需 ADR 0012 包络的 criterion 化（单变量臂纪律） |
| Res | 8 | 8 | 预算溢出全有或全无+根快照一次（:8-13 doc+测试）；已达现证据上限 |
| API | 8 | 8 | opt-in 零破坏（旧面未动）+BufferedMut 桥接旧 Reducer；小面已达诚实上限 |
| Obs | 6 | 6 | 错误面=typed 拒绝三态（同 G51 预算面）；不适用升分 |
| Test | 8 | 9 | 32 测含等价矩阵；9 需嵌套 panic 矩阵+并发快照读者面 |
| Doc | 7 | 8 | 语义边界三节+A DR 引用（:1-21）；8 需 ADR 0012 实测包络表入 docs/reference.md 交叉引用 |

---

## G53 停机编排（skeleton-infra/src/shutdown.rs，常驻）

**公开面**（5/5 与 inventory 一致）：`RegisterError`（shutdown.rs:72）、
`OutcomeKind`（:92）、`ComponentOutcome`（:103）、`ShutdownReport`（:110）、
`ShutdownCoordinator`（:379）。

1. **功能边界**：跨组件优雅停机编排器（std-only 常驻零 feature，:1 doc）；
   三现状停机面（SyncStore::close / Scheduler::close / FxScope::shutdown）
   按**注册序串行**编排（:4-7 doc）；依赖图不存在 ⇒ **依赖方必须先于被
   依赖方注册**（:10-13 doc，Erlang/OTP 逆启动序口径）——顺序语义为
   已文档化契约（scorecard 备注的 #249-7 enforce/explain 要求复核：本节
   即 explain，enforce=注册面无依赖图故无强制点，口径一致）。
2. **关键不变量**（模块头坑面装甲表 11 行，:37-48 doc，每坑→堵法→测试）：
   ①组件闭包 panic → catch_unwind 双路（内联/线程）→ Failed 载荷消息，
   后续组件照跑；②单组件挂死 → 可配超时 watchdog（超时=放弃等待**非中断**
   ，线程照跑 detach，TimedOut 显式变体 :23-26 doc）；③停机中/后注册 →
   `Err(RegisterError::Closed)` fail-visible（:29-30）；④重名 → Duplicate；
   ⑤零组件空报告合法 is_clean()=true（:33-34）；⑥重入 shutdown 双锚
   ThreadId 检查（驱动线程+役中 watchdog 集，:35-36 doc，重入就地 panic →
   被编排面捕获记 Failed；无关线程并发叫=阻塞等首叫同报告——**确定性测试
   在案** `concurrent_shutdown_waits_for_first_and_shares_report`
   tests:223-239）；⑦watchdog 线程创建失败/通道断连 → 显式 Failed；⑧
   watchdog 容量闸 `with_max_watchdogs`（:27-32 doc）：许可 spawn 前占用、
   线程退出归还，**超时后仍在跑的仍占许可**，耗尽 → 组件未启动显式 Failed
   + live/peak 读数；⑨埋点纪律两条（#121 持锁发埋点自锁、#193 报告埋点
   先于终态——先提交终态再发埋点，:44-47 doc）。
3. **调用/状态图**：register（phase 闸）→ shutdown → 逐组件（内联或
   watchdog 线程+recv_timeout）→ OutcomeKind 三态（Stopped/TimedOut/Failed）
   → ShutdownReport（提交+Done+唤醒 → 再发埋点，#193 序）。
4. **缺陷**：无 confirmed-bug、无新线索。scorecard 备注「并发 shutdown
   共享终态报告的确定性测试待补」复核后**已过期**：
   `concurrent_shutdown_waits_for_first_and_shares_report`（tests:223）+
   `watchdog_cap_keeps_reentrancy_armor`（shutdown_watchdog_bound.rs:300）
   在案，本轮绿——该备注可翻正（scorecard 归 PM）。D-249-1 关联面
   （watchdog 超时 panic 无残留/许可至真退役归还）confirmed-fixed
   （defects.md G53 行：shutdown_watchdog_bound 6 测本轮绿）。
5. **设计取舍**：超时=放弃等待非中断（sync 局限如实声明，组件自组
   FxScope::shutdown_timeout，:20-24 doc）＝ design-tradeoff（文档化）；
   注册序=停机序（无依赖图）＝ design-tradeoff（文档化）。
6. **建议修改**：无必须项。
7. **测试矩阵**（今日全绿，15+6=21 测）：`shutdown.rs` 15（注册序 :38/
   零组件 :64/panic 隔离 :78/超时不阻塞 :109/宽超时 Stopped :133/默认超时
   :146/逐组件覆盖 :155/停机中注册拒绝 :170/停机后注册拒绝 :191/重名拒绝
   :199/二次 shutdown 返回首报告 :212/并发共享报告 :223/组件内重入=Failed
   非死锁 :252/watchdog 线程重入=Failed 非死锁 :283/is_shutdown 起点即真
   :327）；`shutdown_watchdog_bound.rs` 6 测（容量拒绝 :84/阻塞闭包归还许可
   :162/正常+panic 双路释放 :228/被拒捕获不持锁释放 :254/重入装甲保留
   :300/超时后 panic 无残留 :333）——装甲表 11 行的主要行有显式测试锚
   （上列）；#121/#193 埋点序两行的专项锚本审计未逐行核对（浅审覆盖声明，
   不作达标证据）。examples `shutdown_multidim.rs`。
8. **性能矩阵**：无 criterion 臂（停机路径非热路径，manifest 无 shutdown
   域＝符合 #245 九域口径）。Perf 维持 4。

**八维评分**（现分 = 终审后：Conc 8、Test 9）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 11 行装甲表逐条对测+三态报告全谱；9 需注册序错误（依赖序反置）的显式诊断读数（现为纯文档纪律） |
| Conc | 8 | 9 | 并发共享报告+重入双锚+容量闸全测；9 需多组件同时超时的确定性交错测试 |
| Perf | 4 | 4 | 停机路径无基准需求（#245 九域口径外）；不适用升分 |
| Res | 7 | 8 | watchdog 容量闸+许可归还+超时仍占如实声明；8 需许可泄漏压力测试（长 detached 存活矩阵） |
| API | 8 | 9 | RegisterError typed+report 值面+闭包装配形状；9 需 consumer-sim 反例面 |
| Obs | 7 | 8 | log-embed 三段埋点+级别规范+live/peak 读数；8 需埋点与 #121/#193 序的专项断言测试 |
| Test | 9 | 9 | 21 测两文件覆盖装甲表主行（埋点序两行未逐行核锚，见缺陷声明）；升 10 需变异验证全覆盖 |
| Doc | 8 | 9 | 模块 doc 装甲表+埋点规范+sync 局限全谱（:37-55）；9 需停机序依赖纪律独立成节引用 #249-7 |

---

## G54 配置文件读写（skeleton-infra/src/config.rs，模块常驻 + `[config-json]`/`[config-toml]`）

**公开面**（5/5 与 inventory 一致）：`DEFAULT_MAX_FILE_BYTES`（config.rs:51，
`[config-json]`）、`ConfigFileTooLarge`（:70，`[config-json]`）、`ConfigFile`
（:226）、`DEFAULT_MAX_LAYER_DEPTH`（:61）、`load_toml`（:409）/`save_toml`
（:422，`[config-toml]` ⇒ config-json）。ConfigFile 方法面：new/max_layer_
depth（:251）/max_file_bytes（:259）/layer（:265）/load（:274）/default_layer
（:329）/file_layer（:342）/save（:360）/file_layer_toml（:389，toml 门控）。
契约面（ConfigPort/ConfigError/EnvSource）在 G09（skeleton 层），本组只审
行为件。

1. **功能边界**：分层装配（default→file→层叠合并→load）+ 原子保存 + TOML
   翻译捷径（:1-3 doc）；契约已下沉 skeleton 层（ADR 0001，:5-8 doc）；
   env 层不进本面（类型化职责分离，:53-58 doc）。
2. **关键不变量**：①读入上限**由读入强制**：metadata 只作提前拒绝优化，
   `read_bounded` 读满 limit+1 即停、绝不截断成功绝不部分接受（:99-124 doc
   + 实现）；②深度闸两面统一：**所有层**（程序化 `.layer()`、文件层、
   default_layer 产物）折叠前过同一道 `max_layer_depth`（默认 128，
   :135-144 doc）——校验**迭代式**显式工作栈零递归（#252 实弹复现 50k 层
   STATUS_STACK_OVERFLOW 进程 abort），超限=可恢复 `ConfigError::Invalid`，
   `.layer()` 签名不变零 API 破坏（D-252-1 confirmed-fixed @ main，
   defects.md：12 测含**闸前判别力守卫**）；③save=serde_json pretty +
   `fsx::atomic_write_with(AtomicWritePolicy::Private)`（:360-375——复用
   G21 fsx 原子原语，威胁模型/临时文件清理由 fsx 侧 D-252-2 承接）；④TOML
   Datetime 在统一值面无表示 → 显式 `ConfigError::Parse` 禁静默降级；全
   保真走 `load_toml` 类型化直读（:378-381 doc）；⑤单文件面无实例承载上限
   覆盖（load_toml 用 DEFAULT_MAX_FILE_BYTES，:395-400 doc——口径显式）。
3. **调用/状态图**：ConfigFile builder（层序=覆盖序，同层后键赢 :119-126
   doc）→ load 折叠（深度闸先行）→ 一次性反序列化；save 独立静态方法。
4. **缺陷**：无 confirmed-bug。D-252-1 confirmed-fixed。scorecard 备注
   「save 失败/临时文件清理矩阵薄」复核**部分过期**：`assert_no_atomic_
   residue` 守卫在 config.rs:44 与 config_permissions.rs:36 逐测执行（原子
   残留面有守卫）；真正缺的=**save 写入中途失败注入**（磁盘满/权限拒绝
   中途态）＝ validation-gap（低，主兜底在 fsx 侧 atomic_write 回滚语义）。
5. **设计取舍**：env 层类型化职责分离（:53-58）；load_toml 上限不可实例
   覆盖（:395-400）＝ design-tradeoff（文档化）；config 并发读写臂显式
   skip（ConfigFile 一次性 builder 契约无共享句柄——manifest + bench256
   回执双记录，非静默缺）。
6. **建议修改**：无必须项。口径备注（不改分）：#256 `config_merge_load_save`
   8 臂中 **5 臂为 G54 面**（load_json_512 ≈290µs / load_json_2048 ≈967µs /
   save_json_atomic_2048 ≈2.72ms / load_toml_512 ≈357µs / save_toml_512
   ≈2.34ms，三轮 config-r1/r2/r3 跨轮中位差 0.9%~8.6%）。scorecard Perf
   补录节将该臂记于「G09 配置域」且标「**基线新鲜度：单轮**」——**数据
   事实为三轮**（`verify/2026-12-13-wave2/parsed-medians.json` config-r1/r2/r3
   + `infra-config-round{1..3}.log`），「单轮」标签与数据不符（文档差异，
   非测量缺陷；实质口径「首轮基线无配对不升分」不受影响）＝ validation-gap
   （低，scorecard 归 PM 禁碰）。
7. **测试矩阵**（今日全绿，7+7+12+0=26 测）：`config.rs` 7（save→file_layer
   往返 :60/原子覆盖 :76/全链覆盖 :110/坏 JSON→Parse 带路径键 :141+残留
   守卫）；`config_limit.rs` 7（读入上限面）；`config_depth.rs` 12（深度闸
   +判别力守卫，D-252-1）；`config_permissions.rs` unix-gated（Windows 本地
   0 收集——私有权限/umask 两测归 CI unix 臂，ci.yml 三平台矩阵为权威闸）；
   examples `config_atomic_multidim.rs`。
8. **性能矩阵**：#256 `config_merge_load_save` 8 臂（上列 5 臂为 G54 面；
   merge 3 臂为 G09 联合面；并发读写显式 skip）；首轮基线**无配对** →
   Perf 维持 3 纪律不变（现分口径不变）。

**八维评分**（现分 = 终审后：Corr 9、Res 7、Test 9）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 9 | 9 | 读入强制+深度闸两面统一+判别力守卫（12 测）+TOML 显式错；已达现证据上限（升 10 需故障注入全覆盖） |
| Conc | 7 | 7 | 一次性 builder 契约无共享句柄（并发臂显式 skip 有记录）；小面已达诚实上限 |
| Perf | 3 | 5 | 5 臂三轮在案（无配对）；5 需按评分口径升 5 + 后续配对；改分归 PM（本审计记 G09/G54 面归属差异） |
| Res | 7 | 8 | 读入上限+深度上限双闸；8 需 save 失败注入矩阵（缺陷④） |
| API | 7 | 8 | builder 四层+typed 错误族+TOML 捷径；8 需 consumer-sim 反例面（env 层分离语义） |
| Obs | 6 | 6 | 错误面自带路径/limit/observed 现场（:73-97）；纯值面无事件需求；不适用升分 |
| Test | 9 | 9 | 26 测四文件含判别力守卫+残留守卫；unix 臂归 CI（本地 0 收集如实记录）；升 10 需 save 失败注入+变异 |
| Doc | 7 | 9 | 覆盖链三层/分层链四层/合并语义节全谱（:14-58/:119-144）；9 需 TOML 翻译映射表（Datetime/toml_value_to_json 边界） |

---

## 切片级结论与缺口总表

### 缺陷/缺口逐条分类（本切片全量，无 confirmed-bug）

| # | 组 | 条目 | 分类 | 证据锚 |
|---|---|---|---|---|
| 1 | G43 | Weak 存活形态泄漏断言边界无专项测试（scorecard 既有） | validation-gap（低，在案） | tests/memgov.rs 16 测无 Weak 面 |
| 2 | G44 | 快照指标非原子（已文档化语义，#248 不得误改） | design-tradeoff | memgov.rs:455-459 doc |
| 3 | G45 | 无独立证据文件（scorecard 既有） | validation-gap（低，在案） | 消费面 tests/memory_pool.rs:544+ |
| 4 | G47 | resize×拒绝策略交互故障矩阵薄（scorecard 既有，仍成立） | validation-gap（低） | resize/reject 各自有测、无组合注入 |
| 5 | G47 | scorecard「shard/配额语义同 D-248 族风险面」备注部分过期 | （scorecard 行未随翻，归 PM） | D-248-1 已证伪+addressed；threadpool_resize_reservation 4 测 |
| 6 | G48 | 池宇宙梯度差（7%）在跨轮 spread（17.6%）内 | needs-verification（**INCONCLUSIVE，禁当达标证据**） | bench256-receipt §二；criterion/pool_depth_matrix |
| 7 | G48 | 偏斜改进判定悬置 | needs-verification（按既有口径归 perf.yml） | D-248-1：臂已入库 |
| 8 | G49 | 饱和×resize×caller_runs 组合注入缺 | validation-gap（低） | tests/pooled_thread_pool.rs:173/:211 覆盖主面 |
| 9 | G51 | 多线程组合写入面测试缺（单写者模型现状） | validation-gap（低） | route_misses 原子读侧 :501 |
| 10 | G52 | 嵌套链 panic 矩阵缺（单层有测） | validation-gap（低） | compose_mut.rs:246/:373 |
| 11 | G53 | scorecard「并发 shutdown 共享终态报告测试待补」**已过期** | （可翻正，归 PM） | tests/shutdown.rs:223 + watchdog_bound:300 本轮绿 |
| 12 | G54 | save 写入中途失败注入缺（残留守卫已有） | validation-gap（低） | config.rs:44 / config_permissions.rs:36 守卫在案 |
| 13 | G54 | scorecard #256 补录「config 域单轮」与三轮数据不符 | validation-gap（低，文档差异） | parsed-medians.json config-r1/r2/r3 |
| 14 | G44/G50 | 「有 bench 臂覆盖的组 Perf 记 5」口径下现分 4 与在案臂的口径差异 | （记差异不改分，改分归 PM） | manifest pools 域 4 条 implemented |
| 15 | G44/G45/G46/G49/G51/G52/G53 | 无本组 criterion 臂 | evidence-missing(perf)（口径维持） | manifest 域表无对应组 |

**跨切片已知 evidence-missing（本切片外，引用不展开）**：G35/G36 替身
专项面、G22/G19 边界向量（scorecard 终审节「遗留 evidence-missing」原文），
归对应切片/后续票。

### inventory 行漂移登记（非缺陷）

- G45「L1003 re-export」→ 实际 :1020-1021（漂移 −17 行）。
- G44「memory_pool L410 起」→ 实际 :410（一致）。
- 其余组公开面锚全部与 inventory 一致（逐一核对记录于各组「公开面」行）。

### 测试矩阵证据（验收命令）

```
cargo +1.96.0 test -p udf-skeleton-infra --all-features
→ exit 0；107 targets；1040 passed；0 failed；1 ignored（doctest）
日志：verify/2026-12-13-wave2/phase2d-test.log
```

附注：C 切片记录的 `fx_telemetry_isolation` AV 拦截例外本轮未复现（exe
正常执行、1 passed）——「时序竞争，非代码缺陷」判定进一步佐证；本切片
测试面不受该例外影响。
