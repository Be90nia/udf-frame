# skeleton-infra / std-ext API 参考

> 权威口径：本文从 `src/*.rs` doc 注释、`tests/` 行为面与 `Cargo.toml` feature 表提取，与源码逐字对表（抽查记录见 API 参考抽查（本地留存，未入库））。crate 级文档（`lib.rs`）仍是域典；本文是其展开的检索面。
>
> 姊妹 crate [`skeleton`](../skeleton)（零依赖）承载契约 trait 与数据词汇（`Store`/`Reducer`/`Effect`/`EffectRuntime`/`JournalPort`/`PoolManaged`/parse 端口等）；[`std-ext`](../std-ext)（批 5-1/5-2 物理拆分）承载十四个散件域（`text`/`encode`/`hash`/`iter`/`backoff`/`fsx`/`paths`/`clock`/`retry`/`scheduler`/`ratelimit`/`cache`/`id`/`json`——十三域零门常驻、本体纯 std，`json` 域门控 `json` feature）；本 crate（skeleton-infra）兑现契约参考实现与核+胶水件。契约本身（trait 语义承诺）见 skeleton 文档，本文只写实现侧公共 API 与行为契约。

> **契约层不适用项台账**：契约 crate `skeleton`（G01–G16）的 Doc 维「不适用项显式清单」——八项契约 N/A 台账 + 平台差异/并发语义/流式面 N/A 声明句 + 本地留存锚处置——见 `docs/audit/doc-na-ledger.md`（#267 批次 D 成文）。

## 零依赖口径

`cargo tree -p udf-std-ext -e normal`：仅 `skeleton`（workspace 路径依赖）——零三方（开 `json` 门时 `serde_json` 子树按需进树；`log-embed` 埋点的 optional tracing 默认关不进树）。`cargo tree -p udf-skeleton-infra -e normal`——默认 feature 下仅 `skeleton` + `std-ext`（均 workspace 路径依赖）——零三方。各生态 feature 的三方依赖经 feature 门控（serde/tokio/tracing/toml 等），不随默认面进树。

口径说明：`json` 域随 P1-9 自 `xray-conf` 上浮，其 `serde_json` 依赖形态的决策见 ADR 0007。本节只陈述当前实测树。

下文各域标题里的「依赖面 … 零三方」说的是**该域自身代码**不调三方 API（如 `runtime` 域只用 `skeleton` 契约、`pool` 域只用纯 std）；**crate 级默认树**的第三方面以本节实测树为准（默认树零三方，可一行复核）。

## feature 矩阵

| feature | 依赖面 | 默认 | 内容 |
|---|---|---|---|
| `full` | 全部子开关 | — | **一键全开**（tokio 先例）：`features = ["full"]` = 下表 14 个消费面叶子并集（不含 `unsafe-evidence` 证据开关；`--all-features` = full + unsafe-evidence）；新手心智入口，子开关=进阶裁剪面 |
| `runtime` | — | ✅ | `SyncStore`（契约参考实现，std-only）+ `LocalSubscription` + `audit` 审计值面 |
| `pool` | `memgov` | ✅ | `PoolBase` 管理组合件 + `ThreadPool` + `PooledThreadPool` + `ObjectPool` 通用对象池（reset 钩子/有界降级/分片槽位）；连带启用 `memgov` |
| （常驻，std-ext） | 十三域零依赖；`json` 域经 `json` feature 门引 `serde_json` | — | `text` `backoff` `retry` `paths` `clock` `scheduler` `ratelimit` `cache` `fsx` `encode` `id` `iter` `hash` `json` **十四域**（`std-ext` crate；行为件面；时间源/配置/日志路径契约在 `skeleton::clock`/`skeleton::config`/`skeleton::logpath`，批 1 契约真下沉；十三域零门常驻，`json` 域门控 `json` feature） |
| （常驻，本 crate） | 零依赖 | — | `shutdown` 停机编排器（消费 `std_ext::scheduler`） |
| `memgov` | 零依赖 | — | `CountingAllocator`/`BoundedRegistry`/`LeakGuard`/`MemoryPool` |
| `journal` | serde, serde_json | — | `JsonlJournal`：`JournalPort` 契约端口参考实现 |
| `tokio` | tokio | — | `fx`：`FxScope` 异步并发托管 |
| `testing` | `tokio` + `runtime` | — | `TestStore`/`ScriptedRuntime` + `parse_mock` 测试替身 |
| `log-fs` | 零依赖 | — | `logx` 文件落盘面：密钥掩码/路径解析（契约 `LogPathResolver` 住 `skeleton::logpath`，trait 携带行为契约（无副作用/实例内稳定/构造期 fail-fast）与「原样传输 ≠ 可安全落盘」边界说明，G12-D1/D2/D3 #288）/`FileSink` 按日滚动——单开即可用文件日志 |
| `log` | `log-fs` + log, tracing, tracing-subscriber, tracing-log | — | `logx` 门面绑定层：init 系（EnvFilter/双 sink）+ `FileSinkWriter` |
| `tracing` | `runtime` + tracing, tracing-subscriber | — | `tracingx`：审计事件流 → tracing 桥 |
| `log-embed` | tracing | — | 埋点：skeleton-infra=shutdown 一域 6 + fx 一域 1 = 7 点；std-ext 自有同款 feature=七域 47 点（合计九域 54；计数口径见 [log-embed 段](#log-embed--埋点规范)；默认关=宏消除零依赖零开销） |
| `log-embed-all` | tracing | — | 跨层 umbrella：`log-embed` + `udf-std-ext/log-embed` 同时启用（两 crate feature 默认**独立隔离**，只开 infra 不开 std-ext 事件、反向亦然——umbrella 不改变 `log-embed` 原语义，仅提供「完整跨层事件面」的一键入口，G31-D3） |
| `compose` | `runtime` | — | `combine`/`combine!` 父子分片组合器（`compose = ["runtime"]`：单开连带 runtime，零三方成本） |
| `config-json` | serde, serde_json | — | `ConfigFile` 分层装配 + 原子保存（serde_json::Value 统一值面） |
| `config-toml` | `config-json` + toml | — | `load_toml`/`save_toml` + `file_layer_toml`（TOML↔值面翻译） |
| `view` | serde_json + `udf-std-ext/json` | — | `view::ViewBridge` 语言无关视图桥（ADR 0006）：契约词汇住 `skeleton::view`（零依赖）；默认树零三方不变 |

> 注（批 1 契约真下沉，2026-10-18；ADR 0001）：`skeleton` 由 optional 转常驻非 optional 依赖（常驻域 cache/id/retry/scheduler 消费 `skeleton::clock` 契约）——workspace path 非三方，`skeleton` 依赖面零三方口径不变。原 `runtime`/`pool`/`journal`/`compose` 的 `dep:skeleton` 叠门随之移除。

必选组合（`Cargo.toml` required-features 口径）：bench `infra` = `["tokio","journal","memgov","testing","pool","view"]`；示例 `end_to_end` = `["tokio","journal","testing","compose"]`。 hollow gate 纪律：feature 不全的目标整目标跳过——CI 闸与首跑一律 `--all-features`。

构建与测试：`cargo build --workspace --all-features` / `cargo test --workspace --all-features`。

## 域索引

> 批 5-1/5-2 物理拆分：下表十四常驻域（text/backoff/retry/paths/clock/scheduler/ratelimit/cache/fsx/encode/id/iter/hash/json）已迁 `std-ext` crate，模块路径 `std_ext::<domain>`；`shutdown` 留守 skeleton-infra（`skeleton_infra::shutdown`）。各域行内「常驻」= 零 feature 门（`json` 域例外：门控 `json` feature，见 ADR 0007）。

| 域 | feature 门 | 一行职责 | 模块锚 |
|---|---|---|---|
| runtime | `runtime`（默认） | `SyncStore`：单写者队列+同步排空环+快照广播的契约参考实现 | [`runtime`](#runtime--syncstore-契约参考实现) |
| dispatch-outcome | 常驻（契约） | typed dispatch 终局面：Committed/Rejected/Deferred/Closed + 拒绝原因词表 + 停放回执最小协议（#281） | [`dispatch_outcome`](#skeleton--typed-dispatch-结果面g05) |
| audit | `runtime` | 审计事件值面（事件/票据），发射点在 runtime | [`runtime::..audit`](#runtime--syncstore-契约参考实现) |
| pool | `pool`（默认） | `PoolBase` 管理组合件 + `ThreadPool` 动态线程池 + `ObjectPool` 通用对象池 + 资源上限四问（cap 覆盖/满容量/超配/读数口径） | [`pool`](#pool--poolbase--threadpool--objectpool) |
| pooled_thread_pool | `pool` | `ObjectPool` × `ThreadPool` 互喂组合件（借空降级永不丢任务 + 可选 CallerRuns 档） | [`pool`](#pool--poolbase--threadpool--objectpool) |
| objpool | `pool` | `ObjectPool` 通用对象池：池化**有状态**对象（reset 钩子/有界降级/分片槽位） | [`pool`](#pool--poolbase--threadpool--objectpool) |
| memgov | `memgov`（pool 连带） | 计数分配器/有界注册表/泄漏断言 + `MemoryPool` 特化 + `ByteBudget`（仅 idle 常驻字节）+ 资源上限四问 | [`memgov`](#memgov--内存治理) |
| text | 常驻 | UTF-8 解码/字符截断/case 转换/编辑距离 | [`text`](#text--文本处理) |
| backoff | 常驻 | 确定性线性退避计算 | [`backoff`](#backoff--确定性退避) |
| retry | 常驻 | 同步重试编排（政策显式/预算闸/耗尽回灌） | [`retry`](#retry--同步--异步重试编排) |
| paths | 常驻 | 路径归一/相对化/containment + 家目录/XDG 基目录 | [`paths`](#paths--路径归一与基目录) |
| clock | 常驻 | 时长格式化 + RFC 3339 双向（时间源契约在 `skeleton::clock`） | [`clock`](#clock--时间源) |
| scheduler | 常驻 | 同步任务调度器（after/every，tick 确定性内核） | [`scheduler`](#scheduler--同步调度器) |
| shutdown | 常驻 | 跨组件优雅停机编排器 | [`shutdown`](#shutdown--停机编排) |
| ratelimit | 常驻 | 令牌桶限流（突发+恒速回填） | [`ratelimit`](#ratelimit--令牌桶) |
| cache | 常驻 | LRU+TTL 缓存（O(1) arena 双向链） | [`cache`](#cache--lruttl-缓存) |
| fsx | 常驻 | 文件系统受控子集（walk/copy/rm/tempdir/atomic_write/atomic_write_with） | [`fsx`](#fsx--文件系统受控子集) |
| encode | 常驻 | hex/base64/BOM/UTF-16 编解码 | [`encode`](#encode--编解码) |
| id | 常驻 | UUIDv7 确定性变体时间有序 id | [`id`](#id--时间有序-id) |
| iter | 常驻 | 迭代器扩展精选（itertools 语义子集 5 件） | [`iter`](#iter--迭代器扩展) |
| config | `config-json`/`config-toml` | 配置文件分层装配 + 原子保存 + TOML 翻译（契约在 `skeleton::config`） | [`config`](#config--配置装配) |
| hash | 常驻 | 冻结稳定摘要（FNV-1a 64 / XXH64） | [`hash`](#hash--稳定摘要) |
| json | `json`（std-ext 侧门控） | JSON 双模解码（RFC 8259 严格 / 注释容忍）+ 64MiB 输入上限 | [`json`](#json--json-双模解码) |
| fx | `tokio` | `FxScope` 异步并发托管（唯一合法 spawn 口） | [`fx`](#fx--异步并发托管) |
| journal | `journal` | `JsonlJournal`：JSONL 追加式真相源 | [`journal`](#journal--追加式账本) |
| journal-protocol | 常驻（契约） | JournalPort 协议扩展：有界恢复批游标 + 机器可判定耐久档 + 快照串行前缀不变量 + 统一事务协议（#282） | [`journal_restore`](#skeleton--journalport-协议扩展g06) |
| testing | `testing` | `TestStore`/`ScriptedRuntime` + 解析面 mock | [`testing`](#testing--测试替身) |
| log | `log`（含 `log-fs`） | `logx`：门面绑定（init 系/双 sink）；`log-fs` 单开=密钥掩码/路径解析/文件落盘 | [`logx`](#logx--日志门面) |
| tracing | `tracing` | `tracingx`：审计事件流 → tracing 桥 | [`tracingx`](#tracingx--tracing-桥) |
| compose | `compose` | `combine`/`combine!` 父子分片组合器 | [`compose`](#compose--父子分片组合器) |
| compose_mut | `compose` | opt-in 原地 reduce（`FragmentMut`/`combine_mut`/`transactional_reduce`，ADR 0012） | [`compose`](#compose--父子分片组合器) |
| view | `view` | `ViewBridge` 语言无关视图桥（投影/意图/双编码矩阵/水位/未知标签跳过） | [`view`](#view--语言无关视图桥) |
| log-embed | `log-embed` | 九域 55 埋点规范（target/级别/字段纪律） | [`log-embed`](#log-embed--埋点规范) |
| log-embed-all | tracing | 跨层 umbrella：同时启用本 crate 与 udf-std-ext 的 log-embed（一键完整跨层事件面；两 crate 默认独立隔离） | [`log-embed`](#log-embed--埋点规范) |

---

## skeleton — Reducer 输出事务协议与纯度契约（G01，issue#278）

**feature**：无（skeleton 契约层零门）。**来源**：issue#278（票面 7 条冻结要求 + DAR 合并稿，口径对照 `skeleton-infra/src/runtime.rs` 排空环 staged/pending 两段式核验同构）。

### 每次迁移的事务边界（跨 Store 必须兑现；产生面 × 提交/排空面同一语义）

1. 每次 reducer 调用持有**独享 staging buffer**（入口清零、本段上限重设）；调用期间其中内容不得被解释器或外部观察为 committed。
2. reducer **正常返回后**，Store 才进行预算/验证裁决（ADR-0011 溢出标志读侧）。
3. 预算拒绝**全有或全无**：不发布 next_state、不转发该段任何效果（含已写入 staged 的前 k 条）、拒绝经实现方显形面（计数/审计）留痕。
4. 正常成功必须整段提交：next_state 与完整 effect segment 同拍生效；提交点先于状态发布（参考实现口径）。
5. reducer panic：本次 staging 整段作废、next_state 不发布；panic 传播到 dispatch 调用点或转为实现方声明的结构化失败——fail-visible，禁静默吞。
6. 更早 action 已提交、尚待转发的效果后缀**不因当前拍 panic 被清空**；已转发前缀不重放，后缀按 FIFO 续转。
7. 本条是 Store 对 Reducer 输出的**消费协议**；EffectRuntime 执行/异步完成语义归 G03/G34，不混入本条。

与 G05/G32 交叉一致性：G05（Store trait）承载 1-7 的规范位；G32（SyncStore）已按同口径实现（runtime.rs `Reduced::BudgetRejected`/`Panicked` 两分支即 3/5 的实现形态）；conformance fixture 以第三方视角复刻同协议并验证可实现（`skeleton/tests/g01_reducer_transaction.rs`）。

### `State: Clone` 约束依据（调用点审计，2026-12-17 main HEAD 7e7e71e）

| 类别 | 位置 | 性质 |
|---|---|---|
| 真实 State::clone | compose.rs:557/:602/:746/:761 | route-miss 返回旧态 + 子件 reduce 前构造 owned 副本（G51 combine 路径，4 处） |
| 真实 State::clone | compose_mut.rs:65 | 每装配点一次工作副本（G51 combine_mut） |
| 仅 bound 传播 | lib.rs:118/:150/:1228、sink.rs:198、skeleton-infra 全部 `S: Clone + Send + Sync` impl 头 | DispatchReceipt/snapshot/journal/Notify 均零 S::clone（#160 落位路径复核成立） |
| Arc::clone 冒名 | skeleton-infra/view.rs:544（CellState.current） | 内部 memoization 句柄，非 State |
| 测试/示例自需 | 各 tests/examples derive | 不构成根契约必要性证据 |

**裁决 A′（保留根约束 + 局部化评估归实现票）**：Clone 在 G51 组合路径有 4+1 处**不可替代**的真实调用点（Fragment 语义 = 持旧态引用产出新态，组合器必须有 owned 副本手段；compose_mut 的工作副本同理）。方案 B（根契约去 Clone、组合路径局部加 bound）技术上可行（真实调用点集中在 compose 域，其余全仓零调用），但属公开 API/semver 变更，需同步 G05/G32/G51/G52 bound 面 + 非 Clone State 外部 consumer fixture 全链路验证——按票面「本票设计完成前不要求实现方动 trait」，列为后续实现票的可选项，不在本契约落任何 API 变更。方案 C（CloneStrategy 抽象）继续否决：B 未被证明无法保留组合能力前不增抽象。

### `initial` 确定性与 Restore 调用矩阵

`initial` 必须在**固定 reducer 配置**下确定、无副作用：不读时钟/随机/环境变量/全局可变状态；动态配置由调用方在 reducer 构造时显式注入，禁止 initial 隐式读取外部环境。装配矩阵：`Restore::Empty` ⇒ 恰调 initial 一次、零 apply；`Restore::FromInitial` ⇒ 恰调一次、自此全量重放；`Restore::FromSnapshot` ⇒ **零调**（快照直取）；重放经 store 逐条 dispatch，**不逐条重建 initial**。矩阵测试：`skeleton/tests/g01_reducer_transaction.rs::conformance_restore_matrix_initial_call_counts`。

### 纯度规则保证级别（#136 口径收敛）

- **API 形状保证**：框架不经 reducer 参数暴露 IO/运行时能力（trait 签名即边界）。
- **Op=Infallible**：不能用框架效果词汇描述效果；不等于实现方不能直接 IO。
- **纯度/确定性/State 不可变**：采用方契约与架构纪律，非编译器沙箱（`Clone + Send` 不排除内部可变性）。
- **护栏**：项目内 lint/静态扫描为部分护栏（`skeleton::lint` 面），不得宣称完整证明第三方实现纯度。

不引入 unsafe sandbox / 通用 effect-system crate / IO handle 进 Reducer。

## skeleton — 效果解释器契约（G03 冻结稿，issue#280）

**feature**：无（skeleton 契约层零门）。**来源**：issue#280。解释器契约真身 = `skeleton::EffectRuntime`/`NoFx`/`Effect`（crate 根）。

### P1-A 解释器输入收窄（DAR G03-D1 方案 B 冻结稿，实现票落地前未生效）

新增窄类型（词表 closed，不加 `#[non_exhaustive]`——解释器可见种类演进 = 加变体 + 同步改 `EffectKind`，该机制已存在）：

```rust
pub enum InterpretableEffect<A, Op> {
    Run { id: EffectId, op: Op },
    Cancel { id: EffectId },
}
```

- `EffectRuntime::run(&mut self, effect: InterpretableEffect<A, Op>, back: &ActionSender<A>)`——Emit 在类型层不可传入。
- `NoFx: EffectRuntime<A, Infallible>` 同步收窄（`Infallible` 下 `Run` 不可构造，仅 `Cancel` 可达——现状文档口径不变）。
- Store 在**唯一转发点**分流：`Effect::Emit(a)` 直接回灌入队；`Run/Cancel` 转换为 `InterpretableEffect` 交解释器（现有 `SyncStore::forward_effects` 分流序不变，只改交接类型）。
- `From<Effect<A,Op>>` 不提供——转换必须发生在 Store 分流点显式 match，禁止全量转换入口让 Emit 重新溜进窄类型。

semver / 交叉评审要点：`udf-skeleton` 0.1.0 未发布，签名变更属 pre-release 演进（已发布则 breaking）；影响面 = 自定义 `EffectRuntime` 实现方（match 从 3 变体变 2 变体，编译期可见，迁移机械）。与 G02（#279 EffectWriter 能力边界）对齐点：writer 管写侧 staging 面（G01），本类型管读侧解释器交接面——两者正交，不共享类型；G02 冻结时若引入受限 writer，不得复用/扩展 `InterpretableEffect`（防第二套机制）。与 G34：`Run { id, op }` 字段形状即托管准入的交接载荷，无变更。compile-fail fixture 拟形（实现票落地时进 `InterpretableEffect` 文档 doctest）：`rt.run(Effect::<u8, u8>::Emit(7), &back)` 必须编译期不匹配（Emit 变体在参数类型中不存在）；配套正向 doctest——`Run/Cancel` 构造窄类型照常编译。Store 侧回归探针复用 `skeleton/tests/g03_interpreter_effects.rs` 的 `Seen::EmitViolation` 观测面。

### P1-B run 交接语义（冻结稿）

- **run 正常返回 = 解释器已接管该效果的处置责任**：同步档 = 本次同步解释已在排空环内完成；托管档 = 工作已进入适配器的生命周期管理路径。unit 返回签名下**核心不得从返回值推断异步准入成败**；需要核心直接感知 handoff 失败 = typed outcome 演进，须同步重设计 dispatch 失败与外部副作用 indeterminate 语义（票面显式延后）。
- **适配器准入失败（scope closed / 容量满 / 无 runtime）不得静默忽略**：必须进入适配器**自己的结构化错误/计数/审计面**（可观察读侧）；不得伪装已接管，不得静默 drop，不得谎称「未执行」。核心**不自动重试**。
- **run panic**：at-most-once attempt，外部结果 indeterminate（不承诺未执行/已执行）；已成功转发前缀不重放，已提交未转发后缀按 FIFO 续转（G32 面兑现，fixture 双向钉住）。
- 同步档采用条件不变：有界、非阻塞、无外部等待；阻塞 run = 阻塞整个排空环。

Fixture 可执行形态：`skeleton/tests/g03_interpreter_effects.rs`（`FxRuntime` `admit=false` 建模三类准入拒绝的公共形状：拒绝 → 结构化计数 +1、未执行、dispatch 正常收口、后续拍不受影响）。

---

## runtime — SyncStore 契约参考实现

**feature**：`runtime`（默认）。**依赖面**：仅 `skeleton` 契约 crate（std-only，域面零三方——crate 树见 [§零依赖口径](#零依赖口径)）。

`SyncStore<S, A, Op = Infallible>` 兑现 `skeleton::Store` 契约：单写者队列 + 同步排空环（**dispatch 返回 = 本 action 的完成边界**——状态提交 → 效果转发 → 通知返回，且其全部**因果后代**终局；并发生产者下队列可能仍非空，同序 action 序列恒同终态）+ CoW 快照广播 + 停机闸 + 回灌深度预算 + **有界准入**（issue#38）+ **dispatch 回执**（issue#40）。`Op` 缺省 `Infallible` → `Effect::Run` 不可构造，零效果程序编译期证明无副作用（配 `skeleton::NoFx`）。

> **`Deferred` 例外（issue#57）**：void `dispatch` 的「完成边界」**不**证明**完整因果完成**——若某个因果后代被回灌深度预算**停放（deferred）**，`dispatch` 仍正常返回，但该子树并未完成。需要知道「完成 / 停放 / 容量拒收」用 `dispatch_with_receipt(action) -> Result<DispatchReceipt, AdmissionOutcome>`：`wait()` 返回 `DispatchOutcome::{Completed, Deferred{retained}, CapacityRejected{retained, rejected}, Failed}`。停放记录用 `resume_deferred(limit)` 显式恢复（#49）；恢复出的工作拿**独立续接收据**，**不改写**原根的 `Deferred` 终局。⚠️ 该可等待面**禁止在排空回调内等待**（自死锁，代码侧有 fail-visible 断言）。
>
> **`limit` 语义与有界搬运（G32-D11）**：`resume_deferred(limit)` 的 `limit` 限制的是**本次恢复的 root 记录条数**（不是 total 工作量/时间预算：每条记录仍各耗其因果子树预算、回调时长无界）；搬运按有界块（64 条/锁窗）分窗完成，窗间复检闭门——块间 close 可插入，`resumed` 只计实际搬入数。批量等待者归还权由 RAII 收口：任何 unwind 退出点剩余条目已终局 ⇒ 回池、未终局 ⇒ 拒绝回池（安全弃权），账本不泄漏（G32-D7）。
>
> 契约层加法终局面：G05 已把该结局标准化为 `skeleton::dispatch_outcome::DispatchOutcomeStore`（泛型消费者不再依赖本节 `SyncStore` 私有词形；词形映射：`Completed`→`Committed`、`Deferred`/`CapacityRejected`→`Deferred(DeferredReceipt)`、`BudgetRejected`→`Rejected(Budget)`、`Closed`→`Closed`）。

> **宿主意务（跨线程阻塞）**：外部 `dispatch` **阻塞**至自己的完成边界，而 drain 回调（`EffectRuntime::run`、订阅回调）**运行在排空环内**。宿主若在 drain 回调里 `join` 一个**用阻塞式 `dispatch` 回调同一 store** 的线程 ⇒ **确定性互等死锁**（排空环被 join 卡住，回执只由排空环兑现）。**安全写法**：回调派生的 worker 用**框架提供的** sender（`Store::sender()` 或回调收到的 `back`）的 `dispatch`——**在 drain 回调内该 sender 必处竞争态**（排空权在排空线程）⇒ **纯准入、不等回执**（返回 `true` 只表示**被接受**，不表示已完成）⇒ 回调可以 join 该 worker（worker 不等回执，不与排空环互等），排队的 action 在**回调返回后**按 FIFO 处理。若 worker 确实需要该 action 的**完成结果**才能返回，则它**不得**被跑在同一 store 排空环上的回调同步 join。**自建** sender（`ActionSender::new`）的语义由实现方决定，**不可假定**框架提供的 sender 的任一条路径语义。框架**无法**检测宿主侧的跨线程 join ⇒ **不提供**框架侧防护或超时（义务与规避路径在宿主侧）。可编译示例见 `skeleton_infra::runtime::SyncStore::new` 的文档示例；正向回归场景见 `skeleton-infra/tests/dispatch_receipts.rs`；负向复现（六场景矩阵）见 `verify/2026-11-20-residual-join-risk/`（本地留存、未入库）。
>
> **框架提供的 sender 的语义是条件性的（两条路径，`bool` 无二义）**：**竞争态**（调用瞬间已有在任排空者）= **纯准入**——框架**只保证**该 action 已入队、**不等**它的完成边界；**返回瞬间该 action 是否已被 reduce，框架不作任何保证**（取决于在任排空者的推进速度：可能尚未被 reduce，也可能已被 reduce 甚至已完成）⇒ 下游**不得**据「竞争态」推断「此刻读状态仍是旧值」。**静默态**（调用瞬间无在任排空者）= 该线程**夺得排空权并同步排空至 idle** ⇒ 返回时该 action **已被 reduce、其完成边界必然已达成**（此路径**强于** `Store::dispatch` 的 per-action 完成边界契约——后者**不**承诺队列为空）。**返回的 `bool` 只承载准入结果**（被 store 接受/已入队 = `true`，被拒 = `false`），**不承载完成状态**：竞争态下是否已被 reduce、静默态下是否已达成完成边界，均**不可**由 `bool` 推断。机械闸（两态各一断言，确定性握手 + 有界超时）：`skeleton-infra/tests/drain_regressions.rs::framework_sender_admission_is_conditional_on_drain_state`；**反向闸**（钉住「不保证」而非「恒未 reduce」——竞争态下该 action 最终被 reduce 且**恰好一次**，**刻意不断言**「返回瞬间是否已被 reduce」）：`skeleton-infra/tests/drain_regressions.rs::competitive_state_does_not_guarantee_reduction_timing`。

### 类型与签名

```rust
pub struct SyncStore<S, A, Op = Infallible> { /* Arc 内脏 */ }

impl SyncStore<S, A, Op>
where S: Clone + Send + Sync + 'static, A: Send + 'static, Op: Send + 'static
{
    pub fn new(
        root: impl Reducer<State = S, Action = A, Op = Op> + Send + Sync + 'static,
        fx: impl EffectRuntime<A, Op> + Send + 'static,
    ) -> Self;

    pub fn restore_from(
        root: impl Reducer<State = S, Action = A, Op = Op> + Send + Sync + 'static,
        fx: impl EffectRuntime<A, Op> + Send + 'static,
        restore: Restore<A, S>,
    ) -> Self;

    pub fn subscribe_local(&self, f: impl FnMut(&S) + 'static) -> LocalSubscription;
    pub fn subscriber_count(&self) -> usize;
    pub fn rejected_after_close(&self) -> u64;
    pub fn pending_actions(&self) -> usize;
    pub fn subscriber_panics(&self) -> u64;
    pub fn subscriber_panic_last_cause(&self) -> Option<String>;
    /// 宿主显式 opt-in 成因摘要脱敏/留存（G32-D13，语义见下方块）；`None` = 关闭原文留存。
    pub fn set_subscriber_panic_redactor(&self, redactor: Option<SubscriberPanicRedactor>);
    pub fn subscriptions_after_close(&self) -> u64;
    pub fn local_missed_notifications(&self) -> u64;
    pub fn audit_preempted(&self) -> u64;
    /// issue#62：**仅 opt-in 且视界完整、无驱逐**时才计数的精确 miss；默认关闭恒 0，
    /// 驱逐/饱和后停止增长（语义显式化，不静默改义）。
    pub fn cancel_unknown_id(&self) -> u64;
    pub fn runtime_panic_count(&self) -> u64;
    pub fn reducer_panic_count(&self) -> u64;
    pub fn feedback_budget_exceeded(&self) -> u64;

    // ── issue#62：历史 Run-ID 诊断（默认关闭，窄口径 opt-in）─────────────
    pub const DEFAULT_RUN_ID_TRACKING_CAPACITY: usize;   // 数值已拍板 keep current（2026-11-23），正典见本文件资源表决定记录
    /// 启用有界最近 ID 集 + 三态分类（`&mut self`：构造期/装配期一次性设置）。
    /// 关闭路径零 per-Run 锁与分配（门闸前仅一次 `OnceLock` load）。
    pub fn enable_run_id_diagnostics(&mut self, capacity: usize);
    /// 三态：`Known` / `DefinitelyUnknown`（仅视界内）/ `NotTracked`（未启用/饱和/已驱逐）。
    pub fn classify_run_id(&self, id: EffectId) -> RunIdClass;
    pub fn run_id_tracked_count(&self) -> usize;
    pub fn run_id_tracking_capacity(&self) -> usize;
    pub fn run_id_evicted_count(&self) -> u64;
    pub fn subscribe_events(&self, capacity: usize,
        on_event: impl FnMut(&AuditEvent) + Send + 'static) -> AuditTicket;
    pub fn take_events(&self) -> Vec<AuditEvent>;

    // ── issue#38 有界准入 ─────────────────────────────────────────────
    /// 准入容量上限：**等待被 reduce 的 action 数**（执行中不计入；同栈回灌
    /// 豁免）。满时 `try_dispatch` typed 拒绝、**不阻塞**（阻塞会与回调重入死锁）。
    pub fn set_capacity(&self, cap: usize);
    /// 有界准入判定：`Accepted` / `Full` / `Closed`。
    pub fn try_dispatch(&self, action: A) -> AdmissionOutcome;
    /// 因容量上界被拒的累计次数（闸关拒发不计入）。
    pub fn admission_full_count(&self) -> u64;
}

/// 有界准入结果（issue#38）：`Accepted` = 已入队；`Full` = 容量满（**未入队**，
/// 不部分插入）；`Closed` = 已闭门（**未入队**）。**非** `#[non_exhaustive]`
/// ⇒ 跨 crate 可穷尽 match（漏变体即编译错）。
pub enum AdmissionOutcome {
    Accepted,
    Full,
    Closed,
}

// skeleton::Store trait 兑现面：
//   fn dispatch(&self, action: A);
//   fn snapshot(&self) -> Arc<S>;
//   fn subscribe(&self, f: impl FnMut(&S) + Send + 'static) -> Subscription<S>;
//   fn sender(&self) -> ActionSender<A>;
//   fn close(&self);
//   fn is_closed(&self) -> bool;
```

> **订阅回调 panic 成因摘要（默认脱敏，G32-D13）**：`subscriber_panic_last_cause()` 默认只给静态类别——字符串 payload = `string panic payload (redacted)`，非字符串 payload = `<non-string panic payload>`；payload **原文不落任何存储面**（截断 ≠ 脱敏）。宿主显式 opt-in：`set_subscriber_panic_redactor(Some(f))` 后字符串载荷经 `f` 映射留存，输出 200 字符截断**恒生效**；映射在摘除路径**锁外**执行、自带 panic 边界（映射 panic = 该次回落静态类别 + `(redactor panicked)` 标注，不毒化摘除）。置回 `None` 即关闭原文留存。类型别名 `SubscriberPanicRedactor = Arc<dyn Fn(&str) -> String + Send + Sync>`（`skeleton_infra::runtime` 导出）。跨线程订阅、本地订阅、异步投递口三条摘除路径同一纪律。

装配点：`root` 是**根** Reducer（`initial()` 产出完整根状态）；`fx` 是效果解释器（核心只转发，永不解释）。`combine` 产物是状态分片不是根——分片作根即 E0277 编译期拒绝（`Fragment` ≠ `Reducer`，错误信息经 `on_unimplemented` 自带修复指引）。界不对称（有意）：根 Reducer 要 `Send + Sync`，解释器只要求 `Send`（锁后独占访问，多要 Sync 是白缴的税）。

`restore_from` 播种语义：`Restore::Empty` = `initial()` 零 apply（即 `new`）；`FromInitial(actions)` = 自 initial 起步全量 dispatch 重放；`FromSnapshot(state, actions)` = **快照态直入（不经 initial）**+增量重放。重放走 `dispatch` 而非裸 reduce 是契约：`Effect::Emit` 回灌等派生动作由排空环再生，终态与 live 收敛。

### 闭门后的入口对照（停机闸）

| 入口 | 闭门后行为 | fail-visible 面 |
|---|---|---|
| `dispatch` | 恒 no-op（签名不引入 Err） | 计入 `rejected_after_close` |
| `ActionSender::dispatch` | 返回 `false`（`#[must_use]` 兜底） | 同一计数 |
| `subscribe` / `subscribe_local` | 照常登记、票据照常注销，但永无触发——通知静默（已知取舍；需要显式拒绝面时用 `try_subscribe`，闭门后返回 `Err(StoreClosed)`） | 计入 `subscriptions_after_close`；`subscriber_count` 可交叉查证 |

**停机等待（#64）**：`close()` 是 **best-effort**——静默态（本调用夺得排空租约）同步排至 idle；**竞争态**（他线程已持租约）只完成交接即返，返回时排空可能仍在进行。要「等静止」用 `close_wait()` / `close_wait_timeout(d)`，结果 `Drained` / `TimedOutStillRunning` / `Reentrant`（同栈重入不自等）。谓词 = 租约释放 + 活跃队列空，**不计 deferred 停放记录**（#49 口径）；timeout 只界等待、不取消同步 reducer。**有限超时恒有限**（#122）：deadline 算术溢出时饱和到可表示的最远截止，不退化成无界等待。宿主要真屏障（flush/drop 依赖前）用此等待面，勿依赖 `close()` 的返回时机。

**timeout 与同步执行的边界（G32-D8）**：timeout 只约束 `Condvar` 被动等待——本调用若夺得排空租约，会在**本线程**同步执行 reducer / 效果转发 / 订阅回调，用户 callback 不可中断，实际耗时可超 `timeout`（需要硬 wall-clock 上限的宿主自行以独立线程包本方法并以有界 join 兜底）。**`Drained` 的语义（G32-D10）**：只表示 **active queue quiescent**——`deferred_actions()` 可非零；闭门后 `resume_deferred` 拒绝恢复（`resumed == 0`），停放 payload 随 store 生命周期消亡、`CloseReport` 只给计数、不提供 payload 恢复。

**完成账本的复用边界（#84）**：账本进复用池**只在终局发布（`root_done && outstanding == 0`）且指定 owner 让渡之后**——非等待型根（`try_dispatch` / `ActionSender::dispatch`）的 owner 是它的**因果链**：`finish_root` / 最后一个 `descendant_done` / `detach_deferred` 三个转移点各尝试一次 claim（恰好一次入池）；等待型根的 owner 是**外部等待者**，它在 `wait()` 克隆并返回 `Outcome` 之后才归还。`Arc<Ledger>` 克隆可随在途后代存活到全部结算；`reset` 只在「终局 + `outstanding == 0` + 已 claim 归还」三不变式下执行（debug 构建断言兜底）。⇒ **不同根的收据记账永不交叉**（此前可提前入池并被 `reset` 擦掉在途后代计数）。

**终态报告与保留后缀（#61）**：`close()` **不是效果 flush**，**不承诺**终态 pending 效果快照。要「闭门 + 等静止 + 一次拿到终态报告」用 `SyncStore::close_wait_with_report(d)`——返回和类型，**只有 `Drained` 携带快照**：`Drained(CloseReport)` / `TimedOutStillRunning` / `Reentrant`（超时与重入**不带快照**，防调用方误当终态；`Reentrant` 时准入**已关**，闭门先于重入判定）。报告四个 population **分列、禁合并成一个 pending 计数**：`queued_actions`（`Drained` 恒 0）、`deferred_actions`（#49 停放记录，**不影响 `Drained` 判定**）、`pending_effects`（已提交未转发的效果后缀：总条数 + 段级身份 `origin_action_seq` / `next_effect_index` / 条数）、`interrupted_effect`（最近一次中断的归属：`dispatch_action_seq` / `origin_action_seq` / `effect_index` / 种类 / `EffectId`，与 #48 词汇同源）。报告**只读**——后缀在报告后**仍被 store 持有**、可重复报告检视；唯一解决面是 `discard_pending_effects()`（显式、返回精确条数与段身份；`None` = 未关闭或未静止，**什么都没丢**）。**close 与 discard 都不跑宿主 `EffectRuntime` 代码**（含 `Effect::Emit`：丢弃不回灌；载荷析构在锁外）。**不做 post-close 转发**：转发需要独立的 drain-to-idle continuation epoch 与回执归属，保留为独立规格；也**不提供** one-effect pop。与 #64 共用同一谓词与同一 Condvar（不复制等待机器），差别只有「闭门先于重入判定」与「`Drained` 后才快照」。

### 订阅双档

- `subscribe`（跨线程档）：回调需 `Send`，槽位 Mutex 串行化；返回 `Subscription<S>`（`#[must_use]`，Drop=注销即时摘表，无「一拍滞后」）。
- `subscribe_local`（单线程档）：回调免 `Send`（可用 Rc/RefCell），只在注册线程触发，免锁免原子量；返回 `LocalSubscription`（`#[must_use]`，`!Send + !Sync`——线程亲和的类型化表达）。同一 dispatch 内通知序：本地订阅先行，跨线程随后（确定性）。
- **登记与闭门同一把门**（#63）：`try_subscribe` 与 `close`（及 `close_wait`）共用一个**订阅门**（每 store 一把小锁，只在登记/闭门**冷路径**取，热 dispatch 路径零开销）⇒ `try_subscribe` 要么**线性化在 close 之前**并登记成功，要么**线性化在 close 之后**并返回 `Err(StoreClosed)`——**不会出现「已登记但 store 已关」**。legacy `subscribe` 语义不变：闭门后**照常登记**并计入 `subscriptions_after_close`（它不是可失败入口）。close 翻转 `closed` 后**放门再排空/回调**（不在持门期间跑用户回调、丢用户闭包或排空队列）。
- **线性化点 = 入口的初始 `closed` 检查**（#159 拍板 = 方案 1，2026-11-26）：`subscribe` / `subscribe_notify` 的线性化点是**调用入口的那次 `closed` 读**（`subscribe` 与 `close` 的翻转同持订阅门 ⇒ 二者互斥；`subscribe_notify` 是纯 Acquire 读，`close` 不等待在途登记、也不取投递口表锁）。于是初始检查**观察到 open** 的调用合法地排在并发 `close` **之前**——即使投递口/回调入表与函数返回都发生在 `close` 返回之后：票据是**惰性**的（闭门后不再有落位拍 ⇒ 永不投递），登记照常生效、票据 Drop 照常注销，且**不计** `subscriptions_after_close`；只有初始检查**观察到 closed** 的调用排在其后并 +1。⇒ **重叠调用的返回顺序可以不同于其线性化序**；`subscriptions_after_close` 的口径固定为「初始检查观察 closed 的笔数」，不是「插入时 store 已闭门的笔数」。机械闸：`skeleton-infra/src/runtime.rs::tests::subscribe_notify_linearizes_at_entry_closed_check`（停靠在「入口检查之后、registry 插入之前」→ `close()` → 放行；变异「插入时再观察 closed」⇒ 红）。

- **审计面同理（#60）**：`AuditTicket` 的 Drop 在**持有审计 mutex 时**完成「摘槽 + `gate=false`」**一次**状态变更；`subscribe_events` 的装槽与开闸也在**同一把 mutex** 内 ⇒ 装槽与闸翻转串行，**陈旧票据绝不会禁用更新的 sink**，被禁的闸也**不会**压制环历史（发射在闸 false 时于环入账前返回）。热发射路径仍是一次 Acquire gate load 即返。#65/#75 的「有效代次内的实时投递竞态」是**另一条**边界，其 FIFO 溢出走独立投递丢弃计数（与 ring 溢出分账）。
- **去活后不再开始新投递/新回调**（#73/#74）：订阅槽持 **atomic alive 标志**（发布前初始化）；票据 Drop 与 panic 摘除**先原子失活**（幂等）再解链 + `subs_version` 递增。异步投递在**收集窗过滤已死槽**并在**每次 publish 前复查 alive**；同步订阅在**每次调用缓存回调前复查 active** ⇒ 缓存快照虽持强 `Arc`，也不能在失活后启动新回调。**窄契约**：通过了最后一次检查的投递/回调视为 **in-flight**，允许在票据 Drop 返回后完成（严格 quiescence 需另立阻塞式协议，本框架不提供）。

### 可观测计数面（fail-visible，对齐 `subscriber_panics` 先例）

| 读数 | 何时的静默面 | 形态 |
|---|---|---|
| `try_subscribe` | 闭门后登记成功但永不触发 | 显式 `Err(StoreClosed)`（旧 `subscribe` 保留，闭门登记仍计入 `subscriptions_after_close`） |
| `local_missed_notifications` | 跨线程 dispatch 时本地订阅零触达 | 累计计数（读侧；命中路径零分支零开销） |
| `audit_preempted` | 审计事件流二次订阅静默覆盖前订 | 累计计数（`subscribe_events` 覆盖旧槽前留痕） |
| `cancel_unknown_id` | `Effect::Cancel` 指向从未发出的 `Run` id | 累计计数，但**语义已显式化（issue#62）**：仅当 opt-in 启用诊断且视界完整、无驱逐时才是精确 miss；**默认关闭恒 0**，饱和/驱逐后**停止增长**（此后未知分类走三态 `NotTracked`，绝不判 `DefinitelyUnknown`）。转发路径不依赖该诊断。 |
| `Combine::route_misses` | `combine` 路由 miss 静默吞 action | 累计计数（分片装配一次持有，读侧无锁无原子量之外成本） |

### Panic 契约

- `S::Clone` **不在框架调用面上**（#160）：状态落位发布的是 `next_val` 本身——唯一持有走原地写（`Arc::get_mut` + `mem::replace`），共享态换一次分配（`Arc::new(next_val)`）。框架任何路径都不克隆旧状态 ⇒「用户在 state 锁内 clone」的重入/阻塞/panic 三类风险**不存在**；分配 profile 与旧 CoW 实现逐情形一致。
- reducer panic 不报废实例：计数（`reducer_panic_count`）+审计现场（`AuditEventKind::ReducerInterrupted`）后原样重抛；action 已出队随栈展开丢失，状态不前进。
- 解释器 panic 不报废实例：panic 原样从 `dispatch` 上浮（fail-visible），毒锁在下一次效果转发时恢复 + 计数（`runtime_panic_count`）——读数口径与首轮 panic 的细节见下文「effect 执行两档」节。
- 订阅回调 panic：fail-closed 摘除 + `subscriber_panics` 计数 + `subscriber_panic_last_cause` 成因摘要（**默认脱敏**：只存静态类别，原文不落存储面；opt-in redactor 见「类型与签名」后的语义块，G32-D13）。
- **`A::Drop`（action 载荷）在展开清理期必被调用（#66）**：排空环 panic 时 `DrainGuard` 与 `SyncStore` 自身的析构都按值丢弃残留载荷 ⇒ 该 `Drop` **必须 panic-free**（二次 panic = abort）且**不得重入同一 store**（排空旗已放，重入会夺得新租约并在展开栈上跑排空环）；只读面（`snapshot` / `pending_actions` / `subscriber_count`）安全。正常运行期 `A` 析构同样在所有内部锁之外，**无**额外 panic-free 要求。正文见 `skeleton::Store` 语义契约 7 与 `SyncStore`「Action 析构义务」，回归见 `tests/drop_contract_unwind.rs`；宿主违规边界（必须 panic-free 且不得重入同 Store）的负向 subprocess 证明见 `tests/g32_drop_contract_subprocess.rs`（违规 = abort，G32-D14）。

### 回灌深度预算

`FEEDBACK_DEPTH_BUDGET = 64`：单任排空内连续回灌链深度超限即停排 + `feedback_budget_exceeded` 计数；**触发点回灌 action 被脱钩停放（deferred）——主队列继续处理其他工作，停放记录保留其来源身份**，等宿主显式恢复（`resume_deferred(limit)`，#49）或以 `DispatchOutcome::Deferred` 形式如实上报——非 panic 非静默，**不是**「退回队尾自动重放」。预算按 dispatch 调用栈深度统一计数（TLS 在途深度，back 通道不绕预算）。时间线现场 = `AuditEventKind::FeedbackBudgetExceeded`。

### effect 执行两档（同步档 / 托管档）

蓝图 §11 项 6：ADR 0008 在**通知面**落地了「两档并存 + 同一语义契约」，同一模式在**效果执行面**沿用——不强迫一档替掉另一档，也不新增第二个入口。

**现状（源码坐标按符号名定位——行号随重构漂移，不记行号）**：转发环在排空环内、`dispatch` 调用栈上**同步**调用解释器——`runtime.rs`（`drain_owned` 循环体内的 `forward_effects` 调用点）→ `runtime.rs`（`forward_effects`）→ `runtime.rs`（`forward_effects` 内的 `runtime.run(effect, &inner.back)`）；`Effect::Emit` 不经解释器直接回灌入队（`runtime.rs` 的 `forward_effects` 内 `Effect::Emit` 臂）。异步**不在核心内**：托管由 `fx::FxScope::spawn_tracked`（`fx.rs`）提供，解释器实现方在 `run` 里 spawn 并把 `back` 句柄 move 进任务。

| 档 | 谁执行 | 适用条件 | 失败/取消可观察面 |
|---|---|---|---|
| **同步档**（内联） | 排空环转发段，在 `dispatch` 调用方线程内联执行 | 有界、非阻塞、不等待外部完成的工作；**禁 `await`、禁阻塞 IO**（内联耗时直接计入 dispatch 延迟，并阻塞整个状态机） | 解释器 `run` panic：`catch_unwind` 只观察不吞（审计 `EffectInterrupted`，`runtime.rs` 的 `forward_effects`）后 `resume_unwind`——**panic 原样从 `dispatch` 上浮**（同在 `forward_effects`）。实例不报废：毒锁在下一次效果转发时 `into_inner` 恢复 + `clear_poison` + `runtime_panic_count` +1（`runtime.rs` 的 `forward_effects` 取 runtime 锁处）；读数口径 = **毒位被观察到时才计**（`SyncStore::runtime_panic_count`），首轮 panic 后不再产效果则读 0。panic 的那条效果随转发丢弃、不再重投（重投会恒 panic 死循环）；同批未转发的效果原地留缓冲，由下一任排空续转（`runtime.rs` 的 `forward_effects` 逐条 `pop_front` 摘除形）。 |
| **托管档**（异步） | `FxScope` 生命周期集内的 tokio 任务 | IO / 长任务 / 需与核心解耦的等待 | 完成/失败/取消经 `Spawned::join` → `TaskError::{Cancelled, Panicked, TimedOut}`（`fx.rs` 的 `Spawned::join` / `Spawned::join_timeout`）与停机排空报告（`fx.rs` 的 `ShutdownReport`）分桶可见：`completed` / `cancelled` / `panicked` / `failed`（+`errors` 逐条）/ `still_running` 终局桶互斥穷尽，`timed_out` 是与终局桶正交的截止事件计数。句柄被丢也不丢载荷：panic 消息进生命周期集，`join` 与停机排空双重可见（诊断面非 exactly-once）。 |

**边界规则（四条，两档共用）**：

1. **核心永不阻塞等待异步完成**（蓝图 §3 原句）：`run` 是同步 trait 方法（`skeleton/src/lib.rs` 的 `EffectRuntime::run`），排空环调用它时既不 `await` 也没有「等句柄」路径——托管档的 `run` 只 `spawn_tracked` 入集（`fx.rs` 的 `FxScope::spawn_tracked`；闸关返回 `Err(ScopeClosed)`，见 `FxScope::admit_gate`，fail-closed 禁静默丢弃 future）后立即返回。**`dispatch` 返回 ≠ 效果完成**：这是托管档的文档化时序，不是缺陷。
2. **异步结果回灌必须经 `ActionSender`**（显式消息边界）：任务完成后调 `back.dispatch(action)` 把结果变成普通 action 重入队列，状态仍只由 reducer 推进。跨线程回灌不是 dispatch 调用栈的一部分（按外部流量计，`reentrant_context` 判定见 `runtime.rs` 的 `admission_context`、深度归零见 `runtime.rs` 的 `record_depth`）——**跨线程回灌环的环防护责任在解释器/宿主自身**（契约注见 `skeleton::EffectRuntime`「回灌环责任边界」）。闭门后回灌显式返回 `false`（不静默）。
3. **同步档内禁 `await`/禁阻塞 IO**：`run` 在排空环内、持排空权执行，阻塞它 = 阻塞整个状态机（后续 action 与回灌链全部排队）。需要等待就换托管档，而不是在同步档里「小睡一下」。
4. **禁 join 会回调同一 store 的线程**（跨线程形态，2026-11-20 确定性复现）：`run`（或订阅回调）内 join 一个用**阻塞式** `dispatch` 回调**同一 store** 的线程 ⇒ **确定性互等死锁**——排空环被 join 卡住，而回执只由排空环兑现。规避：派生工作走**框架提供的** sender（`Store::sender()` 或回调收到的 `back`）的 `dispatch`——**回调内该 sender 必处竞争态**（排空权在排空线程）⇒ 纯准入、不等回执（其 `bool` = **被接受**而非完成）——或不 join；同线程重入仅入队不等待（不互等）。**自建** sender（`ActionSender::new`）的语义由实现方决定，**不可假定**框架提供的 sender 的任一条路径语义。**框架侧无防护**（无法检测宿主侧的跨线程 join）⇒ 义务与规避路径都在宿主侧。复现工程与场景矩阵：`verify/2026-11-20-residual-join-risk/`（本地留存、未入库）（6 场景：3 死锁 / 3 不死锁）。

**与 ADR 0008 的承继关系**（同一「两档并存 + 同一语义」在两个面上的对照）：

| 语义位 | 通知面（ADR 0008，已实现） | 效果执行面（本节） |
|---|---|---|
| 同步档 | `subscribe` / `subscribe_local`：回调在 dispatch 线程内联执行 | 内联 `run`：在排空环转发段执行（`runtime.rs` 的 `drain_owned` 内 `forward_effects` 调用点 → `forward_effects` 内 `runtime.run(effect, &inner.back)`） |
| 异步档 | `NotifySink::publish`：O(1) 版本投递，重活移出环（`skeleton/src/notify.rs:62`） | `FxScope::spawn_tracked`：工作移出环，结果经 `ActionSender` 回灌（`fx.rs` 的 `FxScope::spawn_tracked`） |
| 载荷/契约 | 单调版本号（状态化），消费侧按需拉快照 | 仍是 `Action`（纯 reducer 推进状态） |
| 不救另一档 | 慢同步订阅者的耗时照常计入 dispatch | 同步档 `run` 的耗时照常计入 dispatch |
| 失败可见 | 投递口 panic = 捕获 + 摘除 + 计数 | 解释器 panic 上浮 + 计数；托管任务失败进 `TaskError` / `ShutdownReport` |
| 关闭语义 | 闭门后登记照常、永不触发（计数显形） | 闭门后 spawn = `Err(ScopeClosed)`；回灌返回 `false`（计数显形） |

行为面：`tests/effect_two_tier.rs`（两档各自时序 + 失败面 + 终态一致，5 条）。**无统一入口**（评估结论）：两档不是两个 API，而是同一个 `EffectRuntime` 契约的两种实现形态；造统一入口会逼核心替解释器选执行器，违反蓝图 §6「Do not add a new executor abstraction that silently moves arbitrary work between sync and async contexts」。

### audit — 审计事件值面

```rust
pub struct AuditEvent { pub seq: u64, pub kind: AuditEventKind }

pub enum AuditEventKind {
    Enqueued { feedback_depth: u64 },
    Reduced,
    ReducerInterrupted,
    EffectForwarded,
    EffectInterrupted {
        dispatch_action_seq: u64,
        origin_action_seq: u64,
        effect_index: u64,
        effect_kind: skeleton::EffectKind,
        effect_id: Option<skeleton::EffectId>,
    },
    Notified,
    Rejected,
    FeedbackBudgetExceeded,
}

#[must_use = "审计票据被丢弃即立即关闭事件流……"] pub struct AuditTicket { /* Drop = 关流 */ }
```

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuditStreamState {          // 归因快照（一次锁内一致读数；零分配、不消费环）
    pub generation: u64,               // 订阅代次；0 = 代次空间回绕的 fail-closed 世代（该订阅永不激活）
    pub ring_cap: usize,               // 订阅时指定的容量（0 在订阅点规范化为 1）
    pub ring_len: usize,
    pub first_seq: Option<u64>,        // 空环 = None
    pub last_seq: Option<u64>,
    pub ring_overwrites: u64,          // 环溢出覆盖次数（订阅生命周期累计；历史窗丢失精确计数）
    pub seq_exhausted: bool,           // seq 空间耗尽 fail-closed：本 store 审计已停机
}

impl AuditTicket {
    /// Some = 本票据仍是当前订阅；None = 已被替换/Drop（与票据 Drop 同形）。
    pub fn stream_state(&self) -> Option<AuditStreamState>;
}
```

⚠️ **迁移**：`EffectInterrupted` 由单元变体改为结构变体 ⇒ 下游 `match` 该变体的分支须改为**解构形**（`AuditEventKind::EffectInterrupted { .. }`）；原先按**等值比较**该变体的写法（如 `e.kind == AuditEventKind::EffectInterrupted`）须改为 `matches!(e.kind, AuditEventKind::EffectInterrupted { .. })`；**派生 `PartialEq` 的语义随之变化**（该变体现在逐字段比较，不再与自身恒等）。

**`EffectInterrupted` 的五个字段**（GitHub issue#48）：解释器 panic 时被中断的那条效果的**结构化身份**——消费方据此定位「**哪一个**效果处于 indeterminate 态（外部结果不确定）」。

| 字段 | 含义 |
|---|---|
| `dispatch_action_seq` | **本次触发转发、并承接失败回执**的 action 的**入队序号**（store 内单调；**外部准入与 `Effect::Emit` 回灌同在 `queue` 临界区内取号** ⇒ **序号序 = 队列插入序**，出队（执行）序按插入序——issue#158 方案 2 拍板；停放后经 `resume_deferred` 入队的记录保留取号序，不回溯重编号） |
| `origin_action_seq` | **实际产出该效果**的 action 的入队序号——可能**早于** `dispatch_action_seq`（pending 效果跨 action 存活：A 产出的后缀在 A 的转发 panic 后留存，后来由 B 的 dispatch 触发续转并再次 panic ⇒ 来源是 A、触发者是 B） |
| `effect_index` | 该效果在**产出它的 action** 的 reducer 输出序列中的 **0-based** 位置（计数**包含** `Emit`——Emit 也占位）——它定位的是「该 action 产出的**第几条**效果」，与效果种类无关（`EffectId` 在一个 store 内**全局唯一**，见 `skeleton::EffectId` 的唯一性纪律） |
| `effect_kind` | 效果的解释器侧种类（`skeleton::EffectKind`：`Run` / `Cancel`） |
| `effect_id` | 效果的**逻辑句柄**（`Option<skeleton::EffectId>`）——当前 `Run`/`Cancel` 恒 `Some`；未来无句柄的种类为 `None`。⚠️ **语义随种类而变**：`Run` 的 `effect_id` 是**该效果自己的**句柄；`Cancel` 的 `effect_id` 是**被取消目标**的句柄（Cancel 效果自身没有句柄）⇒ 因此 `effect_id` **不可**单独当作「效果身份」用——同一 store 内 `Run(id=N)` 与 `Cancel(id=N)` 会发出**相同**的 `effect_id`；两条指向同一目标的 `Cancel` 效果也会发出**相同**的 `effect_id`（合法时序，非误用）。**唯一标识一个效果的作用域**：在**同一个产出 action 内**，`(effect_kind, effect_id, effect_index)` 三元组唯一标识一个效果；**跨 action** 时唯一标识一个效果的是 **`(origin_action_seq, effect_index)`**（= 哪个 action 产出的第几条）——`effect_index` 是**产出 action 内**的序号，不跨 action 唯一 |

**边界**：⚠️ 两个序号都是**入队序号**，**不是**「dispatch 调用发生的时刻序」——外部调用方看到的是「我这次调用排在队列第几位」，并发下与调用时刻序不同。同一次 action 内两者相等；跨 action 续转时（**未停放路径**）**恒有** `origin < dispatch`，停放 → 恢复路径保留取号序故仍不保证（见下方「已闭合」段）。事件**不携带** `Op` / Action / payload（可能很大、不可 Clone、可能含敏感业务数据）。`Effect::Emit` 不经解释器 ⇒ 不产生本事件。

**已闭合（2026-11-26，issue#158 拍板 = 方案 2：FIFO-correlated sequence）**：此前两条路径的**取号纪律不一致**——外部入队路径在 `queue` 锁内取号，而 `Effect::Emit` 回灌路径在**取锁之前**取号 ⇒ 理论可与并发入队的序号交错。维护者拍板把回灌路的取号**移入 `queue` 临界区**（紧邻后代记账与 `push_back`，锁序 `queue → ledger` 不变、零额外锁）⇒ **序号序 = 队列插入线性化序**，出队（= 执行）序按插入序 ⇒ 未停放路径上跨 action 续转的 `origin_action_seq < dispatch_action_seq` 成立。取证：确定性探针 `skeleton-infra/src/runtime.rs::tests::feedback_seq_follows_queue_insertion_order`（握手编排：回灌停在取号窗口 → 外部准入 → 放行 → 执行外部记录时读主队列里的子代记录；断言取号序 == 队列序），变异「取号挪回锁外」⇒ 红。**边界**：停放后经 `resume_deferred` 入队的记录保留**取号时**的序号（取号早于恢复，不回溯重编号）⇒ 该路径的「插入序 vs 序号序」可相反，跨「停放 → 恢复」的续转仍不保证 `origin < dispatch`；`seq` 是**插入**序，不是「dispatch 调用发生的时刻序」。

**配套公共面（`skeleton` crate）**：

```rust
pub enum EffectKind { Run, Cancel }              // #[non_exhaustive]

impl EffectKind {
    /// 效果的解释器侧身份：`(种类, 逻辑句柄)`；`Emit` ⇒ `None`。
    pub fn of<A, Op>(effect: &Effect<A, Op>) -> Option<(EffectKind, Option<EffectId>)>;
}
```

`EffectKind::of` 是**效果 → (种类, 句柄) 的单一映射点**：匹配在本 crate 内对 `Effect` 词表**穷尽** ⇒ 词表演进（新增效果种类）时编译期强制同步，跨 crate 的下游免于各自补通配语义。

⚠️ **演进约束（已知限制，2026-11-20 第三轮对抗性审计登记）**：`of` 的返回类型是 `Option<(EffectKind, Option<EffectId>)>`——**双层 `Option`**：外层 = 「非解释器可见」（今仅 `Emit`），内层 = 「无逻辑句柄」。`of` 的穷尽匹配保证的是「**覆盖 `Effect` 词表的所有变体**」，**不**保证「所有非 `Emit` 变体都必经解释器」⇒ 若将来新增一个**不经解释器**的效果种类并让 `of` 对它返回 `None`，实现侧那条「非 `Emit` 效果必经解释器」的 `expect` 不变式将**在运行时 panic**（编译器**不会**报错——`of` 的编译期强制同步只强制**改 `of`**，不强制**改成 `Some`**）。⇒ **新增不经解释器的效果种类时，实现侧必须同步处理 `of` 返回 `None` 的分支，不得依赖 `expect`**（类型级解法：拆成 `kind_of` / `handle_of` 两个函数，或给 `Effect` 加「解释器可见」的类型级标记——**本轮只登记，不改实现**）。

**`EffectId` ≠ 投递身份**：`EffectId` 是 reducer/消费者定义的**逻辑效果句柄**（**一个 store 内全局唯一**——见 `skeleton::EffectId` 的唯一性纪律），**不是**框架生成的投递尝试身份。本批**不引入重试**、**不承诺** exactly-once；#45 拍板的 Option D 语义（至多一次调用尝试 · 外部结果不确定 · 不自动重放）**保持不变**，幂等/去重属消费方责任。

**组合面纪律（#163）**：全局唯一靠的是**组合方显式声明命名空间 / 范围**，不是自动的——子件各自计数就会撞；声明与校验见 `skeleton::{EffectNamespace, validate_effect_namespaces}` 与 `combine!` 的 `namespaces:` 臂（§compose）。

生命周期重建协议：记账单位是 **action 而非 dispatch**——一笔 dispatch 主 action 走 `Enqueued(depth) → Reduced → [EffectForwarded* | EffectInterrupted] → Notified?`；Emit 回灌派生的每个动作各走一条同形链交错嵌进主链时间线。`Notified` 仅当拍确有状态快照订阅者收到快照时记录。`seq` 在入环临界区内分配（⇒ 环序 = `seq` 序，并发发射下亦然；issue#65），订阅窗内单调**连续**——历史环视图下 gap/起始游标差异 = 环溢出丢最旧的显式证据（精确次数见 `AuditStreamState::ring_overwrites`）；**实时 callback 视图的 gap 另有成因，见下方「seq gap 归因协议」**。**实时回调是 best-effort 观测面**（不承诺每事件必达，权威历史是环 + `seq`）——词汇与丢弃证据分类见下方「投递语义词汇（订阅面通用）」。默认关闭零开销：未订阅路径 = 每 emit 点一次 gate load 即返。多订阅者间逐字交错顺序不可预推；时间线断言用语义不变量（深度链/节点计数），勿钉逐字全局顺序。

**seq gap 归因协议（G33）**：`seq` 全局单调（store 级计数器，跨订阅窗不重复），但 **seq gap 的归因取决于消费视图**——**历史环视图**（`take_events` / `AuditStreamState`）：订阅窗内相邻 seq 连续，gap/起始游标差异 = 环溢出丢最旧历史事件的显式证据。**实时 callback 视图**：seq gap **还可能**来自 ① 同 store 重入抑制（重入事件只录环不进实时流）② 待投递 FIFO 溢出（`audit_delivery_drops`）③ 代次作废（同计入 delivery_drops）——**callback 观察到 gap 时不得单独解释成 ring overflow**（ring 满丢的是历史侧最旧事件，实时流照常收到它）。**计数分账**：`ring_overwrites` 只表达历史环覆盖；`audit_delivery_drops` 只表达实时 pending FIFO 丢弃/作废；`audit_preempted` 表达订阅替换。实时 callback 是 best-effort 流、**不是 durable stream**。

**订阅语义与生命周期（G33）**：**单槽 replace**——每 store 只有一个当前审计订阅槽；`subscribe_events` 是 replace/preempt（旧票据代次失配即退役，`audit_preempted` 留痕），不是多订阅列表。**不等待在途**：Drop/replace 只阻止旧代次后续回调被启动，**不等待**已进入用户回调的在途派发者；在途回调可在 Drop/replace 返回之后完成，新旧代次 callback 可短暂并发重叠（`FnMut` 只保证同一实例串行，不保证跨代次全局串行）；宿主要静止 unsubscribe 须自建 join/ack。**订阅生命周期历史**：ring 历史与订阅槽同生死——票据 Drop 后 `take_events()` 返回空、`stream_state()` 返回 `None`；重订阅开新环但 store 级 `seq` 继续递增（身份不重置）。**耗尽 fail-closed（禁回绕复用）**：`audit_seq` 越过 `u64::MAX` 即钉死在 `MAX`、置 `seq_exhausted`、落闸（事件静默、可读）；重订阅重开闸仍 fail-closed。代次计数器回绕出的 `generation == 0` 世代永不录环/投递。pending FIFO 上限固定 `AUDIT_PENDING_CAP = 1024`（与 ring cap 是两条独立容量轴；资源契约见 `runtime/audit_emit.rs` 模块文档）。

### 投递语义词汇（订阅面通用）

四个订阅面（`SyncStore` 审计实时回调、状态订阅者、异步 `NotifySink`、池域审计流）共用同一套投递语义；词表在此定义一次，各面 rustdoc 引用本节，禁各自改写（口径漂移 = 采用方拿到两套保证）。

| 词 | 定义 |
|---|---|
| **权威历史** | 有界环 + 单调 `seq`（`SyncStore::take_events` / `PoolBase::take_audit_events` 取证面）。**完整性承诺只在历史侧**：环内事件按 `seq` 序可重放，`seq` 空洞 = 环溢出丢最旧的显式证据。 |
| **best-effort 观测面** | 实时回调（live callback）：在 emit 调用方线程内**同步**调用——慢回调拖慢 emit 调用方的时序（已知观测面张力）；并发发射窗内未取得回调权的事件、以及同线程重入的事件只入环不进回调。**不承诺**每事件必达、**不引入** backpressure；要完整性 ⇒ 消费方 drain 权威历史。**适用面**：状态订阅者与异步 `NotifySink` 等**未升级为串行派发**的面；`SyncStore` 审计实时回调与池域审计流**已升级为「串行派发」**（见上条）。 |
| **串行派发（不丢并发事件）** | 实时回调的**增强形态**（池域审计流 #75 / `SyncStore` 审计实时回调 #65 主路线①）：回调有**显式在途状态 + 待投递 FIFO** ⇒ 回调在途期间的并发发射事件**入队而非跳过**，在途者按 `seq` 序在所有内部锁之外补投；FIFO **有界**，溢出丢最旧并计入**独立的投递丢弃计数**（与 ring 溢出分账）；回调 panic 时 **fail-close 本代次**（排队事件不投递给替换订阅）。三条不变：`FnMut` 回调串行 / 禁锁内调用 / 禁同线程递归。**两类抑制分别文档化**：并发投递=入队不丢；**同 store 重入**=只记环、**不进待投递队列**（不递归调用同一回调）。 |
| **deactivation 线性化点** | 去活裁决点 = 摘除路径的 `alive` swap（`false`；票据 Drop 与 panic 摘除共用这一裁决与闸回落）。**该点之后不再准入新投递**（#73/#74 引用本定义）。 |
| **in-flight** | 已通过**最终 alive 检查**的已准入投递。线性化点之前准入的投递**可以完成**（可能在去活后、甚至票据 Drop 返回后仍在执行）⇒ 契约是「去活后无新投递开始，在途可完成」，**不是**静默保证；严格 quiescence（Drop 返回即无回调在跑）需另立阻塞式协议，本框架不提供。 |
| **丢弃证据（互不替代）** | ① **投递丢弃计数**：只数回调投递未发生的次数（观测面自己的账，不留 `seq` 痕迹）；② **ring 溢出**：历史侧丢最旧（容量因）；③ **seq 断裂**：ring 溢出的可观测形态。⇒ 回调漏投**不产生** `seq` 空洞；`seq` 空洞**只证**历史丢失，不证回调丢失；`take_events` 取走（drain）也不留空洞（空环 ≠ 历史丢失）。 |
| **审计序号域终结（`audit_seq_exhausted`）** | 池域审计 `seq` 空间耗尽时 fail-closed 停机的诊断读数（序号域终结因，与背压/投递丢弃/作废因分账）；禁回绕复用序号空间（G15）。 |
| **订阅代次耗尽（`audit_gen_exhausted`）** | 池域订阅代次空间耗尽的诊断读数：新订阅转惰性票据、现役订阅不受影响；代次对账防误杀（G15）。 |

**当前状态（2026-11-23）**：**`SyncStore` 审计实时回调与池域审计流均已升级为「串行派发」**——并发发射事件入队补投（`SyncStore` 侧 #65 主路线① / 池域 #75）、FIFO 有界、**独立的投递丢弃计数**（`SyncStore::audit_delivery_drops()` / `PoolBase::audit_delivery_drops()` / `ObjectPool::audit_delivery_drops()`，与 ring 溢出**分账**）、回调 panic **fail-close 本代次**（排队事件不投递给替换订阅）。权威历史 = 环 + `seq`（`seq` 在入环临界区内分配 ⇒ 环序 = `seq` 序）。状态订阅 / 异步 `NotifySink` 两面**仍为 best-effort 观测面**，其契约与计数以各自 rustdoc 为准，词表统一按本节。

**零分配与 panic 轴的机械锚（#60/#61 证据补强）**：未订阅路径的「一次 gate load、**零分配**」由 `tests/audit_no_subscriber_alloc.rs` 机械锚定（分配器仪器自检 + 冷启动/订阅态三条控制臂 + 弃票后回落 0；「**无锁**」仍为结构保证——分配器观测不到锁）。效果转发中断覆盖**首/中/末**三档（末档 = 中断恰在段末 ⇒ 空壳段被 `summarize_pending` 跳过），并由 `tests/close_report_contract.rs` 直接钉死「**被中断效果绝不重试**」（`close` → `close_wait_with_report` → `discard_pending_effects` 全程宿主 `run` 调用计数恒 == 1）。

**回调内 dispatch 的因果归属（issue#59）**：夺得排空租约的那次调用，在投递**首条 pop 记录**的 `Enqueued` 回调**之前**即建立临时同栈帧（装帧与闸判是**同一次** load ⇒ 不存在「判闸未订阅、随后并发订阅装上、回调却无帧」的窗口）。回调内的同 store dispatch 因此归为该首条记录的**因果后代**——共享其账本、回灌深度 +1、**只入队即返**（不等待外层排空；外层排空环在回调返回后覆盖它）。缺这一帧 = 嵌套 dispatch 被判外部根而 `draining` 已置 ⇒ 调用方在无界账本等待上**等自己 = 确定性死锁**。**因果父 = 正在投递其 `Enqueued` 回调的首条记录**，不一定是夺得排空权的外部调用点（回调先于该记录 reduce 投递，首条记录甚至可能不是调用者的 action）。首条记录自身的深度不因临时帧被重复计（嵌套 dispatch 深度 = 首条记录深度 + 1，环内 `Enqueued` 深度序列 = `[0, 1]`）。本规则**先于** #65 的待投递 FIFO 生效（事件序不变，FIFO 只改并发 emitter 间的补投顺序）。

### 最小示例

```rust
use skeleton::{EffectBuf, Infallible, NoFx, Reducer, Store as _};
use skeleton_infra::runtime::SyncStore;

struct Counter;
impl Reducer for Counter {
    type State = u32;
    type Action = u32;
    type Op = Infallible;
    fn initial(&self) -> u32 { 0 }
    fn reduce(&self, s: &u32, a: u32, _out: &mut EffectBuf<u32, Infallible>) -> u32 { s + a }
}

let store = SyncStore::new(Counter, NoFx);
store.dispatch(2);
store.dispatch(3);
assert_eq!(*store.snapshot(), 5);
store.close(); // 闭门后 dispatch no-op、计入 rejected_after_close
```

### 实测锚（源码 doc 口径）

- dispatch 热路径锚：`examples/dispatch_profile.rs`（end_to_end_dispatch ≤100ns 契约）；订阅态 dispatch 全含 ~142ns / 无订阅 ~77ns（2026-10-16 批 C）。
- `subscribe_events` 未订阅 emit 面：一次 Acquire load，零分配零锁（机制断言，audit 域 doc）。

**锚口径（诚实化）**：上述 ns 级 dispatch 锚**仅在小 State 下成立**——锚的测量对象是状态迁移本身的固定开销，不含状态体量的复制成本。`Arc<State>` 是 CoW 快照：外部持有快照时（强计数 ≥2），状态落位在**共享态**分支换一次分配（`Arc::new(next_val)`）——**不克隆旧值**（#160：`S::clone` 不在框架调用面上），分配次数与旧 `Arc::make_mut` 实现逐情形相同。审计实测（架构审计（本地留存，未入库）F-05，**旧 CoW 实现的克隆成本口径**）：

| 口径 | 实测 |
|---|---|
| 克隆计数（旧实现） | 每 100 次「读快照 + dispatch」= 200 次 State 克隆；每 100 次纯 dispatch = 100 次 |
| 深克隆代价 | 1 MiB State（`Vec<[u64;32]>` × 4096）约 210µs/dispatch（release）——与 ~80ns 锚差约 2600 倍 |
| `Arc` 包裹 State 是否解题 | **不解题**：Arc 包裹与深克隆 State 均为 ~205-210µs/dispatch（比率 1.0x）——reducer 内部照样克隆整个载荷 |

采用方指引：

1. **State 体量**：建议控制在数 KiB 级；大状态用分片 + 自选持久化结构（`compose` 域的父子分片即此路径）。
2. **持有快照的代价**：长期持有 `snapshot()` 不再让后续 dispatch 付整态深克隆（#160），但共享态分支每次仍换一次分配并构造新值——成本是「分配 + 新值」，不再是「整态克隆」（旧实现见上表 F-05 口径）。
3. **`Arc<Inner>` 模式**：把大载荷放进 `Arc<Inner>`、State 只持 Arc 句柄——`S::clone` 退化为 Arc 计数克隆。但**仅此不够**：审计实测「Arc 包裹 State」与深克隆 State 比率 1.0x，因为 reducer 内部仍整体克隆载荷；此模式要真正省下深拷贝，reducer 侧须经 `Arc::make_mut` 之类 CoW 路径只克隆被改动的部分（**该用法本仓未实测**，属采用方侧选择，框架不代为保证）。
4. **`S::clone` 不再被框架调用**（#160）：无需再为框架保证 Clone panic-free；大载荷的优化落在 reducer 侧 CoW（见上一条），框架不给保证。

#### 状态布局建议（issue#53 证据，bench 可复现）

分片（每片独立 `Arc` + reducer 内 `Arc::make_mut` 只改受影响片）**不是**默认答案，是**按条件换收益**的取舍。bench 矩阵：`cargo bench -p udf-skeleton-infra --all-features --bench infra -- state_layout`（三组：`state_layout_update` / `state_layout_update_scope` / `state_layout_retention`）。

| 形状 | 结论（本机读数；同机跨 run 噪声 ±20-40% 属常态） |
|---|---|
| 大状态 + 只改一小块 + 有读者持快照 | 分片大幅占优：1 MiB 选择性更新 `212 µs`（整体）vs `2.30 µs`（16 片），16 MiB `3.28 ms` vs `214 µs` |
| **小状态（≈1 KiB）** | **反例**：分片反而慢 2.0×（16 片）／8.0×（256 片改一片）——逐片 `Arc` 计数压过拷贝本身 |
| **更新要触碰全部分片** | **反例**：1 MiB 全片更新的优势从 90× 塌到 3×（字节工作量相同，分片只多出 16 倍分配事件） |
| 单片分装（同样字节、只多一层 `Arc` + 根 `Vec`） | 与整体态基本持平（213 vs 225 µs）——分片粒度粗到「一片就是全部」只付壳的代价 |
| 留存成本 | 持有一份快照 ⇒ 下一次发布对被改动的那片深拷贝一次：整体态 ≈ 全量（1 MiB ≈ 1,048,624 B/份），16 片选择性 ≈ 1/16（65,752 B/份）；留存**深度**不改每拍工作量，只按份数线性增内存 |

计量口径（读 bench 数据前必读）：分配计数只见**事件**不见 memcpy 字节；单次分配跨过分配器 mmap 阈值（≥1 MiB）后每字节成本跳变（本机 1 MiB ≈ 210 µs vs 64 KiB ≈ 2.3 µs），故跨布局倍数里含**分配器类别效应**，不是纯带宽差。**不要**把上述倍数外推成「分片总是更快」。

可运行示例：`cargo run -p udf-skeleton-infra --example state_layout`（同一逻辑数据的整体 vs 分片布局，用真实深拷贝字节数演示「碰过的片必深拷贝、未碰片与旧快照同址」——输出不含墙钟/分配事件，那两项以 bench 为准）。

---

## skeleton — typed dispatch 结果面（G05）

**feature**：无（skeleton 契约层零门）。**来源**：issue#281（DAR G05 §3/§5 冻结，方案 B）。

基础 `Store::dispatch` 是 void：完成边界、预算停放、资源拒绝在类型层不可见。扩展 trait `DispatchOutcomeStore: Store` 提供加法终局面 `dispatch_outcome(&self, action) -> DispatchOutcome`，基础六方法语义不变、存量实现零迁移（semver minor）。

**终局词表**（`#[non_exhaustive]`，下游 match 必须带通配臂）：

| 变体 | 含义 | 提交状态 |
|---|---|---|
| `Committed` | 完整因果完成：状态已提交、效果段已提交、通知已过声明边界、无停放后代 | 全提交 |
| `Rejected(DispatchRejection)` | 整次转换零提交：`Budget` = 预算保护拒绝（对齐 G01 staging 整段作废 / G02 全有或全无）；`Capacity` = 准入容量拒绝（未入队） | 零提交（state 与 effects 都未变） |
| `Deferred(DeferredReceipt)` | 局部终局：根已提交，停放子树未跑；`retained` = 留存停放数，`unparked` = 被停放容量拒收数（二者分列，禁把「被拒收」混写成「已停放待恢复」） | 根提交、子树未完成 |
| `Closed` | 闭门闸位（与闭门 no-op 同一位面） | 零提交 |

**语义契约六条**：①与 `Store::dispatch` 同一完成边界，只多结局证词；②排空回调内禁调用（自死锁，实现必须 fail-visible panic，与 `DispatchReceipt::wait` 同族纪律）；③拒绝 = 零提交、无部分进展；④Deferred 是局部终局不是成功完成，恢复语义归实现方、无自动重试承诺；⑤解释器失败按基础契约 panic 穿透（`Failed` 不进契约词表——参考实现的 `DispatchOutcome::Failed` 是实现层加宽）；⑥闭门返回 `Closed`。

**不在契约层**：停放子树身份与 resume/discard 操作（归实现方，参考实现 `skeleton_infra::runtime::SyncStore::dispatch_with_receipt` / `resume_deferred`）；trait 因 supertrait `Store` 的 `impl FnMut` subscribe 参数同为非 dyn-safe（取舍一致：无真实需求前不预付装箱）。

**快照/订阅一致性（统一声明，G05-D3）**：订阅回调收到的 `&State` 是**本次已提交 transition 的 next state**（回调与同拍快照共享同一 `Arc`，永见自洽状态）；多生产者并发下，**回调触发次序与各 store 实现的 action 提交次序的关系由实现定义**——本契约不承诺全局通知序 = 全局 action 序；回调内重入 `snapshot()` 合法（读已提交态）；回调 panic/自注销/in-flight 语义归 G04；**effect forwarding 先于 notify 的管线顺序是 SyncStore（G32）的实现顺序，不自动上推为所有 Store 的通用承诺**——自定义 Store 只需满足「通知到达时状态已提交」。

**close 分层（G05-D4）**：基础 `close` 只关准入闸并 best-effort drain——`is_closed() == true` 不代表所有 in-flight dispatch 已结束；`close` 返回不代表效果已解释、不构成 quiescence 证据。需要显式等静止/终态报告的实现（如 `SyncStore::close_wait` / `close_wait_with_report`）属**扩展能力**，其 in-flight 语义由实现文档声明；`Drop` **不得**隐式调用可能阻塞的 close_wait 族。

---

## 资源上限与默认值（决策载体）

跨面资源策略的**唯一正典表**（维护者裁定：表是本仓的决策载体，`#56` 是证据载体、不拥有决策；数值调整只走本表修订）。各面 rustdoc 只写「本面的界语义 + 超界行为」，数值引用本节，**禁各写各的**。

### 统一约定

1. **`0` = 不限（unbounded）**，沿用 `ByteBudget` / `set_capacity` 既有先例；显式 opt-in 才设界。
2. **默认 = 保守可用**：默认值必须让结构相异的第二消费方（#56 Stage B：`validation/consumer-sim/cli-host`）开箱可用，不为了炫技设小界。
3. **超界行为必须属三类之一并写进该面 rustdoc**：拒绝（typed error）· 降级（inline/degrade）· 摘除（fail-closed）——**禁止静默丢**；静默丢必须另有独立丢弃计数（见「丢弃证据（互不替代）」词条）。
4. **界是准入闸（hard cap），不是指标**：指标（borrowed/idle/dropped…）与准入闸分离，禁一个计数兼任两职（#28 教训）。
5. **pre-publication 时钟**：默认值一旦发布即表现层契约——**改大 = 兼容放宽，改小 = 破坏性变更（走 ADR）**。

### 五轴预算模型（池域，#248）

池域的「资源上限」是**五条独立轴**——各轴覆盖群体、满容量行为、读数口径各自成账，**禁合并成一个含混的 `max`**，也禁从一条轴推导另一条（「三轴各自独立，禁互相推导」的 ObjectPool 口径在此推广为五轴正典）：

| 轴 | 覆盖群体 | 载体 | 满容量行为 | 读数 |
|---|---|---|---|---|
| **alive（对象宇宙轴）** | idle + 正常借出的对象数 | `ObjectPool.max`（按片均分）；`SizeClassPool` 逐档 `per_class_max`（聚合宇宙 = 档数 × per_class_max） | 宇宙满 ⇒ 降级直构（`degraded` 计数，对象不入宇宙、归还即释放） | `metrics().core.max` / `core.borrowed` / `core.idle`；水位线可 >1.0（降级件在宇宙外） |
| **idle（留存槽轴）** | 仅 idle 槽位 | `idle_cap`（ObjectPool 按片均分 + 归还迁移；MemoryPool 槽位锁内裁决） | 留存满 ⇒ 丢弃 + `dropped_overflow`（容量因） | `core.idle` / `core.dropped_overflow` |
| **idle-bytes（常驻字节轴）** | **仅 idle 常驻字节**（借出对象不计——`total` 不是进程/借出内存上限） | `ByteBudget`（池私有 / 多池共享 / SizeClass 全档共享，opt-in） | 余额不足 ⇒ 容量因丢弃（`try_take` 原子 check+act，无「认领一半」） | `metrics().idle_bytes` / `byte_budget`；未启用恒 0（**零原子零成本 opt-out**） |
| **in-flight（在途预留轴）** | 工厂创建中的席位（预留先于工厂，issue#100） | MemoryPool `created` 席位账（槽位锁内 check-and-act）；resize 缩容不撤销在途席位 | 预留照常交付；`created` 可短时 > 新 `max`，随归还收敛 | `MemoryPoolMetrics.in_flight`（issue#248 D 显式化；逐面快照口径） |
| **snapshot（读数一致性轴）** | 全部 metrics 读数 | 逐面观测、**非原子复合快照**（并发 `resize` 间隙各面可来自相邻时刻） | 不适用（观测面） | 成对读须在 resize 后静止点取，或调用方外部串行化；诊断不作裁决 |

### 当前策略（基线 = 实现现状；默认值已由维护者拍板 keep current，见下方决定记录）

> **计数口径（G32-D12）**：本表各预算计的都是**记录数 / 工作单元 / 效果条数**，不构成 heap bytes 上限——泛型 `Action`/`Effect` 载荷可含任意大的堆分配；字节治理属对象池 `ByteBudget` 面，不自动覆盖 SyncStore 队列与效果缓冲。

| # | 资源项 | 所在面 | `0` 含义 | **当前基线** | 超界行为 | 逃生口 |
|---|---|---|---|---|---|---|
| 1 | 活跃注册数上限 | `std_ext::scheduler`（#58） | 无界（默认） | `Scheduler::set_capacity(cap)`；默认**无界**（提案 `1024` **未采纳**，见决定记录） | 拒绝：`register` 返回 typed `SchedulerFull`（任务未入堆，不静默丢） | 显式 `set_capacity(n)`；调低到当前活跃数以下不驱逐既有任务 |
| 2 | watchdog 执行数上限 | `shutdown::ShutdownCoordinator`（#54） | 无界（`None`，默认） | `with_max_watchdogs(n)`；默认**不限**（提案 `4096` **未采纳**，见决定记录） | 拒绝启动：该组件记 `Failed{reason: watchdog capacity exhausted}`（**不**内联跑闭包、不静默） | 显式 `with_max_watchdogs(n)`；`live_watchdogs()` / `peak_watchdogs()` 读数 |
| 3 | 历史 Run-ID 诊断注册表 | `runtime`（#62） | 不适用（关 = 不登记） | `enable_run_id_diagnostics(capacity)`，**默认关闭**（不登记、零 per-Run 锁与分配）；启用后容量 = `DEFAULT_RUN_ID_TRACKING_CAPACITY = 1024`（**已定**，见决定记录） | 饱和/驱逐 ⇒ 三态判 `not-tracked`（**绝不**判 `definitely-unknown`）；`cancel_unknown_id` 驱逐后停止增长 | 窄口径 opt-in；`run_id_tracked_count` / `run_id_tracking_capacity` / `run_id_evicted_count` 可观测 |
| 4 | 审计环容量（权威历史） | `SyncStore::subscribe_events` / `PoolBase` | 视作 `1`（调用方给 `0` 时取 `max(1)`） | `SyncStore`：**调用方显式给**；池域：`AUDIT_RING_DEFAULT_CAP = 1024` | 溢出丢最旧（`seq` 空洞 = 显式证据；`take_events` 取走不留空洞） | 调大 `subscribe_events(cap, ..)` / 池域容量；完整性靠「权威历史」不靠实时回调 |
| 5 | 审计待投递 FIFO | `SyncStore` / 池域（#65/#75） | —（固定） | `AUDIT_PENDING_CAP = 1024`（**无配置面**，两处同值） | 溢出丢最旧 + **独立投递丢弃计数**（`audit_delivery_drops()`，与环溢出分账） | 消费慢 ⇒ 改用 `take_events` 取权威历史 |
| 6 | 回灌深度预算 | `runtime` 排空环 | —（固定） | `FEEDBACK_DEPTH_BUDGET = 64`（单次 dispatch 连续回灌链深度） | 停排 + `feedback_budget_exceeded` 计数；触发点 action **脱钩停放（deferred）**（保留来源身份，主队列继续；非 panic 非静默，**不是**退回队尾自动重放） | 显式 `resume_deferred(limit)`（#49）；`DispatchOutcome::Deferred{retained}` 上报 |
| 7 | deferred 停放队列 | `runtime`（#49） | 不适用（容量独立配置） | `set_deferred_capacity(n)` + `deferred_capacity()` / `deferred_actions()`；默认 `DEFAULT_DEFERRED_CAPACITY = 64`（**已定**，见决定记录）；**独立于 ingress capacity**；**#95：与停放路径共锁线性化**——线性化点 = `inner.deferred_queue` 锁内发布（停放先得锁则按旧值留存、setter 返回后一律按新值；**缩容不丢既有 parked 记录**） | 满 ⇒ 新续接拿**显式非成功终局**（`FinishRoot(Failed)`）+ 专用计数 `deferred_capacity_rejected()`，不入队、不消失、不误标成功 deferred | `resume_deferred(limit)`（FIFO、fresh epoch、独立续接收据）；`DispatchOutcome::CapacityRejected` 可观测 |
| 8 | FxScope 等待/跟踪条目 | `fx`（#13/#39） | 无界（`usize::MAX`，默认） | `with_max_pending(n)` / `with_max_tracked(n)`；默认**均无界** | 拒绝：`try_spawn_tracked` 返回 typed `AdmissionError::{PendingFull,TrackedFull}`（不阻塞不 panic） | 显式设界；`try_reap()` 收割后回落；`counts()` 读数 |
| 9 | 对象池/线程池 idle 容量 | `pool` | 由 tuning 显式给 | `ObjectPoolTuning` / `ThreadPoolTuning` **显式必填，无默认**（`SizeClassPool` 逐档继承 tuning，无自有 cap） | 超 `idle_cap` ⇒ `dropped_overflow` 计数（有界降级） | 调 tuning；`shrink_to`/`prune_idle` 主动回收 |
| 10 | 外部准入队列容量（ingress） | `runtime`（#38） | 无界（默认） | `SyncStore::set_capacity(n)`；默认 **0 = 不限**（等待被 reduce 的 action 数；正在执行的已出队，不计入） | 拒绝：`try_dispatch` ⇒ typed `AdmissionOutcome::Full`；`ActionSender::dispatch` ⇒ `false`；`SyncStore::dispatch`（无失败面）过载 panic fail-visible——均不阻塞、不部分插入；计数 `admission_full_count()` | 显式 `set_capacity(n)`（**#95：与准入共锁线性化**——线性化点 = `inner.queue` 锁内发布；准入先得锁则按旧值完成、setter 返回后一律按新值；**缩容不回溯**既有记录，**扩容与 0 即时**生效）；`admission_full_count()` 读数 |

| 11 | per-root 因果工作量预算 | `runtime`（#105/#144） | 无界（`0`，须显式置） | `set_causal_work_budget(n)` / `causal_work_budget()`；**默认 `DEFAULT_CAUSAL_WORK_BUDGET = 16384`（默认启用）**。用量 = 单根累计**已接受**后代数（单调不回落，随账本复位清零）；与 ingress / deferred / 回灌深度**四维分立**，禁并一计数 | 超界 = 拒绝预留：子动作**不入主队列、不占在途计数**，改挂续接账本**停放**（`DispatchOutcome::Deferred`）或停放区满被**拒收**（`CapacityRejected`）；计数 `causal_work_budget_exceeded()`（停放 + 拒收各计一次） | 显式 `set_causal_work_budget(n)`（**#95 同款共锁线性化**：缩容不回溯已准入后代；`0` = 不限）；`resume_deferred(limit)`（#49，无自动重试） |
| 12 | per-reducer 分段效果预算 | `runtime`（#144） | 无界（`0`） | `set_segment_effect_budget(n)` / `segment_effect_budget()`；**默认 `DEFAULT_SEGMENT_EFFECT_BUDGET = 4096`（默认启用，临时基线）**。**生效点 = reducer 入口**：上限在每次 reduce 开头快照进本轮效果缓冲的生效上限（不沿用上一拍），**暂存期即受条数界**——超界的插入被拒并置溢出标志；reducer 返回后框架**整次拒绝**该转换（不发布 next state、该 segment 效果零转发、超量 `Emit` 不入 deferred queue）。**这是条数界，不是字节界 / 内存界**；已知限制：`combine!` 子件缓冲仍无界，见 ADR-0011 §6。**维护者裁决（2026-11-27，#231）**：契约见 ADR-0011（**已采纳 2026-11-27**）；**票① 与票② 均已实现（2026-11-27）** | 超限 ⇒ **整次转换被拒**：状态不发布、该 segment 效果零转发、超量 `Emit` 不入停放队列 ⇒ `DispatchOutcome::BudgetRejected { rejected }`（**无部分进展**，不是失败）；计数 `segment_effect_overflow_count()`（每次被拒计一次）+ 审计事件 `SegmentEffectOverflow`；legacy `dispatch` 在此路径**不 panic**（只从计数 / 审计显形） | 超限 action 无部分进展——逃生口 = 调大预算或置 `0`（不限）；要 typed 结局用 `dispatch_with_receipt` |
| 13 | per-drain 协作让出阈值（**不是严格上限**） | `runtime`（#144） | 无界（`0`） | `set_drain_work_budget(n)` / `drain_work_budget()`；**默认 `DEFAULT_DRAIN_WORK_BUDGET = 4096`（默认启用，临时基线）**。计量 = 单个排空租约**连续出队处理**的记录数（到界清零） | 到界且主队列非空 ⇒ **让出所有权**（ADR-0011 §2.4，票② #234 已实现）：放旗 → 解锁 → `std::thread::yield_now` → 重新竞争（窗口内外部 push / `resume_deferred` / `close` 可接手；FIFO / 单写者 / 无丢失 / 无重复不变）。**判定已被接手**（`try_dispatch` / `ActionSender::dispatch` 夺得租约的调用方）⇒ 本线程**不持租约**地等自己的入口账本终局（与回执同一 condvar 原语；等待期间账本被认领、不会进复用池），醒来即返回——「静默态返回 = 本 action 的完成边界」不变；**无人接手** ⇒ 原线程重新夺得租约续排，不依赖外部流量、无队列搁浅。**仍不是严格上限**：无人接手时同一线程会连续排空整条队列（`cap` 只决定它隔多久放一次手），有竞争时接手的租约按自己的预算推进；计数 `drain_lease_yields()`（每次让出，含自己重夺） | 显式 `set_drain_work_budget(n)`（`0` = 不限）；让出只降延迟、不丢记录 |

**数值决定记录（2026-11-23 维护者拍板）**：本表全部默认值**保持现值（keep current）**——具体为：Run-ID `1024`、deferred `64`、审计环/待投递 `1024`、回灌深度 `64`、ingress 无界 **照旧**；scheduler 与 watchdog 的提案值（`1024` / `4096`）**不采纳，保持无界**（草案见 `reports/2026-11-23-resource-defaults-draft.md`，留痕备查）。依据：#56 Stage C 消费方验收结论「全默认开箱可用，未出现要求把默认值改小的证据」（`reports/2026-11-23-56-stage-c-consumer-validation.md`）；共同约定 2「默认=保守可用，禁为炫技设小界」。`AUDIT_PENDING_CAP` 无配置面、`FEEDBACK_DEPTH_BUDGET` 固定——均按现状记录，不新增配置面。

**追加（2026-11-26，wave7；#105/#144）**：#11–#13 三项为新增预算，**默认启用**——这是约定 1「显式 opt-in 才设界」的**明文例外**（#144 Required design 5 要求默认启用、关闭须显式 opt-in）；默认值 16384 / 4096 / 4096 由实现提案 + PM 批准，**维护者可推翻**（改大 = 兼容放宽；改小 = 破坏性，走 ADR）。

**维护者评审（2026-11-27，#231）**：默认启用的方向保留；per-reducer 评审时的语义**不被追认为完整资源界**（评审时生效点在提交点、不约束 reducer 运行期间的暂存；超量 `Run` / `Cancel` 是「状态已提交、效果部分未转发」的分裂结局），改为「暂存期即受条数界约束 + reducer 转换全有或全无」的契约见 ADR-0011（**已采纳 2026-11-27；票① 与票② 均已实现**）；per-drain 现值是**协作让出阈值**而非严格上限（票② #234 已消解旧例外：经 `try_dispatch` / `ActionSender::dispatch` 夺得租约者到界也必让出、改为不持租约地等自己的入口账本；仍不是严格上限的原因是「无人接手时同一线程连续排空整条队列」）；三个默认值 16384 / 4096 / 4096 是**临时兼容基线**，不是实测定稿值——定稿需 consumer-sim 代表性负载、峰值暂存内存、cap-1 / cap / cap+1 边界与持续并发生产者的证据。#11–#13 全部是**条数界**，不是字节界。

**修订规则**：某默认值经 #56 Stage B 实测不合格 ⇒ 修订本表一次（改大 = 兼容放宽；改小 = 破坏性，需 ADR 记录理由与迁移路径），各面 rustdoc 随表同步，禁单点改数。

---

## notify — 异步信号式通知（案 C 水位）

**feature**：`runtime`（默认，随 SyncStore）。**依赖面**：契约 `skeleton::notify` 零依赖；实现面零新三方。决策与论证唯一权威 = ADR 0008（异步通知信号）。

```rust
// skeleton::notify（契约层，零依赖）
pub trait NotifySink: Send + Sync + 'static {
    fn publish(&self, version: u64);   // O(1)；允许合并；panic 由框架捕获并摘除（fail-closed）
}
pub trait Notify<S> {
    fn subscribe_notify(&self, sink: impl NotifySink) -> Subscription<S>;  // 票据复用 Subscription，Drop=注销
}
// skeleton_infra::runtime：impl<S> Notify<S> for SyncStore<S>
// 读侧：store.notify_published() -> u64（当前状态版本）
```

语义（ADR 0008 §2 公理 → §5 落地）：

- 排空环内对异步档只做 **O(1) 版本投递**，绝不执行用户重活；投递序 = 异步投递先于同步回调。
- 载荷 = 单调状态版本号（**无事件流**——M1 状态化判据）；消费侧按需 `store.snapshot()` 拉取现态。
- state_version 门控：零异步订阅者不自增（纯同步部署成本 = 一次 Acquire load——无订阅 dispatch 锚 77→78.4ns，±10ns 容忍内）；50ms 慢消费者在途 dispatch 实测 ~172ns（重活若进环应 ~5e7ns，隔离 4 个数量级）。
- 投递口 panic：框架捕获 + 摘除 + 留痕（fail-closed，对齐订阅回调 panic 先例）。
- 两档并存：既有 `subscribe`/`subscribe_local` 同步语义一字不改（既有通知/审计/回灌测试零改动实证）。
- 闭门/注销语义显式（A6），计数面可对账。
- **版本 = 单调变化水位，不是事件 ID**：仅作合并/跳拍检测的提示序号；**不是**持久化游标、**不是** Acquire/Release 内存屏障、**不**与任何 `snapshot()` 原子绑定。并发 dispatch 的版本跟随实际落位拍（排空租约串行化），**不承诺**调用线程发起序。消费侧序：先登记 → 取首帧 snapshot → 后续信号到达再重拉现态（不可仅凭版本值反推快照内容）。
- **退订非等待式（非 quiescent cancellation）**：票据 Drop 阻止**新**投递开始，**不等待**已通过投递闸的 in-flight `publish` 完成；sink 捕获资源若被在途调用持有，生命周期归宿主。需要 quiescence ⇒ 宿主另建 join/ack 协议，不改 `Subscription` 通用语义（排空线程内自注销不自等死锁的既定形态不变）。
- **资源边界（参考实现 O(订阅者数)）**：Weak 注册表 + 票据强引用 + 单一复用收集缓冲；缓冲容量随**历史订阅峰值**保留至 `StoreInner` Drop，不随当前订阅数自动 shrink（禁为 shrink 每拍重分配）。每轮投递末尾 `clear` 释放已退订/panic sink 的捕获图——最后一个强引用的析构**在注册表锁外**（析构内重入登记合法）。宿主 `publish` 的 O(1)/non-blocking 是**宿主义务**，框架不可强制；宿主自建队列的容量/溢出/关闭/公平归宿主，框架不增设队列/背压 API。
- **显式 N/A**：多 waiter、唤醒公平性、背压队列、断线重放、跨进程持久化均**非** Notify 保证（一个 sink 可在宿主内 fan-out）。逐事件可靠投递必须使用独立持久化事件流，不得误用 Notify 水位。

行为面：`tests/async_notify.rs`（§5.3 六项断言 + 投递序断言）+ `tests/notify_inflight_interleave.rs`（in-flight 退订、析构锁外重入、双重摘除闸恰一次、Store Drop 释放、N=0/1/8/64/256 梯度与 churn 结构闸、跨口登记序）。

## pool — PoolBase + ThreadPool + ObjectPool

**feature**：`pool`（默认，连带 `memgov`）。**依赖面**：纯 std + 契约词汇（`skeleton::pool`），域面零三方（crate 树见 [§零依赖口径](#零依赖口径)）。

### 资源上限四问 — 配置值到底约束什么

本域各池只有一个共同点：**每个配置值各自约束一个特定群体**。「把 `max` 当总对象数 / 总内存上限」是最常见的误读（蓝图 §5 的三轴口径即为此立）。下表逐参数回答四问：①cap 覆盖哪些对象/字节；②满容量时的动作与可观察读数；③是否存在合法的超配中间态、靠什么收敛；④各读数字段的口径，以及哪些读数**不是**准入面。

坐标口径：源码坐标**按符号名定位**（各处坐标均附符号名或所在函数）；行号随重构漂移，2026-11-27 已对 HEAD 逐条核对、陈旧行号锚全部改为符号名，仅个别仍准确的坐标保留行号。路径均相对 `skeleton-infra/src/`。核心形字段定义见 `skeleton/src/pool.rs` 的 `PoolMetrics`。`ObjectPool` 的三轴见 [§ObjectPool](#objectpool--通用对象池有状态对象reset-钩子--有界降级--分片槽位)，`MemoryPool` / `BoundedRegistry` / `ByteBudget` 见 [§memgov 四问](#资源上限四问--memgov-三件)。

#### PoolBase — 账本与裁决，不做准入

| 配置/入口 | ①覆盖群体 | ②满容量行为 | ③超配中间态与收敛 | ④读数口径 | 代码锚 |
|---|---|---|---|---|---|
| `max` | 实现方经 `note_borrow` / `note_return` 上报的「idle + 借出」合计（组合件不持有对象，群体由特化池定义） | **无满容量动作**：`PoolBase` 不裁决单笔借出是否放行，只在归还时按边界判留存 | 是：`resize` 缩容只改边界，已在借句柄不受影响 ⇒ `borrowed` 可短时高于新 `max`，随归还收敛 | `metrics().max` = 当前配置（非构造期原值）；`watermark = borrowed / max` | `pool.rs`（`PoolBase::metrics`） |
| `idle_cap` | **仅闲槽留存**（不约束借出） | 归还判据 `idle < idle_cap && idle + borrowed < max`；不满足 ⇒ 丢弃 + `dropped_overflow += 1` + 审计 `OverflowDropped`（归还永不阻塞、永不报错） | 是：缩容窗内 `idle` 可短时高于新 `idle_cap`，由归还裁决 / 实现方裁剪路径收敛 | `dropped_overflow` 只数**容量因**；`PoolAuditKind::{Returned, OverflowDropped}` 与它一一对应 | `pool.rs`（`PoolBase::note_return`） |
| `resize(max, idle_cap)` | 参数合法性（`max == 0` / `idle_cap == 0` / `idle_cap > max`） | 非法 ⇒ `Err(PoolResizeError)`，状态零变更 + 审计 `ResizeRejected`；合法 ⇒ `Resized` | — | 错误是 `Copy` 值（拒绝路径零分配，`Display` 自带两参原值） | `pool.rs`（`validate`、`PoolBase::resize`） |

- **`note_borrow` / `metrics()` 是观测面，不是第三本准入账**（蓝图 §5）：`PoolBase` 不做 check-then-act；准入权在特化池——`MemoryPool` 在槽位锁内判 `created < max`（`memgov.rs` 的 `MemoryPool::acquire`），`ObjectPool` 在片锁内判 `alive < share(max)`（`objpool.rs` 的 `ObjectPool::claim_growth`）。把 `metrics()` 当放行判据 = 无锁 check-then-act。
- **归还两入口（#98）**：`note_return` = 裁决与真实槽位提交**分属两段临界区**（事件先于提交发射；适用于「槽位存储自有锁、事件重入看不到中间态」的实现方）；`note_return_with(commit)` = `pub(crate)` 协作入口，core 裁决 + 实现方槽位提交/配额回吐在**同一 `core` 临界区**内完成，事件恒描述**已提交**状态（`MemoryPool` 用它）。锁序 `core → 实现方槽位锁`；任何实现方**禁**持槽位锁再取 core；`resize` 被裁对象的析构在 `resizing` 闸**外**。
- **池 metrics 的快照语义（#99）**：`MemoryPoolMetrics` / `ThreadPoolMetrics` 是**逐面非原子快照**（不取 `resizing`）——并发 `resize` 时各面可能来自相邻时刻；`ThreadPool` 的 actual-vs-target worker 差异属合法状态，不是混合窗口。要「同一已提交配置」请读 `resize`/审计回调内的状态（回调在全部内部锁释放后运行）。
- **resize 审计事件的时序（#99）**：`Resized` / `ResizeRejected` 在实现方状态**全部提交且内部锁释放后**发射 ⇒ 回调可重入 `resize`/`acquire`/`metrics`；事件顺序 = 实际发射序（并发 resize 由各实现方串行闸定序），载荷不带目标值——读配置用 `metrics()`。`ThreadPool::resize` 的 epoch 在**任何用户回调之前**领取（「最后发起的目标生效」）。

#### 池契约统一声明（G15，跨实现最低契约）

**审计回调最低契约（每个实现必须兑现）**：事件 `seq` 在池实例生命周期内**严格递增**；同一订阅回调按 seq 顺序**串行**调用，不并发重入；回调在实现**全部内部锁之外**执行（回调可重入池一切公开入口，持锁发射即死锁）。回调 panic 必须 **fail-closed**：摘除该订阅、不影响池业务状态、诊断计数留痕（禁静默摘除）。票据 Drop/替换只关闭**其所属订阅代次**；代次对账防误杀新代次；旧代次待投递队列作废（禁泄漏进替换订阅）并计入投递丢弃。并发 emit、同线程重入（回调内再 emit 只录环不递归）、待投递 FIFO 上界、历史环容量与淘汰：**各实现 profile 必须披露**，且实时投递丢弃与历史环淘汰**分账**；每类丢弃必须有可读取的诊断读数——只保留私有计数不得声称公共可观测。事件只描述**已提交状态**：resize/return 的事件在账本/槽位/worker 状态提交后、全部内部锁释放后发射——回调内重入 metrics/resize 观察到的状态必须满足该事件语义（半提交不可见）。**seq 与订阅代次禁静默回绕（G15-D5）**：耗尽时 fail-closed（停止本实例后续审计投递/订阅并给出诊断读数 `audit_seq_exhausted()` / `audit_gen_exhausted()`）或明确「未耗尽生命周期内单调、不可恢复」；禁回绕伪造新序；实现可注入计数器测试验证边界（词表见「投递语义词汇」两词条）。

**resize 错误状态分类（调用方裁决表，G15-D3）**：

| 变体 | 类别 | 返回时状态 |
|---|---|---|
| ZeroMax / IdleCapZero / IdleCapExceedsMax | 入口拒绝（恒非法参数） | **完全未应用**——零状态变更 |
| SpawnFailed { kind, target_core, workers } | 运行期环境故障（仅线程池类产生） | **部分生效**——`target_core`/`workers` 如实反映返回时已提交目标与实际存活数；已建 worker 继续服务，可重试 resize 补齐 |

实现不得把环境故障映射为前三类拒绝，也不得返回 SpawnFailed 却声称完全回滚。未来其他池出现部分生效故障：先扩展 typed variant，不复用错误含义。

**metrics 快照范围（调用方须知，G15-D4）**：`metrics()` 返回单次调用的 **owned value snapshot**：不承诺与并发 resize/acquire/return 的全池多锁状态原子一致；各实现须披露核心字段各自的线性化范围（单锁面快照 vs 跨面拼合）。`max` 恒 >0；`watermark = borrowed/max` 是**诊断比率**，缩容中间态合法 >1——不是百分比上限，不是准入判据。特化指标须注明是否含降级对象/跨池共享预算，不得把共享总量冒充单池归因。

#### ThreadPool — 三参各管一件事

| 参数 | ①覆盖群体 | ②满容量行为 | ③超配中间态与收敛 | ④读数口径 | 代码锚 |
|---|---|---|---|---|---|
| `core` | **保活 worker 数**（驻留 park，零 CPU）；是下限，不是任务面上限 | 不触发任何拒绝；`resize` 提高 core ⇒ 补建**异步收敛至新值**——`Ok` = 目标边界已提交（不承诺返回时 worker 已到数：创建失败走 `PoolResizeError::SpawnFailed` 部分生效面，停机截断见下行）。`Resized` 审计事件同样只声称「目标边界已提交」 | 是：扩容补建遇 worker 创建失败 ⇒ `PoolResizeError::SpawnFailed { target_core, workers }`——调参已落地而 worker 未建够（**部分生效**），已建 worker 继续服务，可重试 `resize` 补齐 | `metrics().core` = 目标保活数（非存活数） | `pool.rs`（`ThreadPool::resize` 及其 `PoolResizeError::SpawnFailed` 返回点） |
| `max` | **worker 数**上限（含 core）——不是任务数、不是队列长度 | 队列满且 `workers < max` ⇒ 新建 worker 直接接管本任务（first-task 交接，队列不越限）；队列满且 `workers >= max` 或已 shutdown ⇒ 走拒绝策略 + `rejected += 1` | 是：缩容只发退出令牌（差额 worker 处理完当前任务即退）⇒ `workers` 可短时 > 新 `max`，`shape.watermark = busy / max` 因此可 > 1.0 | `workers` = 真实存活数（创建失败不留幻影）；`busy` = 执行中；`idle` = parked（**不是**遗留对象数） | `pool.rs`（`ThreadPool::submit`） |
| `queue_cap` | 中央队列槽数 | 两档互斥：`queue_len < cap` 入队 FIFO；`>= cap` 走上行的扩容或拒绝 | 否：入队与拒绝判决同锁完成，`queue_len <= queue_cap` 恒成立；`queue_cap == 0` 在 `resize` 入口即拒（直通管道 = 池语义自毁） | `queue_len` / `queue_cap` | `pool.rs`（`ThreadPool::submit`） |
| （失败分账） | — | worker 创建失败 ⇒ `RejectedTask { cause: SpawnFailed }`，任务**原样退还**调用方 | — | `spawn_failures`（环境故障）与 `rejected`（策略触发，含 CallerRuns 内联）是两本账，禁用其一反推另一 | `pool.rs`（`ThreadPool::rollback_spawn`） |

- **三参不可互相推导**：`max` 管 worker、`queue_cap` 管队列、任务总量 = 二者之和再加在跑件；调高 `queue_cap` 不提高并行度，调高 `max` 也不保证队列不溢出。

#### PooledThreadPool — 无自有上限，两池的账分开记

- **①覆盖群体**：自身不设任何 cap——缓冲侧吃 `ObjectPool` 三轴（`max` / 字节 / 降级），提交侧吃 `ThreadPool` 三参（`core` / `max` / `queue_cap`）[`pooled_thread_pool.rs:116`]（`submit` 直接透传 `ThreadPool::execute`）。
- **②满容量行为**：缓冲侧**永不拒绝**——宇宙满即降级直构（`degraded` 可见）；提交侧队列满且 worker 到 `max` ⇒ 默认 `Abort` 退还 `Err(RejectedTask)`，`with_caller_runs` 档改由提交线程代跑。
- **③超配中间态**：两侧各自成立（缓冲侧 `borrowed` 可含降级借出、提交侧 `workers` 可短时高于新 `max`）；组合件不新增第三条状态。
- **④读数口径**：`threads().metrics().rejected`（提交侧）与 `buffer_pool().metrics().degraded` / `constructed`（缓冲侧）是两条独立路径的留痕，**禁混账**——`rejected > 0` 不代表降级过，`degraded > 0` 也不代表丢过任务。

### PoolBase — 池化管理组合件

组合件不是池：不碰对象、不管槽位存储——承载任何池都要一遍的管理面账本与纪律（边界校验/水位线读数/池域审计事件流/溢出计数）。内存池/线程池各持一个 `PoolBase` 字段。

```rust
pub const AUDIT_RING_DEFAULT_CAP: usize = 1024;

impl PoolBase {
    pub fn new(max: usize, idle_cap: usize) -> Self;             // 非法参数 panic
    pub fn resize(&self, max: usize, idle_cap: usize) -> Result<(), PoolResizeError>;
    pub fn metrics(&self) -> PoolMetrics;                        // O(1) 单锁 Copy
    pub fn note_borrow(&self);                                   // 借出记账 +1
    pub fn note_idle_delta(&self, delta: isize);                 // idle 对账（负=panic fail-fast）
    pub fn note_return(&self) -> bool;                           // true=留存 / false=丢弃+计数
    pub fn subscribe_audit(&self, cap: usize,
        f: impl FnMut(&PoolAuditEvent) + Send + 'static) -> PoolAuditTicket;
    pub fn take_audit_events(&self) -> Vec<PoolAuditEvent>;      // 环随取随清
    pub fn audit_callback_panics(&self) -> u64;
    pub fn audit_delivery_drops(&self) -> u64;                   // #75：投递丢弃（实时流背压因），与 ring 溢出分账
}
```

- 校验规则一套两档出口：`max == 0` / `idle_cap == 0` / `idle_cap > max` → 构造期 panic、运行时 `Err(PoolResizeError)`（拒绝路径零状态变更）。
- 归还裁决 RAII 唯一自洽：归还永不阻塞永不报错；槽满 = 丢弃 + `PoolMetrics::dropped_overflow` 计数（fail-visible）。
- 审计发射唯一收口：未订阅 = 一次 gate load 即返；订阅态 = seq 单调入账（容量环溢出丢最旧）+ **锁外**回调（回调内重入 emit 只录环——TLS 在途标记封自指递归）；回调 panic 摘除留痕。
- **审计票据 Drop 契约**（#209 / #221 §5.1）：`PoolAuditTicket` 是公共生命周期守卫，Drop 为 **best-effort**——先 `take` 关闭回调再调用（**至多一次**），回调 panic 由 `catch_unwind` 收容并累计**饱和**计数 `pool::pool_audit_ticket_drop_panic_count()`；要观察关闭失败用显式 `ticket.close(self) -> Result<(), Box<dyn Any + Send>>`（返回**原始 payload**，不格式化不替换）。回调与其捕获的析构恒在审计锁外（Drop 只 `take` 出 `Box`，`PoolAuditSink` 的 close 回调把槽取到局部后锁外 `drop`）。声明上限：`panic = abort` 不在收容面内。
- **审计实时回调 = 串行派发，不丢并发事件**（#75）：回调有**显式在途状态 + 待投递 FIFO** ⇒ 回调在途期间的并发 emit **入队而非跳过**（此前是 `notify.take()` 窗口内静默丢件），在途者按 `seq` 序在**所有内部锁之外**补投；FIFO **有界**，溢出丢最旧并计入**独立的投递丢弃计数** `audit_delivery_drops()`（与 ring 溢出 `dropped_overflow` **分账**：历史侧丢 vs 实时流丢）；回调 panic 时 **fail-close 本代次**（摘回调 + 清本代次 pending 并计数），**排队事件不投递给替换订阅**。三条不变：`FnMut` 串行 / 禁锁内调用 / 禁同线程递归。
- **resize 预留协议：目标 epoch 串行化**（#69）：`workers` 视作**已承诺 + 已预留**总量（增长缺口**不再减去在途预留**）⇒ 并发 resize 不再双预留同一缺口（此前实测 `workers=7 max=4`）；`target_epoch`/`next_epoch` 串行化目标更新 ⇒ **最后发起**的目标生效，旧目标预留的席位在兑现后按最新 core 重算退役令牌（`reconcile_shrink`），**不会被新目标静默满足两次**；缩容令牌只从**可退休的真实 worker** 计且不得退到最新 core 以下；**OS 线程创建仍在状态锁外**，任务创建失败仍退还提交者。
- `watermark = borrowed / max`，可 >1.0（缩容后借出数高于新池深的合法中间态，读数如实不钳位）。

### ThreadPool — 动态线程池

[`PoolManaged`] 的 worker 调度特化：中央队列（Mutex+VecDeque+Condvar，不搞工作窃取）、零自旋（idle worker condvar park）、优雅缩容（退出令牌，手上无任务即退，执行中必跑完）、需求性扩容（队列满且 workers<max 时新 worker first-task 交接）。三参封顶 core/max/queue_cap。

```rust
pub type Task = Box<dyn FnOnce() + Send + 'static>;

pub struct ThreadPoolTuning { pub core: usize, pub max: usize, /* queue_cap 私有 */ }
impl ThreadPoolTuning { pub fn new(core: usize, max: usize, queue_cap: usize) -> Self; }

pub struct RejectedTask(Task);
impl RejectedTask { pub fn into_task(self) -> Task; }

pub trait RejectPolicy: Send + Sync + 'static {
    fn on_reject(&self, task: Task, pool: &PoolHandle) -> Result<(), Task>;
}
// 默认四件套（Java TPE 同名）：AbortPolicy（退还）/ CallerRunsPolicy（提交线程内联）
// / DiscardPolicy（丢弃+计数）/ DiscardOldestPolicy（仅队列满且未 shutdown 时弃队头换血；
//   停机后提交一律退还调用方，绝不 pop/换血，#118）

pub struct PoolHandle { /* 策略受限操作柄 */ }
impl PoolHandle {
    pub fn queue_len(&self) -> usize;
    pub fn is_shutdown(&self) -> bool;
    pub fn pop_oldest(&self) -> Option<Task>;                       // 停机后恒 None
    pub fn offer(&self, task: Task) -> bool;
    pub fn replace_oldest(&self, task: Task) -> Result<(), Task>;   // 单临界区：先判 shutdown，再换血（#118）
}

pub struct ThreadPool { /* base + policy + shared */ }
impl ThreadPool {
    pub fn new(tuning: ThreadPoolTuning) -> Self;                // 默认 Abort
    pub fn with_policy(t: ThreadPoolTuning, policy: Arc<dyn RejectPolicy>) -> Self;
    pub fn execute(&self, task: impl FnOnce() + Send + 'static) -> Result<(), RejectedTask>;
    pub fn resize(&self, t: ThreadPoolTuning) -> Result<(), PoolResizeError>;
    pub fn metrics(&self) -> ThreadPoolMetrics;
    pub fn shutdown(&self);                                      // 幂等；排空后退役
    pub fn join(&self);                                          // 等 workers==0；worker 任务内调用 = fail-fast panic（#132）
    pub fn try_join(&self) -> Result<(), SelfJoinError>;         // 可判定面：worker 任务内返回 Err，不阻塞（#132）
    pub fn subscribe_audit(&self, f: impl FnMut(&PoolAuditEvent) + Send + 'static) -> PoolAuditTicket;
    pub fn take_audit_events(&self) -> Vec<PoolAuditEvent>;
}
impl Drop for ThreadPool { /* 发优雅关闭信号，不 join */ }

pub struct SelfJoinError { /* … */ }   // worker 任务内 join 的 typed 拒绝（#132）

pub struct ThreadPoolMetrics {
    pub core: usize, pub workers: usize, pub busy: usize, pub idle: usize,
    pub queue_len: usize, pub queue_cap: usize,
    pub completed: u64, pub rejected: u64, pub task_panics: u64,
    pub discarded: u64,   // 被拒绝策略消灭的已接收任务（与 rejected 分账，#118）
    pub shape: PoolMetrics,   // 经 Borrow<PoolMetrics> 可达核心形
}
```

- 构造 fail-fast：`core == 0` / `max == 0` / `core > max` / `queue_cap == 0` panic。
- **自 join（#132）**：`join()` 在 worker 任务内调用 = fail-fast panic；`try_join()` 返回 `SelfJoinError`（不阻塞）。`Drop` 只发关闭信号、不 join；外部 owner 是确定性收尾点。判定用池作用域 TLS 身份（不靠线程名/id）。
- **拒绝策略与指标（#118）**：`DiscardOldestPolicy` 走 `replace_oldest` 单临界区——停机后绝不 pop/换血，任务退还调用方；`pop_oldest` 停机恒 `None`；被策略消灭的已接收任务计入 `discarded`（与 `rejected` 分账）。
- `execute`：队列有位即入队（FIFO）；队列满且 workers<max → 新 worker first-task 交接（不越限排队）；队列满且到 max 或已 shutdown → 拒绝策略。每次提交恰一次 `Box` 分配（类型擦除不可避免）。
- 拒绝策略在**锁外**调用；`rejected` 计数在策略触发时已 +1。任务 panic 摘除（worker 存活接续）+ `task_panics` 留痕。
- **`join` = 逻辑退役屏障（#323）**：等待 worker 账本归零（队列排空、在途预留结清、全部 worker 完成退员记账）；不逐个 OS `JoinHandle::join`，不承诺操作系统线程确已终止。归零次序保证：任务完成记账先于 worker 退员（同锁内），`workers` 含在途预留 ⇒ join 返回前不可能留下未结清预留或未执行的已接收任务。确定终点 = `shutdown` 后全体退役。
- **resize × shutdown 唯一表（#323）**：shutdown 后调用 `resize` 仍返回 `Ok` = 目标边界已提交，零 worker 复活；扩容补建中途被 shutdown 抢先时，交接中的单席位完成交接后退役、未尝试批次回滚，调用结果仍为 `Ok`（边界已提交口径），实际存活数由 `metrics().workers` 如实呈现。
- **metrics 口径（#323）**：`ThreadPoolMetrics::workers` = 真实存活 worker 数（总席位减在途创建预留）；内部 `max` 上限按总席位（含预留）裁决——spawn 窗口内 core 与 workers 的差值可能是在途预留、创建失败或 shutdown 截断，单次快照不能区分根因。`shape.dropped_overflow` 是 `rejected` 的兼容映射（策略触发数），不是被丢弃的队列任务；策略主动消灭的已接收任务记 `discarded`。
- **停机 × 拒绝策略矩阵（#323）**：停机保护的是**已接收**任务的 graceful drain；**新**提交仍按下表走策略分派。`rejected` = 策略触发次数（与返回值无关）；CallerRuns 内联执行不进 worker 侧 `completed`/`task_panics`。

  | 策略 | `execute` 返回 | 任务去向 | 队列 |
  |---|---|---|---|
  | Abort | `Err(task)` 原样退还 | 调用方自行处置 | 不动 |
  | CallerRuns | `Ok(())` | 提交线程内联执行（panic 在提交线程传播） | 不动 |
  | Discard | `Ok(())` | 静默丢弃（不执行） | 不动 |
  | DiscardOldest | 未停机 `Ok(())` / 已停机 `Err(task)` | 未停机换血入队（弃队头 +1 `discarded`）；停机退还 | 未停机换队头 |

### PooledThreadPool — 互喂组合件

```rust
pub struct PooledThreadPool<T, G: SpawnGate = AllowAllSpawns> { /* buffers: Arc<ObjectPool<T>>, threads: ThreadPool<G> */ }
impl<T, G: SpawnGate> PooledThreadPool<T, G>
where T: Send + 'static
{
    pub fn new(buffers: Arc<ObjectPool<T>>, threads: ThreadPool<G>) -> Self;   // 策略/创建闸由传入池决定
    pub fn submit(&self, f: impl FnOnce(&mut T) + Send + 'static) -> Result<(), RejectedTask>;
    pub fn buffer_pool(&self) -> &ObjectPool<T>;
    pub fn threads(&self) -> &ThreadPool<G>;
}
impl<T> PooledThreadPool<T> {   // 默认 gate 便捷构造
    pub fn with_caller_runs(buffers: Arc<ObjectPool<T>>, tuning: ThreadPoolTuning) -> Self;
}
```

借还在 worker 线程任务闭包内（`Pooled` 句柄借用池、非 `'static`，提交线程不可持）：worker 认领后借缓冲 → 跑 → 句柄 Drop 即还（panic unwind 同覆盖：宇宙记账必回卷；`ObjectPool` 的 unwind 防御把 panic 件销毁不回池并计 `panic_dropped`）。

**借空 = 降级直构（永不丢任务）**：`ObjectPool::acquire` 永不阻塞永不失败——宇宙（idle + 正常借出，硬上界 `max`）满时直构降级件（不入宇宙、归还即释放），任务总能跑完。旧语义「借空丢任务 + `borrow_rejected` 计数」已退役（0.1.0 未发布直迁，`borrow_timeout` 参数一并移除），降级面读 `buffer_pool().metrics()` 的 `degraded` / `constructed`。

`with_caller_runs` 是**提交侧饱和档**（复用 `CallerRunsPolicy`，不另造策略机制）：队列满且 worker 到 `max` 时提交线程代跑，不丢工作。提交侧 `rejected` 与缓冲侧 `degraded` 是两个独立计数，不得混账。

**策略透传四要点（G49 #325）**：

1. **`submit Ok` 不等于用户函数必然执行**——策略档位决定消化形态：Abort `Err` 退还（缓冲侧零触达）；CallerRuns `Ok` 提交线程内联执行（panic 在提交线程传播，时延含任务时延）；Discard `Ok` 静默消费不执行；DiscardOldest 未停机 `Ok` 换血入队 / 停机 `Err` 退还（被弃旧闭包未 acquire）；自定义透传不保证运行。饱和与 shutdown 两档触发缘由行为一致（跟随 ThreadPool 停机 × 拒绝策略唯一表）。
2. **三本账禁互算**：`threads().metrics().rejected`（策略触发）/ `buffer_pool().metrics().degraded`（降级直构）/「用户函数实际执行数」三条独立路径；worker 侧 `completed`/`task_panics` 只统计 worker 执行，CallerRuns 内联不进账。
3. **`ObjectPool::max` 不是组合件总并发硬上限**：max 只约束正常宇宙（idle + 正常借出），宇宙满降级直构归还即销毁；多提交线程并发 CallerRuns 的内联数由外部并发度决定 ⇒ 总在用 T 峰值可超 `max`（降级轴设计行为，非账本错误）。degraded 是可观测降级非限流；CallerRuns 是调用线程背压非系统级准入；硬性总限额归采用方入站准入或另立预算设计。
4. **双池管理面独立、非原子**：两池 resize 无共享锁/共同 epoch/回滚（一侧成功另一侧失败 = 组合中间态，不存在原子跨池调参事务）；两池 `metrics()` 各自独立快照，跨池读数禁拼成同一瞬时状态。wrapper `Drop` 只发 shutdown 不 join——确定性终态由 `threads().shutdown(); threads().join()` 收尾；已接收闭包各持一份池 `Arc`，wrapper 亡后在途任务照常借还，最后一份引用释放池才析构。

### ObjectPool — 通用对象池（有状态对象，reset 钩子 + 有界降级 + 分片槽位）

池化**有状态**对象：现有 `MemoryPool` 只能池无状态物（构造器只负责造，归还不重置），本件补「捞出改参数即复用」的能力（加密上下文 / 连接 wrapper / 协议状态机——构造昂贵、每次都被重造）。零领域语义（公开 API 无 buffer/connection/crypto 词汇）。

**三轴各自独立，禁互相推导**（蓝图 §5 口径）：`max` 是**记账宇宙**的硬上界，`ByteBudget::total` 是**idle 常驻字节**的硬上界，降级件两条轴都不计。四问对照：

| 轴 / 参数 | ①覆盖群体 | ②满容量行为 | ③超配中间态与收敛 | ④读数口径 | 代码锚 |
|---|---|---|---|---|---|
| alive（`max`） | 池宇宙 = idle + **正常**借出；不含降级件 | `claim_growth` 全片配额满 ⇒ 走降级轴（不等待、不失败） | 是：`resize` 缩容**不回溯裁剪** `alive`（不夺借出）⇒ 已认领存活数可短时高于新 `max`，随归还按新配额收敛；`core.borrowed` **含降级借出** ⇒ `idle + borrowed <= max` **不成立** | `core.idle` + `core.borrowed` 是宇宙读数（后者含降级）；`core.watermark = borrowed / max` 可 > 1.0，不钳位 | `objpool.rs`（`ObjectPool::claim_growth`、`ObjectPool::resize`） |
| 留存（`idle_cap`） | 仅 idle 槽位，按片 `share(idle_cap, shards, idx)` 均分（各片之和 = 配置值） | 归还时 home 片满 ⇒ 迁入有余量的片（`alive` 随迁）；全池余量零 ⇒ 丢弃 + `core.dropped_overflow += 1` + 审计 `OverflowDropped` | 是：缩容裁剪逐片串行，窗口内 `core.idle` 可短时高于新 `idle_cap`，裁剪完成即收敛到新上界 | `core.dropped_overflow` 只数**容量因**（idle 满 / 全池余量零 / resize 裁剪），与 `reset_panicked`（钩子因）分账 | `objpool.rs`（`ObjectPool::return_to_shard`、`ObjectPool::resize`） |
| 字节（`ByteBudget::total`） | **仅 idle 常驻字节**（`weight(&T)` 现值，`Vec` 类按 `capacity()`）；借出对象不计 | 入 idle 槽（归还 / `insert`）时 `try_take` 原子 check+act；余额不足 ⇒ 返回 `false`，调用方按容量因丢弃（无「认领一半」） | 否：`held <= total` 恒成立；**借出即回卷**（`give_back`）——所以 `total` 不是进程内存上限，也不是借出对象内存上限 | `metrics().idle_bytes` = 预算已认领字节（**共享预算**下 = 全局 held，不构成按池归因）；`byte_budget` = 构造期总额；未启用两者恒 0 | `objpool.rs`（`ByteBudget::try_take`、`ObjectPool::budget_admits`） |
| 降级（`degraded`） | 宇宙满后直构的对象：不入宇宙、不占字节预算 | 直接调工厂（`degraded` +1、`constructed` +1），归还即释放、永不进 idle | 允许「交给调用方的对象数 > `max`」——ADR 0010 的有意设计，不是记账漏洞 | `degraded` = 降级直构次数；`constructed` = 工厂调用总数（含降级）——两独立计数，禁互推 | `objpool.rs`（`ObjectPool::pop_or_build` 的降级直构分支） |

```rust
pub enum ResetPhase { OnReturn, OnAcquire }        // reset 钩子相位
pub struct ObjectPoolTuning { pub max: usize, pub idle_cap: usize }
pub struct ObjectPoolMetrics {                   // Borrow<PoolMetrics>
    pub core: PoolMetrics,
    pub degraded: u64,      // 降级直构次数（池宇宙已满时）
    pub reused: u64,        // 命中复用次数 = idle 槽移出次数（含随后被 reset panic 销毁者）
    pub constructed: u64,   // 工厂调用总次数
    pub pruned: u64,        // prune_idle 释放数
    pub reset_panicked: u64,// reset 钩子因销毁数（OnReturn 相位钩子 panic / 重入检出）——容量因走 core.dropped_overflow
    pub panic_dropped: u64, // unwind 中归还而销毁的对象数
    pub idle_bytes: usize,  // 预算已认领字节（仅 idle 常驻；未启用恒 0；共享预算下 = 全局 held）
    pub byte_budget: usize, // 池字节预算总额（构造期定死；未启用恒 0）
}

pub struct ObjectPool<T> { /* 分片槽位 + 片内计数（每片独占 cache line）*/ }
impl<T> ObjectPool<T> {
    pub fn new(max: usize, idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static) -> Self;   // 非法参数 panic
    pub fn with_reset(max: usize, idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
        reset: impl Fn(&mut T) + Send + Sync + 'static,
        phase: ResetPhase) -> Self;
    pub fn with_byte_quota(max: usize, idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
        byte_budget: usize,                          // 池私有预算（按池归因用这个）
        weight: impl Fn(&T) -> usize + Send + Sync + 'static) -> Self;
    pub fn with_shared_byte_quota(max: usize, idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
        budget: Arc<ByteBudget>,                     // 多池共用一份上限
        weight: impl Fn(&T) -> usize + Send + Sync + 'static) -> Self;
    pub fn acquire(&self) -> Pooled<'_, T>;          // 永不阻塞、永不失败
    pub fn insert(&self, obj: T) -> Option<T>;       // 兼容映射：Stored/ResetFailed ⇒ None，Rejected ⇒ Some(obj)
    pub fn insert_report(&self, obj: T) -> InsertOutcome<T>; // 显式三分结果（skeleton_infra::objpool::InsertOutcome，#324）
    pub fn metrics(&self) -> ObjectPoolMetrics;      // O(shards) 逐片取锁求和
    pub fn prune_idle_with_clock(&self, max_idle_age: Duration, clock: &dyn Clock) -> usize;
        // 正典老化口（Clock 注入：MockClock 测试 / SystemClock 生产）；
        // `prune_idle(max_idle_age, now: Instant)` 已 #[deprecated]（issue#22）
    pub fn resize(&self, tuning: ObjectPoolTuning) -> Result<(), PoolResizeError>;
    pub fn audit_callback_panics(&self) -> u64;      // 回调 panic 摘除留痕（同 PoolBase 同名同义）
    pub fn take_audit_events(&self) -> Vec<PoolAuditEvent>;  // 环内事件随取随清
}
// 另实现 skeleton::pool::PoolManaged（Tuning=ObjectPoolTuning, Metrics=ObjectPoolMetrics）

pub struct Pooled<'p, T>(/* … */);
impl<'p, T> Pooled<'p, T> {
    pub fn detach(self) -> T;      // 交出所有权：对象脱离池生命周期
}
impl<T> Deref for Pooled<'_, T> { type Target = T; }   // Deref + DerefMut
impl<T> Drop for Pooled<'_, T> { /* Drop 即还（禁手动还） */ }
```

- **借出期池不持强引用**：借出 = 值移动出槽（池物理不持引用）⇒ 在借对象对 `prune_idle`/`resize` 清理路径**物理不可见**（不会被「还有人用着就释放」）；`DerefMut` 拿对象本体改参数即复用；`detach()` 让对象彻底脱离池生命周期（最后一个持有者放手即自然析构，无 GC 兜底亦无额外回收器）。
- **reset 钩子（可选，单钩子 + 相位）**：`OnReturn` 归还时重置（.NET `IResettable` / HikariCP 同位）/ `OnAcquire` 取出时重置（deadpool `recycle` 同位）；钩子在**锁外**、独占借用下调用；**归还路径的 reset 走 `catch_unwind` 兜底**——panic ⇒ 该对象状态不可信 ⇒ 丢弃（不入 idle）+ `reset_panicked` +1（禁 abort：Drop 期 panic 在 unwind 中会 abort 进程）；`OnReturn` 相位**不传播 payload**（Drop 期无日志设施，就地消化，仅计数留痕；`PoolAuditKind` 无钩子故障词汇 ⇒ 不发审计事件）、`OnAcquire` 相位**原样传播**；新构造对象不调 reset。
- **三因分账（`dropped_overflow` vs `reset_panicked` vs `panic_dropped`）**：容量因（idle 满 / 全池余量零 / `resize` 裁剪）只进 `core.dropped_overflow`；钩子因（**`OnReturn` 相位**的钩子 panic / 重入检出；`OnAcquire` 相位原样传播不计数）只进 `reset_panicked`；unwind 中归还只进 `panic_dropped`。三个口径互不混账，禁用其一线索反推另一因。
- **`core.borrowed` 含降级借出**：`idle + borrowed <= max` **不成立**——`max` 只约束宇宙部分（idle + 正常借出），降级件在宇宙之外（归还即释放、永不进 idle）；水位线 `borrowed / max` 因此可 > 1.0（形态合法，读数如实不钳位）。
- **unwind 感知归还**：`Pooled::drop` 首查 `thread::panicking()`——panic 路径析构 ⇒ **不调 reset、不回池**，直接销毁 + `panic_dropped` +1（r2d2 #31 教训：归还不变量已破的对象会污染下一个借出方）。
- **有界降级**：`acquire()` 无超时参数、结构上不存在等待——池宇宙（idle + 正常借出，硬上界 `max`）已满时**直接构造**（`degraded` +1），该对象**不入宇宙**、归还即释放、永不进 idle；**限额是留存限额，不是对象总数限额**（.NET 官方口径）。
- **释放三路径**：`idle_cap` 满 ⇒ 归还即丢弃（`dropped_overflow`）；`prune_idle_with_clock(max_idle_age, clock)` 显式老化口（宿主按自己节奏调，**池不起后台线程**；`Instant` 版 `prune_idle` 已弃用）；池 `drop` ⇒ 全部 idle 析构 **+ 其认领的字节额度回卷**（`impl Drop`；共享 `Arc<ByteBudget>` 下不回卷会让额度在池死后永久不可用）。**两条析构期承重假设**：①（**issue#35 起退役**）析构**不调** `weight` 钩子——字节按**入池时的存储权重**（`IdleSlot.weight`）随件回卷；故「钩子必须是留存对象的纯函数」这一假设**已撤销**（钩子只在入池计量时调用一次；钩子 panic 不再让字节永久漏记、计数悬挂）；②片锁中毒时按 `PoisonError::into_inner` 尽力回卷、不 panic（析构期数据已不可信，「拒绝归还」严格更差；若在 unwind 中 panic 还会 abort 进程）——这是「记账 bug 一律 fail-fast」的唯一刻意例外。**另**：由于①，钩子已不在片锁内运行 ⇒ 片锁中毒的**毒源消失**，②保留为**防御性容忍**而非常规路径。
- **分片与计数**：分片数构造期自适应 `clamp(idle_cap, 1, 8)`（不设旋钮）；每片一把 `Mutex`，`borrowed`/`alive`/`reused` 等**热路径计数下沉进片内**（普通 `usize`、锁内读写，无跨线程原子 RMW），且每片 `#[repr(align(64))]` 独占一条 cache line（相邻片伪共享同样把 8 线程扩展比压在 1 以下）。`max`/`idle_cap` **按片均分**（余数补给前几片，各片之和恰等于配置值 ⇒「总和 ≤ 配置值」硬上界不变；`resize` 后按新配额逐片裁剪）；**配额一律在目标片锁内读**——`resize` 先 `store` 新值再逐片加锁裁剪，于是并发归还的留存裁决要么读到新值、要么其入片被紧随其后的裁剪覆盖（锁外的陈旧快照没有这条收敛路径，缩容并发归还能把 idle 永久顶在新上界之外）；`metrics()` 逐片取锁求和（O(shards)，非热路径）。借用走**线程亲和片**（亲和表按池地址分槽、每 (线程, 池) 领一个片号后固定，首个领号者拿 0 号 ⇒ 单线程行为确定；同线程多池互不覆盖）、归还**优先回 home 片**（借出时的片，LIFO 热件常驻）；home 片 idle 满时**迁入有余量的片**（`alive` 随迁、先迁入再退 home ⇒ 账面守恒不低估；迁片只发生在归还且 home 满这一情形），全池余量为零才丢弃。`degraded` 与 `constructed` 是两个独立计数，不得混账；`constructed` 等**非每借还热路径**计数仍是全局原子（miss 路径打一次，dim4 计时窗内为 0 次）。**并发消费者调参**：`idle_cap` 按片均分 ⇒ `idle_cap = 16` 在 8 片下每片仅 2 槽，而每个线程通常「1 件在飞 + 1 件常驻」即占满本片，导致归还走迁片、借出走扫片（实测 `pop_iters/op` 2.00→14.06、`ret_steps/op` 1.00→4.26，每多一步 = 一次 mutex）。多线程消费者建议 `idle_cap >= 2 × 线程数` 以维持 home 片稳态；这是**调参建议不是正确性要求**（任何合法 `idle_cap` 都保证「总和 ≤ 配置值」硬上界）。**扫片起点 = last-hit 提示（#248 B）**：借出扫片/宇宙认领/插入的起点是本线程对该池「上次命中 / 认领 / 留存」的片（`SCAN_HINT` 线程本地震存，无记录回退亲和片）——偏斜负载下热线程的对象常驻在非亲和片（hold 超过片份额时的跨片认领与迁移），从提示片起扫把「取回自己刚放下的件」从全片环扫缩到 1 锁命中；提示只在慢路径写（跨片命中 / 认领成功 / 迁移留存 / 插入留存到非起点片），借还快路径**零 TLS 写、零共享状态、零原子**（无竞争快路径不变的构造性证明 + 配对基准见 `verify/2026-12-11-roadmap/wave3-248-receipt.md`）。**公平性/饿死语义**：扫片无论起点都全片环扫不跳片 ⇒ 任一片的闲置件任何线程最终可见，无饿死；池**不承诺**「对象迁到借用方亲和片」（对象留在留存片，扫到即得——跨片对象转移 = 每借还多两次片锁，被否决；同被否决的还有全局原子 permit——ByteBudget 文档实测 4 线程 19-25x 退化、每 acquire 中央热点）。**per-shard 配额可观测**：`ObjectPool::shard_quotas()`（`#[doc(hidden)]` 诊断面）逐片读 `idle/borrowed/alive` 与当前生效份额（`ShardQuotaSnapshot`），O(shards) 取锁、非热路径——per-shard quota 行为「intentional and observable」的出口（#248 B）。
- **调用方红线**：坏对象禁还池（判定权在调用方——池不知道 `T` 是什么，处置 = `detach` 带走，r2d2 `has_broken` / Commons Pool2 `invalidateObject` 动机）；池化对象应「等重」（reset 负责容量归一，大小悬殊对象混池 = 池毒化 DoS，golang/go#23199、#27735）；`prune_idle_with_clock` 尽力而为，不构成释放失败信号；**weight 钩子/factory 同池递归 fail-fast（debug 与 release 同判，#324）**——per-thread 活动池身份栈守卫，详见下方「回调重入防护」。**字节配额**：`idle_bytes` 在共享预算池（`with_shared_byte_quota`）下是全局 held 读数、不构成按池归因——按池归因用池私有预算（`with_byte_quota`），本件刻意不引入池侧第二账本。
- **回调重入防护（weight 钩子与 factory，#324）**：weight 计量钩子与对象工厂各自维护一条 **per-thread「活动池身份栈」**（`objpool.rs` `ACTIVE_WEIGHT_POOLS` / `ACTIVE_FACTORY_POOLS`，定容数组实现、零堆分配）。**同池递归 fail-fast，debug 与 release 同判**——weight 钩子体内禁止 `acquire` / `acquire_owned` / `insert` / 触发归还**同一池**：调用用户钩子**之前**先查本池是否已在活动栈（`weight_of`，锁前递归面：钩子内同池 insert 会在任何片锁之前再次触发计量）；检查只在入池慢路径（计量仅发生在 insert/归还入槽两处），快路径零新增开销。**跨池组合（A→B）合法**：钩子内访问**另一个池**的 `acquire` / `metrics` / `insert` 不被拦（#117 语义保持）。**间接 A→B→A fail-fast**：外层身份保留在栈上，不被内层覆盖（#324 修复的单值槽盲区）。**panic 恢复**：guard RAII，钩子 panic 时 unwind 路径逐层弹出、活动栈恢复到钩子前状态，不留脏身份。**片锁取锁点的检查保留为第二道边界（仅 debug）**：拦「钩子体内取本池片锁」的读路径（如 `metrics`）；release 下该路径不受此检查保护——release 的保护范围 = 计量/构造慢路径的递归面，钩子体内取本池片锁在 release 下依赖调用方遵守契约（无死锁风险：钩子本就不持片锁）。**factory 同池递归**：factory 体内禁止同池 `acquire`/`acquire_owned`——重入链会先耗尽 `max` 正常配额、再经降级路径无限递归；借出路径在**进入 factory 之前**判重入：路径③（claim_growth 后）检查 panic 前**先回卷本路径刚认领的宇宙预留**（账面零残留）；路径④（降级）无预留可回卷，直接 fail-fast。跨池工厂组合（A factory 内借还 B）合法；并发 factory 各线程独立身份栈，互不误判。factory panic 的既有纪律不变：宇宙预留恰好回滚一次、`constructed` 保持「调用次数」口径（递归调未发生不计）、降级路径不虚构 `alive`。**ResetHook 维持线程级保守语义不变**：reset 钩子体内触发**任何**池的 reset 钩子（含跨池嵌套）都判重入 fail-fast——与 weight 钩子的按池身份判定刻意不同，不得无兼容性裁决互相"统一"。
- **insert 的显式结果 API（#324）**：`insert_report(&self, obj: T) -> InsertOutcome<T>`——`Stored`（池已收下入 idle 槽：宇宙认领 + 字节认领 + `audit Returned`）/ `Rejected(obj)`（容量因拒收：片 idle 配额 / 宇宙配额 / 字节预算全无空位，对象所有权交回，`dropped_overflow` + `audit OverflowDropped` 已记账）/ `ResetFailed`（OnReturn 相位 reset 钩子 panic，对象**已销毁**：`reset_panicked` +1，payload 就地消化不携带，与归还路径 Drop 期纪律同款——绝不把已销毁对象假装退还）。旧 `insert` 保留为兼容映射：`Stored` / `ResetFailed` ⇒ `None`（`None` 保留历史双义），`Rejected(obj)` ⇒ `Some(obj)`；需要区分「成功入槽 / 拒收交回 / 钩子失败销毁」的调用方一律改走 `insert_report`。
- **resize / 快照契约（确定性交错闸，#324）**：归还在片锁内读配额的收敛论证由两条**确定性单线程闸**钉死（配合既有 barrier stress 回归守护）——归还先按旧 cap 入槽 ⇒ 后续 resize 逐片裁剪必然覆盖；resize 先发布新 cap ⇒ 其后的归还只能按新 cap 留存（份额有余）或拒收（份额为零，跨片迁移无门）。合法中间态分账：缩 max 不夺借出——`borrowed` 短暂高于新 `max`、水位 > 1.0 属实呈现；终态收敛 Σidle ≤ idle_cap、Σalive ≤ max。metrics / shard_quotas 仍是逐面非原子快照，不作准入权威。
- **与 `memgov::PoolGuard` 的关系**：两个**独立守卫类型**（非模式变体）——`Pooled` = 对象所有权移交式借用（`DerefMut` 改参数即复用 / RAII 归还 / `detach` 永久移交），`PoolGuard` = 缓冲借用（`acquire` 超时失败语义）。`Pooled<'p, T>` 借用池、非 `'static`，带不进 `'static` 任务闭包——用 `detach()` 移交后由任务/连接自持。尺寸分档不在本件（通用池单类型）；分档 = 组合层按档多实例，见下文 **`### SizeClassPool`**。
- 决策依据 ADR 0010：issue 字面要求的「idle 槽存 `Weak`」与「复用保证」结构性矛盾（权威依据：HikariCP 弱引用只能当缓存层、Go `sync.Pool` 官方明说放弃复用保证、Rust `Weak::upgrade` 可能返回 `None`），改以**行为等价**形态交付上述三条释放路径。

### SizeClassPool — 尺寸分档池组合件（按档借还 + 档位不匹配降级）

**feature**：`pool`（默认）。一张**严格递增**档位表 + 每档一个 `ObjectPool<T>`，对外按尺寸借还。消费方形态（sing-box `common/buf/alloc.go` 十二级 `sync.Pool`，64B→64KB）：请求 64KB 却拿到 128KB 块的根因不在单池，而在缺一层选档——本件只补这层，档内借还复用 `ObjectPool` 的四路径与记账（不改单池实现）。

```rust
pub struct SizeClassStat { pub class_bytes: usize, pub pool: ObjectPoolMetrics }
pub struct SizeClassMetrics {
    pub classes: Vec<SizeClassStat>,   // 按档明细，与档位表同序同长
    pub over_max_degraded: u64,        // 超最大档的档外直构次数（独立口径）
    pub idle_bytes: usize,             // 全档 idle 常驻字节（共享预算下 = 全局 held；未配恒 0）
    pub byte_budget: usize,            // 全档共享字节预算总额（未配恒 0）
}
impl SizeClassMetrics {
    pub fn idle(&self) -> usize;         // 全档合计
    pub fn borrowed(&self) -> usize;     // 全档合计（含池内降级借出）
    pub fn class_degraded(&self) -> u64; // 全档**池内**降级合计
}

pub struct SizeClassPool<T> { /* 档位表 + 每档一个 ObjectPool */ }
impl<T: 'static> SizeClassPool<T> {
    pub fn new(class_bytes: impl IntoIterator<Item = usize>,
        per_class_max: usize, idle_cap: usize,
        factory: impl Fn(usize) -> T + Send + Sync + 'static) -> Self;
        // 非法档表 panic（空 / 含 0 / 非严格递增）；per_class_max/idle_cap 校验同 ObjectPool。
        // 字节轴 opt-out：借还路径零字节原子。
    pub fn with_byte_budget(class_bytes: …, per_class_max: usize, idle_cap: usize,
        byte_budget: usize,
        weight: impl Fn(&T) -> usize + Send + Sync + 'static,
        factory: impl Fn(usize) -> T + Send + Sync + 'static) -> Self;
        // 全档共享一份 Arc<ByteBudget> = 全局 idle 字节轴（opt-in）；
        // byte_budget == 0 panic（ByteBudget 纪律）。
    pub fn acquire(&self, need: usize) -> SizeClassHandle<'_, T>;  // 永不失败
    pub fn class_bytes(&self) -> &[usize];                         // 档位表
    pub fn metrics(&self) -> SizeClassMetrics;                     // 按档明细 + 档外降级 + 字节轴读数
}

pub struct SizeClassHandle<'p, T>(/* … */);
impl<T> SizeClassHandle<'_, T> {
    pub fn class_index(&self) -> Option<usize>;  // None = 请求超出最大档（档外直构）
    pub fn class_bytes(&self) -> usize;          // 档字节；档外直构时 = 请求字节
    pub fn is_over_max_degraded(&self) -> bool;  // 是否走档外降级直构
}
impl<T> Deref for SizeClassHandle<'_, T> { type Target = T; }  // + DerefMut；Drop 即还
```

- **向上取整选档**：`acquire(need)` 取档位表里第一个 `>= need` 的档。请求 64KB 拿 128KB 块**允许**（浪费上界 = 档位表相邻档比值）；反向（请求 128KB 拿 64KB）**不可能**——严格递增表 + 单调选档，只有「多给」。
- **归还按档归位**：句柄记**借出时的档**，Drop 回那一档的池（`ObjectPool` 的 home 片亲和照旧）；**不按对象当前容量反推档位**——对象借出期涨大后按容量反推会把大件塞回小档池（池毒化，golang/go#23199、#27735）或漂到相邻档，两种都是错账。
- **超最大档 = 档外降级直构**：按**请求字节**直接构造（`over_max_degraded` +1），不入任何档的池宇宙、归还即释放；**不静默回退到最大档**——否则「请求 1MB 拿到 64KB」成为无信号的隐式截断，调用方拿到远小于请求的对象却查不到任何线头。
- **池内降级与档外降级分账**：档内池满走的仍是 `ObjectPool` 的降级直构（读数在 `classes[i].pool.degraded`）；与 `over_max_degraded` 是两个独立计数——混账则「档位错配」与「容量不足」无法区分。`classes[i].pool.core.borrowed` 含池内降级借出（同单池口径）。
- **组合红线**：①**池化对象等重**（同档件都应是该档字节量级；`factory` 收到档字节或请求字节，按其开容量）；②**若配 reset 钩子，钩子必须把容量归一到档字节**（`Vec::clear` 不缩容量，需 `shrink_to`）——容量只涨不归则档位语义随时间漂移、按档读数与字节预算全失真。本件构造的档池走 `ObjectPool::new`（无 reset 钩子，对象状态跨借还保留）；需要归还时重置的部署自建 `ObjectPool::with_reset` 档池并自证归一——本件刻意不暴露 reset 配置面（单池钩子相位/重入/panic 纪律属单池契约，组合层再开一个调参入口会让调用方无从判断哪个生效）。
- **每档池深相同**（`per_class_max`/`idle_cap` 逐档复用；参数名即语义——**`per_class_max` 是「每档」的正常对象上界，聚合宇宙 = 档数 × `per_class_max`**，issue#248 C 命名消歧：「全池对象总数上限 = `max`」是确切误读）：档深差异化需求先改单池调参面，本件不复制第二个调参入口。`metrics()` 为 O(档数 × 分片数) 取锁求和、每次分配一个 `Vec`（档数固定、诊断面才读）。
- **全局字节轴（#248 C，opt-in）**：`with_byte_budget` 让全部档池共用同一份 `Arc<ByteBudget>`——各档留存的字节**合计** ≤ `byte_budget`（全局 idle 常驻字节轴；对象轴仍逐档独立）。opt-out = `new`：不配预算的组合借还路径**零字节原子**（`budget_admits` 的 `None` 短路）——「可选全局预算不把全局原子强加给不需要它的用户」由构造器分界兑现，成本差见 bench `size_class_acquire_drop` 两臂。
- **「某档满而他档闲」的显式策略**：**对象不跨档，字节额度跨档**——对象 admission 按档隔离（跨档移对象破坏「池化对象等重」红线：64B 件进 1KiB 档池 = 池毒化），档满即走档内降级直构；只有 idle-bytes 轴跨档共享——冷档未认领的字节额度可被热档的留存认领，热档归还遇全局字节轴满 ⇒ 容量因丢弃（`classes[i].pool.core.dropped_overflow`）。档内隔离需要硬保证时直接用 `new`（字节轴不存在）。
- **metrics 读数：共享预算下的全局镜像（G50）**：`with_byte_budget` 为全部档池注入**同一份** `Arc<ByteBudget>`——顶层 `SizeClassMetrics.idle_bytes` / `byte_budget` 是全档共享账本的汇总口（= 全局 held / total，含各档认领合计）；每档 `SizeClassStat::pool.idle_bytes` 是**同一个全局 held 的镜像读数**（含 0 留存的档同样等于全局值）——**不是按档归因，禁止按档求和**（求和 = 档数 × 全局 held 的重复计数）；按档归因需要单独的归因计量设计，当前 shared ByteBudget 账本不支持。metrics 是 O(档数 × 分片数) 的逐面快照：各档读数与顶层计数不在同一个线性化时点，非原子复合快照，不作准入权威。聚合口径分账：`idle()` = 各档 idle 合计；`borrowed()` 含档内降级借出、不含档外直构 handle；`class_degraded()` 是档内降级**累计次数**（非当前在借数）；`over_max_degraded` 是档外**尝试**累计。`idle() + borrowed()` 不构成 `K × per_class_max` 不变量，不存在「从聚合读数反推正常宇宙活件数」的读法。
- **`over_max_degraded` = 尝试计数（G50）**：超最大档的档外直构在调用 factory **之前** +1——factory panic 的尝试同样计入，不是成功交付数（与单档池 `constructed` 的调用口径同源）。档外 factory 收**原始请求字节**；池化路 factory 收**档字节**。泛型 `T` 无可供库检查的容量——「factory 产物满足请求字节」是消费方 factory 的责任，库不做等重校验。
- **类数与档位间隔 = 调用方受控资源维度（G50）**：每档一套 `ObjectPool`（含分片锁与槽位元数据）、metrics 逐档分配读数——类数 K 线性放大这些成本；档位表必须来自受信任的静态配置，不照搬不受控外部输入。向上取整只保证「不小于请求」；浪费上界完全取决于相邻档比值，任意间隔的档位表没有统一浪费上界，需要硬上界的部署应自行约束档位表比例（不硬编码未经采用方论证的常数上限）。
- **origin 档归还与等重纪律（G50）**：归还永远回**借出时的档**（origin class），不按对象当前容量反推——借出期增容的件回原档后，**下一位该档使用者会观察到超额容量**。这是「按原档归还 + 等重纪律归调用方」的已知行为，不是自动保持等重；SizeClassPool 刻意不暴露 reset 配置（见上方组合红线），需要归还期自动归一容量/重量的部署自行组合 `ObjectPool::with_reset` 档池。

**最小示例**

```rust
use skeleton_infra::SizeClassPool;

let pool = SizeClassPool::new([64, 1024, 65_536], 4, 2, |size| Vec::<u8>::with_capacity(size));
let buf = pool.acquire(600);              // 向上取整 → 1KiB 档
assert_eq!(buf.class_bytes(), 1024);
let huge = pool.acquire(1 << 20);         // 超最大档 → 档外直构，不回退到 64KiB
assert!(huge.is_over_max_degraded());
assert_eq!(pool.metrics().over_max_degraded, 1);
```

### 最小示例

```rust
use skeleton_infra::pool::{ThreadPool, ThreadPoolTuning};
use std::sync::Arc;

let pool = ThreadPool::new(ThreadPoolTuning::new(1, 2, 8));
let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
let n2 = Arc::clone(&n);
pool.execute(move || {
    n2.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
})
.unwrap();
pool.shutdown();
pool.join();
assert_eq!(n.load(std::sync::atomic::Ordering::Relaxed), 1);
```

---

## memgov — 内存治理

**feature**：`memgov`（零外部依赖纯 std）；`pool` feature 连带启用。`MemoryPool` 特化面要求 `pool`。

### 资源上限四问 — memgov 三件

`ByteBudget` 类型住 `objpool`（根重导出 `skeleton_infra::ByteBudget`，`lib.rs` 的 `pub use objpool::…`），与 `ObjectPool` 的字节轴同源——本节从「预算」视角钉四问，池内三轴见 [§ObjectPool](#objectpool--通用对象池有状态对象reset-钩子--有界降级--分片槽位)。

| 入口 | ①覆盖群体 | ②满容量行为 | ③超配中间态与收敛 | ④读数口径 | 代码锚 |
|---|---|---|---|---|---|
| `BoundedRegistry::capacity` | 条目数（`len`），**不约束值体量** | `Eviction::Reject` ⇒ `Err(BoundError { capacity })` 且原内容不动；`Eviction::EvictOldest` ⇒ 先 `pop_first()`（首键）再插；已存在 key = 覆盖（`len` 不变，不触发淘汰） | 否：判定与插入同函数内完成，`len <= capacity` 恒成立；`Clone` 是深拷贝，副本容量语义逐句柄独立 | `len()` / `capacity()`；`BoundError.capacity` 回报撞上的上界 | `memgov.rs`（`BoundedRegistry::new`、`BoundedRegistry::insert`） |
| `MemoryPool::max` | `created` = idle 槽 + 借出在外 + **工厂创建中预留**（issue#100；**槽位锁内** check-and-act：`inner.created < inner.max`） | 闲槽空且 `created == max` ⇒ condvar park 至调用方期限，到期 `Err(PoolAcquireTimeout)`（`Duration::ZERO` = 非阻塞尝试）；有配额空位则工厂**锁外**新建（panic 经配额回滚后原样传播） | 是：`resize` 缩容只弃超限 idle（`created` 同步递减），借出句柄不受影响 ⇒ `created` 可短时 > 新 `max`，随归还跌破（丢弃路径 `created -= 1`） | `metrics().core`：`max` 当前配置 / `idle` 闲槽 / `borrowed` 在外（**不含**在途工厂预留）/ `dropped_overflow` 容量因丢弃累计 / `watermark = borrowed / max`；`MemoryPoolMetrics.idle_cap` 单列；创建中数量 = `metrics().in_flight`（#248 D 显式化；逐面快照口径，`feature = "testing"` 下亦可经 `slot_snapshot().created − idle − borrowed` 反推） | `memgov.rs`（`MemoryPool::acquire`，内含 `created < max` 槽位锁内判决） |
| `MemoryPool::idle_cap` | 闲槽上限（收回留裁决） | 归还时判 `idle < idle_cap && idle + borrowed < max`；不满足 ⇒ 对象析构 + `created` 配额回吐 + `dropped_overflow` +1 | 仅账本瞬窗：缩容在同一临界区 `truncate` idle，`PoolBase` 账本更新跟在槽位锁之后（一次 `note_idle_delta` 延迟）——是读数时序，不是容量击穿 | `MemoryPoolMetrics.idle_cap` = 当前配置（resize 可调） | `pool.rs`（`PoolBase::note_return`，裁决）、`memgov.rs`（`PoolGuard::drop` 经 `note_return_with`，调用点） |
| `ByteBudget::total` | **仅 idle 常驻字节**（多池共享同一份 `Arc<ByteBudget>` 时 = 各池 idle 之和） | `try_take` 单字原子 CAS check+act（无锁）：余额不足返回 `false`，调用方按容量因丢弃；`n == 0` 恒 `true`（未启用计量面的调用点短路） | 否：`held <= total` 恒成立（总额构造期定死、不可 resize）；借出 / prune / resize 裁剪经 `give_back` 回卷，下溢 = 记账 bug ⇒ panic | `total()` 总额、`held()` 已认领、`available()` 余额；共享预算下 `ObjectPool::metrics().idle_bytes` = 全局 held，**不构成按池归因** | `objpool.rs`（`ByteBudget::try_take`、`ByteBudget::total`） |

- **观测面 ≠ 准入面**：`CountingAllocator::live_bytes` 一类读数是进程级观测（含测试框架自身分配），不能当池的准入判据；准入/裁决只有三处 check-and-act——`created < max`（槽位锁内，`memgov.rs` 的 `MemoryPool::acquire`）、`idle < idle_cap && idle + borrowed < max`（槽位锁内，`pool.rs` 的 `PoolBase::note_return`）、`held + n <= total`（单字原子 CAS，`objpool.rs` 的 `ByteBudget::try_take`）。`metrics()` 全是纯读数。

### 计数分配器与泄漏断言

```rust
pub struct CountingAllocator;   // #[global_allocator] 仅测试/基准侧声明，发布构建不声明=零开销
impl CountingAllocator {
    pub fn live_bytes() -> usize;    // O(1)
    pub fn live_allocs() -> usize;   // O(1)——净存活计数（gauge）
    pub fn peak_bytes() -> usize;    // 仅串行上下文有效（并行测试的他测分配计入读数）
    pub fn reset_peak();
    pub fn total_allocs() -> usize;    // 历史累计成功分配，只增不减（counter）
    pub fn total_deallocs() -> usize;  // 历史累计释放，只增不减（counter）
}

pub struct LeakGuard { /* … */ }
impl LeakGuard {
    pub fn arm() -> Self;            // 记基线；无计数分配器时 enabled=false 全 no-op（诚实降级）
    pub fn check(&self) -> Result<(), LeakReport>;  // allocs/bytes 回基线=Ok
}
pub struct LeakReport { pub allocs_delta: isize, pub bytes_delta: isize }

pub fn expect_empty<K: Ord, V>(reg: &BoundedRegistry<K, V>);  // 非空即 panic（判据二）
```

Drop 兜底尽力而为、**绝不 panic**：只做 best-effort stderr 写入（可失败、忽略错误，写不出去即放弃诊断——unwind 期尤其不能升级成二次 panic），**规范用法=测试尾显式 `check()`**/`expect_empty`/fx 侧 `expect_body_idle`。判据三（任务面）在 `FxScope::expect_body_idle`（任务体结束口径）；要「跟踪集合已完全收割」的更强判据用 `expect_fully_reaped_idle`。

**churn 口径（live × total 联用判级）**：窗口 churn = `total_allocs(t2) − total_allocs(t1)`。live 净额对「即用即还」恒 0——净 0 无法区分「真零分配」与「同量 churn」；联用：live 平 + total 增 = 高 churn 零泄漏，两者皆平 = 窗口真零分配。realloc 成功按「换块」计（total 两面各 +1；live 面不动）。total_allocs 与 total_deallocs 差值长期不等 = 累计泄漏/外部遗忘面。

**LeakGuard 全进程快照边界（G43-D1）**：baseline/check 读全进程 LIVE 计数器——无线程/任务归因，不是线程局部/作用域 leak profiler。armed 窗口必须静止（quiescent）或由调用方外部串行化：窗内他线程分配计入 delta（误报形态）、他线程释放可抵消真泄漏（漏报形态）——Err/Ok 都只是全进程净额，非归因证据。钉测 = `skeleton-infra/tests/g43_leakguard_window_bounds.rs`（误报/抵消/两态三测）。

**Weak 计活 trade-off（#259，既有口径引述）**：判据是分配账非可达引用账——strong 归零但 Weak 悬置时 ArcInner 分配计活，禁改 strong_count 口径（`tests/memgov.rs` 既有钉测）。

**计数器语义边界（G43-D4）**：Relaxed 序仅作计量观测面，不提供跨计数器同步、不构成事务快照；usize 回绕属运行寿命极限场景，不为此引入热路径锁。

### BoundedRegistry — 有界注册表

```rust
pub enum Eviction { Reject, EvictOldest }
pub struct BoundError { pub capacity: usize }

#[derive(Clone)]   // deep-copy 值容器（非共享句柄）；运行期只读共享用 Arc<BoundedRegistry> 外包
pub struct BoundedRegistry<K: Ord, V> { /* BTreeMap + 边界 + 策略 */ }
impl<K: Ord, V> BoundedRegistry<K, V> {
    pub fn new(max: usize, evict: Eviction) -> Self;   // max==0 panic
    pub fn insert(&mut self, k: K, v: V) -> Result<(), BoundError>;
    pub fn get(&self, k: &K) -> Option<&V>;
    pub fn get<Q: ?Sized + Ord>(&self, k: &Q) -> Option<&V> where K: Borrow<Q>;  // 零分配查找
    pub fn get_mut(&mut self, k: &K) -> Option<&mut V>;   // 只回值面：键面类型级不可达（改键破坏确定序）
    pub fn remove<Q: ?Sized + Ord>(&mut self, k: &Q) -> Option<V> where K: Borrow<Q>;  // 与 get/get_mut 同形借用纪律：String 键以 &str 摘除零分配（issue#8）
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn capacity(&self) -> usize;
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> + '_;   // 升序确定序
}
```

「上限+策略必填」由构造签名类型强制。已存在 key=覆盖（len 不变，不触发淘汰）；满：Reject→`Err(BoundError)`（原内容不动）/ EvictOldest→先 `pop_first`（首键）再插。`Clone`=deep-copy（map/max/evict 同拷，两句柄独立，容量语义逐句柄保持）。K 契约：K 须单调指派（序号/时间戳键）语义=逐最旧；乱序如实退化为 EvictMinKey（不静默补偿）。LRU/TTL 精确语义在 [`cache`](#cache--lruttl-缓存)。**资源语义（G43-D5）**：容量构造期定死；满额由策略显式裁决（Reject=fail-closed Err，EvictOldest=先 `pop_first` 再插），禁静默超额。无内部锁：evicted/removed 值在调用方线程公共调用点同步析构（用户 Drop 在内部锁内重入面结构性不存在；宿主自包 Mutex 的重入纪律归宿主）。借用形 get/get_mut/remove 零分配；remove 腾位后同键可重插，Reject 语义不被 remove 改写。钉测 = `skeleton-infra/tests/g43_registry_resource_edges.rs`（capacity=1 churn/reject 两测）+ `tests/memgov.rs` 既有零分配锚。

### MemoryPool — 内存池特化（pool feature）

```rust
pub struct MemoryTuning { pub max: usize, pub idle_cap: usize }
pub struct MemoryPoolMetrics { pub core: PoolMetrics, pub idle_cap: usize, pub in_flight: usize }  // Borrow<PoolMetrics>
// in_flight = created −（槽内 idle + 已交付借出），饱和减法——工厂在途预留显式可观测（#248 D，
// 逐面快照口径，与 idle/borrowed 非同一时刻复合快照，诊断不作裁决）。
pub struct PoolAcquireTimeout;   // Copy；Display 面错误

#[repr(C)]
pub struct MemoryPool<T, F = fn() -> T> { /* PoolBase + 槽位锁 + condvar + 垫片 */ }
impl<T, F: Fn() -> T> MemoryPool<T, F> {
    pub fn new(max: usize, idle_cap: usize, factory: F) -> Self;   // 非法边界 panic
    pub fn acquire(&self, timeout: Duration) -> Result<PoolGuard<'_, T>, PoolAcquireTimeout>;
    pub fn resize(&self, tuning: MemoryTuning) -> Result<(), PoolResizeError>;
    pub fn metrics(&self) -> MemoryPoolMetrics;
    pub fn take_audit_events(&self) -> Vec<PoolAuditEvent>;
}
// 另实现 skeleton::pool::PoolManaged（Tuning=MemoryTuning, Metrics=MemoryPoolMetrics）

pub struct PoolGuard<'p, T>(/* … */);
impl<T> Deref for PoolGuard<'_, T> { type Target = T; }        // Deref + DerefMut
impl<T> Drop for PoolGuard<'_, T> { /* Drop 即还；禁手动还（armor #26） */ }
```

三参封顶：max/idle_cap 在 `MemoryTuning`（resize 可调）；获取超时逐调用必填（D21——拿不到=显式 `PoolAcquireTimeout`，`Duration::ZERO` = 非阻塞尝试），结构上不存在无限等模式。闲槽直取 LIFO；空槽且配额未满则工厂**锁外**新建（panic 经配额回滚后如实传播）；否则 condvar park 至期限（零自旋）。归还：闲槽未满留存，槽满对象析构+配额回吐。并发形态：锁不嵌套（账本锁与槽位锁顺序各取）；`#[repr(C)]` + `align(64)` 垫片防伪共享。

**预留显式状态模型（#248 D）**：一次借出经三态——`reserved`（席位已在槽位锁内 check-and-act 占住，`created < max` ⇒ `created += 1`）→ `factory`（**锁外**构造，席位持续被占 ⇒ 并发 acquire 不会超卖；panic ⇒ `reserved` 回滚（`created -= 1`）+ 唤醒一个等待者 + panic 原样传播）→ `commit`（交付给调用方：席位转「已借出」，`borrowed +1`）。归还 = 账本锁内裁决 + 同区提交槽位/配额回吐（issue#98：按旧边界批准、缩容后才入槽的窗口不存在）；`resize` 缩容**不撤销**已取得的席位（在途工厂跑完并交付，`created` 短时 > 新 `max`，随归还收敛——`tests/pool_budget_axes.rs::memory_pool_resize_racing_in_flight_factory_seat_survives_and_converges` 钉死）。回调（审计）与对象析构一律在全部内部锁**之外**（issue#99）。

**缺口腿证据（#320，`tests/g44_resize_inflight_barriers.rs`）**：① expand×在途工厂 barrier——扩容 `notify_all` 即时唤醒 park 等待者凭新 `max` 新建，已预留席位不撤销，全员归还后五读数收敛（`created==idle+borrowed`、`in_flight==0`、边界=新配置）；② 工厂 panic payload 原样传播（`&str` 逐字 downcast）且回滚唤醒等待者凭回吐席位**新建**（全程无归还路径参与，唤醒只能来自回滚 `notify_one`）；③ 在途预留挡 admission——快照面「零占用」时容量裁决仍按槽位真值超时拒绝（metrics 快照不作 admission decision 的反例钉）；④ 归还溢出丢弃路径的对象 `Drop` 重入 `resize`/`metrics`/`acquire` 无自锁（缩容弃置腿在 `tests/memory_pool.rs`）；⑤ PoolAudit `Resized` 回调在 `resizing`/槽位/base core 三锁全空闲处发射（`resize_locks_free` 直接证据）且重入三公开入口不死锁。判别力锚：①② 两腿以「等待者等满自身期限送达假」钉回滚/唤醒缺失（变异自证红后还原），不依赖 resize 后的即时窗口读数（notify 已发后该窗口竞态不可靠）。

**ReturnGate — 归还窗口闸（testing-only，#259/#321）**：仅 `memgov+pool+testing` 同时启用编译存在（生产构建无类型、无分支、零热路径成本——双面 rlib 符号证据 `ReturnGate::` mangled 符号生产面 0 / testing 面 35）；`#[doc(hidden)]`，不进生产 API 面。协议：`arm` 清 `entered` 并置 `armed` → 归还线程 park 在「core 已裁决、槽位未提交」pre-commit 窗并置位 `entered` → `wait_entered` OS 时钟 Condvar 有界等待（非 sleep）→ `release` 清 `armed` + notify 放行（后续归还不 park）；`release` 不清 `entered`，负等待前须先 `arm` 清痕。测试纪律：每个 park 测试必须 RAII `ReleaseOnDrop` 兜底（断言 panic 时栈展开放行归还线程，失败路径无悬挂线程）+ worker join；同一池的 gate 是共享单实例，多 returner 禁共用同一 armed 窗口；gate poison = 夹具内部 panic，fail-fast。证据：`tests/return_gate.rs`（状态机三测，#259）+ `tests/g45_gate_raii_release.rs`（RAII unwind 放行、零期限 deadline 兑现，#321）。

### 最小示例

```rust
use skeleton::pool::PoolManaged;
use skeleton_infra::memgov::{MemoryPool, MemoryTuning};
use std::time::Duration;

let pool: MemoryPool<Vec<u8>> = MemoryPool::new(4, 2, Vec::new);
let mut buf = pool.acquire(Duration::from_millis(10)).unwrap();
buf.push(7);
assert_eq!(pool.metrics().core.borrowed, 1);
drop(buf); // RAII：Drop 即还（禁手动还）
assert_eq!(pool.metrics().core.idle, 1);

// 管理面：动态调参 + 池域审计流（票据 Drop 即关流）
pool.resize(MemoryTuning { max: 8, idle_cap: 4 }).unwrap();
let mut kinds = Vec::new();
let ticket = PoolManaged::subscribe_audit(&pool, move |e| kinds.push(e.kind));
let again = pool.acquire(Duration::from_millis(10)).unwrap(); // 复用同一件
assert_eq!(&*again, &[7]);
drop(again);
drop(ticket);
```

- `acquire` 的超时（#116）：`now + timeout` 超出 `Instant` 表示范围 ⇒ 按「无实际期限」等待（`Condvar` 无超时路径，不 panic、不忙等）；有限超时仍按同一绝对期限回环复判。空闲命中/工厂创建/伪唤醒复判共用同一策略。

### alloc_site — 分配站点目录（issue#6，2026-10-30）

**feature**：`memgov`。**依赖面**：纯 std。按站点归集资源计数的机制层：**编译期静态表注册**（`alloc_sites!` 宏，常量初始化——无 ctor/无惰性）+ 每站点原子计数/独立开关 + 全局闸一把切 + `&'static str` 查表零分配。

```rust
pub struct AllocSite { pub name: &'static str }              // count/enabled 私有原子
impl AllocSite {
    pub const fn new(name: &'static str) -> Self;            // 手工组表口
    pub fn bump(&self);                  // 全局开 && 站点开 ⇒ fetch_add(1, Relaxed)；关 ⇒ 零写入
    pub fn count(&self) -> u64;          // Relaxed load（单调计数器，无跨变量因果需求）
    pub fn set_enabled(&self, on: bool); // 站点闸：关 ⇒ 旁路，历史计数保留（清零走 reset）
    pub fn is_enabled(&self) -> bool;
    pub fn reset(&self);                 // 测试/基准复用
}
pub fn set_global_enabled(on: bool);     // 全局闸：默认开，关 ⇒ 所有站点一刀切零写入
pub fn global_enabled() -> bool;
pub fn find(table: &'static [&'static AllocSite], name: &str) -> Option<&'static AllocSite>;

#[macro_export] macro_rules! alloc_sites { /* 见下 */ }
```

宏（站点登记唯一口；每次调用生成**独立**静态表，表间互不干扰——与 `skeleton::lint` 的进程级全局注册表性质相反，测试隔离天然成立）：

```rust
alloc_sites! {
    pub static ADOPTER_SITES = {
        CONN_ACCEPT,      // 生成 pub static CONN_ACCEPT: AllocSite（名字 = stringify!）
        CONN_RECYCLE,
    };
}
// ADOPTER_SITES: &[&AllocSite]——声明序 = 枚举序（const 数组，编译期定死，跨平台稳定）
```

**坑面 armor（8 条，`src/alloc_site.rs` doc + `tests/alloc_site.rs` 双处钉死）**：①单调计数器 `Relaxed` 足够（无发布语义对象）②开关检查序先全局后站点（全局关一刀切最廉）③禁用路径**零写入**不脏缓存行（语义是「开关」非「计数为 0」）④枚举序=宏声明序 ⑤同表重名不编译期校验（`find` 返回先声明者，唯一性归采用方）⑥伪共享不预付（独立 static 布局不保证隔离；升级路径 `#[repr(align(64))]` 有证据再上）⑦bump/count/find/枚举全路径零堆分配（事件计数锚 + 仪器自检）⑧与既有面分工：`CountingAllocator`=进程级分配计数、`log-embed`=tracing 埋点不计数——本件是第三口径（按站点的应用层资源计数），不做日志不出指标格式。

**收窄**：不做阈值判定/上报/告警/序列化/站点归属映射/自动发现。

**实测**（单批，Windows 10 x64 / 16 核 / rustc 1.96.0；`cargo run --release -p udf-skeleton-infra --features memgov --example alloc_site_multidim`）：bump 全开 **5.3ns** / 关闸 **1.6–1.7ns**（计数不变=零写入证据）；find 线性 1/10/100 站点 = 5.6/22.0/160.0ns（边际 ~1.5–1.8ns/站点）；同站点 4 线程 bump **0.20x**（同一 `AtomicU64` 争用上限，设计口径登记）；宏表隔离 PASS。

---

## text — 文本处理

**feature**：常驻，零 feature 门。**依赖面**：纯 std。

```rust
pub enum DecodeStrategy { Strict, Lossy }

pub struct DecodeError {
    pub strategy: DecodeStrategy,  // 失败时所选策略
    pub bad_start: usize,          // = std Utf8Error::valid_up_to
    pub bad_end: usize,            // error_len 为 None（截断尾部）时取 bytes.len()
}

pub fn decode_bytes(bytes: &[u8], strategy: DecodeStrategy) -> Result<String, DecodeError>;
pub fn truncate_chars(s: &str, max_chars: usize) -> &str;

pub fn to_snake_case(s: &str) -> String;
pub fn to_camel_case(s: &str) -> String;
pub fn to_pascal_case(s: &str) -> String;
pub fn to_kebab_case(s: &str) -> String;
pub fn to_screaming_snake_case(s: &str) -> String;

pub fn edit_distance(a: &str, b: &str) -> usize;              // 字节面 Levenshtein
pub fn edit_distance_normalized(a: &str, b: &str) -> f64;     // 1 - dist/max_len（字节长）
```

- `decode_bytes`：显式策略禁静默 lossy 默认（信任边界默认 Strict）；Lossy 非法字节替换 U+FFFD 恒 Ok。错误=首个非法序列字节偏移区间。
- `truncate_chars`：字符边界安全截断，永不 panic；空串/短串原样返回。
- case 转换：ASCII 词界（heck 0.5 ASCII 子集语义）——分隔符=任何 ASCII 非字母数字字符；`fooBar`/`XMLHttpRequest`/`foo2Bar` 词界规则齐备；非 ASCII 字符一律按无大小写词内字符原样保留不折叠（与 heck 的 Unicode 折叠差异如实声明）。五向同内核：两趟扫描（词数+字节数）→ 精确容量一次分配，无中间 Vec。
- `edit_distance`：**字节面**契约——ASCII 输入与字符级语义一致；非 ASCII 按字节计（`"中文"` vs `"中闲"` = 3）。内存 `O(min(m,n))` 单行滚动数组恰一次分配，时间 `O(m·n)`。归一化同距 + 一次除法；两者皆空=1.0，一空一非空=0.0。

### 最小示例

```rust
use std_ext::text::{decode_bytes, truncate_chars, DecodeStrategy};

assert_eq!(decode_bytes("中文".as_bytes(), DecodeStrategy::Strict), Ok("中文".to_owned()));
assert_eq!(decode_bytes(b"\xff", DecodeStrategy::Lossy).unwrap(), "\u{FFFD}");
assert_eq!(truncate_chars("中文", 1), "中");
assert_eq!(truncate_chars("a\u{1F600}b", 2), "a\u{1F600}");
assert_eq!(std_ext::text::to_snake_case("XMLHttpRequest"), "xml_http_request");
assert_eq!(std_ext::text::edit_distance("kitten", "sitting"), 3);
```

### 实测锚（源码 doc 口径）

- `decode_bytes`：有效路径 ~48-71ns @30-130B；Strict 非法路径零分配 ~7ns（2026-10-16 批 D）。
- `truncate_chars`：~10-12ns @30 字符截 16，约 1ns/扫描字符（2026-10-17 复验）。
- case 五向 @XMLHttpRequest ≈165-178ns；snake @64B 混合 ≈600-700ns（2026-10-17 复验）。
- `edit_distance`：≈1.1ns/格——100B 对 ≈11.4µs、1KiB 对 ≈1.1ms（2026-10-17 复验）。

---

## backoff — 确定性退避

**feature**：常驻，零 feature 门。**依赖面**：纯 std。

```rust
pub fn backoff_delay(attempt: u32, base: Duration, max: Duration) -> Duration;
```

第 `attempt` 次重试前的确定性退避延迟：`attempt` 从 1 起（0 视为未重试返回 `Duration::ZERO`）；线性 `base.saturating_mul(attempt)` 饱和乘法防溢出；结果截到 `max`。**禁 jitter**（确定性回放要求）。零时钟零随机——sleep 归调用方（fx 侧 `tokio::time` / sync 侧 `std::thread::sleep`）；重试循环在 [`retry`](#retry--同步--异步重试编排)。log-embed 埋点 target `skeleton::backoff`（debug 级，纯函数域唯一埋点=派单契约显式点，勿在其上加事件）。

```rust
use std_ext::backoff::backoff_delay;
use std::time::Duration;

let base = Duration::from_millis(100);
assert_eq!(backoff_delay(1, base, Duration::from_secs(10)), base);
assert_eq!(backoff_delay(3, base, Duration::from_millis(250)), Duration::from_millis(250));
```

实测锚：纯算术常数级 ~3ns/次（`saturating_mul`+`min`，零分配零时钟；2026-10-16 批 D）。可复现基准（#293，DAR G17-D5，2026-12-17）：`cargo run -p udf-std-ext --release --example backoff_bench -- --bench`，30 臂 = attempt 1/2/4/16/u32::MAX × base 1µs/100ms × cap 未截平/恰好命中/Duration::MAX；双 black_box；实测 5–12 ns/op（criterion 0.5.1，x86_64-pc-windows-msvc，rustc 1.96.0）。性质矩阵见 `std-ext/tests/backoff_property.rs`（8 测，含 2000 组固定种子 LCG 对拍）。

---

## retry — 同步 + 异步重试编排

**feature**：常驻，零 feature 门。**依赖面**：纯 std。函数 `retry`/`retry_if`/`retry_async`/`retry_if_async` **不进 crate 根 re-export**（避免与模块名撞名），调用形 `retry::retry(...)`；类型已 re-export。

```rust
pub trait Sleeper: Clock {
    fn sleep(&self, d: Duration);   // 足额等待；欠睡=退避语义失真，实现禁静默缩短
}
// 实现：SystemClock（thread::sleep）/ MockClock（advance——虚拟推进零真实 sleep）
// 极长时长边界：SystemClock 后端只委托 thread::sleep，平台对极长时长（Duration::MAX 量级）
// 能否表达并足额睡眠属平台实现细节，本 crate 未做真实平台集成验证、不作平台承诺
//（足额等待合同语义以 `Sleeper` trait 文档为单点定义，此处不另设第二套）。跨平台
// 确定性的等待上界应经预算闸（`with_budget`）约束，不依赖极长退避一次性睡满。

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy { /* max_attempts/base/max_delay/budget */ }
impl RetryPolicy {
    pub fn new(max_attempts: u32, base: Duration, max_delay: Duration) -> Self; // 详见 Panics
    pub fn with_budget(mut self, budget: Duration) -> Self;   // 只配次数不配预算=风暴面（红线）
    pub fn with_jitter(mut self, j: JitterFn) -> Self;        // 默认 full jitter（禁关）；测试注入恒等源保确定性
}

pub enum RetryError<E> {
    Exhausted { attempts: u32, last: E },
    OutOfBudget { attempts: u32, last: E, elapsed: Duration },
}
impl<E> RetryError<E> { pub fn into_last(self) -> E; }

pub fn retry<T, E, F, S>(op: F, policy: &RetryPolicy, sleeper: &S) -> Result<T, RetryError<E>>
where F: FnMut() -> Result<T, E>, S: Sleeper;

pub fn retry_if<T, E, F, P, S>(
    op: F, policy: &RetryPolicy, sleeper: &S, retryable: P,
) -> Result<T, RetryError<E>>
where F: FnMut() -> Result<T, E>, P: FnMut(&E) -> bool, S: Sleeper;

pub trait AsyncSleeper { /* sleep(d) -> impl Future<Output = ()> + Send；调用方注入（如 tokio），零运行时依赖 */ }

pub async fn retry_async<T, E, F, Fut, S>(
    policy: &RetryPolicy, op: F, sleep: S,
) -> Result<T, RetryError<E>>
where F: FnMut(u32) -> Fut, Fut: Future<Output = Result<T, E>>, S: AsyncSleeper;

pub async fn retry_if_async<T, E, F, Fut, P, S>( /* 同形 + retryable 判定 */ );
```

**红线**（armor 定案）：① jitter 默认 full（禁关——无 jitter 同拍风暴，AWS 一手实测）；② 双闸（次数+预算）缺一即风暴面；③ retry 默认假定操作幂等，非幂等禁入（文档红线，不落类型门）；④ 异步 sleep 内联 await，future drop 即全停（取消安全）。同步/异步同 policy 同语义（对照测试钉死）。

语义契约：

- **政策显式**：次数/退避/预算构造期一次定死（`Copy`，运行期只读）。`new` Panics：`max_attempts == 0`（首试不是重试，零次执行请勿调用）、`base` 为零（零退避=忙等风暴）、**`max_delay` 为零**（零上限把每次重试延迟压成 0=忙等风暴；要立即重试请不睡眠）——构造期 fail-closed。
- `max_attempts` 含首试。第 N 次失败后（且裁决放行）睡 `backoff_delay(N, base, max_delay)`；`base > max_delay` 合法（saturating 语义静默截平）。
- `with_budget`：累计耗时（注入钟口径）≥ budget 即停（`OutOfBudget` 带 elapsed）。预算闸在每次退避睡眠**之前**检查；`budget = 0` 合法=失败即停。**预算投影**（#251）：「已耗时 + 即将睡眠 ≥ budget」即停——op 恒不越过预算线执行（修复「睡过线再跑一轮」），同步/异步同语义。
- 判定器先于睡眠：`retryable` 为 false 的错误立即停（快路径零睡眠，`Exhausted.attempts` = 拒绝时的执行次数）。
- 裁决序（每次失败后、睡眠前）：次数 → 可重试 → 预算。
- **panic 非 error**：op panic 原样传播（不转 Err、不计次、不睡眠）。
- 预算测量与退避睡眠同钟（`Sleeper` 超 trait 绑 `Clock`——错配在类型层不可表达）。

```rust
use std::time::Duration;
use skeleton::clock::MockClock;
use std_ext::retry::{retry, RetryPolicy};

let clock = MockClock::new();
let policy = RetryPolicy::new(3, Duration::from_millis(100), Duration::from_secs(10));
let mut remaining = 2u32;
let op = || {
    if remaining > 0 {
        remaining -= 1;
        Err("transient")
    } else {
        Ok(7u32)
    }
};
assert_eq!(retry(op, &policy, &clock).unwrap(), 7);
assert_eq!(clock.unix_offset(), Duration::from_millis(300)); // delay(1)+delay(2)
```

实测锚（2026-10-16 批 2-b）：不可重试快路径零分配零睡眠；首试成功编排税 ~11ns/次、单次重试（含 MockClock 虚拟睡眠）~25ns/次。

---

## paths — 路径归一与基目录

**feature**：常驻，零 feature 门。**依赖面**：纯 std。事故锚：F19（std `canonicalize` Windows 返回 `\\?\` verbatim）+ F21（`..` 词法归一越根绕过 containment）。命名纪律：无 IO 归一名带 `lexical`、带 IO 归一名带 `canonicalize`，禁隐式择一。

### 词法面

```rust
pub fn normalize_lexical(path: &Path) -> PathBuf;
pub fn simplify(path: &Path) -> &Path;                            // Windows 剥 \\?\；非 Windows 恒等
pub fn canonicalize_compat(path: &Path) -> std::io::Result<PathBuf>; // fs::canonicalize + simplify
pub fn relative_to(path: &Path, base: &Path) -> Result<PathBuf, RelError>; // 目标在前基准在后（pathdiff 惯例）
pub fn ensure_inside(base: &Path, path: &Path, strategy: CaseStrategy) -> Result<(), NotInside>;

pub enum CaseStrategy { CaseSensitive, CaseInsensitive }

pub enum RelError {
    MismatchedKind { path: PathBuf, base: PathBuf },
    PrefixKindMismatch { path: PathBuf, base: PathBuf },
    NotPrefix { path: PathBuf, base: PathBuf },
}
pub struct NotInside { pub base: PathBuf, pub path: PathBuf }
```

- `normalize_lexical`：解 `.`、成对消解 `..`、统一平台分隔符。**保守语义（F21 装甲）**：绝对根处的 `..` 被吸收（POSIX `/..`≡`/`）；相对路径顶部的 `..` 保留（不臆造）；裸盘符后的 `..` 保留；**verbatim/设备路径原样返回**（其中 `.`/`..` 是字面文件名）。
- `simplify`：verbatim→legacy 剥离，dunce 1.0.5 同语义四道闸（仅 VerbatimDisk / 合法 legacy 文件名 / 非 DOS 保留名含上标变体 / UTF-16 ≤260）；不可剥离原样返回。热路径零分配。**剥离范围（G26-D2）**：`canonicalize_compat` 在 Windows **仅对可安全剥除的 `\\?\` 盘符路径**去前缀；**VerbatimUNC/DeviceNS/GLOBALROOT 保持 verbatim 原样**——`compat` 不等于「所有 verbatim 都 legacy 化」。UNC roundtrip 实测：canonicalize `\\localhost\C$\Windows` 返回 `\\?\UNC\...` 且 simplify 不剥（`std-ext/tests/g26_paths_guards.rs::unc_verbatim_roundtrip_keeps_prefix`，admin share 不可达时 feature-detected skip）。
- `relative_to`：参数序对齐 pathdiff（`relative_to(path, base)` 读作「path 相对 base」）；两侧先 `normalize_lexical` 再 `simplify` 后组件级前缀匹配；`path == base` → `Ok(".")`；失败模式全显式（禁 pathdiff 式 `Option` 静默）。
- `ensure_inside`：containment 判定（含相等），判定前两侧归一+简化；大小写策略显式参数（`CaseInsensitive` 为 ASCII 折叠，非 ASCII Unicode 折叠不在此面，如实声明上限）。
- **`CaseInsensitive` 假设与 per-directory case-sensitive（G26-D3）**：该假设目标目录处于 Windows **默认**大小写不敏感语义；目录开启 per-directory case-sensitive flag（`fsutil file setCaseSensitiveInfo`）后 `Foo`/`foo` 是不同目录，ASCII 折叠产生词法假阳性——实测复现（`g26_paths_guards.rs::case_sensitive_directory_breaks_ascii_fold`：fold 判 inside、CaseSensitive 正确区分）。该情形下结果不具备真实 containment 证明，安全用途必须 open-handle identity 终判。
- **containment 非 sandbox 与 Windows `link\..` quirk（G26-D4）**：`normalize_lexical`/`relative_to`/`ensure_inside` 纯词法：不解析 symlink、不防 TOCTOU、非 sandbox。反例实测（`g26_paths_guards.rs::symlink_dotdot_lexically_inside_but_really_outside`）：symlink 指向 base 外时，`guard/link/secret.txt` 词法判 inside、canonicalize 后在外。**Windows 实测 quirk（2026-12-17 探针）**：Win32 把 `link\..\file` 的 `..` 在 symlink 解析前按字符串词法消解（`open(link\..\存在文件)` 落到消解产物而非 link 目标父目录；POSIX 内核则先穿 symlink 再解 `..`）。即本域词法 `..` 语义与 Win32 `link\..` 真实解析一致；Windows 词法假阳性面是**纯 symlink 前缀与后续组件替换**，非 `link/..` 形态（探针产物 `verify/2026-12-17-wave3/gh-302/probe_maxpath.out`）。
- **MAX_PATH 剥离闸实测（G26-D7）**：剥离闸按**剥前全路径 UTF-16**（含 `\\?\`）计，阈值 260（保守侧）：≤260 剥、>260 保留 verbatim。实测（Windows / rustc 1.96.0，2026-12-17）：total 259/260 剥后 legacy 255/256 open OK；261 起保留 verbatim。本机 `LongPathsEnabled=1` 下 legacy 257..262 全部 open OK（>260 的 legacy 失败形态仅在 LongPaths 关闭环境出现）。套件锁定 gate 决策 + verbatim 恒 open（`g26_paths_guards.rs::verbatim_strip_gate_at_utf16_259_260_261`）；完整梯度表（258..266 × legacy open × verbatim open）见 `verify/2026-12-17-wave3/gh-302/probe_maxpath.out`。

### 家目录与 XDG（env 解析面，零 IO——不创建目录）

```rust
pub fn home_dir() -> Option<PathBuf>;    // 结果恒绝对或 None（相对锚 fail closed，#179）
pub fn config_dir() -> Option<PathBuf>;  // $XDG_CONFIG_HOME（绝对）→ $HOME/.config
pub fn cache_dir() -> Option<PathBuf>;   // $XDG_CACHE_HOME（绝对）→ $HOME/.cache
pub fn data_dir() -> Option<PathBuf>;    // $XDG_DATA_HOME（绝对）→ $HOME/.local/share
```

- XDG 语义（spec v0.8 锚定）：家锚不可解析（HOME 缺失/**相对**）⇒ `None`（链断传播，比 spec 更保守的 fail-closed）；env 值**空=未设**；**相对值=invalid 忽略**回退默认；结果过 `normalize_lexical`。**Windows 面恒 `None`**（XDG 是 Unix 约定，调用方按 None 分支处置，勿静默回退）。macOS 走本 XDG 面。
- **`home_required` 拍板（stricter-than-spec，非 spec-compliant，G26-D1）**：家锚不可解析（HOME 缺失/**相对**）时即使 `$XDG_*` 是合法绝对值也返回 None（家锚不可用即链断）。XDG spec 本身允许绝对 env 值脱离 HOME 生效；本域是有意偏离 spec 的 fail-closed 政策，勿宣传为 spec 兼容。env 面测试锁定：`std-ext/tests/g26_paths_xdg_strict.rs`（HOME absent × XDG absolute ⇒ None）；纯核矩阵在 `src/paths.rs` 单测（既有）。
- None 处置指引：**禁静默回退 cwd**——`logx::DefaultPathResolver` 在构造期显式 `Err` 即先例。
- **home lookup 措辞边界（G26-D5）**：家目录/XDG 解析面**不创建、不 canonicalize、不验证目录**（存在性/权限/owner 归调用方）；「零系统调用」不成立——Unix `$HOME` 缺失时回退 `getpwuid_r` 查询 passwd/NSS，Windows 回退 `GetUserProfileDirectory`。home lookup 与纯 XDG env 解析分开计量（本节标题「零 IO」指不创建/不改目录，非零系统调用）。
- armor 路径：relative→invalid→ignore（相对 env 值忽略回退默认）。
- **resolver 只回答路径（G26-D6）**：config/cache/data resolver 不创建目录、不检查 exists/owner/mode/symlink/本地文件系统属性。调用方在创建 socket/lock/secret 等敏感文件前必须自行验证权限、所有权与符号链接（spec 对 runtime 类目录的 0700/owner 要求同样归调用方）；本域不静默 mkdir/chmod/canonicalize。

```rust
use std_ext::paths::{ensure_inside, normalize_lexical, CaseStrategy};
use std::path::Path;

let n = normalize_lexical(Path::new("a/./b/../c"));
assert_eq!(n.components().count(), 2); // a, c
assert!(ensure_inside(Path::new("a/b"), Path::new("a/b/c"), CaseStrategy::CaseSensitive).is_ok());
assert!(ensure_inside(Path::new("a/b"), Path::new("a/c"), CaseStrategy::CaseSensitive).is_err());
```

### 实测锚（源码 doc 口径）

- `simplify`/`strip_bom` 类纯函数：零分配；`normalize_lexical` 常规路径 2 次分配（事件口径 `tests/paths_alloc.rs` 逐字钉死）。
- 梯度锚（16/128/4096 = **输入字符长度**三档，非 ns 值；各档 ns 数见采集器输出）见采集器 `examples/paths_multidim.rs`（2026-10-16 批 b1-paths）。

---

## clock — 时间源

**feature**：常驻，零 feature 门。**依赖面**：纯 std。**批 1 契约真下沉**（2026-10-18；ADR 0001）：时间源契约 `Clock`/`SystemClock`/`MockClock` 现住 `skeleton::clock`（被 scheduler/ratelimit/retry/cache/id 多域消费的核心契约住契约层）；本 crate 的 `clock` 模块只余行为件（时长格式化 + RFC 3339）。

契约面（`skeleton::clock`）：

```rust
pub trait Clock: Send + Sync {
    fn now_instant(&self) -> Instant;     // 单调测量面（单调非递减但不均匀，可前跳）
    fn now_system(&self) -> SystemTime;   // 挂钟展示面（非单调、不计闰秒、可回拨）
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;                   // std 直通

#[derive(Debug)]
pub struct MockClock { /* Mutex 内部态 */ }
impl MockClock {
    pub fn new() -> Self;                          // 起点 UNIX_EPOCH（unix_offset()==ZERO）
    pub fn advance(&self, delta: Duration);        // 只进不退；累计溢出 fail-closed panic
    pub fn unix_offset(&self) -> Duration;         // 断言用读数
}
impl Default for MockClock { /* new() */ }
impl Clock for MockClock { /* … */ }
```

- 装甲 #19（Instant vs SystemTime 混用）防线：`Clock` 双方法名强制分流，调用点名字即语义。
- MockClock 确定性语义：`now_system = UNIX_EPOCH + 虚拟偏移`（挂钟面跨运行逐位确定）；`now_instant` 锚定构造瞬间的真实时刻，只做同实例内相对比较；后退不可表达（`Duration` 无符号）；时间只在显式 `advance` 时前进（零自动前进——tokio auto-advance 陷阱的反向对表）。
- **实现者契约（normative，#284）**：自定义 `Clock` 实现必须——① 同实例 `now_instant` 全部读数来自同一条单调时间线、后续读取不得早于先前读取（允许相等、tick 不均匀、平台挂起计时语义；禁每次读取重新锚定、禁挂钟回拨混入单调口）；② 跨实例/实现/进程的 `Instant` 不承诺可比，调用方不得跨源混算；③ `now_system` 为挂钟展示/协议面，允许 NTP/管理员回拨，禁用于 elapsed/deadline（测量走 `now_instant`）；④ 两方法不构成跨方法原子双面快照，不得假定相邻两次调用原子一致；⑤ `Send + Sync` 并发安全，无未文档化静默回退。
- **MockClock 两层范围边界（#284）**：`advance` 的 checked_add 只守护 Duration 累计范围；`anchor + offset`（Instant 面）/`UNIX_EPOCH + offset`（挂钟面）的平台可表示范围由读取侧 checked_add 守护——超出即带因 panic（fail-closed，不饱和/不回绕/不静默夹紧）；Duration 可表示 ≠ 平台可表示。Instant 锚只在实例生命周期内有效；`now_system` 自 UNIX_EPOCH 起算是测试约定，不代表真实日历时间。
- **契约测试模板（#284）**：`skeleton/tests/g08_clock_contract.rs`——通用面：C1 同实例单调非递减、C2 并发读者有序（Mock 变体含并发推进者与推进不丢失断言）、C3 挂钟面不测单调只测并发安全；Mock 专属 advance 精确差值与 System 专属直通窗口不进通用模板（第三方实现无对应 API）。模板不依赖真实 sleep 作时序证明。

行为件（`std_ext::clock`，常驻）：

```rust
pub fn format_duration(d: Duration) -> String;
```

- `format_duration`：humantime 对标**去 calendar 单位**（year=365.25d 是虚构历法，只留 day=86400s 及以下）。规则：单位序 `day/h/m/s/ms/us/ns`，零分量省略，全零 `"0s"`；**截断不四舍五入**；纯整数除法无浮点；day>1 复数 `s`；`us` 用 ASCII（GBK 安全）。

### rfc3339 — RFC 3339 双向（子模块 `clock::rfc3339`）

```rust
pub fn format_rfc3339(time: SystemTime) -> String;               // 恒 Z 后缀、T 大写
pub fn format_rfc3339_seconds(time: SystemTime) -> String;       // 整秒定宽形，恒 20 字节（issue#3）
pub fn parse_rfc3339(s: &str) -> Result<SystemTime, TimeParseError>;       // 严格档
pub fn parse_rfc3339_weak(s: &str) -> Result<SystemTime, TimeParseError>;  // 宽容档

pub enum TimeParseError {
    InvalidDigit { at: usize, byte: u8 },
    InvalidFormat { at: usize },
    OutOfRange { at: usize },
    LeapSecond { at: usize },
}
```

- `format_rfc3339`：小数秒如实最小位（纳秒为零输出整秒，否则 9 位去尾零）；表示域 = current era `[0000-01-01T00:00:00Z, 9999-12-31T23:59:59.999999999Z]`，越界 fail-closed panic。
- `format_rfc3339_seconds`（issue#3 整秒定宽形）：恒 `YYYY-MM-DDTHH:MM:SSZ` 20 字节，亚秒截断（向过去取整，与 parse >9 位截断同向）；字节稳定——同秒任意亚秒恒同一字节序列（追加型日志/账本换芯面）；定宽 ⇒ 全 era 字典序==时间序（无「同 frac 位数」前提）。表示域/越界 panic 语义同 `format_rfc3339`。
- `parse_rfc3339`（严格档）：§5.6 ABNF 全集——`T`/`t`、`Z`/`z`、`±HH:MM`（强制冒号）；闰秒 `:60` RFC 合法但 std SystemTime 不计闰秒——fail-closed 拒（humantime 同输入静默截到 `:59`，本域不做）；>9 位小数秒截断；偏移换算越 era 报 `OutOfRange`。错误优先序：结构 → 数字 → 值域 → 闰秒（`at`=出错字节偏移）。
- `parse_rfc3339_weak`（宽容档/人输面）：另收空格代 `T`、无冒号偏移 `±HHMM`、缺偏移=UTC。值域语义恒同 strict。
- **表示域交集（#295）**：逻辑域 = RFC 3339 current era（0000–9999）∩ 目标平台 `SystemTime` 可表示范围（Windows 底层 FILETIME 自 1601-01-01 起算）——同一 RFC 合法日期可平台相关地 Ok/`OutOfRange`；`TimeParseError::OutOfRange` 不区分 era 越界与平台不可表示两种成因。
- **`-00:00` 信息损失（#295）**：§4.3 unknown local offset 解析值与 `Z`/`+00:00` 完全相同，unknown 标记不可从 `SystemTime` 恢复；本 API 不声称无损保留 RFC 3339 全部语义，需保留者须 opt-in 更富 API（本域不提供）。
- **有损/拒绝行为矩阵（#295）**：`:60` → `LeapSecond` Err（不塌缩 `:59`）；>9 位小数验证全部数字后向过去截断到纳秒（非四舍五入）；`.0` 全零小数 → 整秒同值；错误 `at` 恒为 UTF-8 字节偏移（非字符数）。契约测试载体：`std-ext/tests/g19_clock_contract.rs`。

```rust
use std::time::{Duration, SystemTime};
use std_ext::clock::rfc3339::{format_rfc3339, parse_rfc3339};

assert_eq!(format_rfc3339(SystemTime::UNIX_EPOCH), "1970-01-01T00:00:00Z");
let t = parse_rfc3339("1996-12-19T16:39:57-08:00")?;
assert_eq!(t, SystemTime::UNIX_EPOCH + Duration::new(851_042_397, 0));
# Ok::<(), std_ext::clock::rfc3339::TimeParseError>(())
```

### 实测锚（源码 doc 口径）

- MockClock 读取 ~11-13ns/次（2026-10-17 复验 11.3ns）；`format_duration` ~87-88ns 与量级无关，`Duration::MAX` 327ns；分配契约（#295 勘误，与 `tests/clock_alloc.rs` 实测口径一致）：全零快径与短输出（≤8 B）恰 1 次/调用，长输出（多分量/`Duration::MAX`）随 `String` 容量增长阶梯当前 1–4 次——不恒为 1 次；全路径恒 1 次需预估容量方案并经 OLD/NEW 配对证明后再宣称。
- RFC 3339 parse 0 分配（契约口径，模块 tests）。

---

## scheduler — 同步调度器

**feature**：常驻，零 feature 门。**依赖面**：纯 std。双层形态：**确定性内核**（最小堆按注入钟单调面排程，`tick` 调用线程同步点火）+ **驱动线程**（生产外挂，#337 候选 Z **Owner + Backup 双观察者 Wake Protocol**：专用 Wake Gate `Mutex` 管角色与唤醒槽位（`timer_owner`/`backup`/`waiters`），非 Condvar；`thread::park` / `thread::park_timeout` 零自旋，空堆无限 `park()` 不周期轮询，注册/取消/重臂/回收四站点 `generation++` + ≤2 定向 `unpark`；规范正典见 `docs/audit/design/337-wake-protocol/z-canonical.md`）。

- **Gate CS 白名单与 `waiters` backing 容量说明（RCC §1.2 增补状态：`NOT IMPLEMENTED / NOT MERGED`；当前实现为候选 Z 既有两阶段协议）**：当前实现的 Gate 临界区内**无 Vec backing 分配/释放**——`waiters.push` 在有空余容量时执行；worker 无固定上限，容量不足走两阶段协议：先在锁外 `try_reserve_exact` 备候选 Vec，再重取 Gate 重验证身份/状态与候选容量后执行 `append`+`swap` 安装，旧 backing 与未采用候选一律在释放 Gate 后释放（不加 Gate 内 shrink）。复杂度与内存须**分账理解**：① 单次安装中 `append` 在 Gate 内搬移 `O(当前 waiter 数)` 个指针（零分配但不等于 O(1)）；② **驻留** backing 按历史峰值保留至 `Scheduler`/`Shared` drop，实际占用精确为实测 `C_peak_actual × W_ptr`（不引入分配器超配前提时不写成无条件 `O(P_peak)` 硬上界）；③ 多发布者同时持有阶段 B 候选时，同时存活候选**个数** `K_live ≤ P_peak` 可由所有权保证（`P_peak` 为峰值并发存活 worker 数，`set_capacity` 只管任务注册数、不是 worker 上限），但聚合瞬时字节精确为 `Σ candidate_j.capacity()`——仅在额外假设分配器有界超配系数 `α`（`capacity ≤ α·target`）时，才对应**条件性估算** `O(P_peak)` 与 `O(P_peak²)`（不引入全局增长锁，参考预算非内存硬上界）。§1.2 正式白名单增补、RCC 保留候选追赶与 B4 几何倍增门槛/checked 算术仍为**独立提案 `PROPOSED`**（`docs/audit/design/337-wake-protocol/z-s12-gate-capacity-supplement.md`）；`generation`/`WorkerId` 溢出规则**已实现落地**（post-merge hardening：四站点 `generation` 经 `checked_add(1)` 递增、耗尽持 Gate 直接 `abort()` fail-stop；内部 `WorkerId` 以 `fetch_update` CAS 预留且永不回绕/复用，耗尽先于任何节点/线程创建返回 `ErrorKind::Other` 固定消息，OS spawn 失败已预留 ID 有意消耗不回滚；实施记录见 `docs/audit/design/337-wake-protocol/z-c1c2-hardening-impl.md`；`z-337`/`z-s12` 为冻结历史提案快照，其内部旧 `PENDING` 标签不代表 C1/C2 现状），持续 RCC 争用测试、Wake Gate×RCC 组合交错矩阵与 OLD↔NEW 预注册性能/内存门亦在 `z-s12` §4.4/§4.5/§3.3.1–3.3.4 作为同一 `PROPOSED` 补充提案列出（对应测试与基准尚未实现、未验收）。未获维护者批准前上述 RCC/B4 类提案内容均不作为生效规范、对应代码加固亦未落地（`generation`/`WorkerId` 耗尽加固不在此列，已落地生效）；正式尾延迟采数继续 `BLOCKED-BY-AUTH`。

```rust
#[derive(Clone)]
pub struct Scheduler { /* Arc 内脏 */ }
impl Scheduler {
    pub fn new(clock: Arc<dyn Clock>) -> Self;
    pub fn after(&self, delay: Duration, task: impl FnOnce() + Send + Sync + 'static)
        -> Result<TaskHandle, Closed>;                     // delay=0 合法（下个 tick 即火）
    pub fn every(&self, period: Duration, task: impl Fn() + Send + Sync + 'static)
        -> Result<TaskHandle, Closed>;                     // period=0 panic
    pub fn try_after(&self, delay: Duration, task: impl FnOnce() + Send + Sync + 'static)
        -> Result<TaskHandle, AdmissionError>;             // #58：触顶返回 Full（无部分插入）
    pub fn try_every(&self, period: Duration, task: impl Fn() + Send + Sync + 'static)
        -> Result<TaskHandle, AdmissionError>;             // #58：触顶返回 Full
    pub fn set_capacity(&self, cap: usize);                 // #58：0=无界（默认）；置上限后 legacy after/every 触顶 panic；#95：与 register 共锁线性化（state 锁内发布，缩容不驱逐、扩容与 0 即时）
    pub fn capacity(&self) -> usize;                        // #58
    pub fn live_registrations(&self) -> usize;              // #58：堆内待执行 + 执行中周期任务（≠ heap.len()）
    pub fn heap_len(&self) -> usize;                        // #251：物理堆条目数（含惰性墓碑；heap_len - live_registrations = 墓碑 GC 债）
    pub fn rejected_registrations(&self) -> u64;            // #58：闸关拒绝不计入（同 FxCounts::rejected）
    pub fn tick(&self) -> usize;                           // 点火全部到期任务，返回实际点火数
    pub fn next_deadline(&self) -> Option<Instant>;        // 公共口径=物理堆顶（含惰性墓碑）；驱动内部 park 锚跳墓碑
    pub fn close(&self);                                   // 幂等；回调内调用合法
    pub fn is_closed(&self) -> bool;
    pub fn panic_count(&self) -> u64;                      // L1 回调 panic + L2 fire 驱动段兜底 catch 命中计数（L3 框架步 panic 不计入）
    pub fn worker_passes(&self) -> u64;                    // 驱动循环圈数（零自旋证据）
    pub fn spawn_worker(self: &Arc<Self>) -> WorkerHandle;   // fail-visible 旧口：OS 创建失败 ⇒ 带因 panic（#87）
    pub fn try_spawn_worker(self: &Arc<Self>) -> std::io::Result<WorkerHandle>;  // #87：OS 失败原样返回 io::Error、零残留；内部 worker 标识耗尽另返回 ErrorKind::Other 固定消息（不建线程、不改开关闸）；失败后注册照常、tick() 照常点火
}

pub struct TaskHandle { /* … */ }   // RAII（Drop 即**静默** cancel——取消语义不变、不发 tracing 事件）；非 Clone；Send + Sync
impl TaskHandle {
    pub fn cancel(&self) -> bool;   // 线性化点=状态 CAS；幂等（已完成取消返 false）；显式调用发 skeleton::scheduler::cancel 事件
    pub fn detach(self);            // fire-and-forget 逃生门（消费句柄不触发 Drop-cancel；#55：只解除取消，TaskCell 随之释放，不泄漏）
}

pub struct WorkerHandle { /* … */ }
impl WorkerHandle {
    pub fn join(self);   // = close + 等线程退出；worker 侧 panic 原样重抛
}                        // 禁在驱动回调内 join 同一 worker（自等死锁）
                        // #72（维护者 03:59 定稿）：丢弃句柄（Drop）= **只停该 worker**（per-worker 停信标）
                        // ——调度器不关闸、其他 worker 与既有登记不受影响；不 join（句柄可在 worker 回调内被丢）
                        // ⇒ 不确认线程终止、不传播 worker panic。全部句柄丢弃而调度器仍开 ⇒ 注册入堆但不点火。

pub struct Closed;                  // 关闸后注册的显式拒绝
pub enum AdmissionError { Closed, Full }   // #58：拒绝原因（Full = 容量触顶）
```

语义拍板：

- **every = 锚定周期，超载退化固定延迟**：重臂锚 `prev_deadline + period`（零漂移）；回调超载（完成时刻已越过下锚）改锚 `完成时刻 + period`——无补发无追帧（tokio `MissedTickBehavior` 默认 Burst 连发追赶是坑，本件显式不采纳）。
- **FIFO 契约边界（G29-D1）**：同 deadline 条目按注册 seq 排序的 FIFO 只保证 heap pop/dispatch 预约顺序；多 worker / 并发 tick 下 callback 的 start/completion 不保证 FIFO（先 pop 的线程可能被调度暂停）。需要严格串行 FIFO ⇒ 单 worker + 单 tick owner；不引入全局 callback 执行锁。钉测 = `std-ext/tests/g29_worker_concurrency.rs::two_workers_fire_concurrently_exactly_once`。
- **cancel 线性化点 = 状态原子位**：CAS 置位成功即承诺此后不再点火；已出堆条目检查-执行窗口内落地的取消不可撤（本次照跑，文档化语义；单线程 tick 确定性面无此窗口）；执行中取消 ⇒ 周期任务不再重臂。**cancel 承诺边界（G29-D2）**：`cancel()==true` 的承诺 = 阻止未来 rearm/dispatch——fire 已过 PENDING 预检时，已提交的这次 callback 不可撤，会在 cancel 返回后才进入用户代码（非中断语义；强取消需 RUNNING 态 + 协作 cancellation token，不承诺线程级中断）。钉测 = `g29_worker_concurrency.rs::cancel_in_check_execute_window_returns_true_and_commits_single_callback`（one-shot；periodic 面 = `scheduler_interleave.rs::worker_periodic_cancel_mid_execution_stops_rearm`）。
- **close = 关闸 + 清 pending + 在途跑完**：注册显式 `Err(Closed)`；pending 全部标 Cancelled（句柄侧可见）；驱动线程随后退出。
- **close/join/Drop 屏障分层（G29-D3/D4）**：close 是 admission/queued-task barrier，**不是 in-flight completion barrier**——close 返回即完成，不等待在途回调（已出堆条目不在堆内，close 不追踪它们）。`WorkerHandle::join` = close + join 本 handle 自己的线程（含等本线程回调跑完）；join 不是 join-all——确认全部 worker 终止必须逐个 join 所有句柄。句柄 Drop 只请求本 worker stop：worker 正在长回调中时线程仍在途（回调返回后才检查停信标），确认终止/传播 panic 必须显式 join。钉测 = `g29_worker_concurrency.rs::close_returns_immediately_and_join_is_per_worker`。
- **close 后 spawn = 纯 OS 线程创建（G29-D5，决策 A）**：`try_spawn_worker` 在 close 后调用仍返回 `Ok(WorkerHandle)`，worker 首轮发现关闸即退出空转；`Ok` 不承诺「driver 已启动可处理任务」。close 与 spawn 并发同理（check-spawn race 不消除）。`Err` 分两类可区分：OS 创建失败（原样 `io::Error`）或下条身份/纪元耗尽错误。钉测 = `g29_worker_concurrency.rs::try_spawn_worker_after_close_is_pure_thread_creation_spins_out` / `close_racing_spawn_handle_terminates_regardless_of_order`。
- **身份/纪元耗尽与 backing 驻留边界（#337 post-merge hardening，已实现）**：内部 worker 路由标识在调度器生命周期内单调预留、**永不回绕、永不复用**——预留先于节点/闭包/OS 线程创建；空间耗尽时 `try_spawn_worker` 返回 `ErrorKind::Other` 与固定消息 `"scheduler internal worker id space exhausted"`（零 OS spawn 调用、零 Gate 触碰、不改 open/closed；即使已 close，耗尽也优先返回本错误），`spawn_worker` 继续带因 panic 且消息含该固定文本。OS spawn 失败保持已消耗标识**不回滚不复用**（有意空洞）。Gate `generation` 在四个通知站点统一 `checked_add(1)` 严格单调递增（写回仍先于 owner/backup 定向 unpark），`u64` 空间耗尽时持 Gate 直接 `std::process::abort()` 全局 fail-stop（不 unwind、不 poison、不被 L1/L2/L3 捕获，debug/release 语义一致，不抛未声明 panic 给宿主 `register`/`tick`/`cancel` 或 `Drop`）。`waiters` backing capacity 按历史峰值保留至 `Scheduler` drop（不在 Gate CS 内 shrink）：峰值停机 idle 后 `len()==0` 而 `capacity` 保留属合同非泄漏，drop 后随 `Shared`/`GateState` 完整释放。hardening 钉测 = `scheduler.rs::z_gen_1_boundary_normal_increment` / `z_gen_2_real_abort_subprocess`（6 上下文 normal+abort 子进程矩阵）/ `z_wid_1_u32_exhaustion_never_wraps_or_reuses_and_scheduler_stays_open` / `z_wid_2_os_spawn_failure_consumes_id_and_no_rollback` / `z_wid_3_concurrent_exhaustion_at_most_one_winner` / `z_waiters_backing_peak_retained_until_scheduler_drop`；实施与变异记录见 `docs/audit/design/337-wake-protocol/z-c1c2-hardening-impl.md`。
- **回调 panic 不杀驱动**：点火 catch_unwind 摘除 + `panic_count` 留痕；周期任务 panic 后摘除不再臂。
- **panic 覆盖三层（G29-D6 决策 B + #337 Z L3 扩展）**：三层 `catch_unwind` 分工——**L1** 包用户 callback：命中即摘除该次任务（周期任务不再重臂）并计 `panic_count`，不杀驱动；**L2** 只包 `fire` 驱动段框架兜底（不 rethrow）：命中 = 框架自身 bug，`panic_count` +1 → 死前 P6′ 交接 → 该 worker **正常 `return`**（`join` 得 `Ok(())`、不传播 panic；scheduler 不关闸，`tick` 确定性内核照常可用）；**L3** 包循环其余框架步（`reclaim_cancelled`、锚计算、时钟取样、H1–H5 握手/park，`run_one_loop_step` 外层、捕获时本线程 0 锁）：命中**不增 `panic_count`**，先经 `p6_prime_l3_safe`（单 Wake Gate 锁 + 毒化 `into_inner` 恢复、零分配、不取 State 锁、带内层 catch 失败 abort 保护）完成 P6′ 死前交接与自洽校验，再 `resume_unwind` 传播**原 panic payload**——经 `WorkerHandle::join` 原样重抛、丢弃句柄（Drop detach）时不可观察。三条终止路径（正常 stop/closed、L2 命中、L3 命中）都先经同一 P6′ 安全交接把 owner/backup/waiters 槽位与继任观察者交妥，且退出交接路径不发同步 `embed_event!`。钉测 = `g29_panic_and_memory_contracts.rs::rearm_clock_panic_is_caught_counted_and_worker_exits` / `framework_step_clock_panic_unwinds_worker_join_rethrows_not_counted`（既有）+ `scheduler.rs` 内 `t_z8b_l2_fire_panic_counted_and_p6_handoff` / `z_l3_reclaim_lock_free_fault_handoffs_and_rethrows` / `z_l3_reclaim_lock_held_state_poison_recovers_and_handoffs` / `z_l3_gate_cs_fault_gate_poison_into_inner_recovers`。
- **worker 退出无事件（G29-D7）**：teardown 有界路径禁止同步调 host subscriber ⇒ worker 退出不发事件（log-embed 域级埋点表同口径「worker 退出不埋」）；退出确认经 `WorkerHandle::join` / `panic_count` / `worker_passes` 读侧。
- **detach = 解除取消，不接管所有权**（#55）：此前用 `mem::forget` 抑制 Drop-cancel，连带永久泄漏 `Arc<TaskCell>`（周期任务的回调与捕获图随之留存）。现取消语义与所有权释放解耦——detach 后句柄照常释放，任务仍按调度照跑。
- **丢弃 WorkerHandle = 只停该 worker**（#72，维护者 03:59 定稿；#337 Z P4′ 更新唤醒机制）：句柄持 per-worker 停信标（`node.stop`），Drop 在 **Wake Gate CS** 内置位（SeqCst）并 O(1) 摘除 `waiters` 槽位（若目标当前是 `backup` 则同 CS 走 E3 重选新 backup 并 unpark 补位），随后对目标线程定向 `unpark` ×1（sticky token 封闭「判定后、park 前」窗口 ⇒ 无丢唤醒；无关 worker 不被广播惊动，owner 若在跑回调也不被中断，回调返回后入 LP-1 退位继任）；**调度器不关闸**，其他 worker 与既有登记照常。`join` 仍是显式 scheduler-wide 停机。drop **不 join**（句柄可能在 worker 自身回调内被 drop ⇒ 自等死锁）⇒ 不确认线程终止、不传播 worker panic。**无 worker 态**：全部句柄丢弃而调度器仍开 ⇒ 注册继续入堆但不点火，直到再起 worker 或 `close()`。
- **惰性墓碑**：cancel 不立即摘堆（O(1) 状态 CAS），死亡条目作墓碑暂留堆内直至弹出或阈值重建回收；但**驱动内部 park 锚跳过墓碑**（H2 读最近有效 deadline），不会为堆顶墓碑多空醒一拍。公共读侧 `next_deadline()` 刻意仍返回含墓碑的物理堆顶（公共答「堆顶是什么」，驱动内部答「下一个要醒的有效 deadline」）。
- **有界准入**（#58）：`capacity` 默认 **0 = 无界**⇒ 既有行为零变化；**不预设**有界默认值（#56 第二消费方验证前不盲设）。触顶时 legacy `after`/`every` **panic**（fail-visible；返回 `Err(Closed)` 会撒谎），typed 面用 `try_after`/`try_every` 返回 `AdmissionError::Full` 且**无部分插入**。活跃注册数口径 = 堆内待执行条目 **+ 执行中周期任务**（后者仍可能重臂）——**不等同 `heap.len()`**（墓碑不计入）。额度**恰好一次**释放：一次性点火终态、周期任务取消·关闸·panic 四条退役路径共用单一 CAS 闸门（赢家释放）。取消仍 **O(1)**（不取 State 锁、不扫堆；成功取消经 1 次 Wake Gate 有界同步，非 lock-free）；容量检查与计数同在状态锁内 ⇒ 并发注册不越上界；被拒回调**不入堆**，其捕获在堆锁外析构。
- **远期取消条目提前回收与取消通知**（#52；#109/#123 扫描纪元；#337 Z 更新 Gate 同步）：取消路径 O(1)——TaskCell 状态 CAS（锁外）赢后 `cancel_epoch.fetch_add`（锁外），随后短暂取 **Wake Gate 锁**做 `generation++` + ≤2 定向 unpark（`timer_owner`/`backup`；worker 重入 self-exclusion 只免自身冗余 unpark，不免 `generation++`）——**不取 State（堆）锁、不扫堆、无分配**，属有界 Gate 同步而非 lock-free；每次成功取消都发站点 2 通知（不限于取消 earliest-deadline），worker 醒后回 LP-1 重读跳墓碑的有效锚。CD-1/CD-2 确定性交错钉测 = `scheduler.rs` 内 `z_cancel_win_close_gate_done_before_state_drain`、`z_cancel_win_notify_gate_window_with_worker_stop`、`z_cancel_non_earliest_h3_abandons_via_generation`。**清扫重建独立于取消路径触发**（不在 `cancel`/`register` 路径重建）：代数差达 `TOMBSTONE_FLOOR=16` 才在 State 锁内只读扫描真实非 PENDING 条目，同时满足 `resident >= 16` 且 `resident * TOMBSTONE_RATIO(=4) >= total`（占比 ≥1/4）才重建（只留 PENDING），被摘条目**移出 State 锁外**析构；扫描纪元**锁内发布**（其后落地的取消推进 `cancel_epoch` ⇒ 代数差再次达标时必促成下一次扫描，不会被抹掉；自然弹出也不递减 `cancel_epoch`）。重建回收（站点 3）在释放 State 锁后经 Wake Gate 通知 owner/backup。**执行语义零变化**：已出堆检查-执行窗口内落地的取消仍不可撤、仍照跑。额度上限仍由 CAS 闸门精确管理——`cancel_epoch` 只作扫描触发与 H3 代数比对，**不是精确居留墓碑数**。
- **no-driver 墓碑回收前提（G29-D8）**：清扫只由 worker loop 或 `tick` 维护驱动（`register` 不触发 `reclaim_cancelled`）；无 driver 且无显式 `tick` 时 cancel 只即时释放 live 额度并递增取消代数，callback captures 留堆至下一次 worker 维护 / `tick` 清扫或 close——**不承诺即时回收**（要即时回收需同步清扫或显式 compact，与 cancel O(1) 互斥，本件不做）。钉测 = `g29_panic_and_memory_contracts.rs::no_driver_cancel_releases_live_but_defers_capture_reclaim`。
- **fire 事件时序（#194）**：`fire` 的 debug 事件在回调执行/终态裁决之后发（不再插在「出堆 → 回调」之间），语义是「已执行」而非「开始执行」。
- **溢出语义分层（G29-D12）**：注册 deadline `now+delay` 溢出 ⇒ 带因 panic；周期重臂锚 `prev+period` 溢出/越锚 ⇒ fallback `完成时刻+period` 固定延迟（无补发），fallback 再溢出才 panic（单调钟下锚溢出必连带 fallback 溢出，实际表现为 panic）。注册面钉测 = `scheduler.rs::register_overflow_fails_closed`（既有）。重入安全：点火在堆锁外——回调内 after/every/cancel/close 合法。
- **worker 数与 task capacity 分立（G29-D10）**：worker 数完全由宿主控制（可多起、无 API 上限；Gate 内 `timer_owner`/`backup`/`waiters` 是唤醒路由功能槽位而非诊断编号账本）；task capacity 只约束任务注册、不限制 worker 数。生产建议单 worker（多 worker 可互抢 pop；Z 用唯一 owner + 至多一名 backup 观察臂和 ≤2 定向 unpark 替代旧 Condvar `notify_all` 广播，常规唤醒无惊群放大，但多 worker 回调 start/completion 仍不保证 FIFO，见 G29-D1）；需要硬上限应另设 worker admission，不复用 task capacity。
- **时钟配对（G29-D11）**：MockClock + tick、SystemClock + worker 为强制配对；禁止虚拟钟 + 真实 OS `park`/`park_timeout` worker 组合（park 是真实 OS 等待，虚拟钟不随它流动）。钉测 = `g29_panic_and_memory_contracts.rs::mock_clock_kernel_driven_by_tick_without_any_worker`。

```rust
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use skeleton::clock::MockClock;
use std_ext::scheduler::Scheduler;

let clock = Arc::new(MockClock::new());
let sched = Scheduler::new(clock.clone());
let hits = Arc::new(AtomicU32::new(0));
let hits2 = Arc::clone(&hits);
sched
    .after(Duration::from_millis(100), move || {
        hits2.fetch_add(1, Ordering::SeqCst);
    })
    .unwrap()
    .detach();
clock.advance(Duration::from_millis(100));
assert_eq!(sched.tick(), 1);
assert_eq!(hits.load(Ordering::SeqCst), 1);
assert_eq!(sched.tick(), 0); // 一次性任务不复火
```

实测锚（2026-10-16 批 b3-scheduler，采集器 `examples/scheduler_multidim.rs`）：注册竞争下全局状态锁负扩展（~6.2M→2.9M ops/s @1→8 线程，源码 `ponytail:` 注——deadline 全序要求堆顶唯一，分片留待真实负载）；tick 确定性内核零 sleep 时间线逐毫秒断言（MockClock 语义）。**墓碑上界（#251 验证）**：取消墓碑保留 ≤ 堆 25% + 16 + 突发余量，重建摘除 ≥1/4 ⇒ 摊还 O(4)/摘除、不随全寿命注册数增长；诊断读数 `heap_len()`（`tests/scheduler_tombstone_bound.rs` 2 万级上界测试；worker 停后重启=`tests/scheduler_worker_restart.rs`）。

---

## shutdown — 停机编排

**feature**：常驻，零 feature 门。**依赖面**：纯 std。

把三现状停机面（`SyncStore::close`/`Scheduler::close`/`FxScope::shutdown`）按**注册序串行**编排：单组件 panic/超时 fail-visible 上报、不拖垮整体，最终 `ShutdownReport` 全量如实（零组件=空报告合法，`is_clean()`=true）。

```rust
pub struct ShutdownCoordinator { /* … */ }   // Arc 共享线程安全；注册窗与编排窗互斥
impl ShutdownCoordinator {
    pub fn new() -> Self;                          // 注册窗开，无默认超时
    pub fn with_default_timeout(mut self, d: Duration) -> Self;  // builder 沿 FxScope 形
    pub fn with_max_watchdogs(mut self, n: usize) -> Self;       // #54：watchdog 执行数上限（默认不限）
    pub fn live_watchdogs(&self) -> usize;                       // #54：此刻仍在跑的 watchdog 执行数
    pub fn peak_watchdogs(&self) -> usize;                       // #54：live 历史峰值
    pub fn register<F>(&self, name: impl Into<String>, shutdown: F) -> Result<(), RegisterError>
    where F: FnOnce() + Send + 'static;
    pub fn register_with_timeout<F>(&self, name: impl Into<String>, shutdown: F,
        timeout: Duration) -> Result<(), RegisterError>
    where F: FnOnce() + Send + 'static;            // 覆盖协调器默认
    pub fn shutdown(&self) -> ShutdownReport;      // 幂等；并发叫等首叫同报告
    pub fn is_shutdown(&self) -> bool;
}
impl Default for ShutdownCoordinator { /* new() */ }

pub enum RegisterError { Closed, Duplicate(String) }

pub enum OutcomeKind {
    Stopped,
    Failed { reason: String },
    TimedOut,   // 放弃等待非中断——组件线程可能仍在运行（watchdog 线程照跑如实声明）
}

pub struct ComponentOutcome { pub name: String, pub kind: OutcomeKind }

#[derive(Default)]
pub struct ShutdownReport { pub per_component: Vec<ComponentOutcome> }
impl ShutdownReport { pub fn is_clean(&self) -> bool; }
```

语义契约：

- 组件接入形状 = `register(名, 停机闭包)`，闭包内自行调用组件自己的停机 API。注册失败两态：停机已启动/完成=`Err(Closed)`；重名=`Err(Duplicate)`。
- **sync 局限如实声明**：组件闭包无中断面——超时=**放弃等待**（watchdog 线程照跑、detach、报告 `TimedOut`），不是中断；`Duration::MAX` 超时=等到底。
- **依赖注册序（caller 责任，无依赖图，G53）**：若 A 在运行时依赖 B（A 用到 B），停机注册顺序必须 **A → B**——先注册上层依赖方、后注册底层被依赖方，`shutdown()` 按注册序先停 A 再停 B（逆启动序口径）。**启动就绪顺序通常相反**（先使 B 可用，再启动 A）：注册序是关闭序，不是启动序。协调器只校验重名与注册窗口（`Duplicate`/`Closed`），**不提供依赖 DAG、拓扑排序或按名称的依赖推断**——依赖边完整性由调用方声明与维护。
- panic 装甲：组件闭包 panic（内联/watchdog 双路 catch_unwind）→ `Failed{reason}`，后续组件照跑。
- 重入装甲（双锚 ThreadId）：组件闭包内重入 `shutdown()` 就地 panic → 被编排面捕获记 `Failed`（非 HANG 无留痕）；无关线程并发叫=合法等待者等首叫同报告。
- watchdog 线程创建失败/上报通道断连：显式 `Failed`（fail-visible）。
- **watchdog 执行数有上界**（#54）：带超时组件的闭包跑在 watchdog 线程上，超时=**放弃等待、线程照跑** ⇒ 组件大量挂死时仍在跑的 watchdog 数随组件数线性增长。`with_max_watchdogs(n)` 给硬上界：**许可在 spawn 之前占用、于持有者消亡时归还**（线程退出/panic，或起线程失败时 std 丢弃闭包连带归还）⇒ 不靠手写每条分支。许可耗尽时该组件**未启动**（不 spawn 线程、不内联跑闭包），如实记 `Failed{reason: "watchdog capacity exhausted; component not started"}`——**非静默丢弃停机回调**。`live_watchdogs()` / `peak_watchdogs()` 给运营读数（区分「此刻仍在跑」与「曾堆积」）。默认**不限**（既有用户行为零变化）。
- 停机中/后注册静默丢失被 `Err(Closed)` 封死；重名静默覆盖被 `Err(Duplicate)` 封死。
- **报告三态由类型互斥且穷尽**（#249）：每组件结论恰是 `Stopped`/`Failed`/`TimedOut` 三态之一（enum 构造性互斥，无桶间串账）；报告全量如实且不回写——超时上报后组件迟到 panic **不改写**已发布的 `TimedOut`（证据 `tests/shutdown_watchdog_bound.rs` 的 `component_panicking_after_timeout_report_leaves_no_residue`）。
- **Join/detach 语义如实声明（#249）**：协调器**不 join** 超时 detach 的 watchdog 线程——`TimedOut` ≠ 中断 ≠ 终止，detach 线程寿命不受 shutdown 返回约束；许可直至底层操作真退役才归还（`live_watchdogs()` 读数即「真退役」判定面）。组件 panic（内联/watchdog 双路 catch_unwind）不留永久 in-progress：报告发布后 phase=Done，二次调用恒取同一终态报告。依赖序 = 注册序（本域唯一契约，注册方负责逆启动序注册，见本节开头）。
- **同步 telemetry 订阅器边界（G53）**：埋点订阅器是同步用户回调，在 emit 调用线程就地执行——组件超时只界组件闭包等待，**不**界 telemetry 执行时间；report 事件虽在报告提交+`Done`+唤醒之后发出（#193，并发叫者已可取同一报告），订阅器若无限阻塞仍会卡住首叫 `shutdown()` 的返回。订阅器必须 fast/non-blocking；订阅器 panic 被嵌入边界就地 contain 计数（#225），`panic=abort` 不受保护。证据 `tests/g53_telemetry_blocking.rs`（阻塞订阅器确定性用例）。
- **watchdog cap 按协调器计（G53）**：`with_max_watchdogs(n)` 只上界本协调器「已放行未收口」的 watchdog 执行数（含超时 detach 后仍在跑的），各协调器许可池彼此独立、不相加、无进程级全局闸；默认 `None`（2026-11-23 维护者拍板保持无界）。多 detached 闭包的 live/peak 对账证据 `tests/g53_watchdog_detach_matrix.rs`。

```rust,no_run
use skeleton_infra::shutdown::ShutdownCoordinator;

let coord = std::sync::Arc::new(ShutdownCoordinator::new());
coord.register("store", || { /* store.close() */ }).unwrap();
coord.register("scheduler", || { /* scheduler.close() */ }).unwrap();
let report = coord.shutdown();
assert!(report.is_clean());
```

依赖命名示例（关闭序=注册序，G53）：

```rust,no_run
use skeleton_infra::shutdown::ShutdownCoordinator;

let coord = std::sync::Arc::new(ShutdownCoordinator::new());
coord.register("service", || { /* service.close()——此刻 database 仍可用 */ }).unwrap();
coord.register("database", || { /* database.close() */ }).unwrap();
let report = coord.shutdown();
// 停机序：service 先关、database 后关（先停依赖方，再停被依赖方）。
```

---

## ratelimit — 令牌桶

**feature**：常驻，零 feature 门。**依赖面**：纯 std。对标 Guava `RateLimiter`（SmoothBursty）的「突发许可 + 恒速补充」语义面——warmup 平滑不做。

```rust
pub struct TokenBucket { /* Mutex 状态胞 + Arc<dyn Sleeper> */ }
impl TokenBucket {
    pub fn new(clock: Arc<dyn Sleeper>, capacity: f64, refill_rate: f64) -> Self;
    pub fn capacity(&self) -> f64;
    pub fn refill_rate(&self) -> f64;
    pub fn try_acquire(&self, permits: u32) -> Result<(), TryAcquireError>;
    pub fn acquire(&self, permits: u32) -> Result<(), ExceedsCapacity>;
}

pub enum TryAcquireError {
    ExceedsCapacity(ExceedsCapacity),
    Insufficient { available: f64, wait: Duration },  // wait=可满足时刻估算（≥1ns）
}
impl TryAcquireError { pub fn wait(&self) -> Duration; }  // ExceedsCapacity 无此语义返 ZERO

pub struct ExceedsCapacity { pub requested: u32, pub capacity: f64 }
```

语义拍板：

- **满桶启动**（构造即满 `capacity` 个令牌）——与 Guava 构造后 `storedPermits = 0` 的差异文档化。
- `try_acquire`/`acquire` 共享同一结算内核：锁内惰性回填 + 判定 + 扣减一次完成（线性化点=临界区内回填后判定通过那一刻）。回填是逐步 f64 累加（`tokens = min(cap, tokens + elapsed·rate)` 且推进 `last`）：单步相对误差 ≤~2ulp，跨步漂移有界不发散（满桶封顶处重置、增量低于半 ULP 时丢弃只少发），但存在可量化的累积偏差——非「零跨步误差」（误差界由 `tests/ratelimit.rs::refill_credit_error_bounded_against_true_refill_reference` 对照真实回填参考量化；补偿累加（Kahan/定点）未实现）。
- `acquire` 阻塞形态=**锁外睡到再查**（零自旋：每轮真实 park，睡粒度下限 1ns 防忙转）；睡眠绝不持锁。轮数契约：至少一轮、醒后必重检，非整纳秒换算/竞争消费/Sleeper 早醒允许多轮（`acquire_debug_rounds_match_actual_wait_timeline` 钉住），不保证恒一轮；`Sleeper::sleep` 足额等待合同单点定义于 retry.rs 的 `Sleeper` trait 文档，`SystemClock` 对 `Duration::MAX` 量级的平台表达力不在本件承诺面内。
- `acquire(0)` = 恒成功 no-op；`acquire(n>capacity)` 立即 `Err(ExceedsCapacity)`（等待也无法满足，禁静默无限等）。
- 时间面只消费单调面 `now_instant`（回拨结构性排除）；测量与睡眠同钟（`Sleeper` 超 trait 绑 `Clock`）。
- `new` Panics：`capacity`/`refill_rate` ≤0、NaN、inf（死桶/无限流不该经限流器表达）。数值域=任意**正有限**（不设最小速率门槛）；等待换算超出 `Duration` 表示范围时饱和到 `Duration::MAX`（不回绕、不 panic；`TryAcquireError::wait()` 原样返回饱和值）。
- 公平性与活性：多 acquirer 非 FIFO（无排队序，**禁暗示 FIFO**）。活性按「有限总需求」论证而非 deficit 单调（并发 waiter 同醒时先扣者增大后醒者缺口）：`refill_rate > 0`、每个请求 ≤ capacity、waiter 集合有限、且无无限新请求持续抢占时，有限总 permit demand 终被回填供给；持续新流量场景不作 FIFO/starvation-free/时限承诺。waiter 资源责任在调用方：本件无 waiter 数上限/排队/异步背压，阻塞 `acquire` 由调用方线程承载，上游闸门（semaphore/worker pool）示例见 `TokenBucket` 文档；非阻塞入口是 `try_acquire`。确定性调度证据：2/4/8 waiter 闸门 Sleeper（`gated_liveness_*`）+ 并发记账守恒（无固定宽容差版）。

```rust
use std::sync::Arc;
use std::time::Duration;

use skeleton::clock::MockClock;
use std_ext::ratelimit::TokenBucket;

let clock = Arc::new(MockClock::new());
let bucket = TokenBucket::new(clock.clone(), 2.0, 1.0);
bucket.try_acquire(2).expect("首桶满：突发预算立即可取");

bucket.acquire(1).expect("acquire 阻塞到令牌足额");
assert_eq!(clock.unix_offset(), Duration::from_secs(1));

clock.advance(Duration::from_millis(500));
let err = bucket.try_acquire(1).unwrap_err();
assert_eq!(err.wait(), Duration::from_millis(500)); // 缺 0.5 ÷ 1/s
```

---

## cache — LRU+TTL 缓存

**feature**：常驻，零 feature 门。**依赖面**：纯 std。O(1) 结构拍板：`HashMap<K, u32>` + `Vec<Slot>` arena + 槽内 `u32 prev/next` 双向链 + free list，**零 unsafe**。`K: Clone` 来源：map 与 arena 各需一份键，clone 仅发生在 insert 写路径一次——**get 热路径零 clone 零分配**。

```rust
pub struct LruCache<K, V> { /* … */ }   // K: Eq + Hash + Clone
impl<K: Eq + Hash + Clone, V> LruCache<K, V> {
    pub fn new(cap: usize) -> Self;                       // cap==0 panic
    pub fn insert(&mut self, k: K, v: V);                 // 已存在=更新+touch；满=逐 LRU 尾
    pub fn get(&mut self, k: &K) -> Option<&V>;           // touch（刷新 recency，故 &mut）
    pub fn peek(&self, k: &K) -> Option<&V>;              // 不 touch 只读
    pub fn peek_mut(&mut self, k: &K) -> Option<&mut V>;  // 更新值不刷新 recency
    pub fn contains(&self, k: &K) -> bool;                // 物理存在，不 touch
    pub fn remove(&mut self, k: &K) -> Option<V>;
    pub fn pop_lru(&mut self) -> Option<(K, V)>;
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn capacity(&self) -> usize;
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> + '_;  // recency 序（最新→最旧）
}

pub struct TtlCache<K, V> { /* … */ }    // K: Eq + Hash + Clone
impl<K: Eq + Hash + Clone, V> TtlCache<K, V> {
    pub fn new(clock: Arc<dyn Clock>, cap: usize) -> Self;  // cap==0 panic
    pub fn insert(&mut self, k: K, v: V, ttl: Duration);    // expire-after-write；ttl==0 panic
    pub fn get(&mut self, k: &K) -> Option<&V>;             // touch + 惰性过期
    pub fn peek(&mut self, k: &K) -> Option<&V>;            // 不 touch + 惰性过期（需 &mut）
    pub fn peek_mut(&mut self, k: &K) -> Option<&mut V>;
    pub fn contains(&self, k: &K) -> bool;                  // 含僵尸（不判过期）
    pub fn remove(&mut self, k: &K) -> Option<V>;
    pub fn pop_lru(&mut self) -> Option<(K, V)>;
    pub fn purge_expired(&mut self) -> usize;               // 显式清扫，返回回收数
    pub fn expired(&self) -> u64;                           // 累计惰性过期回收数
    pub fn len(&self) -> usize;                             // 物理条数（含僵尸）
    pub fn is_empty(&self) -> bool;
    pub fn capacity(&self) -> usize;
    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> + '_;  // 含僵尸，无副作用
}
```

语义拍板（Guava/moka/lru 对表）：

- get=**touch**（刷新 recency）；不 touch 读面=`peek`/`peek_mut`。
- TTL=逐条 expire-after-write（覆盖重置计时）；`now + ttl` 溢出 panic（fail-closed）。
- 双界交互：满时**先清过期再逐 LRU 尾**（过期条目永不把活条目挤出去，当清得动时）。
- 惰性过期：触碰即回收 + `expired` 计数（fail-visible，过期不是静默 None）；`len()`=物理条数（回收前僵尸占容，如实声明）。
- 时钟只消费单调面；**并发面：单线程 `&mut self` 面 + `SyncLruCache`/`SyncTtlCache` 并发薄包装（`&self`+内部 Mutex，可观察语义与单线程版一致；共享面另有**锁内用户代码边界**，见下四条；分片留待命中率证据）**。
- **用户析构在锁外**（#71）：淘汰/过期/覆盖的 `V::drop`，以及 `remove`/`pop_lru`/`retain` 移除 map 条目或取走 arena 键时的 `K::drop`，**不在共享 mutex 内执行**——就**退休面**而言临界区内只做簿记与所有权转移（`HashMap::remove_entry` 取回 map 键，连同 arena 键/值装进退休批），解锁后按显式顺序（map 键 → arena 键 → 值）析构。退休批**零堆分配**（不破「覆盖插入不得分配」锚）。**本条只覆盖析构**——临界区内仍执行键的 `Eq` 与读侧 `V::clone`（`Hash` 已移出锁，#251，见下）。
- **poison 契约拆分**（#71）：**锁外**析构 panic **不投毒**缓存（析构发生在临界区之外，缓存状态未受损）；**临界区内** panic 仍投毒并 fail-fast 带因——**包括临界区内用户 trait 的 panic**（键 `Eq`、读侧 `V::clone`；`Hash` 在锁外，#251）⇒ 键/值实现须 panic-free。
- **`K::clone` 路径结构性消失**（#80 → #251 更强形式）：map 不再存键副本（索引=预哈希桶表，键身份由槽内指纹链承载）⇒ 两阶段重验证插入机制**整体删除**，任何路径不再调 `K::clone`；`K: Clone` bound 保留（公开 API 兼容）。`remove`/`pop_lru` 仍移动出 owned `(K, V)`。
- **键 `Eq` 在锁内**（#82 剩余面，#251 收窄）：查询指纹在**取锁前**由调用方线程算好（每缓存种子化 FNV-1a 64 + 2^n 桶 + 槽内指纹链，无二次哈希层）⇒ **键 `Hash`/`Q::Hash` 全部移出锁**；锁内只剩指纹相等候选槽上的 `K::Eq`/`Q::Eq` 全键比较（指纹只做候选过滤、不当身份——`Eq` 语义未被静默改动）。键 `Hash` 重入同一缓存不再死锁（行为证明=`tests/cache_hash_reentrant.rs`，旧契约下必死锁）。`Eq`/读侧 `V::clone` 实现仍须**快、不 panic、不得重入同一缓存**。
- **读路径 `V::clone` 在锁内**（#83，共享面的显式限制）：`get`/`peek` 返 owned ⇒ `V::clone` 在内部 mutex 下执行 ⇒ 值实现须**快、不 panic、不得重入同一缓存**。与 #71 的精确对照：**#71 移出锁的是退休值的析构；读侧 `Clone` 仍在锁内**。「锁外 clone + 重验证」不可安全实现（放锁后槽位可被替换/移除/淘汰/复用 ⇒ 锁外引用不安全），而 `Arc<V>` 存储会改所有权模型（`remove`/`pop_lru` 需新增 `V: Clone` 或改返回类型）⇒ 属公共兼容性决策，留待未来大版本。
- **共享面 `Debug` 不在锁内执行用户代码**（#294）：`SyncLruCache`/`SyncTtlCache` 的 `Debug` 是**结构摘要面**——未争用时锁内只读 `len`/`capacity` 两个整数（零用户代码），争用打 `<locked>`、poison 打 `<poisoned>`，不阻塞、不自锁、不因 poison panic；输出不含条目 ⇒ 用户 `K::Debug`/`V::Debug` 不会进临界区（derive/手写条目时代的未争用臂会在锁内跑槽内键值 Debug，用户 Debug panic 即投毒；该面已消除）。条目级视图只在无锁单线程 `LruCache`/`TtlCache`。行为证据=`tests/cache_sync_debug.rs`。
- **注入 `Clock` 在锁外**（#101）：`SyncTtlCache` 的全部 `now_instant` 取样都在 cache mutex **之外**——含满插清扫用的时间快照（第二阶段**取锁前**读取，锁内只消费该不可变值）⇒ 用户 `Clock` 实现可在 `now_instant` 内重入本缓存的读面（`len`/`contains`/`get`）而不自锁、panic 也不投毒。代价：取样与取锁之间刚过期的条目留到下次惰性访问/清扫（惰性 TTL 语义，不为更晚的纳秒快照把调用方注入依赖带进锁内）。⚠️ 本条与上各条**分开记**：Clock 在锁外；键 `Hash` 也在锁外（#251）；键 `Eq` 与读路径 `V::clone` **仍在锁内**。
- **既有 API 属性未变**：`remove`/`pop_lru` 仍移动出 owned `V`、**不需要 `V: Clone`**。
- **单线程面区分**：`LruCache`/`TtlCache` 无共享 mutex，但 `Hash`/`Eq` 仍在调用方栈上同步执行。
- 构造签名类型强制「上限必填」（无默认无界构造，BoundedRegistry 同款）；满插入恒逐 LRU 尾（无 Reject 形）。

```rust
use std::sync::Arc;
use std::time::Duration;
use std_ext::cache::{LruCache, TtlCache};
use skeleton::clock::{Clock, MockClock};

let mut c = LruCache::new(2);
c.insert("a", 1);
c.insert("b", 2);
assert_eq!(c.get(&"a"), Some(&1)); // get=touch：a 变最新
c.insert("c", 3); // 满逐 LRU 尾 → 逐 b
assert_eq!(c.get(&"b"), None);

let clock = Arc::new(MockClock::new());
let mut t = TtlCache::new(clock.clone(), 4);
t.insert("k", 1, Duration::from_millis(100));
clock.advance(Duration::from_millis(99));
assert_eq!(t.get(&"k"), Some(&1));
clock.advance(Duration::from_millis(1));
assert_eq!(t.get(&"k"), None);      // 惰性过期：触碰即回收
assert_eq!(t.expired(), 1);
```

实测锚（2026-10-16 批 b4-cache，采集器 `examples/cache_multidim.rs`）：get/peek/insert ns 锚与容量梯度 100/1k/10k 见报告；TtlCache 路径净税 ~22ns = MockClock 读 ~11ns + 过期判定面之和（勿以钟锚核缓存路径成本）。

---

## fsx — 文件系统受控子集

**feature**：常驻，零 feature 门。**依赖面**：纯 std。对标 walkdir（惰性遍历形）/fs_extra（树复制）/tempfile（RAII 临时目录）各取其形，坑面装甲自有。

### 威胁模型（#252，显式声明面）

fsx **不是沙箱**。承诺面 = 独占创建原语（`create_new` 形不覆盖既有名）与 `atomic_write` 的替换语义（覆盖 symlink 目标名 = 替换链接条目本身，不写穿目标文件）。**明确不承诺**：① 路径检查与 open 之间存在 TOCTOU 窗口（检查后符号被替换的竞态不设防）；② 文件打开后其权限/指向变化不受控；③ Windows 大小写折叠（`Log.TXT` 与 `log.txt` 同名）按平台语义如实放行。调用方若以安全边界为目标，必须在自身信任边界内处理路径来源。

### walk — 惰性目录遍历

```rust
pub fn walk(root: impl AsRef<Path>) -> Walk;   // builder 即迭代器，首次 next() 才触 IO

pub struct Walk { /* … */ }
impl Walk {
    pub fn max_depth(mut self, depth: usize) -> Walk;   // 根=0；max_depth(0) 只产出根本身
    pub fn min_depth(mut self, depth: usize) -> Walk;   // 默认 0 含根
    pub fn follow_links(mut self, follow: bool) -> Walk; // 默认 false 不穿透（S1 装甲）
    pub fn sort(mut self, sort: Sort) -> Walk;
}
impl Iterator for Walk { type Item = Result<DirEntry, WalkError>; }

pub enum Sort { None, ByName }   // ByName = OsStr 字节序逐目录排序

pub struct DirEntry { /* … */ }
impl DirEntry {
    pub fn path(&self) -> &Path;
    pub fn depth(&self) -> usize;          // 根=0
    pub fn file_type(&self) -> FileType;   // 默认模式不穿透（symlink 即 symlink）
    pub fn metadata(&self) -> io::Result<Metadata>;  // 按跟随策略解读（无二次口径）
}

pub enum WalkError {
    Io { path: PathBuf, err: io::Error },
    Loop { path: PathBuf, ancestor: PathBuf },   // 仅跟随模式可达；命中即报且不下钻
}
```

symlink 环装甲：条目类型恒取 `read_dir` 不穿透类型；跟随模式全目录身份比对（Unix dev+ino / Windows canonicalize 路径）建祖先栈。**有意分歧一处**：walkdir 根路径恒穿透（文档特例），本域根路径穿透性同样遵循 `follow_links`——特例即坑，一致性优先。根不存在在首次 `next()` 以显式错误上浮（构造零 IO）；根失败只上浮一次，后续 `next()` 恒 None。

### copy_tree / rm_all / temp_dir_in / atomic_write

```rust
pub fn copy_tree(src: impl AsRef<Path>, dst: impl AsRef<Path>, links: SymlinkPolicy)
    -> Result<CopyReport, CopyError>;

pub enum SymlinkPolicy { Follow, Preserve }
// Preserve = 保 raw link text：`read_link` 原文在目标树同相对位置重建，
// **不保证解析后指向同一对象**。树内相对链接在拓扑对应时自然解析到目标树
// 自己的对应件；外部相对/绝对链接按目标落点重新解析，可能指向不同对象。
// 悬空链接 Unix 原样保留；Windows 保链需可解析出目标类型，悬空显式报错
//（平台差异申报）。需要「重写相对目标保持 resolved identity」属另一策略，
// 不改变 Preserve 既有行为。

pub struct CopyReport { pub dirs: usize, pub files: usize, pub symlinks: usize, pub bytes: u64 }

pub enum CopyError {
    Prepare { path: PathBuf, err: io::Error },                       // 零中间态
    Partial { report: CopyReport, path: PathBuf, err: io::Error },   // report=已处理量快照
    Cycle { report: CopyReport, path: PathBuf, ancestor: PathBuf },
}

pub fn rm_all(path: impl AsRef<Path>) -> Result<(), RmError>;
pub struct RmError { pub path: PathBuf, pub err: io::Error }

pub fn temp_dir_in(root: impl AsRef<Path>, prefix: &str) -> Result<TempDir, TempDirError>;

/// 临时目录创建失败（#182）：前缀非法与 IO 失败显式分立
pub enum TempDirError {
    InvalidPrefix { prefix: String, reason: &'static str },
    Io(io::Error),
}
// impl From<TempDirError> for io::Error ⇒ 既有 io::Result 调用点 `?` 零改动

pub struct TempDir { /* … */ }
impl TempDir {
    pub fn path(&self) -> &Path;
    pub fn close(self) -> io::Result<()>;            // 显式清理：清理错误返回调用方（不吞）
    pub fn close_detailed(self) -> Result<(), RmError>; // 详细版：失败带 path + 原始 io::Error
    pub fn with_drop_diagnostics(self, policy: DropCleanupDiagnostics) -> Self; // builder 形：只设本实例 Drop 诊断策略（#331）
}
/// Drop 兜底清理诊断策略（#331）：实例级 opt-out，默认 Stderr；显式 close 通道不受策略影响
pub enum DropCleanupDiagnostics { Stderr, Silent }
impl Drop for TempDir { /* rm_all；失败走可失败 stderr 写并忽略写错、上报器 panic 亦收容；不发事件（#221 §6 / #183） */ }

pub fn atomic_write(path: impl AsRef<Path>, bytes: &[u8]) -> io::Result<()>;  // fsx::atomic = Inherit
pub enum AtomicWritePolicy { Inherit, Private, PreserveExisting }
pub fn atomic_write_with(path: impl AsRef<Path>, bytes: &[u8], policy: AtomicWritePolicy) -> io::Result<()>;
```

- `copy_tree`：`dst` 必须不存在（create_dir 独占语义）；首错即停，已处理量以计数显式申报（禁静默半途）；遍历按文件名排序——报错点确定可复现；文件复制=`fs::copy` 本体语义（权限保留，时间戳不承诺）。**源根是符号链接 ⇒ `Prepare(InvalidInput)`**（`Follow`/`Preserve` 同面，#120；`dst` 不创建，不再出现「链接根被当目录、返回 `Ok(dirs:1,files:0)`」的假成功）。**落点解析后等于/位于源根内 ⇒ `Prepare(InvalidInput)`**（#108：`canonicalize` 源根 + 解析目标父 + 叶子，`..`/符号链接父一视同仁；判定在**建目标之前**，`dst` 不创建；与 `create_dir` 之间仍有 TOCTOU 窗口，已文档化，不是 OS 沙箱）。**实测修正**：`Sort::ByName` 的逐目录条目快照会把自我嵌套压成「返回 `Ok` 的半截/错位复制」——危害是**静默坏结果**而非磁盘爆掉；包含关系闸就是为此设。**元数据矩阵**：文件=内容 + `fs::copy` 权限语义；**目录只创建**（不复制源目录 mode/ACL/owner/timestamps）；owner/ACL/timestamps/xattrs/hardlink identity 一律不保留；`Follow` 拷目标内容、`Preserve` 保 raw link text（见上）。部分失败保留已处理前缀、**不自动回滚**——残留目标树由调用方 `rm_all(dst)` 收尾（行为钉面：`tests/fsx_copy_metadata_boundary.rs`）。
- **Preserve 行为矩阵**（已钉测试 `tests/fsx_symlink_preserve.rs`，Unix/Windows 分别申报）：内部相对 / 外部相对（raw 保留、resolved 指向目标侧不同对象）/ 绝对（raw 保留、解析对象恒一）/ 悬空（Unix raw 保留；Windows 显式 `CopyError::Partial`）/ dir 链接 / file 链接。Unix 臂 CI 权威闸（原生建链零特权，全矩阵通过）；Windows 臂需 symlink 特权，无特权环境打印 SKIP 证据跳过。**Windows `..`-相对申报面**：Win32 不解析含 `..` 的链接目标（创建与 `read_link` 均成功，仅穿透解析恒败 `ERROR_INVALID_NAME` ⇒ `InvalidFilename`）——`copy_link` 解析目标类型失败 ⇒ 与悬空同面的显式 `CopyError::Partial`（零中间态，Preserve 不改写目标）。Unix 全矩阵照常。
- `rm_all`：引擎=std 硬化原语（CVE-2022-21658 防护+Windows DELETE_PENDING 等待）；加 Windows 只读属性装甲（首次 `PermissionDenied` 清只读后重试恰一轮，仍败原错误上浮）。Unix 只读目录 EACCES 属 OS 语义如实上浮（不自动 chmod）。
- `temp_dir_in`：命名=前缀+pid+进程内原子序号+挂钟纳秒；创建走 `create_dir` 独占语义；**Unix 新建 0700**（umask 只能收窄），Windows 权限继承父目录 ACL（不宣称私有）。落点由调用方给定（禁系统 TEMP）。`prefix` 必须是**单个普通路径组件**：空串合法，含 `/`、`\`、`.`、`..`、绝对、盘符/UNC/verbatim 前缀 ⇒ `TempDirError::InvalidPrefix`（拒绝后零残留，#182）。**盘符/UNC/verbatim 拒绝是平台无关的**：裸 `C:`/`C:relative` 在 Unix 是合法文件名、在 Windows 是 prefix 组件，host `Path` 语义分叉不再影响判定——显式 ASCII 盘符前缀检查（`^[A-Za-z]:`）+ 分隔符拒绝，同一矩阵（`C:`、`C:relative`、`C:\`、`\\server\share`、`\\?\C:\x`）在 Unix/Windows 两端同表 `InvalidPrefix`，不静默改写（测试 `tests/fsx_prefix_matrix.rs`，无 cfg 门两平台同跑）。
- **Drop 严格 no-panic**（#183）：清理失败只做 best-effort stderr 报告——写入失败忽略、**上报器自身 panic 由 `catch_unwind` 收容**，故在既有 unwind 中 drop `TempDir` 不会二次 panic / abort；代价是诊断可能整体丢弃。要拿到清理错误请用 `TempDir::close(self) -> io::Result<()>`（错误原样返回）。两条声明上限：`panic = abort` 档收容不生效；stderr 锁被其它线程长时间持有时析构会等待该锁（未做非阻塞通道）。
- **close 失败语义**：`close`/`close_detailed` 均**消费句柄**——失败后不会由 Drop 自动二次清理，残留树归调用方恢复。`close_detailed` 失败返回完整 `RmError`（`path`=临时目录根 + 原始 `io::Error` source），可直接定位残留、修复原因后对 `err.path` 重跑 `rm_all`；旧 `close` 保持兼容（`io::Result`，**不携带 path**）——调用方需**预先保存** `path()` 才能定位残留。Drop 兜底语义不变（no-panic best-effort，NotFound 幂等，#332）。
- **Drop 诊断 opt-out（#331）**：`with_drop_diagnostics`（builder 形，消费返回 `self`）设**本实例**策略 `DropCleanupDiagnostics::{Stderr, Silent}`，**默认 `Stderr`**（现行为不变：非 NotFound 失败写 stderr；NotFound 仍幂等静默，#332）。`Silent` **只抑制该实例的 Drop 失败诊断**——清理动作照跑、失败不转成功、对其它 `TempDir` 实例零影响（**无 env/进程级开关**）；选 `Silent` 即**放弃该实例 Drop 失败的可见性**——需要错误分类/残留恢复/补救必须显式 `close_detailed()`。**显式通道不受策略影响**：`close()`/`close_detailed()` 失败仍严格经 `Result` 返回。已知取舍：Drop 诊断直写 stderr、**绕过 libtest capture**——需要断言清理结果的测试请用显式 `close` API，别依赖析构日志（行为钉面：`tests/g331_tempdir_diagnostics.rs`）。
- `atomic_write` / `atomic_write_with`：同目录临时件（write+`sync_all`）→ rename 原子替换——读者恒见旧内容或新内容，恒无半写中间态。`atomic_write` = `Inherit`（umask 新建语义，**既有行为零改动**）；`atomic_write_with` 显式策略（#215）：`Private`（Unix 临时件建时即 0600、写首字节前生效；Windows 仅父目录 ACL 继承——**best-effort 继承、非隐私保证**，父目录 ACL 非本用户独占时不构成私有）、`PreserveExisting`（Unix 以目标现有 mode 建临时件，`symlink_metadata` 不穿链接；目标缺失回落 `Inherit`；目标非普通文件 ⇒ `InvalidInput`；读 mode 与 rename 之间的并发 chmod TOCTOU 声明项；Windows ⇒ `Unsupported` 显式失败，不静默降级到 Inherit）。同名策略跨平台**不宣称等价**：Windows `Private` 不等于 Unix `Private` 的私有强度，差异如实披露。**临时件所有权**（#216）：只在 `create_new` 成功后承认所有权，失败/撞名**不删**预置路径；错误路径只清本调用创建的那一条，清理失败不掩盖原错误。其余 armor 不变：**不先删旧**（删旧引入目标缺失窗口毁掉原子性）；`to` 为已存在目录恒败；同目录临时件从根上排除跨分区 rename；父目录必须已存在（不隐式 mkdir）；并发写同目标=最后赢（rename 原子线性化）。崩溃在 rename 前留 `atomic-{pid}-{seq}{nanos}` 临时件（可识别，手扫/启动扫）。**保证分层**：成功返回承诺两级——A) **并发读者原子可见**（读者恒见旧内容或新内容，恒无半写中间态）；B) **临时件内容已 `sync_all`**（数据+元数据先于 rename）。**不承诺 C) 目录项掉电持久性**：rename 后 Unix 父目录 sync 是尽力面（Linux 有效、macOS 可能 EINVAL、Windows 无目录 fd 不做），失败不回滚已成功的 rename、也不改返回值；突然断电后目录项是否持久由平台/文件系统决定——不得把 A+B 推断成 C，需要强掉电持久性请另做 opt-in 平台方案。

```rust
use std_ext::fsx::{walk, Sort};

let mut it = walk("definitely/missing/root").max_depth(2).sort(Sort::ByName);
assert!(it.next().unwrap().is_err()); // 构造零 IO；根不存在显式上浮
```

```rust,no_run
use std_ext::fsx::temp_dir_in;

let tmp = temp_dir_in("target/tmp", "myapp-").unwrap();
std::fs::write(tmp.path().join("scratch.txt"), b"x").unwrap();
drop(tmp); // RAII：Drop 即删树
```

```rust,no_run
use std_ext::fsx::atomic_write;

atomic_write("app.json", br#"{"port":8080}"#).unwrap();
```

### 实测锚（源码 doc 口径）

- walk 分配声明：每 entry 恰 1 个自有分配（yield 的 owned DirEntry 路径本体）+每目录帧 +1 帧路径 +排序模式 +1/entry 收集缓冲（采集器 `examples/fsx_multidim.rs`，报告 2026-10-16-b3-fsx）。
- `atomic_write` 分配：每调用自有分配=临时件名 String 1 + 路径拼接 PathBuf 2；`bytes` 借用零拷贝（`examples/config_atomic_multidim.rs` 事件口径）。

---

## encode — 编解码

**feature**：常驻，零 feature 门。**依赖面**：纯 std。同信任边界哲学：显式策略、非法输入显式 Err 禁静默。

### hex（Base16，RFC 4648 §8）

```rust
pub enum HexCase { Lower, Upper }

pub enum HexError {
    OddLength { len: usize },
    InvalidDigit { at: usize },
}

pub fn hex_encode(bytes: &[u8], case: HexCase) -> String;   // 输出长度恒为输入两倍
pub fn hex_decode(s: &str) -> Result<Vec<u8>, HexError>;    // 大小写不敏感（RFC §8）
```

### base64（RFC 4648 §4/§5）

```rust
pub enum Base64Alphabet { Std, UrlSafe }   // 两表不混用：解码非本表字符显式 Err

pub enum Base64Error {
    InvalidByte { at: usize, byte: u8 },
    InvalidLength { len: usize },          // len % 4 == 1
    InvalidPadding { at: usize },
    NonCanonicalTail,                      // 尾字符未用位非零（拍板拒绝；base64 crate 0.23 默认同向）
}

pub fn base64_encode(bytes: &[u8], alphabet: Base64Alphabet, padding: bool) -> String;
pub fn base64_decode(s: &str, alphabet: Base64Alphabet) -> Result<Vec<u8>, Base64Error>;
```

- 非字母表字符（含空白/NUL）恒 Err（RFC §3.3——宽松忽略即 covert channel）；pad 形态显式验证（`=` 只许尾部 0/1/2 个且与尾组形态匹配）；no-pad 输入按 §3.2 合法变体接受。编码端尾组未用位恒零填充（canonical 承诺）。错误优先序：InvalidLength → InvalidPadding → InvalidByte → NonCanonicalTail。

### BOM 与 UTF-16

```rust
pub fn strip_bom(bytes: &[u8]) -> &[u8];   // 只剥一层 UTF-8 BOM；零分配切片

pub enum UnicodeScheme { Utf8, Utf16Le, Utf16Be, None }
pub fn detect_unicode_scheme(bytes: &[u8]) -> UnicodeScheme;
// 兼容保留，禁用于安全自动解码：FF FE 00 00（UTF-32LE BOM）被正向报成 Utf16Le、
// 00 00 FE FF 不对称地返回 None。

pub enum Utf32Endianness { Le, Be }   // 仅用于 BOM 识别与 fail-visible 上报；本域不做 UTF-32

pub enum UnicodeSchemeCheck {
    Supported(UnicodeScheme),           // UTF-8 / UTF-16LE / UTF-16BE
    UnsupportedUtf32(Utf32Endianness),  // 4 字节 UTF-32 BOM：显式 Unsupported，禁静默当 UTF-16
    None,
}
pub fn detect_unicode_scheme_checked(bytes: &[u8]) -> UnicodeSchemeCheck;
// checked 版：先识别两种 UTF-32 BOM 再识别 UTF-16/UTF-8；安全自动解码走本函数。

pub enum Utf16Endianness { Le, Be }   // 显式选择，无默认（无 BOM 的 UTF-16 端序不可判定）

pub enum Utf16Error {
    OddLength { len: usize },                 // len = 原始输入字节长度（含 BOM）
    BomMismatch { found: Utf16Endianness },   // BOM 与参数矛盾=Err，不静默按 BOM 翻转
    UnpairedSurrogate { at: usize },          // at = 原始输入字节偏移（含已剥 BOM 的 2 字节基数）
}

pub fn encode_utf16_bytes(s: &str, endianness: Utf16Endianness) -> Vec<u8>;  // 不写 BOM
pub fn decode_utf16_bytes(bytes: &[u8], endianness: Utf16Endianness) -> Result<String, Utf16Error>;
```

- **UTF-16 错误优先序（G20）**：BOM 矛盾 → 奇数长度 → 孤立代理项；错误 offset 统一为**原始输入字节偏移**（`UnpairedSurrogate.at` 含已剥 BOM 的 2 字节；是字节偏移，非 UTF-16 code-unit 或 Unicode scalar 序号——`OddLength.len` 同坐标系）。
- **decode 分配面（G20）**：输出 String 容量按 UTF-16 code-unit 数预留（body/2）——ASCII 输入恰 1 次分配；含 2/3 字节 UTF-8 标量或代理项对时输出超预留会增长（实测锚：`tests/g20_encode_contract.rs` `utf16_decode_alloc_anchors`）。两遍精确计数/最坏 3/2 预留为候选优化，未采用（避免全输入域常态过备）。
- **BOM 纪律（G20）**：编码器恒输出正文 U+FEFF（不代劳加 BOM）；decoder BOM 感知剥首层——正文开头 U+FEFF 的 roundtrip 剥为空属文档化不对称。UTF-32 输入的拒绝面是 detector（checked API 显式 `UnsupportedUtf32`）；decoder 契约是纯 UTF-16，对 UTF-32 BOM 字节按内容解码不猜测。

```rust
use std_ext::encode::{base64_encode, hex_encode, Base64Alphabet, HexCase};

assert_eq!(hex_encode(b"foobar", HexCase::Upper), "666F6F626172");
assert_eq!(base64_encode(b"foobar", Base64Alphabet::Std, true), "Zm9vYmFy");
assert_eq!(base64_encode(b"foob", Base64Alphabet::Std, false), "Zm9vYg");
```

```rust
use std_ext::encode::{encode_utf16_bytes, Utf16Endianness};

assert_eq!(encode_utf16_bytes("a中", Utf16Endianness::Le), vec![0x61, 0x00, 0x2D, 0x4E]);
assert_eq!(encode_utf16_bytes("a中", Utf16Endianness::Be), vec![0x00, 0x61, 0x4E, 0x2D]);
```

### 实测锚（2026-10-16 批 b1-encode，源码 doc 口径）

`hex_encode` ~1.37µs @1KiB / ~610-720 MiB/s @≥64KiB；`base64_encode/decode` ~710-800 MiB/s @≥64KiB；`strip_bom`/`detect_unicode_scheme` 零分配 ~1.5ns 级规模钝感；`detect_unicode_scheme_checked` 零分配（G20，前缀匹配规模钝感）。

---

## id — 时间有序 id

**feature**：常驻，零 feature 门。**依赖面**：纯 std（时间面复用 [`clock`](#clock--时间源)）。UUIDv7 确定性变体（RFC 9562 §5.7 布局逐位对表）。

```rust
#[derive(Clone)]   // Clone 廉价（Arc 句柄）；Send + Sync
pub struct IdGen { /* … */ }
impl IdGen {
    pub fn new(fingerprint: u64, clock: Arc<dyn Clock>) -> Self;  // 同指纹复用进程内单权威
    #[must_use]
    pub fn gen(&self) -> Id;          // Id 值（数值面 as_u128），恒零分配
    #[must_use]
    pub fn fingerprint(&self) -> u64; // 诊断/分片对账用
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Id(u128);   // 数值面承载排序/持久化往返（as_u128/from_u128）
impl Id {
    pub const fn as_u128(self) -> u128;
    pub const fn from_u128(value: u128) -> Self;
}
impl fmt::Display for Id { /* RFC 9562 §5.1 8-4-4-4-12 小写 hex 连字形 */ }

pub enum IdParseError { Shape, Hex }  // 非 8-4-4-4-12 形 / hex 位非法
impl std::str::FromStr for Id {       // 连字形解析（hex 位大小写不敏感）
    type Err = IdParseError;
}
```

布局（128bit 大端）：`48bit unix_ts_ms | 4bit ver=0111 | 12bit rand_a | 2bit var=10 | 62bit rand_b`。确定性变体映射：`rand_a` = 同毫秒单调 counter（基址=指纹固定派生 `指纹 >> 13 & 0xFFF`），`rand_b` = 机器指纹低 62 位。

排序保证：同指纹（全部句柄）`gen()` 数值**严格递增**（线性化点=锁内装配）；跨指纹=毫秒级时间序，同毫秒内无全局序；时钟回拨=停走不倒退（时间戳复用 `last_ms`，counter 前进保序）。

姿态（fail-closed/拍板点）：

- **同毫秒配额（4096−基址）耗尽 = fail-closed panic**（拒绝静默借位与等待活锁；等待与 MockClock 冻结语义/零自旋纪律冲突；持续率超 4M id/s 应分片指纹）。
- **counter 基址=指纹固定派生**（回放可复现优先于不可预测性）。
- **同指纹单权威注册表**：`IdGen::new` 走进程级默认 `IdRegistry`（跨句柄严格递增、零撞 id）；也可自建显式注册表——`IdRegistry::new()`（无界）/`bounded(max)`（超限返回 `RegistryFull` 拒新，**绝不淘汰**已有指纹——淘汰等于重发 id）/`open()`（从注册表恢复句柄），`IdRegistry::{len,is_empty}` 只读 population，`process_registry()` 暴露默认注册表的同一读数。指纹域集必须**有界可信**，禁逐请求/租户派生（模块文档写明）。句柄不可手搓，只能经注册表获得。
- 48bit 时间戳越界 / epoch 前挂钟：fail-closed panic。

```rust
use std::sync::Arc;
use std::time::Duration;

use skeleton::clock::MockClock;
use std_ext::id::IdGen;

let clock = Arc::new(MockClock::new());
clock.advance(Duration::from_millis(1));
let gen = IdGen::new(0xC0FFEE, clock.clone());

let a = gen.gen();
let b = gen.gen();
assert!(b > a, "同毫秒：counter 前进，严格递增");

clock.advance(Duration::from_millis(1));
let c = gen.gen();
assert!(c > b, "跨毫秒：时间序");

assert_eq!((a.as_u128() >> 76) & 0xF, 7, "RFC 9562 version 7");
let s = a.to_string();
assert_eq!(s.len(), 36, "8-4-4-4-12 标准连字形");
assert_eq!(s.parse::<std_ext::id::Id>().unwrap(), a, "FromStr roundtrip");
```

`RandomId`（`random` 门，凭据级随机源）的 `fill` 为兼容别名（`#[deprecated(since = "0.1.0")]`，#299 拆分）：raw 面用 `fill_bytes`、v4 id 面用 `fill_ids`；旧名仅为既有调用保留，不再扩展。

### 实测锚（2026-10-17，采集器 `examples/id_multidim.rs`，源码 doc 口径）

`gen()` 恒零分配（`Id` 值面 Copy 无堆）；非竞争 gen：SystemClock 端到端 ~37ns（净算术+权威锁 ~21ns 差值口径）；批量梯度 ~34ns/id 持平；`to_string()`（Display 字符串面）~590ns（展示面非热路径）；p50/p99 ~100ns。

---

## iter — 迭代器扩展

**feature**：常驻，零 feature 门。**依赖面**：纯 std。itertools 语义子集，只收编 **5 件通用最高频件**（收窄拍板，禁全家桶）；全件零分配惰性组合子。

```rust
pub fn zip_longest<A, B>(a: A, b: B) -> ZipLongest<A::IntoIter, B::IntoIter>
where A: IntoIterator, B: IntoIterator;

pub enum EitherOrBoth<A, B> { Both(A, B), Left(A), Right(B) }

pub fn interleave<A, B>(a: A, b: B) -> Interleave<A::IntoIter, B::IntoIter>
where A: IntoIterator, B: IntoIterator<Item = A::Item>;

pub fn minmax<I>(iter: I) -> MinMaxResult<I::Item>
where I: IntoIterator, I::Item: Ord;

pub enum MinMaxResult<T> { NoElements, OneElement(T), MinMax(T, T) }
impl<T: Clone> MinMaxResult<T> { pub fn into_option(self) -> Option<(T, T)>; }

pub fn dedup<I>(iter: I) -> DedupBy<I::IntoIter, fn(&I::Item, &I::Item) -> bool>
where I: IntoIterator, I::Item: PartialEq;

pub fn dedup_by<I, F>(iter: I, eq: F) -> DedupBy<I::IntoIter, F>
where I: IntoIterator, F: FnMut(&I::Item, &I::Item) -> bool;

pub fn process_results<I, F, T, E, R>(iterable: I, processor: F) -> Result<R, E>
where I: IntoIterator<Item = Result<T, E>>,
      F: FnOnce(ProcessResults<I::IntoIter, E>) -> R;

pub struct ProcessResults<'a, I, E> { /* Iterator<Item = T> */ }
```

语义锚（itertools 0.15 源码逐件对表）：

- `zip_longest`：不齐时**显式三态**而非静默截断（std `zip` 的反面）；内部 `Fuse` 双包装（非 fused 底源复活不产生错流）。
- `interleave`：`a₀ b₀ a₁ b₁ …`；一侧耗尽后**另一侧余量如实追加**（非"短尽即止"，`interleave_shortest` 未收编）。
- `minmax`：单遍成对法（2 元素 3 比较）；min 取首现、max 取末现；全等值多元素 = `MinMax(v, v)`（按**元素计数**分流，不误报 `OneElement`）。
- `dedup_by`：**连续**去重保首现（`[1,2,1]` 全保留，非全量 unique）；谓词参数序 `(previous, candidate)`，true=candidate 视为重复丢弃。
- `process_results`：首 `Err` 短路（短路后底层不再被拉）；对照 `flatten()` 对 Result **静默吞 Err**。size_hint lower 恒 0（Err 面不可预知）。
- size_hint 公式化（zip_longest=max、interleave=add）+ `ExactSizeIterator` 只在公式精确时声称（DedupBy 永不声称）；全部适配器构造零推进（惰性纪律）。

std 邻名对照（防语义漂移装甲）：`iter::dedup_by` vs `Vec::dedup_by`（惰性适配器 vs 原地收缩）；`iter::minmax` vs `std::cmp::minmax`（整迭代器 vs 两值）；`iter::zip_longest` vs `Iterator::zip`（显式三态 vs 静默截断）；`iter::process_results` vs `Iterator::flatten`（首 Err 短路上抛 vs 静默吞）。

```rust
use std_ext::iter::{minmax, process_results, zip_longest, EitherOrBoth, MinMaxResult};

let got: Vec<_> = zip_longest([1, 2, 3], ["a"]).collect();
assert_eq!(got, [EitherOrBoth::Both(1, "a"), EitherOrBoth::Left(2), EitherOrBoth::Left(3)]);

assert_eq!(minmax([3, 1, 2]), MinMaxResult::MinMax(1, 3));
assert_eq!(minmax([7, 7, 7]), MinMaxResult::MinMax(7, 7));

let oks: [Result<i32, &str>; 3] = [Ok(1), Ok(2), Ok(3)];
let doubled: Result<Vec<i32>, &str> = process_results(oks, |it| it.map(|x| x * 2).collect());
assert_eq!(doubled, Ok(vec![2, 4, 6]));
```

---

## hash — 稳定摘要

**feature**：常驻，零 feature 门。**依赖面**：纯 std。核心卖点不是算法强度而是**稳定承诺**：`HASH_VERSION` 冻结，输出值跨本 crate 版本、跨平台、跨 Rust 工具链**永不变**；升级=新函数名 + 版本号递增，禁原地换算法。

**红线**：非加密摘要不承诺抗碰撞（RFC 9923 §1.2 / xxhash spec 明文）；对抗性场景用加密摘要（sha2 等按 ADR 引依赖），本域类型不与加密摘要混用。

```rust
pub const HASH_VERSION: u32 = 1;
// 1 = { stable64 = FNV-1a 64（RFC 9923），xxh64 = XXH64（spec v0.2.0、seed 0）}
// 本常量是模块算法集合的协议版本，非单算法 ID——{version, digest} 二元组不足以
// 推断算法身份；持久化记录必须由字段名/record schema/算法枚举额外标识算法。

pub fn stable64(data: &[u8]) -> u64;
pub fn stable64_io(mut read: impl Read) -> io::Result<(u64, u64)>;  // 流式到 EOF，返回 (摘要, 字节数)
pub fn xxh64(data: &[u8]) -> u64;                               // 高吞吐优先（4-lane 累加器）
```

- `stable64`：FNV-1a 64（先 XOR 后乘，`basis 0xcbf29ce484222325`/`prime 0x100000001b3`）；空输入返回 offset basis；零分配。
- `stable64_io`：分块不改变结果；按 std 约定重试 `Interrupted`、其余错误原样传播；字节计数 checked 累加超 u64 显式 Err；零堆分配（16 KiB 栈缓冲）。
- `xxh64`：spec v0.2.0、seed 恒 0；lane 一律小端读（`from_le_bytes`，禁 `from_ne_bytes`）；空输入=`0xEF46DB3751D8E999`。
- 不提供任何截断/归约 helper（禁 `hash % 2^k` 误用面；桶归约采用方自做且应全宽或 XOR folding）。
- **跨 release 冻结向量（G22）**：`std-ext/tests/fixtures/hash-v1-golden.tsv`（独立于实现文件；每行 `algorithm \t version \t input_hex \t digest_hex`；只随显式新版本增补，不与实现同改预期；消费测试 `tests/g22_hash_golden.rs`，版本漂移即红）。
- **纯函数边界 N/A（G22）**：Concurrency/Observability = 架构 N/A（无共享状态/锁/事件/metrics；调用方可独立并发调用；IO 失败经 `io::Result` 可见）；不给每次 hash 加 tracing。

```rust
use std_ext::hash::{stable64, xxh64};

// RFC 9923 §8.3 官方测试向量
assert_eq!(stable64(b"foobar"), 0x8594_4171_f739_67e8);
assert_eq!(stable64(b""), 0xcbf2_9ce4_8422_2325);
// python-xxhash（参考实现绑定）README 发布值
assert_eq!(xxh64(b"xxhash"), 0x32DD_3895_2C4B_C720);
```

### 实测锚（2026-10-16 批 b2-hash，源码 doc 口径）

`stable64` 零分配、~1160-1190 MiB/s @≥1KiB、16B 热缓存 ~5.5ns；`xxh64` 零分配、~17.5 GiB/s @64KiB（≥64MiB 回落 ~11-12 GiB/s 属 DRAM 带宽界非实现缺陷）、16B ~4.1ns。

---

## json — JSON 双模解码

**feature**：`json`（std-ext 侧门控——显式开 `json` feature，默认关）。**依赖面**：`serde_json`（经 `json` feature 门，开则进树）；其余各域本体纯 std。本域随 P1-9 自 `xray-conf` 上浮，行为面对齐 Go `json_reader` 的 JSONC 语义。

```rust
pub enum JsonMode { Strict, Tolerant }

pub struct JsonParseError {
    pub line: u32,      // 1 起；无位置语义为 0
    pub column: u32,    // 1 起；无位置语义为 0
    pub message: String,
}

pub const MAX_INPUT_BYTES: usize = 64 * 1024 * 1024;   // 64 MiB

pub fn decode<R: Read>(reader: R, mode: JsonMode) -> Result<serde_json::Value, JsonParseError>;
pub fn decode_str(s: &str, mode: JsonMode) -> Result<serde_json::Value, JsonParseError>;
pub fn decode_slice(s: &[u8], mode: JsonMode) -> Result<serde_json::Value, JsonParseError>;
```

- `JsonMode::Strict`：serde_json 原生严格解析（RFC 8259）——注释即语法错。
- `JsonMode::Tolerant`：先剥离 `//` 行注释与 `/* */` 块注释再解析；**注释=词法空白**——块注释内换行保留、其余内容换成一个分隔符，`1/*c*/.5`、`1/*c*/e3`、`1/*c*/2` 一类 token 拼接必须报错而不是变成另一个合法值；**字符串字面量内的注释标记保留**（含转义引号后的内容）；**未闭合块注释报错**（`JsonParseError` 带原始开注行列）。剥离走单次字节扫描（非 ASCII UTF-8 原样拷贝，无 `Vec<char>` 4x 放大），输出容量不超输入上限。
- `MAX_INPUT_BYTES`（64 MiB）：读满即停——reader 路径最多读 `MAX_INPUT_BYTES + 1` 字节即判超限，**超限报错而非截断成功**；`decode_str`/`decode_slice` 超限同样报错。
- **上限语义（G25-D2）**：`MAX_INPUT_BYTES` 是**输入字节上限**，不是 RSS/总分配上限。Reader+Tolerant 全路径峰值至少同时持有 input buffer + stripped buffer + Value tree；Value tree 自身可显著放大（≈同输入量级，归 serde_json 底座）。Tolerant 无注释输入走**零拷贝快路径**（预扫无注释即借用原输入，不产生第二个输入级缓冲；注释路径的剥离缓冲 ≤ 输入长度）。证据：`std-ext/tests/g25_json_reader_peak.rs`——无注释 Tolerant 与 Strict 全路径分配**逐字节相等**（512KiB/8MiB 双档）；注释路径增量有下界（第二缓冲可见）与上界（≤ 单个输入级缓冲 + Value）。
- **列单位与坐标源（G25-D5）**：解析错误行列 1 起，**列单位=字节**（byte column：行内字节偏移+1，与 serde_json 解析列同单位——serde 列经日文/emoji 前缀向量实测为行内字节偏移+1，多字节前缀按字节计入；字符列口径已弃用）。坐标源双空间显式：**serde 解析错误**=变换后文本（剥注后）；**未闭合块注释**=原始输入自算。**行号与原始输入一致（换行全保留）**；无位置语义的失败（读取失败 / 输入超限 / 非 UTF-8）为 0。实测证据：`std-ext/tests/g25_json_positions.rs`（`serde_column_is_byte_based_after_multibyte_prefix`：`"日本語" junk` → 列 13=byte offset 12+1，字符列会是 6）。
- **行注释终止（G25-D6）**：`//` 行注释在 `\n` **或 `\r`** 处终止；CRLF 两字节整体保留（serde 侧换行由 `\n` 计）。CR-only 行尾不再吞掉后续整段文本。注意 serde_json 自身行号只认 `\n`——CR-only 输入下 serde 错误行号恒 1（host 语义，与本域自算位置「`\r`/`\r\n` 各记一次换行」不同，属已声明坐标源差异）。
- **decode_slice 错误优先序（G25-D1/D3）**：三入口错误优先序——已知长度入口（str/slice）= **size-limit > UTF-8 > JSON syntax**（`decode_slice` 超限先于 UTF-8 扫描）；Reader=**受限读取窗口内的首个失败**（只读 MAX+1，窗口内 UTF-8 非法即报 read 错误，不继续读 EOF 确认总长）。
- **Value 语义（G25-D4/D7）**：返回值是 owned `serde_json::Value`，**无借用面 API**。语义锚定（默认 serde_json feature 面，实测）：重复键不保留，**last-wins**（serde_json Map 插入语义）；对象迭代序=默认 BTreeMap 排序，**不作跨构建稳定契约**——`preserve_order` 被 feature unification 开启后顺序改变（测试即 tripwire）；数字精度遵循 serde_json 启用 feature set：u64 溢出回退 f64、`arbitrary_precision`/`float_roundtrip` 会改变语义。CI feature audit：`cargo tree -p udf-std-ext -e features -i serde_json` 全树**未启用** preserve_order/arbitrary_precision/float_roundtrip（2026-12-17 存档 `verify/2026-12-17-wave3/gh-301/serde_json_feature_tree.txt`）；该审计入 CI 的接线归 `.github` 所有者，防宿主 feature unification 静默改语义。

```rust
use std_ext::json::{decode_str, JsonMode};

let v = decode_str(r#"{"a": 1}"#, JsonMode::Strict).unwrap();
assert_eq!(v["a"], 1);

// 容忍模式收注释；字符串内注释标记不动
let v = decode_str("// c\n{ \"a\": 1 }", JsonMode::Tolerant).unwrap();
assert_eq!(v["a"], 1);
```

行为断言见 `std-ext/tests/json.rs`（严格拒注释 / 容忍收注释 / 字符串内标记保留 / 转义引号 / 未闭合块注释**报错** / 注释不拼接 token（4 例）/ 多行注释换行保留 / 超限报错非截断 / 行列口径 / slice 与 reader 一致 / 非法 UTF-8 报无位置错误）与 `std-ext/tests/json_strip_bounded.rs`（64 MiB ASCII 与多字节等价 / 剥离峰值分配上界）。

---

## config — 配置装配

**feature**：文件面挂 `config-json`/`config-toml`。**依赖面**：`config-json` 增 serde/serde_json；`config-toml` 叠加 toml。**批 1 契约真下沉**（2026-10-18；ADR 0001）：配置契约 `EnvSource`/`StdEnv`/`MockEnv`/`ConfigPort`/`ConfigError` 现住 `skeleton::config`（纯 std 零门）；本 crate 的 `config` 模块只余文件行为件（分层装配/原子保存/TOML 翻译）。

### 覆盖链三层（谁负责什么）

```text
1. 底座（采用方）：默认值 / 文件加载结果，构造 Self 时自带——格式解析、字段默认全在契约之外
2. env 覆盖（契约层 skeleton::config）：ConfigPort::load 经 EnvSource 读环境，显式出现的键覆盖底座值
3. 校验（契约层 skeleton::config）：产出 Config 前完成——缺必填键报 Missing，非法值报 Invalid，解析失败报 Parse
```

### 契约面（`skeleton::config`，零 feature、纯 std）

```rust
pub enum EnvError { Missing, NotUnicode(std::ffi::OsString) }  // 原始字节随错误保真（≠ Missing）

pub trait EnvSource: Send + Sync {
    fn get(&self, key: &str) -> Result<String, EnvError>;
    // Ok ⟺ 键存在且值为合法 Unicode；NotUnicode ≠ Missing（键在值非 Unicode 显式报）；
    // 大小写语义实现自理，契约层不归一；
    // 逐键读取（G09-D2/D3，#285）：一次 load 的多次 get **无跨键原子快照承诺**——
    // load 期间环境被改，装配出「旧键值 + 新键值」是逐键契约的合法行为，不是 framework bug；
    // Send + Sync 只承诺实现可跨线程共享，不承诺环境读取事务性；
    // 需要一致快照的宿主：装载前冻结环境，或注入不可变快照实现（MockEnv 形）
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StdEnv;   // std::env::var_os 两步判定：缺失=Missing，值非 Unicode=NotUnicode（禁 lossy）；
                     // 每次 get 现读、无快照缓存——多键 load 的跨键一致性归宿主，
                     // 装载期间不得并发改进程环境（平台对环境修改另有安全限制）

#[derive(Debug, Clone, Default)]
pub struct MockEnv;  // 测试替身：字节精确查找（恒区分大小写）；唯 Missing 一态可达
impl MockEnv {
    pub fn new() -> Self;
    pub fn with<K: Into<String>, V: Into<String>>(mut self, key: K, value: V) -> Self;
    pub fn set<K: Into<String>, V: Into<String>>(&mut self, key: K, value: V);
    pub fn vars(&self) -> &HashMap<String, String>;
}

pub trait ConfigPort {
    type Config;
    fn load(&self, env: &dyn EnvSource) -> Result<Self::Config, ConfigError>;
    // 缺必填键必报 Missing（禁静默默认值），语义非法报 Invalid，解析失败报 Parse
}

pub enum ConfigError {
    Missing { key: String },
    NotUnicode { key: String, value: std::ffi::OsString },  // env 值非 Unicode 映射面（原始值保真）
    Invalid { key: String, reason: String },
    Parse { key: String, source: Box<dyn std::error::Error + Send + Sync + 'static> },
    File { path: std::path::PathBuf, source: std::io::Error },
    Serialize { source: Box<dyn std::error::Error + Send + Sync + 'static> },
}
// EnvError/ConfigError 的 Debug 手写脱敏（G09-D1，#285）：NotUnicode 只输出
// 键名/类别/长度（`<redacted: N bytes>`），原始值不进 Debug/Display/source 默认面；
// 保真 ≠ 默认可打印——显式模式匹配仍可无损取回原始 OsString（变体名称/字段类型不变）。
```

`ConfigPort` 是规范接口（零实现纪律）：契约面零真实解析、零格式词汇；`dyn EnvSource` 对象安全编译期钉死（含外部 crate 自定义 `EnvSource` + `ConfigPort` 的 doctest compile fixture：对象安全、`Send + Sync`、错误匹配兼容）。与 config-rs/figment 的分工：它们做第 1 层「文件 → 结构体」，本契约规范第 2、3 层。

**坑面 armor（#285，2 条，`skeleton/src/config.rs` doc + `skeleton/tests/config_env_sensitive.rs` + doctest 钉死）**：

1. **错误打印面脱敏**：`EnvError::NotUnicode`/`ConfigError::NotUnicode` 构造含秘密标记的 OsString，断言 `format!("{err:?}")`、Display 与 source 链均不含标记（`env_error_not_unicode_never_prints_raw_value` / `config_error_not_unicode_never_prints_raw_value`）；Unix 非 UTF-8 字节与 Windows 未配对 WTF-16 代理各按平台构造，不可构造项按平台 N/A 不伪造。
2. **逐键读取一致性**：generation 可切换的 `EnvSource` 测试替身证明两次 get 可观察到环境变化、`ConfigPort` 不自动提供快照（`config_port_load_is_per_key_reads_without_snapshot_guarantee`）——逐键语义是契约，不是缺陷。

### ConfigFile — 分层装配 + 原子保存（`config-json`）

```rust
pub struct ConfigFile<C> { /* 层叠 serde_json::Value，低→高 */ }
impl<C> ConfigFile<C> {
    pub fn new() -> Self;
    pub fn layer(mut self, value: serde_json::Value) -> Self;      // 显式原始值层
    pub fn default_layer(self, value: &C) -> Result<Self, ConfigError>
    where C: serde::Serialize;                                      // 链图第 1 层
    pub fn file_layer(self, path: impl AsRef<Path>) -> Result<Self, ConfigError>;  // 第 2 层
    pub fn max_file_bytes(mut self, limit: usize) -> Self;          // 文件层读入上限（默认 8 MiB）
    pub fn load(self) -> Result<C, ConfigError> where C: serde::de::DeserializeOwned;
    pub fn save(value: &C, path: impl AsRef<Path>) -> Result<(), ConfigError>
    where C: serde::Serialize;                                      // Pretty + 原子写
}
impl<C> Default for ConfigFile<C> { /* new() */ }
```

分层链四层：`default（代码构造）→ file（文件底座）→ env（ConfigPort 已有段）→ explicit（代码后覆盖）`。default/file/explicit 原始值层归本面；**env 层不进本面**（字符串 env 值 → 字段类型的解析是类型化职责——原始值面代劳会把 `"8080"` 串进数字字段）。装配姿势：`file` 层产物作底座喂采用方 ConfigPort 实现。

合并语义（折叠序=层序）：对象∩对象递归合并（高层键覆盖/新增，同层内后键赢）；高层非对象（标量/数组/null）整体替换——数组不按下标合并、null 是显式值（config-rs 式魔法判否，fail-visible）。

三层链示例（default → file → 程序化 layer；可执行对应物 `tests/g54_config_semantics.rs::three_layer_merge_reference_example`）：

| 键 | default（低） | file（中） | 程序化 layer（高） | 折叠结果 | 形状 |
|---|---|---|---|---|---|
| db | `{"host":"a","port":1}` | `{"port":5432}` | — | `{"host":"a","port":5432}` | 对象∩对象递归合并，高层覆盖/缺键保留 |
| tags | `[0]` | `[1,2]` | `[9]` | `[9]` | 数组整体替换（不按下标/拼接） |
| opt | `"kept-until-nulled"` | — | `null` | `null` | null 是显式值（替换不吞并） |
| name | `"base-name"` | — | `"override-name"` | `"override-name"` | 标量整体替换 |

**读入上限（#197/#127）**：`file_layer`/`file_layer_toml`/`load_toml` 三入口的读入受 `DEFAULT_MAX_FILE_BYTES`（8 MiB）约束，`ConfigFile::max_file_bytes` 逐实例覆盖（`load_toml` 是单文件自由函数，恒默认）；实现按「最多读 limit+1 字节」强制（metadata 只作提前拒绝优化），超限报 `ConfigError::File`（`source` 为 `ConfigFileTooLarge { limit, observed }`，路径在 `path`），**不截断、不部分接受**；上限只管读入字节，不约束解析后的值树规模与 `.layer()` 合并深度。

`save` / `save_toml` = Pretty 序列化 + [`fsx::atomic_write_with`](#fsx--文件系统受控子集)`(.., AtomicWritePolicy::Private)`（崩溃安全 + **Unix 落盘文件 0600**；Windows 仅父目录 ACL 继承，不宣称私有；#215）。**保存=全量重序列化**：注释与键序不保留（前置声明）；并发保存最后赢。serde_json 序列化语义如实声明：整数键映射被静默字符串化、非有限浮点被静默写 null——需挡这两类值的采用方自理。

**并发与事务边界（G54）**：并发 `save` 是两次独立、完整的原子替换，终值=最后完成 rename 的写者（last-writer-wins）；**无 CAS/version/lost-update 检测，`load`→改→`save` 不构成事务**——防 stale overwrite 需调用方自备外部锁/版本戳/协调层。`max_file_bytes` 只限制**读入**（`save` 是关联函数，序列化输出大小不受任何实例上限约束，当前非 streaming serializer）；`max_layer_depth` 只限制嵌套层数——两条预算均不约束节点总数、programmatic 载荷字节、save 输出或全量合并 CPU，不构成完整 DoS/内存预算。

**symlink 目标与目录信任（Unix 实测语义，G54）**：目标路径是符号链接时，同目录临时件 rename 到该路径替换的是**链接条目本身**（entry 级替换，不跟随链接改写 referent；证据 `tests/g54_config_semantics.rs::save_replaces_symlink_destination_entry_not_referent`）。temp 与 target 同目录 ⇒ **父目录是信任边界**：Private 0600 不替代父目录 ACL/目录写权限；在不可信共享可写目录中，路径 entry 被替换/搬动的风险不由文件 mode 解决。Windows 不做此跨平台推断（只声明已验证平台行为）。

### TOML 面（`config-toml`，叠在 config-json 上）

```rust
impl<C> ConfigFile<C> {   // #[cfg(feature = "config-toml")]
    pub fn file_layer_toml(self, path: impl AsRef<Path>) -> Result<Self, ConfigError>;
}

pub fn load_toml<C: serde::de::DeserializeOwned>(path: impl AsRef<Path>) -> Result<C, ConfigError>;
pub fn save_toml<C: serde::Serialize>(value: &C, path: impl AsRef<Path>) -> Result<(), ConfigError>;
```

`load_toml`/`save_toml`：类型化直读直写单文件面（Datetime 全保真；TOML 文档须为表根，标量根序列化失败报 Serialize）。Datetime 保真是**类型化往返**（G54）：struct 字段 `toml::value::Datetime` 经 pretty 序列化写盘再读回，值相等；文本布局/注释不保留（save 面为全量重序列化）。`file_layer_toml` 把 TOML 折进分层链——**TOML Datetime 在统一值面无表示，显式报错**（禁静默降级成私有标记映射）；需要 Datetime 全保真走 `load_toml`。

```rust,no_run
use serde::{Deserialize, Serialize};
use skeleton_infra::config::ConfigFile;

#[derive(Serialize, Deserialize)]
struct App { port: u16 }

let cfg: App = ConfigFile::new()
    .default_layer(&App { port: 8080 }).unwrap() // 第 1 层：代码构造
    .file_layer("app.json").unwrap()             // 第 2 层：{"port": 9090}
    .load().unwrap();                            // 高层覆盖 → port = 9090

ConfigFile::save(&cfg, "app.json").unwrap();     // Pretty + 原子写
```

---

## lint — 配置后处理阶段编排

**feature**：常驻，零 feature 门。**依赖面**：纯 std。住契约层（`skeleton::lint`）：消费形态是「拿到配置结构体后跑校验」，无 IO / 无线程池 / 无计时器——采用方单开 `udf-skeleton` 即可用，不必为配置校验把运行时拖进依赖树（判据同 `skeleton::config`）。

### 契约面

```rust
pub trait LintStage<C>: Send + Sync {
    fn name(&self) -> &'static str;                        // 诊断名单 + 错误归属
    fn run(&self, cfg: &mut C) -> Result<(), LintError>;   // 锁外执行；可改写 cfg
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LintError { /* stage: Option<&'static str>, message: String */ }
impl LintError {
    pub fn new(message: impl Into<String>) -> Self;        // stage 由编排器补齐
    pub fn stage(&self) -> Option<&'static str>;
    pub fn message(&self) -> &str;
    pub fn recursion_depth_exceeded() -> Self;            // G11-D1 超限错误构造
    pub fn is_recursion_depth_exceeded(&self) -> bool;    // 结构性失败判别（重试无效）
    pub fn stage_ordinal(&self) -> Option<usize>;         // G11-D3 注册序诊断
}
impl std::fmt::Display for LintError {}                    // "{stage}: {message}" / "{message}"
impl std::error::Error for LintError {}

pub fn register_stage<C: 'static>(stage: Arc<dyn LintStage<C>>);
pub fn clear_stages<C: 'static>();                             // 槽位立即出表；阶段对象随最后一份在飞快照析构（锁外）
#[must_use]
pub fn registered_stages<C: 'static>() -> Vec<&'static str>;   // 注册序，重复名原样保留（诊断面）
pub fn post_process<C: 'static>(cfg: &mut C) -> Result<(), LintError>;
pub fn post_process_transactional<C: Clone + 'static>(cfg: &mut C) -> Result<(), LintError>;
// 事务化后处理：副本上跑全表，全成功才写回（G11-D2 opt-in）
```

一次调用的四步：查表（`REGISTRY` 未初始化 → 直接 `Ok`，连锁都不碰）→ 快照（读锁内 `get` + `Arc::clone`，仅原子自增，随即放锁）→ 锁外按注册序执行 → 首个 `Err` 短路并补归属。稳态口径（G11）：一次全局读锁 + 一次 `Arc::clone`（原子自增）+ **一次 TLS 深度读写（`const Cell`，无堆分配）** + 各阶段自身开销——零堆分配；`tests/lint_alloc.rs` 0 事件锚维持绿。错误 ordinal（G11-D3）：重复名合法不强制唯一；`LintError::stage_ordinal()` 返回失败阶段在本表内的注册序（0 起），编排器补齐、嵌套错误不被外层覆盖；`stage()` 名字面与 Display 格式保持兼容（判别测试 `g11_lint_transaction.rs::duplicate_names_distinguished_by_stage_ordinal / stage_authored_error_gets_ordinal_from_orchestrator / nested_error_keeps_inner_ordinal`）。

### 语义契约（`tests/lint.rs` 逐条钉死）

| 语义 | 测试 |
|---|---|
| 空表 → `Ok(())`；注册表未初始化连锁都不碰 | `empty_registry_is_ok` |
| 按注册序执行；名单同序；重复名原样（无去重、不校验唯一性） | `stages_run_in_registration_order` / `duplicate_names_are_reported_verbatim` |
| 首个 `Err` 短路（后续不跑，已发生的改动保留） | `first_error_short_circuits_and_keeps_prior_mutations` |
| 阶段可改写配置（`&mut C`，不只校验） | `stages_can_rewrite_config` |
| 类型隔离（不同 `C` 的阶段表互不可见） | `registries_are_isolated_per_config_type` |
| 错误归属：`stage` 为空则补失败阶段名；`Display` = `"stage: message"` | `orchestrator_fills_missing_stage_attribution` |
| 已带归属不覆盖（嵌套 `post_process` 的错误不被外层顶替） | `nested_error_keeps_its_own_stage_attribution` |
| 阶段体内注册 = 下一拍才生效（快照语义），且不死锁 | `reentrant_registration_is_snapshot_scoped` |
| 阶段体内可递归 `post_process` 其他类型 | `stage_can_recursively_post_process_other_types` |
| 阶段 panic 原样传播；注册表与全局锁不受影响 | `stage_panic_propagates_and_registry_survives` |
| 阶段**不被独占锁串行化**（barrier：两线程同时在场；覆盖 `RwLock` 读侧并行，**不**鉴别「锁外执行」——读锁共享，锁持在快照期也凑得齐） | `stages_are_not_serialized_by_an_exclusive_lock` |
| 阶段 `Drop` 可重入注册表（= 锁外析构的鉴别证据：体内要拿写锁） | `stage_drop_can_reenter_registry` |
| 阶段 `Drop` 内 panic 原样传播，注册表仍可读写 | `stage_drop_panic_leaves_registry_usable` |
| 锁中毒恢复（持写 guard 时 panic 真毒化 → `into_inner` 后仍可读写） | `lint.rs` 内 `#[cfg(test)] mod tests::registry_recovers_from_a_poisoned_lock` |
| 同类型递归合法但无防护（终止条件由阶段自设） | `same_type_recursion_is_allowed_and_self_limited` |
| `clear_stages` 不取消在飞那一拍；下一拍不再执行该阶段 | `clear_stages_does_not_cancel_the_in_flight_tick` |
| 并发 `post_process`（4 线程 × 200 拍，各自实例）全成功 | `concurrent_post_process_over_distinct_configs` |
| 8 线程并发注册不丢阶段 | `concurrent_registration_keeps_every_stage` |
| `clear_stages` 后名单空、不再跑阶段、幂等 | `clear_stages_empties_registry_and_stops_running` |
| 递归深度预算：跨**所有**配置类型共享线程内 TLS，上限 64 层 `post_process` 嵌套；超限在执行阶段之前返回 `LintError::recursion_depth_exceeded`（被拒层零执行、cfg 不动）；Ok / Err / panic unwind 三路经 RAII 归还 | `g11_lint_recursion_budget.rs::recursion_budget_allows_64_entries_and_rejects_the_65th` |
| 跨类型环（A→B→A）与同类型递归吃同一份预算，交替嵌套 65 次进入被拒 | `g11_lint_recursion_budget.rs::cross_type_loop_is_bounded_by_the_shared_budget` |
| panic unwind 归还预算（满预算复跑 Ok） | `g11_lint_recursion_budget.rs::panic_unwind_returns_the_budget_and_full_depth_runs_again` |
| 事务化后处理 `post_process_transactional`：副本上跑全表，**全成功才写回**；中途 Err 原 cfg 完全不变；`C::clone` panic 原样传播且原 cfg 不动；要求 `C: Clone` | `g11_lint_transaction.rs::transactional_commits_only_after_full_success / transactional_error_leaves_original_untouched / transactional_clone_panic_propagates_and_leaves_original_untouched` |
| 错误 ordinal（G11-D3）：重复名合法不强制唯一；`stage_ordinal()` 返回失败阶段注册序（0 起），嵌套错误不被外层覆盖 | `g11_lint_transaction.rs::duplicate_names_distinguished_by_stage_ordinal / stage_authored_error_gets_ordinal_from_orchestrator / nested_error_keeps_inner_ordinal` |
| `Err` 后 cfg 是无效值（硬契约）；原地 `post_process` 保留 partial mutation 语义（事务化是 opt-in 非替换） | `g11_lint_transaction.rs::plain_post_process_still_keeps_partial_mutations`（对照锚） |

### 坑面 armor（生态事实 → 处置，11 条，doc 与测试双处声明）

| 生态事实 | 本件处置 |
|---|---|
| 锁内跑用户回调 = 真实死锁（tauri-apps/plugins-workspace#3394；std `Mutex`/`RwLock` 皆非重入） | 锁内只做 `get` + `Arc::clone`，快照后放锁；阶段可在体内注册 / 递归调用。鉴别证据 = 体内要拿锁的那两条（`reentrant_registration_is_snapshot_scoped` / `stage_drop_can_reenter_registry`） |
| **`Drop` 也是用户代码**（析构可再入锁 → 语句临时量逆序析构会把最后一个阶段的 `Drop` 拖进写锁内） | `clear_stages` 两步式：`remove` 的返回值出锁后再 `drop`（`stage_drop_can_reenter_registry`）；`Drop` 内 panic 原样传播不污染注册表（`stage_drop_panic_leaves_registry_usable`） |
| 每次调用 clone 整表（生态 `get_cloned`）→ 每拍一次堆分配（本仓 `notify` 曾因每拍 `collect` 被修，CHANGELOG 5753834） | 槽位存 `Arc<Vec<..>>`，改写走 `Arc::make_mut`（COW 只在**注册期**、且只在有在飞快照时克隆）；`post_process` 只原子自增 → 稳态零堆分配 |
| `TypeId` 要求 `'static`，且跨编译单元不稳定（std 文档） | 全部入口 `C: 'static`；**键仅进程内有效**（禁持久化 / 跨进程）；借用型 `C` 由 `compile_fail` doctest 钉住编译期拒绝 |
| 全局可变状态 + 并行测试线程 = flaky（Rust Internals「Global Registration」；`serial_test` 存在即证据） | 测试隔离靠**不同 `C` 类型**（每测试私有 newtype）+ 同类型内 `clear_stages`，测试仍并行跑 |
| 锁中毒让注册表永久不可用（生态 `global_registry` 直接返回 `LockError` = 静默退化） | `lock().unwrap_or_else(PoisonError::into_inner)` 恢复（锁内无可撕裂状态）；真毒化覆盖在 crate 内 `lint::tests::registry_recovers_from_a_poisoned_lock`（公开 API 造不出毒化），doc 写明理由 |
| 错误只带 message → 排障不知哪个阶段 | `LintError.stage` 由编排器按失败阶段 `name()` 补；已带归属不覆盖 |
| 运行期注册的可见性未写明 → 使用方以为立即生效 | 文档 + `reentrant_registration_is_snapshot_scoped` 双处声明「快照语义」 |
| 编译期/链接期注册（inventory / linkme）需 `#[ctor]` 式构造，链接序不可控、无运行期动态注册 | 选运行期注册表（`OnceLock` + `RwLock`）；代价 = 每拍一次全局读锁 + 一次原子自增 |
| 锁类型（`Mutex` vs `RwLock`）不是口味 | 实测选出 `RwLock`（快照走共享读锁、注册/清场走独占写锁）；对照与前值留档 `verify/2026-10-29-lint-lock-showdown/`（前值**非当前树可复跑**），见下「锁策略对决」 |
| 阶段 panic | 不 `catch_unwind`、不吞——原样传播；锁不在执行期持有故不毒化全局态 |
| 递归无预算 = 栈溢出不可恢复（G11-D1） | 跨所有配置类型共享的线程内深度预算（上限 64 层；`const Cell` TLS + RAII guard，Ok/Err/panic unwind 三路归还）；超限在执行阶段之前返回 `LintError::recursion_depth_exceeded`，被拒层零阶段执行、cfg 不动 |

`OnceLock` 而非 `LazyLock`：需要「从未注册」这个**可区分状态**——`post_process` 走 `REGISTRY.get() == None` 直接返回，连锁都不碰（快路径零成本）。

### 收窄声明

- 无卸载语义：只能整表 `clear_stages`（单点撤销请自带 `Arc` 句柄 + 开关位）。
- 无优先级 / 分组 / 依赖排序：唯一顺序 = 注册序。
- **递归有预算（G11-D1）**：阶段体内 `post_process::<C>` 合法（不死锁），嵌套（含跨类型环）由线程内深度预算兜底（上限 64 层，跨**所有**配置类型共享 TLS）；超限 = 可恢复的 `LintError::recursion_depth_exceeded`（被拒层零执行、cfg 不动；Ok / Err / panic unwind 三路经 RAII 归还），不再是栈溢出。
- **`Err` 后的 `cfg` 是无效值（G11-D2 硬契约）**：短路保留「已发生」的改动而非「完整通过」的状态——`Err` 返回后不得再把 `cfg` 当有效配置使用；不接受半处理状态的调用方用 `post_process_transactional`（副本上跑，全成功才写回；中途 Err 原 cfg 完全不变，`C::clone` panic 原样传播且原 cfg 不动；克隆成本=一次 clone+阶段表照常开销，冷路径）。原地 `post_process` 保留 partial mutation 语义（事务化是 opt-in 非替换）。
- **错误 message 禁含 secret（G11-D4）**：阶段作者不得把密码/令牌/连接串等 raw credential 拼进 `LintError`——message 会被 `Debug`/`Display` 原样输出进日志；错误只报字段名、失败类别与安全摘要，本件不做猜测式脱敏。
- `name()` 不做唯一性校验：重复名合法，同名阶段靠 `LintError::stage_ordinal`（注册序，0 起）定位，`stage` 名字面保持兼容（G11-D3）。
- 注册表自身线程安全；**`C` 不必 `Send`**——跨线程并发时由调用方保证各自 `&mut C` 独占。
- **无阶段时的多线程吞吐是显式登记的上限**：读路径 = 一次全局读锁 + 一次原子自增（~17 ns/拍，本批 17.0），0 阶段 4 线程只有 ~0.30x（全局锁争用退化）。高吞吐采用方两条路：①各自 config 类型分槽（表按 `TypeId` 天然隔离，不同 `C` 不争同一把锁）；②每拍不必重复 lint（配置装载一次跑一次）。**不提供** per-线程表缓存 / generation 计数器：TLS 缓存会让旧快照滞留每线程，内存维度受损，而调用点是配置装载期冷路径。

### 实测（**单批运行**：2026-10-29，本机 16 逻辑核，Windows 10 x64 / rustc 1.96.0；`cargo run --release -p udf-skeleton --example lint_multidim`；std `Instant` 粗测）

口径：**一次干净运行**，原文留档 `verify/2026-10-29-lint-fix-round/example.txt`——本表所有数字以该文件为准。粗测数字供判级、不供微基线；跨批次比较前先看漂移量级（同机同 example 正常波动 10%~30%）。

| 维度 | 读数（`RwLock` 版） |
|---|---|
| 稳态分配事件（0 / 1 / 3 / 5 阶段，100k 拍窗内计数） | 全档 **0.00 事件/次**（阶段命中 0 / 100k / 300k / 500k，证明阶段真跑到而非空表假零） |
| `post_process` ns/次 | 空表 **17.0**、1 阶段 **28.0**、5 阶段 **38.3** |
| `register_stage` ns/次（`Arc` 构造在计时外） | 39.1（写锁路径，不受读侧改造影响） |
| `registered_stages`（10k 名，含名单 `Vec` 分配，诊断面） | **~24–52 µs**（本批 49.6；含 10k 名 `Vec` 分配，**方差大，不供微基线**） |
| 规模梯度 1 / 10 / 100 / 1000 阶段 | 28.0 / 49.7 / 254.9 / 2656.2 ns/次；**边际 2.41 → 2.28 → 2.67 ns/阶段（10→100 段 vs 100→1000 段漂移 17%，近线性）** |
| 并发吞吐（~20 µs 计算阶段，锁成本 <1%） | 1 / 2 / 4 线程 = 1.00x / 2.06x / **4.12x**（锁不持在阶段执行期 → 用户代码真并行） |
| 并发吞吐（空阶段，30 ns 级任务） | 1 → 4 线程退化到 **0.30x**（32.8 → 9.98 Mops/s；2 线程 0.32x）：**每拍一次全局读锁的已知争用上限**——用「稳态零分配 + 锁外执行」换来的取舍；高吞吐两条路见「收窄声明」末条 |
| panic 后可用性 | panic 传播到调用方；清场后一次正常调用 29.2 ns，注册表未被毒化 |

分配锚回归（事件计数，窗内本线程）：`tests/lint_alloc.rs` —— 1 阶段 / 3 阶段 / 零注册三类各 1000 拍断言 **0 事件**，另带仪器自检（窗内 `Vec::with_capacity` 必须计 1，防「分配器没挂上」的假绿）；门上计数与门**同为本线程 TLS**（跨线程互不污染），故连跑 10 次无需串行闸。

### 锁策略对决（Mutex vs RwLock，2026-10-29）

判据：**未争用 ns 锚**（0/1/5 阶段）变化 ≤10% **且** 空阶段 4 线程吞吐明显更好 → 取 `RwLock`；否则保留 `Mutex`。

**前值出处（可复现性如实声明）**：`Mutex` 侧数字取自对决记录 `verify/2026-10-29-lint-lock-showdown/`（含 `lint.rs.mutex.bak` = Mutex 版完整源码、`example-rwlock-final.txt` = 当次 RwLock 版输出、`README.md` = 取值范围与结论），**非当前树可复跑**——当前树只有 `RwLock` 版，直接复跑只能得到后值；要重现前值须先 `cp verify/2026-10-29-lint-lock-showdown/lint.rs.mutex.bak skeleton/src/lint.rs`。

| 维度 | `Mutex`（前，取自对决记录） | `RwLock`（后；括号内为本批单批读数） | 结论 |
|---|---|---|---|
| 空阶段 4 线程 | 0.21x | **0.27~0.31x**（本批 0.30x） | **+25%~27%，明显更好** |
| `post_process` 0 阶段 | 17.3~17.4 ns | 17.1 ns（本批 17.0） | 略好 |
| `post_process` 1 阶段 | 28.2~30.6 ns | 29.3 ns（本批 28.0） | +3.2%（<10%） |
| `post_process` 5 阶段 | 37.6~37.8 ns | 37.9 ns（本批 38.3） | 持平 |
| 计算阶段 4 线程 | 3.88~3.96x | 3.89~4.11x（本批 4.12x） | 持平 |

结论：**采用 `RwLock`**（快照走共享读锁、注册/清场走独占写锁，毒化恢复两侧同走 `PoisonError::into_inner`）。2 线程仍退化、4 线程改善有限——因为瓶颈不是「读互斥」而是**同一缓存行上的原子 RMW 争用**，这是全局注册表的结构性上限，不是锁类型的锅；再往上要么分槽要么不每拍 lint。

---

## fields — 可观测字段值面

**feature**：常驻，零 feature 门。**依赖面**：纯 std。住契约层（`skeleton::fields`，issue#7，2026-10-30）：只承载「一组可观测字段（名 + 值）」的**纯值形状**——组装观测值交给导出方，无 IO/无运行时/无序列化（判据同 `skeleton::config`/`skeleton::lint`：采用方单开 `udf-skeleton` 即可用）。

### 契约面

```rust
#[derive(Clone, PartialEq)]
#[non_exhaustive]                       // 跨 crate match 必带通配臂（Effect/Restore 同款纪律，compile_fail doctest 钉死）
pub enum FieldValue {
    Int(i64), Float(f64), Bool(bool), Str(String),
    Duration(std::time::Duration), Count(u64),   // Int=有符号测量值 / Count=无符号单调计数，语义不混用（相等性也按变体区分）
    SensitiveStr(String),               // 显式敏感文本（凭据/token/连接串，G10-D1，#286）
}
// Debug 手写（#286）：`SensitiveStr` 固定输出 `SensitiveStr(<redacted>)` 永不输出内容；
// 其余变体与派生同形；FieldBag 的派生 Debug 经 FieldValue 继承脱敏。
// Str 是「调用方承诺非敏感」的普通文本（Debug 照常打印，行为不变）——框架无法识别
// 误放入 Str 的秘密；导出方经显式 match 取回 SensitiveStr 原值并执行自己的权限/脱敏策略。
// 无 Display：值面不经格式化面外泄，导出映射归消费方显式 match。
// 只派生 PartialEq 不派生 Eq/Hash：Float(f64) 的 NaN≠NaN ⇒ 全值相等性不成立，
// FieldValue 不可作 map 键/集元素（需要键时用字段名 &'static str）；NaN 非自反是
// 当前选择，禁用作快照身份或缓存键。
// Float 非有限值（NaN/±∞/±0）合法存在：insert 不拒绝/归零/字符串化（位级保留）；
// JSON 等不支持非有限数的目标的转换责任归导出方——每 exporter 自选并测试策略
// （拒绝/丢弃/字符串化/映射 null），serde 的偶然行为不是统一契约（G10-D3）。

#[derive(Debug, Clone, PartialEq)]
pub struct FieldBag { /* Arc<Vec<(&'static str, FieldValue)>>：Arc + COW */ }
// Default 手写（同 new 走共享 EMPTY）——derive 会每次构造新 Arc（一次堆分配），违背空袋零分配契约
impl FieldBag {
    pub fn new() -> Self;   // 零堆分配（进程级共享 EMPTY Arc；Default 手写同走此路——derive 会每次分配）
    pub fn insert(&mut self, name: &'static str, value: FieldValue);  // 同名覆盖：值换、位置不动（last-wins，构造即去重）
    pub fn get(&self, name: &str) -> Option<&FieldValue>;
    pub fn iter(&self) -> impl Iterator<Item = (&'static str, &FieldValue)>;  // 插入序 = 稳定可断言
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn merge(&mut self, other: &FieldBag);  // 已有键覆盖（位置不动），新键按 other 序追加
}
```

**坑面 armor（10 条，`src/fields.rs` doc + `tests/fields.rs`/`tests/fields_alloc.rs`/`tests/fields_sensitive.rs`/`tests/fields_cow_alloc.rs`/`tests/fields_property.rs` 钉死）**：①`Vec`+set 语义保**插入序**（HashMap 形会丢序）②同名覆盖策略显式：last-wins、原地覆盖、bag 恒无重名 ③浮点只 `PartialEq`（含 NaN 的两 bag 比较恒 false）④`Arc` COW：clone=一次原子自增 O(1) 零复制（与字段数/payload 无关）；改写独占时原地（线性查找 + 值替换，零分配）、共享时改写者付**一次性 O(n + Σ payload 克隆字节)** 分离（新 Vec/Arc 分配 + 全部 String 载荷克隆，含未替换槽位）、共享副本不受影响；后续写不再重复分离但仍线性查找，追加可能触发 Vec 扩容；merge 逐项查找插入，最坏 O(m·n + m²) 比较量级且克隆被合并的字符串载荷——「个位数条目」不是硬上限（G10-D2）⑤字段名 `&'static str`（可观测字段名是编译期常量，tracing 字段先例；String 名逼出每字段一次分配）⑥O(n) 线性 get/insert——观测袋是个位数量级小集合，线性换零哈希表分配（升级路径=排序索引，有大规模袋证据再上）⑦`#[non_exhaustive]` 词表 ⑧Debug 脱敏：`SensitiveStr` 固定 redacted 标记、永不输出内容；`Str` 非敏感承诺归调用方（G10-D1）⑨Float 非有限值原样保留，非有限值 → JSON 等目标的转换归导出方显式负责并自测（G10-D3）⑩无内存预算：字段数/字符串字节无内部硬 cap，本件是值面不是内存预算器，不做隐式截断或丢弃；调用方限制不可信输入长度，导出方在序列化/排队前实施 event bytes、字段数、单值 bytes、批次 bytes 上限并显式报告截断/拒绝（G10-D4）。

**收窄**：无导出/上报/落盘/采样/限流（消费方自映射到 tracing/OTLP/日志等格式）；**无 serde**（契约层零依赖纪律）；无字段名注册表；无日志级别/过滤语义；无并发写（`&mut` 独占；跨线程共享靠 clone 只读）。

**实测**（单批，Windows 10 x64 / 16 核 / rustc 1.96.0；`cargo run --release -p udf-skeleton --example fields_multidim`；粗测供判级，跨批波动 10–30% 属常态）：new/clone/iter/覆盖稳态 **0.00 分配事件**（首插 2 事件如实）；clone 4 vs 256 字段**同量级（7.7–9.2ns，≤1.2x，O(1) 判级）**；iter 梯度 4/32/256 = 2.6/20.5/167.8ns（线性）；COW 首改一次性分离 O(n + Σ payload 克隆字节)（256 项单批 3.2–6.4µs）→稳态 ~11ns；跨线程 clone 交接 O(1)。分配事件/字节双锚（含长 payload 下共享首写的字节放大）见 `tests/fields_cow_alloc.rs`；吞吐/p50/p95/p99 梯度与预注册配对（≥10 pairs + MDE + 停止规则）归性能 ledger 专项批次。

---

## fx — 异步并发托管

**feature**：`tokio`。**依赖面**：tokio（JoinSet/oneshot/watch/time::timeout/Semaphore）；CancellationToken 树/tokio-util 不引入。`tokio::spawn` 直调经 clippy `disallowed_methods` 闸封死——**效果只经 `FxScope` 命名口**（`spawn_tracked`/`spawn_detached`）；issue#92 起脱管口改用 `Handle::spawn`、入集用 `JoinSet::spawn_on`，**本 crate 零 allow 豁免**（`Handle::spawn` 尚未入 lint 清单，缺口见 bd 待办）。

```rust
pub struct FxScope { /* Mutex<JoinSet> + accepting 闸 + Semaphore + 取消源/令牌 */ }
impl FxScope {
    pub fn new() -> Self;                                  // 新建即 accepting
    pub fn with_concurrency(mut self, max: usize) -> Self; // 并发闸（permit-in-future，abort 连带回收）
    pub fn with_source(mut self, src: CancelSource) -> Self;
    pub fn token(&self) -> CancelToken;                    // Clone=同一取消态
    pub fn close(&self);                                   // accepting 闸关（拒新，放行在途）；幂等
    pub fn is_closed(&self) -> bool;
    pub fn in_flight(&self) -> usize;                      // 生命周期集未净数（LeakGuard 断言锚）
    pub fn spawn_tracked<T>(&self, fut: impl Future<Output = T> + Send + 'static)
        -> Result<Spawned<T>, ScopeClosed>
    where T: Send + 'static;
    pub fn try_reap(&self) -> Vec<TaskError>;              // 增量收割口：锁内同步扫已完成条目（禁 await）
    pub async fn shutdown(&self) -> ShutdownReport;        // 五步：close→取消→abort_all→等净收割→报告（闸关先于取消可观测，#249）
    pub async fn shutdown_timeout(&self, d: Duration) -> ShutdownReport; // 超时不再是 Err，timed_out>0
}
impl Default for FxScope { /* new() */ }

// 取消源所有权（#119）：`new()` 持**内部**取消源——首次进入停机（`shutdown` /
// `shutdown_timeout` 任一赢家）与 `Drop` 都会取消它；`with_source` 注入的外部源
// **不被**本 scope 取消（所有权归调用方）。取消=通知，无宽限期；`close()` ≠ 取消。

pub struct Spawned<T> { /* … */ }   // Drop 不 abort——任务归生命周期集托管
impl<T: Send + 'static> Spawned<T> {
    pub async fn join(self) -> Result<T, TaskError>;
    pub async fn join_timeout(self, d: Duration) -> Result<T, TaskError>; // 超时=截止已过+已请求 abort（≠ 已确认终止）
    pub fn abort(&self);               // 幂等
    pub fn is_finished(&self) -> bool;
}

pub enum TaskError { Cancelled, Panicked(String), TimedOut }
pub struct ScopeClosed;   // accepting 闸已关：spawn 拒新（fail-closed 显式）

#[must_use]
#[non_exhaustive]                    // 字段渐进扩：跨 crate 禁 struct literal（含 ..Default::default()），走 default() 起手
pub struct ShutdownReport {          // 停机排空报告（fx 域自有；与 shutdown 域 coordinator 报告同名不同型）
    // 五终局桶（completed/cancelled/panicked/failed/still_running）互斥且穷尽：
    // 本次排空观测到的每条任务终局恰落一桶。timed_out 与终局桶**正交**（截止事件
    // 计数，可覆盖截止瞬间已终局但尚未收割的条目）；drain_interrupted 是**报告来源
    // 标记**而非桶（中断结果不是整 scope 的 canonical 终局）。
    pub completed: usize,            // 正常终局条数（含滞留至本次排空才收割的条目）
    pub cancelled: usize,            // 已观测到被中止的条数（abort 已发而终止未观测者进 still_running）
    pub panicked: Vec<String>,       // 排空收割的 panic 消息（句柄被丢也不丢）
    pub failed: usize,               // 非 panic 失败终局条数（errors.len() == failed；常态 0）
    pub errors: Vec<String>,         // failed 的逐条诊断文案（与计数同点写入，禁静默吞）
    pub timed_out: usize,            // 正交截止计数：截止时未完成数（仅 shutdown_timeout 超时路径 >0）
    pub still_running: usize,        // 报告返回时「终止未观测到」的条数（不宣称仍在执行）
    pub drain_interrupted: bool,     // 报告来源：排空 owner 被 drop/panic ⇒ 中断结果（只请求 abort，不确认终止）
}

#[derive(Clone)]
pub struct CancelSource { /* … */ }
// Clone = 同一取消态的第二句柄（不是独立源）：任一句柄 cancel 全体可见；
// 宿主把源按值交给 `with_source` 后，仍可用预先 clone 的句柄触发取消。
impl CancelSource {
    pub fn cancel(&self);            // 幂等；单向 false→true（粘性：无接收者期间也存下，之后订阅者立即见到 true）
    pub fn is_cancelled(&self) -> bool;
}

#[derive(Clone)]
pub struct CancelToken { /* … */ }
impl CancelToken {
    pub fn is_cancelled(&self) -> bool;
    pub async fn cancelled(&self);   // cancel-safe（false→true 才返回）
    pub async fn run_until_cancelled<T>(&self, fut: impl Future<Output = T>) -> Option<T>
    where T: Send;                   // 取消=None（biased select，取消臂优先）
}

pub fn cancel_pair() -> (CancelSource, CancelToken);
pub enum AdmissionError { Closed, PendingFull, TrackedFull, NoRuntime }   // typed 过载/闸关/runtime 上下文缺失（issue#39/#92；**非** non_exhaustive ⇒ 跨 crate 穷尽 match 须列全）
pub struct FxCounts { pub active: usize, pub waiting: usize, pub completed_unreaped: usize, pub rejected: usize }
impl FxScope {
    pub fn with_max_pending(self, n: usize) -> Self;   // 等待许可的准入上限（默认无界，opt-in）
    pub fn with_max_tracked(self, n: usize) -> Self;    // 保留条目上限（含已完成未收割，默认无界）
    pub fn try_spawn_tracked<T>(&self, fut: impl Future<Output = T> + Send + 'static)
        -> Result<Spawned<T>, AdmissionError>;         // 有界准入：过载 typed 拒绝（不阻塞、不 panic）
    pub fn counts(&self) -> FxCounts;                   // active/waiting/completed_unreaped/rejected
    pub fn expect_body_idle(&self);                    // 任务体全部结束（LeakGuard fx 侧锚点）
    pub fn expect_fully_reaped_idle(&self);            // 更强：跟踪集合已完全收割
```

**三资源轴与任务终局词汇（G34）**：**三资源轴**（并发许可 `active` / pending 准入 `waiting` / tracked 生命周期集）：计数对象、reserve/release 时点、N-1/N/N+1、max=0（构造期 fail-fast）、typed 拒绝类型与占用期错位（「已完成未收割」窗口内 permit 已释放而 tracked 仍占用）——权威状态表见 `fx.rs` 模块文档「三资源轴权威状态表（G34-D1）」。`FxCounts` 是锁内即时快照，任一字段**不得**读成「正在执行任务数」。**任务终局五态**：completed / panicked / cancelled（abort observed）/ timed_out（abort requested）/ still tracked（终止未观测）——后两态**不是**「已终止」（abort 是协作请求，不抢占同步阻塞 poll；`d` 不是硬墙钟上限）；统一词汇表见 `fx.rs`「任务终局统一词汇表（G34-D2）」。**ShutdownReport 报告范围（G34-D3）**：只覆盖 **tracked** 生命周期集；`spawn_detached` 任务在报告之外（shutdown 不 abort、不等待、不入任何桶）——`still_running == 0` **不代表** executor 全局静止；脱管任务由调用方持有 `JoinHandle` 独立 teardown。**回归锚**：三轴边界 `tests/g34_axis_matrix.rs`；detached 报告范围 `tests/g34_detached_report_scope.rs`；双重失败 `tests/g34_double_failure.rs`；G33 读侧协议/在途生命周期/订阅历史 `tests/g33_read_side_protocol.rs` / `g33_inflight_lifecycle.rs` / `g33_subscription_history.rs`。

- **三资源维度（issue#39）**：`with_concurrency` 只限**任务体并发**，**不是**内存/保留量上界；保留上界 = `with_max_tracked`（含已完成未收割条目），等待许可数 = `with_max_pending`，两者默认**无界**（opt-in 显式设）。有界准入走 `try_spawn_tracked` → `Result<_, AdmissionError>`（过载 typed 拒绝，不阻塞不 panic）；`spawn_tracked` 是**无界旧口**（保持兼容，不受上界约束）。`Spawned::join()` 只消费结果、**不**移除集合条目（收割口 = `try_reap`）。`counts()` 暴露 active/waiting/completed_unreaped/rejected。
- **runtime 上下文前置条件（issue#92）**：`try_spawn_tracked` / `spawn_detached` 在**取任何内部锁之前**做 `Handle::try_current()` 预检——无当前 Tokio runtime ⇒ `AdmissionError::NoRuntime`：**不入容量账**（`admitted`/`tracked`/`active`/`waiting`/`rejected` 全不变）、**不消费宿主 Future**、不触闸。`spawn_tracked` 是 fail-visible 旧口（无 runtime 带因 panic，rustdoc `# Panics` 指向 typed 口）。`spawn_detached` 返回类型已统一为 `Result<JoinHandle<T>, AdmissionError>`（原 `ScopeClosed`），脱管语义（不进 JoinSet、不受 shutdown 等待、不计 tracked/in_flight）不变；入集用 `JoinSet::spawn_on(.., &handle)`、脱管用 `handle.spawn(..)`（不再隐式读当前位置）。timeout 面另需 runtime **启用 time driver**：`shutdown_timeout` / `join_timeout` 的 `# Panics` 已写明（`Builder::new_current_thread().build()` 未 `enable_time()` 即 panic），签名与返回面不变。
- 任务结局归一：panic 经 catch_unwind 归一 `TaskError::Panicked(消息)`（payload downcast &str/String，否则哨兵文案）；发送端消亡=Cancelled；**join 超时=`TimedOut` = 截止已过 + 已请求 abort（`AbortHandle::abort()` 只是取消请求）——不表示任务体已终止、其守卫已运行或集合条目已被收割**（issue#67 契约冻结；超时后的证据是 scope 级 `in_flight` / `expect_body_idle` / `expect_fully_reaped_idle` / `counts()`；abort 仍是请求，任务守卫与 `in_flight` 跟踪在任务真正退出前具权威）。
- `spawn_tracked` 线性化=锁内原子 RMW 过闸 + 插入与 shutdown 的 abort_all 串行——过闸任务必被 shutdown 覆及。
- **停机序与线性化点（#249/D-249-1）**：五步线性化序——① **close**（accepting 原子翻转；与 `Open→Draining` 发布同一 watch 临界区，发布前字面相邻）② **cancel**（内部源 watch 通知，胜者紧随临界区）③ **abort_all+take**（`set` 锁内）④ **等净/收割** ⑤ **发布 Settled 报告**。准入线性化点 = accepting 原子翻转：false 获胜后 spawn 两端口一律 `Err`；true 获胜（过闸）者与 abort_all 经 `set` 锁串行 ⇒ 必被本次停机覆及（无逃逸）。不变量：**取消/排空可观测 ⇒ 闸必已关**（旧实现先发布 Draining/取消、最后才关闸，存在「取消已发布、闸仍开」的窗口——未逃过 abort 但顺序与文档序相悖；waker-seam 通道握手确定性复现与钉死：`tests/fx_close_order.rs`）。六个概念互斥分立：**close gate**（拒新准入的闸）≠ **cancel**（协作取消通知，非宽限期）≠ **drain**（排空等待至净）≠ **abort**（取消请求，下一让渡点生效）≠ **timeout**（调用方停止等待）≠ **task termination**（真终局；仅 completed/cancelled/panicked/failed 四桶是已观测终局，still_running 恒为「终止未观测」）。
- 条目滞留与收割（issue#13）：生命周期集条目不再静默丢弃——panic 载荷进集合（句柄被丢也不丢），**join 与 `try_reap`/停机排空双重可见**（同一 panic 两条路都可能报出，诊断面语义非 exactly-once）；完成条目滞留集合至 `try_reap`（增量收割口：锁内同步 `try_join_next` 扫已完成条目，空集零分配、幂等，不动在途任务、不改 in_flight）或停机排空显式消费。
- 停机报告：`shutdown` 排空收割 panic 载荷入 `ShutdownReport.panicked`（abort 条目=预期消亡不计入）；`shutdown_timeout` 超时不再返回 `Err`——超时即返前先增量收割已完结条目（panic 载荷不因超时丢失），剩余未完成数计 `timed_out`（剩余集 Drop=abort 兜底，零残留）。
- **并发停机契约（issue#70）**：三个角色。**owner** = 首个进入排空的调用（`Open→Draining` 在取 JoinSet **之前**原子发布）——由它决定排空策略并发布 **canonical 报告**（正常完成 / 自身截止），实现上是一条 RAII 守卫，**每条退出路径（成功 / 超时 / panic / 取消）都先结算共享谓词再通知等待者**，共享状态锁内只碰报告自有数据（不跑用户代码、不跑用户析构）；守卫被 drop（owner future 被弃置）⇒ 发布**中断结果**（`drain_interrupted=true` + 中断时已知计数）再让 JoinSet drop 请求 abort，**绝不**停在 `Draining`。**等待者** = 之后的并发调用——醒来拿到同一份 canonical 报告；等待者**自己的**截止到期时只按自身读数返回（终局桶空，只有自身的 `timed_out`/`still_running`），**不得改写 owner 的策略**，其报告**不是** canonical。**已结算** = 排空完成后的再次调用——返回该次排空的 **canonical 报告副本**（顺序与并发晚到者可见面一致；审计 F3 修正：旧实现「先判 Draining、再 borrow」两次读，恰在结算瞬间到达的调用会落进已结算分支却只拿到默认报告 ⇒ 并发停机时 panic 载荷被静默丢）。判「整 scope 停机完成」请用「已结算」或 `in_flight()==0`，勿只看报告字段：中断/超时都**只请求 abort，不确认终止**。
- **执行模型与阻塞边界（issue#94）**：本域只托管**协作式** async——被托管 future 必须在有限时间内返回 poll、长工作段定期让渡。三类「阻塞」分开：①**协作式 async 等待**（`.await` 未就绪的 IO/timer/通道 ⇒ `Poll::Pending`，executor 照常推进 timer 与其他任务）；②**同步阻塞 / 长时不 yield**（poll 内忙等、同步锁等待、同步析构 ⇒ 占住 executor 线程，current-thread runtime 上 timer/取消观察/停机等待全部停摆）；③**真正的 blocking work**（文件 IO / CPU 密集 / 阻塞系统调用 ⇒ 应移出 async executor）。框架**不做** blocking adapter（不承诺能强制终止任意 Rust 代码，也不在 `FxScope` 内部再造 watchdog 线程伪装可抢占）：②③ 交给 `tokio::task::spawn_blocking` 或消费方自备 `ThreadPool`，任务内只 await / 收集结果。
- **截止不是硬墙钟上限（issue#94）**：`shutdown_timeout(d)` / `join_timeout(d)` 依赖 tokio timer——`d` 只在 **executor 可继续调度**时才保证「到期触发并请求 abort」；有任务卡在②的同步段里时，截止已过也要等该段返回、executor 恢复后才被观察到。`timed_out` = 截止已过计数、`still_running` = 报告返回时终止未观测、`TaskError::TimedOut` = 截止已过 + 已请求 abort：三者**都不是**「已终止」。abort 排在下一个让渡点，无 await 的同步段内排不上；外层 CI job timeout 只保 CI 进程，不改变本域语义。
- **runtime profile（issue#94）**：纯 async、无阻塞任务可用 current-thread runtime；含 blocking work 的应用必须 multi-thread runtime（或独立 worker）；UDF 不替消费方创建/切换 runtime，current-thread 上**不要**用 `block_in_place`（该 API 不适用于 current-thread）。两侧证据（`skeleton-infra/tests/fx_lifecycle.rs`，commit `f9b413d`）：`current_thread_blocked_poll_cannot_observe_shutdown_deadline`（阻塞期间截止无法被观察，放行后只能看到「已过期」）与 `multi_worker_observes_shutdown_deadline_while_one_worker_is_blocked`（另一 worker 照常观察截止，被阻塞任务不被标成已终止）。

**实测**（单批，Windows 10 x64 / 16 核 / rustc 1.96.0；`cargo run --release -p udf-skeleton-infra --features tokio,memgov --example fxscope_multidim` ⑤停机段；粗测供判级，跨批波动 10–30% 属常态）：shutdown 排空已完结条目 **252ns/条目**（10k 条目 join_next 收割面）；shutdown 中止在途 111µs（100 park 任务 close+abort_all+收割）；`shutdown_timeout` 守卫设定 5ms 中位 7ms、超时命中 3/3（报告形 `timed_out>0` 判定；超出部分=Windows 计时器粒度+传播开销）。

```rust
use skeleton_infra::fx::FxScope;

let scope = FxScope::new();
let handle = scope.spawn_tracked(async { 41 + 1 }).unwrap();
// assert_eq!(handle.join().await, Ok(42));  // 需 tokio 运行时：见 tests 与 fx.rs doctest
scope.expect_body_idle();   // 任务体结束；集合是否已收割用 expect_fully_reaped_idle()
```

> 注：`join()` 需在 tokio 运行时内 await；独立可编译片段见 `examples/quickstart.rs` 与 `src/fx.rs` 单元测试（`#[tokio::test]` 十九件：spawn/abort/panic/timeout/close/shutdown 排空/超时收割/`try_reap` 增量收割面语义全钉）。

---

## skeleton — JournalPort 协议扩展（G06）

**feature**：无（skeleton 契约层零门、禁引入 serde/IO/runtime 依赖）。**来源**：issue#282（DAR G06 §5 冻结）。全部为 `JournalPort` 的**加法面**：存量 `append`/`flush`/`persist_snapshot`/`restore` 与 `Restore` 三态 Vec API 原样保留，存量实现/消费方零迁移。性能资源模型（1k/10k/100k/1M 梯度、批字节、背压、提前 Drop 实测）归 #276 配对实验，本节只冻结协议口径。

### 一、有界恢复批协议（D06-1）

冻结选型 **batch cursor**（对照：Vec+GAT 惰性流 = opener 非 dyn-safe 且泛型面最贵；visitor/回调 = CPS 传染且不可跨调用暂停；有界 policy = 只上限保护、大账本仍全量物化——三者否决理由记录在案）：

- `BoundedRestore<A>: JournalPort<A>`：GAT 关联类型 `Cursor<'c>`（opener **非 dyn-safe**，取舍同 `Store::subscribe`），`restore_cursor()` 返回 `RestoreOpen { head, cursor }`。
- `RestoreHead<S>` 三态：`Empty`（零 apply）/ `Initial`（自 initial 播全量）/ `Snapshot(S)`（自快照态播增量）。
- `RestoreCursor<A>`（**dyn-compatible**，`dyn RestoreCursor<A, Err = E>` 可用）：`next_batch(max_actions)` 按账本序供 `1..=max_actions` 条；短批仅出现在末尾；耗尽后恒 `Ok(None)`（幂等）；`Err` = fail-visible 且**游标随即失效**（无跨错误续读，续读必须重开并按实际返回对账）；`max_actions == 0` = 编程错误，实现必须 panic；资源释放 = Drop（RAII，无显式 close）。
- 契约层批上界是**条数界**（`A` 无尺寸度量面，字节预算归实现方内部缓冲策略并在其文档声明）；恢复峰值内存 ≈ 头部状态 + 单批动作，梯度实测归 #276。

### 二、耐久 capability（D06-2）

`DurabilityCapability::durability() -> DurabilityLevel`，单调档词表（`Ord`，消费方启动校验 `durability() >= 需求档`）：

| 档 | flush `Ok` 承诺下界 |
|---|---|
| `ProcessVisible` | 进程内可见（无跨崩溃承诺） |
| `ProcessCrash` | 进程崩溃重启后已 flush 前缀可恢复 |
| `OsCrash` | 文件数据已过 OS 持久化边界（**目录项持久性不在本档**，新建文件存留性由实现文档声明——file sync 与 directory-entry sync 不得混称） |
| `PowerLoss` | 内容与目录项均过界：掉电后文件与前缀都存留 |
| `RemoteReplicated` | 远端副本确认（报告前提：同时满足本地 `PowerLoss` 档） |

capability **构造期确定、实例恒定**（运行时漂移 = 违约）；未实现本 trait = 不可机器判定（按最低档假设或拒绝接入）；与 `FlushUnsupported` 配对：无持久位后端 flush 显式返回 typed 拒绝并如实报最低档。平台差异（Linux/Unix/macOS/Windows sync 语义）归实现方能力矩阵，本契约不泛化平台结论。

### 三、快照串行前缀不变量（D06-3）

单写者串行前提下冻结：① `persist_snapshot(&S)` 的 `S` 必须对应当前 writer 已 append 且 `flush(Ok)` 的动作前缀 `P`（推荐序 append… → flush Ok → persist_snapshot）；②快照提交点 = `persist_snapshot` `Ok`；③`persist_snapshot` `Err` ⇒ 旧快照原样可用；④快照写入但其后 `flush` `Err` ⇒ 提交歧义，以重开账本后 `restore` 实际返回为唯一裁决面（实现保证 head 与批次自洽，绝不 state/delta 错配）；⑤`Snapshot(S)` 之后的批次必须恰为 `P` 后继（无重无漏）。**不引入公开 watermark token**（串行不变量已钉死绑定；token 待跨后端消费方证明后再加）。

### 四、统一事务协议（D06-4）

| 调用序窗口 | 可见结果 | 恢复 / 重试责任 |
|---|---|---|
| `append` `Err` | 未接受，禁 apply（部分写入可能性由实现文档声明） | 调用方重试；非原子 append 的后端重试前先重开 restore 对账 |
| `append` `Ok` → `flush` `Err` | **提交歧义**（indeterminate） | 本进程禁 apply；崩溃恢复以 restore 实际前缀为准重放；幂等责任在动作词表（上层） |
| `flush` `Ok` → apply 前 crash | 已持久未应用 | 重启后 restore 重放（经同一装配 store 逐条 dispatch，派生 Emit 照常再生） |
| `flush` `Ok` → apply panic | 账本领先内存态 | 同上；进程内处置归实现层 Store 契约 |
| 任意边界 process crash | 已过持久化边界前缀可恢复（档位见 capability） | restore 重放整段未应用前缀 |
| 重放期派生 Emit | 内存再生 | **禁 append 回账本**（回写 = 重复计账）——恢复装配层责任 |
| 重试 / 幂等 | 端口不提供去重 id | 动作词表设计归上层（与 G01 派生动作再生、G05 typed 终局面协同） |

### 五、恢复元数据（D06-5）

0.1 冻结为**不加** `RestoreMetadata`/`RestoreReceipt`：判据「只加入跨后端通用且有消费方的字段」未满足；恢复位置语义由 `RestoreHead` + 批次序承载；行号/文件路径等实现专有诊断归实现层审计面，禁泄漏进契约层。

---

## journal — 追加式账本

**feature**：`journal`（绑 serde + serde_json + 契约 crate）。**依赖面**：serde/serde_json 仅此 feature 可达。

契约要点：**append=缓冲接受 / flush=持久点**（`append` Ok 只表示已被实现接受、**不代表已持久**；`append` Err ⇒ 调用方禁 apply 该 Action；持久化走端口 `flush`，不逐条 fsync，窗口归调用方）；**单写者**（双进程挂载同一账本=交错损坏，多进程场景上层编排）；**flush 点=持久点**（BufWriter 缓冲非逐行 flush，读侧可见性=已 flush 前缀）；行格式=版本头 `{"v":1}`（`deny_unknown_fields`——未知字段 fail-closed 拒挂载）+ action/snapshot 行 `{"t":"a"|"s", ...payload}` 平铺（**`"t"` 为顶层保留键**，payload 携带顶层 `"t"`=append 显式拒绝；payload 须序列化为 JSON 对象）。

```rust
pub trait Journal<A>
where A: Serialize + DeserializeOwned
{
    type State: Serialize + DeserializeOwned;                                    // 状态面关联类型（被 Self 钉死）
    fn append_action(&mut self, action: &A) -> Result<(), JournalError>;        // 追加 action 行（A 从参数推断）
    fn restore_stream(&self) -> Result<Option<(Self::State, Replay<'_, A>)>, JournalError>; // 流式：快照态+懒回放（全推断）
    fn append_snapshot(&mut self, state: &Self::State) -> Result<(), JournalError>; // flush 先行+写后即刷
    fn replay(&self) -> Result<Replay<'_, A>, JournalError>;                    // 实现层独有
}

pub type DynJournal<A, S> = dyn Journal<A, State = S>;   // (A, S) 焊接别名（trait-object 面）

pub const DEFAULT_MAX_RECORD_BYTES: usize = 16 * 1024 * 1024;  // 单条记录编码上限（含终止换行）

pub struct JsonlJournal<A, S> { /* … */ }
impl<A, S> JsonlJournal<A, S> {
    pub fn create(path: impl AsRef<Path>) -> Result<Self, JournalError>;  // 已存在=Err(AlreadyExists)
    pub fn create_with_limit(path: impl AsRef<Path>, max_record_bytes: usize) -> Result<Self, JournalError>;
    pub fn open(path: impl AsRef<Path>, expected_version: u32) -> Result<Self, JournalError>;
    pub fn open_with_limit(path: impl AsRef<Path>, expected_version: u32, max_record_bytes: usize) -> Result<Self, JournalError>;
    pub fn flush(&mut self) -> Result<(), JournalError>;   // 宿主停机序的 flush 位
    pub fn with_snapshot_every(mut self, n: u64) -> Self;  // 每 n 次 append 自动 flush；0/None=关
}

pub enum JournalError {
    Io { path: PathBuf, source: std::io::Error },
    Serialize(serde_json::Error),
    Corrupt { line: u64, source: serde_json::Error },
    VersionMismatch { found: u32, expected: u32 },
    RecordTooLarge { line: Option<u64>, limit: usize },   // 读侧带物理行号；写侧 None
    HeaderUnterminated,                                    // 头行缺终止换行
    InsecurePermissions { path: PathBuf, mode: u32 },      // Unix 已有文件含 group/other 位
    Poisoned { path: PathBuf },                            // 写/刷失败后 fail-stop
}

pub struct Replay<'j, A> { /* Iterator<Item = Result<A, ReplayError>> */ }
impl<'j, A> Replay<'j, A> {
    pub fn skipped_unknown(&self) -> u64;   // 未知字符串 tag/快照行跳过计数（头行不计入）
}

pub enum ReplayError {
    Io(std::io::Error),
    Corrupt { line: u64, source: serde_json::Error },
    RecordTooLarge { line: u64, limit: usize },
}
```

- 实现层 `Journal` 与契约 `skeleton::JournalPort` 分工：实现层方法名带实现层词形（`append_action`/`restore_stream`/`append_snapshot`，`replay` 独有），端口独占契约词表（`append`/`flush`/`restore`/`persist_snapshot`，返回三态 `Restore<A, S>` 物化）——两 trait 同屏 import 直呼无歧义（旧三同名双候选拒编译已结构性消灭，批 2A）。**端口 `flush` 是必需方法**（无默认实现：默认 `Ok(())` 会让无持久位的后端静默谎报持久），`Ok` 只保证到达实现方文档声明的持久化边界；不支持持久化的后端返回 `skeleton::FlushUnsupported`。状态面为关联类型 `State`（批 6A）：被 `Self` 钉死，构造一次定型（`JsonlJournal::<A, S>::create(..)`）后方法调用零 turbofish 零绑定标注；dyn 焊接面走 [`DynJournal`] 别名（`State =` 短形）。宿主要增量流式恢复用实现层 `Journal`，要端口可换性面向 `skeleton::JournalPort` 编程。
- `open`：末行无 `\n` 结尾=崩溃残行 → 截断到上一完整行边界并计数留痕（残行必未越过 flush 点=非持久，截断不丢任何已持久 action）。**恢复事务（#246）**：残尾豁免只覆盖最后一个 `\n` 之后的未终结后缀——换行结尾的完整记录（畸形 JSON/非对象/非法 UTF-8/超限）一律硬错误交回放裁决，恢复不静默扩权；合法 JSON 但缺终止换行的末行同样按残尾截断（行格式恒 `\n` 终止，无双标接受路径）。截断后必须 `sync_all` 屏障落盘才发布可写状态——屏障任一步失败 ⇒ `Err`，**永不返回半恢复的可写账本**（下一次 open 幂等重做恢复）。头行必须带终止换行（否则 `HeaderUnterminated`）。
- `create`（#212+#246）：同目录独占临时文件写头 → flush + `sync_all`（数据耐久先于发布）→ `hard_link` 原子发布（目标已存在=EEXIST，绝不覆盖）→ **unix（非 mac）`sync_all` 父目录项**（目录项耐久；失败回收发布链接+清临时+Err）。macOS/Windows 无可靠目录 sync 面=**显式弱保证**（数据已落盘、目录项耐久交卷层）。发布后句柄退场再删临时名（Windows 不留 `.tmp` 孤儿）；任一步失败回收本次名字与临时文件——目标路径不会出现半成品。`shortcut:` 依赖文件系统支持硬链接（FAT/exFAT 不支持时报底层 IO 错误）。
- **记录上限（#217）**：`DEFAULT_MAX_RECORD_BYTES`=16 MiB（含终止换行），`create_with_limit`/`open_with_limit` 覆盖；写侧经有界 sink 序列化（超限零落盘、writer 保持健康），读侧（头行/回放/快照扫描）读满 `limit` 未见换行即报 `RecordTooLarge`（带物理行号）并吞掉该行余量；超大行处理完回收行缓冲容量。
- **权限（#181）**：Unix 新建 0600（独立于 umask）；`open` 校验已有文件，含 group/other 位报 `InsecurePermissions`（**不隐式 chmod**）；Windows 隐私靠父目录 ACL 继承（不声称自动加固）。
- **写侧 fail-stop（#106 ③）**：任一 write/flush/sync 失败置 poisoned，后续 append 直接 Err 直到重开/恢复；`create` 的头行写后 flush + `sync_all`。
- `restore_stream`：自最新 "s" 行起播（快照探测=字节前缀短路，非 "s" 形行零 JSON 解析）；快照行之前的行跳过不解析；无快照行=`None`（调用方回退 initial 全量回放）。端口侧 `restore` 同扫描，物化为 `Restore` 三态。
- `replay`/`Replay`：先消费并校验头行（不计数，首条 action 仍报物理行 2）；每条记录必须是 JSON object 且顶层 `t` 为字符串——`"a"` 反序列化（payload 缺字段走 schema default）、`"s"` 与未知字符串 tag 跳过+计数；非对象/缺 tag/非字符串 tag/畸形 JSON 一律 `Corrupt`（带行号），不计入 `skipped_unknown`。
- 自动快照注记：`snapshot_every` 命中时自动 **flush**（重开后可见）；快照节奏（写快照行）归调用方（端口 `persist_snapshot` / 实现层 `append_snapshot`）。

### 在线协议与资源模型（G37，issue #313）

#### 读写生命周期（G37-D1）

- 活动 writer 期间外部 reader（`replay`/`restore_stream` 每次新开只读句柄）只 **best-effort** 观察已 flush 前缀；不保证 snapshot/action 原子视图。
- 在线一致读标准序：**停止准入 → 排空在途 → flush 成功 → drop writer → 再 open/replay/restore**。
- 干净 drop 把缓冲交给 OS（重开可见）；进程崩溃/`mem::forget` 才丢缓冲。
- 不支持多进程/多写者；禁止另一进程 truncate/replace 同一路径；在线一致读/轮换需求须宿主自建 generation/manifest 层。

#### 宿主事务模板（G37-D3）

- `append Ok → flush Ok → apply`（唯一安全序）。
- `append Err`：不得 apply；字节零落盘、writer 健康、可换对象形状重试。
- `append Ok → flush Err`：不得 apply；实例 poisoned（不可复用）；reopen 恢复后按业务幂等键判重补 apply/重试（flush Err=提交歧义，记录可能已进 OS）。
- Exactly-once 外部副作用不由 Journal 提供（at-least-once + 幂等键；exactly-once 归宿主 outbox/事务层）。

#### 平台耐久矩阵（G37-D2）

| 面 | Unix（非 macOS） | macOS | Windows |
|---|---|---|---|
| 文件数据 sync | 发布前 `sync_all`（强） | 同左 | 同左 |
| hard-link no-clobber | 原子（EEXIST） | 同左 | 同左（NTFS） |
| 父目录项 sync | `sync_all(目录)` | 无（弱保证） | 无（弱保证） |
| 权限模型 | 新建 0600 + open 拒 group/other | 同 Unix | 无 POSIX 位，靠父目录 ACL 继承 |
| 失败后残留 | 无目标、零临时（发布 sync 失败回收链接） | 同左 | 同左（句柄退场后删临时） |

macOS/Windows 的目录项耐久为显式弱保证（数据已 sync、目录项交卷层），不得描述为与 Unix 同等的掉电耐久；FAT/exFAT 等不支持硬链接的卷上 create 直接报底层 IO 错误。

#### schema 演化与压实（G37-D4）

- 跨版本：`open(path, expected_version)` 的 `VersionMismatch` 显式拒绝；迁移=离线工具（全量读 → 重写），不做跨版本 serde default 隐式猜测。
- 同版本 add-only：`#[serde(default)]` 双向兼容（旧 reader 忽略未知字段）。
- 快照 decode 失败 fail-closed（禁回退旧快照）；版本头 `deny_unknown_fields`。
- 压实无内建 API；前提=新快照已持久（`append_snapshot` 即写即刷含 sync）且 `restore_stream` 核验通过，旧段治理归宿主离线事务。

#### 整账本资源模型（G37-D5）

- 单行上限（16 MiB）之外无总文件/总 action 数上限。
- `Replay` 懒读 O(单行上限)；端口 `restore()` 物化 `Vec<A>` = O(快照后增量总量)。
- 治理：定期持久快照 + 离线归档/压实。
- 资源档执行证据（debug 面）：1 万/10 万/100 万 action 三档 append/replay/restore_stream 均线性（~4.6µs/op 量级），100 万档总文件 29 MB 越过单行上限。吞吐精确定量归基准批次。

测试锚：生命周期 `tests/g37_lifecycle.rs`；事务模板 `tests/g37_transaction_template.rs` + lib `g37_flush_err_blocks_apply_until_idempotent_retry`；schema/压实 `tests/g37_schema_evolution.rs`；资源 `tests/g37_ledger_resources.rs`；既有面（持续通过）：`journal_hardening.rs` / `journal_recovery.rs`（#246 恢复故障注入）/ `journal_interleave_matrix.rs` / `journal_port.rs`；lib 注入矩阵（create 五边界、truncate-sync 屏障、publish-sync-dir、poison、完整坏行）。

```rust,no_run
use serde::{Deserialize, Serialize};
use skeleton_infra::journal::{JsonlJournal, Journal};

#[derive(Serialize, Deserialize)]
struct Action { id: u64 }
#[derive(Serialize, Deserialize)]
struct State { count: u64 }

let mut j = JsonlJournal::<Action, State>::create("journal.jsonl")?; // 构造期一次定型
j.append_action(&Action { id: 1 })?; // 先落盘：Err ⇒ 禁 apply（A 从参数推断）
let _restored = j.restore_stream()?; // Some((快照态, 增量回放)) 或 None（全推断）
j.append_snapshot(&State { count: 1 })?; // 周期位：flush+写快照行
j.flush()?; // 宿主停机序：解释器 close → 排空 idle → flush → drop
```

> 注：`create`/`open` 涉 IO，正式落盘路径的端到端语义（含恢复装配 `SyncStore::restore_from` + 审计深度链收敛）由 `tests/journal_port.rs` 钉死。

---

## parse — 解析端口契约（G14，issue#290）

**feature**：无（skeleton 契约层零门，三端口 trait 住 `skeleton::parse`）。仓内无真实解析实现：G36 `parse_mock` 是测试替身、G25 `json` 是 JSON 双模解码工具——都不是本契约的生产解析实现，不得计入实现证据，不得以 mock 基准虚构解析性能（首个仓内真实参考 parser 落地时重新审计 G14/G25/G36 边界并解冻 Perf）。

**实现披露义务（每个真实实现必须发布可机器核对的 compatibility profile，逐项披露九域；所有非法/不可表示输入必须 fail-visible，不得静默截断/替换/丢弃）**：

| # | 披露域 | 裁决点示例 |
|---|---|---|
| 1 | 整数溢出策略 | `u64 > i64::MAX` → 降级 Float 还是 Err |
| 2 | 非有限浮点策略 | NaN/±Inf 接受与否（多数 JSON 标准不接受） |
| 3 | 负零/浮点精度 | `-0.0` 保留否；往返舍入行为 |
| 4 | 重复键策略 | 保留 / 去重（首胜/末胜）/ Err |
| 5 | 对象顺序 | 保序承诺与相等语义 |
| 6 | UTF-8/Unicode | 非法序列、代理对、转义（`\uXXXX`）错误面 |
| 7 | 尾随内容 | 对象后空白外内容 → Err 或容错 |
| 8 | strict/容错模式 | 宽松面清单（注释/尾逗号/单引号等） |
| 9 | 往返域 | `decode(encode(v)) == v` 恒成立的值域及其外行为 |

profile 未随实现交付 = 该实现不满足 G14 验收；不得虚构仓内统一 JSON 行为。MarkdownPort 实现另须披露：CommonMark 版本或方言；扩展构造降级表（Link/Image/Table/脚注/删除线各自映射）；Text 切分策略与单片段上界；错误定位粒度（偏移/行列）；**资源预算**——输入字节数、嵌套深度、事件数量上限策略（`Vec<MdEvent>` eager 返回的内存峰值至少随事件输出规模增长，实现必须给出上界或实测锚）；**超限输入必须返回 typed Err**——不得返回看似完整的部分事件流，不得静默截断。

**SQL 端口语义红线（G14）**：① `quote_ident` 处理**单个** identifier token——不解析、不拆分 `schema.table` 类限定名；限定名由调用方**逐段调用**并按方言拼接（整体传入与分段引用不是同一语义，后者才是注入面的正确用法）。② `nth` 是调用方传入的逻辑参数序号（从 1 起）；实现须披露跳号（1,3…）与重复序号映射到方言占位符（`$1`/`?`）的策略。③ **非安全证明**：本端口产出的任何文本都**不构成**对任意 SQL 字符串拼接的安全证明——identifier quoting 防的是标识符面逃逸；值必须经执行层参数绑定，禁止把 quote_ident 的成功结果称为「已防注入」。

**并发与错误责任（G14-D4/D5）**：`&self` **不等于**无状态、线程安全、重入安全或无阻塞——实现内部可有缓存、锁、共享状态或外部资源；并发/重入/阻塞约束与 Send/Sync 由**实现类型**自行声明并配并发测试；契约不给三 trait 加全局 Send+Sync bound（强加 = 破坏单线程实现者），跨线程共享由采用方对具体实现加边界。同步 CPU 解析可放 async runtime 的 blocking worker；调用方不得把未知耗时解析放在单线程 async executor 热路径。错误类型可携带敏感输入（输入片段/路径/SQL 文本/凭据）：实现 Display 不得默认输出完整原文或凭据——诊断优先偏移、行列、错误类别与安全摘要；需要格式化/跨线程的采用方在泛型边界显式加 `J::Err: Display + Send` 类约束。

可执行契约证据：`skeleton/tests/g14_parse_contracts.rs`（三 trait dyn-safe、裸错误类型 + dyn 注入、JSON 保序/重复键/序敏感、NaN 非自反、i64 全域、通配臂、SQL 空 identifier 与 nth=0 fail-visible、Markdown LIFO 验证器）。评分边界：Perf=N/A-架构（抽象端口不持真实 parser）；解冻条件 = 仓内首个真实参考 parser。

---

## testing — 测试替身

**feature**：`testing`（连带 `tokio` + `runtime`；重量=已知取舍）。轻量拆分候选 `parse-mock` **冻结中**（G36-D4）：须真实采用方 + feature isolation/依赖树/MSRV 证据才解冻；当前 `testing` 下零三方解析依赖为硬门槛（`cargo tree -e features -i tokio -p udf-skeleton-infra --features testing` 留档，证据 `verify/2026-12-17-wave3/gh-312/`）。

### ScriptedRuntime — 脚本化解释器替身

```rust
pub enum Script<A, Op> {
    Emit(A),              // 回灌一个 Action（经 ActionSender）
    Panic(&'static str),  // 任务内 panic（scope 捕获→TaskError::Panicked）
    Never,                // 永不完成（挂起面/取消竞窗用）
    Run(Op),              // 占位透传：Op 语义由采用方在任务内断言
}

/// 脚本耗尽策略（G35-D1，#311）。
pub enum ScriptExhaustion {
    Relaxed,  // 默认：脚本耗尽 = no-op（「未关注效果」测试便利）
    Strict,   // opt-in：脚本耗尽 = fail-fast panic（报文含已消费步数）
}

pub struct ScriptedRuntime<A, Op> { /* … */ }
impl<A, Op> ScriptedRuntime<A, Op> {
    pub fn new(scope: Arc<FxScope>) -> Self;
    pub fn with_exhaustion(self, policy: ScriptExhaustion) -> Self;  // builder 链式
    pub fn feed(&mut self, scripts: impl IntoIterator<Item = Script<A, Op>>);  // FIFO 消费
    pub fn remaining_scripts(&self) -> usize;   // 只读诊断：未消费步数（feed 过多可见）
    pub fn consumed_scripts(&self) -> usize;    // 只读诊断：已消费步数（耗尽对账）
    pub fn scope(&self) -> &Arc<FxScope>;
}
// 另实现 EffectRuntime<A, Op>：每次效果转发出队一脚本经 scope.spawn_tracked 执行
```

脚本耗尽**默认宽松**（`Relaxed`：no-op——忘 feed/意外多发会被静默吞，效果面断言 receive/finish 在任何模式下都必须显式写）；严格测试用 `with_exhaustion(ScriptExhaustion::Strict)` opt-in fail-fast（空脚本 panic 并报已消费步数）。只读诊断 `remaining_scripts()`/`consumed_scripts()` 使 feed 数量过多/不足可见。scope 关闸时 spawn 失败 fail-fast（禁静默丢弃 future）。标准形模板：reducer 出描述式效果 → 按脚本解释 → Emit 经回灌通道闭环保环；取消竞窗测试用 `tokio::time::start_paused`（本件不实现 clock）。

**任务终局的公共能力是 `FxScope` 级（G35-D2）**：`shutdown()`/`shutdown_timeout()` 返回 `ShutdownReport`（completed/cancelled/panicked/failed/still_running 五桶归集；shutdown 语义 = close+abort_all+take，在途任务落 cancelled——断言 completed/panicked 前须先等任务体终局）。单任务 join 句柄是 cfg(test) crate 内单测能力，**非公共 API**；外部测试以 scope 报告为统一终局。集成证据：`tests/g35_scripted_runtime_strict.rs`（严格耗尽/消费诊断/Emit 拒绝可见/scope 终局公共面/receive 证据保留）。

### TestStore — 验收面

```rust
pub struct TestStore<S, A, Op = Infallible> { /* … */ }
impl<S, A, Op> TestStore<S, A, Op>
where S: Clone + Send + Sync + 'static, A: Send + 'static, Op: Send + 'static
{
    pub fn new(root: impl Reducer<State = S, Action = A, Op = Op> + Send + Sync + 'static) -> Self;
    pub fn dispatch(&mut self, action: A);        // dispatch 并刷新 idle 快照
    pub fn receive(&mut self, expected: ExpectedEffect<Op>)
    where A: std::fmt::Debug, Op: std::fmt::Debug + PartialEq;   // peek 比对、命中才 pop；mismatch 时效果保留在队首作失败证据
    pub fn state(&self) -> &S;                    // 最近一次 dispatch 后的 idle 状态
    pub fn pending_effects(&self) -> usize;       // 只读：尚未 receive 的效果数
    pub fn finish(&self);                         // 断言无残留（第一条第 0 位 + 剩余总数）；不在 Drop panic（#210）
}

#[derive(Debug, PartialEq)]
pub enum ExpectedEffect<Op = Infallible> {
    Run { id: Option<EffectId>, op: Op },    // id: None=不校验；Some=必须同值
    Cancel { id: Option<EffectId> },
}
```

`TestStore` 自带 `CollectRuntime`（效果原样回收、永不解释——逻辑层无 IO 全测）。`receive` 队列空时区分两因：真没产效果 vs 产了但走了回灌通道（Emit 永不进 receive 队列——报错并指正解：回环语义用 `dispatch` + `state()` 断言）。Emit 回环断言形：`store.dispatch(...)` 后 `store.state()` 比对。`receive` 为 **peek-compare-pop（G35-D3）**：mismatch panic 时效果**保留在队首**作失败证据（后续 `finish` 仍会报出该残留）；mismatch panic 后本 store 不得再当作通过的 oracle 使用，复跑场景用新 `TestStore`。**Oracle 边界（G35-D4）**：TestStore 是顺序验收 oracle（单测试线程 dispatch→reduce→效果形状）；并发调度、订阅生命周期、真实停机、runtime panic 与资源边界不在其验收范围，必须用真实 `SyncStore`/`FxScope` 专项测试。`state()` 为最近一次同步 dispatch 后的快照借用，不提供并发共享读保证；mismatch/finish 的 Debug 输出仅限本地测试诊断，禁接入生产 telemetry。

### parse_mock — 解析面替身（同 feature）

`skeleton` 三解析端口（`JsonPort`/`SqlDialectPort`/`MarkdownPort`）的脚本化实现方与测试注入面。共享形状：脚本化 FIFO（`push_*` 入队，调用按序出队）；调用记录面（收到的输入原样入记录，先记录后出队，耗尽 panic 前该次输入已留痕）；**队列耗尽 panic**（fail-fast，实例随后毒化报废不可复用，`catch_unwind` 只用于断言失败面）；**记录资源治理（G36-D1）**：默认完整记录；`set_record_limit(Some(n))` opt-in 有界——每条记录面至多 n 条，超限丢弃**新**条目并计入 `dropped_records`（禁静默截断）；`clear_records`/`take_records` 显式回收，归零丢弃计数开启新统计窗，只动记录面不动脚本队列。记录是**输入快照**（`Json` 深克隆/`String` 复制），不代表 parser 实现成本。**并发 FIFO 线性化（G36-D2）**：消费序 = Mutex 临界区获锁序，非线程 spawn/调用开始顺序——指定顺序测试须 barrier/channel 显式串行化，并发测试只断言无重复消费、计数守恒与配对集合。本件零真实解析。

```rust
pub struct MockParseError { /* … */ }
impl MockParseError { pub fn new(msg: impl Into<String>) -> Self; }

pub struct MockJson { /* … */ }          // JsonPort 替身
impl MockJson {
    pub fn new() -> Self;
    pub fn push_decode(&mut self, step: Result<Json, MockParseError>);
    pub fn push_encode(&mut self, step: Result<String, MockParseError>);
    pub fn decoded_inputs(&self) -> Vec<String>;   // 收到的输入（调用序）
    pub fn encoded_values(&self) -> Vec<Json>;
    pub fn set_record_limit(&mut self, limit: Option<usize>);   // None=默认完整记录
    pub fn dropped_records(&self) -> usize;                     // 超限丢弃计数
    pub fn clear_records(&mut self);                            // 清记录+归零计数
    pub fn take_records(&mut self) -> (Vec<String>, Vec<Json>); // 取走并清空
}

pub struct MockSqlDialect { /* … */ }    // SqlDialectPort 替身
impl MockSqlDialect {
    pub fn new() -> Self;
    pub fn push_quote_ident(&mut self, step: Result<String, MockParseError>);
    pub fn push_placeholder(&mut self, step: Result<String, MockParseError>);
    pub fn quoted_idents(&self) -> Vec<String>;
    pub fn placeholder_nths(&self) -> Vec<usize>;
    pub fn set_record_limit(&mut self, limit: Option<usize>);      // None=默认完整记录
    pub fn dropped_records(&self) -> usize;                        // 超限丢弃计数
    pub fn clear_records(&mut self);                               // 清记录+归零计数
    pub fn take_records(&mut self) -> (Vec<String>, Vec<usize>);   // 取走并清空
}

pub struct MockMarkdown { /* … */ }      // MarkdownPort 替身
impl MockMarkdown {
    pub fn new() -> Self;
    pub fn push_parse(&mut self, step: Result<Vec<MdEvent>, MockParseError>);
    pub fn sources(&self) -> Vec<String>;
    pub fn set_record_limit(&mut self, limit: Option<usize>);   // None=默认完整记录
    pub fn dropped_records(&self) -> usize;                     // 超限丢弃计数
    pub fn clear_records(&mut self);                            // 清记录+归零计数
    pub fn take_records(&mut self) -> Vec<String>;              // 取走并清空
}
```

```rust
use skeleton::parse::{Json, JsonPort};
use skeleton_infra::parse_mock::{MockJson, MockParseError};

fn read_port<J: JsonPort>(j: &J) -> Result<i64, String>
where
    J::Err: std::fmt::Display,
{
    match j.decode("{}") {
        Ok(Json::Int(n)) => Ok(n),
        Ok(_) => Err("非整数".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

let mut mock = MockJson::new();
mock.push_decode(Ok(Json::Int(42)));
assert_eq!(read_port(&mock).unwrap(), 42);
assert_eq!(mock.decoded_inputs(), ["{}"], "收到的输入可断言");

let mut boom = MockJson::new();
boom.push_decode(Err(MockParseError::new("bad json")));
assert_eq!(read_port(&boom).unwrap_err(), "mock parse error: bad json");
```

证据面（G36）：`tests/parse_mock_contracts.rs`（既有：dyn/generic 注入、恰耗一步并发、毒锁 fail-fast、耗尽消息全表、队列独立）+ `tests/g36_parse_mock_records.rs`（有界记录/丢弃计数、take/clear 回收、channel 显式串行化的获锁序消费测试——逆序 spawn 正序放行）+ src 内联 `exhaustion_records_input_before_panicking_for_every_method`（五种端口方法「先记录、后耗尽 panic」顺序取证，私有状态穿透 PoisonError）。

---

## logx — 日志门面

**feature**：两层拆分（批 1，2026-10-18；ADR 0002）——`log-fs`（纯 std 零三方——域面口径，crate 树见 [§零依赖口径](#零依赖口径)：密钥掩码 + 路径解析 + `FileSink`，单开即可用文件日志）与 `log`（=`log-fs` 叠门 + log + tracing + tracing-subscriber + tracing-log：init 系门面绑定层）。日志根目录契约 `LogPathResolver` 住 `skeleton::logpath`。门面 trait=生态 `log::Log`（不自造）；核心自身永不打日志（核心零依赖，结构性排除）。

```rust
// ── log-fs 面（纯 std，域面零三方依赖）──
pub fn mask_secrets(input: &str, secrets: &[&str]) -> String;

pub struct DefaultPathResolver { /* … */ }
impl DefaultPathResolver {
    pub fn new(project_name: impl Into<String>) -> Result<Self, LogPathError>;
}
pub enum LogPathError {
    HomeUnresolvable(HomeDirUnresolvable),
    InvalidProjectName { name: String, reason: &'static str },
}
impl skeleton::logpath::LogPathResolver for DefaultPathResolver { /* … */ }
pub struct HomeDirUnresolvable;

pub struct FileSink { /* … */ }
impl FileSink {
    pub fn new(root: impl Into<std::path::PathBuf>) -> std::io::Result<Self>;   // 诊断走默认 StderrReporter
    pub fn with_reporter(
        root: impl Into<std::path::PathBuf>,
        reporter: std::sync::Arc<dyn SoftFailureReporter>,
    ) -> std::io::Result<Self>;
    pub fn with_retention(self, policy: RetentionPolicy) -> Self;   // opt-in；默认零窗口=不删
    pub fn prune(&self);                                            // 同步一轮（age→byte）
    pub fn pruned_files(&self) -> u64;                              // 权威删除计数（与 dropped_lines 互不混算）
    pub fn dropped_lines(&self) -> u64;
}
/// 有界保留（#128）：两轴独立，任一为 `None` 即该轴不生效
pub struct RetentionPolicy { /* … */ }
impl RetentionPolicy {
    pub fn new() -> Self;                                     // 零窗口 = 不删任何文件
    pub fn max_age(self, age: std::time::Duration) -> Self;   // 按文件名 UTC 日截断
    pub fn max_total_bytes(self, bytes: u64) -> Self;
}
impl std::io::Write for FileSink { /* 软失败面：恒 Ok，丢弃走计数 */ }

/// 软失败诊断出口：best-effort、不 panic、单次尝试；实现方自守不阻塞契约
pub trait SoftFailureReporter: std::fmt::Debug + Send + Sync {
    fn report(&self, message: &str);
}
/// 默认实现：忽略错误的 `writeln!(stderr)`（禁 `eprintln!`——stderr 不可写会 panic）
pub struct StderrReporter;

// ── 契约面（skeleton::logpath，零 feature）──
pub trait LogPathResolver: Send + Sync {
    fn log_root(&self) -> std::path::PathBuf;
}

// ── log 面（=log-fs + tracing 四件，门面绑定层）──
pub fn init_tracing_default(level: log::LevelFilter) -> Result<(), AlreadyInit>;
pub fn init_tracing_from_env(default_level: log::LevelFilter) -> Result<(), AlreadyInit>;

pub struct FileSinkWriter(std::sync::Arc<FileSink>);   // MakeWriter 适配壳
impl FileSinkWriter { pub fn new(sink: std::sync::Arc<FileSink>) -> Self; }

pub enum LogInitError {
    AlreadyInit,
    RootCreate { root: std::path::PathBuf, source: std::io::Error },
}

pub struct AlreadyInit;
```

**`LogPathResolver` 行为契约（G12，#288）**：①**行为契约（G12-D1）**——`log_root` 是**快速、无副作用**的解析方法：实现方不得在方法内创建目录/文件、写日志或修改全局状态；env/home/配置解析在**构造期**完成（解析不出合法根 → 构造期 typed Err，或宿主可失败工厂），失败语义不进端口。**实例内稳定**：同一实例配置不变期间，重复调用返回 `OsStr` **原生表示**相同的根路径；换根 = 构造/替换 resolver 实例，不靠同实例隐式漂移。**infallible `PathBuf`**：端口不携带 IO/路径验证错误类型（错误面不倒灌零依赖契约）。**panic 属实现方违约**：端口不捕获、不转换。②**原样传输 ≠ 可安全落盘（G12-D2）**——端口只保证「实现方返回什么，边界就原样交出什么」；**不保证**路径存在/可写/绝对/规范化/无 symlink/junction/无 mount 替换/沙箱内；`Path::is_absolute` 只证路径形态 ≠ canonical/抗 TOCTOU。绝对性校验、目录创建、权限与 symlink 行为归消费边界（`logx::init_with_file` 在任何 FS 副作用与全局订阅者状态之前拒绝非绝对根——既有 #218 契约，G12 不挪不复制）。③**原生路径保真（G12-D3）**——路径身份比较与稳定性断言一律 `OsStr` 原生表示（`as_os_str` 相等），不用组件归一比较冒充；`display()`/`to_string_lossy()` 只配诊断，禁身份比较/回写（lossy 不可逆）；不要求 UTF-8。**消费口径**：`init_with_file` 对 resolver 恰好调用一次 `log_root`，其返回值上拒相对根，零 FS 副作用；`PerChannelPathResolver::channel_root` 每次解析现取基根——resolver 实例内稳定性直接决定通道根跨拍一致性，换根 = 换实例。测试证据：`skeleton/tests/g12_logpath_port.rs`（同实例 8 次重复调用 `OsStr` 原生表示逐字稳定 / 显式副作用探针零文件系统状态创建 / 端口转发相对实现方自身 clone 零额外分配 / lossy 往返破坏原生表示）、`skeleton-infra/tests/log_path_validation.rs`（`init_with_file` 恰好一次调用 + 根驱动器相对形 `\x` 拒绝）、本机探针 `verify/2026-12-17-wave3/gh-288/probe_winpath.out`（`is_absolute`/`has_root`/prefix 分类全表 + 非 Unicode 保真 + join 语义）与 `mutation_map.md`（M1–M11 逐项分类）。

- **EnvFilter 语义**：`init_tracing_from_env` 在 RUST_LOG 未设/非法时兜底恒为 `<default_level>,skeleton=off`（框架自身埋点默认静默，宿主日志零打扰）；RUST_LOG 已设且合法时逐字生效。解析失败 fail-visible：stderr 报非法语法与回退结果（禁静默降级成另一档级别）。三种开启姿势：`RUST_LOG=debug`（全开）/ `RUST_LOG=warn,skeleton::ratelimit=debug`（单域）/ `RUST_LOG=skeleton::scheduler=trace`（单流程）。
- **桥接语义知情声明**：log 门面经 tracing-log 桥后事件 target="log"、原 target 降为 `log.target` 字段——`RUST_LOG=skeleton=debug` 不路由 log 门面行。初始化组合注记：只调 `try_init()`（其内部已含桥初始化），不得再显式 `LogTracer::init`（撞 log 单例恒 Err）。
- `mask_secrets`：命中子串→`"***"`；按长度降序替换（最长优先防半掩）；空串项跳过；恒分配一次新 String。
- **`DefaultPathResolver` 双构建默认根**：debug=编译期 `CARGO_MANIFEST_DIR`/log（框架自身开发态，零运行时猜测；采方开发态请注入自有 resolver）；release=`home_dir()/.<project_name>/log/`——release 恒不引用 CARGO_MANIFEST_DIR（开发者机器路径烧进发布物=隐私面）。home 构造期一次性解析，失败或**非绝对**显式 Err（`LogPathError::HomeUnresolvable`，禁静默落 cwd；#179）。
- **`project_name` 语法（#175/#113）**：单个 `Normal` 路径组件（一个目录名，**不是**相对路径表达式）——非空、不含 `/` 与 `\`、不含 NUL/控制字符、不是 `.`/`..`、不是盘符/UNC 前缀；debug/release 同判，非法 ⇒ `Err(LogPathError::InvalidProjectName { name, reason })`（不静默清洗——清洗会把不同输入折叠到同一目录）。
- **`FileSink`**：按日滚动 `log-YYYY-MM-DD.log` 纯追加（跨进程按行交错安全，永不改名/截断），每行 flush。失败面（#112/#184/#198）：**打开失败**=落点不变、下一行重试（只重试新行，不追认上一行）；**写/刷失败**=句柄在锁内摘除、锁外析构，当日落点降级 `主文件 → log-YYYY-MM-DD.recovery.log → 当日停写（fail-stop）`，绝不原地续写可能带半行前缀的文件；`dropped_lines` 是权威计数面，告警走可注入的 `SoftFailureReporter`（默认 `StderrReporter`，best-effort、禁 `eprintln!`、首次一条）。**恢复 ≠ 记录原子性**：不截断、不自动修复半行（日志跨进程共享，回截会删掉别的进程已追加的行）。时间戳与文件名恒 UTC（std 无本地时区 API，chrono 判否）。`new` 立即递归创建根目录（配置错误显式失败，禁等到首行才爆）；文件按日懒开（无事件不落空文件）。默认行格式：`[UTC 时间 LEVEL target] message key=value ...`（整行先合成单 String 再一次写出=行完整性前提）。**权限（#180）**：Unix 新建根 0700、日文件 0600（`mode` 独立于 umask）；**既有**根/文件带 group/other 位 ⇒ `PermissionDenied`（不静默 chmod 调用方路径）；Windows 无 POSIX 位，靠父目录 ACL 继承，**不宣称私有**。**init 失败收尾（#130）**：只回收**本次调用新建**的空根（归属由非递归 `create` 的 `AlreadyExists` 原子判定），既有根即使为空也保留。
- **保留策略（#128，opt-in）**：`RetentionPolicy` 两轴（`max_age` / `max_total_bytes`），**默认零窗口 = 不删任何文件**（既有行为零改动）。触发 = 换日/首次开文件，或显式 `prune()`（同步执行，宿主可自行后台化）。顺序 = 先 age 再 byte；**当日文件永不淘汰**（age 用 `date < cutoff`、byte 遇 `date >= today` 即停）。删除在**状态锁外**、同一 sink 的一轮清理以独立闸串行化；单条失败只聚合一条 `SoftFailureReporter` 通告 + 计数（`NotFound` 视为并发良性竞态不计），**绝不 panic、不影响后续写入**；权威删除计数 `pruned_files()`（与 `dropped_lines` 互不混算）。只管本件命名的文件（`log-YYYY-MM-DD*.log`），**跨进程保留无协调**；UTC 未来日期文件恒不删（`tests/g40_retention_matrix.rs`，G40）。经 `init_with_file` 装配的 sink **不带**保留策略（宿主需保留时自行构造 `FileSink`）。
- **`init_with_file(resolver, default_level)`**：console+file 双 sink（同一默认行格式）；过滤语义同 `init_tracing_from_env`（恒含 `skeleton=off` 兜底）；本地资源（日志根目录）先建，任何配置错误在任何全局被触碰之前显式失败（`LogInitError::RootCreate`）。签名：

```rust
pub fn init_with_file(
    resolver: &dyn LogPathResolver,
    default_level: log::LevelFilter,
) -> Result<(), LogInitError>;
```

```rust
let r = skeleton_infra::logx::DefaultPathResolver::new("agentwiki")
    .expect("debug 构建不解析 home，恒 Ok；release 构建需 home 可解析");
// debug 构建下 r.log_root() == <本 crate 工程目录>/log（编译期锚）
```

### 投递契约、递归屏障与静默面（#252）

- **部分交付与部分失败**：多 sink 扇出（logx_channels ⑤ 通道）按通道独立交付——单通道满/关不影响其余通道（部分交付=逐通道记账，`dropped_lines` 只归通道自身）；写失败按 FileSink 降级梯（主文件 → recovery → fail-stop）处理，半行恢复面=重启后新行不追认旧半行（既有 `半写→恢复` 测试钉住）。
- **失败上报递归屏障**：`SoftFailureReporter` 回写型实现（reporter 自己也打日志）被失败风暴打回同一 sink 时，**50 次失败恰 1 条告警**（warned 单向闸，不复位）；sink panic 不打毒锁位——锁位与句柄状态在 panic 前已一致化，下一行照常路由（`tests/logx_sink_recursion.rs`）。
- **静默面=零分配**：级别过滤/未注册通道/空掩码扇出路径计数分配为零；1 条启用规则每事件恰 1 次分配（`tests/log_disabled_path_alloc.rs`，计数分配器计量）。disabled/enabled p50 打印见该测试输出。

### 实测锚（2026-10-16 批 C / 2026-10-17 log-file，源码 doc 口径）

`mask_secrets` 无命中纯扫描近线性：4KiB×8 规则 ~3µs（跨机实测 2.9-4）、64 条 ~55-85µs，双轴同向增长无平方爆点（高频日志路径宜上游过滤先行再掩码）。FileSink 多维矩阵（分配逐路径/ns 锚/1-8 线程竞争/p50-p99.9）见采集器 `examples/log_multidim.rs`（2026-10-17-log-file 报告，logx 稳态锚 ~1685ns/行口径同源）。稳态锚换算警示：FileSink 每行 flush=sync_all 主导（syscall 面，µs→ms 量级）——~1685ns/行 仅纯写入面上限量级口径（≈0.6M 行/s），具体数字以重采为准。

---

## tracingx — tracing 桥

**feature**：`tracing`（连带 `runtime` + tracing + tracing-subscriber）。核心零原生输出、宿主无库内 hook 可挂——收口形态：核心出审计事件流，本桥一行接线。

```rust
pub fn bridge_events_to_tracing<
    S: Clone + Send + Sync + 'static,
    A: Send + 'static,
    Op: Send + 'static,
>(
    store: &SyncStore<S, A, Op>,
    capacity: usize,
) -> AuditTicket;
```

每个投递到的事件一条 `tracing::event!`（target `skeleton::audit`，INFO 级），字段 `seq`/`kind`（生命周期节点名=过滤聚合稳定键）/`depth`（仅 Enqueued 携带回灌深度）。**上游已升级为「串行派发」**（`SyncStore` 审计实时回调，#65 主路线①）：并发发射窗内的事件**入队补投**而非跳过，故桥**不再有「并发窗内未进回调」的缺口**；仍存在的丢弃面只有**有界待投递 FIFO 的溢出**（计入 `SyncStore::audit_delivery_drops()`，与环溢出分账）与**环溢出**（历史侧，证据=`seq` 空洞）——完整性取证走 `take_events`，见「投递语义词汇（订阅面通用）」。`capacity` 语义同 `SyncStore::subscribe_events`；返回票据 Drop=停桥（零开销恢复）。

**字段协议稳定性（G42）**：`target`（`skeleton::audit`）、`kind`（九节点名）、`seq` 与 EffectInterrupted 的身份字段（`dispatch_action_seq`/`origin_action_seq`/`effect_index`/`effect_kind`/`effect_id`）是消费方过滤/关联的稳定接口。`effect_kind` 的 canonical spelling 以显式字面量钉死为 `Run`/`Cancel`（渲染走 Debug 直书包装，与 `?EffectKind` 输出逐字节一致），**不随上游 `Debug` derive 重命名漂移**；新增效果种类 = schema/golden 同步点（golden 测试变红强制同步），映射缺项落 `unknown`（响亮的失约标记，非静默兜底）。`effect_id` 取 `EffectId::get()` 数值形态（`None` 可判读）。**订阅者成功写出 ≠ 上游无丢失**：桥只转换回调实际收到的事件，不是可靠持久审计——delivery FIFO 溢出（`audit_delivery_drops`）、环溢出（seq 空洞）、订阅者过滤/丢弃三类损失分账互不混算，取证只走 `take_events`；桥不创建全局 subscriber、不装 formatter，filter/采样/IO 属宿主责任（示例中的 `set_global_default` 仅限单次基准进程）。测试锚：`src/tracingx.rs` 三个 golden（拼写/Run/Cancel 身份字段表）+ `tests/g42_bridge_lifecycle.rs`（ticket drop 停桥落闸、多桥容量隔离）+ `tests/g42_loss_accounting.rs`（三类丢失分账）。

```rust
use skeleton::{EffectBuf, Infallible, NoFx, Reducer, Store as _};
use skeleton_infra::runtime::SyncStore;
use skeleton_infra::tracingx;

struct Step;
impl Reducer for Step {
    type State = u32;
    type Action = u32;
    type Op = Infallible;
    fn initial(&self) -> u32 { 0 }
    fn reduce(&self, s: &u32, _a: u32, _o: &mut EffectBuf<u32>) -> u32 { s + 1 }
}

let store = SyncStore::new(Step, NoFx);
let _ticket = tracingx::bridge_events_to_tracing(&store, 64);
store.dispatch(1); // → tracing::event!（target "skeleton::audit"）
store.close();
```

实测锚（2026-10-16 批 C）：桥净转译 ~10ns/事件（八分支 match + event! 兴趣缓存）；有订阅者实收再 +~11ns——桥常挂的成本集中在宿主订阅者本体。

---

## compose — 父子分片组合器

**feature**：`compose`（只需契约词汇）。协作=显式结构，字符串路由组合的封死形态。

```rust
pub fn combine<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L>(
    get: G, set: Se, wrap: W, unwrap: U, child: C, lift_fx: L,
) -> Combine<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L>
where /* 12 泛型参具名形态；G/Se=镜头，W/U=路由，C=子 Fragment，L=效果上提 */;

#[macro_export]
macro_rules! combine { /* 变体短形态 / 显式形态 */ }

pub struct Combine<PS, PA, PO, CS, CA, CO, G, Se, W, U, C, L> { /* … */ }
// impl Fragment for Combine<…>（只实现分片契约：无 initial，作根 = E0277）
```

- 六参语义：`get`/`set`=父状态内子切片的读写镜头；`wrap`/`unwrap`=子 action 上浮 / 父 action 下沉路由（`unwrap` 返回 None=本层不路由，状态克隆原样返回零效果）；`lift_fx`=子效果词表到父词表的显式上提。子效果里的 `Emit(CA)` 由核心经 `wrap` 自动上浮——`lift_fx` 只收 `Run`/`Cancel` 两形。
- **产物实现 `Fragment` 不实现 `Reducer`**：分片没有 `initial`——根状态由父 Feature 的 `initial` 显式构造（含子初值），分片只承载 reduce 委托；用作根 = **E0277 编译期拒绝**（`#[diagnostic::on_unimplemented]` 错误信息自带修复指引；禁静默空状态）。子件 bound 相应放宽为 `Fragment`：完整 Feature 经 blanket impl 仍可作子件，分片可嵌分片。
- `combine!` 三档效果面：**省略 `lift`** ⇒ 编译期闸（`assert_effect_free`）——只有子件 `Op = Infallible` 才可省（带效应子件省略 ⇒ E0271，不再静默丢效果）；**`lift:`** ⇒ 显式上提；**`discard_effects`** ⇒ 显式 opt-in 丢弃（关键字在调用点让「丢数据」显形）。**变体短形态** `combine!(Child, Parent.field, Enum::Variant)` 一体生成 wrap/unwrap（unwrap 自 `&PA` 克隆上浮，要求子 action `Clone`）；**显式形态** `wrap:`/`unwrap:`/`lift:` 逐项给（非 Clone 词表与复杂路由的逃生口）。切片表达式限 `状态类型.字段名` 裸段（泛型/路径状态退回 `combine` 显式形态）。
- **效果 ID 命名空间（#163，additive）**：独立子件**不自动可组合**——`combine`/`combine!` 原值转发子件的 `Run { id }` / `Cancel { id }`，不改写、不哈希、不重编号（`EffectId` 表示与运行时效果归属不变）。两个各自从 1 计数的子件装上同一 store 就会撞 id，`Cancel(1)` 会取消到**另一个**子件的在途效果（`cancel_unknown_id` 读侧抓不到：id 不未知，只是归属错了）。⇒ 组合方须显式声明各子件占用的 id 区间：`combine!(Child, Parent.field, wrap: …, unwrap: …, lift: …, namespaces: [("timer", 0, 999), ("http", 1000, 1999)])`（**含两端**；`Run`/`Cancel` 共用同一 id 空间 ⇒ 每子件只声明一次）。宏在**编译期**断言区间互不相交且不倒置（重叠 / 倒置 = 编译错误），判定与运行期同一函数 `skeleton::validate_effect_namespaces`（typed `Err`：`EffectNamespaceConflict::{Inverted, Overlap}`，`Display` 含子件名 + 区间 + 首个重叠 id）。**不写 `namespaces:` = 不校验 = 保持现状**（旧写法展开一字不变）；声明只在 `wrap`/`unwrap`/`lift` 全写的显式形态提供，短变体三档捷径臂不提供。**已知限制**：声明完备性无校验（漏声明某子件不报错）。
- 零 dyn 零装箱；采用方可用 `Combine<_, _, …>` 注解持有产物（匿名 `impl Fragment` 形态做不到）。

```rust
use skeleton::{EffectBuf, Fragment, Infallible, NoFx, Reducer, Store as _};
use skeleton_infra::runtime::SyncStore;

#[derive(Clone, Debug, PartialEq)]
struct Parent { total: u32, child: u32 }

#[derive(Clone, Debug, PartialEq)]
enum PAction { Child(u32), Touch }

struct ChildCounter;
impl Reducer for ChildCounter {
    type State = u32;
    type Action = u32;
    type Op = Infallible;
    fn initial(&self) -> u32 { 0 }
    fn reduce(&self, s: &u32, a: u32, _out: &mut EffectBuf<u32, Infallible>) -> u32 { s + a }
}

fn counter_fragment() -> impl Fragment<State = Parent, Action = PAction, Op = Infallible> {
    skeleton_infra::combine!(ChildCounter, Parent.child, PAction::Child)
}

struct ParentFeature;
impl Reducer for ParentFeature {
    type State = Parent;
    type Action = PAction;
    type Op = Infallible;
    fn initial(&self) -> Parent { Parent { total: 100, child: 0 } }
    fn reduce(&self, s: &Parent, a: PAction, out: &mut EffectBuf<PAction, Infallible>) -> Parent {
        match a {
            PAction::Child(_) => counter_fragment().reduce(s, a, out),
            PAction::Touch => Parent { total: s.total + 1, child: s.child },
        }
    }
}

let store = SyncStore::new(ParentFeature, NoFx);
store.dispatch(PAction::Child(2)); // unwrap 路由 → 子迁移 → set 写回切片
store.dispatch(PAction::Touch);    // 未路由：本层自理，子切片不动
assert_eq!(*store.snapshot(), Parent { total: 101, child: 2 });
store.close();
```

实测锚（2026-10-16 批 C）：组合税个位数 ns——combine! 装配 vs 等义手装单 Feature 的 dispatch 全含差值五轮交错中位 ~0-2ns（闭包全 ZST 逐字内联、子 EffectBuf 空态零分配）。

### 融合写入迁移（`FragmentInto` / `combine_into!` / `Buffered`，issue#235 二段）

**opt-in**：旧 `combine!` + `Fragment` 的代码零改动，也**不会自动**获得融合收益——融合路径的产物只实现 `FragmentInto`（效果直接写进泛型 sink，嵌套层只叠加静态映射，不建中间缓冲）。

**旧写法**（效果经子 `EffectBuf` 暂存后转交父缓冲）：

```rust
// 父 Feature 的 reduce 里：
child_fragment().reduce(s, a, out)            // Fragment

fn child_fragment() -> impl Fragment<State = Parent, Action = PAct, Op = Infallible> {
    combine!(Child, Parent.child, PAct::Child)
}
```

**新写法**（只改 reduce 里那一行）：

```rust
child_fragment().reduce_into(s, a, out)       // FragmentInto；out 是根 sink（EffectBuf: EffectSink）

fn child_fragment() -> impl FragmentInto<State = Parent, Action = PAct, Op = Infallible> {
    combine_into!(
        ChildInto,                             // 子件原生实现 FragmentInto
        Parent.child,
        wrap: PAct::Child,
        unwrap: |p: &PAct| match p { PAct::Child(c) => Some(*c), PAct::Touch => None },
        lift: |_e: Effect<u32, Infallible>| core::iter::empty()  // Emit 由 wrap 自动上浮
    )
}
```

**兼容桥**：子件只有 `Fragment`（不适合改写）时用 `combine_into!(Buffered::new(Child), …)`——`Buffered<F>` 保留旧 `reduce` 的语义与时点（内部仍走一次有界子缓冲转交），是过渡而非融合。

**组合宏形态对照表（#327 统一形态表）**：

| API 形态 | 子 trait | 子缓冲 | lift | namespace 校验 | branch staging cap |
|---|---|---|---|---|---|
| `combine!` / `combine()` | `Fragment` | 有（子 `EffectBuf`） | `Op=Infallible` 可省略（经 `assert_effect_free` 闸）；非空词表须显式 `lift:` / `discard_effects` | 显式形态可选 `namespaces:`（#163） | `Combine::with_branch_budget`（RAII `SinkLease`，条数界） |
| `combine_into!` / `combine_into()` | `FragmentInto` | 无（经 `MapSink` 直写父 sink） | 必须显式 `lift:`（`IntoIterator` 0/1/多输出）或 `discard_effects` | 短变体+`lift:` 与显式形态均可选 `namespaces:`（#163 同构，#327 新增） | 无独立 branch buffer——根 sink staging cap 直接约束（结构差异，非同名 API 缺口） |
| `combine_into!(Buffered::new(..), ..)` | 旧 `Fragment` 经桥接 | bridge 内有界子缓冲 | 显式 | 同 fused 宏的 `namespaces:` 规则 | 由 `Buffered`/旧 `Combine` staging 位点承载 |

组合产物只实现 `Fragment`/`FragmentInto`，不实现 `Reducer`——分片作根 = E0277 编译期拒绝（`combine.rs` `combine_into` 文档 compile_fail doctest 钉）。根状态由父 Feature 的 `initial` 显式构造。

**`combine_into!` 命名空间声明（#163 同构，#327 新增）**：变体短形态 + `lift:` 与显式 `wrap:/unwrap:/lift:` 均支持可选 `namespaces: [("子件名", lo, hi), …]`；`discard_effects` 臂不提供——丢弃路径没有 Run/Cancel 出子件，声明无对象。校验经 `$crate::compose::validate_effect_namespaces` 在**编译期** `const` 断言（重叠/倒置 = 编译错误；区间含两端；Run/Cancel 共用同一 id 空间，每个子件只声明一次）；不自动重编号、不 hash、不改 `EffectId` 表示；未声明 = 不校验 = 旧写法一字不动、零运行时开销。已知边界（#163 继承）：声明完备性不能自动验证——漏声明某个会产生 Run/Cancel 的子件不会报错；组合者须对所有可能产生 Run/Cancel 的子件分配范围。测试：`tests/g51_fused_namespace.rs`（4 项：disjoint 运行、相邻含端点、Run/Cancel 共用区间、未声明兼容）；overlap/inverted 由 `compose.rs` 宏文档 compile_fail doctest 钉。宏经 `$crate::compose::` 公开可达，外部 crate 形态与 consumer-sim 同构展开面。

**融合路径资源边界（#327）**：`CombineInto` 无中间子 `EffectBuf`（中间缓冲峰值为零），父 sink 根 staging budget 直接限制最终暂存效果条数——**有意不提供** `with_branch_budget` 同名 API；单分支公平 quota 如有需求须基于 `SinkLease::upto` 另行设计并论证不改变根级全有或全无语义。根 staging budget 是**条数界**不是字节界；「无框架中间缓冲」≠「用户 lift 闭包不分配」——lift 返回的 `IntoIterator` 若自建 `Vec` 属 caller-owned 临时资源，不受 sink cap 约束（示例优先惰性 iterator/map）。并发边界：`route_miss` 的 `AtomicU64` 不构成任何并行 dispatch 承诺；闭包/子件的 Send/Sync auto-trait 由具体泛型成员决定，捕非 Send 数据（如 `Rc`）的根 Reducer 在 `SyncStore::new` 装配点编译拒绝（compile_fail doctest 钉）。**性能证据适用范围（#327）**：#235 融合路径数字只适用于其测量夹具（单层、单 child、1:1 效果路径），不得外推；branch budget 收紧态的 −97% 是 staging **峰值内存**改善，不是吞吐提升。

**代价与边界**

- **尺寸不变**：融合用的还是同一个 `EffectBuf`；当前 `size_of::<EffectBuf<u64, Infallible>>()` = **56 B**（win32 x64 / release / commit `faec3b0d`）。cap 表示是 `Option<usize>`（`None` = 不限）；`usize::MAX` 哨兵**未采用**——它与公开 `set_effect_cap(usize::MAX)` 的合法表示碰撞。
- 融合的代价在**编译期**（多一个 `FragmentInto` 实现 / 泛型单态化），不是运行期字节。
- **不是所有 workload 都提速**：实测范围限于组合链 dispatch（本机 Windows）；维护者在 #239 记录约 −16.6%～−34.8%（本轮未独立复测）。单层/空链/小状态时收益可能落进噪声（本机同机交错配对噪声约 ±10%）。
- **回退**：保留旧 `combine!` / `Fragment`（两套并存，旧路径语义与性能不变），或把 `combine_into!` 改回 `combine!` + `reduce`。

可编译校验：`skeleton-infra/tests/migration_guide_examples.rs`（旧/新/桥三形态等义断言）。

### 分支预算（`Buffered::with_branch_budget` / `Combine::with_branch_budget` / `BufferedMut::with_branch_budget`，issue#250）

**opt-in**：预算不配（`Buffered::new` / 旧 `combine!`）则零改动零成本——无预算臂与恰界臂实测逐字节恒等（峰值与分配计数六格全等）。预算只对**旧缓冲路径**（`Buffered` 桥 / `combine!` 子缓冲）有意义：无预算时宽层子缓冲在父级转交决策前整份累积（实测 w=64 峰值 ≈2× 融合路径），预算把这层显式封顶。

```rust
Buffered::with_branch_budget(child, cap)   // cap = 该子件可预留的 credit 上限（字节面按 EffectBuf 容量计）
Combine::with_branch_budget(combine, Some(cap))  // None 臂 = 现路径零改动
```

**溢出语义 = 拒绝**（全有或全无，经既有溢出传播通道上浮到根标记）——不做延迟、不做截断（静默丢禁用）。预算沿嵌套链**向下传播共享**，任一层超限即拒。**panic 安全**：子件填充/父决策/merge 转交任一环 panic，已预留 credit 全额释放、无半构建产物外泄（`tests/compose_branch_budget.rs` 三态+嵌套+panic 矩阵）。实测：预算收紧态 w=64 峰值 6,223 B（无预算同格 202,639 B，−97%）；预算热路径分配增量 0；稳态基准偏移 ≤3.4%（<15% 归因线）。

### `route_misses` 读数语义（#327）

`Combine::route_misses` / `CombineInto::route_misses`（原地路径 `CombineMut::route_misses` 跟随同一释义）：

- **精确定义**：本实例收到 action 后 `unwrap` 返回 `None` 的累计尝试次数——**不是确认的路由 bug 数**。父层探测式把同一 action 送进 N 个子分片是正常路由流程，非目标分支的正常未命中同样计入（每拍至多 N−1 次正常 miss）；非零或增长只作诊断信号，判读须对照路由模型与预期 miss 基线。
- **口径**：只累计本实例 `unwrap=None` 调用（父层根本没把 action 送进本分片的不产生计数）；计数随实例，宏产物重建即清零（跨 dispatch 累计须装配一次持有）；`Relaxed` 读数与状态/效果迁移不构成同一原子快照；命中路径零原子操作。无默认 event/log 热路径（read-side-only 设计保留）；事件接入如采用方需求另开设计。
- 测试：`tests/g51_route_miss.rs`（5 项：命中不计数、miss 恰一次+状态原样+零效果、同实例累积、重建清零、N 分支探测 N−1 正常 miss 口径）。

### 效果出参与只写视图（`EffectWriter` / `StagingEffectSink`，#279）

B 切片已落地（加性）：**reducer 效果出参 = `EffectWriter`（只写视图，公开面仅 `push`/`push_batch`）**；`EffectBuf` 为框架权威侧存储，预算控制面（cap、overflow latch、credit 借还）留在权威侧，reducer 视图静态不可达（compile-fail doctest 7 项 E0599 即外部 crate 视角证据）。overflow latch 单调：置位唯一来源=超限写入/`mark_overflowed`，复位唯一入口=框架 `clear`（reduce 入口），用户面无通道。用户面 `EffectSink` 拆分后只留 `push`/`push_batch`；控制面（`remaining`/`mark_overflowed`/`reserve_staging`/`release_staging`）迁入 `StagingEffectSink<E>: EffectSink<E>`，仅框架 adapter（SinkLease/Buffered/组合器）可达；`FragmentInto::reduce_into<S: EffectSink>` bound 不变 ⇒ 用户 mapper 静态只可达只写面。credit checked：`release_staging` saturating（不 wrap，fail-safe）；两租约（StagingLease/SinkLease）release 路径 clamp + debug_assert 越界红（重复/超额归还在 release 构建不可超发、debug 构建立即红）。**预算口径**：count cap 是条数界，**明示非字节界**（对齐 EffectBuf 文档「资源语义」段与本文件资源表计数口径注）；weight/bytes 独立轴 0.1 不引入。

**签名翻转与 checked 组合入口（冻结稿，随组合域迁移落地生效）**：`Reducer::reduce`/`Fragment::reduce` 出参改借 `EffectWriter` 视图；`combine!` 的 checked 臂（`namespaces:` 显式声明）为默认推荐路径、unchecked 臂标注风险（P0-B 拍板：checked 组合入口强制 namespace、legacy 标注；结构化 `(namespace, local_id)` 方案否决——wire/持久化/哈希成本与 0.1 兼容面破改不成比例）。迁移一行规则：reducer 出参类型 `&mut EffectBuf` → `EffectWriter`；调用点 `&mut buf` 经 `EffectWriter::from(&mut buf)` 适配（拟稿详见 `verify/2026-12-17-wave3/gh-279/migration.md` §0）。已知移交风险：legacy 缓冲组合的借还协议在窄视图下无通道（组合产物从不作根、经用户 Feature 转发）⇒ 强世界化两案（窄世界全融合 / 组合树框架根）待组合域迁移与 G01 会签。

### 原地 reduce（`FragmentMut` / `combine_mut` / `transactional_reduce`，ADR 0012）

**opt-in**：旧 `combine` / `combine_into` 零改动。原地路径的状态出参是 `&mut S`（本层只改自己的子切片），不是旧契约的 `&S -> S`。

```rust
pub trait FragmentMut {
    type State: Send;      // 不要求 Clone：嵌套层不 clone
    type Action: Send;
    type Op;
    fn reduce_mut<S: EffectSink<Effect<Self::Action, Self::Op>>>(
        &self, state: &mut Self::State, action: Self::Action, out: &mut S,
    );
}

pub fn transactional_reduce<F, S>(fragment: &F, committed: &F::State, action: F::Action, out: &mut S) -> F::State
where F: FragmentMut, F::State: Clone;   // 唯一一次快照：committed.clone()

pub fn combine_mut<PS, PA, PO, CS, CA, CO, G, W, U, C, L>(
    get_mut: G,   // Fn(&mut PS) -> &mut CS（旧 set 的位置）
    wrap: W, unwrap: U, child: C, lift: L,
) -> CombineMut<…>   // impl FragmentMut（无 set：子切片原地改，不按值交接）
```

- **每拍一次根快照**：`transactional_reduce` 里 `committed.clone()` 是整拍唯一一次框架层 clone；嵌套层直接改工作副本，miss = 什么都不做（旧路径 miss 要 `state.clone()` 再丢弃）。
- **根自己驱动事务**：根契约仍是 `Reducer`——它的 `reduce` 调 `transactional_reduce`；分片作根没有 `initial`（同 `combine` 的 E0277）。
- **旧件混用**：`BufferedMut::new(old_reducer)` 把任意 `Reducer` 当原地子件（子自己那份 `&CS -> CS` clone 保留，只消组合链上每层框架 clone）。
- **无部分提交**：panic ⇒ 工作副本随栈展开丢弃、已提交状态不动；效果预算溢出 ⇒ store 按 ADR 0011 的全有或全无拒绝整段。
- **工作副本隔离**：`get_mut` 只借出本层子切片，兄弟切片在类型层面不可达（借用检查器证明）；已提交快照从未被借用为 `&mut`。
- **d=1 / 单层不迁移**：单层没有层间 clone 可省，只剩「克隆 → 原地改 → move 回」的常量税（pilot 实测 +14%～+45%；全格下 w16/o1 小状态形状最高约 2.5×）⇒ 单层保持 `combine` / 手写路由。
- **路由表（2026-11-30 全格实测包络；135 格 × 2 target × 2 层 × 10 配对轮，win32 x64 / release）**：默认用 `combine_into!`（fused，540 组配对无回退，最大 1.031；s=64 KiB 子集 96 格仅 1 格 1.163，且该格属 mut 包络）；`combine_mut` 在「d≥2 且 f≥1 且非（w≥16 且 target=Last）」的 200 组配对无回退，此包络内优先原地路径；`f=0`（零效果）用 fused（包络外中位比最高：mut 2.54×、compat 1.25×）；`d=1` 与「w≥16 且 Last」用 fused（不要 mut：d1 最高 2.54× @ s=8、1.54× @ s=64 KiB；w≥16 且 Last 最高 1.19×）。跨平台（ubuntu x64 / macos arm64）方向一致；包络外数字见 `reports/2026-12-01-perf-dim5.md`（本地留存，不入库）与 ADR 0012 §7。
- 收益取决于 `size_of::<State>()`、链深与 hit/miss 比例（实测包络与反例见 ADR 0012）；它不是「无条件更快」的默认路径。

**`transactional_reduce` 三层契约（#328）**：「无部分提交」不能合并成一句「全事务回滚」，必须分三层表述——
1. **helper 自身（状态工作副本事务）**：`committed` 从未被 `&mut` 借用，输入状态不可变；panic 时工作副本随栈展开丢弃、不返回 ⇒ 已提交状态不动。`F::State: Clone` 只在根层要求（嵌套 `FragmentMut` 的 State 不要求 Clone）；根快照 clone panic 发生在任何 `reduce_mut` 改状态/产效果之前。
2. **`EffectSink`（效果回滚归 sink）**：helper **不**回滚已 push 的效果，也不查询通用 sink 的 overflow——`EffectSink::push` 允许实现为立即外部写入；接到立即执行型 sink 后宣称「事务回滚」是契约误用（边界测试：`tests/g52_panic_oracle.rs::immediate_sink_effects_are_not_rolled_back_by_helper`）。
3. **SyncStore 集成面（整拍原子发布）**：根 Reducer 收到本地 `EffectBuf`；reduce 成功返回后 store 先查溢出再发布状态、转发效果；reducer panic 或根缓冲溢出 ⇒ 整段（状态+效果）不发布。这是 **store + staged sink** 提供的保证，不是泛型 helper 或 trait 的普遍保证。

**直接调用方契约（#328）**：用可 staging 的 sink（如 `EffectBuf`），reduce 正常返回后**先查 `EffectBuf::overflowed()` 再发布**——helper 不拒收、不丢弃返回的工作副本（不返回 `Result`），「不可发布」的裁决是调用方责任（`g52_panic_oracle.rs::staged_sink_overflow_gate_is_caller_duty`）。**不嵌套**：helper 是根事务边界；嵌套层内再调用会另开快照并额外 clone（「一次外层调用的框架快照」限定）。

**clone 保证的层级（#328）**：根事务一次 snapshot clone（`transactional_reduce` 内唯一一处框架 clone）；嵌套层 `CombineMut::get_mut` 只借出本层切片，嵌套层契约**不要求 Clone**（类型层证明：`tests/g52_state_clone_boundary.rs::nested_fragment_mut_states_need_no_clone`，非 Clone 状态链可编译可运行）；`BufferedMut` 包旧 Reducer 时，旧 reducer 自身的 `&CS -> CS` clone 保留、单独计入（`buffered_mut_legacy_clone_is_counted_separately`：根快照传递 1 次 + 旧契约自产新状态 1 次）；miss 不动工作副本——直接 `reduce_mut` 驱动完全零 clone；经 `transactional_reduce` 只剩根边界那一次事务快照（旧路径 miss 在 `Fragment::reduce` 里还要 `state.clone()`）。`FragmentMut::State: Send` / `Action: Send`；非 Send 状态在 `combine_mut` 装配点拒绝（compile_fail doctest）；根 Reducer 的 Send+Sync 由 SyncStore 界收紧，auto-trait 由具体泛型成员决定，不做 unsafe 包装。

**panic / overflow 可观察 oracle（#328）**：nested 叶 push-then-panic——`CountingFx` 证明 panic 拍效果**实际执行次数为零**（不是「执行了但无可观察副作用」），成功拍计数精确增长（`g52_panic_oracle.rs::nested_leaf_push_then_panic_effects_never_run`）；budget overflow——被拒 transition 的已暂存效果一条不执行，放开预算后同动作精确执行（`g52_panic_oracle.rs::overflow_rejected_transition_runs_zero_effects`）；panic 注入层位矩阵：根 unwrap / 根 get_mut / 中间子 FragmentMut / wrap / lift 各一条（`tests/g52_panic_layers.rs`，5 项；每条判定：panic 上浮、载荷含层位标签（store 经 `resume_unwind` 原样重抛）、已提交状态不动、效果零执行、panic 收据精确）；最深 `BufferedMut` 叶由 `compose_mut.rs::nested_chain_deep_panic_discards_whole_transition` 覆盖（#259 已关闭，不得再记为缺口）。

**`combine_mut` EffectId 命名空间（#163 纪律，具名函数形态）**：`combine_mut` 是具名函数而非宏——无 `namespaces:` 臂；效果 ID 区间用公开 const validator 手动声明（可整段复制进采用方装配文件）：

```rust
use skeleton::{EffectNamespace, validate_effect_namespaces};

// Run 与 Cancel 共用同一 id 空间 ⇒ 每个子件一个区间；区间**含两端**。
const _: () = assert!(
    matches!(
        validate_effect_namespaces(&[
            EffectNamespace::new("timer", 0, 999),
            EffectNamespace::new("http", 1000, 1999),
        ]),
        Ok(())
    ),
    "子件效果 ID 区间重叠或倒置——独立子件不自动可组合",
);
```

不自动重编号、不 hash、不改 `EffectId` 表示；声明完备性由调用方负责。**不新增 `combine_mut!` 宏**（ADR 0012 裁决保留）；`route_misses` 释义完全跟随 #327（见上）。**性能证据适用范围（#328）**：`compose_mut_gradient`（#266）是首轮固定 workload 基线，不是 OLD↔NEW 配对优化结果；#238/ADR 0012 的 135 配置 full-grid 是历史配对摘要，原始 RUN2 在 gitignored 本地路径，tracked repo 不可独立复算——不得冒充当前 Criterion artifacts；推荐包络见上「路由表」条（d≥2、f≥1 且非 (w≥16 且 Last) 优先原地路径；d=1、f=0、w≥16&Last 是包络外反例，不得抹去）；预算臂（`BufferedMut::with_branch_budget` opt-out/exact/tight）专属 benchmark 与配对重跑归预注册基准批次。

```rust
use skeleton::{EffectBuf, Reducer};
use skeleton_infra::compose_mut::{BufferedMut, combine_mut, transactional_reduce};

#[derive(Clone, Debug, PartialEq)]
struct Pair { total: u32, a: u32 }

struct AddA;                     // 旧 Reducer：&u32 -> u32（自己那份 clone 保留）
impl Reducer for AddA { /* State = u32, Action = u32, Op = u64 */ }

struct Root;
impl Reducer for Root {
    type State = Pair; type Action = u32; type Op = u64;
    fn initial(&self) -> Pair { Pair { total: 0, a: 0 } }
    fn reduce(&self, s: &Pair, a: u32, out: &mut EffectBuf<u32, u64>) -> Pair {
        let frag = combine_mut(
            |s: &mut Pair| &mut s.a,                  // 只借出 a：total 与兄弟切片不可达
            std::convert::identity,                   // wrap
            |a: &u32| Some(*a),                       // unwrap = None ⇒ miss（零拷贝）
            BufferedMut::new(AddA),
            std::iter::once,                          // lift
        );
        let mut next = transactional_reduce(&frag, s, a, out);
        next.total += 1;                              // 父自有字段由父层原地改
        next
    }
}
```

可编译校验：`skeleton-infra/tests/compose_mut.rs`（四项语义门）；四路径等义钉在 `tests/compose_matrix_equivalence.rs`。

---

## view — 语言无关视图桥

**feature**：`view`（绑 serde_json + `udf-std-ext/json`；ADR 0007 §4.2-5 跨 crate 开门）。**依赖面**：契约词汇住 `skeleton::view`（零依赖）；机器与读侧参考实现住 `skeleton_infra::view`。规范唯一权威 = `docs/view-region-spec.md` v1；命名工件 = `docs/view-bridge-constants/`（manifest 真源 + TS/Py/C 生成物 + CI `--check` 断言）。
> TS 侧运行时契约以 `docs/view-region-reader.ts` 为准（测试 `docs/view-region-reader.test.ts`、bench `docs/view-region-reader.bench.ts`）；本节 TS 相关描述为镜像摘要，如有出入以上述文件为准。

```rust
pub struct ViewBridge<S, A, M, I, J, R> { /* 订阅票据 + 单锁折叠态 + eager 区域通道 */ }
impl ViewBridge<S, A, M, I, J, R> {
    pub fn mount<T: Store<State = S, Action = A>>(store: T, map: M, intents: I, encoders: Encoders<J, R>)
        -> Result<Self, MountError>;   // 装配期：bindings() 恰调一次 + 路径编译/重复/前缀/覆盖校验（全构建 typed）
    pub fn bind(&self, path: &str) -> Result<BindingId, BindError>;  // ID=登记序；未覆盖绑定 typed 拒；失败不占 ID
    pub fn seal(&self) -> Result<(), SealError>;  // 捕获一次稳定 Store 快照投影 + 初始区域全量（水位 2）；幂等
    pub fn send_intent(&self, intent: Value) -> Result<bool, IntentError>; // Ok(false) = 闭门
    pub fn take_patches(&self) -> PatchBatch;   // 水位 (from/to/protocol_version) + resync 位
    pub fn snapshot_doc(&self) -> Result<Snapshot, SnapshotError>;  // 已提交投影值 + 同源水位；不完整即 Err
    pub fn region_version(&self) -> u64;        // 区域头版本（与 to_version 同源）
    pub fn projection_panics(&self) -> u64;     // 降级显形计数（对齐 subscriber_panics 先例）
    pub fn pre_seal_notifications(&self) -> u64; // 封板前到达的通知累计（装配纪律违约的可见面）
}
```

要点：桥 = 纯订阅者（票据归桥，Drop = 注销；store 所有权随桥）；**装配是检查型生命周期**：`mount`（声明捕获/编译/校验，fallible）→ `bind`（登记序 ID，未覆盖 typed 拒）→ `seal`（一次稳定 Store 快照投影 + 初始区域全量，初始 even 水位=2）→ 之后才允许 dispatch；封板前到达的通知只计数（`pre_seal_notifications`），不投影不发布；**版本 = 已提交的 even 发布序列**（封板 2、每条通知 +2；odd 只在发布进行中可见，永不外露为已提交版本；JSON `to_version`/`Snapshot.version`/区域头共用同一 even 水位）；桥版本同样禁 wrapping——`advance` 在 `u64::MAX`（含 `MAX-1` 偶对齐界）耗尽时拒绝推进 ⇒ 桥转 **poisoned（fail-visible typed 降级）**，不伪装旧版本继续服务（`view::g38_exhaustion_fail_closed::bridge_version_exhaustion_poisons_without_wrap` 钉住双近界，G38-D3/D5）；`snapshot_doc` 只吃**已提交投影值 + 同一临界区的水位**，任何绑定缺已知良好值 ⇒ `SnapshotError::Incomplete`（禁把部分树当完整快照）；投影 panic = 计数 + resync + 有界修复重投影（耗尽 ⇒ `Raced`）；错误面 = `MountError` / `SealError` / `SnapshotError` / `BindError::UncoveredBinding`；未知标签跳过（读侧 `view::read` 实现一次，TS/Py/C 镜像复刻，禁整区失败）；正典验收环 `examples/view_bridge_demo.rs`，行为面 `tests/view_bridge_test.rs` 与 `tests/view_region_wire.rs`；双通道失败矩阵 / backing conformance / Coverage Partial 观察面契约 / region rollover 消费者契约 = `tests/g38_view_bridge_refine.rs`（需要 `runtime,view` 面）；cell/桥/region_id 耗尽注入（私有态近界）= `src/view.rs` 同模块 `g38_exhaustion_fail_closed`；reader 对抗组合 / 资源预算 wrapper / canonical 码 / kind 词表语义 = `tests/g39_region_reader_refine.rs`（需要 `view` 面），TS 侧证据 bench = `docs/view-region-reader.bench.ts`（`node docs/view-region-reader.bench.ts`，仅 NEW 形态，不与 Rust 配对判读），Rust 侧 reader×writer 并发与大档证据臂 = `benches/infra.rs::view_region_reader_resource`（churn=retries=64 搅动下读进度、retry1=单次尝试成本，写者 RAII 收尾禁泄漏线程）。

**v1 线格式与区域发布（#171/#187/#222 §B）**：Header 32B 冻结——`0..4` magic `UVBR`、`4..6` protocol major、`6..8` flags、`8..16` **8 字节对齐的 publication sequence**（原子读写）、`16..20` region_id、`20..24` binding_count、`24..32` index_offset(=32)。写事务：`odd → payload → index/header（跳过 seq 字节）→ even`；读事务是**两个独立入口**——`read_snapshot(&[u8], decls)` 用于不可变快照，`read_lock_free(..)` 用于 SAB（前后 acquire-load 必须相等且 even；odd/变化先拒后有界重试，耗尽报 `RetryExhausted`）。TS 镜像（`docs/view-region-reader.ts`）对应两入口 `readRegionSnapshot` / `readRegionLockFree`，并多一条 **SAB 快照防护**：`Uint8Array` 可直接视图到 `SharedArrayBuffer`，而快照入口只读一次序列、无 acquire→重试——并发写者交错时可能接受撕裂快照（Rust `&[u8]` 借用规则不允许同等并发写，这是跨语言不对称面）；故 `readRegionSnapshot` 拒绝 SAB-backed view（API 误用 = `TypeError`，不是协议数据错误、不伪装 `RegionError`），SAB 并发读只走 `readRegionLockFree`，宿主要么传独立稳定拷贝要么用 lock-free 入口（真 SAB 写者交错测试见 `docs/view-region-reader.test.ts` §③，G39-D1）。`RegionBacking` 必须提供对齐原子 publish-sequence 能力（默认 `Unsupported`，装配期拒绝 SAB 模式，**禁字节拷贝降级**）；自定义 backing 属 trusted adapter：启用 lock-free region 前必须通过 conformance 套件（`tests/g38_view_bridge_refine.rs::assert_backing_conformance`：固定容量、字节视图一致、序列同址/对齐、Release/Acquire 跨线程可见、odd/even 可见性、顺序写不丢失；默认 trait 实现（Unsupported）在该套件的序列能力探测上被拒，G38-D1）；backing/encoder 的 panic 在桥边界 contain 成 typed 失败；事务中途失败 ⇒ 区域 unavailable，唯一恢复口 `reseed_region()`。**region_id 变化（rollover/reseed）⇒ 旧 offsets/index 全部失效（G38-D5）**：条目从区域起点重排，消费者侧缓存的 offsets 必须丢弃全量重读（水位延续单调，禁把旧索引当有效缓存；`g38_view_bridge_refine.rs::region_rollover_invalidates_old_offsets_and_keeps_watermark`）；region_id 耗尽 typed `GenerationExhausted`、禁 wrap、plan 层拒绝不动通道状态（#172）。**Coverage 观察面契约（G38-D4）**：只有 `Complete` 才能把未列 binding 解释为 unchanged——`Partial`/`Unavailable` 批内未列项缺席**不可**当 unchanged（判定权在部署配置；`coverage_only_patch_is_partial_by_contract`）。不支持 major 在读任何 v1 偏移之前拒绝；结构损坏 typed `Err`，逐条目畸形计入跳过 + resync。常量与命名工件见 `docs/view-bridge-constants/`（`--check` 在 CI 断言与 manifest 一致）。

**PayloadTag 命名空间与跨语言常量真源闸（#292，DAR G16-D1/D2）**：`view_constants_gen` 在清单解析期执行 PayloadTag 命名空间装配校验——采用方 kind 只允许 `0`（自描述）与 `0x0001..=0x7FFF`（采用方扩展）；`0x8000..=0xFFFF` 框架保留段仅 allowlist 内号可出现（`FRAMEWORK_RESERVED_TAGS`，与协议规范同步演进）。越权 kind 以 typed 消息拒绝（`kind 0xNNNN enters framework-reserved namespace …`）。自定义清单校验入口：`--manifest <path>`。分段边界五点（0/1/0x7fff/0x8000/0xffff）与 TLV(u8) 表值、TS/Python/C 生成物三方对表 golden 见 `std-ext/tests/view_tag_namespaces.rs`；`input_changed=false` ⇒ 投影恒等 oracle（含漏报字段判别力臂）见 `std-ext/tests/view_sentinel_property.rs`（采用方测试义务模板，DAR G16-D2）。

**读侧扫描与值面（#247）**：重复 BindingId 检测是 `HashSet<u32>`——O(N) 期望（ID 域是无界 `u32`：位图需 512 MiB 上界且稀疏分布更差，排序对账是 O(N log N)，均不用；分配面与旧 `Vec` 形态同级，一次按 count 预留），重复仍是结构损坏（行为不变，`tests/view_region_scan.rs` 钉首/中/尾三处）。**kind 判定面（G39-D4，跨语言分态）**：TS 镜像已把 `declaredKinds.includes`（每条目 O(D)）改为一次成 `Set` 的 `has`（O(1) 期望，语义不变：未知 kind 仍跳过 + 计数 + needsResync，kind=0 自描述不受词表约束）；Rust 侧 `read.rs` 仍为 `iter().any` 线性扫，预注册配对协议已定稿未实施（`verify/2026-12-17-wave3/gh-315/pairing-prereg.md`；实现或走 OR 分支待维护者按实测裁决——目标场景实测 D=4096 词表 × 10k 条目 ≈18.3 ms/整扫 ≈1.8 µs/条目，对照 D=1 的 dense_10000 ≈1.14 ms/整扫，O(N×D) 放大约 16×/整扫；原始数据 `verify/2026-12-17-wave3/gh-315/resource_arms_evidence.txt`）。**资源复杂度披露**：单次扫描 = O(N) 条目走查 + O(N) 重复 ID `HashSet`（#247）+ O(N) kind 判定集（分态见上）+ 解码产物 `values`；区域 bytes / 条目数预算由**调用方 wrapper** 设置（超限 typed reject + 调用方决定 resync；wire v1 禁静默截断/跳过，`g39_region_reader_refine.rs::resource_budget_wrapper_rejects_typed_and_still_scans_within_budget` 钉 wrapper 形态）。**大载荷二进制旁路**：`RegionReader::read_snapshot_raw(bytes, decls) -> RegionReadRaw<'_>` 与默认入口同一扫描（值面参数化的单一解析器，禁第二套），值面换成借用型 `RawValue`——`TAG_BYTES`/`TAG_UTF8` 零拷贝，大载荷免逐字节 `Value::Array` 物化（默认入口的 wire schema 保持逐字节数字数组不变，`RawValue::into_value()` 与默认值面逐字节等价）；**仅快照形态提供**（SAB 字节借用不可越过 `with_bytes` 调用存活），lock-free 入口恒走 owned 值面。**seqlock 内存序**（论证原文见 `view::read` 模块文档）：写事务 `release store(odd) → 段字节 → 索引+Header → release store(even)`，even 是唯一提交点，读侧 acquire 与之配对构成 synchronize-with，提交后全部字节可见；odd 窗口内的读一律拒收/重试（撕裂快照永不可接受）；序列禁 wrapping——代次耗尽 = 写侧 typed `RegionFailure::GenerationExhausted`，读者对任意 even 值（含 u64::MAX-1）照常解释。**needsResync = 部分结果契约（G39-D5）**：`needs_resync=true` 的 `values` 只是已解码部分（跳过/损坏条目缺席**不是**删除标记），禁用于完整 UI 替换——消费者必须拉 `snapshot_doc` / 完整 JSON 重同步；区域身份（regionId/sequence）仍在读取结果中，可据其判断是否同区（`g39_region_reader_refine.rs::needs_resync_marks_values_partial_for_consumer`）。**canonical 错误码矩阵（G39-D3）**：协议结构损坏 / writer odd / retry exhausted / sequence unavailable / backing panicked 的跨语言 golden 码两侧一致（Rust 钉子 `canonical_error_codes_are_all_reachable`——每行从真实输入触发且 `#[non_exhaustive]` 新变体必须扩矩阵；TS 同码在 `view-region-reader.test.ts`）；backing 实现抛出的非 `RegionError` 异常按 adapter fault 原样外传，不伪装 malformed（G39-D2/D3：自定义 backing 是 trusted adapter，未经 conformance 不得用于并发 lock-free）。**跨语言 golden**：`docs/view-golden/`（`*.bin` 冻结字节 + `*.expected.json` 手工推导快照）是 Rust/TS 镜像共享夹具——Rust 差分在 `tests/view_region_scan.rs`（字节恒等 + 输出快照 + 旁路平价三钉），TS 差分在 `docs/view-region-reader.test.ts`（`node --test` 可执行）；Python/C 未 ship，按同一夹具复刻。

**边界：同一进程内 vs 跨进程/跨重启**。桥保证的是**同一进程内**的自洽与重同步——票据、补丁水位、快照与区域版本都活在同一个桥实例里，`snapshot_doc()` 是进程内重同步原语、**不是持久化**。进程死亡后 UI 侧无从复现：**视图复现由 store/持久化层负责**（journal 回放或采用方自有存储），桥不缓存状态、不作此承诺（Android 分层对照：ViewModel 保进程内，SavedStateHandle 保进程死亡——后者不属渲染层职责）。

**纪律指向**：①视图词表用 enum 表达互斥状态、禁布尔旗子（正反例见 `skeleton::view::ViewMap` 文档与 `bindings()` 语义）；②「派生 input 覆盖 compute 实读」红线的最小可执行反例 = `tests/view_bridge_test.rs::narrow_input_leaks_stale_and_is_detectable`——漏报的**两处**签名：`projection_runs` 停滞、水位推进而补丁为空（第三处「快照真值与补丁值不等」不再适用：快照只吃已提交投影值，#104/§6，陈旧值体现在快照内容本身）。

**机制胞锁边界（#157，`Derived` / `Sentinel`）**：两枚 L1 输入键记忆化胞改走**两阶段代际协议**——①锁内快照（`Arc` 值句柄 + 代际）→ ②锁外跑采用方代码（`input` / `extract` / `compute`、`In::eq`、`Out::clone`、缓存旧值 `Drop`）→ ③重取锁，**仅当代际未变**（快照之后无人发布）才裁决 / 发布。临界区内只有句柄搬移与代际记账：采用方代码可重入同一个胞，panic 不毒化（原样穿出，胞照常可用；`input` / `compute` / `eq` / `clone` 的 panic 发生在发布之前，缓存不变）。**代际推进 checked（G38-D3，禁 wrapping）**：胞代际在发布点 `checked_add(1)` 推进——`u64::MAX` 耗尽 ⇒ 拒绝本次发布（与 stale-token 拒绝同形，`Err(next)` 原样退回），缓存保持 last-known-good，代际不回绕、旧代次空间永不复用；`Sentinel` 在耗尽处同键恒「未变」（判定面冻结）、异键恒多报 `true` 且不提交；`Derived` 在耗尽处返回本次现算值（正确性不折损）但缓存冻结。耗尽是 2^64 次发布的不可达边界，防御语义 fail-closed 不改热路径形态（#276 预注册配对 12 次尝试 / 10 有效轮，三门禁臂中位比值 0.970/1.010/0.985 ≤ MDE 1.05，判 KEEP；原始 Criterion artifacts 存 `verify/2026-12-17-wave3/rounds/`）。并发语义：`Derived::get` 允许并发未命中重复计算，算出的结果对本次请求恒正确，代际已变则**照常返回但不写缓存**（零重试）——陈旧计算不覆盖更新的已提交值，缓存里的 `(In, Out)` 恒为同一次计算的自洽配对；`Sentinel::changed` 的裁决在线性化点复核代际，撞上并发发布用新快照**重试一轮**，仍不一致则**多报 `true` 且不提交**（多报只是多做一次投影，漏报才是违约）。**线程共享门槛（编译期可见的收紧）**：`Sentinel<S, In>: Sync` 需要 `In: Send + Sync`，`Derived<S, In, Out>: Sync` 需要 `In: Send + Sync` 与 `Out: Send + Sync`（`Send` 同）——此前只需 `Send`；这是「采用方代码移出胞锁」的直接后果（比对 / 克隆在锁外读共享的快照句柄）。`In` / `Out` 为 `Send` 但非 `Sync` 的胞只能在单线程内使用。分配面：命中路径零分配不变；每次发布（未命中 / 输入变更）多一次 `Arc` 句柄分配。行为面测试：`tests/view_cells_two_phase.rs` 与 `src/view.rs` 的 `cell_lock_boundary` 单元探针。

**装配期与通知期 panic 的收容面（#167）**：`ViewMap::bindings()` / 编码器 `covers()` 的 panic 在装配边界换成 typed `MountError::{DeclarationsPanicked, CoveragePanicked { channel }}`——不裸 panic、Err 路径不留半装配桥（`store.subscribe` 在 catch/编译之后）；`input_changed`（哨兵）panic 在桥边界收容：计数 + 毒化 + **fail-open 投影**（判不出「未变」不吞成「未变」），`SyncStore` 订阅不被摘除；`project` panic 保留 last-known-good 并标不完整。

**采用方代码零锁内与 `M::View: Send + Sync` 门槛（#140）**：`ViewBridge` 的已提交投影值以不可变 `Arc` 句柄存放——桥内互斥量（`core` / `region`）下**只搬句柄与代次**，不执行任何采用方代码。运行期一律锁外的调用点：`JsonEncoder::to_json`、`RegionEncoder::encode`、`RegionBacking::{len, with_bytes, with_bytes_mut, store/load_publish_seq}`，以及 `M::View` 的 `PartialEq`（变更细闸）、`Clone`（**桥内零调用**：句柄共享取代值拷贝）与退役值的 `Drop`；两个 `covers()` 只在 `mount`（桥尚不存在的装配期）各求值一次并缓存，运行期零调用。两阶段协议：锁内捕获 `Arc` 句柄 + 提交代次 / 逐绑定脏代次 → 锁外跑采用方代码 → 锁内校验令牌后提交。JSON 交付只清**捕获到的那一代**脏位（编码期间竞态的新脏写留着，下批仍交付）；编码器 panic ⇒ 整批原子失败（不交付半成品、不清脏、不推进交付游标），桥保持可用并经 `PatchBatch::resync` / `SnapshotError::Incomplete` 显形。**锁序**：`core` 与 `region` 从不同时持有（唯一嵌套是 `region_failure → region`）；封板后 `bind` 直接 `Sealed`——这是「`core→region` 与 `region→core` 互斥」的状态机前提，若未来允许 sealed 后 bind 或改变封板顺序，必须重审锁序。**门槛（新增，编译期 E0277）**：`M::View` 必须 `Send + Sync`（`ViewMap::View` 自身约束 `Clone + PartialEq + Send + 'static` **不变**）——原因：`Arc<V>: Send` 要求 `V: Send + Sync`，而桥跨线程共享；受影响形态为 `View` 含 `Cell` / `RefCell` 等 `Send + !Sync` 类型（`Rc`、裸指针本来就过不了 `ViewMap::View` 的 `Send`，不算新增受限），逃生口与迁移做法见下段，与 #157 机制胞的门槛同质。

**迁移：视图类型为什么必须 `Send + Sync`（#232，`ViewBridge` 采用契约的一部分）**：桥把已提交的投影值存成不可变 `Arc` 句柄，并在锁外把这些句柄交给可能来自别的线程的回调（比对、编码、退役析构）。`Arc<V>` 要能跨线程共享，就需要 `V: Send + Sync`——这是「共享不可变快照」所有权模型的直接后果，不是内部优化，也不会挪到 `ViewMap` trait 或无关消费者上。`Cell` / `RefCell` 型的视图值是 `Send + !Sync`：`ViewMap` 本身照常接受（`ViewMap::View` 的约束只到 `Send`），但**不能直接当作跨线程桥快照**，挂到 `ViewBridge` 会在装配点编译失败。做法：在桥边界把领域状态投影成**自有的、不可变的、线程安全**的快照（纯数据 enum / struct）；共享可变的领域状态请在 `project` 里**读出来再发布**，不要把非线程安全的内部件透过桥暴露出去。

```rust
use std::cell::Cell;
use skeleton::view::{BindingDecl, PayloadTag, ViewMap};

struct Model { hits: u32 }

// ✗ 迁移前：视图带 Cell。直接投影照常可用，但挂不上 ViewBridge：
//    error[E0277]: `Cell<u32>` cannot be shared between threads safely
//    note: required by a bound in `ViewBridge`（`M::View: Send + Sync`）
#[derive(Clone, PartialEq)]
enum HitsCell { Hits(Cell<u32>) }

struct CellMap { decls: Vec<BindingDecl> }
impl ViewMap<Model> for CellMap {
    type View = HitsCell;
    fn bindings(&self) -> &[BindingDecl] { &self.decls }
    fn project(&self, _index: usize, state: &Model) -> HitsCell {
        HitsCell::Hits(Cell::new(state.hits))
    }
}

// ✓ 迁移后：在桥边界投影出自有的、不可变的线程安全快照
#[derive(Clone, PartialEq)]
enum Hits { Hits(u32) }

struct HitsMap { decls: Vec<BindingDecl> }
impl ViewMap<Model> for HitsMap {
    type View = Hits;
    fn bindings(&self) -> &[BindingDecl] { &self.decls }
    fn project(&self, _index: usize, state: &Model) -> Hits { Hits::Hits(state.hits) }
}
```

上例三件事均已用独立工程实编验证：`CellMap` 不挂桥直接投影可编译可运行；`HitsMap` 经 `ViewBridge::mount` 装配成功；`ViewBridge::mount(store, CellMap::new(), …)` 报上面那条 E0277。

**热路径分配面（#169/#174）**：区域发布走**复用批缓冲**——编码器经 `RegionWriter` 的段窗口（`with_buffer` / `begin_segment`）把每段 TLV **直接写进**桥独占的批缓冲（`Seg` 只记 `(entry, len, at)` 偏移），`execute_plan` 再把这批字节一次拷进背衬、**填充字节在目标区就地补零**；因此稳态发布是「每变更绑定 **0 次分配 / 1 次拷贝**」，只余每拍常数 2 次（索引镜像 `entries.clone()` + 段落位表，按 issue「可证明可忽略即有意保留」）。`RegionWriter::json_blob` 直接 `serde_json::to_writer` 进缓冲（不再 `to_string()` 整段临时 String），失败回退到段前不留半截 TLV。通知面把 `pending` / `changed` / `retired` / `prev` 四块容量与区域批缓冲放进**单个 scratch 槽**（`Mutex<Option<Scratch>>` + `Option::take` 移出 = 独占，**无 unsafe、不扩 `DrainExclusive` 证明**）：取用是**惰性**的——哨兵全报未变的快路径不取不放（零新增取锁、零分配）；变更拍多 2 次取锁，换掉每拍 4~6 次分配；并发通知取不到槽就临时新建（行为不变，只多分配）。归还时句柄在**锁外** `recycle`（采用方 `Drop` 不落桥内锁）。实测（本机 release，确定性事件计数，预热后）：`#169` 每拍分配 = `N+2`（N = 变更绑定数，每绑定恰 1 次 = 投影值 `Arc::new`）；`#174` 每拍 = 每绑定 1 次 + **常数 0**（全投影与哨兵过滤两种 workload 同口径；过滤档 1/16/64/256 绑定均为 1 次/拍）。A/B 配对（复用+2 取锁 vs 不复用+0 取锁，4 轮交替）：p50 改善 7%~57%（12/12 臂同向），**无历史基线二进制对照**（对照臂 = 等价改前行为的变异）。锚：`tests/view_bridge_test.rs` 的 `region_publish_has_no_per_binding_allocation` / `notify_scratch_reuse_keeps_per_action_cost_flat`；顺序/补零锚：`region_publish_order_and_padding_are_unchanged`（录制背衬 + `0xAA` 预置字节）。

---

## log-embed — 埋点规范

**feature**：`log-embed`（绑 tracing；**默认不开启**——埋点宏展开为空、tracing 依赖不进树，cargo tree 零 tracing 证明；`tracingx`/`logx` 桥不受本 feature 影响）。

**跨 crate 组合（G31-D3）**：`log-embed-all`（skeleton-infra 侧 umbrella）= 本 crate `log-embed` + `udf-std-ext/log-embed` 同时开启；默认两 feature 互相独立（开 infra 不带 std-ext 事件，反向亦然）。四组合验证面 = `skeleton-infra/tests/g31_feature_matrix.rs`（none / infra-only / both 三面 + std-ext-only 由 std-ext 测试树承载）；宏镜像 parity guard = `tests/g31_macro_parity.rs`（两 crate `embed_event!` 逐字镜像，漂移即红）。per-crate panic count 口径 = `tests/g31_panic_count.rs`（`embedded_event_panic_count` 只统计本 crate linked instance 的 callsites，不跨 crate 聚合，G31-D2）。

九域 53 调用点（`std-ext` 六域 46：retry 14 / cache 11 / scheduler 11 / fsx 5 / ratelimit 4 / iter 1；backoff 纯算术零事件（#202）；本 crate 七点：shutdown 6 + fx 1），覆盖 scheduler/ratelimit/retry/fsx/cache/shutdown/iter/fx。**计数口径**：「调用点」= `embed_event!` 宏调用——排除宏定义行、`//` 文档/注释行与全部 `#[cfg(test)]` 测试项（含 `#[cfg(all(test, ...))]`），多行调用按首行计一次；改埋点后按此口径重数，同步两 crate 的 `lib.rs`/`Cargo.toml` 注与本段（口径复测 2026-12-23）。纪律（lib.rs `embed_event!` 注）：

- **只埋行为决策点**（register/cancel/fire/裁决/拒绝/等待分段），禁埋纯计算路径（`backoff_delay` 现零事件——#202：观测上移到 `retry` 的 verdict/backoff 事件）。
- **字段化禁格式化**：字段只收数值/布尔/静态串，禁 format!/Display。
- **关联序号进字段**：seq（scheduler 堆条目）/attempt（retry 轮次）/round（ratelimit 阻塞重查轮）承载跨事件关联，不起 span。
- 级别规范：正常流转=debug / 异常路径=warn / 终态=info。事件全部在状态锁外发射（订阅方 IO 不持锁）。

**遥测边界（#203）**：淘汰 / 过期 / purge 事件**不在缓存锁内发**——锁内只收集紧凑事实（事件种类、purge / 僵尸计数、容量淘汰决策布尔），解锁 → **先析构退休批**（用户 `K::drop` / `V::drop`）→ 才调 `tracing` 订阅者。因此订阅者可重入同一个缓存（不再自锁死）、可 panic（`embed_event!` 的 panic 边界 `catch_unwind` 吸收并计入 `embedded_event_panic_count`，不投毒、不打断已提交的操作）、可阻塞（不再挡住全体缓存用户）。单线程面（`LruCache` / `TtlCache`）同序：事件在整次插入收尾之后才发。事件**不带键指纹**：`K::Hash` 是采用方代码，诊断不得为一次已提交的变更再跑一次用户 Hash（Round 3，#221 §4）；`K` 无 `Debug` / `Display` bound（加 bound = 公共 API 破坏性变更）。#82/#83 的既有契约不变：锁内仍跑键 `Hash` / `Eq` 与读侧 `V::clone`。

### 域级埋点表

| 域 | target | 事件点 | 级别 |
|---|---|---|---|
| scheduler | `skeleton::scheduler::{register,cancel,close,fire}` | 注册/取消/点火/墓碑跳过/回收重建（`fire` 带 `reclaimed` 字段）=debug（取消仅限显式 `cancel()`；`TaskHandle::drop` 静默取消不发事件）；关闸拒绝、**容量触顶拒绝注册（#58）**、回调 panic、超载退化重臂=warn；close=info；worker 退出不埋（#221 §2.5：有界进度收尾禁宿主回调） | 混合 |
| ratelimit | `skeleton::ratelimit::{try_acquire,acquire}` | 快路径拒绝与超容量拒绝=warn（available/wait_ns/capacity）；阻塞等待分段与醒后重查=debug（round/deficit）；成功扣减零事件；`wait_ns` 字段饱和到 `u64::MAX`，不回绕（#149） | 混合 |
| retry | `skeleton::retry::{attempt,verdict,backoff}` | 尝试开始=debug；重试放行=warn（backoff_ms）；停机终态=info；退避截平=warn（linear_ms→capped_ms）；`*_ms` 字段饱和到 `u64::MAX`，不回绕（#149） | 混合 |
| fsx | `skeleton::fsx::{walk,copy}` | walk 帧推进=debug（depth/sort）；copy 逐项=debug + 部分失败=warn（copied/path/error）；**TempDir Drop 清理失败不发事件**（#221 §6：析构路径只做 best-effort stderr 报告） | 混合 |
| cache | `skeleton::cache::{evict,purge}` | evict（kind=ttl=过期累计 / ttl_sweep=僵尸数 / capacity=LRU 序+驱逐后残留）=debug（真回收才发）；purge=info（回收数/残留）。**不带键指纹**——遥测不为已提交的变更多跑一次用户 `K::Hash`（#203） | 混合 |
| shutdown | `skeleton::shutdown::{registry,run,report}` | 注册成功/逐组件开始/终态 Stopped/整体报告=info；TimedOut/Failed=warn | 混合 |
| iter | `skeleton::iter::process_results` | 首 Err 短路=warn（pos=已产出 Ok 数，0 起）；next/fold 双通路各一点 | warn |
| fx | `skeleton::fx` | 托管任务 panic 归一为 `Panicked` 后若句柄已被丢（结果无人消费）=warn（msg=panic 文案）；`Ok`/`Cancelled` 无人接属设计内，不埋 | warn |

target 规范：域=`skeleton::<domain>`，子流程=`skeleton::<domain>::<phase>`——EnvFilter `skeleton::retry=debug` 按流程开，`skeleton=info` 按域开。键身份：cache 域**不再**携带任何键指纹（#203，遥测不为已提交的变更多跑一次用户 `K::Hash`）；其余域若出现键关联，以 `DefaultHasher`（定长种子）指纹承载（跨 Rust 版本不承诺稳定，仅进程内日志关联）。开启方式：`--features log-embed` + 宿主 tracing 订阅（见 [`logx`](#logx--日志门面) 的 RUST_LOG 姿势）。

---

## feature 组合与必选关系速查

| 组合 | 形态 | 说明 |
|---|---|---|
| `full` | 一键全开 | 本 crate 14 消费面叶子并集（不含 `unsafe-evidence` 证据开关；`--all-features` = full + unsafe-evidence）；采用方默认心智入口——「不懂就 full」，子开关=进阶裁剪。std-ext 七域 47 埋点由其自有 `log-embed` 承载（ADR 0005 否决跨 crate 强制耦合）；workspace 全量=两 crate 各自 `--all-features` |
| `--no-default-features` | 纯生态件面 | 常驻 14 域（行为件面；十三域零门常驻、本体纯 std；`json` 域与凭据级 `RandomId`（`random` 门）按需显式开）+ memgov 可独立（`--features memgov`） |
| 默认 | runtime + pool | pool 连带 memgov；SyncStore/PoolBase/ThreadPool 可用 |
| `log-fs` 单开 | log-fs 面零三方 | 文件日志可用（mask_secrets/DefaultPathResolver/FileSink），不拉 tracing 四件套；std-ext 常驻依赖仍在树内（**不含** `serde_json`：`json` 域经 `json` feature 才进树，`log-fs` 不点亮它） |
| testing | tokio + runtime | TestStore/ScriptedRuntime/parse_mock |
| tracing | runtime + deps | 桥在审计值面上消费 |
| config-toml | config-json + toml | 值面叠层；toml 仅此 feature 可达 |
| bench `infra` | tokio+journal+memgov+testing+pool+view | required-features 并集（hollow gate 纪律；`view` 供 #169/#174 的 `view_publish` / `view_notify` 臂） |
| example `end_to_end` | tokio+journal+testing+compose | 五件套+combine+TestStore+fx/journal 解释器标准形 |

零依赖证明口径：`cargo tree -p udf-skeleton-infra -e normal`（默认 feature 下 `skeleton` + `std-ext`，均 workspace path 非三方——**默认零三方**）；`--no-default-features --features memgov` 仍独立；`--no-default-features --features log-fs` 树内同样只有 workspace 路径依赖（`log-fs` 不点亮 `json`）。`serde_json` 是**门控依赖**（Cargo optional，ADR-0007 依赖隔离门），仅经这些 feature 进树：std-ext 侧 `json`；infra 侧 `view`（连带 `udf-std-ext/json`）、`journal`、`config-json`（后者连带 `config-toml`）。

