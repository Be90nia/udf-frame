# Phase 2 逐组重审：G01–G16（skeleton 契约层）

> 对应 GH issue #254 Phase 2（54 组逐项重新审计与整改）的 skeleton 切片。
> 审计日：2026-12-13。基线：main 当前 HEAD（01c5d10 后继，含 #255 / #244 终审改动）。
> 方法：**只读审计**。trait 面（21/32 个公开 trait）按 `docs/audit/trait-contract-audit.md`
> （#255，256 格三态全查、gap=0）直接引用**不重做**；本文件补齐非 trait 面
> （struct / 函数 / 错误类型 / 词表 enum / 常量 / 宏）逐组核查。
> 缺陷四分类：`confirmed-bug`（附复现路径）/ `validation-gap` / `design-tradeoff` /
> `needs-verification`。scorecard 改分不归本审计（须独立评审），本文件给
> 现分（= scorecard 基线/终审分）+ 目标分（附达标所需证据）。
> 测试矩阵证据：`cargo +1.96.0 test -p udf-skeleton --all-features` 全绿
> （45 单元 + 8+6+19+4+3+3+5 集成 + 51 doctest = 144 测，rc=0，日志
> `verify/2026-12-13-wave2/phase2a-skeleton-test.log`）。
> 审计范围声明：每组读码 ≤15 分钟上限内完成；全部 16 组为全量（非抽样）审查，
> infra 消费面测试只引用不重跑（其绿证据归各自专项票 / CI run）。

---

## G01 核心状态契约（skeleton/src/lib.rs）

**公开面**：`Reducer`（lib.rs:115）、`Fragment`（lib.rs:148）+ blanket
`impl<T: Reducer> Fragment for T`（lib.rs:171 起，单向）。

1. **功能边界**：根契约（`initial`+`reduce` 纯函数）与分片契约（reduce-only）；
   分片作根 = E0277 编译期拒绝（`#[diagnostic::on_unimplemented]` 带 note，
   lib.rs:110-113）。Inventory 行 25 公开项两符号齐全。
2. **关键不变量**：①同 `(state, action)` 恒同输出（确定性，lib.rs:118-121）；
   ②`State: Clone + Send`（值语义快照前提，lib.rs:117-121）；③blanket 单向
   ——每个 Reducer 都是 Fragment，反向不成立（ADR-0009）；④效果写入序 = 转发序
   （lib.rs:137-141）。
3. **调用/状态图**：`initial` 装配期一次 → dispatch 环内 `reduce(state, action, out)`
   → 返回新状态 + `out` 效果交解释器；combine 产物只落 Fragment 侧
   （ADR-0009 迁移表全落地）。
4. **缺陷**：无 confirmed-bug。trait 面 = T01/T02 全 covered、gap=0
   （trait-contract-audit §T01/T02）。非 trait 面：blanket 委托是纯转发、无状态，
   17 处 lib.rs 单元测试全绿。无新发现。
5. **设计取舍**：`State: Clone`（非 Arc/引用语义）= 换取快照一致性 + CoW 广播；
   「禁 IO/时钟/随机」是**实现纪律非编译期保证**——已文档化（lib.rs:12-13、124-127，
   issue#136），**design-tradeoff（文档化，接受）**。
6. **建议修改**：无（契约面稳定；如未来引入 effect-free 类型级证明属新能力，非整改）。
7. **测试矩阵**：skeleton 侧 doctest toy 环（lib.rs:44-79 可运行）、`compile_fail`
   面归 G02 词表；infra 消费面：`conformance_lifecycle.rs`、`robust_panic_recovery.rs`、
   `store_behavior_gaps.rs`、`driver_port.rs`（文件存在已核）；本审计实跑
   udf-skeleton 144 测全绿。
8. **性能矩阵**：无专属基准（契约层纯函数，性能由实现层
   `effect_steady_state`/`syncstore_drain_saturation` 臂承载）——Perf 维诚实低分。

**八维评分**（现分 = scorecard 基线；目标分 = 本轮证据可支撑的上限）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 7 | 9 | 纯函数+确定性契约文档（lib.rs:115-146）；缺「故障路径专项矩阵」在实现侧（计实现组）；trait 审计 covered |
| Conc | 7 | 8 | `Send` 界+装配面 Send+Sync（lib.rs:117-121；runtime.rs 装配「界不对称」成文）；契约层无自有并发原语 |
| Perf | 3 | 5 | 无基准（诚实下限）；升分需把组合链纯函数臂入 perf.yml——建议归 #256 而非单开 |
| Res | 7 | 8 | 深度预算/拒绝语义契约成文（Store ①，lib.rs:1236-1252）；EffectBuf 条数界归 G02 |
| API | 8 | 9 | E0277 编译期拒绝 + consumer-sim 夹具（CI consumer-sim job，D-253-3 disproven-stale） |
| Obs | 6 | 7 | 纯函数无自有事件面；中断可见性归 AuditEventKind（实现侧） |
| Test | 7 | 9 | toy 环 doctest + infra 消费面密集；10 需变异验证 |
| Doc | 8 | 10 | rustdoc 契约文本极完备（trait-audit 256 格 gap=0 直接证据） |

---

## G02 效果词表（skeleton/src/lib.rs）

**公开面**：`EffectId`（227）、`EffectNamespace`（265）、`EffectNamespaceConflict`
（298）、`validate_effect_namespaces`（361）、`Effect`（426）、`EffectKind`（480）、
`EffectBuf`（534）、`StagingLease`（757）。全部常驻。

1. **功能边界**：效果句柄（受控构造）、命名空间声明/校验、效果枚举、有界暂存缓冲
   与组合链预算租约——效果词汇全集。
2. **关键不变量**：①`EffectId` 字段私有，裸元组构造编译期封死
   （compile_fail doctest，lib.rs:214-219）；②`Effect`/`EffectKind`/`Restore`/
   `FieldValue`/`PoolResizeError` `#[non_exhaustive]`（跨 crate 穷尽 match 编译期拒绝，
   lib.rs:403 compile_fail doctest）；③EffectBuf 条数硬界：到 cap 拒绝插入+置
   溢出标志、全有或全无（lib.rs:548-557 push；测试
   `effect_buf_refuses_pushes_past_the_effect_cap`）；④`Some(0)` 精确零额度 ≠
   `set_effect_cap(0)` 不限（`remaining_limit` 测试钉死）；⑤StagingLease RAII：
   「父条数 + 子存活条数 ≤ 预算」（lib.rs:710-746、832-837；测试
   `staging_lease_keeps_parent_and_child_within_the_budget`、panic 展开恢复测试）；
   ⑥`push_batch` 不信任 `size_hint`（说谎双向测试钉死，lib.rs:600-660 实现）；
   ⑦命名空间校验：`Inverted` 必拒（空区间静默失效重叠检查）+ 相交报首个重叠 id、
   `const fn` 供编译期断言（lib.rs:361-400）。
3. **调用/状态图**：reducer → `EffectBuf::push`/`push_batch` → 实现方读
   `overflowed()` 裁决整段；组合链 `reserve_all_remaining` → 子缓冲
   `set_staging_cap(lease.capacity())` → `release_unused`/`transfer_from` 逐条归还；
   溢出沿父链 `mark_overflowed` 传回根。
4. **缺陷**：无 confirmed-bug。已文档化的已知限制：`EffectKind::of` 双层 `Option`
   的演进陷阱（新增「不经解释器」种类时编译器只强制改本函数、不强制返回 `Some`
   ⇒ 实现侧 `expect` 会在运行时 panic——lib.rs:489-503 ⚠️ 成文）＝
   **design-tradeoff（文档化，接受）**；effect id 撞车观测面依赖实现方读侧
   `cancel_unknown_id`（issue#163 组合纪律成文）＝ design-tradeoff。
5. **设计取舍**：`push_batch` opt-in 收益只归显式采用方（ADR-0011 §6）；批量固定开销
   ≈3 ns、k≤4 容量已够时慢 29~100%（#237 公平基准实测，sink.rs:39-45 doc 内嵌数字）
   ——测量已披露，非缺口。
6. **建议修改**：无必须项。可选：`StagingLease`（EffectBuf 原生，lib.rs:757）与
   `SinkLease`（sink.rs:93）语义同形并存——前者服务 combine 全额借出臂
   （compose.rs:574），后者服务泛型 sink/`upto` 部分租借（compose.rs:589、
   compose_mut.rs:121）；两者消费者都活跃，**不是死代码**，但长期可评估合并为单一
   泛型租约（低优先级，动 API 需 semver 评审）。
7. **测试矩阵**：lib.rs 内联 17+ 测（cap/push_batch/lease 全语义，含 panic 传播、
   迭代器 panic 不 catch）；`tests/staging_multi_sibling.rs` 3 测（多兄弟链预算、
   B 不能在 A 持租约时借出、partial commit 硬界）；infra：
   `effect_namespace.rs`、`bounded_staging.rs`、`bounded_staging_compose.rs`、
   `effect_interrupted_identity.rs`、`causal_budget.rs`、`compose_branch_budget.rs`
   （D-250-1 八测）。compile_fail doctest ×4（EffectId 元组、Effect 穷尽、
   namespaces 重叠 const 断言、Restore 穷尽在 G06）。
8. **性能矩阵**：`push_batch` 选路成本数字在 doc（sink.rs:39-45，#237 实测）；
   无 criterion 臂（组合链热路径基准归 infra compose 臂 / perf.yml）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 10 | 条数硬界+溢出显形+size_hint 不信任全钉死（lib.rs:1480+ 17 测）；扣分仅余「编译期保证不了纯度」类已文档化项 |
| Conc | 7 | 8 | EffectBuf 非并发型（`&mut` 独占=单写者）；并发面归实现方排空环 |
| Perf | 4 | 6 | 批量/选路数字已披露（sink.rs:39-45）；无自属 criterion 臂 |
| Res | 7 | 9 | 条数预算+租约 RAII+全链不变量成文并测试；字节界≠条数界已声明 |
| API | 8 | 10 | 受控构造+non_exhaustive+`const fn` 编译期校验；命名空间 API 零分配 |
| Obs | 7 | 8 | `overflowed()`/`remaining_limit()` 读侧成面；撞车读侧归实现方（已文档） |
| Test | 8 | 9 | 词表+缓冲+租约三面密集（含判别力注释）；10 需变异 |
| Doc | 8 | 10 | 唯一性/组合/演进纪律全成文（trait-audit gap=0；⚠️ 演进约束有明示） |

---

## G03 效果解释（skeleton/src/lib.rs）

**公开面**：`EffectRuntime`（875）、`NoFx`（910）。

1. **功能边界**：解释器端口（只收 Run/Cancel；Emit 由 store 直接回灌）+ 零效果
   缺省解释器。
2. **关键不变量**：①转发顺序 = EffectBuf 写入序（lib.rs:877-878）；②run panic =
   at-most-once attempt、外部结果 indeterminate、不承诺 exactly-once
   （lib.rs:882-907 成文）；③已转发前缀不重放、已提交后缀 FIFO 续转；④`NoFx`
   只接 `Op = Infallible`（Run 不可构造 ⇒ 空实现至多收 Cancel，lib.rs:907-917）；
   ⑤同步档禁 await/阻塞 IO、禁 join 会回调同一 store 的线程（确定性互等死锁，
   lib.rs:828-847）。
3. **调用/状态图**：dispatch 完成边界 → 排空环逐条 `run(effect, back)` → 解释器经
   `back`（框架 sender）回灌；托管档 spawn 后持 `back`（返回 ≠ 完成）。
4. **缺陷**：无 confirmed-bug。`NoFx` 在 skeleton 内无专属行为断言（本体是空函数，
   行为由类型律保证）——**validation-gap（轻微）**：靠 ~50 处消费点
   （doctest/examples/benches/infra 测试）编译+运行证据间接覆盖；可补一条
   `NoFx 收 Cancel 不 panic` 十行测试（非必须）。
5. **设计取舍**：禁把 `run` 改 async（reducer/核心恒同步，异步只住边沿）——成文
   （lib.rs:849-856）；幂等性归消费方、可重试投递须显式 opt-in（issue#45 拍板
   Option D，lib.rs:899-907）＝ design-tradeoff（文档化）。
6. **建议修改**：可选补 NoFx 直测（见上）。
7. **测试矩阵**：trait 面 T03 全 covered（trait-audit）；infra 消费面：
   `effect_two_tier.rs`（同步/托管两档）、`effect_forward_panic.rs`（panic 传播）、
   `effect_interrupted_identity.rs`、`batch_effects_order.rs`；skeleton 侧 toy 环
   doctest 编译运行绿。
8. **性能矩阵**：无自属基准；解释器吞吐归 infra `fxscope_spawn_join` /
   `effect_steady_state` 臂（perf.yml）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 7 | 9 | panic/前后缀语义全成文（lib.rs:875-917）；扣分=「语义依赖实现方兑现」的端口本性 |
| Conc | 7 | 8 | `&mut self` 排空环独占+界不对称成文；并发测试在实现侧 |
| Perf | 3 | 5 | 无自属基准（端口面） |
| Res | 6 | 7 | 回灌深度预算计账契约成文（Store ①⑥）；资源轴归实现 |
| API | 7 | 9 | 两档并存语义同形；`back` Clone 弱引用接线不成环（lib.rs:911-915） |
| Obs | 6 | 7 | `EffectInterrupted` 审计事件承诺成文（lib.rs:882-897） |
| Test | 6 | 8 | NoFx 无直测（validation-gap）；infra 四文件密集覆盖消费面 |
| Doc | 7 | 10 | rustdoc 契约文本完备（T03 covered 全格） |

---

## G04 回灌与订阅（skeleton/src/lib.rs）

**公开面**：`ActionSender`（939）、`Subscription`（1088）、
`subscription_teardown_panic_count`（1101）。

1. **功能边界**：异步回灌句柄（两种来源语义显式分叉）+ 订阅票据（Drop=注销）+
   注销 panic 读侧计数。
2. **关键不变量**：①框架 sender 按排空状态两路径：竞争态=纯准入（bool≠完成）、
   静默态=夺租约同步排空至 idle（lib.rs:993-1036 成文）；②`#[must_use]` 双拦截
   （sender.dispatch 返回值、Subscription 裸调用——compile_fail doctest
   lib.rs:993-1048、1279-1305）；③Subscription Drop 恰好一次、catch_unwind 就地
   contain、失败计入计数器饱和不回绕（lib.rs:1088-1163）；④显式 `unsubscribe`
   返回原始 panic 载荷且不计入计数、Drop 不重放（lib.rs:1134-1147）；
   ⑤注销回调契约：禁 panic/禁阻塞/禁重入等待（#137，lib.rs:1062-1086）。
3. **调用/状态图**：`Store::sender()` → clone → `dispatch` → 闭包（实现方弱引用
   接线）；`Store::subscribe` → Subscription → Drop/unsubscribe → 摘表+计数回落。
4. **缺陷**：无 confirmed-bug、无 validation-gap（5+3 测直钉 Drop 三态/显式面）。
   已文档化取舍：闭门 subscribe「照常登记永无通知」（Store 对照表，lib.rs:1306-1320）
   ＝ design-tradeoff。
5. **设计取舍**：`Subscription::unsubscribe` Box 是 `FnOnce + Send + Sync` 而
   `PoolAuditTicket` 是 `FnOnce + Send`（pool.rs:184-187）——Sync 差异无害
   （Drop 都在持票线程跑），不改。
6. **建议修改**：无。
7. **测试矩阵**：`tests/subscription_teardown.rs` 5 测（恰一次/contain 计一次/
   take 防重放/显式不重放/原始载荷）；compile_fail ×2；infra：
   `subscribe_close_linearization.rs`、`runtime_subscription_self_drop.rs`、
   `ticket_removal_delivery.rs`、`local_subs_reentrancy.rs`（存在已核）。
8. **性能矩阵**：无自属基准（句柄 clone = Arc 自增，量级无意义）；回灌路径吞吐归
   syncstore 臂。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 两路径语义+must_use+注销面全钉死；余项在实现方 |
| Conc | 8 | 9 | 竞争/静默态线性化语义成文；死锁边界（join）成文（Store 文档） |
| Perf | 4 | 5 | Arc clone O(1)；无自属基准 |
| Res | 7 | 8 | 闭门拒绝计数+停机窗显式化（bool 契约） |
| API | 8 | 10 | must_use 类型层强制 + compile_fail doctest 双面 |
| Obs | 7 | 8 | teardown panic 计数读侧（lib.rs:1101-1105）+ 实现方计数面承诺 |
| Test | 8 | 9 | 8 直测 + compile_fail ×2 + infra 线性化面 |
| Doc | 8 | 10 | 契约表/对照表全成文（trait-audit T05 相关格 covered） |

---

## G05 Store / Driver（skeleton/src/lib.rs）

**公开面**：`Store`（1226）、`Driver`（1166）。

1. **功能边界**：存储与排空契约（六方法即全契约，subscribe 泛型参=非 dyn-safe
   显式声明）+ 呈现端口（框架从不调用 Driver，驱动权在宿主）。
2. **关键不变量**（Store 七条语义契约，lib.rs:1195-1240）：①dispatch 返回=本
   action 完成边界，**两个显式例外**（Deferred 停放、资源保护拒绝=全有或全无）；
   ②快照一致性（同拍通知共享同一 Arc）；③订阅回调 dispatch 线程同步执行；
   ④close 单向幂等、不承诺 quiescence；⑤fail-visible 四条（订阅回调 panic 摘除/
   解释器 panic 计数/reducer panic 留痕/锁中毒 fail-fast）；⑥回灌深度预算 64；
   ⑦Action 析构 unwind 纪律（宿主 Drop 必须 panic-free、禁重入写入口）。
   闭门入口对照表（dispatch no-op / sender false / subscribe 静默登记）成文
   （lib.rs:1242-1320）。
3. **调用/状态图**：外部 dispatch（阻塞至完成边界）⇄ 静默态 sender（夺租约）；
   竞争态 sender（纯准入）；close → 停机闸置位 → 入口分流（对照表）；
   `SyncStore::close_wait*`（实现方）补显式等静止面。
4. **缺陷**：无 confirmed-bug。**void 签名承载不了 Deferred/拒绝结局** ——
   已文档化例外+实现方结果面（`dispatch_with_receipt`）承接
   ＝ design-tradeoff（文档化，接受）；rustdoc 引用 `verify/2026-11-20-residual-join-risk/`
   （lib.rs:1264-1267 附近）为 gitignored 路径——仓库惯例是测量锚不入库
   （time 锚同款「本地留存，未入库」明示），但此处未注明不入库属性
   ＝ **validation-gap（轻微，文档可及性）**：建议补一句「本地留存不入库」。
5. **设计取舍**：dispatch 静默 no-op vs sender 显式 false 的保签名取舍成文；
   Driver 框架零调用=宿主循环自由（帧循环/事件循环两形态成文，lib.rs:1183-1188）。
6. **建议修改**：一处 rustdoc 注记（见 4）。
7. **测试矩阵**：compile_fail doctest（subscribe 裸调用）；infra 消费面密集：
   `conformance_lifecycle.rs`、`robust_panic_recovery.rs`、`store_behavior_gaps.rs`、
   `dispatch_outcome.rs`、`dispatch_receipts.rs`、`close_report_contract.rs`、
   `close_wait.rs`、`drain_handoff.rs`、`drain_regressions.rs`、
   `driver_port.rs`（存在已核；绿证据归 CI/专项票）。
8. **性能矩阵**：`syncstore_drain_saturation`（#256 首轮：满队排空 69µs /
   关闭竞争 168µs / 空转 123ns，`verify/2026-12-13-wave2/parsed-medians.json` r2）
   ——实现层臂，契约层无自属基准。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 七条契约+两例外+对照表全成文；端口本性余项在实现方 |
| Conc | 8 | 9 | 线性化/停机/死锁边界成文；确定性竞态测试在 infra |
| Perf | 4 | 5 | 实现层臂已建（drain_saturation），契约层无自属 |
| Res | 7 | 8 | 深度预算/拒绝语义/停机排空上界成文 |
| API | 8 | 9 | 六方法全契约+非 dyn-safe 显式声明+consumer-sim 夹具 |
| Obs | 7 | 8 | fail-visible 四条各有读侧/异常可见面 |
| Test | 8 | 9 | infra 十文件消费面；skeleton 侧 doctest 编译面 |
| Doc | 8 | 10 | trait-audit T04/T05 全 covered |

---

## G06 持久化端口（skeleton/src/lib.rs）

**公开面**：`JournalPort`（1410）、`Restore`（1478）、`FlushUnsupported`（1321）。

1. **功能边界**：动作追加+显式持久位+快照+恢复三态的最小端口；真相源格式归实现。
2. **关键不变量**：①append=缓冲接受非持久（#106①，lib.rs:1344-1349）；②flush=
   显式持久边界、**刻意无默认实现**（默认 Ok 会静默谎报持久，lib.rs:1380-1400、
   1447-1453）；③Restore 三态互斥进类型、`#[non_exhaustive]`（穷尽 match
   compile_fail，lib.rs:1455-1460）；④`Err ⇒ 调用方禁 apply`（契约④）；⑤单写者
   不设跨进程锁；⑥进程内后端不得谎报 OS 持久（lib.rs:1385-1400）。
3. **调用/状态图**：append×N → flush（持久点）→ 崩溃 → restore →
   Empty/FromInitial/FromSnapshot 三路重建 → 动作流经同一装配 store 逐条
   dispatch 重放（派生链再生，lib.rs:1425-1432）。
4. **缺陷**：**`append` 方法 doc 的 payload 契约把参考实现约束写成端口契约**
   （「`A` 序列化结果必须是 JSON object…运行时 `Err`」，lib.rs:1421-1424），
   而类型级 doc 明确「行格式约束（细节归实现方）」（lib.rs:1395-1399）——
   替代后端（SQLite/网络）并不天然要求 JSON object，方法级表述会误导实现方
   ＝ **validation-gap（文档范围错位，轻微）**。建议：append doc 内改为
   「参考实现约束（见类型文档）」措辞。无 confirmed-bug。
   实现/恢复侧耐久缺口（D-246-1/2）已 confirmed-fixed（defects 台账；
   scorecard 终审 G06 Corr 7→8、Conc 6→7、Res 6→7）。
5. **设计取舍**：persist_snapshot 与 Store::snapshot 同名反向消歧成文（接口维 R1）；
   与实现层 Journal trait 词形分工（append/flush/restore/persist_snapshot vs
   append_action/restore_stream/append_snapshot/replay）双 trait 同屏无歧义成文
   （lib.rs:1399-1409）＝ design-tradeoff（文档化）。
6. **建议修改**：一处措辞（见 4）；不动物理面。
7. **测试矩阵**：`journal_port_without_durability_flushes_via_typed_unsupported`
   （lib.rs 单元测：无持久位=typed 拒绝，删掉 flush 声明本测编译失败）；doctest
   MemJournal 环（lib.rs:1382-1408）；Restore 穷尽 compile_fail + 正例；
   infra 消费面 `journal_port.rs`；实现侧 `journal_recovery.rs` 9 测
   （D-246-1/2 验收）。
8. **性能矩阵**：journal_append_line 等七臂（#256 r2/r3：
   `journal_flush_replay_recovery/*`，parsed-medians.json headline-r2/r3）
   ——实现层；端口零自属基准（合理）。

**八维评分**（现分含 2026-12-12 终审改分）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 五条语义契约+typed 面+compile_fail；扣分=方法 doc 范围错位（见 4） |
| Conc | 7 | 8 | 单写者显式声明；多进程编排归上层成文 |
| Perf | 3 | 5 | 端口零实现；实现层臂已建 |
| Res | 7 | 8 | flush 边界/恢复三态/谎报禁令成文（#106 全闭环） |
| API | 8 | 9 | 关联类型化（State 钉死直呼零 turbofish）+non_exhaustive |
| Obs | 6 | 7 | typed Err 面；实现侧审计/事件面另计 |
| Test | 7 | 9 | 端口三态+typed 拒绝直测；10 需端口级故障注入矩阵（大部分已落实现侧） |
| Doc | 8 | 9 | 全格 covered；append doc 措辞修后可 10 |

---

## G07 效果汇（skeleton/src/sink.rs，lib.rs:93 re-export）

**公开面**：`EffectSink`（sink.rs:25）、`SinkLease`（93）、`FragmentInto`（191）、
`Buffered`（206 起）+ `std::convert::Infallible` 根 re-export。

1. **功能边界**：融合写入端口（静态分派）+ 通用额度租约 + 旧 Fragment 适配器
   （宽度预算 opt-in）。
2. **关键不变量**：①push 序 = 转发序（sink.rs:26）；②溢出标志 ⇒ 整次转换全有或
   全无原子拒绝（sink.rs:33-35）；③`SinkLease` RAII（Drop 归还剩余 credits，
   sink.rs:180-187）；④`upto` 部分租借=min(剩余, cap)（issue#250 宽度预算，
   sink.rs:121-133）；⑤`push_batch` 默认逐条、根 EffectBuf 覆写真批量
   （sink.rs:43-56）；⑥`Buffered` 保留旧时点（子跑完再逐条转交）、子缓冲上限=
   父剩余额度（with_branch_budget 时=min(剩余,cap)）、子溢出沿父链传回
   （sink.rs:240-262）；⑦纯映射约束 opt-in（映射 panic 不回滚外部副作用，
   sink.rs:9-11）。
3. **调用/状态图**：`FragmentInto::reduce_into<S: EffectSink>` 静态分派 →
   `SinkLease::{all,upto}` → 子 EffectBuf（cap=租约额度）→ `release_unused` →
   `drain_map` 逐条转交（先 release_one 再 mapper）→ 溢出传回。
4. **缺陷**：无 confirmed-bug。`SinkLease::upto` 的契约测试在 infra 侧
   （`compose_branch_budget.rs` 8 测，D-250-1 confirmed-fixed）而 skeleton 侧
   直测只有 `all` 路径（staging_multi_sibling 3 测）——**validation-gap（轻微，
   跨 crate 覆盖已成立）**：非必须整改。其余 trait 面 = T07/T08 全 covered。
5. **设计取舍**：`EffectSink` 方法级泛型 ⇒ 不承诺 dyn 兼容（旧 Fragment 仍可 dyn，
   sink.rs:12-13）＝ design-tradeoff（文档化）；融合路径 opt-in、旧路径零改动。
6. **建议修改**：无必须项。
7. **测试矩阵**：skeleton：`tests/staging_multi_sibling.rs`（多兄弟预算链/
   租约互斥/partial commit 硬界）；infra：`bounded_staging_compose.rs`、
   `compose_branch_budget.rs`（upto 三态+嵌套+panic 矩阵）、
   `compose_matrix_equivalence.rs`、`causal_budget.rs`。
8. **性能矩阵**：`push_batch` 固定开销 ≈3ns 与选路收益区间已在 trait doc 披露
   （sink.rs:39-45，#237 公平基准）；预算收紧态峰值 −97%（D-250-1 验收，
   defects 台账）——证据在案，无自属 criterion 臂。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 7 | 9 | 全有或全无+时点保留+溢出传回全测试钉死 |
| Conc | 7 | 8 | `&mut` 单写者；drain_map 无锁上下文由调用方驱动 |
| Perf | 4 | 6 | #237 数字+预算峰值证据在案；无自属臂 |
| Res | 7 | 9 | 额度租约三面（all/upto/RAII）+宽度预算语义完整 |
| API | 8 | 9 | 静态分派零装箱；非 dyn-safe 显式声明 |
| Obs | 6 | 7 | overflowed 读侧；观测主面归实现方审计环 |
| Test | 7 | 8 | skeleton 3 测 + infra 8+测；upto 直测在 infra（见 4） |
| Doc | 7 | 9 | trait-audit T07/T08 covered；Trait doc 内嵌测量数字规范 |

---

## G08 时间源（skeleton/src/clock.rs）

**公开面**：`Clock`（55）、`SystemClock`（81）、`MockClock`（127）。

1. **功能边界**：时间源双口分流（单调测量/挂钟展示）+ 真实钟直通 + 确定性仿钟。
2. **关键不变量**：①双方法名强制分流（装甲 #19：Instant vs SystemTime 禁混用，
   clock.rs:6-7）；②MockClock 零自动前进（tokio auto-advance 教训成文）、后退
   不可表达（Duration 无符号）、累计溢出 fail-closed panic（clock.rs:16-22、151-158）；
   ③`now_system = UNIX_EPOCH + offset` 跨运行逐位确定、`now_instant` 锚定构造
   瞬间真实时刻（clock.rs:128-131）；④坑面 armor 七条逐条对表 std 文档
   （duration_since 饱和掩盖参数颠倒→checked 显式化；macOS Instant+巨大
   Duration panic→内部恒 checked_add，clock.rs:8-15）。
3. **调用/状态图**：`Arc<dyn Clock>` 注入 → now_instant（测量/退避/超时）/
   now_system（账本戳/协议时间）；MockClock::advance 手动推进。
4. **缺陷**：无 confirmed-bug。scorecard 基线注记「无 clock 专项测试文件」
   **已过期**：clock.rs 现有 11 条内联单元测
   （send_sync_dyn_safe/freezes_without_advance/advance_overflow_fails_closed/
   reversed_gap_explicit_error/checked_add_overflow/saturation_pit 钉死等，
   测试日志全绿）——scorecard 修注归 PM；本审计按当前 HEAD 证据记录。
   MockClock 读成本 11-13ns 锚「本地留存未入库」（clock.rs:133-135 明示）
   ＝ design-tradeoff（仓库惯例）。
5. **设计取舍**：仿钟 `now_instant` 锚定真实时刻（不可合成锚的诚实声明）、
   与真实钟/他实例 Instant 混比无意义——成文（clock.rs:128-131）。
6. **建议修改**：无（scorecard 注记更新归 PM 文件）。
7. **测试矩阵**：clock.rs 内联 11 测（含 std 坑面逐条钉死：溢出 fail-closed、
   逆序显式 Err、饱和坑位、冻结语义、双面推进一致）+ doctest 2 条；
   消费面：std-ext scheduler/retry/ratelimit fake-clock 测试群间接覆盖。
8. **性能矩阵**：MockClock 11-13ns/读（2026-10-16 粗测+2026-10-17 复验 11.3ns，
   文档内嵌；载体 examples/time_multidim.rs；本地留存未入库）；TtlCache 路径
   净税 ~22ns 口径已声明（clock.rs:135-137）——测试替身语义，非热路径件。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | std 坑面七条全测试钉死；扣分=双面语义依赖文档 |
| Conc | 8 | 9 | Send+Sync+dyn-safe 测；Mutex 非竞争语义声明 |
| Perf | 4 | 5 | 读成本数字在案（未入库锚）；无 criterion 臂 |
| Res | 7 | 8 | 溢出 fail-closed；无泄漏面 |
| API | 8 | 9 | 双口分流类型层强制；Default/Clone/Copy 形状齐 |
| Obs | 6 | 7 | 无事件面（读数型端口本性）；unix_offset 读侧 |
| Test | 6 | 8 | 基线注记已过期：11 内联测+doctest 在案（本审计实测绿） |
| Doc | 8 | 10 | armor 逐条对表 std 文档；T09 全 covered |

---

## G09 配置契约（skeleton/src/config.rs）

**公开面**：`ConfigPort`（258）、`ConfigError`（275）、`EnvSource`（91）、
`StdEnv`（122）、`MockEnv`（156）、`EnvError`（47）。

1. **功能边界**：覆盖链第 2、3 层规范面（env 覆盖+校验；底座/文件解析归采用方与
   infra `config-json/toml`）。
2. **关键不变量**：①env 值非 Unicode ≠ Missing（原始 OsString 保真，禁 lossy
   U+FFFD，config.rs:47-62、armor config.rs:20-24）；②缺必填键报 Missing 禁静默
   默认（armor config.rs:33-34）；③大小写不归一（归一毁 Unix 敏感键；MockEnv
   恒字节精确可断言，config.rs:139-154）；④`dyn EnvSource` 对象安全编译期钉死
   （load 形参 `&dyn EnvSource`）；⑤Parse 错误保 source 链、Display 含键名
   （config.rs:275-335）。
3. **调用/状态图**：`Self` 持底座 → `load(&dyn EnvSource)` → 逐键
   get →（Missing→底座默认/显式 Missing；NotUnicode→typed 上抛）→ parse →
   Invalid 校验 → Config 产出。
4. **缺陷**：无 confirmed-bug。D-252-1（G54/G09 深值旁路）已 confirmed-fixed
   ——修复在 infra 文件面（`DEFAULT_MAX_LAYER_DEPTH=128`+迭代式深度闸，
   defects 台账），G09 端口面本身零旁路面（load 只看 env，无深值入口）；
   scorecard 基线 G09 行「证据不足见 D-252-1」的扣分理由已消解（修注归 PM）。
   `ConfigError` 含 `File`/`Serialize` 两变体服务 infra 文件面（config.rs:270-274
   成文理由=避免错误类型分叉）＝ design-tradeoff（文档化）。
5. **设计取舍**：契约层零格式词汇（config-rs/figment 对接姿势成文，
   config.rs:7-10）；键名无注入面（透明查找键声明项，config.rs:30-31）。
6. **建议修改**：无。
7. **测试矩阵**：10 条单元测（missing/invalid/parse source 链/not-unicode≠
   missing/override 胜底座/字节精确大小写/dyn+Send+Sync/StdEnv 冒烟）+ doctest 6；
   infra 契约侧 `config.rs`、实现侧 `config_limit.rs`/`config_depth.rs`
   （D-252-1 十二测）。
8. **性能矩阵**：无自属臂（装配期一次性行为）；load 面无热路径承诺。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 7 | 9 | fail-visible 全词表+两态 env 错误钉死；扣分余端口本性 |
| Conc | 7 | 8 | Send+Sync+dyn 对象安全测试在案 |
| Perf | 3 | 5 | 无基准（一次性装配，无热路径） |
| Res | 6 | 7 | 无资源面（纯计算）；上限治理在 infra 文件面 |
| API | 8 | 9 | 三层覆盖链分工成文；错误词表跨层同住零分叉 |
| Obs | 6 | 7 | typed 错误 Display 含键名+source 链 |
| Test | 6 | 8 | 16 直测覆盖契约全语义；D-252-1 扣分理由已消解 |
| Doc | 7 | 10 | armor 逐条+doctest 全语义演示（T10/T11 covered） |

---

## G10 可观测字段（skeleton/src/fields.rs）

**公开面**：`FieldBag`（171）、`FieldValue`（114）。

1. **功能边界**：名+值观测字段纯值面（无导出/上报/落盘——收窄声明成文）。
2. **关键不变量**：①插入序=迭代序稳定（`Vec` 非 HashMap，fields.rs:5-7）；②同名
   last-wins 原地覆盖（值换位不动）、构造即去重（fields.rs:8-10）；③clone =
   一次原子自增 O(1)、改写走 `Arc::make_mut` COW、共享副本隔离（fields.rs:11-15）；
   ④只派生 `PartialEq`（Float NaN≠NaN ⇒ 禁作 map 键/集元素，fields.rs:17-19、
   测试 `float_nan_is_never_equal_to_itself`）；⑤字段名 `&'static str` 零分配；
   空袋共享进程级 EMPTY（LazyLock，fields.rs:165-169）⇒ new/Default 零堆分配；
   ⑥`FieldValue` `#[non_exhaustive]`（compile_fail doctest fields.rs:87-93）。
3. **调用/状态图**：new → insert×N（O(n) 线性查重）→ get/iter/len →
   clone（COW）→ merge（已有键覆盖+新键按 other 序追加）。
4. **缺陷**：无 confirmed-bug、无 validation-gap（8+6 直测含分配计量）。
   O(n) 线性 get/insert = 声明的设计点（小集合换零哈希分配，升级路径=排序索引
   成文 fields.rs:22-24）＝ design-tradeoff（文档化）。
5. **设计取舍**：无 serde（零依赖纪律，导出归消费方自映射）；无字段名注册表
   （tracing `&'static str` 先例）；无级别/过滤语义——收窄声明四条全成文。
6. **建议修改**：无。
7. **测试矩阵**：`tests/fields.rs` 8 测（序稳定/原地覆盖/COW 隔离/变体比较/NaN）+
   `tests/fields_alloc.rs` 6 测（计数分配器：new/Default/iter/覆盖/clone 全
   零分配、首插恰 ≥1 分配）——**分配级证据在 skeleton 组中独一份**。
8. **性能矩阵**：零分配稳态有测试级计量（fields_alloc）；无吞吐基准
   （值面小集合，微基准折叠风险按 #245 方法论——暂不值得单开臂）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 10 | 序/覆盖/COW/NaN 全钉死；语义面小而完备 |
| Conc | 8 | 9 | 无并发写（&mut 独占）+共享只读安全成文 |
| Perf | 5 | 7 | 分配级证据在案；吞吐基准缺（可选 criterion 臂） |
| Res | 8 | 9 | 零分配稳态+EMPTY 共享；无上限面（值袋本性） |
| API | 8 | 10 | non_exhaustive+COW 值语义+零依赖 |
| Obs | 8 | 8 | 本组即观测值面（自证完整） |
| Test | 8 | 9 | 14 直测含分配判别力；10 需变异 |
| Doc | 8 | 10 | armor 七条+收窄声明+doctest 密集 |

---

## G11 配置 lint 阶段表（skeleton/src/lint.rs）

**公开面**：`LintStage`（207）、`LintError`（248）、`register_stage`（397）、
`clear_stages`（443）、`registered_stages`（484）、`post_process`（559）。

1. **功能边界**：进程级配置 lint 阶段表——注册期登记、`post_process` 快照后
   锁外按序执行、稳态零堆分配。
2. **关键不变量**：①锁内只做快照（Arc clone 原子自增），阶段执行在锁外
   （lint.rs:343-351）；②锁中毒 `into_inner` 恢复不报废注册表（锁内不跑用户代码
   无可撕裂状态；lint.rs:322-331 + 私有面真毒化测试）；③错误归属：内层 stage
   自报归属不被外层覆盖，编排器补缺省归属（`err.stage.get_or_insert_with`，
   lint.rs:559-569）；④`C: 'static` 编译期拒绝借用型配置（TypeId 键进程内身份，
   compile_fail doctest lint.rs:555）；⑤重入注册=快照作用域（in-flight 拍不受
   影响）；⑥同类型递归合法但须自带终止条件（否则栈溢出——显式成文+测试钉死）。
3. **调用/状态图**：register_stage →（RwLock 写）TypeId 槽位 `Stages<C>`
   （Arc<Vec<Arc<stage>>>）；post_process → snapshot（读锁）→ 放锁 → 依序 run →
   Err 短路（保持既有变更，无回滚——first_error_short_circuits 测试钉死语义）。
4. **缺陷**：无 confirmed-bug。已知形状债：**全局进程级注册表**（static
   REGISTRY，lint.rs:318）——测试并行性靠 `registries_are_isolated_per_config_type`
   保证（不同 C 不同槽位）；同类型全局态在多测试间需 clear_stages 纪律（测试已
   自证可行）。设计如此（配置 lint 天然进程级）＝ design-tradeoff（文档化）。
5. **设计取舍**：`OnceLock` 懒建——零注册进程 post_process 走
   `REGISTRY.get()==None` 直接返回，连锁都不碰（快路径零成本，lint.rs:310-317）；
   serde 等重依赖不入树（模块定位成文）。
6. **建议修改**：无。
7. **测试矩阵**：`tests/lint.rs` 19 测（注册序/短路/嵌套归属/递归自限/panic 传播
   与注册表存活/drop panic 可重入/并发注册不丢阶段/并发 post_process 不同配置/
   非串行化锁/in-flight 不被 clear 取消）+ `tests/lint_alloc.rs` 4 测（稳态零分配
   ×3 + 探针校验）+ 私有面真毒化测试（lint.rs:572-624）+ compile_fail ×1 +
   doctest 7。**skeleton 组中测试判别力最强之一**。
8. **性能矩阵**：稳态零堆分配有测试级计量（lint_alloc）；无并发规模基准
   （scorecard 基线已如实标）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 10 | 归属/短路/快照作用域全钉死；语义面闭合 |
| Conc | 8 | 9 | 快照后锁外+读写锁分侧+毒化恢复+并发测试在案 |
| Perf | 5 | 7 | 零分配计量在案；并发规模基准缺（可选） |
| Res | 7 | 8 | 无泄漏面；OnceLock 快路径；Arc 计数 |
| API | 8 | 9 | 泛型按 C 分表；compile_fail 拒借用型 |
| Obs | 7 | 8 | LintError.stage 归属+name() 名单读侧 |
| Test | 8 | 9 | 24+1 直测含真毒化；判别力注释齐 |
| Doc | 8 | 10 | T12 全 covered； armor 成文 |

---

## G12 日志路径契约（skeleton/src/logpath.rs）

**公开面**：`LogPathResolver`（22）。

1. **功能边界**：日志根目录解析单方法端口（默认实现 `DefaultPathResolver` 归
   infra `log-fs`）。
2. **关键不变量**：①`Send + Sync` 装配面共享；②不可解析语义归实现自定，默认
   实现构造期显式 Err 禁静默落 cwd（logpath.rs:27-30 成文）。
3. **调用/状态图**：宿主实现 → `init_with_file(resolver, …)`（infra）→
   `log_root()` 按日滚动文件落点。
4. **缺陷**：无。单方法纯端口，trait 面 T13 全 covered。
5. **设计取舍**：零错误类型（语义归实现）＝ design-tradeoff（端口本性，文档化）。
6. **建议修改**：无。
7. **测试矩阵**：2 条单元测（逐字透传+Send/Sync/dyn-safe）+ doctest（no_run
   编译验证）；infra 消费面 `log_path_validation.rs`、`log_resolver_home.rs`。
8. **性能矩阵**：无（单次解析路径，无热路径承诺）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 8 | 契约面小而完整；再高无对象（行为在实现方） |
| Conc | 8 | 8 | Send+Sync+dyn-safe 测在案 |
| Perf | 4 | 5 | 无基准亦无必要（单次解析） |
| Res | 7 | 7 | 无资源面 |
| API | 8 | 9 | 与 Clock/ConfigPort 同构形状 |
| Obs | 6 | 6 | 无事件面（解析型端口） |
| Test | 6 | 7 | 直测 2+doctest；消费面两文件在 infra |
| Doc | 8 | 9 | T13 全 covered；rustdoc 含可编译注入示例 |

---

## G13 变更通知（skeleton/src/notify.rs）

**公开面**：`NotifySink`（68）、`Notify`（189）。

1. **功能边界**：异步（信号式）通知端口——信号非事件流（M1），版本号即水位
   （M5：跳跃可检出即自愈）。
2. **关键不变量**：①版本号仅在在册落位拍自增、无人订阅冻结、增减订不回退
   （notify.rs:19-20）；②O(1) 非阻塞投递=宿主义务（框架不检测违约，
   notify.rs:15-18）；③投递口 panic fail-closed 摘除+计数/成因读侧可见；
   ④每拍在册全量投递、同拍同版本（#255 补 doc notify.rs:25-27）；⑤登记线性化点
   =收集窗、在途投递可于 Drop 返回后完成（不承诺 quiescent，#255 补
   notify.rs:28-29）；⑥消费侧防丢唤醒序=先登记后首帧快照（反向顺序陈旧窗成文，
   #255 补 notify.rs:30-33）。
3. **调用/状态图**：subscribe_notify(sink) → 票据；dispatch 拍 → 版本+1 →
   逐口 publish(version)；消费侧：见版本变化 → snapshot 拉现态；Drop 票据 →
   摘除（死槽跳过、闸恰回落）。
4. **缺陷**：**直接引用 #255 Phase C 深挖结论**（D-253-4，trait-contract-audit.md
   Phase C 节）：lost-wakeup 窗口**不存在**（正序消费模式下五窗逐一核对：
   登记 vs 收集窗 / 消费侧初值窗 / 取消清理窗 / 并发版本单调 / 多 waiter 同水位 /
   回调内自注销），契约与实现一致，**未发现实现缺陷**。曾经薄的投递序/退订窗口/
   消费侧安全序已由 #255 以 rustdoc（notify.rs:25-33）+4 条确定性测试收口
   （`skeleton-infra/tests/async_notify.rs` 追加 4 条，sync_channel(0) 会合零
   sleep，全文件 12/12 绿）。本审计不重做该面。trait 面 = T18/T19 全 covered。
5. **设计取舍**：无 wait 原语（等待面归宿主自持）——与 tokio Notify 的 permit
   记忆机制对照差异已在 trait-audit「外部对标」节如实记录（合并是特性非缺陷；
   tokio 并发 recv 饿死窗在本面结构性不存在）＝ design-tradeoff（对标成文）。
6. **建议修改**：无（#255 已收口）。
7. **测试矩阵**：skeleton：doctest 3（合并式投递口/compile_fail must_use/安全序
   四步 ToyStore 演示 notify.rs:106-188）；infra：`async_notify.rs` 12 测
   （#255 追加 4 条确定性会合测试）。
8. **性能矩阵**：criterion `notify_dispatch/{no_subscriber,one_subscriber}` 既有臂
   （list-infra.txt:237-238）+ `observability_tracing` 桥接面臂（#256 r1：
   bridge_no_subscriber 387ns / bridge_sink_subscriber 1.43µs 中位，
   parsed-medians.json obs-r1）——证据已从 evidence-missing 升级落点（scorecard
   Perf 补录 2026-12-13）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 7 | 9 | #255 裁定契约=实现、丢唤醒窗不存在；扣分余「O(1)=宿主义务不可检测」端口本性 |
| Conc | 7 | 8 | 五窗核对+4 确定性并发测试钉死（#255） |
| Perf | 4 | 6 | notify_dispatch 两臂+tracing 桥臂数据在案（#256 补录）；无配对基线 |
| Res | 6 | 7 | 摘除闸恰一次/无下溢测试钉死；无堆积面（信号非事件流） |
| API | 8 | 9 | 独立登记面不扩 Store 契约；must_use compile_fail |
| Obs | 7 | 8 | panic 摘除计数/成因+闭门登记计数（实现方读侧承诺成文） |
| Test | 7 | 9 | 12 infra 确定性测+3 doctest；10 需变异 |
| Doc | 8 | 10 | #255 补 2 条契约+对标节；T18/T19 covered（含修正后锚） |

---

## G14 解析端口（skeleton/src/parse.rs）

**公开面**：`Json`（42）、`JsonPort`（97）、`SqlDialectPort`（157）、`MdTag`（174）、
`MdEvent`（235）、`MarkdownPort`（283）。

1. **功能边界**：JSON/SQL 方言/Markdown 三解析面端口——「框架定义形状，生态提供
   实现」（零实现，替身归 infra G36）。
2. **关键不变量**：①`Json::Object` = 保序 `Vec<(String, Json)>`，键序与重复键
   原样保留（parse.rs:46-50 + 测试 `json_object_preserves_order_and_duplicates`）；
   ②`Json` 只派生 PartialEq（Float NaN；测试 `json_float_nan_not_eq_self`）；
   ③SQL 占位符 `nth==0` 显式 Err（off-by-one 显式化）、空标识符 fail-visible、
   **注入红线**=不提供值拼接原语（parse.rs:163-175）；④Markdown Enter/Exit 严格
   LIFO 同值配对=实现义务+消费方断言钥匙；Text 切分自由明示；降级映射须披露
   （parse.rs:231-241、288-295）；⑤三 trait 对象安全（`ports_are_dyn_safe`）；
   ⑥词表 `#[non_exhaustive]` 演进（形状纪律表 parse.rs:22-31）。
3. **调用/状态图**：实现方把生态类型映射进/出契约词汇（serde_json::Value ↔ Json；
   pulldown-cmark 事件 ↔ MdEvent）；错误词表归实现的关联类型 `Err`。
4. **缺陷**：无 confirmed-bug。`MdTag::Heading.level` 取值 1..=6 未做受限新类型
   （滥用=实现义务文档钉死，「未做受限新类型=已知上限，滥用出现再升级」
   parse.rs:180-183）＝ design-tradeoff（文档化）；MarkdownPort 的 LIFO 配对在
   契约层不可机器强制（零实现端口本性），经替身（G36）与消费方断言钥匙承接
   ＝ design-tradeoff（文档化）。
5. **设计取舍**：事件流非 AST / 配对流非扁平 depth / eager Vec 非流式迭代器
   （dyn 友好+文档有界）——三个形状决策拍板点全成文（parse.rs:243-252）；
   不拆 encode/decode 两 trait（零信息分箱）成文（parse.rs:86-89）。
6. **建议修改**：无。
7. **测试矩阵**：3 条单元测（保序重复键/NaN/dyn-safe）+ doctest 3（三 trait
   各一玩具实现，`_ =` 全语义演示）；消费面 infra `parse_mock.rs` 替身四件套
   （G36 计分面）；契约本身的绿证据=本审计 doctest 51 全绿。
8. **性能矩阵**：无（端口零实现；性能归生态实现，不在承诺面）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 7 | 8 | 词表语义+红线全成文；端口零实现故上限有限 |
| Conc | 7 | 8 | dyn-safe 测+纯计算无锁面 |
| Perf | 3 | 3 | 零实现端口无基准对象（诚实封顶） |
| Res | 6 | 7 | 无资源面；输入上限治理归实现（G25 MAX_INPUT_BYTES 先例） |
| API | 8 | 9 | 词汇自持零依赖+关联 Err+non_exhaustive |
| Obs | 6 | 7 | typed Err 面；禁静默降级承诺 |
| Test | 7 | 8 | 直测+doctest+替身消费面（替身专项归 G36） |
| Doc | 7 | 9 | 三面一览+形状纪律表+拍板点全成文（T14/15/16 covered） |

---

## G15 池契约（skeleton/src/pool.rs）

**公开面**：`PoolManaged`（304）、`PoolMetrics`（60）、`PoolResizeError`（87）、
`PoolAuditKind`（154）、`PoolAuditEvent`（170）、`PoolAuditTicket`（184）、
`pool_audit_ticket_drop_panic_count`（39）。

1. **功能边界**：池化管理基座三挂点（调参/读数/审计）——「约定不是锁定」；
   池实现细节全归实现方。
2. **关键不变量**：①resize 事前校验入口拒绝、拒绝不改状态、合法即刻生效
   （`&self` plain）；运行期环境故障（SpawnFailed）也必须经 Err 面可见禁以计数
   代替结果（pool.rs:330-345 语义契约①）；②缩容不夺借出（RAII 归还时裁决；
   槽满=丢弃+dropped_overflow 计数禁阻塞禁静默）；③metrics 值语义 Copy O(1)
   读侧零分配、共享核心形经 `Borrow<PoolMetrics>` 可达（pool.rs:52-85）；
   ④watermark >1.0 = 缩容后合法中间态（宿主自判告警）；⑤审计 seq 进程内单调
   +容量环、空洞=溢出丢最旧的显式证据（禁静默重写历史）；⑥票据 Drop 尝试关流、
   panic contain 计数不二次 panic、显式 close 返回原始载荷不计入
   （pool.rs:176-215 + 3 单元测）；⑦`PoolResizeError` non_exhaustive。
3. **调用/状态图**：resize（校验→边界）／metrics（快照读）／
   subscribe_audit（票据→回调事件流→Drop/close 关流，再次订阅=替换现役流、
   旧票据按代次 inert）。
4. **缺陷**：无 confirmed-bug。审计票据投递的丢弃可见性依赖实现方（容量环语义
   契约面已写明「空洞=显式证据」）＝ design-tradeoff（文档化）；
   `PoolAuditTicket` 的 `Box<dyn FnOnce() + Send>` 无 Sync（与 G04 Subscription
   的 Send+Sync 不一致）——无害（Drop 在持票线程），**不构成缺陷**，仅形状注记。
5. **设计取舍**：Metrics 关联类型+Borrow 核心形（统一≠类型统一，三参封顶
   `Tuning` 关联类型）——美团理念→契约映射表全成文（pool.rs:1-18）；
   `subscribe_audit` 泛型参=非 dyn-safe（Store 先例，出现采用方前不预付装箱）。
6. **建议修改**：无。
7. **测试矩阵**：3 条私有单元测（Drop panic 三态：contain 计数一次/不替换既有
   unwind/显式 close 返回原始载荷）+ `tests/pool.rs` 3 测（玩具池全契约实现/
   审计词表值语义/resize Display 自解释）+ doctest（PoolManaged 契约即可实现）；
   infra 消费面：`pool_audit_concurrent_delivery.rs`、
   `pool_weight_hook_cross_pool.rs`、`pool_base.rs`、`byte_budget.rs` 等。
8. **性能矩阵**：pool_depth_matrix 七臂（#256 r2/r3：宇宙梯度/突发/长持有/
   resize×in-flight/prune；梯度差 INCONCLUSIVE 如实）+ 线程池/对象池臂数据
   ——实现层；契约面「resize 校验路径与 metrics 读数零分配」为契约级性能纪律
   （pool.rs:19-23）有值语义 Copy 类型律背书。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 事前校验/缩容语义/审计对账键全成文+直测 |
| Conc | 8 | 8 | plain `&self`+票据 RAII+跨线程 FnMut bound；实现侧并发面另计 |
| Perf | 4 | 6 | 零分配纪律类型律背书；实现层臂数据在案 |
| Res | 7 | 8 | 溢出丢弃计数化/空洞显式证据/缩容不夺借出 |
| API | 8 | 9 | 关联 Tuning/Metrics+Borrow 核心形；非 dyn-safe 声明 |
| Obs | 7 | 8 | 审计事件流+metrics 水位线读数 |
| Test | 8 | 9 | 6 直测+doctest+infra 并发投递面 |
| Doc | 8 | 10 | T17 covered 全格；理念→契约映射表 |

---

## G16 视图契约（skeleton/src/view.rs）

**公开面**：`ViewMap`（137）、`IntentMap`（170）、`BindingDecl`（102）、
`PayloadTag`（23）、`PROTOCOL_VERSION`（30）、`region_layout` 模块（54：MAGIC/
HEADER_LEN/ENTRY_LEN/SEG_ALIGN/TLV_HEADER_LEN/INITIAL_SEQ/SEQ_STEP 七常量）。

1. **功能边界**：语言无关出站投影/入站意图翻译契约 + 协议常量（跨语言唯一真源）。
2. **关键不变量**：①`PROTOCOL_VERSION` = 布局闸非可跳标签（不等值 major = 协商/
   重同步边界，读侧禁解释 v1 偏移，#187，view.rs:30-35）；②header 32B 冻结布局
   表（view.rs:44-56 doc）+ 序列语义只有 even 值是已提交水位、odd=写事务进行中
   （view.rs:58-64）；③`PayloadTag` 编号分段保留（0=未声明/0x0001-0x7FFF 采用方/
   0x8000-0xFFFF 框架；只增不改、退役号不复用，view.rs:15-21）；④BindingDecl
   支持子集=非根绝对指针、`~0/~1` 解码、重复指针与前缀冲突装配期 typed 拒绝
   （view.rs:106-113）；⑤`ViewMap::View` = 一绑定一变体状态词表（禁 bool 旗子
   纪律+穷尽 match 复核成文，view.rs:117-136）；⑥`input_changed` 覆盖实读红线
   （漏报=静默陈旧违约；误报仅性能损失，缺省 true，view.rs:157-163）；⑦绑定
   身份=登记序非声明序（#104/#222 §2.1，view.rs:148-153）。
3. **调用/状态图**：ViewMap.bindings 装配期一次捕获 → 逐绑定
   input_changed → project → 编码器（infra）→ region/JSON 批发布（publish-seq
   odd→even 事务界）；IntentMap：wire → A（fail-visible Err）。
4. **缺陷**：无 confirmed-bug。`PayloadTag(pub u16)` 公开字段无编译期分段强制
   （0/保留段可被任意构造）——分段纪律靠文档+读侧跳过承接（未知 tag 跳过+计数+
   降级提示，view.rs:108-110）＝ design-tradeoff（文档化；newtype 受限构造会
   破坏采用方常量声明形态，0.1.0 后改动需 semver 评审）。
   D-247-3（跨语言 golden vectors 缺失）已 **confirmed-fixed**：共享夹具
   `docs/view-golden/`（10 `.bin`+期望快照+JSON 通道两件）+ 常量生成
   `docs/view-bridge-constants/manifest.toml`+三语言生成件（`--check` 漂移即红）
   + Rust 差分 `tests/view_region_scan.rs` 字节恒等 + TS 差分 node --test 15/15
   （defects 台账）——G16 的「跨语言真源」承诺当前有入库证据背书。
5. **设计取舍**：M6 冻结条款只冻结 ViewMap（IntentMap 无第二实现不冻结）、
   bound 永不落采用领域 S（view.rs:3-10）；纯度纪律=实现纪律非编译期保证
   （issue#136 同 G01）＝ design-tradeoff（文档化）。
6. **建议修改**：无（scorecard G16 行的 D-247-3 引用已过时，修注归 PM）。
7. **测试矩阵**：skeleton 侧词表/常量编译面（doctest 51 全绿含 region 常量
   消费）；infra 消费面：`view_region_wire.rs`（wire 契约）、
   `view_region_scan.rs`（golden 字节恒等+旁路平价）、`view_cells_two_phase.rs`、
   `view_bridge_two_phase.rs`、`view_region_alloc.rs`；TS 差分
   `docs/view-region-reader.test.ts`（15/15，#255 波次实录）。
8. **性能矩阵**：无自属臂（投影/翻译纯函数；发布面臂数据归 G38 view_notify
   等臂，list-infra.txt:396-403）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 布局闸/序列语义/指针子集全成文；golden 夹具落地后 wire 承诺有字节级背书 |
| Conc | 7 | 8 | View: Send+哨兵 Sync 门槛成文（view.rs:606 引 trait-audit T20） |
| Perf | 4 | 5 | 无自属基准；发布面归 G38 臂 |
| Res | 7 | 8 | 装配期一次捕获/登记序身份/哨兵跳过=计算上界面 |
| API | 8 | 9 | 冻结条款+bound 纪律+non_exhaustive 词表 |
| Obs | 6 | 7 | 未知 tag 跳过+计数+降级提示承诺（读侧在 G38/G39） |
| Test | 7 | 8 | golden+差分证据链已入库（D-247-3 fixed）；skeleton 侧本体面小 |
| Doc | 8 | 10 | 布局表/分段表/M6 冻结条款全成文；T20/T21 covered |

---

## 汇总

### 组×结论一览

| 组 | confirmed-bug | validation-gap | design-tradeoff | needs-verification | 一句话结论 |
|---|---|---|---|---|---|
| G01 | 0 | 0 | 1（禁 IO 非编译期保证，#136 文档化） | 0 | 契约闭合，无整改项 |
| G02 | 0 | 0 | 2（EffectKind::of 演进陷阱⚠️成文；撞车读侧归实现） | 0 | 词表+预算租约证据密集；租约双形并存为可选整合点 |
| G03 | 0 | 1（NoFx 无直测，轻微） | 1（run 恒同步拍板） | 0 | 端口语义完备；NoFx 可补十行直测 |
| G04 | 0 | 0 | 1（闭门订阅静默成文） | 0 | must_use 双拦截+Drop 三态直测 |
| G05 | 0 | 1（rustdoc 引 gitignored 路径未注明，轻微） | 1（void 签名两例外成文） | 0 | 七条契约+对照表完整 |
| G06 | 0 | 1（append doc 把参考实现约束写成端口契约，轻微） | 1（双 trait 词形分工） | 0 | flush 无默认实现=#106 闭环；一处措辞建议 |
| G07 | 0 | 1（upto 直测在 infra，跨 crate 已成立） | 1（EffectSink 非 dyn-safe 成文） | 0 | 融合路径 opt-in 语义完整 |
| G08 | 0 | 0 | 1（11-13ns 锚不入库=仓库惯例） | 0 | 基线「无测试」注记已过期（11 内联测在案） |
| G09 | 0 | 0 | 1（错误词表跨层同住成文） | 0 | D-252-1 扣分理由已消解（修复在 infra 面） |
| G10 | 0 | 0 | 1（O(n) 线性查换零哈希分配，升级路径成文） | 0 | 分配级证据 skeleton 独一份 |
| G11 | 0 | 0 | 1（全局进程级注册表=设计本性） | 0 | 判别力最强测试面之一（含真毒化） |
| G12 | 0 | 0 | 1（零错误类型=端口本性） | 0 | 单方法小面，证据与面相称 |
| G13 | 0 | 0 | 1（无 wait 原语 vs tokio permit，对标成文） | 0 | #255 结论直接引用：丢唤醒窗不存在 |
| G14 | 0 | 0 | 2（MdTag level 无受限新类型；LIFO 配对不可机器强制） | 0 | 端口零实现；词汇/红线成文 |
| G15 | 0 | 0 | 1（票据投递丢弃可见性归实现方） | 0 | 三挂点契约+Drop 三态直测 |
| G16 | 0 | 0 | 1（PayloadTag 无编译期分段强制） | 0 | golden 夹具+常量生成已入库（D-247-3 fixed） |

### 面级总结

- **confirmed-bug：0**（与 #255 trait 面结论一致：skeleton 契约层无实现缺陷）。
- **validation-gap：4 条，全部轻微**（G03 NoFx 直测 / G05 rustdoc 路径注记 /
  G06 append doc 措辞 / G07 upto 直测位置）——均不阻断任何维度评分，属可选打磨。
- **scorecard 修注建议（归 PM，不在本审计权限）**：①G08 行「无 clock 专项测试」
  注记过期；②G09/G16 行的 D-252-1 / D-247-3 引用已随 confirmed-fixed 消解。
- **八维目标分布**：Corr 8-10 / Conc 8-9 / Perf 3-7（端口组诚实封顶 3-5，
  值面组 6-7）/ Res 7-9 / API 8-10 / Obs 6-8 / Test 7-9 / Doc 8-10。
  全部目标分仍遵守「无配对基准不升 10」「Test 10 需变异验证」口径——
  **无任何组宣称 10/10 已达成**。

### 核对方式（复核者指引）

1. 测试矩阵：`cargo +1.96.0 test -p udf-skeleton --all-features`
   （45 单元 + 48 集成 + 51 doctest = 144 全绿，rc=0；
   日志 `verify/2026-12-13-wave2/phase2a-skeleton-test.log`）。
2. 符号锚：任选本文件 `lib.rs:NNN` 等锚 → 打开源码核对（锚为本次审计
   grep/实读双验）。
3. trait 面抽格：任选 T01–T21 → `docs/audit/trait-contract-audit.md` Phase B 对应表。
4. 缺陷裁决抽查：4 条 validation-gap 均给出整改所需最小动作；不涉及代码行为变更。
