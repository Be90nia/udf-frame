# 契约层 Doc 维 N/A 台账（G01–G16 skeleton，批次 D 1/2）

> 用途：GH #267（七维证据闭环）批次 D。缺口索引 G01–G16 各 Doc 格的共同缺口 = 共因
> ②「各域不适用项显式清单」（平台差异 / 并发语义 / 流式面 N/A 声明句）+ 消费者侧
> 外部 crate 示例 + 「本地留存未入库」锚处置。本台账把 16 组逐格成文，使 Doc 格缺口
> 归零或显式转宿主/转面。契约允许产物：本文件 + `docs/reference.md`（指针节 + 两处
> verify/ 锚注记补齐）。
> 输入：`docs/audit/trait-contract-audit.md`（#255，32 trait×八项=256 格：covered 160
> / n-a 96 / gap 0；skeleton 面 T01–T21=168 格：covered 103 / n-a 65 / gap 0，2026-12-14
> 计数复核）+ `docs/audit/seven-dim-gap-index.md` G01–G16 Doc 行 +
> `docs/audit/phase2/G01-G16-skeleton.md` + `docs/audit/phase2/final-review.md` §7 +
> `docs/audit/defects.md`（D-253-3、D-258-G05）。
> 基线：main 01c5d10。审计日：2026-12-14。禁 commit/push。本台账只动 docs/，零 src/tests 改动。

## 0. 三个共性分量的统一裁决

### 0.1 消费者侧外部 crate 示例（②之二）——Doc 维 N/A，转 API 维③

理由链（16 组统一，不逐组重复）：

1. skeleton 零三方依赖（`cargo tree -p udf-skeleton` 仅 std；`docs/reference.md` §零依赖
   口径）——「外部 crate 示例」的载体 = 外部采用方视角的编译夹具，不是文档正文内嵌示例。
2. 该载体已存在且常驻 CI：`validation/consumer-sim`（独立 workspace，path 依赖三 crate，
   `src/`+`workflow/`+`cli-host/` 三子夹具）进 CI `consumer-sim` job——「消费者侧夹具
   未入库未进 CI」初始线索已被裁定 **disproven-stale**（defects.md D-253-3：当前
   `.github/workflows/ci.yml` 已有 consumer-sim job）。
3. 按域的 misuse/重复注册/关闭后调用/跨 runtime 反例（缺口索引共因③）已逐组单列在各组
   **API 维**格——同组同格内 Doc 维不重复计分，否则双计。

⇒ 裁决：16 组 Doc 格的「外部示例」分量 = **转面（API 维③ + CI consumer-sim）**，Doc 维
不成立。各组 Doc 格结论表不再重复此条，只标「外部示例→API 维（§0.1）」。

### 0.2 本地留存锚（②之三）——逐锚核对，已闭合/本批补齐

| # | 锚 | 位置 | 核对结果 | 处置 |
|---|---|---|---|---|
| A1 | Store 宿主义务死锁边界测量 | `skeleton/src/lib.rs:1270` 附近「本地留存、未入库」注记 | #258 已落，defects.md D-258-G05 **confirmed-fixed @ main**；final-review §7 #2 复核在案 | src 已闭合 |
| A2 | 同一锚在 `docs/reference.md` 的两处镜像（:91 宿主义务段、:238 边界规则第 4 条） | 引 `verify/2026-11-20-residual-join-risk/` 无不入库注记 | 本批核对发现镜像侧缺注记（src 侧有） | **本批补齐**（见 §2.5） |
| A3 | MockClock 读成本 11-13ns | `skeleton/src/clock.rs:133-135` 明示「本地留存未入库」 | 仓库惯例（测量锚不入库）如实标注 | 已闭合 |
| A4 | push_batch ≈3ns / 慢 29~100%（#237 公平基准） | `skeleton/src/sink.rs:39-45` doc 内嵌 | 数字已在 doc 披露；报告载体不入库，phase2 审计无异议（G02 §5「测量已披露，非缺口」） | 已闭合 |
| A5 | `docs/reference.md` 其余域 verify/ 引用（:697 pool、:2107/:2123/:2142 lint、:2795 compose） | 各带可复现性/出处如实声明（「前值非当前树可复跑」、「本地留存，不入库」等）或数字自足（表内含全部读数） | 符合蓝图总则（权威记录在 tracked 表内、verify/ 仅原文留档）；**不属 G01–G16 Doc 格范围**（pool= G47 归批次 D 2/2；lint 对决非 G11 Doc 格缺口清单项） | 零动作，如实记录 |
| A6 | `docs/audit/` 台账族对 verify/ 的引用 | mutation/README、results.json raw_log_policy、perf-evidence-ledger 等 | 均带「不入库/本地留存」声明（#260 转正纪律） | 已闭合 |

⇒ 裁决：G01–G16 Doc 格的「本地锚」分量：A1/A3/A4 src 侧已闭合，A2 本批补齐，其余零动作。
各组结论表只标「锚→§0.2」。

### 0.3 八项契约 N/A 类型学（②之一的主要构成）

skeleton 面 21 trait × 八项 = 168 格，n-a 65 格全部落在六类结构性理由上：

| 类 | 契约项 | 理由内核 | 计数 |
|---|---|---|---|
| C1 | Cancellation | 纯同步调用、无在途操作可取消（取消面在别处：效果层 `Effect::Cancel` / 租约与票据 RAII） | 15 |
| C2 | Durability | 纯内存契约面，无持久化承诺（承诺只在 `JournalPort` 本体与实现层 `Journal`） | 21/21 全体 |
| C3 | Reentrancy | 无回调面（重入语义在「有回调」的项上显式成文，非空白） | 10 |
| C4 | Ordering | 单次调用无顺序语义面（有序面 trait 的 Ordering 均 covered） | 5 |
| C5 | Blocking | 纯计算/内存缓冲/即时读数，无阻塞无 IO | 10 |
| C6 | Blocking/Reentrancy/Error&Panic | **框架从不调用 Driver**——调用节奏、阻塞、异常归属宿主循环（显式宿主责任，lib.rs:1183-1188） | 4 |

> 注：Cancellation 15 = T01/T02/T06/T07/T08/T09/T10/T11/T12/T13/T14/T15/T16/T17/T20/T21
> 中 16 格减 NoFx 面 1（NoFx 非 trait 不入表）；以 §2 逐组表为准，此处仅类型学概览。
> C2=21：skeleton 每个 trait 的 Durability 都是 n-a（唯一带持久化承诺的 JournalPort
> 本体恰恰是「承诺面」自身，其 Cancellation/Reentrancy 两格 n-a 属 C1/C3）。
> **宿主责任类只有 C6**：其余全部为「非适用（结构性）」，宿主责任项在 §2 表内以
> 「宿主」标出。

## 1. 平台差异 / 并发语义 / 流式面的统一口径

- **平台差异**：skeleton 契约层零三方零平台分支（纯内存域）；有平台语义的项只在三组：
  G06（权限面→实现层）、G08（Instant/std 时钟坑面→armor 逐条）、G09（env 编码/大小写
  →NotUnicode 保真 + 不归一）。三组的平台差异声明均已由 rustdoc 承担（锚见 §2 相应组），
  Doc 维无新增 N/A；跨平台实弹验证向量属 Corr/Test 维（P4），不属 Doc。
- **并发语义**：契约层无自有并发原语（G01 Conc 成文）；每组并发语义的归属为二选一：
  ①契约已声明（trait/type doc 内）→ Doc 维无缺口；②并发行为测试在实现组（G32 SyncStore、
  G34 Fx、G36 parse 替身、G39 view 读侧、G47 pool）→ Doc 维给**归属声明**（哪格测试缺口
  归哪维/哪组），不替实现组计分。
- **流式面**：skeleton 无流式 API（逐组见 §2 各组声明句）；「流式 N/A」在各组成文为
  显式声明句，不做空白。

## 2. 逐组成文（G01–G16）

结论三态记号：**成文** = N/A 清单已在本节+指针节落成文（Doc 格②归零）；**转宿主/转面**
= 该分量不属契约层 Doc（显式转移去向）；**pending** = 留待后续（本批无 pending 格）。

### G01 核心状态契约（T01 Reducer / T02 Fragment）

| trait | 契约项 | 态 | 理由（可追踪） | 锚 |
|---|---|---|---|---|
| T01 Reducer | Cancellation | n-a·C1 | 纯同步函数调用无在途操作；取消语义在效果层 `Effect::Cancel` | lib.rs:135、875 |
| T01 Reducer | Durability | n-a·C2 | 纯内存纯函数；持久化承诺独立成 `JournalPort` | lib.rs:1405-1417 |
| T02 Fragment | Cancellation | n-a·C1 | 同 T01（纯同步 reduce） | lib.rs:165 |
| T02 Fragment | Durability | n-a·C2 | 纯内存 | trait-audit T02 表 |

- 平台差异：无平台分支面（零依赖纯内存域，§1 统一口径）。
- 并发语义：纯函数纪律（禁 IO/时钟/随机/写共享态，lib.rs:135）；装配面并发界（根
  Send+Sync / 解释器只须 Send，「界不对称」）在 `Store`/`EffectRuntime` doc 成文；
  并发行为确定性测试归属实现组 G32（SyncStore 面）——归属声明，非 Doc 缺口。
- 流式面：状态转换按拍离散（dispatch=完成边界）——无流式 API，结构性 N/A。
- **Doc 格结论：成文（本节）+ 外部示例→API 维（§0.1）+ 锚→§0.2。缺口归零。**

### G02 效果词表（类型面：EffectId / EffectNamespace / Effect / EffectKind / EffectBuf / StagingLease——无 pub trait）

| 类型 | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| EffectBuf | Cancellation | n-a·C1 | 写入即占额、无在途操作；裁决=读侧 `overflowed()`；租约取消面=RAII 展开归还 | lib.rs:548-557、757-837 |
| EffectBuf | Durability | n-a·C2 | 纯内存暂存缓冲 | lib.rs:534 |
| EffectBuf | Reentrancy | n-a·C3 | 无回调面（迭代器 panic 不 catch=已声明契约） | lib.rs 内联测 |
| EffectBuf | Blocking | n-a·C5 | 内存缓冲无 IO 无锁（cap 拒绝 O(1)） | lib.rs:548-557 |
| StagingLease | Durability | n-a·C2 | 纯内存预算租约 | lib.rs:757 |

- 平台差异：无。
- 并发语义：EffectBuf 非并发型（`&mut` 独占=单写者）；并发读/写语义归实现排空环
  （G32）——归属声明。
- 流式面：有界缓冲（条数硬界+全有或全无溢出标志）非流式订阅面；`push_batch` 为批量
  词汇非流式背压（ADR-0011 §6）。
- **Doc 格结论：成文。缺口归零。**

### G03 效果解释（T03 EffectRuntime / NoFx）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T03 EffectRuntime | Durability | n-a·C2 | 解释器端口无持久化承诺；账本挂点归实现层 `Journal`（Emit 回灌不入账=有意） | journal.rs:297-310 |

- 平台差异：无。
- 并发语义：`&mut self` 排空环独占调用；界不对称成文（runtime.rs:1695-1700）；并发/
  确定性交错测试归属实现组（G32 排空环 / G34 Fx 托管面）——归属声明。
- 流式面：排空环逐条 FIFO 转发，无流式 API；异步等待面归托管解释器（宿主自持），
  框架核心恒同步（禁 `run` 改 async 成文，lib.rs:849-856）。
- **Doc 格结论：成文。缺口归零。**

### G04 回灌与订阅（类型面：ActionSender / Subscription）

| 类型 | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| ActionSender | Durability | n-a·C2 | 纯内存回灌句柄（队列在实现方 Store 内） | lib.rs:939 |
| ActionSender | Cancellation | n-a·C1 | 无在途操作：竞争态 `bool`=纯准入即时裁决，静默态=同步排空（均即时返回） | lib.rs:993-1036 |
| Subscription | Durability | n-a·C2 | 纯内存票据 | lib.rs:1088 |

- 平台差异：无。
- 并发语义：竞争/静默两态线性化语义已 doc（lib.rs:993-1036）；unsubscribe×dispatch
  交错矩阵测试缺=**Conc 维⑦**（归实现面），Doc 维只声明归属。
- 流式面：回灌=逐条 action 重入队列；订阅通知=每拍回调（信号非事件流，见 G13）——无流式。
- **Doc 格结论：成文。缺口归零。**

### G05 Store / Driver（T04 Driver / T05 Store）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T04 Driver | Blocking | n-a·**宿主(C6)** | **框架从不调用 Driver**——驱动权在宿主，调用节奏/阻塞归属宿主循环 | lib.rs:1183-1188 |
| T04 Driver | Reentrancy | n-a·**宿主(C6)** | 框架不调用，重入面不存在于框架契约 | trait-audit T04 表 |
| T04 Driver | Error & Panic | n-a·**宿主(C6)** | 框架不调用；异常归属宿主循环 | trait-audit T04 表 |
| T04 Driver | Cancellation | n-a·C1 | 两方法同步调用无在途操作 | trait-audit T04 表 |
| T04 Driver | Durability | n-a·C2 | 呈现端口纯内存 | trait-audit T04 表 |
| T05 Store | Durability | n-a·C2 | 内存契约；持久化经 `JournalPort`+`Restore` 三态 | lib.rs:1405-1490 |

- 平台差异：无。
- 并发语义：dispatch 阻塞至完成边界 + 两条宿主义务（同栈重入只入队；drain 回调内跨线程
  join=确定性互等死锁，义务与规避路径**在宿主侧**——框架无法检测、不提供防护/超时，
  lib.rs:1246-1267）；close 单向幂等不承诺 quiescence，显式等静止面归实现（`close_wait`）；
  确定性竞态矩阵归属实现组 G32——归属声明。
- 流式面：无。
- 锚处置：reference.md 两处 verify/ 镜像（:91、:238）本批补「本地留存、未入库」注记
  （与 src #258 注记对齐）。
- **Doc 格结论：成文（本节 + reference.md 注记补齐）。缺口归零。**

### G06 持久化端口（T06 JournalPort）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T06 JournalPort | Cancellation | n-a·C1 | 同步方法无在途操作 | trait-audit T06 表 |
| T06 JournalPort | Reentrancy | n-a·C3 | 无回调面 | trait-audit T06 表 |

- 平台差异：权限面（Unix 0600 / Windows ACL 依赖）声明在实现层 `Journal`（#181，
  journal.rs:384-388）；端口层只承诺「真相源格式归实现」——**平台差异 N/A 归宿主实现**
  （端口形状不含 OS 权限词汇，焊入会锁死替代后端形态）。
- 并发语义：单写者、不设跨进程锁——**多进程编排 N/A 归上层**：端口是进程内资源句柄，
  跨进程协调（文件锁/租约/网络协议）超端口形状，写进零依赖契约层会绑死实现形态
  （lib.rs:1455-1457）。
- 流式面：append=缓冲接受非持久（#106①）；消费侧 replay=拉式迭代器逐行（非推送流式
  订阅）；无流式 API 面。
- **Doc 格结论：成文。缺口归零。**

### G07 效果汇（T07 EffectSink / T08 FragmentInto）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T07 EffectSink | Cancellation | n-a·C1 | 同步内存缓冲写无在途 | sink.rs:25 |
| T07 EffectSink | Blocking | n-a·C5 | 内存缓冲无 IO 无锁 | trait-audit T07 表 |
| T07 EffectSink | Reentrancy | n-a·C3 | 无用户回调（drain_map mapper 在无锁上下文由调用方驱动） | trait-audit T07 表 |
| T07 EffectSink | Durability | n-a·C2 | 纯内存缓冲 | trait-audit T07 表 |
| T08 FragmentInto | Cancellation | n-a·C1 | 同 T02 纯同步 | sink.rs:203 |
| T08 FragmentInto | Blocking | n-a·C5 | 纯函数禁 IO 纪律 | sink.rs:203 |
| T08 FragmentInto | Durability | n-a·C2 | 纯内存 | trait-audit T08 表 |

- 平台差异：无。
- 并发语义：`&mut` 单写者成文；并发订阅替换×投递交错在实现侧（G47 面）计分——归属声明。
- 流式面：sink=内存缓冲非流式；溢出=全有或全无原子拒绝（非流式降级，sink.rs:34-36）。
- **Doc 格结论：成文。缺口归零。**

### G08 时间源（T09 Clock）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T09 Clock | Cancellation | n-a·C1 | 即时读数 | clock.rs:55 |
| T09 Clock | Blocking | n-a·C5 | 无阻塞读；MockClock 非竞争 Mutex ~11-13ns 已计量 | clock.rs:96-99 |
| T09 Clock | Reentrancy | n-a·C3 | 无回调 | trait-audit T09 表 |
| T09 Clock | Durability | n-a·C2 | 时间源无持久化 | trait-audit T09 表 |

- 平台差异：std 平台语义逐条 armor 成文（单调非均匀/可回拨/不计闰秒对表 std 文档，
  clock.rs:57-68；macOS 巨 Duration panic 面→内部恒 checked_add，clock.rs:8-15）
  ——平台差异声明义务已由 armor 承担，Doc 维无新增 N/A；跨平台实弹验证向量归
  Corr/Test 维（P4，非 Doc）。
- 并发语义：`Send + Sync` 超trait；MockClock 并发推进语义测试缺=Test 维（S）——归属声明。
- 流式面：读数型端口（pull），无事件无流——「无事件」结构性 N/A（Obs 格⑤的理由链在
  Obs 维计分，此处为 Doc 维声明句）。
- **Doc 格结论：成文。缺口归零。**

### G09 配置契约（T10 EnvSource / T11 ConfigPort）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T10 EnvSource | Cancellation | n-a·C1 | 单键即时读取 | config.rs:91-95 |
| T10 EnvSource | Blocking | n-a·C5 | `var_os` 即时 | trait-audit T10 表 |
| T10 EnvSource | Reentrancy | n-a·C3 | 无回调 | trait-audit T10 表 |
| T10 EnvSource | Ordering | n-a·C4 | 无顺序语义面（单键读取） | trait-audit T10 表 |
| T10 EnvSource | Durability | n-a·C2 | 环境读取无持久化 | trait-audit T10 表 |
| T11 ConfigPort | Cancellation | n-a·C1 | 同步装配调用 | config.rs:258 |
| T11 ConfigPort | Blocking | n-a·C5 | env 覆盖+校验纯计算 | trait-audit T11 表 |
| T11 ConfigPort | Reentrancy | n-a·C3 | `env.get` 替身调用无锁 | trait-audit T11 表 |
| T11 ConfigPort | Durability | n-a·C2 | 装配端口无持久化承诺（文件面归 infra config-json/toml） | trait-audit T11 表 |

- 平台差异：NotUnicode≠Missing（Windows 非 UTF-8 env → 原始 `OsString` 保真 typed，
  禁 lossy U+FFFD，config.rs:47-62、armor 20-24）+ 大小写不归一（Unix 敏感键，
  config.rs:139-154）——平台差异声明义务已由 rustdoc 承担。
- 并发语义：`Send+Sync`+dyn 对象安全测在案；并发 load 语义=装配期一次性调用（`&self`
  可共享 + `dyn EnvSource` 注入形，无共享可变态承诺）；并发 load 专项声明缺=Conc 格
  （S）——归属声明。
- 流式面：无（装配期一次性）。
- **Doc 格结论：成文。缺口归零。**

### G10 可观测字段（类型面：FieldBag / FieldValue）

| 类型 | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| FieldBag/FieldValue | Cancellation | n-a·C1 | 值面无在途操作 | fields.rs:171、114 |
| FieldBag/FieldValue | Durability | n-a·C2 | 纯值袋（无导出/上报/落盘——收窄声明成文） | fields.rs 收窄声明四条 |
| FieldBag/FieldValue | Reentrancy | n-a·C3 | 无回调 | trait-audit 无 trait，类型面声明 |
| FieldBag/FieldValue | Blocking | n-a·C5 | 纯内存；clone=一次原子自增 O(1) | fields.rs:11-15 |

- 平台差异：无（字段名 `&'static str` 零分配，无注册表——tracing 先例）。
- 并发语义：无并发写（`&mut` 独占）+ 共享只读安全（COW `Arc::make_mut`）已成文
  （fields.rs:11-15）；共享副本并发读模型验证缺=Conc 维（M）——归属声明。
- 流式面：值袋快照非流式（收窄声明：无导出/上报/落盘）；三口径对照表（G31/G46）落
  reference.md 归 Obs 格（非 Doc）。
- **Doc 格结论：成文。缺口归零。**

### G11 配置 lint 阶段表（T12 LintStage）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T12 LintStage | Cancellation | n-a·C1 | 阶段同步执行 | lint.rs:207 |
| T12 LintStage | Durability | n-a·C2 | lint 无持久化；键仅进程内有效（禁持久化/跨进程，`TypeId` 跨编译单元不稳定=std 语义） | lint.rs 注册表入口 `C: 'static` 纪律 |

- 平台差异：无（进程内注册表；跨进程 N/A 由「键仅进程内有效」声明承担）。
- 并发语义：快照后锁外执行 + 注册面锁成文（lint.rs:228、551-563）；多类型并发交错
  矩阵缺=Conc 维⑦——归属声明。
- 流式面：无（每拍阶段链同步执行）。
- **Doc 格结论：成文。缺口归零。**

### G12 日志路径契约（T13 LogPathResolver）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T13 LogPathResolver | Cancellation | n-a·C1 | 单次解析 | logpath.rs:22 |
| T13 LogPathResolver | Blocking | n-a·C5 | 纯路径计算 | trait-audit T13 表 |
| T13 LogPathResolver | Reentrancy | n-a·C3 | 无回调 | trait-audit T13 表 |
| T13 LogPathResolver | Ordering | n-a·C4 | 无顺序语义面 | trait-audit T13 表 |
| T13 LogPathResolver | Durability | n-a·C2 | 路径解析无持久化（落盘归 logx FileSink，G40 面） | trait-audit T13 表 |

- 平台差异：不可解析语义由实现自定；默认实现构造期显式 Err 禁静默落 cwd
  （logpath.rs:27-30）——平台分支语义归宿主实现（解析型端口不含 OS 分支词汇）。
- 并发语义：Send+Sync+dyn-safe 测在案（logpath.rs:58-63）；实现方落盘并发语义归 G40
  宿主面——归属声明。
- 流式面：解析型端口（pull），无事件面——「无事件」结构性 N/A（Obs 格⑤转宿主面在
  Obs 维计）；Test 格上限理由（「再高无对象」）成文归属 Test 维（P1 复认项，非 Doc）。
- **Doc 格结论：成文。缺口归零。**

### G13 变更通知（T18 NotifySink / T19 Notify）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T18 NotifySink | Durability | n-a·C2 | **信号非事件流**、无持久化承诺（M1 判据） | notify.rs:1-7 |
| T19 Notify | Durability | n-a·C2 | 版本水位纯内存（M5：跳跃可检出即自愈，不落盘） | notify.rs:96-102 |

- 平台差异：无。
- 并发语义：五窗核对 + #255 补 2 条契约 + 4 确定性测试在案（trait-audit Phase C 全录）；
  并发订阅/退订×投递交错矩阵缺=**Conc 维⑦（P2）**；「O(1) 非阻塞=宿主义务不可检测」
  的违反面测试策略缺=**Res 格（P2）**——两者均为归属声明，非 Doc 缺口。
- 流式面：**流式面 N/A 声明句（本组核心）**：信号非事件流（M1）——同拍合并是特性不是
  缺陷；防丢唤醒靠契约序（先登记后首帧快照）+ 版本水位可检出自愈（M5），非记住历史
  通知（tokio `Notify` 对标差异 a/b/c 成文于 trait-audit Phase C 外部对标节）。
- **Doc 格结论：成文。缺口归零。**

### G14 解析端口（T14 JsonPort / T15 SqlDialectPort / T16 MarkdownPort）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T14 JsonPort | Cancellation/Blocking/Reentrancy/Ordering/Durability | n-a·C1/C5/C3/C4/C2 | 同步解析纯计算；单次调用无顺序面；纯计算无持久化 | trait-audit T14 表 |
| T15 SqlDialectPort | 同上五项 | n-a·同族 | 同步文本生成纯计算 | trait-audit T15 表 |
| T16 MarkdownPort | Cancellation/Blocking/Reentrancy/Durability | n-a·C1/C5/C3/C2 | 同步解析（eager Vec）；Ordering covered（Enter/Exit 严格 LIFO 配对=实现义务） | trait-audit T16 表、parse.rs:231-238 |

- 平台差异：无（词汇自持：JSON 词汇/SQL 标识符引用/MD 事件；注入红线=不提供值拼接
  原语，parse.rs:171-175）。
- 并发语义：纯计算 `&self` 无共享态——并发语义 N/A（dyn-safe 测在案 parse.rs:330-336）。
- 流式面：**流式/增量解析 N/A——形状决策已成文**：Markdown eager Vec（parse.rs:268-272）、
  JSON/SQL 单次调用全量进出；流式解析属实现方扩展形态，端口形状不含。
- **Doc 格结论：成文。缺口归零。**

### G15 池契约（T17 PoolManaged）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T17 PoolManaged | Cancellation | n-a·C1 | resize/metrics 同步；审计关流=票据 Drop（RAII=取消面） | pool.rs:304 |
| T17 PoolManaged | Durability | n-a·C2 | 池管理无持久化 | trait-audit T17 表 |

- 平台差异：无。
- 并发语义：plain `&self` + 票据 RAII 成文；并发订阅替换×投递交错矩阵在实现侧
  （G47）计分——归属声明；Metrics=快照读非原子实时值（已文档化）。
- 流式面：审计流=**容量环非流式订阅**（seq 单调 + 溢出丢弃计数化 + 空洞显式证据）；
  历史回看/订阅重放 N/A（环覆盖即丢弃）——声明在案（pool.rs:318-319）。
- **Doc 格结论：成文。缺口归零。**

### G16 视图契约（T20 ViewMap / T21 IntentMap）

| trait | 契约项 | 态 | 理由 | 锚 |
|---|---|---|---|---|
| T20 ViewMap | Cancellation | n-a·C1 | 纯投影调用 | view.rs:137 |
| T20 ViewMap | Durability | n-a·C2 | 投影纯内存 | trait-audit T20 表 |
| T21 IntentMap | Cancellation/Blocking/Reentrancy/Ordering/Durability | n-a·C1/C5/C3/C4/C2 | 单次纯翻译；无顺序面；纯翻译无持久化 | trait-audit T21 表 |

- 平台差异：无（布局/TLV 字节面跨平台恒定——golden 字节背书在案）。
- 并发语义：`View: Send` + 哨兵 Sync 门槛成文（view.rs:606-608）；读侧无共享态=
  **并发语义 N/A 声明**（读侧一致性测试在 G39 计分——归属声明）。
- 流式面：区域发布=TLV 段全量重写非流式增量；新鲜度判据=区域头 publish-sequence
  （view.rs:511-513）；PayloadTag 分段纪律运行时校验测试缺=Corr/Test 维（S）——归属声明。
- **Doc 格结论：成文。缺口归零。**

## 3. 汇总表（16 格逐格三态）

| 组 | Doc 格缺口（索引原文） | ②之一 N/A 清单 | ②之二 外部示例 | ②之三 本地锚 | Doc 格终态 |
|---|---|---|---|---|---|
| G01 | 缺 N/A 清单 | 成文 §2.G01 | →API 维 §0.1 | 已闭合 §0.2 | **成文·归零** |
| G02 | 缺 N/A 清单 | 成文 §2.G02 | →API 维 | 已闭合 | **成文·归零** |
| G03 | 缺 N/A 清单 | 成文 §2.G03 | →API 维 | 已闭合 | **成文·归零** |
| G04 | 缺 N/A 清单 | 成文 §2.G04 | →API 维 | 已闭合 | **成文·归零** |
| G05 | 缺 N/A 清单 | 成文 §2.G05 | →API 维 | A2 本批补齐 | **成文·归零** |
| G06 | 缺 N/A 清单 | 成文 §2.G06（多进程编排 N/A 归上层） | →API 维 | 已闭合 | **成文·归零** |
| G07 | 缺 N/A 清单 | 成文 §2.G07 | →API 维 | A4 已闭合 | **成文·归零** |
| G08 | 缺 N/A 清单 | 成文 §2.G08（平台语义=armor 已承担） | →API 维 | A3 已闭合 | **成文·归零** |
| G09 | 缺 N/A 清单 | 成文 §2.G09（平台语义已承担） | →API 维 | 已闭合 | **成文·归零** |
| G10 | 缺 N/A 清单 | 成文 §2.G10 | →API 维 | 已闭合 | **成文·归零** |
| G11 | 缺 N/A 清单 | 成文 §2.G11 | →API 维 | 已闭合 | **成文·归零** |
| G12 | 缺 N/A 清单 | 成文 §2.G12 | →API 维 | 已闭合 | **成文·归零** |
| G13 | 缺 N/A 清单 | 成文 §2.G13（流式 N/A 声明句核心组） | →API 维 | 已闭合 | **成文·归零** |
| G14 | 缺 N/A 清单 | 成文 §2.G14（流式 N/A=形状决策已成文） | →API 维 | 已闭合 | **成文·归零** |
| G15 | 缺 N/A 清单 | 成文 §2.G15（容量环非流式） | →API 维 | 已闭合 | **成文·归零** |
| G16 | 缺 N/A 清单 | 成文 §2.G16 | →API 维 | 已闭合 | **成文·归零** |

**pending：0 格。** 全部 16 组 Doc 格的 ② 缺口处置完毕：N/A 清单成文于本台账（§2）、
外部示例显式转 API 维③+CI consumer-sim（§0.1）、本地锚逐条核对闭合/补齐（§0.2）。

## 4. 边界与不改项

- 本台账只覆盖 **Doc 维**；各组 Conc/Res/Obs/Test 格内引用到的缺口（⑦交错矩阵、④锚、
  ⑤观测 NA、①变异、⑨复认）保持原判，仅在其 Doc 声明句中给**归属**，不替代计分。
- 禁碰 src/tests：T04 Driver「框架从不调用」、G06「多进程归上层」等宿主责任语义已
  在 rustdoc 成文，本台账成文与其一致；如未来要在 rustdoc 内镜像本清单，属后续
  rustdoc-only 票（动 src 需另立项）。
- `docs/reference.md` 本批仅两处注记补齐 + 一处指针（见该文件 diff），无结构性改节。

## 5. 复核方式（复核者指引）

1. 逐格复核：任选 §2 组 → 对照 `docs/audit/trait-contract-audit.md` Phase B 同 trait 表
   （理由与锚逐字可对）→ 对照 `seven-dim-gap-index.md` 该组 Doc 行（缺口原文一致）。
2. 计数复核：`grep -c '| n-a |' docs/audit/trait-contract-audit.md`（1-348 行=skeleton 面
   应为 65；全文应为 96）。
3. 锚复核：`grep -n "verify/" docs/reference.md` → :91/:238 应带「本地留存、未入库」。
