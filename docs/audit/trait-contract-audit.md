# 公开 Trait 契约审计（八项逐 trait 核对表）

> 交付物：GH issue #255（D-253-4 / Notify 深挖；关联 #254 / #253）。bd：udf-frame-wm68。
> 方法：从当前 main（01c5d10）三 crate 源码重新枚举全部 `pub trait`，**不沿用**旧表与
> 「只覆盖 G01–G16」的假设；枚举后逐 trait 按八项契约框架审计，每格给
> `covered` / `not-applicable`（缩写 `n-a`）/ `gap` 三态 + 一句理由 + `file:line` 证据锚。
> 功能组映射沿用 docs/audit/inventory.md 的 G01–G54 行 id（该清单同为 #244 交付物，
> 本审计的 trait 全部能在其「公开项」列对上号）。
> 审计日：2026-12-12。基线：main 01c5d10 + 本票改动（notify.rs rustdoc、async_notify.rs 测试）。

## 结果总览

| 计数 | 值 |
|---|---|
| 公开 trait 总数（三 crate） | **32**（skeleton 21 / std-ext 2 / skeleton-infra 9） |
| 八项格子总数 | 32 × 8 = **256** |
| `covered` | **160** |
| `not-applicable`（带理由） | **96** |
| `gap` | **0** |
| Notify 深挖 | 契约-实现一致；lost-wakeup 窗口**不存在**（正序消费模式），补 rustdoc 契约 2 条 + 可运行 doctest，补确定性测试 4 条（`skeleton-infra/tests/async_notify.rs`） |
| 实现缺陷 | 未发现（Notify 面零实现改动；本票只动 rustdoc 与测试） |

三态判据：

- `covered`：契约在 rustdoc 有明文 + 有证据锚（类型律 / 读侧计数 / 测试 / doctest 至少其一）。
- `n-a`：该项对该 trait 不构成契约面（纯函数无取消、纯内存无持久化等），理由随格写明，**不以空白代替**。
- `gap`：契约缺失或与实现不符——本审计为 0；曾经存在的薄点（Notify 投递序 / 退订窗口 /
  消费侧安全序）已在本票以 rustdoc + 测试收口，格子标 `covered（#255 补）`。

## Phase A — 权威 Trait Inventory（源码扫描，main 01c5d10）

排除项（非公开面，不入 32 数）：`view.rs:2083 SnapshotSource`、`runtime/local_subs.rs:43
LocalNotify`、`view/read.rs:77 TlvSink`（三者为私有 trait）；`test_support/compose_matrix_fixture.rs:315
TreeState`（`pub trait` 但所在模块私有：`skeleton-infra/src/lib.rs:160` `mod test_support;`，不可达即非公开面）。

| id | crate | 源码锚 | 组（inventory） | 方法 / 关联类型要点 | feature | 对象安全 | Send/Sync |
|---|---|---|---|---|---|---|---|
| T01 | skeleton | `lib.rs:115` | G01 | `initial/reduce`；State(Clone+Send)/Action(Send)/Op | 常驻 | 是 | 实现侧按装配面（根=Send+Sync） |
| T02 | skeleton | `lib.rs:148` | G01 | 同 T01（无 `initial`）；blanket `impl<T:Reducer>` | 常驻 | 是 | 同 T01 |
| T03 | skeleton | `lib.rs:875` | G03 | `run(Effect, &ActionSender)` | 常驻 | 是 | 解释器只须 Send（界不对称） |
| T04 | skeleton | `lib.rs:1166` | G05 | `bind/render` | 常驻 | 是 | 无显式约束 |
| T05 | skeleton | `lib.rs:1226` | G05 | `dispatch/snapshot/subscribe/sender/close/is_closed`；State/Action/Op | 常驻 | **否**（`subscribe` 泛型参，doc 明示） | State/Action: Send |
| T06 | skeleton | `lib.rs:1410` | G06 | `append/flush/persist_snapshot/restore`；Err/State | 常驻 | 是 | 无显式约束 |
| T07 | skeleton | `sink.rs:25` | G07 | `push/remaining/mark_overflowed/reserve_staging/release_staging/push_batch` | 常驻 | **否**（`push_batch<I>` 泛型） | 无 |
| T08 | skeleton | `sink.rs:191` | G07 | `reduce_into<S: EffectSink>`；State/Action/Op | 常驻 | **否**（泛型方法） | State: Clone+Send |
| T09 | skeleton | `clock.rs:55` | G08 | `now_instant/now_system` | 常驻 | 是 | Send+Sync（超trait） |
| T10 | skeleton | `config.rs:91` | G09 | `get(key)` | 常驻 | 是 | Send+Sync（超trait） |
| T11 | skeleton | `config.rs:258` | G09 | `load(&dyn EnvSource)`；Config | 常驻 | 是 | 无 |
| T12 | skeleton | `lint.rs:207` | G11 | `name/run` | 常驻 | 是 | Send+Sync（超trait） |
| T13 | skeleton | `logpath.rs:22` | G12 | `log_root` | 常驻 | 是 | Send+Sync（超trait） |
| T14 | skeleton | `parse.rs:97` | G14 | `encode/decode`；Err | 常驻 | 是 | 无（dyn 测试 parse.rs:330-336） |
| T15 | skeleton | `parse.rs:157` | G14 | `quote_ident/placeholder`；Err | 常驻 | 是 | 同上 |
| T16 | skeleton | `parse.rs:283` | G14 | `parse`；Err | 常驻 | 是 | 同上 |
| T17 | skeleton | `pool.rs:304` | G15 | `resize/metrics/subscribe_audit`；Tuning/Metrics:Borrow<PoolMetrics> | 常驻 | **否**（`subscribe_audit` 泛型参） | 无显式约束 |
| T18 | skeleton | `notify.rs:68` | G13 | `publish(version)` | 常驻 | 是 | Send+Sync+'static（超trait） |
| T19 | skeleton | `notify.rs:189` | G13 | `subscribe_notify(sink)` | 常驻 | **否**（泛型参） | 经 NotifySink bound 保证 |
| T20 | skeleton | `view.rs:137` | G16 | `bindings/input_changed/project`；View: Clone+PartialEq+Send+'static | 常驻 | 是 | View: Send；哨兵 Sync 门槛见 view.rs:606 |
| T21 | skeleton | `view.rs:170` | G16 | `intent(wire)`；Wire/Err | 常驻 | 是 | 无显式约束 |
| T22 | std-ext | `retry.rs:91` | G28 | `sleep(d)`；supertrait Clock | 常驻 | 是 | 经 Clock: Send+Sync |
| T23 | std-ext | `retry.rs:456` | G28 | `sleep(d) -> impl Future+Send` | 常驻 | **否**（RPITIT 方法） | future: Send（方法签名钉死） |
| T24 | infra | `compose_mut.rs:32` | G52 | `reduce_mut<S: EffectSink>`；State:Send/Action/Op | `[compose]` | **否**（泛型方法） | State: Send |
| T25 | infra | `journal.rs:275` | G37 | `append_action/restore_stream/append_snapshot/replay`；State | `[journal]` | 是（`DynJournal` 别名 journal.rs:330-333） | A: Serialize+DeserializeOwned |
| T26 | infra | `logx.rs:559` | G40 | `report(&str)` | `[log-fs]` | 是 | Debug+Send+Sync（超trait） |
| T27 | infra | `logx.rs:1571` | G41 | `channel/level/write/dropped_lines` | `[log]` | 是 | Send+Sync+'static（超trait） |
| T28 | infra | `pool.rs:766` | G47 | `check_spawn(worker_id)` | `[pool]` | 是 | Send+Sync+'static（超trait） |
| T29 | infra | `pool.rs:849` | G47 | `on_reject(task, &PoolHandle)` | `[pool]` | 是 | Send+Sync+'static（超trait） |
| T30 | infra | `view.rs:497` | G38 | `covers/to_json`；View | `[view]` | 是 | 无显式约束 |
| T31 | infra | `view.rs:511` | G38 | `covers/encode(view, &mut RegionWriter)`；View | `[view]` | 是 | 无显式约束 |
| T32 | infra | `view.rs:902` | G38 | `len/is_empty/with_bytes_mut/with_bytes/store_publish_seq/load_publish_seq` | `[view]` | 是 | Send+Sync+'static（超trait） |

## Phase B — 八项契约逐 Trait 审计

格式：每 trait 一表，列 = 状态 / 理由 / 证据锚。`#255 补` = 本票补齐的契约面（rustdoc
或测试，见 Phase C）。

### T01 `Reducer`（G01）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 纯同步函数调用，无在途操作可取消；取消语义在效果层（`Effect::Cancel`，lib.rs:875） |
| Blocking | covered | 纯函数禁 IO/时钟/随机/写共享态（lib.rs:135）——无阻塞面 |
| Ownership | covered | State 值语义 `Clone+Send`（lib.rs:117-121）；状态经返回值给出、效果出参化（lib.rs:137-141） |
| Reentrancy | covered | 纯函数无锁可重入；参考实现 reducer 调用不持任何锁（runtime.rs:684-687「reducer 期间不持任何锁」） |
| Ordering | covered | 效果写入序 = 转发序（lib.rs:137-138）；确定性=同序 action 序列恒同终态（lib.rs:1228-1230） |
| Error & Panic | covered | reducer panic 传播语义+计数留痕禁静默（Store doc ⑤，lib.rs:1298-1301）；部分完成=全有或全无拒绝（lib.rs:1246-1252） |
| Durability | n-a | 纯内存纯函数；持久化承诺独立成 JournalPort（lib.rs:1405-1417） |
| Concurrency | covered | `State/Action: Send`（lib.rs:117-121）；根实现装配面 Send+Sync 界（runtime.rs:1695-1700「界不对称」） |

### T02 `Fragment`（G01）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同 T01（纯同步 reduce） |
| Blocking | covered | 纯函数纪律同 T01（lib.rs:165） |
| Ownership | covered | 关联类型同 Reducer（lib.rs:151-156）；不能作根=blanket 单向封死（lib.rs:156-160，E0277） |
| Reentrancy | covered | blanket 委托单向（lib.rs:183-193）；E0034 二义处理明示（lib.rs:162-164） |
| Ordering | covered | 写入序=转发序（lib.rs:165-169） |
| Error & Panic | covered | 纪律同 T01（经 blanket 复用 Reducer::reduce） |
| Durability | n-a | 纯内存 |
| Concurrency | covered | `State: Clone+Send`；分片被组合的 Send 边界同 T01 |

### T03 `EffectRuntime`（G03）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | covered | `Effect::Cancel` 寻址语义 + panic 时 at-most-once 尝试（lib.rs:878-884）；已转发前缀不重放、已提交后缀 FIFO 续转（lib.rs:898-903） |
| Blocking | covered | run 可阻塞（宿主解释器自定）；async runtime 约束=回灌走 sender 竞争态纯准入（lib.rs:967-1006；drain 回调内阻塞式 dispatch=确定性互等死锁 lib.rs:1254-1267） |
| Ownership | covered | effect 按值取走（lib.rs:880「框架按值取走效果」）；back 句柄 Clone、弱引用接线不成环（lib.rs:911-915） |
| Reentrancy | covered | 回调运行在排空环内；重入纪律=sender 纯准入 + 自建 sender 语义显式化（lib.rs:967-1006） |
| Ordering | covered | 转发顺序 = reducer 在 EffectBuf 的写入顺序（lib.rs:877-878） |
| Error & Panic | covered | panic ⇒ 外部结果不确定（indeterminate）、不承诺 exactly-once、审计事件 `EffectInterrupted`（lib.rs:882-897）；幂等性属消费方责任（lib.rs:899-907） |
| Durability | n-a | 解释器端口无持久化承诺；账本挂点归实现层 `Journal`（journal.rs:297-310，Emit 回灌不入账=有意） |
| Concurrency | covered | `&mut self` 排空环独占调用；`A/Op: Send`；界不对称——解释器只须 Send（runtime.rs:1695-1700） |

### T04 `Driver`（G05）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 两方法同步调用，无在途操作 |
| Blocking | n-a | 框架**从不调用** Driver——驱动权在宿主（lib.rs:1183-1188），调用节奏/阻塞归属宿主循环 |
| Ownership | covered | `&mut self` + `&S` 只读借用（lib.rs:1166-1171） |
| Reentrancy | n-a | 框架不调用，重入面不存在于框架契约 |
| Ordering | covered | 帧循环/事件循环两种宿主拍形态明示（lib.rs:1185-1188） |
| Error & Panic | n-a | 框架不调用；异常归属宿主循环 |
| Durability | n-a | 呈现端口纯内存 |
| Concurrency | covered | `&mut self` 独占驱动权（lib.rs:1166-1171） |

### T05 `Store`（G05）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | covered | `close` 单向停机闸 + 闭门后入口对照表（dispatch no-op / sender false / subscribe 静默登记，lib.rs:1290-1320） |
| Blocking | covered | dispatch 阻塞至本 action 完成边界 + 两条宿主义务（同栈重入只入队；drain 回调内跨线程 join 死锁边界，lib.rs:1246-1267） |
| Ownership | covered | snapshot 返回 `Arc<State>` 值语义、同拍通知共享同一 Arc（lib.rs:1272-1274）；订阅票据所有权=Subscription（lib.rs:1038-1048） |
| Reentrancy | covered | drain 回调（EffectRuntime/订阅回调）重入纪律成文（lib.rs:1254-1267）；订阅回调 panic 摘除留痕（⑤） |
| Ordering | covered | 同序 action 序列恒同终态 + FIFO 效果续转（lib.rs:1228-1230、898-903）；并发生产者队列非空非未排空证据（lib.rs:1232-1236） |
| Error & Panic | covered | fail-visible 四条：回调 panic 摘除、解释器 panic 计数、reducer panic 留痕、锁中毒 fail-fast（lib.rs:1298-1301）；Deferred 例外与资源保护拒绝例外成文（lib.rs:1236-1252） |
| Durability | n-a | 内存契约；持久化经 JournalPort + `Restore` 三态（lib.rs:1405-1490） |
| Concurrency | covered | 并发生产者语义（①）；close 幂等 + 不承诺 quiescence（lib.rs:1310-1315）；Action 析构期 unwind 纪律（⑦ lib.rs:1303-1308） |

### T06 `JournalPort`（G06）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同步方法，无在途操作 |
| Blocking | covered | flush = 推过实现持久化边界（参考实现 BufWriter flush + sync_all，固有阻塞已显式成文，lib.rs:1440-1447） |
| Ownership | covered | 写面 `&mut` / 读面 `&self`；`Restore` 三态值语义、`#[non_exhaustive]` 加态非破坏（lib.rs:1470-1490） |
| Reentrancy | n-a | 无回调面 |
| Ordering | covered | 恢复按序 apply；重放协议=动作流经同一装配 store 逐条 dispatch（派生链再生，lib.rs:1425-1432） |
| Error & Panic | covered | typed Err；`Err ⇒ 调用方禁 apply`（契约① lib.rs:1414-1420）；`FlushUnsupported` typed 拒绝 + flush 刻意无默认实现（#106，lib.rs:1380-1400、1447-1453） |
| Durability | covered | 核心承诺面：append=缓冲接受非持久（①）、flush=显式边界（②）、进程内后端不得谎报 OS 持久（lib.rs:1385-1400） |
| Concurrency | covered | 单写者：不设跨进程锁，多进程编排归上层（lib.rs:1455-1457） |

### T07 `EffectSink`（G07）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同步内存缓冲写，无在途 |
| Blocking | n-a | 内存缓冲，无 IO 无锁 |
| Ownership | covered | `&mut` 独占写；`SinkLease` RAII panic 展开也归还剩余 credits（sink.rs:96-101、177-183） |
| Reentrancy | n-a | 无用户回调（drain_map 的 mapper 在无锁上下文由调用方驱动） |
| Ordering | covered | 写入序 = 转发序（sink.rs:26） |
| Error & Panic | covered | 溢出标志 ⇒ 整次转换全有或全无原子拒绝（sink.rs:34-36）；push_batch 选路正确性不依赖 size_hint（ADR-0011 §6，sink.rs:40-49） |
| Durability | n-a | 纯内存缓冲 |
| Concurrency | covered | `&mut self` 单写者 |

### T08 `FragmentInto`（G07）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同 T02 |
| Blocking | n-a | 纯函数（sink.rs:203 禁 IO 纪律） |
| Ownership | covered | 关联类型同 Fragment（sink.rs:192-201）；Buffered 适配器持所有权（sink.rs:216-224） |
| Reentrancy | covered | 纯函数无锁；Buffered 效果时点=子跑完再逐条转交（sink.rs:226-240） |
| Ordering | covered | 经 EffectSink 写入序=转发序；宽度预算租约语法（sink.rs:226-231） |
| Error & Panic | covered | 子缓冲溢出沿父链传回 ⇒ 全有或全无（sink.rs:226-231） |
| Durability | n-a | 纯内存 |
| Concurrency | covered | `State: Clone+Send`（sink.rs:192-197） |

### T09 `Clock`（G08）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 即时读数 |
| Blocking | n-a | 无阻塞读；MockClock 非竞争 Mutex ~11-13ns 已计量（clock.rs:96-99） |
| Ownership | covered | `&self`；返回值按值（Instant/SystemTime） |
| Reentrancy | n-a | 无回调 |
| Ordering | covered | 单调面 vs 挂钟面语义边界逐条成文（std 语义：单调非均匀、可回拨、不计闰秒，clock.rs:57-68） |
| Error & Panic | covered | 逆序差值 std 显式 Err 禁测耗时（clock.rs:66-67）；MockClock 溢出 fail-closed panic（clock.rs:97-98） |
| Durability | n-a | 时间源无持久化 |
| Concurrency | covered | `Send + Sync`（clock.rs:55） |

### T10 `EnvSource`（G09）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 单键即时读取 |
| Blocking | n-a | `var_os` 即时 |
| Ownership | covered | `&self` → `String` 按值；NotUnicode 原始 OsString 保真（config.rs:91-95、103-110） |
| Reentrancy | n-a | 无回调 |
| Ordering | n-a | 无顺序语义面（单键读取） |
| Error & Panic | covered | Missing/NotUnicode 两态 typed，非 lossy（禁 U+FFFD 静默替换，config.rs:91-95） |
| Durability | n-a | 环境读取无持久化 |
| Concurrency | covered | `Send + Sync`（config.rs:91） |

### T11 `ConfigPort`（G09）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同步装配调用 |
| Blocking | n-a | env 覆盖+校验纯计算 |
| Ownership | covered | Self 持底座、load 只看 env（config.rs:267-270）；Config 按值产出 |
| Reentrancy | n-a | `env.get` 是替身调用无锁 |
| Ordering | covered | 覆盖链次序=env 显式键压过底座（config.rs:267-270 doctest 全语义） |
| Error & Panic | covered | Missing 禁静默默认 / Invalid / Parse `source` 链（config.rs:317-321）；ConfigError 全词表含 File/Serialize（config.rs:324-364） |
| Durability | n-a | 装配端口无持久化承诺（文件面归 infra config-json/config-toml） |
| Concurrency | covered | `&self` 可共享；`dyn EnvSource` 注入形 |

### T12 `LintStage`（G11）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 阶段同步执行 |
| Blocking | covered | 锁外执行成文（lint.rs:228「锁外执行」） |
| Ownership | covered | `&mut C` 可改写（lint.rs:229） |
| Reentrancy | covered | 同类型递归合法但无防护=须自带终止条件，否则栈溢出（lint.rs:232-236 + `same_type_recursion_is_allowed_and_self_limited` 测试） |
| Ordering | covered | 注册序执行；短路时后续阶段不被调用（lint.rs:228-230） |
| Error & Panic | covered | `Err` 终止本拍 + 归属补齐（外层不覆盖内层归属，lint.rs:229-231、239-247） |
| Durability | n-a | lint 无持久化 |
| Concurrency | covered | `Send + Sync`（lint.rs:207）；全局阶段表由注册面锁保护（lint.rs:551-563 快照后锁外执行） |

### T13 `LogPathResolver`（G12）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 单次解析 |
| Blocking | n-a | 纯路径计算 |
| Ownership | covered | `&self` → `PathBuf` 按值（logpath.rs:27-30） |
| Reentrancy | n-a | 无回调 |
| Ordering | n-a | 无顺序语义面 |
| Error & Panic | covered | 不可解析语义由实现自定；默认实现构造期显式 Err 禁静默落 cwd（logpath.rs:27-30） |
| Durability | n-a | 路径解析无持久化（落盘归 logx FileSink） |
| Concurrency | covered | Send+Sync+dyn-safe 测试（logpath.rs:58-63） |

### T14 `JsonPort`（G14）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同步解析 |
| Blocking | n-a | 纯计算 |
| Ownership | covered | `&Json` 进 / `String`/`Json` 按值出（parse.rs:97-104） |
| Reentrancy | n-a | 无回调 |
| Ordering | n-a | 无顺序语义面（encode/decode 单次调用） |
| Error & Panic | covered | decode 非法输入如实 `Err` 禁静默截断/跳过（parse.rs:103）；Err 词表归实现 |
| Durability | n-a | 纯计算 |
| Concurrency | covered | dyn-safe 测试（parse.rs:330-336 `ports_are_dyn_safe`） |

### T15 `SqlDialectPort`（G14）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同步文本生成 |
| Blocking | n-a | 纯计算 |
| Ownership | covered | `&str` 进 / `String` 按值出（parse.rs:177-181） |
| Reentrancy | n-a | 无回调 |
| Ordering | n-a | 无顺序语义面 |
| Error & Panic | covered | 占位符 `nth==0` 如实 Err（off-by-one 显式化）、空标识符 fail-visible（parse.rs:163-170）；注入红线=不提供值拼接原语（parse.rs:171-175） |
| Durability | n-a | 纯计算 |
| Concurrency | covered | dyn-safe（parse.rs:330-336） |

### T16 `MarkdownPort`（G14）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同步解析（eager Vec，形状决策成文 parse.rs:268-272） |
| Blocking | n-a | 纯计算 |
| Ownership | covered | `&str` → `Vec<MdEvent>` 按值（parse.rs:293-297） |
| Reentrancy | n-a | 无回调 |
| Ordering | covered | Enter/Exit 严格 LIFO 同值配对=实现义务+消费方断言钥匙（parse.rs:231-238、293-295）；Text 切分自由明示 |
| Error & Panic | covered | fail-visible Err；降级映射须披露禁静默（parse.rs:288-291） |
| Durability | n-a | 纯计算 |
| Concurrency | covered | dyn-safe（parse.rs:330-336） |

### T17 `PoolManaged`（G15）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | resize/metrics 同步；审计关流=票据 Drop（RAII） |
| Blocking | covered | resize 事前校验非法入口拒绝 + 合法即刻生效（pool.rs:312-313）；resize 竞态语义由各实现文档化（inventory G44 注「已文档化语义，不得误改」） |
| Ownership | covered | Metrics 值语义 O(1) 读侧零分配（pool.rs:315-316）；审计票据所有权（pool.rs:318-320） |
| Reentrancy | covered | 审计回调与 Subscription 同族 Drop 契约（contain + 计数 + 显式 close，pool.rs:323-330；测试 pool.rs:336-370 三态） |
| Ordering | covered | 审计流 seq 单调 + 容量环（pool.rs:318-319） |
| Error & Panic | covered | `PoolResizeError` typed 面；票据 Drop panic contain + `pool_audit_ticket_drop_panic_count`（pool.rs:336-370） |
| Durability | n-a | 池管理无持久化 |
| Concurrency | covered | Metrics=快照读（非原子实时值，语义文档化）；审计挂点跨线程 `FnMut + Send + 'static`（pool.rs:319） |

### T18 `NotifySink`（G13）— Phase C 深挖对象

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | covered | fail-closed 摘除（panic 摘口 notify.rs:62-64；runtime/notify.rs:44-56 摘除恰一次）；票据 Drop 注销（runtime/notify.rs:60-88）；在途投递可完成后完成、不承诺 quiescent（runtime/notify.rs:112-116 + #255 补 doc notify.rs:28-29） |
| Blocking | covered | O(1) 非阻塞=宿主义务，慢/阻塞 publish 拖慢每拍 dispatch 且框架不检测（notify.rs:15-18） |
| Ownership | covered | `Box<dyn NotifySink>` 入表、表存 Weak、强引用随票据存活（runtime/notify.rs:27-34、66-72） |
| Reentrancy | covered | publish 在锁外被调（取出→调用→归还，runtime/notify.rs:104-107）；回调内自注销合法=#255 测试 `unsubscribe_from_inside_publish_stops_delivery_without_underflow` |
| Ordering | covered（#255 补） | 登记序全量投递、同拍同版本（#255 补 doc notify.rs:25-27 + 测试 `published_count_matches_subscription_count`、`mid-beat` 同水位由既有③覆盖） |
| Error & Panic | covered | panic 捕获+摘除+`subscriber_panics`/`last_cause` 成因留痕（runtime/notify.rs:118-126；测试 `sink_panic_removed_with_count_and_cause`） |
| Durability | n-a | 信号非事件流、无持久化承诺（notify.rs:1-7 M1 判据） |
| Concurrency | covered | `Send + Sync + 'static`（notify.rs:59）；槽位免锁 `alive` 闸（runtime/notify.rs:30-34）；表锁只覆盖收集窗 |

### T19 `Notify`（G13）— Phase C 深挖对象

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | covered | 票据 Drop=注销（notify.rs:190-193）；在途投递可于 Drop 返回后完成（#255 补 doc notify.rs:28-29 + 测试 `ticket_drop_inside_delivery_window_skips_dead_slot_without_corruption`） |
| Blocking | covered | 登记即时返回（无等待面）；闭门登记照常+计数显形（runtime.rs:1660-1665；测试 `register_after_close_counted_and_silent`） |
| Ownership | covered | 返回 `Subscription<S>` 恒 `#[must_use]`（notify.rs:104-107、190-193；compile_fail doctest notify.rs:85-104） |
| Reentrancy | covered | 登记线性化点=收集窗（#255 补 doc notify.rs:25-29；测试 `beat_starting_after_subscribe_returns_is_delivered_no_lost_wakeup`）；消费侧安全序 doctest（notify.rs:106-188） |
| Ordering | covered | 版本单调水位/无人订阅冻结/增减订不回退/在册逐拍对应（notify.rs:96-102）；并发严格单调=#255 测试 `concurrent_dispatch_beats_deliver_strictly_monotonic_versions`（1..=200 无跳号） |
| Error & Panic | covered | 实现方投递 panic fail-closed 归 NotifySink 契约（上表）；闭门后永无信号+计数（runtime.rs:1660-1665） |
| Durability | n-a | 版本水位纯内存（M5 判据：跳跃可检出即自愈，不落盘） |
| Concurrency | covered（#255 补） | 多 waiter 共享同一水位（同拍同版本）——#255 测试 + 既有②；投递由单排空环串行化（runtime/notify.rs:95-101 SAFETY 纪要） |

### T20 `ViewMap`（G16）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 纯投影调用 |
| Blocking | covered | project=纯投影宿主实现纪律；哨兵 false ⇒ 机器跳过该绑定（view.rs:157-163） |
| Ownership | covered | View 值词表 `Clone+PartialEq+Send+'static`（view.rs:140-143）；bindings 装配期一次性捕获（view.rs:144-151） |
| Reentrancy | covered | input_changed「input 覆盖实读」红线（误报仅性能损失、漏报=静默陈旧违约，view.rs:157-163）；Derived/Sentinel 用户代码全在胞锁外（view.rs:561-583） |
| Ordering | covered | 返回序 = project/index 入参序；绑定身份=登记序非声明序（view.rs:144-151，#104/#222） |
| Error & Panic | covered | 投影无 Err 面（纯值产出）；哨兵 panic 不毒化、胞照常可用（view.rs:561-570） |
| Durability | n-a | 投影纯内存 |
| Concurrency | covered | View: Send；`Derived/Sentinel: Sync` 门槛=In/Out Send+Sync（view.rs:606-608） |

### T21 `IntentMap`（G16）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 单次映射 |
| Blocking | n-a | 纯翻译 |
| Ownership | covered | Wire 进 / A 按值出（view.rs:172-176） |
| Reentrancy | n-a | 无回调 |
| Ordering | n-a | 单次调用无顺序面 |
| Error & Panic | covered | 未知意图/载荷畸形 fail-visible Err，禁 panic 禁吞（view.rs:175-176） |
| Durability | n-a | 纯翻译 |
| Concurrency | covered | `&self`；A 为 Action 词表（Send 边界在 Store::Action） |

### T22 `Sleeper`（G28）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 足额睡眠无取消面；可取消的睡眠走 `AsyncSleeper`（外层 future drop 即全停，retry.rs:447-450） |
| Blocking | covered | 阻塞即其职责：足额等待 `d`、禁静默缩短（欠睡=退避语义失真，retry.rs:92-93）；async 面另立 AsyncSleeper（retry.rs:456-460） |
| Ownership | covered | `&self`；supertrait Clock |
| Reentrancy | n-a | 无回调 |
| Ordering | n-a | 单次调用无顺序面 |
| Error & Panic | covered | 欠睡=契约红线（retry.rs:92-93）；MockClock 确定性推进（retry.rs:96-99） |
| Durability | n-a | 无持久化 |
| Concurrency | covered | 经 `Clock: Send+Sync`（retry.rs:91） |

### T23 `AsyncSleeper`（G28）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | covered | 取消安全锚点：sleep 内联 await、不 spawn 不装箱——外层 future drop 连带 drop 在途 sleep（retry.rs:447-450、558-560） |
| Blocking | covered | 真异步挂起强制：轮询驱动型阻塞实现禁（拖死执行器+破坏取消安全，retry.rs:458-459） |
| Ownership | covered | `&self` → `impl Future<Output=()> + Send`（retry.rs:461） |
| Reentrancy | n-a | 无回调 |
| Ordering | n-a | 单次调用无顺序面 |
| Error & Panic | covered | 禁静默缩短时长（retry.rs:459） |
| Durability | n-a | 无持久化 |
| Concurrency | covered | future: Send 方法签名钉死（retry.rs:461） |

### T24 `FragmentMut`（G52）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 纯同步调用 |
| Blocking | covered | 纯函数禁 IO/时钟/随机/写共享态（compose_mut.rs:40） |
| Ownership | covered | `&mut state` 原地切片更新；miss 不动 state（compose_mut.rs:38-42） |
| Reentrancy | covered | 纯函数无锁（compose_mut.rs:40） |
| Ordering | covered | 事务化：根快照一次、向下 `&mut`、整体返回=提交点（compose_mut.rs:50-66） |
| Error & Panic | covered | panic ⇒ 工作副本随栈展开丢弃；预算溢出 ⇒ 副本不可发布（全有或全无，compose_mut.rs:48-50） |
| Durability | n-a | 纯内存 |
| Concurrency | covered | `State: Send`；工作副本需 Clone（compose_mut.rs:34-38、54-58） |

### T25 `Journal`（G37）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同步方法 |
| Blocking | covered | BufWriter 缓冲 + `snapshot_every` 命中自动 flush（含 sync_all）（journal.rs:303-306）；flush=宿主停机序显式位（journal.rs:398-400） |
| Ownership | covered | 写面 `&mut` / 读面 `&self`；`Replay` 懒解析迭代器借用（journal.rs:318-326）；`DynJournal` 焊接别名（journal.rs:330-333） |
| Reentrancy | n-a | 无回调面 |
| Ordering | covered | replay 逐行序 + 版本头单 consume（首条 action 物理行号 2，journal.rs:318-326）；Emit 回灌不入账=重放由排空环再生（journal.rs:297-303） |
| Error & Panic | covered | 双层 Result fail-closed 禁静默跳过；`RecordTooLarge`/`Poisoned` 都不写字节（journal.rs:293-297、318-326） |
| Durability | covered | append=缓冲接受非持久（#106① journal.rs:287-291）；flush+sync_all 边界；恢复可见性=已 flush 前缀（journal.rs:311-313）；权限 #181（Unix 0600 / Windows ACL 依赖显式声明，journal.rs:384-388） |
| Concurrency | covered | 单写者（journal.rs:384 起 create-new #212 语义）；trait-object 面经 `DynJournal<A, S>` 一线可达 |

### T26 `SoftFailureReporter`（G40）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 单次报告 |
| Blocking | covered | 不可失败不可重试不可上抛（logx.rs:561-562）；StderrReporter 锁竞争/管道满残留如实声明（logx.rs:566-578） |
| Ownership | covered | `&self` + `&str` 只读借用（logx.rs:562） |
| Reentrancy | n-a | 无回调（宿主注入件自身负责递归面——D-252-5 已单测收口 `tests/logx_sink_recursion.rs`） |
| Ordering | n-a | 单次调用无顺序面 |
| Error & Panic | covered | 报告自身失败不得 panic：`eprintln!` 禁用理由成文（logx.rs:566-568） |
| Durability | n-a | 诊断通道无持久化承诺 |
| Concurrency | covered | `Debug + Send + Sync`（logx.rs:559） |

### T27 `ChannelSink`（G41）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 无注销面=进程生命期装配（同全局 logger 单次初始化纪律，logx.rs:1601-1602） |
| Blocking | covered | trait 方法全在槽位锁外调用（#129 锁边界成文，logx.rs:1596-1601） |
| Ownership | covered | `Arc<dyn ChannelSink>` 槽位共享、emit 锁外写（logx.rs:1605-1608、1593-1595） |
| Reentrancy | covered | 回调里跑消费方代码 ⇒ 重入 register/set_level=死锁边界显式声明（logx.rs:1597-1601） |
| Ordering | covered | 一通道一 sink（禁共享文件锁竞争+级别串扰，logx.rs:1571-1576）；级别槽位 AtomicU8（logx.rs:1610-1616） |
| Error & Panic | covered | write 失败=丢一行由 sink 自计数 `dropped_lines`；实现禁 panic（日志失败拖垮业务=反模式，logx.rs:1578-1584） |
| Durability | covered | 持久级/诊断级耐久词已显式（D-252-4 落 docs/reference.md logx「投递契约」节与模块 rustdoc；ChannelSink=路由面不另承诺） |
| Concurrency | covered | `Send + Sync + 'static`（logx.rs:1571）；每槽位独立 RwLock 互不阻塞（logx.rs:1593-1595） |

### T28 `SpawnGate`（G47）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 即时裁决 |
| Blocking | covered | check_spawn 即时裁决（pool.rs:766-773）；调用在锁外 |
| Ownership | covered | `&self`；Err 携带 typed 现场（pool.rs:771-773） |
| Reentrancy | n-a | 无回调 |
| Ordering | covered | `worker_id` 单调序号（pool.rs:771） |
| Error & Panic | covered | `Err(ThreadSpawnError)` typed 现场；失败路径任务原样退还禁吞（pool.rs:777-800） |
| Durability | n-a | 无持久化 |
| Concurrency | covered | `Send + Sync + 'static`（pool.rs:766） |

### T29 `RejectPolicy`（G47）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 单次处置裁决 |
| Blocking | covered | `on_reject` 锁外调用（CallerRuns 可能内联执行任意用户代码，pool.rs:853-856、918-923） |
| Ownership | covered | Task 所有权：`Ok`=策略消化 / `Err(task)`=原样退还调用方（pool.rs:855-856） |
| Reentrancy | covered | CallerRuns panic 按普通调用传播（提交线程自有语义，pool.rs:920-923）；PoolHandle 封死「策略再提交」自指递归（pool.rs:859-862） |
| Ordering | covered | DiscardOldest 换血单临界区原子（判停机/判满/pop/push 同锁，issue#118，pool.rs:862-908） |
| Error & Panic | covered | `rejected` 计数策略触发即 +1；shutdown 后已接收任务归 graceful drain、拒绝路径不得取走（pool.rs:871-908、917） |
| Durability | n-a | 无持久化 |
| Concurrency | covered | `Send + Sync + 'static`（pool.rs:849）；PoolHandle 只读受限面（窥队列/弃最旧/补入队） |

### T30 `JsonEncoder`（G38）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同步编码 |
| Blocking | n-a | 纯计算（lazy=交付时翻译，view.rs:499-501） |
| Ownership | covered | `&View` 进 / `Value` 按值出（view.rs:503-505） |
| Reentrancy | n-a | 无回调 |
| Ordering | n-a | 单次编码无顺序面 |
| Error & Panic | covered | 编码红线：穷尽 match 变体 + 全字段覆盖（漏字段=UI 静默陈旧，只有 round-trip 断言咬得住，view.rs:503-505） |
| Durability | n-a | 值面编码无持久化 |
| Concurrency | covered | `&self`；View 关联类型线程边界随采用方（JSON 值面） |

### T31 `RegionEncoder`（G38）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同步编码 |
| Blocking | n-a | 纯计算（展平写入） |
| Ownership | covered | `&View` 进、写进可复用批次缓冲（view.rs:515-517；RegionWriter 批内复用零每段分配 view.rs:704-712） |
| Reentrancy | covered | panic 在桥边界 contain（订阅保持存活）（view.rs:517） |
| Ordering | covered | 恰好一段非空、结构完整 TLV（短批纪律 view.rs:513-516）；新鲜度判据=区域头 publish-sequence（view.rs:511-513） |
| Error & Panic | covered | 零段/多段/段内残留=编码器故障 `RegionFailure::EncoderOutput`，不作为「无值」发布；空输出≠删除标记（view.rs:514-516） |
| Durability | n-a | 区域发布非持久化 |
| Concurrency | covered | Coverage 装配期定（view.rs:512）；eager 通道=通知路径变更即编（view.rs:511-513） |

### T32 `RegionBacking`（G38）

| 项 | 状态 | 理由 / 证据 |
|---|---|---|
| Cancellation | n-a | 同步回调写 |
| Blocking | covered | `with_bytes_mut` 借出写窗=宿主实现内自理锁（view.rs:908-910）；一次事务拆两次调用、调用之间非事务边界（view.rs:899-901） |
| Ownership | covered | 固定容量、地址稳定（禁原地增长，view.rs:906-908）；`&mut [u8]` 只经回调借出、框架零 unsafe 零裸指针（view.rs:904-906） |
| Reentrancy | covered | 宿主实现内自理锁/内存序——重入面归宿主（view.rs:909-910） |
| Ordering | covered | 原子发布序列=必需能力：header 8..16 对齐原子 release store / acquire load；事务边界=publish-sequence odd→even（view.rs:899-901、910-912） |
| Error & Panic | covered | 能力缺失=`SeqError::Unsupported` 显式拒（默认实现返回 Err 而**非**降级拷贝——字节拷贝不等价原子写，view.rs:910-914、919-925） |
| Durability | n-a | 共享内存面无持久化承诺 |
| Concurrency | covered | `Send + Sync + 'static`（view.rs:902）；序列字与 header 字节同一共享内存位置契约（SAB 形，view.rs:914-918） |

## Phase C — Notify 深挖（D-253-4 指定薄点）

### 窗口分析（契约 vs 实现）

问题：订阅/等待者注册与版本检查之间是否存在 lost-wakeup 窗口？

结论：**正序消费模式下不存在**。逐窗核对（证据 = `skeleton-infra/src/runtime/notify.rs`）：

1. **登记 vs 收集窗**：登记序 = 「表 push（表锁内）先于闸自增（Release）」（notify.rs:60-72）；
   投递侧 = 「闸 Acquire 判读通过后必经表锁收集」（notify.rs:96-101）。若本拍收集窗已过，
   新登记不进本拍（漏一拍）；但下一拍**必达**——闸自增 Release / 投递侧 Acquire 保证
   后续任何 beat 都看到该口。钉死测试：`beat_starting_after_subscribe_returns_is_delivered_no_lost_wakeup`
   （会合通道编排投递窗进行中的登记，断言 B 首个版本=2，无跳号）。
2. **消费侧初值窗**：无人订阅期间版本冻结、不补涨（notify.rs:96-102；测试
   `ticket_drop_stops_delivery_and_version_freezes`）。因此「先快照后订阅」存在陈旧窗
   （订阅前最后一拍无信号、版本比较不可检出）——这是**契约已显式化的安全序要求**
   （#255 补 doc notify.rs:30-33）：**先登记、后取首帧快照**，正序下快照之后的一切提交
   必有信号。附可运行 doctest（notify.rs:106-188）。
3. **取消清理窗**：票据 Drop 与投递窗竞争 → 投递前 `alive` 复查跳过死槽（issue#73，
   notify.rs:108-112）；摘除闸回落恰一次（`alive.swap` 唯一裁决，notify.rs:27-56）。
   钉死测试：`ticket_drop_inside_delivery_window_skips_dead_slot_without_corruption`
   （会合通道在投递窗内注销，断言死槽零调用 + 后续版本照常衔接无下溢）。
4. **版本单调（并发）**：版本推进与投递在同一排空租约内（`DrainExclusive` SAFETY 纪要，
   notify.rs:83-88）⇒ 并发 dispatch 的 beats 全序串行。钉死测试：
   `concurrent_dispatch_beats_deliver_strictly_monotonic_versions`（4 线程 × 50 拍 =
   严格 1..=200）。
5. **多 waiter 共享水位**：同拍同版本（notify.rs:101-117 同一 `version` 值逐口投递）；
   既有测试② + panic 摘除后健康口同水位（测试③）。
6. **回调内自注销**：publish 中 drop 自己的票据 → 即时摘除、闸恰回落、后续零投递、
   版本冻结照旧。钉死测试：`unsubscribe_from_inside_publish_stops_delivery_without_underflow`。

### 本票补的 rustdoc（skeleton/src/notify.rs，仅文档不改实现）

- 模块「语义要点」新增 2 条（notify.rs:25-33）：投递序与退订窗口（登记线性化点、
  在途投递不承诺 quiescent）、消费侧防丢唤醒序（先登记后首帧快照，反向顺序的陈旧窗成文）。
- `Notify` trait 新增可运行 doctest（notify.rs:106-188）：契约层自含 ToyStore 演示
  安全序四步（登记 → 首帧快照 → 见版本拉现态 → 票据 Drop 注销）。

### 本票补的测试（skeleton-infra/tests/async_notify.rs，追加 4 条，全部确定性零 sleep）

| 测试 | 钉死的契约 |
|---|---|
| `beat_starting_after_subscribe_returns_is_delivered_no_lost_wakeup` | 登记返回后开拍的 dispatch 必达；收集窗线性化（窗内登记不进本拍）；版本 1→2 衔接无跳号 |
| `ticket_drop_inside_delivery_window_skips_dead_slot_without_corruption` | 投递窗内注销 ⇒ 死槽零调用；闸回落恰一次（无下溢）；版本照常衔接 |
| `concurrent_dispatch_beats_deliver_strictly_monotonic_versions` | 200 并发拍版本严格 1..=200（排空租约串行化） |
| `unsubscribe_from_inside_publish_stops_delivery_without_underflow` | 回调内自注销合法：即时摘除、此后零投递、空窗冻结不补涨 |

确定性手段：`mpsc::sync_channel(0)` 会合（BlockingSink 的 publish 在投递环内与主线两次
会合），零 sleep、零时序断言。既有 8 条 §5.3 断言不动，全文件 12/12 绿。

### 外部对标（≥1）

- **tokio::sync::Notify**（<https://docs.rs/tokio/latest/tokio/sync/struct.Notify.html>，2026-12-12 读）：
  wait 原语模型——`notify_one()` 在 `notified().await` **之前**调用会把 permit 存进 Notify，
  下一次 `notified().await` 立即完成（「pre-registration notify 被记住」= 其防丢唤醒机制）；
  多次 notify 只存一个 permit（静默合并）；mpmc 场景要求先 `Notified::enable()` 再
  `try_recv`，否则并发 recv 有「一个 permit 两个 waiter、一个饿死」的经典丢唤醒。
- **与我们做法的差异**：(a) 我们没有 wait 原语——投递口是被推送的回调，等待面由宿主
  自持（通道/线程），因此 tokio 的 permit 记忆机制无对应物；我们的防丢唤醒靠**契约序**
  （先登记后首帧快照）+ **版本水位可检出**（合并/丢拍见跳跃即重取现态自愈，M5），而非
  记住历史通知（我们是「信号非事件流」M1——合并是特性不是缺陷）。(b) tokio 的并发
  recv 饿死窗在我们面上结构性不存在：投递只在单排空环内串行逐口全量（同拍同版本），
  不存在两 waiter 抢一个 permit。(c) 两者的共同精神：**唤醒与数据检查的次序必须成文**
  ——tokio 把它写进 `enable()` 的用法文档，我们把它写进 trait rustdoc（#255 补）。

## 缺口处置与 D-253-4 终态

- `gap` 计数 = 0。曾经薄的 Notify 面（投递序 / 退订窗口 / 消费侧安全序）已在本票
  以 rustdoc + 4 条确定性测试收口（上文 Phase C），格子标 `covered（#255 补）`。
- 未发现实现缺陷 ⇒ 无需拆实现子票；实现零改动符合「rustdoc-only」边界。
- **D-253-4 裁定**：验收证据「逐 trait 八项契约核对表 + 缺口补文档」已交付
  （本文件入库 + notify.rs rustdoc 补充），审计面 256 格全三态无空白，Notify 薄点
  裁决=契约与实现一致、文档薄已补、lost-wakeup 窗口不存在（正序模式）并有测试钉死
  ⇒ 状态由 `leads-unverified` 更正为 `resolved @ main`（仅改 defects.md 该行，
  其余台账归 PM）。

## 核对方式（复核者指引）

1. 枚举复核：对三 crate `src/` 跑 `rg "^(pub )?trait "`（或等价工具）对照 Phase A 表
   32 行；排除项四个符号逐一确认不可达（私有模块/私有 trait）。
2. 抽格复核：任选 trait → 按表内 `file:line` 打开源码 → 核对理由与锚一致；
   Notify 四条新测试跑 `cargo +1.96.0 test -p udf-skeleton-infra --test async_notify`。
3. doctest：`cargo +1.96.0 test --doc -p udf-skeleton`（notify.rs 新 doctest 可编译可运行）。
