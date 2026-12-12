# 公开面清单（inventory）

> 对应 GH issue #244 交付物 1。从当前 main（01c5d10）重建，未沿用 reports/ 旧表数据。
> 生成方法：扫描三 crate 全部 `pub mod` / `pub use` 与模块内顶层 `pub` 声明位点（struct/enum/trait/fn/const/type/macro_export），
> 按 feature 门控归属组行；平台条件双定义（如 `paths::simplify` 的 windows/not(windows) 两份）按一处计。
> 覆盖口径：54 组 / 约 343 个公开符号位点；每行「公开项」列即该组承诺覆盖的符号，抽查按行核对。
> 行 id 供 scorecard.md / defects.md / execution-order.md 引用。

## 门控图例

| 标记 | 含义 |
|---|---|
| （常驻） | 无 feature 门控，任何 feature 组合下都可用 |
| `[feat]` | 需开启对应 feature（infra：`default = ["runtime", "pool"]`，`pool ⇒ memgov`，`testing ⇒ tokio+runtime`，`compose ⇒ runtime`，`full` = 14 叶子并集，`unsafe-evidence` 不在 full 内） |
| `[a+b]` | 需同时开启多个 feature |

---

## crate 1：`udf-skeleton`（lib 名 `skeleton`；无 features，全部常驻）

| id | 组 | 源码路径 | 门控 | 公开项 | 简述 |
|---|---|---|---|---|---|
| G01 | 核心状态契约 | `skeleton/src/lib.rs` | 常驻 | `Reducer`, `Fragment` | reduce 纯函数根契约 + 分片委托（blanket 单向，分片作根 = E0277） |
| G02 | 效果词表 | `skeleton/src/lib.rs` | 常驻 | `EffectId`, `EffectNamespace`, `EffectNamespaceConflict`, `validate_effect_namespaces`, `Effect`, `EffectKind`, `EffectBuf`, `StagingLease` | 效果句柄/命名空间声明与校验/效果枚举（Run/Cancel/Emit）/缓冲区与暂存租约 |
| G03 | 效果解释 | `skeleton/src/lib.rs` | 常驻 | `EffectRuntime`, `NoFx` | 解释器端口；无效果标记类型 |
| G04 | 回灌与订阅 | `skeleton/src/lib.rs` | 常驻 | `ActionSender`, `Subscription`, `subscription_teardown_panic_count` | 异步回灌口（闭门返 false）+ 订阅票据 + 注销 panic 计数读侧 |
| G05 | Store / Driver | `skeleton/src/lib.rs` | 常驻 | `Store`, `Driver` | 状态存储（dispatch/snapshot/subscribe/close）与呈现端口 |
| G06 | 持久化端口 | `skeleton/src/lib.rs` | 常驻 | `JournalPort`, `Restore`, `FlushUnsupported` | 动作追加+显式持久位+恢复三态（`#[non_exhaustive]`）；typed「无持久位」错误 |
| G07 | 效果汇 | `skeleton/src/sink.rs`（lib.rs L93 re-export） | 常驻 | `EffectSink`, `SinkLease`, `FragmentInto`, `Buffered`（另有 `std::convert::Infallible` 根 re-export） | 排空汇形状：租约排空、分片效果转发、缓冲汇 |
| G08 | 时间源 | `skeleton/src/clock.rs` | 常驻 | `Clock`, `SystemClock`, `MockClock` | 时间源双口分流（生产/测试） |
| G09 | 配置契约 | `skeleton/src/config.rs` | 常驻 | `ConfigPort`, `ConfigError`, `EnvSource`, `StdEnv`, `MockEnv`, `EnvError` | env 覆盖→校验端口与替身 |
| G10 | 可观测字段 | `skeleton/src/fields.rs` | 常驻 | `FieldBag`, `FieldValue` | 名+值观测字段纯值面（插入序稳定、同名覆盖） |
| G11 | 配置 lint 阶段表 | `skeleton/src/lint.rs` | 常驻 | `LintStage`, `LintError`, `register_stage`, `clear_stages`, `registered_stages`, `post_process` | 注册期登记、post_process 快照后锁外按序执行 |
| G12 | 日志路径契约 | `skeleton/src/logpath.rs` | 常驻 | `LogPathResolver` | 日志根目录解析契约 |
| G13 | 变更通知 | `skeleton/src/notify.rs` | 常驻 | `NotifySink`, `Notify` | 单调版本号水位投递/登记双面 |
| G14 | 解析端口 | `skeleton/src/parse.rs` | 常驻 | `Json`, `JsonPort`, `SqlDialectPort`, `MdTag`, `MdEvent`, `MarkdownPort` | JSON/SQL 方言/Markdown 解析契约 |
| G15 | 池契约 | `skeleton/src/pool.rs` | 常驻 | `PoolManaged`, `PoolMetrics`, `PoolResizeError`, `PoolAuditKind`, `PoolAuditEvent`, `PoolAuditTicket`, `pool_audit_ticket_drop_panic_count` | 池化管理契约 + 审计事件值面 |
| G16 | 视图契约 | `skeleton/src/view.rs` | 常驻 | `ViewMap`, `IntentMap`, `BindingDecl`, `PayloadTag`, `PROTOCOL_VERSION` | 语言无关投影/意图翻译契约 + 协议常量 |

## crate 2：`udf-std-ext`（lib 名 `std_ext`；features：`json` / `log-embed` / `random`）

| id | 组 | 源码路径 | 门控 | 公开项 | 简述 |
|---|---|---|---|---|---|
| G17 | 退避延迟 | `std-ext/src/backoff.rs` | 常驻 | `backoff_delay` | 重试退避延迟计算（消费方 `skeleton_infra::retry`） |
| G18 | 缓存 | `std-ext/src/cache.rs` | 常驻 | `LruCache`, `TtlCache`, `SyncLruCache`, `SyncTtlCache` | LRU/TTL 同步+并发四件套 |
| G19 | 时间格式化 | `std-ext/src/clock.rs`、`std-ext/src/clock/rfc3339.rs` | 常驻 | `format_duration`；`format_rfc3339`, `format_rfc3339_seconds`, `parse_rfc3339`, `parse_rfc3339_weak`, `TimeParseError` | 时长格式化 + RFC3339 双向（weak=宽松解析） |
| G20 | 编码 | `std-ext/src/encode.rs` | 常驻 | `hex_encode`, `hex_decode`, `HexCase`, `HexError`, `base64_encode`, `base64_decode`, `Base64Alphabet`, `Base64Error`, `strip_bom`, `detect_unicode_scheme`, `UnicodeScheme`, `encode_utf16_bytes`, `decode_utf16_bytes`, `Utf16Endianness`, `Utf16Error` | hex/base64/BOM 探测/UTF-16 字节编解码 |
| G21 | 文件系统 | `std-ext/src/fsx.rs`、`std-ext/src/fsx/atomic.rs` | 常驻 | `walk`, `Walk`, `WalkError`, `DirEntry`, `Sort`, `SymlinkPolicy`, `copy_tree`, `CopyReport`, `CopyError`, `rm_all`, `RmError`, `temp_dir_in`, `TempDir`, `TempDirError`；`atomic_write`, `atomic_write_with`, `AtomicWritePolicy` | 遍历/复制/删除/临时目录 + 原子写（temp+rename 策略） |
| G22 | 稳定哈希 | `std-ext/src/hash.rs` | 常驻 | `stable64`, `stable64_io`, `xxh64`, `HASH_VERSION` | 跨进程稳定 64 位哈希（含 IO 流式） |
| G23 | ID 生成 | `std-ext/src/id.rs` | 常驻；`RandomId`/`RngError` 为 `[random]` | `Id`, `IdParseError`, `IdGen`, `IdRegistry`, `RegistryFull`, `process_registry`；`RandomId`, `RngError` | 进程内单调 id + 注册表；凭据级 CSPRNG UUIDv4（getrandom 底座） |
| G24 | 迭代器扩展 | `std-ext/src/iter.rs` | 常驻 | `zip_longest`/`ZipLongest`, `interleave`/`Interleave`, `minmax`/`MinMaxResult`, `EitherOrBoth`, `dedup`/`dedup_by`/`DedupBy`, `process_results`/`ProcessResults` | itertools 式散件（纯 std） |
| G25 | JSON 双模解码 | `std-ext/src/json.rs` | `[json]`（serde_json optional） | `JsonMode`, `JsonParseError`, `MAX_INPUT_BYTES`, `decode`, `decode_str`, `decode_slice` | 值面/借用面双模解码，输入上限常量 |
| G26 | 路径工具 | `std-ext/src/paths.rs` | 常驻 | `normalize_lexical`, `simplify`（windows/not(windows) 双定义按一处计）, `canonicalize_compat`, `relative_to`, `ensure_inside`, `NotInside`, `home_dir`, `config_dir`, `cache_dir`, `data_dir`, `CaseStrategy`, `RelError` | 词法规范化/verbatim 剥除/相对化/越界防护/XDG 目录/命名转换 |
| G27 | 限流 | `std-ext/src/ratelimit.rs` | 常驻 | `TokenBucket`, `TryAcquireError`, `ExceedsCapacity` | 令牌桶（try_acquire 面） |
| G28 | 重试 | `std-ext/src/retry.rs` | 常驻 | `retry`, `retry_if`, `RetryPolicy`, `RetryError`, `Sleeper`, `AsyncSleeper`, `JitterFn`, `full_jitter` | 同步/异步重试策略 + 抖动 |
| G29 | 定时调度器 | `std-ext/src/scheduler.rs` | 常驻 | `Scheduler`, `TaskHandle`, `WorkerHandle`, `Closed`, `AdmissionError` | deadline 堆 + 有界准入 + worker 生命周期 |
| G30 | 文本工具 | `std-ext/src/text.rs` | 常驻 | `decode_bytes`, `DecodeStrategy`, `DecodeError`, `truncate_chars`, `to_snake_case`, `to_camel_case`, `to_pascal_case`, `to_kebab_case`, `to_screaming_snake_case`, `edit_distance`, `edit_distance_normalized` | 解码策略/截断/五种命名转换/编辑距离 |
| G31 | 埋点观测计数 | `std-ext/src/lib.rs` | `[log-embed]` | `embedded_event_panic_count`（+crate 内文本作用域宏 `embed_event!`，非 macro_export） | 埋点 panic 边界计数读侧；宏默认展开为空 |

## crate 3：`udf-skeleton-infra`（lib 名 `skeleton_infra`；features 见图例）

| id | 组 | 源码路径 | 门控 | 公开项 | 简述 |
|---|---|---|---|---|---|
| G32 | 同步运行时核心 | `skeleton-infra/src/runtime.rs`、`runtime/close_wait.rs`、`runtime/receipt.rs`、`runtime/local_subs.rs` | `[runtime]` | `SyncStore`, `LocalSubscription`, `StoreClosed`, `AdmissionOutcome`, `DispatchOutcome`, `DispatchReceipt`, `DeferredResume`, `PendingSegmentSummary`, `PendingEffectsSummary`, `InterruptedEffect`, `CloseReport`, `CloseReportOutcome`, `RunIdClass`, `DEFAULT_RUN_ID_TRACKING_CAPACITY`, `CloseWaitOutcome`, `DispatchFailure`, `DispatchPhase` | Store 契约参考实现：排空环/回灌/收据/闭门报告（`DrainExclusive` 为私有件；`unsafe-evidence` 仅差分证据无公开面） |
| G33 | 审计事件流 | `skeleton-infra/src/audit.rs` | `[runtime]` | `AuditEvent`, `AuditEventKind`, `AuditTicket` | 环形缓冲审计流 + 票据投递 |
| G34 | 异步效果作用域 | `skeleton-infra/src/fx.rs` | `[tokio]` | `FxScope`, `Spawned`, `TaskError`, `ScopeClosed`, `AdmissionError`, `FxCounts`, `CancelSource`, `CancelToken`, `cancel_pair`, `ShutdownReport` | 三资源维度准入/取消/排空/abort/看门狗 |
| G35 | 脚本化测试替身 | `skeleton-infra/src/testing.rs` | `[testing]` | `Script`, `ScriptedRuntime`, `TestStore`, `ExpectedEffect` | 效果断言与脚本化 runtime |
| G36 | 解析测试替身 | `skeleton-infra/src/parse_mock.rs` | `[testing]` | `MockJson`, `MockMarkdown`, `MockParseError`, `MockSqlDialect` | parse 契约四替身 |
| G37 | JSONL 账本 | `skeleton-infra/src/journal.rs` | `[journal]` | `Journal`, `JsonlJournal`, `JournalError`, `Replay`, `ReplayError`, `DynJournal`, `SnapshotStream`, `DEFAULT_MAX_RECORD_BYTES` | 持久化参考实现：append/flush/replay/恢复 |
| G38 | 视图桥 | `skeleton-infra/src/view.rs` | `[view]` | `ViewBridge`, `BindingId`, `Patch`, `PatchBatch`, `Snapshot`, `Coverage`, `JsonEncoder`, `RegionEncoder`, `Encoders`, `Derived`, `Sentinel`, `RegionWriter`, `RegionBacking`, `VecBacking`, `BindError`, `MountError`, `SealError`, `SnapshotError`, `IntentError`, `RegionError`, `WriterFault`, `SeqError`, `RegionFailure` | 两阶段发布/seqlock 区域写/错误族 |
| G39 | 区域读器 | `skeleton-infra/src/view/read.rs` | `[view]` | `RegionReader`, `RegionRead`, `JsonBatchRead`, `decode_batch` | 镜像读器（Rust 参考 + docs/ 下 TS 镜像） |
| G40 | 日志落盘面 | `skeleton-infra/src/logx.rs` | `[log-fs]` | `FileSink`, `DefaultPathResolver`, `HomeDirUnresolvable`, `LogPathError`, `SoftFailureReporter`, `StderrReporter`, `RetentionPolicy`, `DEFAULT_MAX_LOG_EVENT_BYTES`, `mask_secrets` | 按日滚动文件 sink + 脱敏 + 路径解析 |
| G41 | 日志门面绑定 | `skeleton-infra/src/logx.rs` | `[log]`（叠 log-fs） | `init_tracing_default`, `init_tracing_from_env`, `init_with_file`, `init_with_file_with_secrets`, `LogInitError`, `AlreadyInit`, `FileSinkWriter`, `Channel`, `ChannelError`, `ChannelSink`, `ChannelRegistry`, `ChannelFileSink`, `PerChannelPathResolver` | tracing-subscriber 四件套绑定 + 分通道面 |
| G42 | tracing 桥 | `skeleton-infra/src/tracingx.rs` | `[tracing]`（⇒runtime） | `bridge_events_to_tracing` | 审计事件 → tracing 订阅者桥 |
| G43 | 内存治理 | `skeleton-infra/src/memgov.rs` | `[memgov]` | `BoundedRegistry`, `BoundError`, `Eviction`, `CountingAllocator`, `LeakGuard`, `LeakReport`, `expect_empty` | 有界注册表/计数分配器/泄漏守卫 |
| G44 | 内存池 | `skeleton-infra/src/memgov.rs`（内联私有模块 `memory_pool`，L410 起） | `[memgov+pool]` | `MemoryPool`, `MemoryPoolMetrics`, `MemoryTuning`, `PoolAcquireTimeout`, `PoolGuard` | 字节预算池化（快照指标、resize 竞态语义已文档化） |
| G45 | 归还闸 | `skeleton-infra/src/memgov.rs`（L1003 re-export） | `[memgov+pool+testing]` | `ReturnGate` | memory_pool 测试面归还闸 |
| G46 | 分配位点 | `skeleton-infra/src/alloc_site.rs` | `[memgov]` | `AllocSite`, `set_global_enabled`, `global_enabled`, `find`, 宏 `alloc_sites!` | 分配位点登记/开关/反查 |
| G47 | 线程池 | `skeleton-infra/src/pool.rs` | `[pool]` | `ThreadPool`, `PoolHandle`, `ThreadPoolTuning`, `ThreadPoolMetrics`, `Task`, `ThreadSpawnError`, `RejectCause`, `SpawnGate`, `AllowAllSpawns`, `RejectedTask`, `RejectPolicy`, `AbortPolicy`, `CallerRunsPolicy`, `DiscardPolicy`, `DiscardOldestPolicy`, `SelfJoinError`, `PoolBase`, `AUDIT_RING_DEFAULT_CAP` | 有界准入线程池 + 拒绝策略族 + 池基座 |
| G48 | 对象池 | `skeleton-infra/src/objpool.rs` | `[pool]` | `ObjectPool`, `Pooled`, `Owned`, `ByteBudget`, `ObjectPoolTuning`, `ObjectPoolMetrics`, `ResetPhase` | 分片对象池（权重/字节预算/复位阶段） |
| G49 | 池化线程池组合件 | `skeleton-infra/src/pooled_thread_pool.rs` | `[pool]` | `PooledThreadPool` | ThreadPool×ObjectPool 组合 |
| G50 | 尺寸分类池 | `skeleton-infra/src/size_class_pool.rs` | `[pool]` | `SizeClassPool`, `SizeClassHandle`, `SizeClassMetrics`, `SizeClassStat` | per-class 池组合器 |
| G51 | 静态组合器 | `skeleton-infra/src/compose.rs` | `[compose]`（⇒runtime） | `combine`, `Combine`, `CombineInto`, `combine_into`, `MapSink`, `assert_effect_free`, 宏 `combine!`, `combine_into!`（根 re-export `skeleton::{EffectNamespace, validate_effect_namespaces}` 见 compose.rs L15） | 元组分片组合 + 效果转发 + 编译期命名空间断言 |
| G52 | 原地组合器 | `skeleton-infra/src/compose_mut.rs` | `[compose]` | `FragmentMut`, `combine_mut`, `CombineMut`, `BufferedMut`, `transactional_reduce` | 根快照一次、向下 `&mut` 更新的事务化路径 |
| G53 | 停机编排 | `skeleton-infra/src/shutdown.rs` | 常驻 | `ShutdownCoordinator`, `ShutdownReport`, `ComponentOutcome`, `OutcomeKind`, `RegisterError` | 组件顺序停机 + 看门狗容量 + 汇总报告 |
| G54 | 配置文件读写 | `skeleton-infra/src/config.rs` | 模块常驻；`ConfigFile`/`ConfigFileTooLarge`/`DEFAULT_MAX_FILE_BYTES` 为 `[config-json]`，`load_toml`/`save_toml` 为 `[config-toml]`（⇒config-json） | `ConfigFile`, `ConfigFileTooLarge`, `DEFAULT_MAX_FILE_BYTES`, `load_toml`, `save_toml` | JSON 统一值模型分层读写 + TOML 翻译捷径 + 原子保存 |

### 门控矩阵备注

- `default = ["runtime", "pool"]`；`pool ⇒ memgov` ⇒ 默认树含 G43/G44/G46/G47/G48/G49/G50/G32/G33/G53/G54 常驻部分。
- `full` = `runtime,pool,memgov,journal,tokio,testing,log-fs,log,tracing,log-embed,compose,config-json,config-toml,view`（不含 `unsafe-evidence`）。
- `unsafe-evidence`：`runtime.rs` 内 `DrainExclusive` 差分对照变体（`MutexDrainExclusive`，`runtime/evidence.rs`），**无公开 API**，仅测试证据面（`tests/unsafe_evidence.rs`）。
- std-ext 无 lib 根 re-export（`pub use` 仅骨架），所有公开项住模块内。

## 受支持 target 显式清单（issue#253 / D-253-5）

| tier | target | 证据闸 |
|---|---|---|
| 1（全量矩阵） | `x86_64-pc-windows-msvc` | ci.yml `udf-frame` job（windows-latest：fmt/test/bench/clippy/docs 全量） |
| 1（全量矩阵） | `x86_64-unknown-linux-gnu` | ci.yml `udf-frame` job（ubuntu-latest，全量） |
| 1（全量矩阵） | `aarch64-apple-darwin` | ci.yml `udf-frame` job（macos-latest = arm64 runner，全量） |
| MSRV 面（上列三 target @ rustc 1.87） | — | ci.yml `msrv` job（1.87 `--locked`：check workspace + test skeleton/std-ext + check infra all-features）；锁文件参与校验 ⇒「依赖抬高 MSRV」确定性红 |

- 声明外 target（i686 / aarch64-windows / wasm 及一切未列 target）= **未支持、未测试**：编译失败不属缺陷；升级为受支持须先入本表并补证据闸。
- 平台条件代码（如 `paths::simplify` windows 双定义、logx Unix mode 位）由 tier1 三 OS 矩阵按平台实编译覆盖。

## 核对方式

任意抽行 → 打开「源码路径」→ 检查「公开项」列符号以 `pub` 声明存在、门控标记与 `#[cfg(feature)]`/`Cargo.toml [features]` 一致。
提取脚本快照与原始数据：`verify/2026-12-11-roadmap/inventory-raw.json`（不入库）。
