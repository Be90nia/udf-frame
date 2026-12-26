# udf-frame

最小单向数据流（UDF / Elm 式架构）Rust 框架：状态迁移是纯函数，副作用是描述式数据，解释器在边缘执行。

```
action ──▶ Store ──▶ Reducer（纯函数）──▶ 新状态 + 效果描述 ──▶ EffectRuntime（解释器）──▶ 回灌
                │                                                    │
                └──────────────── 订阅通知（快照） ◀─────────────────┘
```

## Crate 结构（三步分层）

| crate | 层 | 内容 | 依赖 |
|---|---|---|---|
| [`skeleton`](skeleton) | 契约层 | trait（`Reducer` 根契约 / `Fragment` 分片契约 / `Store`/`EffectRuntime`/`Driver`/`JournalPort`/`PoolManaged`/`JsonPort`/`SqlDialectPort`/`MarkdownPort`）+ 数据词汇（`Effect`/`EffectBuf`/`EffectId`/`ActionSender`/`Subscription`/`NoFx`/`Restore`/`PoolMetrics`/`Json`/`MdTag`/`MdEvent`）+ 语义契约文本 | **零依赖** |
| [`std-ext`](std-ext) | 散件层 | 十四域（`text`/`encode`/`hash`/`iter`/`backoff`/`fsx`/`paths`/`clock`/`retry`/`scheduler`/`ratelimit`/`cache`/`id`/`json`；十三域零门常驻、本体纯 std；`json` 域门控 `json` feature，`random` 门控凭据级 CSPRNG `RandomId`）+ `log-embed` 埋点（六域 46 调用点） | 默认树：仅 `skeleton`（workspace 路径依赖）——零三方（开 `json` 门时 `serde_json` 子树按需进树） |
| [`skeleton-infra`](skeleton-infra) | 实现层 | `runtime::SyncStore`（契约参考实现：同步排空环 + 快照广播）+ `audit` 审计事件流 + `pool` 池化管理组合件 + `compose` 组合器 + `view` 语言无关视图桥（ADR 0006）+ `testing` 测试替身（含 `parse_mock` 解析面 mock）+ `shutdown` 停机编排 + 生态绑定（tokio fx / journal / memgov / logx / tracingx / config） | 默认树：仅 `skeleton` + `std-ext`（均 workspace 路径依赖）——零三方 |

契约（约束后面代码长法的形状）与实现（机器）分家：`skeleton` 十分钟读完，`skeleton-infra` 按域查典。核心无 IO 依赖，且框架不向 reducer 参数暴露 IO 能力 → 副作用只能以 `Effect::Run { op }` 描述值离场，由宿主提供的解释器执行；但「reducer 禁 IO」是**实现/架构不变式，不是编译期保证**（下游实现仍可直接调用 std/OS，见 issue#136）。

## 快起

```sh
cargo run -p udf-skeleton-infra --example quickstart
```

最小环（完整代码见 [skeleton-infra/examples/quickstart.rs](skeleton-infra/examples/quickstart.rs)，逐字同步）：

```rust
let store = Store::new(Counter, NoFx); // skeleton_infra::runtime::SyncStore
store.dispatch(Msg::Inc);
store.dispatch(Msg::Inc);
assert_eq!(store.snapshot().0, 2); // dispatch 返回 = 本 action 的完成边界（状态提交 → 效果转发 → 通知返回）且其因果后代终局；不承诺全局队列为空
store.close();
```

**完成边界的完整契约**（并发生产者下队列可能仍非空、属正常态）：见 [`docs/reference.md`](docs/reference.md) 的 runtime 章节与 `skeleton::Store` 的 rustdoc。⚠️ **`Deferred` 例外**：若某因果后代被回灌深度预算停放，`dispatch` 仍正常返回但该子树**未完成**——需要区分「完成 / 停放 / 容量拒收」用 `SyncStore::dispatch_with_receipt`（`DispatchOutcome`），停放记录用 `resume_deferred(limit)` 显式恢复。

**自建项目抄这段时**（`Cargo.toml` 补三行——仓库外建项目，见 [cheatsheet 坑 7](docs/tutorials/cheatsheet.md)；`[workspace]` 装甲行防被上层 workspace 吸收）：

```toml
[workspace]

[dependencies]
udf-skeleton = { path = "<UDF_ROOT>/skeleton" }
udf-skeleton-infra = { path = "<UDF_ROOT>/skeleton-infra" }
```

契约即可实现：十几行即可实现 `skeleton::Store`（见 [skeleton](skeleton) 的 crate 文档 toy 环）。

**串联教程**：[docs/tutorials/thirty-min.md](docs/tutorials/thirty-min.md)——30 分钟走完非零效果路径（journal 持久化 → FxScope 效果作用域 → combine 分片 → TestStore 验收），每块代码真实编译运行过。
**五层调度教程**：[docs/tutorials/five-layer-basin.md](docs/tutorials/five-layer-basin.md)——外层 async 收派 × 类盆执行 × 池句柄 × 分层字节预算逐层叠加（选型表教你什么时候别用），配套 `examples/five_layer_basin.rs` 可运行示例。

**调度栈 opt-in 速览**（默认全部关闭、关闭态零开销；数字口径见 [issue #344](https://github.com/Be90nia/udf-frame/issues/344)）：
- **池底座提速（自动生效，无需配置）**：提交路径几何扩容 + 槽位锁外预构建，池吞吐 2.8–4.7×（修的是默认路径公共开销）；
- **分层字节预算保底**：`ObjectPool::with_tiered_byte_quota(Arc<TieredByteBudget>)`——多类争抢下按类别 reserve 保底 + 共享 elastic；
- **多 participant 类别隔离**：`with_tiered_byte_budget_multi(budget, &parts)` + `acquire_for(class)` / `insert_for(class)`——槽位租约按 participant 记账，跨类互不借穿，归还按租约重认领；
- **轻重防饿死保底**：`ExecutorBuilder::min_active_floor(mapping)`——重活占满 worker 时保底给轻组留认领位，`min_active_floor_stats()` 可观测；
- **async 桥**：`AsyncBasinClient::new(exec)`（轮询回退）/ `with_event_driven(exec, cap)`（槽位完成事件驱动唤醒）。

**第一天提示**（盲测实测 8 坑的高频五处，全表见 [cheatsheet](docs/tutorials/cheatsheet.md)）：
- `FxScope::spawn_tracked` 需要 tokio reactor 上下文——同步 `main` 直接用会 panic，demo 从 `#[tokio::main]` 起步；
- `JsonlJournal` 的 payload 必须序列化为 JSON object（enum 记得内部 tag，如 `#[serde(tag = "kind")]`——tag 键任取，`"t"` 是 journal 行 tag 顶层保留键会被拒；unit variant 裸字符串会被拒）；`replay` 前先 `flush`——flush=fsync 掉电真持久（干净 drop 亦有 BufWriter 兜底，真丢数据分界是进程崩溃）；
- 账本调用惯用形：`JsonlJournal::<A, S>::create(..)` 构造期一次定型，此后全直呼零标注——`j.append_action(&a)`、`MutexGuard` 后 `g.append_action(&a)`、`j.replay()` 返回值全推断；`combine` 两形态都只收 **tuple variant** 构造器（unit variant 路由用显式闭包 `|_: ()| Act::Ping`）；
- demo 项目**建在 udf-frame 仓库外**——树内 `cargo new` 会被根 workspace 吸收损坏仓库；
- `Scheduler::after/every` 注册仅入堆——生产面需 `spawn_worker()`（或确定性测试 `tick()`）才有点火驱动。

### 异步效果里别做同步阻塞

`FxScope` 托管的是**协作式** async：被托管的 future 必须在有限时间内返回 poll、长工作段定期让渡。poll 内忙等、同步锁等待或同步析构会占住 executor 线程——current-thread runtime 上期间 timer、取消观察与 `shutdown_timeout` 的期限全部停摆，`d` 因此**不是**硬墙钟上限（`TaskError::TimedOut` / `ShutdownReport::timed_out` 只表示「截止已过 + 已请求 abort」，不是「已终止」）。CPU 密集与阻塞 IO 交给 blocking pool 或自备 `ThreadPool`，任务内只 await / 收集结果：

```rust
let scope = skeleton_infra::fx::FxScope::new();
let handle = scope
    .spawn_tracked(async {
        // 阻塞段在 blocking pool 上跑；本任务只 await 结果（不占 executor 线程）
        tokio::task::spawn_blocking(|| (1..=1_000u64).map(|x| x * x).sum::<u64>())
            .await
            .expect("blocking closure panicked")
    })
    .unwrap();
// let total = handle.join().await;   // 需在 tokio 运行时内 await
```

含 blocking work 的应用选 **multi-thread** runtime（或独立 worker）——纯 async 才可用 current-thread；**current-thread 上不要用 `block_in_place`**（该 API 不适用于该 runtime）。两侧边界由 `skeleton-infra/tests/fx_lifecycle.rs` 的两条测试钉住（`current_thread_blocked_poll_cannot_observe_shutdown_deadline` / `multi_worker_observes_shutdown_deadline_while_one_worker_is_blocked`），完整口径见 [docs/reference.md](docs/reference.md) 的 fx 章节与 `fx.rs` 模块文档。

## skeleton-infra 的 feature 门

| feature | 域 |
|---|---|
| `runtime`（**默认**） | `SyncStore`：`skeleton::Store` 参考实现（std-only）+ `audit` 审计事件值面 |
| `tokio` | `FxScope` 效果作用域：解释器在 tokio 任务里执行，回灌经 `ActionSender::dispatch` 重入 |
| `journal` | `JsonlJournal`（`JournalPort` 契约端口参考实现）：JSONL 追加式日志 + 快照行 + 回放（serde） |
| `memgov` | 计数分配器 + 有界注册表（淘汰策略必选：满则报错或逐最旧） |
| `pool`（**默认**） | `PoolBase` 池化管理组合件：resize 校验/水位线/审计/溢出计数公共逻辑写一次，`PoolManaged` 契约（skeleton）+ 双池特化（`MemoryPool`/`ThreadPool`）+ `PooledThreadPool` 互喂组合件（任务闭包内借缓冲→跑→RAII 还） |
| `testing` | `TestStore` 逐动作断言 + `ScriptedRuntime` 脚本化解释器替身 + `parse_mock` 解析端口三 mock（`MockJson`/`MockSqlDialect`/`MockMarkdown`） |
| `compose` | `combine`/`combine!` 父子分片组合器：宏一行装配（只依赖契约词汇）；**连带 `runtime`**（`compose = ["runtime"]`，运行时零三方 ⇒ 拉入成本为零） |
| `view` | `view::ViewBridge` 语言无关视图桥（ADR 0006）：`ViewMap` 投影 + `IntentMap` 意图翻译 + lazy JSON / eager 区域双编码矩阵 + 版本水位 + 未知标签跳过（`view::read` 读侧参考实现）；规范 `docs/view-region-spec.md`，命名工件 `docs/view-bridge-constants/` |
| `log-fs` | `logx` 文件落盘面（纯 std 零三方：`log-fs` 面自身口径；crate 树见下方 `cargo tree` 段——默认树零三方）：密钥掩码 + 路径解析（契约 `LogPathResolver` 住 `skeleton::logpath`；`DefaultPathResolver` debug=编译期锚**仅框架自身 dogfood 用**——采用方 debug 态必须注入自有 resolver）+ `FileSink` 按日滚动 |
| `log` | `logx` 门面绑定层（=`log-fs`+log+tracing+tracing-subscriber+tracing-log）：init 系（`init_tracing_from_env`/`init_with_file` console+file 双 sink） |
| `tracing` | `tracingx`：审计事件流 → tracing 桥 |
| `log-embed` | 行为+数据域 tracing 埋点（本 crate：shutdown 一域 6 + fx 一域 1 = 7 调用点；`std-ext` 自有同款 feature：六域 46 调用点（retry 14/cache 11/scheduler 11/fsx 5/ratelimit 4/iter 1，backoff 纯算术零事件）；合计九域 53——口径=`embed_event!` 宏调用点，排除宏定义/文档注释/全部 `#[cfg(test)]` 测试项，多行调用按一次计；target `skeleton::<domain>[::<phase>]`，级别规范见各模块头注；默认关=宏消除，tracing 不进树） |
| `config-json` | `ConfigFile` 分层装配（default→file→层叠合并）+ `save` 原子落盘（serde/serde_json 仅此门可达；契约 `ConfigPort` 住 `skeleton::config`） |
| `config-toml` | `load_toml`/`save_toml` 类型化直读直写 + `file_layer_toml`（TOML↔值面翻译；toml 仅此门可达；连带 `config-json`） |
| `full` | 一键全开：上表 14 个消费面叶子并集（`--all-features` = `full` + `unsafe-evidence`；**不**含证据开关） |
| `unsafe-evidence` | `DrainExclusive` 差分对照变体（Mutex 版）+ 不变量证据门；默认关、不在 `full` 并集内（只服务证据采集，不是消费能力） |
| （常驻，零 feature） | **std-ext 十四域**（`text` `encode` `hash` `iter` `backoff` `fsx` `paths` `clock` `retry` `scheduler` `ratelimit` `cache` `id` `json`；十三域零门常驻、本体纯 std；`json` 域门控 `json` feature）。逐域职责见 `std-ext` crate 文档与 `docs/reference.md` 域索引）+ 本 crate `shutdown`（行为件面；时间源/配置/日志路径契约已下沉 `skeleton::clock`/`skeleton::config`/`skeleton::logpath`） |

`cargo tree -p udf-std-ext -e normal`：仅 `skeleton`（workspace 路径依赖）——零三方；开 `json` 门时 `serde_json` 子树按需进树。`cargo tree -p udf-skeleton-infra -e normal`：默认 feature 下仅 skeleton + std-ext（workspace 路径依赖）——同样零三方。

**只要散件**（不需要状态环/运行时）：十四域散件单依赖即取即用（十三域零门常驻、本体纯 std；`json` 域需显式开 `json` 门）——限流+重试+缓存+调度这类组合一个 dependencies 块就够：

```toml
[dependencies]
udf-std-ext = "0.1.0"   # lib 名 std_ext；use std_ext::{ratelimit, retry, cache, scheduler, ...}

# 可选：行为域 tracing 埋点（默认关=宏消除零开销、tracing 不进树）
# udf-std-ext = { version = "0.1.0", features = ["log-embed"] }
# 可选：凭据级 CSPRNG id（`std_ext::id::RandomId`/UUIDv4；默认关，getrandom 不进树）
# udf-std-ext = { version = "0.1.0", features = ["random"] }
```

## 池化域（`pool` feature）

管理面框架写一次，池只写特化面——「约束后面代码长法」的池化版：后面任何人写的池都不会乱。

| 件 | 定位 | 特化面 |
|---|---|---|
| `skeleton::pool::PoolManaged` | 契约层基座 trait：resize/metrics/审计三挂点，`Tuning`/`Metrics` 关联类型，读侧经 `Borrow<PoolMetrics>` 统一核心形 | — |
| `pool::PoolBase` | 组合件：校验/水位线/审计/溢出计数公共逻辑写一次 | — |
| `memgov::MemoryPool<T>` | 内存池：有界槽 + 获取超时必填 + RAII 归还 | 槽位借还 |
| `pool::ThreadPool` | 动态线程池：worker 调度 + 拒绝策略四件套 + 优雅缩容 | worker 调度 |
| `pooled_thread_pool::PooledThreadPool<T>` | 组合类：双池互喂时序封装（worker 线程内借缓冲→跑→panic 亦自动还） | 借还时序 |

第三者接入只需写特化面（[examples/connection_pool.rs](skeleton-infra/examples/connection_pool.rs)）：
`ConnectionPool<T>` 只接 `PoolManaged` + `PoolBase` 两件，动态调参/水位线/审计/溢出计数
全套自动到手——总 203 行，其中管理面 25 行（全一行委托、零逻辑重写）、特化面 95 行，
约为双池体量的 1/5（MemoryPool 池化段 473 行 / ThreadPool 段 520 行，各含超时、
调度循环、拒绝策略等机器；实测对表 线程池第三波性能锚（本地留存，未入库））。
组合类最小例见 [examples/pooled_thread_pool.rs](skeleton-infra/examples/pooled_thread_pool.rs)：

```sh
cargo run -p udf-skeleton-infra --example connection_pool
cargo run -p udf-skeleton-infra --example pooled_thread_pool
```

## 生态缝地图（宿主接入点）

框架留口、实现自换——每一缝都是稳定端口，随附实现可整体替换：

| 缝 | 端口 | 随附实现（skeleton-infra） | 用途 |
|---|---|---|---|
| 效果托管 | `EffectRuntime`（skeleton） | `NoFx` 缺省件 / `fx::FxScope`（tokio feature） | 副作用以描述值在边缘解释，经 `ActionSender` 回灌闭环 |
| 状态持久化 | `JournalPort`（skeleton，零依赖） | `journal::JsonlJournal`（journal feature） | append=缓冲接受、`flush`=持久点（append Err ⇒ 禁 apply）；后端自换 = 另实现端口（SQLite/网络皆可） |
| 观测 | 审计事件值面（runtime） | `audit::AuditEvent` + `tracingx`（tracing feature） | 事件流桥入 tracing，观测栈由宿主自选 |
| 测试替身 | `Reducer` 契约直测 | `testing::{TestStore, ScriptedRuntime}`（testing feature） | 逐动作断言 + 脚本化解释器 |
| 解析面 | `JsonPort`/`SqlDialectPort`/`MarkdownPort`（skeleton，零依赖） | `parse_mock` 三脚本化 mock（testing feature）；真实实现=宿主 optional dep（serde_json 等）或采用方自供 | 框架定义形状，生态提供实现（journal 先例推广） |
| Feature 组合 | `Reducer` 纯函数自然组合 | `compose::{combine, combine!}`（compose feature） | 父子分片：镜头+路由+效果上提，宏一行装配 |

## 埋点规范（观测面）

框架自身埋点走统一规范，宿主用一条 `RUST_LOG` 控制粒度：

| 维度 | 规范 |
|---|---|
| target 命名 | `skeleton::<域>`——`::` 分层对齐 EnvFilter 前缀匹配，单域开关=一个前缀指令（既有**非埋点** target：`skeleton::audit`=tracingx 审计桥，与埋点八域互不重叠） |
| 级别 | 正常流转=debug / 异常=warn / 终态=info |
| 不埋点 | 纯函数域（paths/clock/encode/hash/iter/config）：无行为决策点，埋点零诊断价值（拍板归档 log-embed 埋点 c（本地留存，未入库）） |

`init_tracing_from_env` 的默认预设=`<default_level>,skeleton=off`——框架默认静默，宿主日志零打扰；`RUST_LOG` 已设且合法时逐字生效（显式值恒赢预设）。三种开启姿势：

```sh
RUST_LOG=debug cargo run -p udf-skeleton-infra --example quickstart            # 全开
RUST_LOG=warn,skeleton::ratelimit=debug cargo run -p udf-skeleton-infra --example quickstart   # 单域：基线 warn + 该域 debug
RUST_LOG=skeleton::scheduler=trace cargo run -p udf-skeleton-infra --example quickstart        # 单流程：只这一个子系统
```

`RUST_LOG` 语法非法时 fail-visible：stderr 报非法语法与回退结果，禁静默降级成另一档级别（配置错误必须可见）。

零开销：过滤关闭时 `event!` 只剩一次兴趣判定（无订阅者零输出面）。实测锚（`skeleton-infra/src/tracingx.rs` 模块文档，采集器 `examples/perf_batchc.rs`，报告：批 C 性能锚（本地留存，未入库）：审计桥常挂净转译 ~10ns/事件，订阅态 dispatch 全含 ~142ns（无订阅 ~77ns），有订阅者实收再 +~11ns——桥常挂成本集中在宿主订阅者本体。

> **锚口径（诚实化）**：上述 dispatch 锚仅在**小 State** 下成立。外部持有快照时，状态落位走 `Arc::make_mut` 克隆分支——每次 dispatch 额外付一次 `S::clone`（在 state 锁内执行）；实测 1MiB State 约 210µs/dispatch，与 ~80ns 锚差约 2600 倍。State 体量建议控制在数 KiB 级，大状态用分片 + 自选持久化结构；详见 [docs/reference.md](docs/reference.md) runtime 锚段与架构审计（本地留存，未入库）F-05。

## 构建与测试

```sh
cargo build --workspace --all-features
cargo test --workspace --all-features
```

采用方一键全开（tokio 先例）：`features = ["full"]` = 14 个消费面叶子并集（不含 `unsafe-evidence` 证据开关；`--all-features` = full + unsafe-evidence）；默认集仍最小（零三方），子开关=进阶裁剪。`std-ext` 的六域 46 埋点（`log-embed`）由其自有同款 feature 承载，不随本 crate `full` 点亮（ADR 0005：跨 crate 强制耦合否决）——workspace 全量埋点=两 crate 各自 `--all-features`（CI 同款）。

## License

MIT
