# Design Adequacy Reviews (DAR)

本目录记录 G01–G54 每组的独立设计充分性审计。总控规则见 [Issue #277](https://github.com/Be90nia/udf-frame/issues/277)。

## 状态

| 组 | DAR | 裁决 | 说明 |
|---|---|---|---|
| G01 | [G01.md](G01.md) | REFINE | Reducer 事务提交契约、State Clone bound、initial 语义与性能归属；专项票 [#278](https://github.com/Be90nia/udf-frame/issues/278) |
| G02 | [G02.md](G02.md) | REDESIGN | reducer 写权限与预算 authority 混合、EffectId namespace 默认可缺省；专项票 [#279](https://github.com/Be90nia/udf-frame/issues/279) |
| G03 | [G03.md](G03.md) | REFINE | EffectRuntime 窄类型与异步 handoff 接管语义；专项票 [#280](https://github.com/Be90nia/udf-frame/issues/280) |
| G04 | [G04.md](G04.md) | KEEP | ActionSender admission 与 Subscription teardown/in-flight 设计充分；不做无意义重构 |
| G05 | [G05.md](G05.md) | REFINE | Store dispatch 的 typed commit/reject/Deferred 结果面；专项票 [#281](https://github.com/Be90nia/udf-frame/issues/281) |
| G06 | [G06.md](G06.md) | REFINE | 全量 Vec 恢复、durability capability、snapshot watermark 与 append/flush/apply 事务协议；专项票 [#282](https://github.com/Be90nia/udf-frame/issues/282) |
| G07 | [G07.md](G07.md) | REFINE | 保留静态 sink / RAII lease / Buffered 兼容桥 / fused FragmentInto；修正 release_one 零额度重复返还；专项票 [#283](https://github.com/Be90nia/udf-frame/issues/283) |
| G08 | [G08.md](G08.md) | REFINE | 保留 Clock 双时间面与 Arc<dyn Clock>；补第三方实现者单调性契约及测试模板；专项票 [#284](https://github.com/Be90nia/udf-frame/issues/284) |
| G09 | [G09.md](G09.md) | REFINE | 配置契约保留 EnvSource/ConfigPort；补非 Unicode 敏感值 Debug 脱敏与逐键读取一致性；专项票 [#285](https://github.com/Be90nia/udf-frame/issues/285) |
| G10 | [G10.md](G10.md) | REFINE | 保留 Arc<Vec> COW 字段袋；补敏感字符串值语义、COW payload 字节成本、Float exporter 规则与资源边界；专项票 [#286](https://github.com/Be90nia/udf-frame/issues/286) |
| G11 | [G11.md](G11.md) | REFINE | 保留 TypeId 分槽、RwLock 快照与锁外执行；补跨类型递归预算、事务化后处理和错误 ordinal；专项票 [#287](https://github.com/Be90nia/udf-frame/issues/287) |
| G12 | [G12.md](G12.md) | REFINE | 保留单方法对象安全 LogPathResolver 与 PathBuf 原生透传；补同实例稳定性/无副作用契约，明确 G12 与 G40/G41 的安全验证边界；专项票 [#288](https://github.com/Be90nia/udf-frame/issues/288) |
| G13 | [G13.md](G13.md) | REFINE | 保留版本水位/RAII 票据/锁外投递/panic fail-closed；补 in-flight 退订、析构与峰值缓冲资源边界、真实实现交错及 N 梯度基准；专项票 [#289](https://github.com/Be90nia/udf-frame/issues/289) |
| G14 | [G14.md](G14.md) | REFINE | 保留零依赖 JSON/SQL/Markdown 三端口与 dyn-safe 形状；补 JSON/SQL/Markdown 实现 profile、SQL 参数绑定边界、资源预算披露及 G14/G36 评分归属；专项票 [#290](https://github.com/Be90nia/udf-frame/issues/290) |
| G15 | [G15.md](G15.md) | REFINE | 保留 PoolManaged 管理面、关联 Tuning/Metrics、Copy 指标和 RAII 票据；补审计回调跨实现语义、部分生效错误分类、指标快照及 seq/generation 耗尽策略；专项票 [#291](https://github.com/Be90nia/udf-frame/issues/291) |
| G16 | [G16.md](G16.md) | REFINE | 保留语言无关 View/Intent 契约、冻结方法集与跨语言协议；补 PayloadTag 命名空间装配校验、input_changed 性质测试、双 tag 空间 golden 和序列耗尽策略；专项票 [#292](https://github.com/Be90nia/udf-frame/issues/292) |
| G17 | [G17.md](G17.md) | PASS WITH EVIDENCE GAP | 保留线性 `saturating_mul + min` 纯算术；补 Duration 端点/性质矩阵、默认依赖隔离和可对账 benchmark，不把 G28 retry/jitter 混入；专项票 [#293](https://github.com/Be90nia/udf-frame/issues/293) |
| G18 | [G18.md](G18.md) | REFINE | 保留 #251 预哈希/arena/退休批与 #271 已裁决的 Eq/V::clone 锁内取舍；补 Debug 锁边界、FNV HashDoS 威胁模型、主动碰撞及容量竞争证据；专项票 [#294](https://github.com/Be90nia/udf-frame/issues/294) |
| G19 | [G19.md](G19.md) | REFINE | 保留纯整数时长格式化与 strict/weak RFC3339；修正 format_duration 分配声明，明确 SystemTime 平台表示域、-00:00 信息损失和 precision 边界，补吞吐基准；专项票 [#295](https://github.com/Be90nia/udf-frame/issues/295) |
| G20 | [G20.md](G20.md) | REFINE | 保留严格 Hex/Base64 与显式 UTF-16 endian；修正 UTF-32LE BOM 误判、UTF-16 错误 offset 和 decode 预分配问题，补 Unicode property/病态矩阵与吞吐基准；专项票 [#296](https://github.com/Be90nia/udf-frame/issues/296) |
| G21 | [G21.md](G21.md) | REFINE | 保留 walk/copy/rm/TempDir/atomic_write 现有硬化边界；补 Preserve 相对 symlink 语义、TempDir close 失败恢复、prefix 跨平台一致性、atomic 持久性分层和平台/规模基准；同步 D-252-2 已修复证据；专项票 [#297](https://github.com/Be90nia/udf-frame/issues/297) |
| G22 | [G22.md](G22.md) | REFINE | 保留 HASH_VERSION=1 FNV-1a/XXH64 冻结输出、流式 FNV 和零分配；同步已新增 property/alloc 证据，补跨 release golden、Big-endian 执行、算法 ID 责任与吞吐基准；专项票 [#298](https://github.com/Be90nia/udf-frame/issues/298) |
| G23 | [G23.md](G23.md) | REFINE | 保留 v7 确定性单权威与 v4 OS-CSPRNG 分工；修复低62位 namespace alias、RandomId.fill raw bytes/UUIDv4 语义不符，明确跨 registry/重启范围和 per-fingerprint quota；同步 RandomId 已有测试证据；专项票 [#299](https://github.com/Be90nia/udf-frame/issues/299) |
| G24 | [G24.md](G24.md) | REFINE | 保留五件窄迭代器适配器和 itertools 语义子集；补 ProcessResults Err 终态 size_hint 精确归零、修正 MinMax 比较数文档、增加 size_hint property/alloc 和防折叠 benchmark；登记并发/观测 N/A；专项票 [#300](https://github.com/Be90nia/udf-frame/issues/300) |
| G25 | [G25.md](G25.md) | REFINE | 保留 serde_json Strict/Tolerant 双模、JSONC 词法剥离与 64MiB cap；修正 decode_slice 超限检查顺序，补 Reader+Tolerant 峰值内存、Value duplicate/order/number feature 语义、位置列单位和 CR 行尾矩阵；专项票 [#301](https://github.com/Be90nia/udf-frame/issues/301) |
| G26 | [G26.md](G26.md) | REFINE | 保留 lexical/canonicalize 分层、F21 保守归一和 Windows VerbatimDisk 四闸；收敛 HOME strict XDG 策略、UNC verbatim 保留、case-sensitive directory containment 假设、XDG 权限责任与路径规模基准；专项票 [#302](https://github.com/Be90nia/udf-frame/issues/302) |
| G27 | [G27.md](G27.md) | REFINE | 保留 TokenBucket 锁内结算/锁外睡眠与 try/block 双面；补 f64 refill 跨步误差、收紧并发守恒容差、有限 waiter 调度证明、waiter 资源责任和正式 benchmark；同步 D-251-5 已修复证据；专项票 [#303](https://github.com/Be90nia/udf-frame/issues/303) |
| G28 | [G28.md](G28.md) | REFINE | 保留 attempts/predicate/budget 裁决序、full jitter 和 async drop-cancel；修复 oversleep 后缺 deadline gate，明确 sync/async 时钟来源、Sleeper same-clock 语义、jitter 零值/上界与 Exhausted 原因；专项票 [#304](https://github.com/Be90nia/udf-frame/issues/304) |
| G29 | [G29.md](G29.md) | REFINE | 保留 BinaryHeap 单权威、CAS 退役、取消纪元清扫和锁外回调；澄清多 worker FIFO、cancel check-execute race、close/join/drop barrier、no-driver 墓碑回收、worker panic 覆盖和 O(n) compaction 尾延迟；同步 D-251-2/3 已修复；专项票 [#305](https://github.com/Be90nia/udf-frame/issues/305) |
| G30 | [G30.md](G30.md) | REFINE | 保留零依赖 ASCII case subset、UTF-8 strict/lossy、scalar truncate 和 byte-Levenshtein；补 Unicode word-char/grapheme 边界、bounded distance、UTF-8 range property 与正式 Criterion；同步既有 allocator anchors；专项票 [#306](https://github.com/Be90nia/udf-frame/issues/306) |
| G31 | [G31.md](G31.md) | REFINE | 保留 feature-off 消除、tracing typed fields、catch_unwind 与饱和计数；移除 fsx raw path/error Display，明确 per-crate counter、双 feature gate、worker subscriber context，增加宏镜像 parity 和 enabled-path 成本证据；专项票 [#307](https://github.com/Be90nia/udf-frame/issues/307) |
| G32 | [G32.md](G32.md) | REFINE | 保留单排空租约、UnsafeCell 锁消融、因果账本与 close/report；补 DeferredResume panic-safe waiter RAII、close_wait timeout 边界、Duration::MAX deadline 精度、count/byte 预算语义、panic payload 脱敏及性能证据对账；专项票 [#308](https://github.com/Be90nia/udf-frame/issues/308) |
| G33 | [G33.md](G33.md) | REFINE | 保留 ring/实时双通道、无订阅零分配与代次隔离；澄清 live seq gap 的 reentrant ring-only 来源、单槽换代 callback 可重叠、ticket Drop 销毁历史 ring；已有四臂 Criterion，补竞争/溢出/分配/尾延迟；专项票 [#309](https://github.com/Be90nia/udf-frame/issues/309) |
| G34 | [G34.md](G34.md) | REFINE | 保留 JoinSet 托管生命周期、三资源轴、cancel→abort→drain 与 tracked/detached 分层；补资源状态表、abort requested/observed 区分、detached 报告边界和全轴基准；专项票 [#310](https://github.com/Be90nia/udf-frame/issues/310) |
| G35 | [G35.md](G35.md) | REFINE | 保留 ScriptedRuntime/TestStore 双替身分工；补 strict script exhaustion、外部任务终局可观测、receive mismatch 诊断和顺序 oracle 边界；专项票 [#311](https://github.com/Be90nia/udf-frame/issues/311) |
| G36 | [G36.md](G36.md) | REFINE | 保留三端口 FIFO mock、输入先记录与耗尽 fail-fast；补调用记录资源治理、Mutex 并发顺序、poison 语义和过时 scorecard 测试索引修订；专项票 [#312](https://github.com/Be90nia/udf-frame/issues/312) |
| G37 | [G37.md](G37.md) | REFINE | 保留 append/flush 持久点、恢复截断事务与原子发布（#246 已修复）；补在线读写生命周期、平台耐久矩阵、宿主事务模板、schema/压实和整账本资源模型，并同步过时 scorecard；专项票 [#313](https://github.com/Be90nia/udf-frame/issues/313) |
| G38 | [G38.md](G38.md) | REFINE | 保留 JSON/region 双通道、odd/even 发布、两阶段通知与 last-known-good；补第三方 backing conformance、双通道失败/coverage 矩阵、cell generation 不回绕与 region rollover 规则；专项票 [#314](https://github.com/Be90nia/udf-frame/issues/314) |
| G39 | [G39.md](G39.md) | REFINE | 保留 Rust/TS 双入口、odd/even seqlock、unknown→resync 与 RawValue 旁路；优先封堵 TS snapshot 接受 SAB view 的撕裂风险，并补 backing conformance、错误映射、资源预算和 reader benchmark；专项票 [#315](https://github.com/Be90nia/udf-frame/issues/315) |
| G40 | [G40.md](G40.md) | REFINE | **G40 日志落盘面裁决：REFINE。** 保留 FileSink 主/恢复/停止三级故障状态、事件上限、软失败与 opt-in retention；诊断日志只 flush 到 OS，不承诺 sync_all。；专项票 [#316](https://github.com/Be90nia/udf-frame/issues/316) |
| G41 | [G41.md](G41.md) | REFINE | **G41 日志门面绑定裁决：REFINE。** 保留三槽通道注册、原子级别过滤、sink 回调锁外执行、Arc 脱敏快照与静默路径零分配。；专项票 [#317](https://github.com/Be90nia/udf-frame/issues/317) |
| G42 | [G42.md](G42.md) | REFINE | **G42 Tracing 桥裁决：REFINE。** 保留核心零 tracing 依赖、infra feature gate、九种事件映射、稳定 target/kind/seq 与 AuditTicket 生命周期。；专项票 [#318](https://github.com/Be90nia/udf-frame/issues/318) |
| G43 | [G43.md](G43.md) | REFINE | **G43 内存治理裁决：REFINE。** 保留全局 CountingAllocator、LeakGuard 显式 enabled 降级标记、Weak 控制块按真实分配计活、Drop 仅 best-effort 报告。；专项票 [#319](https://github.com/Be90nia/udf-frame/issues/319) |
| G44 | [G44.md](G44.md) | REFINE | **G44 MemoryPool 裁决：REFINE。** #248 五轴预算模型与 resize×in-flight 状态已落地；保留 core→inner 锁序、创建前预留、factory panic 回滚、Drop/callback 锁外执行及 metrics 非原子快照语义。；专项票 [#320](https://github.com/Be90nia/udf-frame/issues/320) |
| G45 | [G45.md](G45.md) | REFINE | **G45 ReturnGate 裁决：N/A（测试专用机制）。** 它只在 `memgov+pool+testing` 同时启用时编译，用来确定性暂停 MemoryPool 归还线程；生产构建没有类型、分支或热路径成本。不得为 G45 伪造生产评分或 benchmark。；专项票 [#321](https://github.com/Be90nia/udf-frame/issues/321) |
| G46 | [G46.md](G46.md) | REFINE | **G46 AllocSite 裁决：REFINE。** 保留 const 静态注册、每站点原子计数、两级 Relaxed 开关、禁用零写入、声明序目录和零分配 find。；专项票 [#322](https://github.com/Be90nia/udf-frame/issues/322) |
| G47 | [G47.md](G47.md) | REFINE | **G47 ThreadPool 裁决：REFINE。** 保留 PoolBase 管理面、单权威 FIFO 调度、worker reservation/startup handoff、resize epoch 与四种拒绝策略；收敛 resize×shutdown、join 等待层级、任务计数口径和规模性能证据。；专项票 [#323](https://github.com/Be90nia/udf-frame/issues/323) |
| G48 | [G48.md](G48.md) | REFINE | **G48 ObjectPool 裁决：REFINE。** 保留三资源轴、分片 share/claim/migrate、home 与 last-hit 双扫描起点、ByteBudget CAS 单账本及 stored weight；补 weight/factory 回调递归护栏、insert typed outcome、resize 确定性交错和对象大小/权重性能证据。；专项票 [#324](https://github.com/Be90nia/udf-frame/issues/324) |
| G49 | [G49.md](G49.md) | REFINE | **G49 PooledThreadPool 裁决：REFINE。** 保留 worker-side acquire、Pooled RAII 归还与 ObjectPool/ThreadPool 双账本；明确 RejectPolicy 透传及 shutdown 交叉合同、CallerRuns degraded 总资源边界、双池 resize/metrics 非原子、wrapper Drop 的 Arc 生命周期，并补组合态 Criterion。；专项票 [#325](https://github.com/Be90nia/udf-frame/issues/325) |
| G50 | [G50.md](G50.md) | REFINE | **G50 SizeClassPool 裁决：REFINE。** 保留严格递增档表、向上选档、origin class 归还、每档独立对象宇宙与 opt-in 全局 idle-byte 预算；澄清等重/reset 限制、共享 idle_bytes 重复镜像、档外 factory panic 计数及跨档并发/性能证据。D-248-2 不重开。；专项票 [#326](https://github.com/Be90nia/udf-frame/issues/326) |
| G51 | [G51.md](G51.md) | REFINE | **G51 静态组合器裁决：REFINE。** 保留 Combine 缓冲兼容路线、CombineInto/MapSink 融合路线、Infallible lift 闸、#163 手动 ID 范围校验和 #250 RAII staging lease；补齐 `combine_into!` namespace 编译期校验，修正 route_misses “bug 数”误读，并完善嵌套/fanout 性能证据。；专项票 [#327](https://github.com/Be90nia/udf-frame/issues/327) |
| G52 | [G52.md](G52.md) | REFINE | **G52 原地组合器裁决：REFINE。** 保留根快照一次、嵌套 `get_mut` 切片隔离、`BufferedMut` 兼容桥与 direct MapSink；明确 helper 只回滚工作状态而不保证任意 EffectSink 回滚，补 CountingFx 的 panic/overflow 零执行证明、namespace validator 使用说明及 Mut 性能包络/原始证据追踪。；专项票 [#328](https://github.com/Be90nia/udf-frame/issues/328) |
| G53 | [G53.md](G53.md) | REFINE | **G53 ShutdownCoordinator 裁决：REFINE（无 confirmed production bug）。** 保留注册序串行、三态报告、watchdog permit 至真实线程退出、每协调器容量闸、双锚重入与 Done 先提交；补依赖方先注册/先停的独立文档、长寿命 detached watchdog 资源矩阵和同步 report subscriber 阻塞证明。；专项票 [#329](https://github.com/Be90nia/udf-frame/issues/329) |
| G54 | [G54.md](G54.md) | REFINE | **G54 ConfigFile 与原子持久化裁决：REFINE。** 保留 ConfigPort/feature 分层、8MiB bounded read、128 层 iterative depth gate、低到高对象递归 merge、JSON/TOML 类型边界及 std-ext 同目录 temp/sync/rename writer；将 durability/权限/ACL/symlink/last-writer-wins 的平台边界说准确。#272 的 test-only 三阶段故障注入已完成，不重开。；专项票 [#330](https://github.com/Be90nia/udf-frame/issues/330) |

## 评审纪律

- DAR 以具体源码 SHA 为基线；源码变化后，受影响结论必须复核。
- 每组分别写责任边界、真实保证、设计缺口、候选方案、决策、八维 design ceiling、测试/性能/资源验收条件。
- KEEP / REFINE / REDESIGN / N/A 是设计裁决，不是实现完成状态。
- 不运行代码的审计不得声称测试通过；不具备有效配对证据不得宣称性能提升。
- 设计缺口由设计方先解决；实现方不得通过局部补丁替设计缺口兜底。


### Wave 0 / 第九个 DAR：G09
- 已完成 [G09 配置契约设计审计](G09.md)，裁决 **REFINE**；保留 std-only EnvSource/ConfigPort 与 G54 文件实现分层。
- 发现非 Unicode 环境值可能经 Debug 泄露，以及多键 load 不提供原子环境快照；创建 [#285](https://github.com/Be90nia/udf-frame/issues/285)。
- 未修改产品代码、未运行测试/benchmark，未调整 scorecard。

### Wave 0 / 第十个 DAR：G10
- 已完成 [G10 可观测字段设计审计](G10.md)，裁决 **REFINE**；保留静态字段名、Vec 插入序、last-wins 和 Arc COW，不引入 HashMap/Mutex/exporter。
- 发现 Debug 字符串敏感值泄露风险、COW/merge 成本需按 payload 字节而非仅字段数建模、Float 非有限值 exporter 规则缺失，以及值 payload 无硬预算边界；创建 [#286](https://github.com/Be90nia/udf-frame/issues/286)。
- 当前 scorecard G10 仍为 Corr 8 / Conc 8 / Perf 5 / Res 8 / API 8 / Obs 8 / Test 8 / Doc 8；本 DAR 不改 achieved score。Performance ledger 仍缺字段数×payload 梯度吞吐臂。
- 未修改产品代码、未运行测试/benchmark/mutation/CI，未调整 scorecard。


### Wave 0 / 第十一个 DAR：G11
- 已完成 [G11 配置 lint 阶段表设计审计](G11.md)，裁决 **REFINE**；保留 TypeId 分槽、RwLock + Arc 快照、锁外回调、两步式 clear。
- 发现跨类型递归环无上限、Err 后 cfg 保留部分修改、重复阶段名使错误归属歧义，以及 LintError message 可能包含敏感值；创建 [#287](https://github.com/Be90nia/udf-frame/issues/287)。
- 当前 scorecard G11 仍为 Corr 8 / Conc 8 / Perf 5 / Res 7 / API 8 / Obs 7 / Test 8 / Doc 8；性能 ledger 仍缺规则数×层数吞吐臂。本 DAR 不改 achieved score。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 0 / 第十二个 DAR：G12
- 已完成 [G12 日志路径契约设计审计](G12.md)，裁决 **REFINE**；保留 `Send + Sync`、对象安全单方法与 `PathBuf` 原生路径透传，不把 G40/G41 文件系统实现下沉进 skeleton。
- 明确 resolver 同实例稳定性/无副作用契约；区分 G12 原样传输与 G40/G41 消费方绝对路径、权限及文件系统校验；建立源级 mutation 与 resolver 冷路径基准验收要求。专项票 [#288](https://github.com/Be90nia/udf-frame/issues/288)。
- 当前 scorecard G12 仍为 Corr 8 / Conc 8 / Perf 4 / Res 7 / API 8 / Obs 6 / Test 6 / Doc 8；Perf ledger 仍缺 resolver 路径深度梯度臂。本 DAR 不改 achieved score。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 0 / 第十三个 DAR：G13
- 已完成 [G13 变更通知设计审计](G13.md)，裁决 **REFINE**；保留 Notify 独立登记面、版本水位、RAII 票据、锁外投递、panic fail-closed 与零订阅快路径。
- 明确 in-flight 退订非 quiescent、版本水位不绑定具体 snapshot、收集缓冲峰值保留与宿主 O(1) 义务；补真实实现析构/退订测试及 N 梯度基准要求。专项票 [#289](https://github.com/Be90nia/udf-frame/issues/289)。
- 当前 scorecard G13 achieved 仍为 Corr 7 / Conc 7 / Perf 4 / Res 6 / API 8 / Obs 7 / Test 7 / Doc 8；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 0 / 第十四个 DAR：G14
- 已完成 [G14 解析端口设计审计](G14.md)，裁决 **REFINE**；保留零依赖三端口与 dyn-safe API，不在 skeleton 实现具体 parser。
- 明确 JSON 映射兼容 profile、SQL identifier 与参数绑定安全边界、Markdown 事件/输入资源预算披露、错误敏感信息和 G14/G36/G25 证据归属。专项票 [#290](https://github.com/Be90nia/udf-frame/issues/290)。
- 当前 scorecard G14 achieved 仍为 Corr 7 / Conc 7 / Perf N/A-架构 / Res 6 / API 8 / Obs 6 / Test 7 / Doc 7；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 0 / 第十五个 DAR：G15
- 已完成 [G15 池契约设计审计](G15.md)，裁决 **REFINE**；保留池管理面抽象与池特化边界。
- 明确审计回调跨实现最低语义、票据 close/Drop 双路径、resize 部分生效分类、metrics 快照范围和 seq/generation 防回绕策略。专项票 [#291](https://github.com/Be90nia/udf-frame/issues/291)。
- 当前 scorecard G15 achieved 仍为 Corr 8 / Conc 8 / Perf 4 / Res 7 / API 8 / Obs 7 / Test 8 / Doc 8；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 0 / 第十六个 DAR：G16
- 已完成 [G16 视图契约设计审计](G16.md)，裁决 **REFINE**；保留 ViewMap/IntentMap 语言无关边界、冻结方法集和跨语言区域 v1 协议。
- 发现 PayloadTag 命名空间分段尚未见装配期强制校验；补 input_changed=false 性质测试、u16 schema/u8 value tag 跨语言 golden、协议序列耗尽 fail-closed 和 G16/G38/G39 证据归属。专项票 [#292](https://github.com/Be90nia/udf-frame/issues/292)。
- 当前 scorecard G16 achieved 仍为 Corr 8 / Conc 7 / Perf 4 / Res 7 / API 8 / Obs 6 / Test 7 / Doc 8；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 1 / 第十七个 DAR：G17
- 已完成 [G17 确定性退避算术审计](G17.md)，裁决 **PASS WITH EVIDENCE GAP**；核心 `saturating_mul + min` 无需重构。
- 待补 Duration 全域性质矩阵、纯度/依赖隔离门与可复现 benchmark；retry/jitter/deadline 仍归 G28。专项票 [#293](https://github.com/Be90nia/udf-frame/issues/293)。
- 当前 scorecard G17 achieved 仍为 Corr 8 / Conc 8 / Perf 4 / Res 8 / API 8 / Obs 6 / Test 7 / Doc 7；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 1 / 第十八个 DAR：G18
- 已完成 [G18 LRU/TTL 缓存审计](G18.md)，裁决 **REFINE**；保留 #251 预哈希索引、K::clone 路径消失、锁外退休析构和现有 owned remove/pop_lru 契约。
- #271 锁外 Eq/V::clone 方案已否决，不重开；本轮发现 Debug 也会触发锁内 K/V::Debug，另需修正 seeded FNV 的 HashDoS 表述并补主动碰撞/容量竞争证据。专项票 [#294](https://github.com/Be90nia/udf-frame/issues/294)。
- 当前 scorecard G18 achieved 仍为 Corr 8 / Conc 7 / Perf 5 / Res 7 / API 7 / Obs 6 / Test 8 / Doc 8；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 1 / 第十九个 DAR：G19
- 已完成 [G19 时间格式化/RFC3339 审计](G19.md)，裁决 **REFINE**；保留纯整数时长格式化、strict/weak 双档解析和双 formatter 分工。
- 发现 `format_duration` 的恒 1 次分配文档与长输出 ≤4 次测试不一致；补平台 SystemTime 表示域、`-00:00` metadata loss、闰秒/精度截断行为表及吞吐基准要求。专项票 [#295](https://github.com/Be90nia/udf-frame/issues/295)。
- 当前 scorecard G19 achieved 仍为 Corr 8 / Conc 8 / Perf 4 / Res 8 / API 8 / Obs 6 / Test 7 / Doc 7；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 1 / 第二十个 DAR：G20
- 已完成 [G20 编码/字节转换审计](G20.md)，裁决 **REFINE**；保留 Hex/Base64 严格 canonical 策略、显式 alphabet/padding 和 UTF-16 显式端序。
- 发现 UTF-32LE BOM `FF FE 00 00` 会误报 UTF-16LE；UTF-16 unpaired surrogate offset 未计入已剥 BOM，且 decode String capacity 按 code unit 估算而非 UTF-8 字节。专项票 [#296](https://github.com/Be90nia/udf-frame/issues/296)。
- 当前 scorecard G20 achieved 仍为 Corr 8 / Conc 8 / Perf 4 / Res 8 / API 8 / Obs 6 / Test 7 / Doc 7；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 1 / 第二十一个 DAR：G21
- 已完成 [G21 文件系统受控子集审计](G21.md)，裁决 **REFINE**；保留 walk/copy/rm/TempDir/atomic_write 的现有硬化架构。
- D-252-2 已在 defects 标记 confirmed-fixed，reference 已明示非沙箱/TOCTOU 边界；scorecard 文字已过时。新增相对 symlink raw/resolved 语义、TempDir close 失败恢复、prefix 跨平台和文件系统规模基准要求。专项票 [#297](https://github.com/Be90nia/udf-frame/issues/297)。
- 当前 scorecard G21 achieved 仍为 Corr 6 / Conc 7 / Perf 3 / Res 6 / API 8 / Obs 6 / Test 7 / Doc 7；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 1 / 第二十二个 DAR：G22
- 已完成 [G22 稳定哈希审计](G22.md)，裁决 **REFINE**；保留 HASH_VERSION=1 的 FNV-1a/XXH64 输出、流式 FNV、非加密红线和零依赖。
- 发现当前 `hash_property.rs` 已补长输入/流式/零分配测试，但 scorecard/gap index 仍陈旧；还缺独立跨 release golden fixture、Big-endian 实际执行、算法 ID 记录规则与 Criterion 吞吐。专项票 [#298](https://github.com/Be90nia/udf-frame/issues/298)。
- 当前 scorecard G22 achieved 仍为 Corr 8 / Conc 8 / Perf 4 / Res 8 / API 8 / Obs 6 / Test 6 / Doc 7；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 1 / 第二十三个 DAR：G23
- 已完成 [G23 UUIDv7/v4 ID 生成审计](G23.md)，裁决 **REFINE**；保留 v7 确定性单权威、回拨停走与 v4 OS-CSPRNG 无回退分工。
- 发现 raw fingerprint 高 2 位 alias 会在同一 registry 内形成重复序列；`RandomId::fill` 只填 raw bytes，却被描述为批量 UUIDv4；另明确跨 registry/重启唯一性边界及 counter base 导致的 1..4096/ms 可变配额。专项票 [#299](https://github.com/Be90nia/udf-frame/issues/299)。
- 当前 scorecard G23 achieved 仍为 Corr 8 / Conc 8 / Perf 4 / Res 8 / API 8 / Obs 6 / Test 7 / Doc 8；本 DAR 不改分。scorecard 中「RandomId 无专项测试」文字已过时，当前已有 feature-gated 测试，但仍缺 failure injection 与 batch v4 位面验证。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 1 / 第二十四个 DAR：G24
- 已完成 [G24 惰性迭代器适配器审计](G24.md)，裁决 **REFINE**；保留 zip_longest/interleave/minmax/dedup/process_results 五件窄适配器。
- 发现 ProcessResults 首 Err 后 `size_hint` 仍透传底源 upper，可能诱发无效预分配；MinMax 文档「2 元素 3 比较」与源码首对仅一次比较不一致。补 property/alloc 锚、防折叠 Criterion 和 N/A 责任。专项票 [#300](https://github.com/Be90nia/udf-frame/issues/300)。
- 当前 scorecard G24 achieved 仍为 Corr 8 / Conc 8 / Perf 4 / Res 8 / API 8 / Obs 6 / Test 7 / Doc 7；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 1 / 第二十五个 DAR：G25
- 已完成 [G25 JSON 双模解码审计](G25.md)，裁决 **REFINE**；保留 serde_json 解析底座、Strict/Tolerant 双模、JSONC 词法剥离和 64MiB byte cap。
- 发现 `decode_slice` 先扫描 UTF-8 再检查超限；Reader+Tolerant 同时持有输入/剥离缓冲与 owned Value，现有分配测试未覆盖 Reader 全路径；还需固定 duplicate/order/number feature 语义和位置坐标单位。专项票 [#301](https://github.com/Be90nia/udf-frame/issues/301)。
- 当前 scorecard G25 achieved 仍为 Corr 8 / Conc 8 / Perf 4 / Res 8 / API 8 / Obs 6 / Test 7 / Doc 7；本 DAR 不改分。该组没有 borrowed API，scorecard 中借用生命周期表述应改为 Value 语义缺口。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 1 / 第二十六个 DAR：G26
- 已完成 [G26 路径工具审计](G26.md)，裁决 **REFINE**；保留 lexical/canonicalize 显式分层、F21 保守 `..` 处理和 Windows VerbatimDisk 四道安全剥除闸。
- 需明确绝对 XDG 值仍依赖 HOME 的 strict policy、UNC/Device verbatim 保留、Windows per-directory case-sensitive 下 ensure_inside 的假设，以及 XDG runtime resolver 不验证权限/所有权；补 Windows 边界和路径规模基准。专项票 [#302](https://github.com/Be90nia/udf-frame/issues/302)。
- 当前 scorecard G26 achieved 仍为 Corr 8 / Conc 8 / Perf 4 / Res 8 / API 8 / Obs 6 / Test 8 / Doc 7；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 2 / 第二十七个 DAR：G27
- 已完成 [G27 TokenBucket 限流审计](G27.md)，裁决 **REFINE**；保留锁内结算、锁外睡眠、try/block 双面和非 FIFO 契约。
- D-251-5 已 confirmed-fixed（并发守恒/回拨测试与非 FIFO 文档已补）；剩余重点是 f64 refill 跨步误差、100ms 守恒容差过宽、有限 waiter liveness 论证和调用方 waiter 资源边界。专项票 [#303](https://github.com/Be90nia/udf-frame/issues/303)。
- scorecard 原始 achieved 为 Corr 7 / Conc 6 / Perf 4 / Res 6 / API 7 / Obs 6 / Test 7 / Doc 7；seven-dim-gap-index 终审复评已记录 Corr 8 / Conc 7 / Res 6 / API 7 / Obs 6 / Test 8 / Doc 8。本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 2 / 第二十八个 DAR：G28
- 已完成 [G28 Retry 编排审计](G28.md)，裁决 **REFINE**；保留次数/谓词/预算裁决序、默认 full jitter、last error 回灌和 async drop-cancel。
- 发现睡前 budget projection 后没有睡醒/事件之后的 attempt-start gate；Sleeper 允许 oversleep，因此下一次 op 可能越过 deadline 启动。D-251-4 已修复不代表此处已闭合。专项票 [#304](https://github.com/Be90nia/udf-frame/issues/304)。
- scorecard 原始 achieved 为 Corr 7 / Conc 7 / Perf 4 / Res 7 / API 8 / Obs 6 / Test 7 / Doc 7；seven-dim-gap-index 终审复评 Corr 8 / Conc 7 / Res 7 / API 8 / Obs 6 / Test 8 / Doc 7。本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 2 / 第二十九个 DAR：G29
- 已完成 [G29 Scheduler 多线程调度器审计](G29.md)，裁决 **REFINE**；保留单 heap 全序、CAS 单次退役、取消纪元墓碑回收、锁外 callback/drop 和 per-worker stop。
- 核心契约需要收敛：多 worker 只保证 heap dispatch 顺序，不保证 callback FIFO；cancel=true 仍可能让已提交 callback 执行一次；close 不等待 in-flight，join 只 join 当前 worker；无 driver 时墓碑不会自动回收。D-251-2/3 已 confirmed-fixed，不再列作未修复项。专项票 [#305](https://github.com/Be90nia/udf-frame/issues/305)。
- scorecard 原始 achieved 为 Corr 7 / Conc 6 / Perf 5 / Res 6 / API 8 / Obs 7 / Test 8 / Doc 7；seven-dim-gap-index 终审复评 Corr 8 / Conc 8 / Res 7 / API 9 / Obs 7 / Test 9 / Doc 8。本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 2 / 第三十个 DAR：G30
- 已完成 [G30 文本与 UTF-8 工具审计](G30.md)，裁决 **REFINE**；保留 ASCII case 子集、Strict/Lossy UTF-8、scalar truncate 和 byte-Levenshtein。
- 关键是防止调用方误读 Unicode 语义：所有非 ASCII 空白/标点也按 word char；truncate 不保证 grapheme；distance 按 UTF-8 byte 且 O(m×n)。补 bounded distance 和 UTF-8/Unicode property。已有 `text_alloc.rs` 分配锚，需修正旧 gap 描述并补正式 Criterion。专项票 [#306](https://github.com/Be90nia/udf-frame/issues/306)。
- Concurrency/Observability 对纯函数组为 N/A，不因此自动改 achieved score；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 2 / 第三十一个 DAR：G31
- 已完成 [G31 std-ext 埋点/计数审计](G31.md)，裁决 **REFINE**；保留 feature-off 编译消除、typed tracing、unwind panic catch 和饱和计数。
- 发现 fsx partial-copy warn 使用 `%path.display()` 与 `%err`，违反宏自身字段政策并可能泄露敏感路径/错误；两个 crate 的 panic counter/feature gate 是分离的，worker 线程也不会继承主线程 thread-local subscriber。专项票 [#307](https://github.com/Be90nia/udf-frame/issues/307)。
- 当前 scorecard achieved 为 Corr 8 / Conc 8 / Perf 5 / Res 8 / API 8 / Obs 7 / Test 7 / Doc 8；本 DAR 不改分。
- 未修改产品代码、未运行测试/benchmark/mutation/CI。

### Wave 3 / 第三十二个 DAR：G32（补充审计）
- G32 原有 DAR 与 Issue [#308](https://github.com/Be90nia/udf-frame/issues/308) 已存在，本轮没有重复创建；在原 DAR §8 追加了新发现，并同步更新同一 Issue。
- 新增重点：`resume_deferred` 批量 waiter claims 在 panic 路径缺少 RAII；`close_wait_timeout` 不能中断本线程同步 drain；Duration::MAX deadline 64 轮折半精度不足；count/work budget 不等于 byte budget；subscriber panic 原文截断仍可能泄密。
- 性能 scorecard 的「仅稳态」说明与 perf ledger/`infra.rs` 多臂基准不一致，要求核验 artifact 后同步，不自动提高 Perf achieved。
- 本轮未运行测试、benchmark、mutation、Miri、Loom 或 CI；achieved score 不变。

### Wave 3 / 第三十三个 DAR：G33（补充审计）
- G33 原有 DAR 与 Issue [#309](https://github.com/Be90nia/udf-frame/issues/309) 已存在，本轮在原 DAR §6 追加了新发现并同步更新同一 Issue。
- 重点澄清：同 store 回调重入事件只进入历史 ring、不进入 live callback，且不计入 `audit_delivery_drops`；live callback 的 seq gap 不能单独归因于 ring overflow。每个 Store 只有一个 audit callback slot，replace 可与旧 generation 已在途 callback 重叠；ticket Drop 会销毁该 subscription 的 ring history。
- 修正证据口径：`infra_observability.rs` 已有四臂 Criterion；缺口是并发 emit、blocked callback/pending FIFO、reentrant suppression、分配与尾延迟。Perf achieved 保持 4。
- 本轮未运行测试/benchmark/mutation/CI；achieved score 不变。


### Wave 4 / 第四十七个 DAR：G47
- 已完成 [G47 ThreadPool 设计充分性审计](G47.md)，裁决 **REFINE**；保留单权威 Inner/FIFO/Condvar、PoolBase 复用、reservation/startup handoff、resize epoch、四种拒绝策略和池级 self-join 检查。
- 专项票 [#323](https://github.com/Be90nia/udf-frame/issues/323) 收敛 resize×shutdown 结果、join 是逻辑退役屏障还是 OS 线程终止屏障、CallerRuns 与自定义回调 panic 的计数/所有权、PoolMetrics 映射误读及队列/worker/submitter 梯度基准。
- 核正 scorecard 的 G47 测试归属：加入 thread_pool_interleave.rs；移除实际测试 MemoryPool 的 pool_acquire_timeout_overflow.rs。八维 achieved 不变。
- 本轮未运行测试/benchmark/mutation/CI；没有修改产品实现。


### Wave 4 / 第四十八个 DAR：G48
- 已完成 [G48 ObjectPool 设计充分性审计](G48.md)，裁决 **REFINE**；确认三资源轴与分片迁移架构成立，D-248-1 原“碎片化导致降级”线索已被证伪，保留 claim_growth 从 home、pop_idle 从 last-hit 的双起点设计。
- 专项票 [#324](https://github.com/Be90nia/udf-frame/issues/324) 收敛 weight hook 的同池 insert/A→B→A 重入缺口、factory 同池递归、insert Option 双义、ResetHook 跨池嵌套限制、resize×return 确定性交错和对象尺寸/weight workload。
- 校正 G48 测试归属：移除不属于 ObjectPool 的 drop_contract_unwind.rs；补列 pool_weight_hook_cross_pool.rs 与 pool_budget_axes.rs 中仅 ObjectPool 的测试。Perf achieved 保持 5，pool_depth_matrix 继续 INCONCLUSIVE。
- 本轮未运行测试/benchmark/mutation/CI；没有修改产品实现。


### Wave 4 / 第四十九个 DAR：G49
- 已完成 [G49 PooledThreadPool 设计充分性审计](G49.md)，裁决 **REFINE**；保留 worker-side acquire 与 Pooled RAII 归还的薄组合边界，不复制两池机制。
- 专项票 [#325](https://github.com/Be90nia/udf-frame/issues/325) 收敛 reject policy 透传与 shutdown 交叉语义（依赖 G47 #323）、CallerRuns 下 ObjectPool.max 不是总并发硬限、双池 resize/metrics 非原子、SpawnGate 泛型可插性、wrapper Drop + Arc 生命周期和组合态 Criterion。
- 已将 #259 的 `deep_saturation_resize_caller_runs_combo` 纳入当前证据；它关闭了旧饱和×resize×CallerRuns 缺测，但不等于完整策略/双池 resize 矩阵已通过。
- 本轮未运行测试/benchmark/mutation/CI；achieved 八维不变。


### Wave 4 / 第五十个 DAR：G50
- 已完成 [G50 SizeClassPool 设计充分性审计](G50.md)，裁决 **REFINE**；确认 D-248-2 已解决 per-class max 歧义，跨档对象隔离与共享 idle-byte 轴是明确 tradeoff，不重开跨档对象迁移。
- 专项票 [#326](https://github.com/Be90nia/udf-frame/issues/326) 收敛 origin class 等重/reset 限制、每档 shared idle_bytes 的 global mirror、超最大档 factory panic 计数、多档并发与 class-count 性能矩阵。
- 记录 scorecard 与 phase2 DAR 对 G50 achieved 的历史分数不一致；本轮只修订过时描述，不擅自调整八维 achieved。
- 本轮未运行测试/benchmark/mutation/CI。


### Wave 4 / 第五十一个 DAR：G51
- 已完成 [G51 静态组合器设计充分性审计](G51.md)，裁决 **REFINE**；保留 Combine 缓冲兼容路线与 CombineInto/MapSink 融合路线，确认 #124/#163/#235/#250 已落地修复不重开。
- 专项票 [#327](https://github.com/Be90nia/udf-frame/issues/327) 补齐 `combine_into!` 的 EffectId namespace 编译期校验，规范 route_misses 作为 None 尝试数而非确认 bug 数，明确 fused path 根 sink budget 与无 branch buffer 的边界，补外部 consumer compile-fail 与复杂 fanout/嵌套配对基准。
- 更正 G51 过时 gap：D-250-1 已解决旧缓冲 staging 宽度峰值，预算收紧态峰值约降 97%；G52 原地路径是独立 opt-in 设计，不并入旧组合器。
- 本轮未运行测试/benchmark/mutation/CI；achieved 不变。


### Wave 4 / 第五十二个 DAR：G52
- 已完成 [G52 原地组合器设计充分性审计](G52.md)，裁决 **REFINE**；保留 opt-in `FragmentMut`/`transactional_reduce` 根快照和 `CombineMut` 子切片隔离，不改旧 `combine`/`combine_into`。
- 专项票 [#328](https://github.com/Be90nia/udf-frame/issues/328) 明确 `transactional_reduce` 自身只隔离 working state；通用 `EffectSink` 不承诺 rollback，SyncStore 的整拍发布由本地 EffectBuf 与 store overflow/publish 闸提供。补 CountingFx 证明 panic/overflow 后 effect 零执行，并补 direct helper staged-sink 示例、namespace 手动 validator 与配对性能证据。
- #259 已补两层嵌套叶片 panic；scorecard 的旧“panic 矩阵薄”描述应更新。Perf=4 不变，历史 full-grid 原始 pair 文件在 gitignored 本地路径，未能本轮独立复算；phase2 与 scorecard 八维 achieved 不一致，待独立 scoring reconciliation。
- 本轮未运行测试/benchmark/mutation/CI。


### Wave 4 / 第五十三个 DAR：G53
- 已完成 [G53 ShutdownCoordinator 设计充分性审计](G53.md)，裁决 **REFINE（无 confirmed production bug）**；确认 #54/#121/#149/#193/#225/#249 修复已落地，不重开既有状态机。
- 专项票 [#329](https://github.com/Be90nia/udf-frame/issues/329) 仅收敛注册序依赖方向文档、多个 detached watchdog 的真实许可寿命矩阵，以及 report telemetry subscriber 同步阻塞时 Done/并发调用可见性证明。
- 校正过时描述：并发 shutdown 共享报告已有测试；默认 watchdog unlimited 是维护者明确决定，本组不改默认；无 Criterion 是低频生命周期域的适用性裁决，不当作性能优化缺口。
- 本轮未运行测试/mutation/CI；achieved score 不变，phase2 与 scorecard Conc/Test 分值冲突留待统一对账。


### Wave 4 / 第五十四个 DAR：G54
- 已完成 [G54 ConfigFile 与原子持久化设计充分性审计](G54.md)，裁决 **REFINE（未发现 confirmed production bug）**；确认 #252 iterative depth validation 与 #272 partial-write/sync/rename test-only fault injection 已落地，不重开。
- 专项票 [#330](https://github.com/Be90nia/udf-frame/issues/330) 明确 metadata 仅 fast reject、`take(limit+1)` 才是读入硬上限；逐层 depth check 在 merge 前执行；JSON/TOML datetime 转换边界；rename 原子可见性与目录 fsync best-effort 的区别；Unix 0600 / Windows parent ACL、trusted parent 与 symlink 语义；并发 save 为 last-writer-wins。
- 校正测试与基准证据：ConfigFile 当前 9+7+12+5 个测试函数，std-ext atomic writer 另有 5 个 `cfg(test)` 内测；8-arm bench 中 5 臂归 G54、3 个 merge 臂为 G09/G54 联合面。三轮 median 是 baseline，不是 OLD↔NEW 配对优化证据。
- G54 scorecard 与 phase2 final scoring 存在八维差异；本轮保持现行 scorecard，不擅自改 achieved。
- 本轮未运行测试/benchmark/mutation/CI。
