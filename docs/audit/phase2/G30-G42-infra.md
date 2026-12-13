# Phase 2 逐组重审：G30–G42（std-ext 尾段 + infra 主力段）

> 对应 GH issue #254 Phase 2（54 组逐项重新审计与整改）的 C 切片。
> 审计日：2026-12-13。基线：main HEAD `112d916`（2026-12-13，01c5d10 后继，
> 含 #246–#253 专项与 #244 终审 / #255 trait 审计改动）。
> 切片映射（按 inventory 实际归属）：G30/G31 = `udf-std-ext`，G32–G42 =
> `udf-skeleton-infra`。任务书提到「G52 组合（#250 预算）」为跨切片笔误——
> G52（compose_mut）归 G43–G54 切片，本文件不覆盖（D-250-1 对 G32 的回灌
> 预算关联面在本文件 G32 条目内引述）。
> 方法：**只读审计**。trait 面按 `docs/audit/trait-contract-audit.md`（#255，
> 256 格 covered/not-applicable/gap=0）直接引用不重做——本切片命中的 trait：
> T24（compose_mut，G52 切片外不引）、T25（Journal，G37）、T26
> （SoftFailureReporter，G40）、T27（ChannelSink 面，G41）、T30/T31/T32
> （Encoder/RegionEncoder/RegionBacking，G38）。本文件补齐非 trait 面核查。
> 缺陷四分类：`confirmed-bug` / `validation-gap` / `design-tradeoff` /
> `needs-verification`（无实证禁拍定级）。scorecard 改分不归本审计；本文件给
> 现分（= scorecard 基线/终审改分后现值）+ 目标分（附达标所需证据）。
> 测试矩阵证据（本审计实跑，rc 及日志）：
> - `cargo +1.96.0 test -p udf-skeleton-infra --all-features --no-fail-fast`：
>   208 单元 + 全部 60 个集成 target **均实际执行**；58 个 target 在 run 内
>   绿（`0 failed`），2 个 target 在 spawn 环节被**环境级拦截**
>   （`fx_telemetry_isolation`、`run_id_diagnostics`——os error 299/5
>   「拒绝访问/部分复制」，never executed，断言从未运行；两轮不同 target
>   被拦、互不重复，同机同刻其余 exe 正常）。两案各以「链接后静置 8-15s
>   直跑 exe」复验：`1 passed` / `6 passed` 全绿（日志
>   `phase2c-test2.log` + `phase2c-ft-retry4.log`）。判定 = **本机实时防护
>   对新链 exe 的拦截时序竞争**（环境问题，非代码/测试缺陷；CI 三平台为
>   权威闸）。**净结论：infra 全 feature 面今日全绿（含两被拦 target）。**
> - 首轮 fail-fast run（`phase2c-test.log`）在 `fx_telemetry_isolation`
>   处中止，其后的集成 target 由 --no-fail-fast 轮补齐——两组日志合并即全量。
> - `cargo +1.96.0 test -p udf-std-ext --all-features`：216 单元 +
>   22 集成 target 全绿 + doctest 59/60（唯一失败 = ratelimit doctest 同类
>   spawn 拦截，非断言失败；单独重跑 → 绿。日志
>   `verify/2026-12-13-wave2/phase2c-stdext-test.log` 尾段）。
>   **净结论：std-ext 全 feature 面今日全绿。**
> 后续回归检查口径：对强证据组（G37/G38/G39），核对其源文件在证据落点之后
> 的提交均为非代码改动（`git log` 逐文件核对，见各组条目）。
> 审计范围声明：每组 ≤15 分钟预算内全量（非抽样）读码；G37/G38/G39 按
> 「证据仍成立 + 无后续回归」降耗口径执行（如实标注）。

---

## G30 文本工具（std-ext/src/text.rs）

**公开面**（11/11 与 inventory 一致，全部常驻）：`DecodeStrategy`（text.rs:9）、
`DecodeError`（:18）、`decode_bytes`（:57）、`truncate_chars`（:95）、
`to_snake_case`（:275）、`to_camel_case`（:289）、`to_pascal_case`（:303）、
`to_kebab_case`（:316）、`to_screaming_snake_case`（:329）、`edit_distance`（:361）、
`edit_distance_normalized`（:399）。

1. **功能边界**：字节→文本解码（策略显式）、字符边界截断、ASCII 词界五向
   case 转换、字节面 Levenshtein——纯函数零依赖散件。
2. **关键不变量**：①解码策略显式选择、信任边界默认 Strict 禁静默 lossy
   （text.rs:8-10）；②`DecodeError` 携带首个非法序列字节偏移区间（含截断
   尾部 `error_len=None` → `bad_end=输入长度`，测试②钉死）；③truncate 永不
   panic——切片端点全部来自 `char_indices`（结构性保证，:88-94 doc + 测试④
   emoji 4 字节单元整体保留）；④case 转换五规则与 heck ASCII 子集对齐、
   差异显式成文（非 ASCII = 无大小写词内字符，规则 5，:146-152 doc；与 heck
   的 `É`/emoji 行为差异明示）；⑤编辑距离**字节面**为既定契约（:355-360 doc
   「字符级需求出现时另加显式 API，不在本件内静默换语义」），`O(min(m,n))`
   单行滚动数组恰一次分配；⑥归一化：双空=1.0、一空=0.0。
3. **调用/状态图**：纯函数无状态；`convert_case` 两趟扫描（词数+字节数）→
   精确容量一次分配（:262-273 doc，「输出总长=词字节和+分隔符数」精确性论证）。
4. **缺陷**：无 confirmed-bug、无新线索。全部 17 内联测试 ①–⑰ + 9 doctest
   今日绿（含对称性/三角不等界 ⑮、O(min) 行宽 ⑯、往返恒等 ⑪「只对 Pascal
   形态成立」如实注明缩略词不可逆）。
5. **设计取舍**：字节面编辑距离（非字符级）= 零拷贝+O(min) 的既定契约，
   文档化并测试钉死（test ⑭「中文 vs 中闲 = 3」）＝ design-tradeoff（文档化，
   接受）；性能锚为定性 Instant 粗测「本地留存，未入库」（:40-44、:100-104、
   :225-231 doc 如实标注）＝ 口径如实，不充当基准证据。
6. **建议修改**：无必须项。可选（低优先级）：大输入边界矩阵（多字节截断
   中界、1 MiB 级 edit_distance）若未来进入 #256 臂可顺带覆盖，无需单开票。
7. **测试矩阵**：内联 17 测（decode 三态/偏移/truncate 边界/五向收敛/缩略词/
   数字邻接/非 ASCII/往返/分隔符折叠/编辑距离向量+界）+ 9 doctest +
   `examples/text_multidim.rs` 复跑载体；今日实跑全绿（std-ext 日志）。
8. **性能矩阵**：无 criterion 臂。rustdoc 内嵌定性锚（~1ns/扫描字符、
   ~1.1ns/格、精确容量零扩容）——**未入库数据不充当基准证据**，Perf 维按
   口径封顶 4。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | Strict/Lossy 语义+偏移错误面+截断边界全钉死（tests ①②③④⑬⑭）；9 需大输入/病态输入专项矩阵 |
| Conc | 8 | 8 | 纯函数零共享状态，无并发面（`&str`/`&[u8]` 输入）；无缺口 |
| Perf | 4 | 5 | 定性锚在 doc（:40-44）但不可复现未入库；5 需 #256 式 criterion 臂（snake/decode/edit_distance 三臂即可） |
| Res | 8 | 8 | 分配上界结构性明确：有效路径恰一次分配、O(min) 行宽、精确容量零扩容（:262-273 doc）+ 测试 ⑯ |
| API | 8 | 9 | 策略显式枚举+typed 错误+`&str` 返回借用面（truncate）；手写 Display/Error 与派生形态逐字一致（:3-5 doc） |
| Obs | 6 | 6 | 纯函数无事件面（错误自带定位信息即观测面）；不适用升分 |
| Test | 7 | 9 | 17 内联+9 doctest 密集含判别力注释（⑮三角不等、⑭字节面钉契约）；10 需变异验证 |
| Doc | 7 | 9 | 模块+函数 doc 含 heck 对齐差异表与性能锚口径声明；trait-audit 不适用（无 trait）；9 需把「本地留存」锚换入库数据或删除引用 |

---

## G31 埋点观测计数（std-ext/src/lib.rs，`[log-embed]`）

**公开面**（与 inventory 一致）：`embedded_event_panic_count`（lib.rs:87，
`[log-embed]` 门控）；`embed_event!` 宏为文本作用域非 `macro_export`
（lib.rs:143 开臂 / :161 关臂）。口径：七域 49 调用点（lib.rs:34 doc：fsx 6 /
iter 2 / scheduler 14 / ratelimit 4 / retry 12 / cache 11；排除宏定义/文档/
cfg(test)）。

1. **功能边界**：行为域 tracing 埋点的 **panic 边界**（订阅者 panic 不外溢）
   + 进程级计数读侧；宏默认关 = 展开为空、字段表达式随之消失、tracing 依赖
   不存在（cargo tree 零 tracing 证明口径）。
2. **关键不变量**：①`emit_embedded_event` = `catch_unwind(AssertUnwindSafe)`
   包裹 + 饱和计数（lib.rs:96-106）；计数「diagnostic; never changes the
   result」（:84-86 doc）；②`panic=abort` 不可包含、不发 span、不等价于
   「锁内发射安全」——三条限制 doc 明示（:89-92）；③线程局部测试窗口
   （lib.rs:113-140）：「本线程自武装起被计数次数」与进程级计数分离，邻居
   并行测试 panic 不进窗；TLS 销毁期 `try_with` 放弃记账不 panic（:133-138）；
   ④同步责任：std-ext 与 infra 两份 `embed_event!` 文本副本逐字镜像、改一必
   改二（lib.rs:59-61 doc，ADR 0005 双副本拍板）。
3. **调用/状态图**：`embed_event!` →（关）空展开；（开）`emit_embedded_event`
   → `tracing::event!` →（订阅者 panic）计数 +1 + 测试窗口记账。级别规范
   （正常流转=debug / 异常=warn / 终态=info）与 target 规范（`skeleton::<域>`
   /`::phase`）成文（lib.rs:62-77）。
4. **缺陷**：无 confirmed-bug、无新线索。双副本维护性债为**已拍板取舍**
   （ADR 0005 单源化评估过、劣化面更大）＝ design-tradeoff（文档化，接受）。
5. **设计取舍**：字段化禁格式化纪律（lib.rs:66-68 doc「禁 format!/Display，
   调用点不得引入分配面」）；关联序号进字段不起 span。
6. **建议修改**：无必须项。现分口径备注：scorecard 基线给 Perf=5，但本组无
   criterion 臂、按「无基准 → Perf ≤4」口径应为 ≤4——本审计不改分（改分须
   独立评审），如实记入差异。
7. **测试矩阵**：`tests/log_embed.rs` 28 测（捕获订阅者断言 target/level/
   字段/线程归因）+ `tests/telemetry_isolation.rs` 11 测 + 内联窗口测试
   （lib.rs:204-258：panic 计数恰 +1、邻居隔离）今日全绿（std-ext 日志）；
   infra 侧镜像宏同域绿证据（`fx_telemetry_isolation` 见文件头环境例外）。
8. **性能矩阵**：关（默认）= 空展开零成本（结构性：宏消除，无需测量）；开
   = 无 criterion 臂（catch_unwind + event! 常数成本未基准化）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | panic 边界+饱和计数+窗口隔离全测（lib.rs:204+；telemetry_isolation 11 测）；9 需关→开切换编译面矩阵（feature 矩阵 CI 已覆盖编译） |
| Conc | 8 | 8 | 原子计数 Relaxed 读侧 + 线程局部窗口（TLS 销毁期安全，lib.rs:133-138）；无锁面 |
| Perf | 5 | 5 | 现分沿用基线；按口径无臂应 ≤4（本审计记差异不改分）；5→6 需 enabled 臂入 #256 observability 面 |
| Res | 8 | 8 | 关=零依赖零分配（结构性）；开=字段禁格式化纪律成文（lib.rs:66-68） |
| API | 8 | 9 | 宏文本作用域+双臂 cfg；同步责任成文（lib.rs:59-61）；跨 crate 副本一致性无编译期保证（既定取舍） |
| Obs | 7 | 8 | 计数读侧+target/级别规范成文；事件本身即观测面 |
| Test | 7 | 9 | 28+11+内联窗口三面；10 需变异 |
| Doc | 8 | 9 | 埋点纪律四条+限制三条（panic=abort/锁内/span）doc 明示 |

---

## G32 同步运行时核心（skeleton-infra/src/runtime.rs + 子模块，`[runtime]`）

**公开面**（17/17 与 inventory 一致）：`DEFAULT_RUN_ID_TRACKING_CAPACITY`（runtime.rs:360）、`RunIdClass`（:365）、`SyncStore`（:905）、`StoreClosed`（:913）、
`AdmissionOutcome`（:925）、`DispatchOutcome`（:965）、`DispatchReceipt`（:1005）、
`DeferredResume`（:1050）、`PendingSegmentSummary`（:2972）、`PendingEffectsSummary`
（:2990）、`InterruptedEffect`（:3004）、`CloseReport`（:3030）、`CloseReportOutcome`
（:3044）、`CloseWaitOutcome`（close_wait.rs，re-export）、`LocalSubscription`
（local_subs.rs，re-export）、`DispatchFailure`/`DispatchPhase`（receipt.rs，
re-export）。`Store` impl（:1400）；`DrainExclusive` 差分载体为
`unsafe-evidence` 私有件（evidence.rs:1-33，无公开面）。

1. **功能边界**：`skeleton::Store`（T05）的 std-only 参考实现：单写者队列 +
   CoW 快照广播 + 同步排空环 + 回灌深度预算 + 本地订阅档 + 异步通知档 +
   审计发射点 + 取证八读数（runtime.rs:1-8 doc）。
2. **关键不变量**：①毒锁 fail-fast（`lock()` runtime.rs:51-57，禁静默吞毒）；
   ②出队即离队所有权契约（ReducerInterrupted 不回队、未提交效果随迁移丢弃、
   已提交效果原样续转——audit.rs:74-80 交叉成文，issue#44 事务边界）；③回灌
   深度预算（FeedbackBudgetExceeded 病理终点显形）；④订阅窗 `seq` 连续、
   环溢出=空洞显式证据（audit.rs:44-45）；⑤停机闸/收据/闭门报告（T05 的
   dispatch/snapshot/subscribe/close 面，trait-audit covered）。
3. **调用/状态图**：dispatch → 入队（取号=队列插入序，issue#158 方案 2）→
   排空环 reduce → 效果转发（解释器 panic 面见 G33/G34）→ 快照广播/本地订阅
   通知 → 回 receipts；close → 排他排空（DrainGuard RAII）→ CloseReport 三态。
4. **缺陷**：无 confirmed-bug。D-250-1（compose 宽度预算）对本组的关联面
   （回灌环预算）为既有设计，confirmed-fixed 已收口（#250）；延迟恢复
   （DeferredResume）宽度预算在案为 scorecard 既有备注，非新缺陷。
5. **设计取舍**：unsafe-evidence 差分对照变体默认不编译（仅测试证据面，
   `tests/unsafe_evidence.rs`）；「界不对称」（根=Send+Sync / 解释器=Send）
   已成文。
6. **建议修改**：无必须项。
7. **测试矩阵**（今日全绿，`0 failed`）：集成 `dispatch_outcome` /
   `dispatch_receipts` / `close_report_contract` / `close_wait` /
   `drain_handoff` / `drain_regressions` / `robust_panic_recovery` /
   `run_id_diagnostics` / `deferred_recovery` / `pending_resume_contract` /
   `runtime_delivery_contract` / `subscribe_close_linearization` /
   `runtime_subscription_self_drop` / `ticket_removal_delivery` /
   `receive_panic_location` / `batch_effects_order` / `unsafe_evidence` /
   `dependency_tree_snapshot`；单元 208 测（lib 二进制）含 fx/audit/shutdown
   内联面。
8. **性能矩阵**：criterion `effect_steady_state`（既有）+ #256
   `syncstore_drain_saturation`（满队排空 69µs / 关闭竞争 168µs / 空转 123ns，
   `verify/2026-12-13-wave2/criterion/syncstore_drain_saturation/`，首轮基线
   无配对口径）。**口径标注**：Perf=5 为 #256 补录后现值（scorecard Perf 补录
   节），证据面成立但无 OLD↔NEW 配对。

**八维评分**（现分 = scorecard 终审后现值）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | fail-visible 七条+事务边界+收据语义全测（drain_regressions/robust_panic_recovery 今日绿）；9 需故障注入矩阵化 |
| Conc | 8 | 9 | 单写者排空环+排他排空 RAII+本地订阅 TLS+关闭线性化（subscribe_close_linearization）；9 需跨核争用确定性测试面 |
| Perf | 5 | 7 | 两 criterion 组在案（首轮基线无配对）；7 需配对测量+竞争轴 |
| Res | 7 | 8 | 回灌深度预算+审计环容量+run-id 追踪容量（DEFAULT_RUN_ID_TRACKING_CAPACITY :360）上界齐；8 需饱和路径专项证据 |
| API | 8 | 9 | typed 三态收据/报告族+`#[non_exhaustive]` 对齐（trait-audit T05 covered）；consumer-sim 夹具在 CI |
| Obs | 7 | 8 | 八读数+审计发射沿（audit_emit.rs 310 行）+seq 空洞显形；与 G33 分账 |
| Test | 9 | 9 | 18 集成文件+208 单元今日全绿，差分证据面（unsafe_evidence）在案；升 10 需变异验证全覆盖 |
| Doc | 8 | 9 | 模块头契约兑现表（runtime.rs:1-8）+毒锁 panic 文案带出口（:51-57） |

---

## G33 审计事件流（skeleton-infra/src/audit.rs，`[runtime]`）

**公开面**（3/3 与 inventory 一致）：`AuditEvent`（audit.rs:47）、
`AuditEventKind`（:61，九节点）、`AuditTicket`（票据，关流面）。订阅点 =
`SyncStore::subscribe_events`（runtime 侧），读侧 `take_events`。

1. **功能边界**：时序事后取证值面（事件+枚举+票据）；发射点与 gate 快路径
   在 runtime（audit.rs:3-8 doc 分工成文）；不搞 serde/异步/过滤 DSL。
2. **关键不变量**：①记账单位=action 非 dispatch；Emit 回灌派生动作各走一条
   同形链交错嵌主链（audit.rs:26-36 doc，回归锚 `tests/journal_port.rs` 交错
   链断言）；②多订阅者逐字交错不可预推、单订阅者 per-action `seq` 确定——
   时间线断言用语义不变量禁钉逐字全局序（audit.rs:37-39 doc）；③`Notified`
   仅快照订阅者实收才记录（:41-43）；④病理终点三类显形（ReducerInterrupted /
   FeedbackBudgetExceeded / SegmentEffectOverflow）；⑤订阅窗内 `seq` 连续、
   空洞=有界环溢出丢最旧的显式证据（:44-45，禁静默重写历史）；⑥
   EffectInterrupted 携带五字段结构化身份、`origin`/`dispatch` 双序号语义
   （取号序=队列插入序；停放恢复例外明示，audit.rs:97-130 doc）。
3. **调用/状态图**：runtime 发射沿（audit_emit.rs：`audit_dispatch` /
   `audit_enqueued[_as_lease_winner]` / reset）→ gate 判定（未订阅一次 load
   即返）→ 有界环 + 待投递 FIFO（串行派发 issue#65）→ 订阅回调 / take_events。
4. **缺陷**：无 confirmed-bug。环形满载投递降级端到端观测面薄为 scorecard
   既有备注；#256 已补 `observability_audit` 四臂（关/开/历史环/环饱和）——
   该备注的测量面部分已落地，观察面表述仍成立（投递降级的**消费侧**语义测试
   未加厚）＝ validation-gap（低）。
5. **设计取舍**：默认关闭零开销（gate load 即返，零分配零锁——
   `tests/audit_no_subscriber_alloc.rs` 钉死）；事件面不带 payload（敏感数据
   不入流，audit.rs:120-122 doc）。
6. **建议修改**：无必须项；可选：把「环饱和时投递降级的消费侧可观测」补
   1-2 个端到端测试（归后续测试票，不阻塞）。
7. **测试矩阵**（今日全绿）：`audit_dispatch_delivery` /
   `audit_callback_reentrancy` / `audit_gate_generation` /
   `audit_no_subscriber_alloc`；runtime 侧发射沿单元（audit_emit.rs 内联）；
   `journal_port.rs` 交错链回归锚。
8. **性能矩阵**：#256 `observability_audit`（关/开/历史环/环饱和，
   `criterion/observability_audit/`，首轮基线无配对口径）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 九节点语义+双序号+病理终点全成文并测；9 需消费侧降级语义加厚（见缺陷④） |
| Conc | 8 | 8 | 串行派发+回调重入（audit_callback_reentrancy）+gate 代（audit_gate_generation）今日绿 |
| Perf | 4 | 6 | #256 四臂已落地（首轮基线）；6 需配对+多订阅者扇出轴 |
| Res | 7 | 8 | 有界环+待投递 FIFO+drop 分账（`audit_delivery_drops` vs 环溢出）；8 需饱和上限专项证据 |
| API | 8 | 8 | 最小 API 面（一订阅点+一枚举+一读侧）+`Copy` 事件值面；trait-audit 不适用（无 trait） |
| Obs | 7 | 8 | 本组即观测面；seq 空洞对账键成文 |
| Test | 8 | 9 | 四专项集成+发射沿单元+跨组回归锚今日全绿 |
| Doc | 7 | 9 | 生命周期重建协议 rustdoc 极详（audit.rs:26-45）；9 需九节点逐条 doc 收敛为表 |

---

## G34 异步效果作用域（skeleton-infra/src/fx.rs，`[tokio]`）

**公开面**（10/10 与 inventory 一致）：`TaskError`（fx.rs:105）、`ScopeClosed`（:134）、
`AdmissionError`（:149）、`FxCounts`（:188）、`CancelSource`（:214）、`CancelToken`
（:245）、`cancel_pair`（:284）、`ShutdownReport`（:480）、`FxScope`（:770）、
`Spawned`（:1546）。

1. **功能边界**：托管 spawn 唯一合法口双命名（`spawn_tracked` :1002 / 
   `try_spawn_tracked` :1038 typed 面 / `spawn_detached` 显式脱管）+ accepting
   闸 + 三资源轴准入/取消/排空/abort/看门狗；tokio 绑定面（JoinSet/oneshot/
   watch/timeout/Semaphore），不引入 CancellationToken 树（fx.rs:3-4 doc）。
2. **关键不变量**：①三资源轴互相独立（`with_concurrency` ≠ 保留上界，保留
   上界是 `with_max_tracked`——fx.rs:31-34 doc + `tests/fx_resource_axes.rs`
   `limits_are_independent` 钉死）；②自停机禁令（issue#133：托管任务不得
   shutdown 本 scope，fail-fast panic 在赢 `Open→Draining` 之前判定；
   `tests/fx_self_shutdown.rs` 4 测全向钉死）；③停机五步线性化序（#249，
   fx.rs:1256 doc「①close 闸关先于停机发布/取消可观测」+ :900/:1045 线性化点
   = 原子翻转；不变量「取消/排空可观测 ⇒ 闸已关」由
   `fx_close_order::cancellation_notification_implies_gate_closed` 钉死）；
   ④「截止不是硬墙钟上限」三类阻塞对照表（fx.rs:38-52 doc）+ 双 runtime
   profile 测试（fx_lifecycle `current_thread_blocked_poll_cannot_observe...`
   / `multi_worker_observes...`）；⑤typed 终局五桶+`timed_out`/`still_running`
   口径恒「已请求 abort / 终止未观测」（fx.rs:54-58 doc；join_timeout 6 测）。
3. **调用/状态图**：spawn（gate 核验原子 RMW → reserve_slot 两轴 → JoinSet
   入集）→ 运行（FlightGuard 记账）→ 终态（oneshot 旁路；完成滞留至
   `try_reap` 显式收割）→ shutdown/shutdown_timeout（begin_drain 角色判定 →
   取消/abort → ShutdownReport 汇总；并发停机三角色共享一次排空，issue#70）。
4. **缺陷**：无 confirmed-bug。D-249-1 confirmed-fixed @ main（waker-seam 确
   定性复现红→五步线性化序修绿；`tests/fx_close_order.rs` 3 测 +
   `tests/shutdown_watchdog_bound.rs` 超时 panic 无残留/许可至真退役归还——
   今日全绿）。scorecard 基线备注「watchdog 容量耗尽的延迟退役证据待补」
   已被 D-249-1 收口证据覆盖（许可退役归还测试在案）。
5. **设计取舍**：不做 blocking adapter、不造伪抢占 watchdog（#94 拍板，
   fx.rs:56-58 doc）；「关闭门线性化窗口」类语义风险经 #249 修绿后已闭环。
6. **建议修改**：无必须项。
7. **测试矩阵**（今日全绿）：9 个集成文件 43 测——`fx_cancel_and_shutdown_owner`
   8 / `fx_cancel_source_clone` 3 / `fx_close_order` 3 / `fx_default_token_cancel`
   4 / `fx_join_timeout_semantics` 6 / `fx_lifecycle` 9 / `fx_resource_axes` 5 /
   `fx_self_shutdown` 4 / `fx_telemetry_isolation` 1（环境拦截后静置直跑绿）+
   `deadline_guard_abort` + 单元内联（fx.rs 208 单元池内：panic 载荷/超时报告
   /收割等）。
8. **性能矩阵**：criterion `fxscope_spawn_join`（既有基线 1.1717µs 口径，#249
   回执对照）+ #256 `observability_tracing`/`notify_dispatch` 关联面（首轮
   基线无配对口径）。

**八维评分**（现分 = 基线 + 终审改分 Conc 6→8 / Test 8→9）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 7 | 9 | typed 终局五桶+截止口径诚实（join_timeout 6 测）；9 需把「时钟回拨/tokio 版本耦合面」补边界测试 |
| Conc | 8 | 9 | 五步线性化序+双线性化端口拒+自停机禁令全测（fx_close_order/self_shutdown）；9 需跨 scope 并发停机矩阵化 |
| Perf | 5 | 7 | spawn/join 臂在案；7 需取消/排空/饱和轴配对 |
| Res | 7 | 8 | 三轴独立+typed 拒绝+许可至真退役归还（fx_resource_axes 5 测+watchdog bound）；8 需饱和上限证据 |
| API | 8 | 9 | 双命名准入+typed NoRuntime（issue#92 锁外预检，fx.rs:1008-1014）+cancel-safe 组合清单成文 |
| Obs | 7 | 8 | FxCounts 读侧+ShutdownReport 五桶+telemetry 隔离（panic 归因不被遥测顶替，issue#201） |
| Test | 9 | 9 | 43+集成+单元今日全绿含确定性竞态测试（waker-seam）；升 10 需变异 |
| Doc | 8 | 10 | 阻塞边界三类表+cancel-safe 清单+LocalSet/停机序 rustdoc 极完备（trait-audit 不适用，无 trait） |

---

## G35 脚本化测试替身（skeleton-infra/src/testing.rs，`[testing]`）

**公开面**（4/4 与 inventory 一致）：`Script`（testing.rs:35）、`ScriptedRuntime`
（:57 doc 起）、`TestStore`、`ExpectedEffect`。`[testing]` ⇒ runtime+tokio
（testing.rs:5 doc 已知取舍）。

1. **功能边界**：脚本化解释器替身（FIFO 步进：Emit/Panic/Never/Run 四步，
   testing.rs:35-49）+ TestStore 验收面——逻辑层零 IO 全测 + panic/挂起面注入。
2. **关键不变量**：①行为完全由脚本驱动与到达 Effect 值无关（可预测断言）；
   ②脚本耗尽 = fail-fast panic（替身误用即测试 bug，禁静默默认值，testing.rs
   既有判例）；③scope 关闸 spawn 失败 `expect` fail-fast（testing.rs:16-18）；
   ④测试构建私有留存 `Spawned` 句柄、公开面不变（testing.rs:11-13）。
3. **调用/状态图**：reducer 出描述式效果 → ScriptedRuntime 按脚本解释 →
   Emit 经回灌通道闭环保环（doctest 标准形模板 testing.rs:59-93 可运行）。
4. **缺陷**：无 confirmed-bug。scorecard 既有备注「错误注入面 Script 覆盖薄」
   仍成立：四步枚举里 panic 注入只有 `Panic(&'static str)` 一形（无载荷注入/
   挂起后恢复注入）＝ validation-gap（低，#254 Phase 1 已列为「G35/G36 替身
   专项面」后续票范围，本波 10 票不含）。
5. **设计取舍**：替身无基准需求（scorecard 口径）；`testing` 连带
   runtime+tokio 重量 = 已知取舍（parse_mock.rs:5-7 同款表述）。
6. **建议修改**：无必须项（专项面归 Phase 1 后续票）。
7. **测试矩阵**（今日全绿）：`combine_teststore.rs` + `minimal_loop.rs` +
   doctest 标准形；消费面广（bounded_staging_compose / compose_teststore 等
   复用）。
8. **性能矩阵**：无（替身域，scorecard 口径「测试替身自身无基准需求」）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 8 | 四步脚本语义+fail-fast 纪律钉死；替身域以「行为可预测」为正确性轴 |
| Conc | 8 | 8 | 经 FxScope 真实并发底座（非替身自造调度）；无自有锁面 |
| Perf | 4 | 4 | 不适用（替身无基准需求，scorecard 口径维持） |
| Res | 8 | 8 | 脚本队列出队即弃、无累积面 |
| API | 8 | 9 | Script 枚举语义窄而明；9 需 ExpectedEffect 匹配面文档加厚 |
| Obs | 6 | 6 | 替身无事件面（被测方观测归 runtime/audit） |
| Test | 7 | 8 | 消费面广但无替身专项文件；8 需专项错误注入矩阵（与缺陷④同项） |
| Doc | 7 | 9 | 标准形模板 doctest 可运行+三条实现注记；9 需与真实实现语义差异表（Phase 1 项） |

---

## G36 解析测试替身（skeleton-infra/src/parse_mock.rs，`[testing]`）

**公开面**（4/4 与 inventory 一致）：`MockJson` / `MockMarkdown` /
`MockParseError` / `MockSqlDialect`（parse_mock.rs:1-3 doc）。

1. **功能边界**：三解析端口（JsonPort/SqlDialectPort/MarkdownPort，T14/T15/T16
   的替身实现）+ 共享罐装错误——采用方测试注入面，零真实解析（parse_mock.rs
   :24 doc「零实现纪律同样约束测试替身」）。
2. **关键不变量**：①脚本化 FIFO（push 入队/调用按序出队，行为与输入无关）；
   ②先记录后出队——耗尽 panic 前输入已留痕（可断言「被怎么调用」）；
   ③队列耗尽 fail-fast panic；④记录面返回拥有 `Vec`（锁内克隆，测试面不做
   借出优化）；⑤取锁走 `runtime::lock` 毒锁 fail-fast 纪律。
3. **调用/状态图**：`push_decode/push_parse` 入队 → 端口方法调用出队并记录 →
   断言输入记录/注入错误。
4. **缺陷**：无 confirmed-bug。**专项测试文件缺失仍成立**（scorecard
   evidence-missing(test)：无 `tests/parse_mock*.rs`，覆盖=doctest+组合测试
   间接）＝ validation-gap；与 G35 同归 #254 Phase 1「替身专项面」后续票
   （明确替身与真实实现语义差异 + 独立测试），本波 10 票不含。
5. **设计取舍**：`testing` 连带 runtime+tokio 重量 = 已知取舍，拆轻量 feature
   待真实采用方出现（parse_mock.rs:5-7 doc，拍板点有记录）。
6. **建议修改**：无必须项（专项面归 Phase 1 后续票）。
7. **测试矩阵**：消费面 doctest（parse_mock.rs:29-61 可运行注入示例）+ 契约
   侧 `skeleton/src/parse.rs` dyn 测试；今日全绿（208 单元池 + 集成间接）。
8. **性能矩阵**：无（替身域）。

**八维评分**：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 8 | 罐装值+注入错误语义窄而明；替身域正确性轴=可预测性 |
| Conc | 8 | 8 | Mutex 内部可变+毒锁纪律；无并发契约面 |
| Perf | 4 | 4 | 不适用（替身） |
| Res | 8 | 8 | 记录 Vec 有界=脚本长度；无累积面 |
| API | 8 | 8 | 与三端口 trait 形状 1:1；`MockParseError` 零依赖手写 Display/Error |
| Obs | 6 | 6 | 记录面即观测面 |
| Test | 6 | 8 | 现分 evidence-missing(test) 成立；8 需专项测试文件（Phase 1 后续票） |
| Doc | 7 | 8 | 共享形状五条+零实现纪律成文；8 需语义差异表 |

---

## G37 JSONL 账本（skeleton-infra/src/journal.rs，`[journal]`）

> **降耗口径（任务书指名的强证据组）**：本组按「证据仍成立 + 无后续回归」
> 审——不重做 #246 故障矩阵，只核对证据锚仍在当前 HEAD + 源文件证据后改动
> 均=文档/CI 门控类 + 测试今日绿。

**公开面**（8/8 与 inventory 一致）：`DEFAULT_MAX_RECORD_BYTES`（journal.rs:71）、
`JournalError`（:85）、`ReplayError`（:210）、`Journal` trait（:275 = T25，
trait-audit covered；DynJournal 别名 :341 dyn-safe 成面）、`SnapshotStream`
（:345）、`JsonlJournal`（:382）、`Replay`（:1208）。

1. **证据链核对**：D-246-1（恢复截断先持久再可写）/ D-246-2（发布耐久：
   temp sync→hard_link→unix 父目录 sync，mac/Win 弱保证显式直通
   `sync_parent_dir`）均 **confirmed-fixed @ main**（defects.md 台账：9 边界
   故障注入矩阵 `tests/journal_recovery.rs` + 故障矩阵报告
   `reports/2026-12-11-roadmap/246-fault-matrix.md`）。**无后续回归**：
   `git log` 显示 journal.rs 证据后改动仅三笔——b83b8f5（#246 修复本体）、
   ab7a33c（CI macOS 注入门控对齐，测试门非产品码）、0c63010（rustdoc 内链
   改纯代码字体，纯文档）。测试今日全绿（本 run）。
2. **关键不变量**（spot-check 与台账一致）：恢复事务 sync 屏障 + 发布协议；
   `#[cfg(all(unix, not(target_os = "macos")))]` 真平台目录 sync 归 CI
   （本机 Windows 臂为弱保证直通路径，平台差异已显式文档化）。
3. **测试矩阵**（今日全绿）：`journal_recovery.rs` 9 测（`jr246_*` 前缀）+
   `journal_hardening.rs` 11 测 + `journal_port.rs` 8 测（含交错链回归锚，
   服务 G33）= 28 测 + `manifest_roundtrip.rs` 关联面 3 测。
4. **性能矩阵**：`journal_append_line`（#246 验收：−4.1% 噪声内，配对口径）+
   #256 `journal_flush_replay_recovery`（flush 含 sync 屏障 1.38ms / replay /
   残尾恢复 913µs / 故障注入 819ns / 冷文件 6.3ms，
   `criterion/journal_flush_replay_recovery/`）。
5. **缺陷/建议**：无新缺陷、无新建议（P0 双条已 closed；scorecard Perf=5 的
   「七 feature 口径」注释维持）。

**八维评分**（现分 = 终审改分后：Corr 9 / Conc 8 / Perf 5 / Res 8 / API 7 /
Obs 7 / Test 8 / Doc 8）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 9 | 9 | 9 边界故障矩阵+恢复事务全绿维持；10 需跨平台实弹注入（unix 臂归 CI 已有，10 需变异/长稳） |
| Conc | 8 | 8 | 发布协议并发面+毒锁纪律维持 |
| Perf | 5 | 6 | #256 五臂已落地（首轮基线无配对）；6 需配对口径 |
| Res | 8 | 8 | 16 MiB 记录上界+恢复路径回收（Windows `.tmp` 孤儿已修）维持 |
| API | 7 | 8 | T25 covered + DynJournal dyn-safe；8 需 snapshot stream 生命周期契约示例加厚 |
| Obs | 7 | 8 | 恢复/截断/发布各节点可观测维持 |
| Test | 8 | 9 | 三专项文件今日全绿；10 需 unix 实弹臂本机不可证（诚实上限） |
| Doc | 8 | 8 | 平台耐久弱保证显式直通成文维持 |

---

## G38 视图桥（skeleton-infra/src/view.rs，`[view]`）

> **降耗口径（任务书指名的强证据组）**：按「证据仍成立 + 无后续回归」审——
> 不重做 #247 配对基准与 golden 差分，只核对证据锚 + 证据后源码改动 + 测试
> 今日绿。

**公开面**（23/23 与 inventory 一致）：错误族九枚举 `BindError`（view.rs:80）/
`MountError`（:108）/`SealError`（:158）/`SnapshotError`（:189）/`IntentError`
（:215）/`RegionError`（:250）/`WriterFault`（:305）/`SeqError`（:336）/
`RegionFailure`（:361）；值面 `BindingId`（:439）/`Patch`（:443）/`PatchBatch`
（:457）/`Snapshot`（:469）/`Coverage`（:480）；encoder 面 `JsonEncoder`（:497
= T30）/`RegionEncoder`（:511 = T31）/`Encoders`（:519）；`Derived`（:596）/
`Sentinel`（:674）；写侧 `RegionWriter`（:732）/`RegionBacking`（:902 = T32）/
`VecBacking`（:931）；`ViewBridge`（:2136）。

1. **证据链核对**：D-247-1（重复 BindingId O(N²)→HashSet O(N)，50k 中位
   0.070×、9/9 臂同号 10 轮交替配对）/ D-247-2（二进制旁路 `read_snapshot_raw`
   + 借用 `RawValue`：64KiB/1MiB 峰值 33×→≈1×、allocs 4→3）/ D-247-3（跨语言
   golden：`docs/view-golden/` 共享夹具 + Rust 字节恒等差分 + TS 15/15）均
   **confirmed-fixed @ main**。**无后续回归**：`git log` 显示 view.rs 证据后
   改动仅 0c63010（rustdoc 内链改纯代码字体，纯文档）。
2. **证据仍成立的当日锚**：`view_region_scan::golden_batch_differential` +
   `golden_fixtures_differential` 今日绿（共享夹具字节恒等）；
   `view_region_alloc` 2 测（旁路不劣于值面 profile）今日绿；
   `view_bridge_test::region_publish_has_no_per_binding_allocation` /
   `notify_scratch_reuse_keeps_per_action_cost_flat` 今日绿（分配纪律维持）；
   首中尾重复行为测试 `duplicate_binding_id_rejected_first_middle_last` 今日绿。
3. **测试矩阵**（今日全绿，78 测 + 2 设计性 ignored）：`view_bridge_test` 21
   （+1 ignored 测量 harness）/ `view_bridge_two_phase` 15 / `view_cells_two_phase`
   10 / `view_region_alloc` 2 / `view_region_scan` 10（+1 ignored 夹具生成器）/
   `view_region_wire` 20。
4. **性能矩阵**：#247 配对（0.070×）为既有强证据；#256
   `view_malformed_inputs`（失败路径 7 臂 8ns~54µs vs valid 基线 105µs，
   判别 assert 在计时区段外）首轮基线。
5. **缺陷/建议**：无新缺陷、无新建议。trait 面 T30/T31/T32 covered（trait-audit）。

**八维评分**（现分 = 终审改分后：Corr 8 / Conc 7 / Perf 8 / Res 7 / API 7 /
Obs 7 / Test 8 / Doc 8）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 两阶段发布+typed 错误族全测维持；9 需 `Snapshot` 一致性边界（partial projection 窗口）专项矩阵 |
| Conc | 7 | 8 | 重入/竞态/并发发布面 25+ 测今日绿；8 需多订阅者交错确定性矩阵 |
| Perf | 8 | 8 | 配对基准 0.070×（9/9 同号）+ #256 七臂维持；无回退证据 |
| Res | 7 | 8 | 旁路峰值 ≈1× 载荷维持；8 需 arena 水位上限证据入档（`arena_exhaustion_rolls_over_region_id` 已有，文档化收口即可） |
| API | 7 | 8 | 三 trait covered + 错误族 typed；8 需 consumer-sim 反例复认（CI consumer-sim job 已覆盖，引用即可） |
| Obs | 7 | 8 | poison resync/busy/typed fault 可观测维持 |
| Test | 8 | 9 | 78 测今日全绿含 golden 差分与判别力注释；9 需变异 |
| Doc | 8 | 8 | wire golden 钉住+TS 差分声明维持 |

---

## G39 区域读器（skeleton-infra/src/view/read.rs，`[view]`）

> **降耗口径（强证据组）**：同 G38 口径。

**公开面**（4/4 与 inventory 一致）：`RegionReader` / `RegionRead` /
`JsonBatchRead` / `decode_batch`（view/read.rs；typed 结局以 Rust 参考为准——
`WriterInProgress{sequence}` / `RetryExhausted{attempts}` 两类，`docs/` 下 TS
镜像按同一夹具差分）。

1. **证据链核对**：D-247-3 共享 golden 夹具 + `tests/view_region_wire.rs`
   20 测（`lock_free_reader_reports_writer_in_progress_from_odd_atomic` /
   `reports_retry_exhaustion_under_churn` / `takes_sequence_from_atomic_not_header_bytes`
   ——typed 结局三态今日绿）；#247 越界矩阵（offset/length overflow typed、
   结构性破坏拒绝、未知 kind/截断 header 逐条降级）今日绿。read.rs 证据后
   改动仅 0c63010（文档）。
2. **测试矩阵**：`view_region_wire` 20 + `view_region_scan` 10（含
   `raw_sink_scalar_parity` / `hostile_unique_ids_decode`）= 30 测今日全绿。
3. **性能矩阵**：O(N) 扫描 + RawValue 旁路（#247 配对口径 33×→≈1×）+
   #256 `view_malformed_inputs` 失败路径臂。
4. **缺陷/建议**：无新缺陷、无新建议。

**八维评分**（现分 = 终审改分后：Corr 8 / Conc 7 / Perf 7 / Res 6 / API 7 /
Obs 6 / Test 8 / Doc 8）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | typed 三态+越界矩阵+golden 差分今日绿维持 |
| Conc | 7 | 8 | seqlock 读侧（奇偶 seq/重试上限）钉死；8 需真并发写读交错确定性测试 |
| Perf | 7 | 8 | 峰值 ≈1× + O(N) 维持；8 需大规模扫描臂入 #256 |
| Res | 6 | 7 | 无自有分配面（借用 RawValue）；7 需大区域内存峰值入档 |
| API | 7 | 8 | TS 镜像以 Rust 为准的声明维持；8 需 decode_batch 错误面示例 |
| Obs | 6 | 7 | typed 读结局即观测面；7 需失败计数读侧 |
| Test | 8 | 9 | 30 测今日全绿；9 需变异 |
| Doc | 8 | 8 | 读器契约与 wire golden 一致维持 |

---

## G40 日志落盘面（skeleton-infra/src/logx.rs log-fs 面，`[log-fs]`）

**公开面**（9/9 与 inventory 一致，log-fs 单开面）：`mask_secrets`（logx.rs:315）、
`HomeDirUnresolvable`（:333）、`LogPathError`（:352）、`DefaultPathResolver`
（:445）、`SoftFailureReporter`（:559 = T26，
trait-audit covered）、`StderrReporter`（:579）、`DEFAULT_MAX_LOG_EVENT_BYTES`
（:592）、`RetentionPolicy`（:628）、`FileSink`（:753）。

1. **功能边界**：密钥掩码 + 路径解析契约默认实现 + 按日滚动追加 sink + 软失败
   上报——纯 std 零三方（logx.rs:4-9 doc 两层拆分）。
2. **关键不变量**：①纯追加永不改名/截断（logx.rs:52-53 doc）；②记录完整性
   只在同进程同 sink 实例写者间保证（#219 `O_APPEND` 边界如实声明）；
   ③写失败/超限=计数+一次告警+继续（禁 panic/禁纯吞），阶梯降级
   主文件→恢复文件→当日停写；④保留默认不删任何文件（#128 零窗口），opt-in
   age/字节有界、当日文件永不淘汰、锁外删除失败只计数；⑤时间戳/文件名恒 UTC；
   release 构建 home 不可解析=构造期显式 Err 禁静默落 cwd。
3. **缺陷**：无 confirmed-bug。D-252-3（脱敏结构化/嵌套/错误链正负矩阵）/
   D-252-4（队列上界/溢出可观测/耐久词）均 **confirmed-fixed @ main**
   （`tests/log_redaction.rs` 8 测正负矩阵 + 投递契约文档节）。
4. **测试矩阵**（今日全绿 29 测）：`log_file` 1 / `log_redaction` 8 /
   `log_redaction_alloc` 1（掩码成本不随 secret 数增长）/ `log_retention` 6 /
   `log_event_framing` 8（并发不交错/超限整条丢弃无半截输出）/
   `log_path_validation` 3 / `logx_soft_failure` 1（stderr 断开可恢复）；
   `log_private_permissions` / `log_resolver_home` 本机 0 测（unix 门控，
   CI unix 臂覆盖——如实标注）。
5. **性能矩阵**：#256 `observability_log`（emit 五态/FileSink 128B 行/mask
   两臂）首轮基线。
6. **建议修改**：无必须项。

**八维评分**（现分 = 终审改分后：Corr 8 / Conc 7 / Perf 3 / Res 7 / API 7 /
Obs 7 / Test 8 / Doc 8）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 脱敏正负矩阵+阶梯降级+超限整条丢弃全测；9 需跨进程写语义专项（契约已如实收窄，证据面薄） |
| Conc | 7 | 8 | 状态锁+锁外删除/删除失败计数（log_retention）今日绿；8 需并发 prune×write 竞窗矩阵 |
| Perf | 3 | 5 | #256 三臂已落地（首轮基线）；5 需配对口径+fsync 开关轴 |
| Res | 7 | 8 | 1 MiB 事件上界+retention 双轴+当日豁免维持；8 需磁盘满路径专项 |
| API | 7 | 8 | T26 covered + resolver 注入面；8 需 FileSink 构造组合矩阵示例 |
| Obs | 7 | 8 | 软失败告警+计数读侧+「application keeps running」语义成文（log_event_framing 实测输出含证据行） |
| Test | 8 | 9 | 29 测今日全绿（2 文件 unix 门控归 CI）；9 需变异 |
| Doc | 8 | 8 | 耐久词「诊断级 vs 持久级」文档节维持 |

---

## G41 日志门面绑定（skeleton-infra/src/logx.rs log 面，`[log]`）

**公开面**（13/13 与 inventory 一致，`[log]` = log-fs 叠加）：`AlreadyInit`
（logx.rs:117）、`init_tracing_default`（:136）、`init_tracing_from_env`（:147）、
`LogInitError`（:503）、`FileSinkWriter`（:1349）、`Channel`（:1514）、
`ChannelError`（:1538）、`ChannelSink`（:1571 = T27，trait-audit covered）、
`ChannelRegistry`（:1652）、`ChannelFileSink`（:1808）、`PerChannelPathResolver`
（:1910）、`init_with_file`（:2093）、`init_with_file_with_secrets`（:2106）。

1. **功能边界**：tracing/log 门面绑定（try_init 幂等语义注记成文，logx.rs:32-36）
   + 分通道扇出（封闭三通道枚举+独立 level+单点掩码+每通道落点）+ 域级
   EnvFilter 预设（`<default>,skeleton=off` 框架自身默认静默）。
2. **关键不变量**：①EnvFilter 非法 fail-visible（stderr 报告不静默降级成
   另一档）；②重复注册 fail-visible 原 sink 不动；③未注册通道静默（不输出/
   不 panic/不分配/不计数）；④掩码唯一布点 `set_secrets`；⑤sink panic 不毒
   槽位锁；⑥failure reporting 单向闸（50 失败恰 1 告警不复位）。
3. **缺陷**：无 confirmed-bug。D-252-5（递归屏障）/ D-252-6（disabled 零分配
   计量）均 **confirmed-fixed @ main**。
4. **测试矩阵**（今日全绿 24 测）：`logx_channels` 10 / `log_channel_locking` 3
   （计数在槽位锁外）/ `log_disabled_path_alloc` 1（级别过滤/未注册/空掩码
   零分配 + enabled 面钉住）/ `log_root_ownership` 1 / `logx_sink_recursion` 2
   （panic 传播+registry 仍可用 / 回写型 reporter 单向闸 10s 超时守卫）/
   `log_embed.rs`（infra 侧）7（fx panic 丢句柄 warn / shutdown 终态后发事件）。
5. **性能矩阵**：#256 `observability_log`（含 disabled/enabled 两路）首轮
   基线 + `log_disabled_path_alloc` 计数分配器证据。
6. **建议修改**：无必须项。

**八维评分**（现分 = 终审改分后：Corr 8 / Conc 7 / Perf 3 / Res 7 / API 7 /
Obs 7 / Test 8 / Doc 8）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 8 | 9 | 幂等 init+fail-visible+预设语义全测；9 需多初始化顺序矩阵（log→tracing 桥交叉） |
| Conc | 7 | 8 | 槽位锁纪律（计数锁外/level 原子改写）今日绿；8 需跨线程动态级可见性测试 |
| Perf | 3 | 5 | #256 disabled/enabled 臂已落地（首轮基线）；5 需配对口径 |
| Res | 7 | 8 | 每通道独立 sink 上界+drop 计数分账维持；8 需扇出放大上界证据 |
| API | 7 | 8 | T27 covered + 封闭枚举通道；8 需自定义 sink 组合示例矩阵 |
| Obs | 7 | 8 | drop 计数可读+告警单向闸维持 |
| Test | 8 | 9 | 24 测今日全绿含判别力守卫（10s 超时）；9 需变异 |
| Doc | 8 | 8 | 初始化组合注记+通道红线（tracing#2874/#2400 调研落 doc）维持 |

---

## G42 tracing 桥（skeleton-infra/src/tracingx.rs，`[tracing]`）

**公开面**（1/1 与 inventory 一致）：`bridge_events_to_tracing`（tracingx.rs:87）。
`[tracing]` ⇒ runtime。

1. **功能边界**：审计事件流 → tracing 单行接线（`subscribe_events(capacity, emit)`）；
   核心零原生输出收口形态（tracingx.rs:1-3 doc）；target `skeleton::audit`、
   INFO 级、字段 seq/kind/depth + EffectInterrupted 五字段。
2. **关键不变量**：①桥不改变被观测者（解释器 panic 照常传播、桥零吞——
   `bridge_emits_effect_interrupted_on_interpreter_panic` 钉死）；②票据 Drop =
   停桥零开销恢复；③丢弃面分账（待投递 FIFO 溢出 `audit_delivery_drops` vs
   环溢出 seq 空洞——上游串行派发 issue#65 后「并发窗未进回调」缺口已消除，
   tracingx.rs:5-11 doc）。
3. **测试矩阵**（今日全绿）：内联 2 测（fmt 订阅者端到端捕获：target 可过滤/
   enqueued/reduced/depth/seq 单调；中断节点入桥+panic 传播）。
4. **性能矩阵**：#256 `observability_tracing` 两臂——`bridge_no_subscriber` /
   `bridge_sink_subscriber`（criterion/observability_tracing/，首轮基线无配对）。
   rustdoc 性能锚（净转译 ~10ns/事件）为 2026-10-16 批 C 定性数「本地留存，
   未入库」（tracingx.rs:81-86 doc 如实标注）——不充当基准证据。
5. **缺陷与缺口清单（本组重点，evidence-missing 的细化）**：
   - **G42-1 validation-gap**：桥级分支覆盖 3/9——九节点转译中仅
     enqueued/reduced/effect_interrupted 有桥级端到端测试；
     `effect_forwarded` / `reducer_interrupted` / `notified` / `rejected` /
     `feedback_budget_exceeded` / `segment_effect_overflow` 六分支无桥级
     证据（runtime 侧发射有测，桥侧转译分支未端到端验证）。
   - **G42-2 validation-gap**：分配计量缺失——`emit()` 的
     `effect_kind = ?…` / `effect_id = ?…` Debug 字段在订阅者兴趣确认后求值，
     订阅在位时每中断事件一次格式化分配面未计量（「禁格式化」埋点纪律在
     Debug 分支的边界未量化）。
   - **G42-3 needs-verification**：多线程 dispatch 下桥输出 seq 单调性/无丢失
     ——依赖上游串行派发正确性（runtime 侧有测），桥自身无并发专项；
     上游测试覆盖是否充分未独立复核。
   - **G42-4 design-tradeoff（确认非缺口）**：桥只发 events 不建 span——
     「span 生命周期」在 #254 Phase 1 证据项里列出，但桥的设计即「核心零
     原生输出、无库内 span 可挂」（tracingx.rs:1-3 doc）；应记录为
     not-applicable/取舍，而非待补缺口。
   - **G42-5 口径**：禁用路径（无订阅者）成本由 `bridge_no_subscriber` 臂 +
     runtime gate 快路径（G33）承载；与 rustdoc 定性锚（~10ns）的**对账**
     未做（criterion 数字未回写 doc）。
6. **建议修改**：补 6 分支桥级测试（1 个参数化测试可覆盖）+ 一次
   CountingAllocator 分配计量（G42-1/2 合并一张后续票即可收口；不建议单开）。

**八维评分**（现分 = 基线：Corr 7 / Conc 7 / Perf 3 / Res 6 / API 7 / Obs 7 /
Test 6 / Doc 7）：

| 维度 | 现分 | 目标分 | 锚 / 缺口 |
|---|---|---|---|
| Corr | 7 | 8 | 零吞+票据停桥钉死；8 需补 G42-1 六分支 |
| Conc | 7 | 8 | 上游串行派发复用；8 需 G42-3 复核结论落档 |
| Perf | 3 | 5 | #256 两臂已落地（首轮基线）；5 需配对 + G42-5 对账回写 |
| Res | 6 | 7 | capacity 直通上游有界 FIFO；7 需 G42-2 分配计量 |
| API | 7 | 8 | 单函数面+capacity 语义直通；8 需多订阅者组合示例 |
| Obs | 7 | 8 | 本组即桥（观测面本体）；字段词表稳定键成文 |
| Test | 6 | 8 | 2 内联测绿但分支覆盖 3/9；8 需 G42-1 |
| Doc | 7 | 8 | 性能锚口径如实标注；8 需 criterion 对账回写 + span 取舍显式记录（G42-4/5） |

---

## 组×结论一览（G30–G42）

| 组 | 公开面核对 | 结论 | 缺陷分类（本审计新登记） | 备注 |
|---|---|---|---|---|
| G30 文本工具 | 11/11 | 全量审查通过，无新缺陷 | 无 | 大输入边界矩阵薄（既有）；Perf 锚未入库如实标注 |
| G31 埋点观测计数 | 2/2 | 全量审查通过，无新缺陷 | 无 | 基线 Perf=5 与「无臂 ≤4」口径差异如实记录（不改分） |
| G32 同步运行时核心 | 17/17 | 全量审查通过，无新缺陷 | 无 | 18 集成文件+208 单元今日绿；#256 排空饱和臂已落地 |
| G33 审计事件流 | 3/3 | 全量审查通过 | validation-gap（低，既有备注部分收窄） | 消费侧降级语义可再加厚；#256 四臂已落地 |
| G34 异步效果作用域 | 10/10 | 全量审查通过，无新缺陷 | 无 | D-249-1 修绿证据今日复认；43 集成测全绿 |
| G35 脚本化测试替身 | 4/4 | 全量审查通过 | validation-gap（低，Phase 1 后续票范围） | 错误注入面 Script 覆盖薄（既有） |
| G36 解析测试替身 | 4/4 | 全量审查通过 | validation-gap（既有 evidence-missing(test) 维持） | 专项测试文件缺失；归 Phase 1 替身专项票 |
| G37 JSONL 账本 | 8/8 | 强证据组降耗口径：证据仍成立+无后续回归 | 无 | journal.rs 证据后仅文档/门控改动；28 测今日绿 |
| G38 视图桥 | 23/23 | 同上降耗口径 | 无 | view.rs 证据后仅文档改动；78 测+golden 差分今日绿 |
| G39 区域读器 | 4/4 | 同上降耗口径 | 无 | typed 三态+越界矩阵今日绿 |
| G40 日志落盘面 | 9/9 | 全量审查通过，无新缺陷 | 无 | D-252-3/4 修绿证据今日复认；29 测绿（2 文件 unix 门控归 CI） |
| G41 日志门面绑定 | 13/13 | 全量审查通过，无新缺陷 | 无 | D-252-5/6 修绿证据今日复认；24 测绿 |
| G42 tracing 桥 | 1/1 | 审查通过 + **缺口清单细化**（G42-1..5） | G42-1/2 validation-gap、G42-3 needs-verification、G42-4 design-tradeoff、G42-5 口径项 | #256 两臂已落地；核心缺口=桥级分支覆盖 3/9 + 分配计量缺失 |

**本审计登记的缺陷/缺口总计**：无 confirmed-bug；validation-gap ×5
（G33 消费侧、G35 注入面、G36 专项测试、G42-1 分支、G42-2 分配）、
needs-verification ×1（G42-3）、design-tradeoff 确认 ×1（G42-4 span 取舍，
应记 not-applicable 而非缺口）、口径项 ×2（G31 基线 Perf 差异、G42-5 对账）。
全部为**新增或细化登记，不含改码建议中的必修项**；G42-1/2 建议合并一张
后续票收口。

**环境侧记（非仓库缺陷）**：本机实时防护对新链测试 exe 的 spawn 拦截时序
竞争（os error 299/5，never executed）在本审计期间命中 4 个二进制
（fx_telemetry_isolation ×3 target 目录 + run_id_diagnostics + std-ext
ratelimit doctest）；全部以「链接后静置 8-15s 直跑」复验为绿。机器盘健康
问题的既有背景下，建议 CI 三平台继续作为权威测试闸；本机跑全量测试时
用 `--no-fail-fast` 并对 never-executed 项做静置直跑复验。
