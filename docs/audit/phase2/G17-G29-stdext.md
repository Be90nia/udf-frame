# Phase 2 逐组重审：G17–G29（std-ext 域）

- 审计对象：#254 Phase 2，G17–G29 共 13 组（inventory.md:44-56 实际映射，全部 std-ext）。
- 审计日期：2026-12-13；基线 HEAD：`112d916`（main == origin/main）。
- 审计员：AuditB2（独立只读审计；非实现者）。
- 基线文件：inventory.md / scorecard.md（基线表 + 证据落地改分表）/ trait-contract-audit.md（std-ext 公开 trait 仅 2 个：T22 `Sleeper` retry.rs:91、T23 `AsyncSleeper` retry.rs:456，均 G28）/ defects.md。
- 纪律声明：
  - **D-251-1 残面不重开**（契约要求）：cache `Eq`/`V::clone` 锁内为已裁决的 design-tradeoff（#251 否决记录：Arc 化与 `remove`/`pop_lru`「移动出 owned V、不需 `V: Clone`」公开契约冲突，`SyncLruCache` rustdoc「锁内用户代码契约」节 + 模块头「锁边界契约」节如实登记）。本审只验证否决记录与代码/测试一致性，不重提 Arc 化。
  - **#256 两处 INCONCLUSIVE 不当达标证据**：①G18 Eq 边界归因（LLVM 折叠探针，bench256-receipt.md「INCONCLUSIVE ×2」第 1 条）；②pool_depth_matrix 梯度差（G48，不在本切片）。涉及本切片的只有第 ① 处，见 G18 性能矩阵。
  - 分数口径：**现分** = scorecard 当前有效分（基线表行 + 「证据落地后改分」表行的合成）；**目标分** = #254 八维 10/10 门槛。每分附锚。
  - 「浅审覆盖」如实标注：G29 内核实现细节（SettleGate/Shared 状态机逐行）为浅审（读契约面+测试面，未逐行推演堆不变量证明），其余组为全量读码。
- 验证命令：`cargo +1.96.0 test -p udf-std-ext --all-features`（结果见 wave2 回执 phase2-b-receipt.md）。

评分缩写：Corr=Correctness，Conc=Concurrency&lifecycle，Perf=Performance，Res=Resource governance，API=API&composability，Obs=Observability，Test=Test evidence，Doc=Contract&docs。

---

## G17 退避延迟（backoff）

**① 功能边界**：单函数 `backoff_delay(attempt, base, max)`（std-ext/src/backoff.rs:38-40，inventory.md:44）——第 attempt 次重试前的确定性线性退避，饱和乘法防溢出、结果截到 `max`；attempt 从 1 起、0 返 ZERO。只算延迟不做重试循环（编排半归 G28）；sleep 归调用方。消费方 `skeleton_infra::retry`（inventory.md:44）。

**② 关键不变量**：纯算术——零时钟、零随机（禁 jitter，确定性回放要求，backoff.rs:1-3 模块头）、零分配、零宿主回调（issue#202：`embed_event!` 不得在此发事件，模块头 6-10 行 + purity 测试）；`saturating_mul` 恒不 panic。

**③ 调用/状态图**：无状态纯函数。调用方 = std-ext/src/retry.rs 裁决序（次数→可重试→预算）睡前的退避值来源；infra `retry` 域消费。无内部状态、无锁。

**④ 缺陷（逐条分类）**：
- D-251-4（G17/G28 共享条目）：「溢出/饱和边界无专项测试」——**confirmed-fixed**（defects.md:22 翻案 + 代码证据 `u32_max_attempt_saturates_without_panic` backoff.rs:81-90，saturating 到 Duration::MAX）。
- 无 open bug。Perf 无可复现基准：**validation-gap**（非实现缺陷，定性锚 ~3ns/次见 doc backoff.rs:22-24，#256 未覆盖本域）。

**⑤ 设计取舍**：禁 jitter 写死在本件（确定性回放），抖动在编排层（retry `full_jitter`）；零回调纪律（issue#202）由 purity 测试钉死——取舍均有测试护栏，无未声明风险。

**⑥ 建议修改**：无必须项。可选：#256 后续票补一个 `backoff_delay` 微基准臂（进 infra bench 或 std-ext examples），消除 Perf 维 evidence-missing。

**⑦ 测试矩阵**：文件内单测 4 + purity 1（log-embed 面）+ doctest 1：线性序列/`max` 截平/attempt=0/u32::MAX 饱和不 panic（backoff.rs:49-90）；零订阅者调用计数断言（backoff.rs:99-129，注释自证 panic 形式测不出、故用计数——诚实标注）。并发/取消面 N/A（无状态纯函数，由消费方 retry 测）。

**⑧ 性能矩阵**：无可复现基准。doc 定性锚 ~3ns/次（`saturating_mul`+`min`，零分配零时钟，backoff.rs:22-24）；#256 首轮未覆盖（bench256-receipt.md 域矩阵无 G17）。**维持 Perf 4**。

**八维评分（现分 → 目标分，每分附锚）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8 | 10 | 契约+doctest（backoff.rs:26-36）+4 边界单测含饱和；10 需补 attempts 负序/Duration::MAX 入参等全向量（现缺系统性属性面） |
| Conc | 8 | 10 | 无状态纯函数，无并发面（backoff.rs:38-40）；结构性满分面，仅未独立声明「任何线程并发调用安全」一句文档（入 Doc） |
| Perf | 4 | 10 | 无可复现基准（见⑧）；10 需基准+配对（#256 纪律：无配对不得升 10） |
| Res | 8 | 10 | 零分配零资源（纯算术，backoff.rs:39 注释）；分配承诺无计数器实测锚（10 需 alloc 锚测试） |
| API | 8 | 10 | 单函数窄面+类型化入参（backoff.rs:26）；稳定，无破坏面 |
| Obs | 6 | 10 | 零观测为契约且 purity 测试钉死（backoff.rs:95-129）；「零事件」即承诺已验证，可议 6→7（建议项，未拍板） |
| Test | 7 | 10 | 5 测+doctest 全绿（本次 cargo test 验证）；10 需属性/变异面（纯函数折叠风险见 #245 方法论） |
| Doc | 7 | 10 | 模块头+函数 doc 完整（含消费者分工）；示例可编译（doctest 在 CI doc 闸）；10 需「不适用项显式清单」补全（平台差异 N/A 声明句） |

**结论**：实现小而正确，D-251-4 对 G17 的扣分点已被测试覆盖（scorecard 基线行 G17 的扣分理由「溢出/饱和边界无专项测试见 D-251-4」**已过期**——测试在案 backoff.rs:81-90；改分建议留给 PM，本审不改 scorecard）。唯一实质缺口 = Perf 基准缺失（validation-gap）。

---

## G18 缓存（cache）

**① 功能边界**：LRU+TTL 四件套 `LruCache`/`TtlCache`（单线程 `&mut self`）/`SyncLruCache`/`SyncTtlCache`（`&self` 共享面，Mutex 短临界区+原子计数）（cache.rs，inventory.md:45）。容量上界构造期必填（`cap==0` panic fail-fast）；TTL=逐条 expire-after-write + 惰性过期 fail-visible（`expired` 计数）+ `purge_expired` 显式清扫；`len()`=物理条数（含僵尸，如实声明）。

**② 关键不变量**（cache.rs:206-208 `INV_LIVE`）：桶表恒指向 live 槽（键值恒存在且在桶链上）；槽号 u32、`NONE=u32::MAX` 哨兵、`cap<=u32::MAX-1` 构造期断言（cache.rs:427-431）；负载因子 ≤2 重建（cache.rs:583-587）；退休批（`Retired`，cache.rs:296-327）解锁后析构；poison=fail-fast panic 带因（cache.rs:1166-1172），用户析构 panic 不投毒（析构在锁外）。

**③ 调用/状态图**：查询流＝取锁前 FNV-1a 种子化指纹（`hash_with_seed` cache.rs:270-277，用户 `Hash` 在调用方栈上）→ 锁内沿 `h64`/`h_next` 冲突链做全键 `Eq`（`lookup` cache.rs:518-536）→ 命中 `move_to_front`。变更流＝指纹随键传入 → 单临界区直插（`insert_new` cache.rs:598-643，满插先逐 LRU 尾/先清过期再逐尾）→ 解锁 → 退休析构 → embed 事件（issue#203）。TTL：`insert` 两次钟取样均在锁外（issue#101）；读面惰性过期 `expire_if_due`。

**④ 缺陷（逐条分类）**：
- D-251-1：读路径 `Hash`/`Eq` 与 `V::clone` 锁内——**fixed-partial**（scorecard 改分表 88 行）：`Hash` 已移锁外（#251 预哈希索引，探针 6 测钉死 Acquired，cache.rs:1994-2053）；`K::clone` 结构性消失（map 无键副本，`cache_clone_outside_lock.rs:106,136` 钉死）；**残面 = `Eq`/`V::clone` 仍锁内**（design-tradeoff，否决记录 rustdoc cache.rs:96-152「锁边界契约」+ `SyncLruCache`/`SyncTtlCache` 类型 doc——**否决记录与契约一致性验证通过**：记录与探针断言 `WouldBlock`（cache.rs:2062-2070, 2085-2097）逐字一致，未重开）。
- #256 Eq 边界归因 **INCONCLUSIVE**（LLVM 折叠探针）——**validation-gap**（bench 探针设计缺陷，bench256-receipt.md:111 注明需另立票）；**不当达标证据使用**（本审未用它升任何分）。
- 无 open confirmed-bug。

**⑤ 设计取舍**：①`V::clone` 锁内（Arc 化否决，保「remove/pop_lru 移动出 owned V、不需 Clone」契约，rustdoc 显式风险条款：值实现须快/不 panic/不重入）；②全局单 Mutex 起步（ponytail 注 cache.rs:1146-1148，命中率证据出现再分片）；③恶意同指纹键链退化线性（诚实声明，cache.rs:118-120，种子随机化对齐 std HashMap 姿态，非密码学面）；④无后台维护线程（moka v0.12 同向）；⑤惰性 TTL（僵尸占容如实声明）。均文档化，接受理由在案。

**⑥ 建议修改**：#256 Eq 探针折叠问题另立票重做探针（bench256-receipt.md:111 既定方向）；其余无必须项。

**⑦ 测试矩阵**：单线程语义 10 测（tests/cache.rs:20-143：roundtrip/touch/覆盖/peek/contains/peek_mut/淘汰序/remove/cap0 panic/iter 序）；`K::clone` 消除 3 测（cache_clone_outside_lock.rs）；析构锁外+重入不死锁 2 测（cache_drop_outside_lock.rs:137,161）；键 Hash 重入不死锁 2 测（cache_hash_reentrant.rs:112,172——#251 新证据，旧契约下必死锁）；锁边界探针组（cache.rs:1710-2331：Hash 锁外 6、Eq 锁内 2、V::clone 锁内 2、单线程无锁 1、遥测后置 5 含退休析构序变异探针+订阅者重入+panic 边界）；Clock 锁外组（cache.rs:2337-2559：满插多取样 0 锁内、**鉴别力对照测 1**（故意锁内取样探针必须抓到——非空断言）、可重入钟、panic 钟不投毒）。alloc 锚 2 测（tests/alloc_anchors.rs:108,132：sync 面零分配）。判别力抽查：探针带对照/变异锚（时钟锁内必抓、退休先于事件），非空断言纪律达标。

**⑧ 性能矩阵**：#256 新增 `cache_contention_persistent`（criterion/cache_contention_persistent/，verify/2026-12-13-wave2/）：持久池竞争 237µs/1024get；`V::clone` 锁内串行化可见 110ns→382ns/get（t4）；无竞争配对 0.98-1.00（scorecard:88）；**Eq 边界 INCONCLUSIVE 如实（LLVM 折叠，本审不采信为达标证据）**。属首轮基线无 OLD↔NEW 配对 ⇒ 按纪律 Perf 只升 1（4→5，scorecard:88）。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8（基线 7→改 8） | 10 | 语义拍板表+doctest+淘汰序/惰性过期 fail-visible 全测；10 需并发规模不变量断言（长稳态） |
| Conc | 7（6→7） | 10 | 线性化点写明（临界区内判定通过那一刻）；Hash 锁外/Eq/V::clone 锁内探针钉死；析构/时钟/遥测三类锁外面各有测试+对照；10 需并发压力下的线性化序验证（多线程序断言面） |
| Perf | 5（4→5） | 10 | cache_contention_persistent 落点（见⑧）；Eq 归因 INCONCLUSIVE 压住上限；10 需配对基准+Eq 探针修复 |
| Res | 6（5→6） | 10 | 容量上界构造期必填+惰性增长不预分配（cache.rs:432-436 注释实测 7.63MB 坑）；cap 上限断言；10 需峰值内存/回收路径实测锚 |
| API | 7 | 10 | 四件套语义同源、owned 返回契约（引用不可跨锁）明确；`K: Clone` bound 保留声明（移除待破坏性窗口）；semver 闸在 CI（api compat job） |
| Obs | 6 | 10 | embed 事件五类+订阅者三不害（重入/panic/阻塞）测试钉死；事件不带键指纹（Round3 拍板）；hits/evictions/expired 原子读数；10 需事件语义与文档一致性抽查面+热路径开销计量 |
| Test | 8（7→8） | 10 | ~40 测含判别力对照/变异锚；10 需变异测试全量+并发确定性长跑 |
| Doc | 8（7→8） | 10 | 模块级契约节（锁边界/否决记录/拍板表）极完整；10 需消费者侧示例（外部 crate 视角）与平台差异逐条清单 |

**结论**：本波焦点组。D-251-1 处置（fixed-partial+否决记录）与代码、探针、rustdoc 三方一致，**维持裁决不重开**；#256 Eq INCONCLUSIVE 如实压分。实质剩余 = Eq 探针重做（待另立票）+ 并发规模长稳态证据。

---

## G19 时间格式化（clock + rfc3339）

**① 功能边界**：两行为面（clock.rs:1-11）：`format_duration`（humantime 语义去 calendar 单位，day=86400s 固定）；`rfc3339` 子模块 `format_rfc3339`/`format_rfc3339_seconds`/`parse_rfc3339`/`parse_rfc3339_weak`/`TimeParseError`（恒 UTC，strict/weak 双层）。时间源契约（Clock/SystemClock/MockClock）已下沉 skeleton::clock（ADR 0001），本域只做格式化（inventory.md:46）。

**② 关键不变量**：format_duration 纯整数除法分解（无浮点参与，截断不四舍五入，clock.rs:13-16）；RFC3339 走 civil_from_days/days_from_civil（rfc3339.rs:414-437）；weak 层只放宽分数字段（r12 strict/weak tier matrix 钉死）；出界投影 panic fail-closed（r17/s5）；leap second 两层均拒（r10）。

**③ 调用/状态图**：无状态纯函数族。parse = 字节面语法扫描（two_digits/digit_at，rfc3339.rs:383-395）→ offset 换算 → `SystemTime`；format = unix_parts 投影。消费面：诊断时间戳/持久化键形态。

**④ 缺陷（逐条分类）**：无登记缺陷（defects.md 无 G19 条目）。scorecard 基线扣分「大时长/浮点边界证据薄」**部分过期**：Duration::MAX 无溢出测试在案（clock.rs:130-138 `format_duration_max_no_overflow`），浮点面结构性不存在（纯整数路径，doc 明文 clock.rs:14）。Perf 无基准：**validation-gap**。

**⑤ 设计取舍**：去 calendar 单位（year/month=虚构历法，仓判否哲学，clock.rs:10-11 文档化）；恒 UTC 无时区面；weak 解析层与 strict 层差异逐条测试。

**⑥ 建议修改**：可选——`format_duration`/`format_rfc3339` 各补一个吞吐基准臂；humantime 对照已有 r18 测（rfc3339.rs:776），无需 dev-dep 再动。

**⑦ 测试矩阵**：format_duration 5 测（clock.rs:94-142：全零/亚秒链/复合省略/截断不四舍五入/Duration::MAX）；rfc3339 26 测（rfc3339.rs:473-982：epoch 往返/RFC 官例分数秒/负 offset/纪元前/上下界 year0-9999 全纳秒/闰年规则/月日字段域/闰秒拒/offset 矩阵/strict-weak 分层矩阵/offset 越纪元/分数位/语法错误/错误 Display 带行列/出界 panic/humantime 对照/确定性往返 fuzz/字典序性质+同秒例外声明；s 套件字节稳定+截断 Instant 往返+全纪元字典序+纪元边界形态）。跨平台 N/A（纯算法无 IO）。

**⑧ 性能矩阵**：无可复现基准。doc 定性锚 ~87-88ns/次、Duration::MAX 327ns、分配恒 1 次/调用（clock.rs:21-23，本地留存未入库）；#256 未覆盖。**维持 Perf 4**。

**八维评分（现分 → 目标分，每分附锚）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8 | 10 | 26 项 r/s 套件覆盖双解析层全边界+往返 fuzz+字典序性质（rfc3339.rs:473-982）；10 需属性测试常驻（现 fuzz 为固定种子单测形） |
| Conc | 8 | 10 | 无状态纯函数无并发面（clock.rs:36-69 结构） |
| Perf | 4 | 10 | 无基准（见⑧）；#256 纪律：无配对不得升 10 |
| Res | 8 | 10 | 分配恒 1 次（String 本体，clock.rs:22）；10 需 alloc 锚测试（同类先例 paths_alloc.rs） |
| API | 8 | 10 | 双向 API 对称、`TimeParseError` 带行列（rfc3339.rs:21-50）；窄面稳定 |
| Obs | 6 | 10 | 错误携带位置与原因（r16 逐字断言 rfc3339.rs:759）；运行时事件面 N/A |
| Test | 7 | 10 | 31 测全绿（本次 cargo test 验证）；10 需变异/属性全量化 |
| Doc | 7 | 10 | humantime 逐条对表+单位语义表（clock.rs:13-24）；10 需 N/A 清单（平台差异/时区不适用声明） |

**结论**：证据面强（31 测含性质测试），基线扣分理由部分过期；缺口 = Perf 基准 + alloc 锚。

---

## G20 编码（encode）

**① 功能边界**：hex（Base16）/base64/BOM 探测剥除/UTF-16 字节编解码（inventory.md:47）：`hex_encode`/`hex_decode`/`HexCase`/`HexError`（encode.rs:33-133）、`base64_encode`/`base64_decode`/`Base64Alphabet`/`Base64Error`（encode.rs:160-307）、`strip_bom`/`detect_unicode_scheme`/`UnicodeScheme`（encode.rs:440-474）、`encode_utf16_bytes`/`decode_utf16_bytes`/`Utf16Endianness`/`Utf16Error`（encode.rs:487-583）。

**② 关键不变量**：非法字符（含空白/NUL）恒 Err（RFC 4648 §3.3，encode.rs:5-7）；解码默认拒非规范尾位（§3.5，encode.rs:8-10）；pad 形态显式验证 + `len%4==1` 恒非法（encode.rs:11-12）；hex 解码大小写不敏感（§8）、编码两态显式（encode.rs:13-14）；BOM 只剥一层 UTF-8（encode.rs:15-16）；UTF-16 端序显式无默认 + unpaired surrogate 恒 Err（encode.rs:17-18）。

**③ 调用/状态图**：无状态纯函数族，反查表 const 生成（encode.rs:76-83）。消费面：text 域姊妹模块同信任边界哲学。

**④ 缺陷（逐条分类）**：无登记缺陷。基线扣分「BOM/UTF-16 病态输入专项矩阵薄」**基本过期**：BOM 一致/矛盾、奇长、三类孤立代理项（孤立 high/孤立 low/结尾悬置）逐例断言在案（encode.rs:988-1022 ⑳㉑）。Perf 无基准：**validation-gap**。

**⑤ 设计取舍**：拒绝宽容解码（covert channel 显式化，RFC §12）；端序显式无默认静默择一；`us` ASCII（Windows GBK 控制台安全）。均文档化。

**⑥ 建议修改**：可选吞吐基准臂（base64 热路径对标 base64 crate 有定性意义）。

**⑦ 测试矩阵**：~27 测（encode.rs:654-1062）：RFC4648 官方向量（hex/base64）、no-pad 变体、URL-safe 字母表、pad/unpad 双接受、`len%4==1` 拒、malformed padding、非规范尾位拒、字母表错配、空白/NUL、hex/base64 往返+空串、BOM 单层、scheme 前缀嗅探、端序显式、BMP+astral 往返、BOM 一致剥除/矛盾 Err、孤立代理项三类、错误 Display 文案逐字契约（㉒ encode.rs:1024-1062）。

**⑧ 性能矩阵**：无可复现基准；#256 未覆盖。**维持 Perf 4**。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8 | 10 | RFC 向量+病态输入全矩阵+错误语义逐字（encode.rs:654-1062）；10 需随机往返属性面 |
| Conc | 8 | 10 | 无状态纯函数，无并发面 |
| Perf | 4 | 10 | 无基准；纯查表实现，基准易测（低悬果） |
| Res | 8 | 10 | 返回 Vec/String 各 1 次分配面（结构使然）；10 需 alloc 锚 |
| API | 8 | 10 | 显式策略参数化（HexCase/Base64Alphabet/Utf16Endianness）无静默默认；错误类型完备 |
| Obs | 6 | 10 | 错误携带偏移与字节值（`InvalidByte{at,byte}` encode.rs:169）；Display 契约测试钉死；运行时事件面 N/A |
| Test | 7 | 10 | 27 测+doctest 密集（scorecard:31）；10 需属性/变异 |
| Doc | 7 | 10 | 模块头 RFC 条款逐条对表（encode.rs:3-18）；10 需 N/A 清单（流式/增量面不适用声明） |

**结论**：病态输入矩阵实测已厚（基线扣分理由过期）；缺口 = Perf/alloc 锚与属性面。

---

## G21 文件系统（fsx）

**① 功能边界**：受控文件系统子集（inventory.md:48）：`walk`/`Walk`/`WalkError`/`DirEntry`/`Sort`/`SymlinkPolicy`（fsx.rs:97-495）、`copy_tree`/`CopyReport`/`CopyError`（fsx.rs:506-778）、`rm_all`/`RmError`（fsx.rs:779-891）、`temp_dir_in`/`TempDir`/`TempDirError`（fsx.rs:892-1116）；`atomic_write`/`atomic_write_with`/`AtomicWritePolicy`（fsx/atomic.rs:71-103）。消费方：infra config 原子写（tests/config_permissions.rs）、journal 测试临时目录。

**② 关键不变量**：条目类型恒取 `read_dir` 不穿透类型（symlink 即 symlink）；follow 模式全目录身份比对建祖先栈，命中 `WalkError::Loop` 不下钻遍历继续（fsx.rs:14-19）；copy_tree 建目录**之前**比对解析后落点与源根（#108 自嵌套拒绝，fsx.rs:26-29）；temp_dir 命名=前缀+pid+原子序号+挂钟纳秒、独占创建、Unix 0700（fsx.rs:40-45）；错误全路径 fail-visible 禁吞（fsx.rs:23）；原子写=temp+rename，失败保目标+清临时件（tests/fsx.rs:948）。

**③ 调用/状态图**：walk=惰性迭代器（帧栈）；copy=Prepare（校验）→逐项复制（首错即停，Partial 携带已处理计数）；rm=递归删+只读装甲一轮；temp=独占创建→RAII Drop 清理（Drop 清理失败走 stderr 不 panic 不调宿主，fsx.rs:52-53）；atomic_write=临时件→fsync→rename（策略面 AtomicWritePolicy）。

**④ 缺陷（逐条分类）**：
- D-252-2（symlink/TOCTOU 威胁模型未显式化）：**confirmed-fixed**（defects.md:25 翻案；fsx.rs:57-71「威胁模型」节显式化：有承诺=独占创建原语/默认不穿 symlink/自嵌套拒绝；无承诺=check-then-use 固有窗口+句柄打开后权限变化+Windows 大小写折叠；升级路径=openat 类句柄相对 API 暂不引）。测试证据：symlink 拒根/`..` 落点/穿符号链接父目录 3 测（tests/fsx.rs:335,360-423）+unix 权限/权限位测试（tests/fsx.rs:827,1004,1021，unix 臂 CI 绿）。
- Perf 无规模基准：**validation-gap**（七维收窄声明 fsx.rs:66-76 仅有定性锚，采集器 examples/fsx_multidim.rs 报告本地留存未入库）。
- 无 open confirmed-bug。

**⑤ 设计取舍**：check-then-use 不做无竞态沙箱声明（显式化威胁模型，非沙箱）；不引 openat（YAGNI，升级路径写明）；Windows 260 verbatim 透传（零归一，归一面在 G26 paths）；只读删除装甲仅 Windows 面（Unix EACCES 如实上浮）。均文档化+接受理由在案。

**⑥ 建议修改**：可选——把 fsx 七维采集器报告从本地留存升级为 verify/ 落盘（不改码）；规模梯度 100/1k/10k 基准臂进 #256 后续票。

**⑦ 测试矩阵**：45+ 测（tests/fsx.rs）：walk（root 先行/depth/max_depth/min_depth/排序/缺 root 显式错/默认不穿 symlink/follow 下钻/自环/祖先环确定性/>260 verbatim）；copy（平铺+嵌套计数/落点已存在/src 非目录/symlink 根双策略拒/落点在源树内（含 `..`/符号链接父目录）不建目录/部分失败申报计数/symlink 三策略（preserve 重链/悬垂链接 unix/follow 穿文件链接为内容）/follow 环报计数与祖先）；rm（嵌套树/单文件/缺失显式错/只读单文件/树内只读/只读目录不静默 chmod/深只读树）；temp（前缀+独占/Drop 清树/close 报清理失败/unwind 中 Drop 不 abort/清理失败记录并留存/同 pid 并发唯一性/路径形前缀拒/绝对与 verbatim 前缀拒/unix 0700）；atomic（创建读回/覆盖+空/symlinked 目标替换链接本体/失败保目标+清临时/并发同目标 last-wins 不撕裂/unix 权限位/preserve 保持目标 mode）。log-embed 埋点不受订阅者 panic 影响（#207，fsx.rs:55-57）。

**⑧ 性能矩阵**：无可复现入库基准（七维锚本地留存未入库）；#256 未覆盖。**维持 Perf 3**（基线 3 不变）。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 7（6→7） | 10 | 威胁模型显式化+自嵌套/部分失败/错误全上浮全测（D-252-2 翻案，scorecard:89）；10 需跨平台矩阵（unix 臂已 CI，Windows 面靠本机）+故障注入扩展（磁盘满/权限突变） |
| Conc | 7 | 10 | check-then-use 窗口显式声明（fsx.rs:57-71）；同 pid 并发唯一性测试（tests/fsx.rs:756）；TOCTOU 不可消除已如实声明；10 需并发替换竞态的确定性测试（声明项，当前仅声明无测——诚实扣分依据） |
| Perf | 3 | 10 | 仅定性锚未入库；10 需规模/并发/深度梯度基准+配对 |
| Res | 6 | 10 | temp RAII+清理失败记录路径+copy 部分失败计数申报；10 需句柄泄漏/中途 panic 资源回收实测（Drop 不 abort 已测 fsx.rs:696） |
| API | 8 | 10 | builder 形 walk 配置（max_depth/min_depth/sort/symlink_policy）+typed 错误族（WalkError/CopyError/RmError/TempDirError/AtomicWritePolicy）；semver 闸 |
| Obs | 6 | 10 | embed 埋点 walk/copy/tempdir 分级规范（fsx.rs:53-53 段）+panic 边界 #207；10 需事件语义与字段一致性测试面（cache 有先例） |
| Test | 8（7→8） | 10 | 45+ 测含 unix 臂+判别力（预置 symlink 撞名等反例）；10 需变异+故障注入矩阵 |
| Doc | 8（7→8） | 10 | 威胁模型节+逐坑 armor 头注（fsx.rs:1-76）；10 需消费者侧外部 crate 编译示例（consumer-sim 覆盖面核对 fsx） |

**结论**：D-252-2 处置与代码/测试一致；主要剩余 = TOCTOU 竞态仅声明无确定性测试（Conc 升 10 的实质障碍）+ Perf 规模基准未入库。

---

## G22 稳定哈希（hash）

**① 功能边界**：非加密稳定摘要 `stable64`（FNV-1a 64）/`stable64_io`（流式）/'xxh64'（XXH64 spec v0.2.0, seed 0）/`HASH_VERSION=1`（hash.rs:66，inventory.md:49）。核心卖点=跨 crate 版本/平台/工具链**永不变**的输出承诺。

**② 关键不变量**：`HASH_VERSION` 冻结算法集，升级=新函数名禁原地换（hash.rs:21-25 模块头「稳定承诺」）；不经过 std `Hash`/`DefaultHasher`（跨版本不稳坑 #1，hash.rs:28-30）；FNV-1a 先 XOR 后乘（变体漂移有反向断言测试 hash.rs:294）；xxh64 lane 一律小端读（`from_le_bytes`，hash.rs:57-58）；流式字节计数 checked 累加超界显式 Err（hash.rs:51-53）。

**③ 调用/状态图**：无状态纯函数族；stable64_io 消费 `impl Read`（Interrupted 重试、其余传播）。消费面：journal 类持久化键/校验和（以 HASH_VERSION 为升级判断锚）。

**④ 缺陷（逐条分类）**：无登记缺陷。基线扣分「跨版本稳定性回归向量缺失」**可议部分过期**：RFC 9923 官方向量+xxhash 发布值锚测（hash.rs:282-311, 411-425）+`hash_version_pins_algorithm_set`（hash.rs:273）已构成跨版本回归锚（向量来自外部标准，等效 golden file）；严格说缺「仓库内冻结的跨 release 快照文件」，判 **validation-gap（轻）**。Perf 无基准：**validation-gap**。

**⑤ 设计取舍**：不引 xxhash/FNV 三方 crate（~80 行 vs 依赖重量，hash.rs:60-61）；不提供截断/归约 helper（禁 `hash % 2^k` 误用面，hash.rs:37-38）；红线显式（非加密、不承诺抗碰撞，hash.rs:27-28）。均文档化。

**⑥ 建议修改**：可选——低悬果：补 FNV/XXH 吞吐基准臂（定性锚已给出 ~1160-1190 MiB/s / ~17.5 GiB/s，复现为 criterion 即可）。

**⑦ 测试矩阵**：12 测（hash.rs:267-450）：版本钉算法集、RFC 9923 官方向量、FNV-1a 非 FNV-1 变体反向断言、bit0 扩散性质（RFC §1.4 已知弱点钉死防静默「修正」）、流式跨缓冲边界一致、io 字节计数、读错误传播、Interrupted 重试、短读、计数溢出显式 Err、xxh64 发布锚、差分梯子覆盖全分支路径。

**⑧ 性能矩阵**：无可复现基准。doc 定性锚：stable64 ~1160-1190 MiB/s@≥1KiB、16B 热缓存 ~5.5ns；xxh64 ~17.5 GiB/s@64KiB（≥64MiB 回落 DRAM 带宽界，非缺陷）、16B ~4.1ns；零分配（计数分配器 1000 次调用=0 次）（hash.rs 各函数「性能锚」段，本地留存未入库）。#256 未覆盖。**维持 Perf 4**。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8 | 10 | 官方向量+变体反向+分支覆盖梯子（hash.rs:273-450）；10 需长输入属性面（分块任意切分性质已有，随机规模 property 缺） |
| Conc | 8 | 10 | 无状态纯函数；stable64_io 读循环按 std 约定（hash.rs:118-120），无并发面 |
| Perf | 4 | 10 | 无入库基准（见⑧） |
| Res | 8 | 10 | 零分配承诺有计数器实测记录（doc，本地）但无仓内锚测；10 需 alloc 锚测试 |
| API | 8 | 10 | 三函数+版本常量窄面；升级协议（新函数名+版本递增）文档化；稳定承诺即 API 语义 |
| Obs | 6 | 10 | 错误 fail-visible（InvalidInput 显式）；无事件面 N/A |
| Test | 6 | 10 | 12 测强判别力（变体漂移/端序写错必炸）；基线 6 的扣分（跨版本向量）按上文可议升 7；本审不改分，如实记录两读法 |
| Doc | 7 | 10 | 模块头七坑对表+红线+稳定承诺节（hash.rs:1-62）；10 需 N/A 清单（加密面不适用声明已有，可补平台差异句） |

**结论**：小域高完成度；扣分点集中在基准入库与 alloc 锚。Test 维基线 6 与实测证据（12 测+分支梯子）存在张力，建议 PM 复核改分。

---

## G23 ID 生成（id）

**① 功能边界**：进程内单调 id（UUIDv7 形）+ 注册表 + 凭据级 CSPRNG UUIDv4（inventory.md:50）：`Id`/`IdParseError`/`IdGen`/`IdRegistry`/`RegistryFull`/`process_registry`（id.rs:144-389）；`RandomId`/`RngError` 为 `[random]` 门控（getrandom 底座，id.rs:518,595）。

**② 关键不变量**：`IdGen` 同毫秒严格递增（计数器步进，id.rs 测 :109）；钟回拨停滞不回退（fail-visible :143）；计数器/ts 溢出与 pre-epoch 构造 fail-closed（:168,183,195）；注册表按 fingerprint 权威共享（:240-258），bounded 拒绝不驱逐（:274）；`RandomId` RNG 失败 fail-closed 无回退（:461）、无可猜字段（:488）。

**③ 调用/状态图**：IdGen=时间戳+计数器单调轴；IdRegistry=fingerprint→注册项账本（有界/无界两形态）；process_registry=进程级全局单例。消费面：框架内任务/效果身份（间接）。

**④ 缺陷（逐条分类）**：无登记缺陷。基线扣分「RandomId（[random]）无专项测试证据」**已过期**：6 个专项测在案（tests/id.rs:440-536：RFC9562 v4 布局/RNG 失败 fail-closed 无 fallback/1 万连发唯一/凭据 id 无可猜字段/批量单 syscall 路径/Display-FromStr 往返）。Perf 无基准：**validation-gap**。

**⑤ 设计取舍**：UUIDv7 形（时间有序利于索引）+ UUIDv4 CSPRNG 凭据级（两套并存各司其职）；RNG 失败 fail-closed（armor 文档 fail-visible 哲学的熵版）；有界注册表拒绝语义显式（RegistryFull typed）。

**⑥ 建议修改**：可选——吞吐基准臂（IdGen 生成速率、RandomId 批量路径已有 batch_fill 测试可升格为基准）。

**⑦ 测试矩阵**：21+ 测（tests/id.rs）：RFC9562 v7 布局/同毫秒严格递增/跨毫秒按时间序/钟回拨停滞/计数器溢出 fail-closed/pre-epoch fail-closed/ts 溢出 fail-closed/确定性重放/同 fingerprint 权威共享/异 fingerprint 独立/有界注册拒绝不驱逐/无界注册计数/process_registry 可读增长/RFC 连字形式/Display-FromStr 往返/多线程突发唯一 + [random] 面 6 测（上文）。

**⑧ 性能矩阵**：无可复现基准；#256 未覆盖。**维持 Perf 4**。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8 | 10 | 单调性/回拨/溢出/重放全测（tests/id.rs:84-417）；10 需跨重启恢复语义面（进程单例的持久化边界 N/A 声明） |
| Conc | 8 | 10 | 多线程突发唯一性测（:394）；process_registry 并发面测（:314）；10 需并发注册上限压测（有界拒绝并发侧有 :277 concurrent_registrations 在 scheduler……注意此为 G29 测名，id 侧对应 :274 有界拒绝单线程面——并发拒绝压测缺） |
| Perf | 4 | 10 | 无基准（见⑧） |
| Res | 8 | 10 | 有界注册表上界显式；RandomId 批量单 syscall（:512）；10 需内存水位锚 |
| API | 8 | 10 | typed 错误族（IdParseError/RegistryFull/RngError）；`[random]` 门控边界清晰；semver 闸+feature 隔离矩阵（random 单开 CI 步） |
| Obs | 6 | 10 | 无事件面（纯值域 N/A）；错误 Display 契约 |
| Test | 7 | 10 | 21+ 测含并发唯一与 fail-closed 全反例；10 需变异 |
| Doc | 8 | 10 | armor 熵纪律文档（fail-closed 承诺）+两套 id 分工声明；10 需 N/A 清单 |

**结论**：基线 RandomId 扣分理由过期（6 测在案）；剩余 = Perf 基准 + 有界注册并发拒绝压测（Conc 升 10 缺口）。

---

## G24 迭代器扩展（iter）

**① 功能边界**：itertools 语义子集 5 件（inventory.md:51，收窄拍板禁全家桶 iter.rs:33-40）：`zip_longest`/`ZipLongest`/`EitherOrBoth`（iter.rs:87,137,150）、`interleave`/`Interleave`（iter.rs:221,235）、`minmax`/`MinMaxResult`（iter.rs:101,322）、`dedup`/`dedup_by`/`DedupBy`（iter.rs:396,419,434）、`process_results`/`ProcessResults`（iter.rs:560,589）。std 已吸收面（repeat_n/chunk_by）不重造。

**② 关键不变量**：zip_longest 三态显式（std zip 静默截断为存在理由 #1）；interleave 长者尾部如实追加（非短尽即止）；minmax 单遍成对法 3n/2、min 取首现 max 取末现、全等值=MinMax(v,v)；dedup_by 连续去重保首现、谓词序 (previous, candidate)；process_results 首 Err 短路后不再拉底层（iter.rs:42-56 语义锚表）。

**③ 调用/状态图**：惰性适配器链；Fuse 双包装防非 fused 底源复活（坑 #2）；size_hint 公式化（zip_longest=max、interleave=add、DedupBy 永不声称 ExactSize）（坑 #4）。

**④ 缺陷（逐条分类）**：无登记缺陷。Perf 无基准：**validation-gap**（scorecard 自注：纯函数微基准易被 LLVM 折叠，#245 方法论要求 black_box 协议——缺的是带协议的基准，非实现问题）。

**⑤ 设计取舍**：收窄至 5 件（10 件草案砍半，iter.rs:33-63）；interleave_shortest 不收编（对照表声明）；minmax 与 std `cmp::minmax` 邻名区分表（坑 #3 装甲）。均文档化。

**⑥ 建议修改**：可选——black_box 协议微基准（构造后 0 推进/消费 k 推进 k 的惰性契约可顺带计量）。

**⑦ 测试矩阵**：~45 in-file 测（iter.rs:748-1156：三态/交错尾部/复活型底源/size_hint 夹逼/ExactSize 声明条件/连续去重保首现/谓词参数序/首错短路后底层不再拉/全等值分流/构造后零推进）+ tests/iter.rs + examples/iter_multidim.rs（scorecard:35）。消费面 examples 双维验证。

**⑧ 性能矩阵**：无可复现基准；#256 未覆盖。**维持 Perf 4**。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8 | 10 | 语义锚逐件对表 itertools 0.15 源码+全部易漂移语义测试钉死（iter.rs:16-56）；10 需随机迭代器属性面（size_hint 一致性 property） |
| Conc | 8 | 10 | 惰性适配器无共享状态；iter_mut 语义 N/A；无并发面声明可入 Doc |
| Perf | 4 | 10 | 无带 black_box 协议的基准（见⑧） |
| Res | 8 | 10 | 零额外分配面（适配器结构使然）；10 需 alloc 锚 |
| API | 8 | 10 | 5 件窄面+邻名对照表防语义漂移（iter.rs:65-75）；std 邻名撞车全测 |
| Obs | 6 | 10 | 无事件面 N/A；EitherOrBoth/MinMaxResult Debug 全形 |
| Test | 7 | 10 | ~45 测含复活型/夹逼/零推进判别力项；10 需属性+变异 |
| Doc | 7 | 10 | 语义锚表+std 对照表+收窄声明（iter.rs:1-75）；10 需 N/A 清单（shortest 未收编已有，可补并发语义句） |

**结论**：实现/文档/测试三面自洽；缺口 = 带协议基准（Perf 折叠风险是方法论问题非缺测）。

---

## G25 JSON 双模解码（json）

**① 功能边界**：RFC 8259 严格/注释容忍双模 + 输入上限 + 行列位置错误（inventory.md:52，`[json]` feature 门控 serde_json）：`JsonMode`/`JsonParseError`/`MAX_INPUT_BYTES`（64 MiB）/`decode`/`decode_str`/`decode_slice`（json.rs:19-56）。上浮件（P1-9，源自 xray-conf，零 xray 类型判据在案 json.rs:1-3）。

**② 关键不变量**：读满即停绝不无限读、超限报错绝不截断成功（json.rs:9-10，fail-visible）；字符串字面量内注释标记原样保留（json.rs:41-43）；块注释内换行保留、无换行注释换成一个空白（两侧 token 绝不相接，`1/*c*/2` 是两个 token，json.rs:44-46）；未闭合块注释报错带开注行列（json.rs:47）；输出容量取输入长度上界（注释只减不增，json.rs:133-135）。

**③ 调用/状态图**：decode(reader)=限界读取→Strict 走 serde_json 原生/Tolerant 先 strip_json_comments 再解析；错误统一 JsonParseError（serde_json 错误原样提取行列；未闭合注释位置按原始输入自算）。

**④ 缺陷（逐条分类）**：无登记缺陷。基线扣分「借用面生命周期边界测试薄」：decode 返回 owned `serde_json::Value`（无借用输出面），三入口差异在输入形态（reader/str/slice）——扣分理由口径与实现不符（borrowed face 不存在）；判 **不适用（口径澄清）**，如实记录。Perf：serde_json 底座性能不归本仓（scorecard:36 自注）——判 **不适用**。

**⑤ 设计取舍**：注释=词法空白不是删除（对齐 Go infra/conf/json_reader.go 语义，json.rs:1-3,44）；列号按变换后文本计（唯一例外=未闭合注释按原始输入，json.rs:47-49 显式声明）。

**⑥ 建议修改**：scorecard 借用面扣分理由建议改为「输入形态三入口边界」或移除；无代码修改项。

**⑦ 测试矩阵**：13 测（tests/json.rs:16-127 10 测：strict 拒注释/tolerant 双注释/字面量内标记/转义引号/未闭合位置/相邻 token 不合并/块注释换行保留/多字节 verbatim/超限报错不截断/错误行列 + json_strip_bounded.rs:67,79,106 3 测：分配计数器窗口断言/MAX 尺寸双模语义一致/tolerant 剥离分配不超输入上界）。

**⑧ 性能矩阵**：serde_json 底座吞吐不归本仓（scorecard:36）；本域自有面（strip/限界读取）无基准；#256 未覆盖。**维持 Perf 4**。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8 | 10 | 双模/字面量边界/位置语义/超限语义全测（tests/json.rs）；10 需病态 JSON 深矩阵（serde_json 面归底座，本域注释变换面可加属性测试） |
| Conc | 8 | 10 | 无状态纯函数（reader 消费单流），无并发面 |
| Perf | 4 | 10 | 底座不归本仓（不适用面）+自有面无基准；10 需 strip 面基准 |
| Res | 8 | 10 | MAX_INPUT_BYTES 硬上界+读取窗口+strip 输出上界证明（json.rs:133-135）+分配上界测试（json_strip_bounded.rs:106）——资源面证据齐；10 需失败路径分配锚 |
| API | 8 | 10 | 三入口对称+typed 错误+常量上限公开；feature 隔离矩阵（json 单开 CI 步 ci.yml:288-312） |
| Obs | 6 | 10 | 错误带行列（json.rs:30-56）；无事件面 N/A |
| Test | 7 | 10 | 13 测含分配上界判别力测；10 需属性面 |
| Doc | 7 | 10 | 位置约定/容量论证/来源判据在 doc（json.rs:1-56）；10 需 N/A 清单（非 JSONC 全集声明） |

**结论**：两处基线扣分理由口径过期（借用面不存在/底座不归仓）；资源面证据意外地齐（分配上界有测）；缺口 = strip 面基准。

---

## G26 路径工具（paths）

**① 功能边界**：词法规范化/verbatim 剥除/相对化/越界防护/XDG 目录/命名转换（inventory.md:53）：`normalize_lexical`（paths.rs:139）、`simplify`（windows/not(windows) 双定义按一处计，paths.rs:210,223）、`canonicalize_compat`（:242）、`relative_to`/`RelError`（:274,40）、`ensure_inside`/`NotInside`/`CaseStrategy`（:339,94,31）、`home_dir`（:475）、`config_dir`/`cache_dir`/`data_dir`（:548,564,581）。

**② 关键不变量**：零 IO 词法规范化（纯字符串面，`..`/`.` 折叠规则显式）；verbatim `\\?\` 形态剥除（平台双定义已文档化，scorecard:37）；ensure_inside 越界防护带大小写策略参数（CaseStrategy，Windows 折叠面显式化）；XDG 三目录 unset 时从 home 推导（paths_xdg.rs:94）；相对 home 环境注入拒绝（paths_xdg.rs:66）。

**③ 调用/状态图**：纯函数族+环境读取面（home/XDG，env 注入测试隔离）；canonicalize_compat=std canonicalize 平台差补平。消费面：fsx（归一面）、config/journal 路径解析。

**④ 缺陷（逐条分类）**：无登记缺陷。Windows verbatim 双定义=已文档化平台差异（scorecard:37 记为已声明项）；Perf 无基准：**validation-gap**。

**⑤ 设计取舍**：词法/物理两世界分开（normalize_lexical 不碰盘、canonicalize_compat 碰盘显式分名）；Windows 大小写折叠语义由调用方策略选择（CaseStrategy 非内置默认）。

**⑥ 建议修改**：无必须项；可选规模基准（深路径/长路径 normalize）。

**⑦ 测试矩阵**：in-file 30+ 测（paths.rs:695-1068+）+ paths_io.rs 3 测（canonicalize 绝对/非 verbatim、缺失显式 IO 错、**verbatim 基座 containment 端到端 F19**）+ paths_xdg.rs 5 测（env 注入/相对 home 拒绝/XDG 真变量/unset 推导/Windows face None）+ paths_alloc.rs 5 测（**alloc 锚与 doc 逐字一致**：note_event 判别力对照 :51、verbatim 热路径零分配 :134、home/XDG 分配锚 :211,245）+ CI 单线程步（--test-threads=1，ci.yml:158 env 注入隔离）。判别力：alloc 锚自带 note_event「计数器真的看得到分配」对照。

**⑧ 性能矩阵**：无可复现基准；热路径零分配有 alloc 锚测（paths_alloc.rs:134）；#256 未覆盖。**维持 Perf 4**。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8 | 10 | 词法/物理分域+越界矩阵+平台双定义；10 需 Windows verbatim 深矩阵 CI 化（现双定义测试面靠本机） |
| Conc | 8 | 10 | 纯函数+环境读取面（env 注入测试隔离 CI 单线程步）；无共享状态 |
| Perf | 4 | 10 | 无吞吐基准（热路径零分配已证）；10 需基准 |
| Res | 8 | 10 | alloc 锚全测（paths_alloc.rs 全文件）——Res 面证据为 13 组最厚；10 需失败路径锚 |
| API | 8 | 10 | 分域命名清晰（lexical/canonicalize_compat 显式分名）；typed 错误族（RelError/NotInside/CaseStrategy）；semver 闸 |
| Obs | 8 | 10 | 错误携带策略语义（CaseStrategy 面向诊断）；无事件面 N/A（纯函数域）；基线 8 已含 |
| Test | 8 | 10 | 40+ 测三文件+alloc 锚判别力对照；10 需属性（normalize∘simplify 幂等 property 等） |
| Doc | 7 | 10 | 平台双定义文档化+分配承诺 doc 逐字（paths_alloc.rs:96 锚一致）；10 需 N/A 清单 |

**结论**：alloc 锚纪律为 13 组最佳实践样板；缺口 = Windows verbatim CI 化 + 吞吐基准。

---

## G27 限流（ratelimit）

**① 功能边界**：令牌桶 `TokenBucket`（突发预算+恒速回填+Clock 注入）+ `TryAcquireError`/`ExceedsCapacity`（inventory.md:54，ratelimit.rs 公开面）。对标 Guava SmoothBursty 语义面，warmup 不做（YAGNI 拍板，ratelimit.rs:3-4）。

**② 关键不变量**：满桶启动（构造即满 capacity，与 Guava storedPermits=0 差异文档化，ratelimit.rs:6-8）；try_acquire/acquire 共享同一结算内核（判定零漂移，ratelimit.rs:10-11）；acquire 阻塞=锁外睡到再查零自旋（睡粒度下限 1ns，ratelimit.rs:12-14）；acquire(0) 恒成功 no-op；acquire(n>capacity) 立即 `Err(ExceedsCapacity)`；回填=从 `last` 起点乘法重算（单步误差 ≤1ulp 不积累，禁 `tokens +=` 增量漂移，ratelimit.rs:19）；时间只消费单调面（回拨结构性排除，ratelimit.rs:17-18）。

**③ 调用/状态图**：BucketState（余额+上次结算时刻）在 Mutex 内；快路径单临界区（回填+判定+扣减一次完成，线性化点=临界区内回填后判定通过那一刻）；阻塞路径=锁内算缺口→放锁→`Sleeper::sleep`（与读钟同源绑定，超 trait `Clock`，测量与睡眠错配类型层不可表达）→醒来重查循环。

**④ 缺陷（逐条分类）**：
- D-251-5（并发记账/钟回拨/公平性未验证）：**confirmed-fixed**（defects.md:23 翻案）。证据：并发记账守恒压测 `concurrent_refill_consume_conserves_tokens`（tests/ratelimit.rs:104，发放 ≤ capacity+rate×窗长）+ 注入钟回拨确定性测 `clock_sample_regression_never_rewinds_or_overissues`（:149，now<last 零入账、last 不倒退）+ 公平性显式化（多 acquirer 非严格 FIFO、活性保证=缺口单调收敛无永久饥饿、严格 FIFO YAGNI 不做，ratelimit.rs:21-22）。
- Perf 无基准：**validation-gap**。

**⑤ 设计取舍**：不用 Condvar（令牌无归还语义无外部回填源，「到点醒」即主唤醒路径，notify 竞态坑结构性不存在，ratelimit.rs:13-14 注）；满桶启动 vs Guava 债票语义（可预测性优先）；公平性显式不暗示 FIFO。均文档化+逐坑 armor 表（ratelimit.rs:29-43，每坑一测）。

**⑥ 建议修改**：可选——竞争基准臂（多线程 try_acquire/acquire 吞吐+尾延迟；#256 Phase 1 项「G27 补长时间运行/饱和基准」仍开放）。

**⑦ 测试矩阵**：17 测（tests/ratelimit.rs:104-499）+ in-file clock_outside_lock 探针组（ratelimit.rs 尾部：时间样本在 state mutex 之外——注入 Sleeper 不得在锁下执行）：并发守恒/钟回拨回归/非法构造 panic/满桶启动/分数容量整数请求/acquire(0) no-op/超容量立即拒/精确睡到足额（MockClock 虚拟推进零真睡）/try 与 block 同账本/分数回填精确累积/巨步饱和/insufficient 带 available+wait/不可表示 wait 饱和/acquire 饱和 wait 不 panic/重查轮次有界/阻塞不持锁/并发全成功。

**⑧ 性能矩阵**：无可复现基准；#256 未覆盖（#254 Phase 1 明文要求 G27 补基准，仍开放）。**维持 Perf 4**。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8（7→8） | 10 | 记账守恒+回拨+边界全测（D-251-5 翻案，scorecard:90）；10 需浮点极端（rate→0⁺/极大窗长）系统矩阵（部分已有 saturating 面） |
| Conc | 7（6→7） | 10 | 结算内核单临界区+锁外睡眠探针+并发守恒压测；10 需公平性/饥饿的可复现调度测试（现状=活性论证无确定性测） |
| Perf | 4 | 10 | 无基准（#254 Phase 1 既定缺口）；10 需竞争+尾延迟配对基准 |
| Res | 6 | 10 | 容量上界+超容量立即拒+等待轮次有界；10 需 waiter 数上界声明与测（scorecard:38 旧扣分「waiter 有界性未证」——公平性显式化后 waiter 概念弱化为 sleep 循环，上限=线程数，建议 scorecard 口径更新） |
| API | 7 | 10 | try/block 双面+typed 错误（wait 可满足时刻供调用方安排重试）；Sleeper 同源绑定；10 需与 retry/backoff 组合语义示例 |
| Obs | 6 | 10 | embed 埋点两 target 分级（try 拒绝 warn/acquire 分段 debug/成功零事件）+「埋点不参与语义」（issue#205，ratelimit.rs:56-58）；10 需事件与结果一致性测试面（retry 有先例） |
| Test | 8（7→8） | 10 | 17 测+锁外探针组+每坑一测 armor 表；10 需变异+长稳态 |
| Doc | 8（7→8） | 10 | 姿态拍板+对照 Guava 差异表+公平性条款；10 需 N/A 清单 |

**结论**：D-251-5 全项翻案成立；Conc 剩余=公平性可复现测；Perf 为 #254 Phase 1 既定开放项（非本审新发现）。

---

## G28 重试（retry）

**① 功能边界**：同步/异步重试编排（inventory.md:55）：`retry`/`retry_if`（sync，retry.rs:300-345 附近）、`retry_async`/`retry_if_async`（RPITIT 异步）、`RetryPolicy`（次数/退避/预算三闸 Copy）、`RetryError`（Exhausted{attempts,last}/OutOfBudget）、`Sleeper`（T22，retry.rs:91，supertrait Clock）/`AsyncSleeper`（T23，retry.rs:456，RPITIT+Send 零三方）/`JitterFn`/`full_jitter`（默认内建禁关）。退避计算归 G17，本件是编排半。

**② 关键不变量**：政策构造期定死运行期只读、非法值构造期 panic（零退避=忙等风暴拒收，retry.rs 姿态节）；裁决序＝次数→可重试→预算（不为不会发生的重试付出等待）；panic 非 error（原样传播不计次不重试）；预算投影（#251）：「已耗时+即将睡眠 ≥ budget」⇒ 不睡直接停，**op 恒不越过预算 deadline**（旧实现睡过线再跑一轮的修复）；抖动单采样保证投影=实际睡；异步取消安全=sleep 内联 await，外层 future drop 即全停无 spawn 逃逸；幂等假定红线（非幂等操作须自备 ack 路径，文档级承诺）。

**③ 调用/状态图**：同步循环：op→Ok 返回/Err→次数闸→retryable 判定→预算闸→jitter(backoff_delay)→Sleeper::sleep→循环。异步循环同构（op 收 attempt 序号支持按轮换凭据；预算读真实墙钟 Instant——AsyncSleeper 只注入睡眠不含读钟，口径差异显式文档化）。

**④ 缺陷（逐条分类）**：
- D-251-4（G17/G28 共享）：**confirmed-fixed**（defects.md:22）。证据：预算投影修复+`no_attempt_after_budget_deadline`（tests/retry.rs:249）+`async_no_attempt_after_budget_deadline`（:550）双面；两条既有预算时间线测试随新语义更新（budget_stop_reports_exact_elapsed :218）。
- Perf 无基准：**validation-gap**。
- trait 面契约：T22/T23 均在 trait-contract-audit.md:59-60 登记（Send+Sync 经 Clock supertrait / future Send 方法签名钉死），无缺口。

**⑤ 设计取舍**：full_jitter 内建禁关（重试风暴 armor，issue#1-2）；`JitterFn = fn(Duration)->Duration` 非捕获（政策保持 Copy，判定器不装箱）；异步零三方不留 tokio（运行时定时器调用方对接）；模归约显式采纳（偏差上界 d/2^128，拒绝采样不做，retry.rs full_jitter doc）。均文档化。

**⑥ 建议修改**：无必须项。

**⑦ 测试矩阵**：25 测（tests/retry.rs:142-587）：同步时间线确定性/首试零睡眠/耗尽 attempts+last 无尾睡/不可重试立停/判定器分流/预算精确停止/**deadline 后零 attempt**/零预算/退避截平时间线/构造期三拒绝/panic 传播/SystemClock 冒烟/jitter 半开区间/全 Duration 域覆盖/抖动生效/双闸先到先停/last 回灌/同步异步同政策同时间线/异步耗尽 into_last/异步判定器零睡眠/异步 deadline 后零 attempt/异步零预算/**drop 即全停**。MockClock 虚拟推进零真睡全口径。

**⑧ 性能矩阵**：无可复现基准。doc 定性锚：编排税 ~11ns/次、不可重试快路径 ~11ns/次、单次重试 ~25ns/次（retry.rs 姿态节尾部，本地留存未入库）；#256 未覆盖。**维持 Perf 4**。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8（7→8） | 10 | 裁决序/预算投影/耗尽回灌/panic 语义全测（D-251-4 翻案，scorecard:91）；10 需属性面（任意政策参数下的 attempts 上界 property） |
| Conc | 7 | 10 | 双闸强制有界+异步取消安全（drop 全停测）；10 需并发取消×睡眠竞争确定性测（当前取消面为单 future 视角） |
| Perf | 4 | 10 | 定性锚未入库；10 需基准+配对 |
| Res | 7 | 10 | 次数/预算双闸=时间资源上界；零分配快路径（doc）；10 需 alloc 锚（retry_async 首试零分配已有测 alloc_anchors.rs:189——Res 可议升 8） |
| API | 8 | 10 | 同步/异步逐字同语义+attempt 序号面+typed 错误；两 trait 契约在 trait-contract-audit 登记；semver 闸 |
| Obs | 6 | 10 | embed 三 target 分级+「埋点不参与语义」（issue#204：typed 结果先成形/睡眠先落/事件才发，订阅者 panic 吞成计数）；10 需事件-结果一致性测试面 |
| Test | 8（7→8） | 10 | 25 测双面覆盖+取消安全+预算投影判别力；10 需变异 |
| Doc | 7 | 10 | 姿态/armor 表/红线（幂等）/口径差异（异步墙钟）全文档化；10 需 N/A 清单（同步面阻塞语义声明句） |

**结论**：D-251-4 翻案成立且双面测试钉死；剩余 = 并发取消确定性测 + Perf 基准。

---

## G29 定时调度器（scheduler）

**① 功能边界**：同步延迟/周期任务调度（inventory.md:56）：`Scheduler`（after/every/tick/spawn_worker/try_spawn_worker/set_capacity/panic_count，scheduler.rs:417-1030）、`TaskHandle`（RAII 静默 cancel + detach 逃生门，:1031-1119）、`WorkerHandle`（join/Drop 只停单 worker 信标，:1120-1146）、`Closed`/`AdmissionError`（:127,147）。双层形态：确定性内核（MockClock+tick 零真睡）/生产驱动线程（condvar park 到最近 deadline 零自旋）。

**② 关键不变量**：every=锚定周期超载退化固定延迟（重臂锚 prev_deadline+period；超载改锚完成时刻+period，无补发无追帧）；cancel 线性化点=状态原子位 CAS（已出堆检查-执行窗口内取消不可撤，本次照跑，文档化）；close=关闸+清 pending+在途跑完，注册显式 Err(Closed)；回调 panic catch_unwind 摘除+panic_count 留痕、周期任务 panic 后不再重臂；溢出 fail-closed（checked_add）；有界准入（额度随退役恰好一次释放，触顶 typed Full/legacy panic fail-visible）；惰性墓碑+阈值清扫（cancel O(1) 只递增代数；死亡条目到点弹出摘除不递减计数；真实墓碑数过绝对下限+比例阈值才重建堆，重建摘 ≥n/4 ⇒ 摊还 O(4)/摘除不随全寿命注册数增长；扫描纪元锁内发布防归零抹掉）；驱动 park 锚跳过堆顶墓碑。

**③ 调用/状态图**：注册（锁内入堆+分配额度）→驱动/tick 到期点火（锁外执行回调）→终态 DONE/CANCELLED（原子词不可逆）；worker=condvar park→pop 堆顶→执行→重臂/摘除；墓碑清扫在锁内扫堆统计、重建摘除条目移出锁外析构。

**④ 缺陷（逐条分类）**：
- D-251-2（墓碑保留上界与压实未验证）：**confirmed-fixed**（defects.md:20）。证据：摊还上界证明（≤堆 25%+16 下限+突发；重建摘 ≥1/4）+ `mass_cancel_reclaims_everything_in_bounded_work`/`sustained_cancel_churn_keeps_heap_bounded`（tests/scheduler_tombstone_bound.rs:34,75，万级注册/取消）+ `heap_len()` 诊断读数（观察 GC 债）+ `cancelled_far_future_entries_are_reclaimed_before_deadline`（tests/scheduler_bounded_admission.rs:60）。
- D-251-3（timer 漂移/missed-wake/停机重启未验证）：**confirmed-fixed**（defects.md:21）。证据：drift/missed-wake 既有测试钉死复认（every 锚定/超载退化/大步前跳不补发，tests/scheduler.rs:161,191,217）+ 新增 worker 停后重启续跑 `worker_restart_resumes_pending_registrations`（tests/scheduler_worker_restart.rs:32）。
- Perf：#256 `scheduler_depth` 首轮基线（墓碑密度 208/217µs、deadline 分布 179/237µs、空转 tick 40ns，bench256-receipt.md 域表）——**validation-gap（轻）**：无配对，Perf 维持 5 不升。
- **浅审覆盖声明**：内核 SettleGate/Shared 状态机与堆不变量的逐行推演未做（本组 1982 行为最大单文件，时间帽内完成契约面+测试面全量读码）；探针/并发测试的判别力抽查达标（见⑦）。

**⑤ 设计取舍**：无补发（tokio MissedTickBehavior 默认 Burst 连发是坑，D14 gotchas 对表）；不盲设有界默认值（#56 评审拍板保持无界，docs/reference.md §资源上限决定记录）；取消不可撤窗口文档化；句柄 Drop 静默 cancel（不发 tracing 事件——析构不调宿主回调）；多 worker 支持（Drop 单 worker 信标不关闸，#72）。均文档化。

**⑥ 建议修改**：可选——scheduler_depth 配对轮次（#256 后续票补 OLD↔NEW 交替）；长时间运行（24h+）漂移基准（#254 Phase 1 明文项，仍开放）。

**⑦ 测试矩阵**：in-file 11 测（scheduler.rs:1279-1935）+ 外部 5 文件 32 测：scheduler.rs 10 测（一次性精确/零延迟/同 deadline FIFO/时间线序/next_deadline 跟堆 min/周期锚定零漂移/超载退化/大步前跳一次重锚/取消幂等不触发/取消后 fire 返 false）+ bounded_admission 10 测（远期墓碑提前回收/park 重算/N 后 typed Full/one-shot 放额度周期保留/执行中取消恰一次释放/close 释放全部+句柄可见/并发注册不超容/拒绝回调捕获在堆 mutex 外析构/拒绝任务永不触发+legacy 显式败/legacy 触顶 panic）+ handle_lifecycle 9 测（detach 不漏 TaskCell/不漏周期捕获/不取消/drop 即 cancel/单 worker 停不关闸/多 worker 独立/回调内 drop 不死锁/inflight 中 drop 停 worker/显式 join 关闸等待退出）+ tombstone_bound 2 测（万级批量回收有界工作量/持续churn堆有界）+ worker_restart 1 测。log-embed 14 埋点（五 target 分级，全部状态锁外发射）。

**⑧ 性能矩阵**：#256 `scheduler_depth`（criterion/，verify/2026-12-13-wave2/）：墓碑密度两臂 208/217µs、deadline 分布两臂 179/237µs、空转 tick 40ns；首轮基线无配对。doc 定性锚另有（本地留存）。**维持 Perf 5**（scorecard 基线 5）。

**八维评分（现分 → 目标分）**：

| 维度 | 现分 | 目标 | 锚/理由 |
|---|---|---|---|
| Corr | 8（7→8） | 10 | D-251-2/3 双翻案+语义拍板表全测（scorecard:92）；10 需状态机变异测试+长时间漂移实测 |
| Conc | 7（6→7） | 10 | 线性化点/取消窗口/多 worker/重入安全（回调内 after/every/cancel/close 合法，测试钉死）；10 需并发注册×取消×close 的确定性交错矩阵（现有并发注册 1 测，覆盖薄） |
| Perf | 5 | 10 | scheduler_depth 落点（见⑧）；10 需配对+长时间/尾延迟矩阵（#254 Phase 1 既定） |
| Res | 6 | 10 | 墓碑上界摊还证明+准入额度恰一次释放+close 全清；10 需内存水位锚+句柄泄漏矩阵实测（lifecycle 9 测覆盖大半，缺 alloc 侧量化） |
| API | 8 | 10 | 双形态 API+typed 错误族+RAII 句柄语义清晰；semver 闸 |
| Obs | 8（7→8） | 10 | 14 埋点五 target 分级+heap_len() GC 债诊断+panic_count 留痕（D-251-2 翻案部分，scorecard:92）；10 需事件-状态一致性测试面 |
| Test | 8 | 10 | 43+ 测五文件含判别力（拒绝路径/墓碑回收/重启）；10 需变异+并发交错确定性 |
| Doc | 7 | 10 | 姿态节语义拍板表+墓碑机制节+#56 决定记录引用；10 需 N/A 清单+worker 模型平台差异声明 |

**结论**：D-251-2/3 翻案成立且测试/诊断在案；实质剩余 = 并发交错确定性矩阵 + 长时间漂移（#254 Phase 1 既定开放项）+ scheduler_depth 配对。本组浅审覆盖声明如上。

---

## 横切面（13 组汇总）

**基线扣分理由时效性核对（scorecard 基线表 vs 当前 HEAD 实测）**：
| 组 | 基线扣分理由 | 当前状态 |
|---|---|---|
| G17 | 溢出/饱和边界无专项测试见 D-251-4 | **过期**（u32::MAX 饱和测在案 backoff.rs:81-90） |
| G19 | 大时长/浮点边界证据薄 | **部分过期**（Duration::MAX 测在案 clock.rs:130-138；浮点面结构性不存在） |
| G20 | BOM/UTF-16 病态输入专项矩阵薄 | **基本过期**（三类孤立代理项+BOM 矛盾逐例在案 encode.rs:988-1022） |
| G23 | RandomId 无专项测试证据 | **过期**（6 专项测在案 tests/id.rs:440-536） |
| G25 | 借用面生命周期边界测试薄 | **口径不符**（decode 返 owned Value，无借用输出面） |
| G25 | serde_json 底座性能不归本仓 | 成立（保留） |
| G22 | 跨版本稳定性回归向量缺失 | **可议**（官方向量+版本钉测等效 golden；缺仓内冻结快照文件，轻） |

改分建议一律留给 PM（本审不改 scorecard/defects）。

**缺陷台账核对**：本切片登记缺陷共 6 条——5 条 confirmed-fixed 完全翻案（D-251-2/3/4/5、D-252-2）+ 1 条 fixed-partial（D-251-1，残面=已裁决 design-tradeoff）；翻案证据均与代码/测试一致，无「仅在 issue 评论声称而仓库无证据」情形。无新增 confirmed-bug。validation-gap 共 14 条（每组 Perf 一条 + G18 Eq 探针一条）。

**#256 INCONCLUSIVE 纪律执行**：G18 Eq 边界归因未作为任何升分依据（G18 Perf 5 的证据仅为 V::clone 串行化可见+无竞争配对 0.98-1.00）；pool 梯度差不在本切片。

**外部消费者/门禁证据（API 维共用锚）**：semver api-compat job（ci.yml:436-446，cargo-semver-checks vs origin/main）、consumer-sim job（ci.yml:362-411，干净 checkout 三 stage + tokio 树隔离断言）、std-ext feature 隔离矩阵（ci.yml:288-312，json/random/log-embed × check+test+doc）、MSRV locked job。

**13 组唯一公开 trait**：T22 `Sleeper`、T23 `AsyncSleeper`（均 G28）——trait-contract-audit.md 两行登记与代码一致，无未登记公开 trait（G17-G29 其余组均为函数/类型面）。

**TodoW（未达 10 的共因，按影响面排序）**：
1. Perf 维 13 组全部 <10：#256 首轮基线仅覆盖 G18/G29；无配对纪律压住上限（合规行为，非缺陷）。
2. Conc 维升 10 共因：并发交错确定性矩阵（G18 线性化序、G27 公平性、G28 并发取消、G29 交错）。
3. Test 维升 10 共因：变异测试全量（#254 Phase 3 项）。
4. Doc 维升 10 共因：各域 N/A 项显式清单（不适用声明句）。
