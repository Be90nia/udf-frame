//! 通用对象池：[`ObjectPool`]——**有状态**对象的池化件（reset 钩子、有界降级、
//! 分片槽位），消费方「捞出改参数即复用」的主能力在
//! <code>[`Pooled`]::DerefMut</code>（ADR 0010：加解密上下文 / WebSocket 连接
//! 对象——捞出来改参数直接用，用完丢回）。
//!
//! # 借出路径（顺序固定，永不阻塞、永不失败）
//!
//! [`ObjectPool::acquire`] 无超时参数——结构上不存在等待模式：①本线程起始片
//! 有货 → 移出（`reused` +1）；②本片空 → 从 last-hit 提示片起轮转扫其余片
//! （提命中率；起点 = 本线程上次命中/认领/留存的片，线程本地震存，快路径零
//! 共享状态——issue#248 B）；③全池无
//! 宇宙配额回滚后 panic 原样传播，同 `MemoryPool::acquire` 纪律，测试
//! `tests/object_pool.rs::factory_panic_rolls_back_universe_and_pool_stays_usable`
//! 钉死）；④宇宙已满 → **降级直构**（`degraded` +1，`constructed` 同步 +1——
//! 工厂调用口径同源「调用发生即留痕」）：该对象**不入池宇宙**、
//! 归还即释放、永不进 idle（测试
//! `tests/object_pool.rs::degraded_when_universe_full_released_on_return` 钉死）。
//!
//! **`degraded` 与 `constructed` 是两个独立计数，不得混账**：每个降级直构同时
//! 是一次工厂调用（两者各自单调、各自留痕）。**降级对象「不入池宇宙」与正常
//! 对象的宇宙记账是两条路径，不得混账**：宇宙（idle + 正常借出）硬上界
//! [`ObjectPoolTuning::max`]；降级对象在宇宙之外——水位线 `borrowed / max` 可
//! > 1.0（降级如实体现，[`PoolMetrics`] 文档已述该形态合法）。
//!
//! # reset 钩子（可选，单钩子 + 相位枚举）
//!
//! [`ResetPhase::OnReturn`]（默认相，.NET `IResettable` / HikariCP 同位）=
//! 归还时重置；[`ResetPhase::OnAcquire`]（deadpool `recycle` 同位）= 取出时
//! 重置。钩子在**锁外**、**独占借用**下调用。**归还路径的 reset 走
//! `catch_unwind` 兜底**：panic ⇒ 该对象状态不可信 ⇒ 丢弃（不入 idle）+
//! `reset_panicked` +1——**禁 abort**（Drop 期 panic 在 unwind 中会 abort
//! 进程），测试
//! `tests/object_pool.rs::reset_panic_on_return_discards_object_pool_survives`
//! 钉死。**payload 两相位处置不同**：`OnReturn` 相位不传播 payload（Drop 期
//! 无日志设施可用，就地消化、仅 `reset_panicked` 计数留痕）；`OnAcquire` 相位
//! 原样传播（宇宙配额回滚后 resume，不吞），测试
//! `tests/object_pool.rs::reset_on_acquire_panic_propagates_and_pool_stays_consistent`
//! 钉死。**新构造的对象（路径③④）不调 reset**——刚出厂即干净，`OnAcquire`
//! 相位同样跳过（同测试钉死该跳过语义）。注意：**`catch_unwind` 兜底只在非
//! unwind 路径生效**——unwind 路径根本不调 reset（见下节「unwind 感知归还」）。
//!
//! **`dropped_overflow` 与 `reset_panicked` 三因分账**：容量因（idle 满 / 全池
//! 余量零 / resize 裁剪）只进 `dropped_overflow`，钩子因（钩子 panic / 重入检出）
//! 只进 `reset_panicked`——禁用 `dropped_overflow` 反推钩子故障。resize 裁剪同样
//! 走容量因（份额被新 `idle_cap` 挤掉，不是钩子坏）。**钩子因只限 `OnReturn`
//! 相位**（`OnAcquire` 相位钩子 panic 原样 `resume_unwind` 传播给调用方，不计数
//! ——可见性由异常本身提供）。
//!
//! # unwind 感知归还（语义 11，r2d2 #31 防御）
//!
//! [`Pooled`] 的 `Drop` **首查 `std::thread::panicking()`**：panic unwind 路径
//! 中析构的句柄 ⇒ **不调 reset、不回池**，直接销毁对象 + `panic_dropped` +1
//! （正常对象宇宙配额回吐；降级对象仅销毁）+ 不发审计事件（无对应 kind，计数
//! 留痕）——panic 中对象不变量可能已破，回池即污染下一个借出方（r2d2 #31 挂
//! 八年：归还脏连接导致跨请求数据污染/全局锁死，
//! <https://github.com/sfackler/r2d2/issues/31> ；HikariCP 同款防御 = PoolBase
//! 标坏不回池）。测试
//! `tests/object_pool.rs::unwind_return_destroys_object_and_does_not_repool`
//! 钉死。两路径、两计数（`panic_dropped` vs `dropped_overflow`），不得混账
//! （仓库「两个独立计数」口径）。
//!
//! **reset 钩子体内不得 `acquire` 同一池**：归还路径重入 = 无限递归（每层
//! 归还再触发钩子）+ 非重入锁自死锁面——重入被 thread_local 在途标记检出 ⇒
//! **明确 panic**（归还路径 ⇒ 走 catch_unwind 兜底：对象丢弃 +
//! `reset_panicked` 留痕；`OnAcquire` 相位 ⇒ 原样传播），不是静默跳过（测试
//! `tests/object_pool.rs::reset_reentrant_acquire_is_detected_and_discarded`
//! 钉死）。**实现为进程内单标志，无法区分池身份**：钩子体内触发**任何**池的
//! reset 钩子（含跨池嵌套）都会被判为重入 ⇒ 明确 panic。这是**保守语义**
//! （宁可多拦，不放过无限递归面）；若未来需要「跨池合法」，须改为按池身份
//! 判定（thread_local 记在途池地址，仅同地址判重入）——红线只封钩子嵌套，
//! 不是「不许借对象」。
//!
//! **factory 体内不得 `acquire`/`acquire_owned` 同一池**（issue#324）：递归链
//! 会先耗尽 `max` 的正常配额，再经降级路径无限递归（降级分支仍调同一
//! factory）。借出路径在**进入 factory 之前**按活动池身份栈判重入，同池
//! fail-fast（debug 与 release 同判；路径③检查 panic 前先回卷本路径刚认领的
//! 宇宙预留，账面零残留）；跨池工厂组合合法。factory panic 的宇宙预留恰好
//! 回滚一次、`constructed` 保持「调用次数」口径、降级路径不虚构 `alive`。
//!
//! # 释放三路径（内存换性能不会变成泄漏）
//!
//! idle_cap 满 ⇒ 归还即丢弃（`dropped_overflow` +1）；[`ObjectPool::prune_idle`]
//! 显式老化口（宿主按自己节奏调——**池不起后台线程**，不引生命周期暗面）；
//! 池 drop ⇒ 全部 idle 析构 **+ 其认领的字节额度回卷**（`impl Drop`；共享
//! [`ByteBudget`] 下不回卷会让额度在池死后永久不可用）。[`Pooled::detach`] 让对象彻底脱离池
//! 生命周期：最后一个持有者放手即析构（Rust 天然，无额外回收器）。
//!
//! **析构记账的承重假设**（改动此处前先读）：①（issue#35 起退役）析构不再调
//! `weight` 钩子——字节按**入池计量值**（`IdleSlot.weight` 存槽）随件回卷；
//! 「钩子必须是留存对象纯函数」的假设随之撤销：钩子只在归还/插入时对**当前**
//! 状态计量一次，之后释放路径不碰用户代码；②片锁中毒（前持锁者 panic）时按
//! `PoisonError::into_inner` **尽力回卷、不 panic**——析构期数据已不可信，
//! 「拒绝归还」严格更差，且在 unwind 中 panic 会让进程 abort。这是「记账 bug
//! 一律 fail-fast」的**唯一刻意例外**。
//!
//! # 调用方红线（一手依据）
//!
//! 1. **坏对象禁还池**：判定权在调用方（池不知道 `T` 是什么），处置 =
//!    [`Pooled::detach`] 带走不还池——依据 r2d2 `has_broken`
//!    （<https://docs.rs/r2d2/latest/r2d2/trait.ManageConnection.html> ）与
//!    Commons Pool2 `invalidateObject` 动机
//!    （<https://commons.apache.org/proper/commons-pool/apidocs/org/apache/commons/pool2/ObjectPool.html> ）。
//! 2. **池化对象应「等重」**：reset 钩子负责把对象恢复到固定形态（容量归一），
//!    大小悬殊对象混池 = 池毒化 DoS（Go #23199
//!    <https://github.com/golang/go/issues/23199> 、#27735
//!    <https://github.com/golang/go/issues/27735> ）。
//! 3. **unwind 归还语义**：panic 中句柄析构 = 对象销毁不回池（见上节）。
//! 4. **`prune_idle` 尽力而为**：老化回收不构成释放失败信号（Go sync.Pool 官方口径 <https://raw.githubusercontent.com/golang/go/master/src/sync/pool.go>
//!    ）。
//!
//! # 结构性防住的坑（机制自带）
//!
//! 在借对象被池回收（借出 = 值移出槽，池物理不持引用）；重复归还 / stale
//! handle（消费式句柄——`detach`/`Drop` 吃掉 `self`）；池先于句柄死
//! （`Pooled<'p, T>` 借用池，编译期保证）；resize/prune 碰到在借对象（idle 槽
//! 扫描物理看不见在借件）；跨线程归还跨片堆积（归还回借出时的片，无跨片队列）。
//!
//! # 与 memgov::PoolGuard 的关系 / 跨 'static 边界 / 尺寸分档
//!
//! [`Pooled`] 与 `memgov::PoolGuard` 是**两个独立守卫类型，非模式变体**：
//! `Pooled` = 对象所有权移交式借用（`DerefMut` 改参数即复用、Drop RAII 归还、
//! `detach` 永久移交）——「对象本身交给任务」即 `Pooled` 形状，无需
//! 提交`；`PoolGuard` = 缓冲借用（`acquire` 超时失败语义）。跨
//! `'static` 边界（任务闭包/线程）：`Pooled<'p, T>` 借用池非 `'static`，带不
//! 进 `'static` 闭包——两条出口：**① [`ObjectPool::acquire_owned`]**（池以
//! `Arc` 持有 ⇒ 句柄自带一份强引用，`Drop` 照常归还，代价 = 每轮一次 `Arc`
//! 增删，见 [`Owned`]；`Bytes::from_owner` 的所有者、`tokio::spawn` 闭包这类
//! 「归还点是任意线程引用计数归零」的位置要的就是它）；**②
//! [`Pooled::detach`]**（永久移交：对象脱离池生命周期，任务自持，零额外成本但
//! 不再复用）。「尺寸分档」不在本件：通用池单类型；分档 = 按档多实例或组合层
//! 后续件（红线 2「池化对象等重、reset 负责容量归一」已覆盖分档动机）。
//!
//! # 按值插入（`insert`）
//!
//! [`ObjectPool::insert`] 是「按值归还」的第三个口子：对象**不必由本池工厂
//! 构造**，外部按值塞回 idle 供后续 `acquire` 复用（缓冲池 `put(Vec<u8>)` 这类
//! 形态）。契约与归还路径**逐条同口径**：`OnReturn` 相位 reset 先跑（锁外、
//! 独占借用；钩子 panic ⇒ 丢弃 + `reset_panicked`）——**必须跑**，否则外部异形/
//! 脏对象直接投给下一个借出方（池毒化，红线 2）；入槽同时认领宇宙 `alive`
//! （`max` 上界因此对插入件同样成立），**不动 `borrowed`**（从未借出）；无空位
//! ⇒ 对象交回调用方 + `dropped_overflow` + `audit OverflowDropped`（容量因）；
//! 成功入槽发 `audit Returned`（与归还件同一事件流——`PoolAuditKind` 契约词汇
//! 零改动，插入与归还共用「留存入闲槽」语义）。
//! 与 `Pooled::drop` 的唯一差别 = **容量不满足时把对象交回调用方**（归还路径
//! 只能就地丢弃——对象已在句柄里）。
//!
//! # 分片与亲和
//!
//! 分片数构造期自适应 `clamp(idle_cap, 1, 8)`（不设旋钮，同 `MemoryPool`
//! 「内部自适应不设旋钮」先例；[`ObjectPool::resize`] **不改分片数**——分片数
//! 变更 = 槽位重分布，复杂度不值）。
//!
//! **线程亲和片**：同一 (线程, 池) **稳定领一个片号**（`AFFINITY` 表；首个
//! 领号者拿 0 号 ⇒ 单线程用法与旧游标起点一致、行为确定性不随线程调度漂移）。
//! **亲和表按池地址分槽**（`AFFINITY_SLOTS` 个）——同一线程同时用多个池
//! （加解密 ctx 池 + 连接池是 ADR 背景里的真实宿主形态）时各自稳定、互不覆盖；
//! 单槽实现会让线程每次换池都重新领号，亲和等于失效。
//!
//! **扫片起点 = last-hit 提示**（issue#248 B）：借出扫片与宇宙认领的起点不是
//! 亲和片而是 `SCAN_HINT` 表里本线程对该池「上次命中 / 认领 / 留存」的片
//! （无记录回退亲和片）。偏斜负载下热线程的对象常驻在非亲和片（hold 超过片
//! 份额时的跨片认领与迁移），从提示片起扫把「取回自己刚放下的件」从全片环扫
//! 缩到 1 锁命中；提示只在慢路径写（跨片命中 / 认领成功 / 迁移留存），借还
//! 快路径零 TLS 写、零共享状态、零原子。**公平性/饿死语义**：扫片无论起点都
//! 全片环扫不跳片 ⇒ 任一片的闲置件任何线程最终可见，无饿死；池不承诺「对象
//! 迁到借用方亲和片」（对象留在留存片，扫到即得——跨片对象转移 = 每借还多两
//! 次片锁，被「先懂再干」口径否决）。提示陈旧（池地址复用误认同 `AFFINITY`）
//! 最坏只是起点偏移，正确性与上界不依赖它。
//! **归还优先回 home 片**（借出时的片，LIFO 热件常驻热缓存）；**home 满时
//! 迁入有余量的片**（`alive` 随迁、先迁入再退 home ⇒ 账面守恒且永不低估），
//! **迁片只发生在归还且 home 片 idle 满这一种情形**。
//!
//! **游标不做每 op 轮转**：每 op 换片会让每片数据每 op 在不同核间往返（跨核行
//! 迁移），实测把 8 线程扩展比压到 ~1.1x；亲和后各片数据常驻本核
//! （`examples/object_pool_multidim.rs` dim4：0.51x → 4.6x）。
//!
//! **记账下沉进分片**：每片自带 `borrowed` / `alive` / `reused` 普通 `usize`
//! （本片 idle 数即槽位数），且每片独占一条 cache line（`Shard` 的
//! `#[repr(align(64))]`）——借还热路径只在片锁内读写，无跨线程原子 RMW、无相邻
//! 片伪共享。`max` / `idle_cap` **按片均分**（余数补给前几片；各片之和恰等于
//! 配置值 ⇒ 「总和 ≤ 配置值」硬上界不变）；**配额一律在目标片锁内读**——
//! [`ObjectPool::resize`] 先 `store` 新值、再逐片加锁裁剪，于是归还的配额裁决
//! 要么读到新值、要么其 push 被紧随其后的裁剪覆盖（锁外的陈旧快照没有这条收敛
//! 路径，缩容并发归还时能把 idle 永久顶在新上界之外）；`metrics()` 逐片取锁求和
//! （O(shards)，非热路径）。`degraded` / `constructed` / `pruned` /
//! `panic_dropped` / `reset_panicked` / `dropped_overflow` 仍是**全局原子**：全在
//! 低频面（新建 / 降级 / 老化 / 拒绝 / 钩子故障），`constructed` 只在 miss 路径
//! 打一次、不是每借还热路径，
//! 下沉要额外取一次片锁（收益 0、成本为正），故按原状保留。
//!
//! # 为什么放独立文件
//!
//! `pool.rs` 已超单文件 800 行上限，且本件与 `PoolBase` 组合件是两个独立
//! 生命周期：本件自带槽位存储与 reset 钩子，**不借 `PoolBase` 的单锁账本**——
//! 记账走**片内计数**（与槽位同一把片锁内完成，无第三套同步面；全局记账锁会
//! 重新制造热点）；审计环经 `crate::pool::PoolAuditSink` 共用（公共逻辑写一
//! 次，`PoolBase` 公开面与行为零变化）；入口校验复用 `crate::pool::validate`
//! 同源（禁复制第二套规则）。
//!
//! # 字节配额（缺口：件数上界 ≠ 内存上界）
//!
//! `max` / `idle_cap` 纯按件数；件大小可差几个数量级（8KB 缓冲 vs 1MB+ TLS
//! 连接），件数上界不等于内存上界。[`ByteBudget`] 是**进程级共享字节预算
//! 仲裁器**（多池共用一个上限的原语，`Arc<ByteBudget>` 传入多池即共享）。
//! 池侧两条构造路（[`ObjectPool::with_byte_quota`] 池私有 /
//! [`ObjectPool::with_shared_byte_quota`] 多池共享）均要求**成对给出**
//! 字节预算与单件计量钩子 `weight(&T) -> usize`（计量钩子缺位 = 无从记账，
//! 单边给出构造期 panic）。归还/插入路径**在片锁内**向预算认领单件字节
//! （`try_take` 原子 check+act，无竞态窗），超预算即丢弃 + `dropped_overflow`
//! （容量因，与件数溢出同一计数——字节超限也是容量因）；借出/prune/resize
//! 裁剪对称回卷。字节上界**构造期定死**（同 reset 钩子先例，不进
//! [`ObjectPoolTuning`]——resize 调件数面，不动安全字节上界）。**计量只在入池
//! 时做一次**（issue#35）：weight 钩子在归还/插入路径（片锁外）调用一次，值随
//! 槽存档；借出/prune/resize/池析构的回卷一律用存储值，**不再对已记账对象调
//! 用户代码**（钩子在移出后 panic 曾让字节永久漏记 + 计数悬挂）。**weight 钩子
//! 体内仍不得 acquire/insert 同一池**（重入 = 递归面——插入路径会再次触发计量）。
//! 该红线**按池身份**判定（issue#117，升级于 issue#324）：weight 钩子执行窗以
//! per-thread **活动池身份栈**维护（RAII，panic unwind 逐层弹出），调用用户
//! 钩子**之前**先查本池是否已在栈中——同池递归（含锁前递归面：钩子内同池
//! `insert` / 归还会在任何片锁之前再次触发计量）与间接 A→B→A（旧单值槽会被
//! 内层身份覆盖）都在 **debug 与 release 同判 fail-fast**（检查只在入池慢路径，
//! 快路径零开销）；钩子内访问**另一个池**的 `acquire` / `metrics` / `insert`
//! 是合法组合。片锁取锁点的检查保留为第二道边界（仅 debug，拦钩子体内取本池
//! 片锁的读路径如 `metrics`）。
//!
//! **分层变体（ADR 0013）**：[`ObjectPool::with_tiered_byte_quota`] /
//! [`ObjectPool::with_shared_tiered_byte_quota`] 把 [`ByteBudget`] 的
//! 「先到先得」换成「静态保底 + 共享弹性」——多池共享同一
//! `Arc<TieredByteBudget>`，各池绑定自己的 participant 认领保底配额（每类池
//! = 一类资源上下文）。判定点 / 拒收计数 / 回卷纪律与 `ByteBudget` 路径逐条
//! 同口径，差异只有两处：认领记账带来源（[`crate::tiered_budget::ClaimSource`]
//! 随槽存档、按槽回卷）与构造期 participant 越界 fail-fast。借出命中热路径
//! 不做预算判定（同 `ByteBudget` 铁律）；无预算池路径零新增开销。
//!
//! **多 participant 池（Path B）**：[`ObjectPool::with_tiered_byte_budget_multi`]
//! 在同一物理池内按租约（[`ObjectPool::acquire_for`] / [`ObjectPool::insert_for`]）
//! 显式选择 participant——idle 槽按 `(participant, 来源, weight)` 三元组记账，
//! 借出按槽精确回卷、归还按租约 participant 重认领（失败 = 丢弃 +
//! `dropped_overflow`，不借他人 reserve 名义入池）；兼容单 participant 构造路
//! 签名与行为零变化（错 participant 的 `_for` 入口 fail-fast 拒收）。
//!
//! # 强制清零（缺口：reset 钩子可选，忘配 = 明文驻留）
//!
//! [`ObjectPool::with_zeroing_reset`] 是「含明文/密钥对象」的**指定构造路**：
//! 等价 `with_reset(.., zero, ResetPhase::OnReturn)` 的命名变体，把「归还必
//! 清零」的意图抬到代码审查点可见——review 看到 `new`/`with_reset` 即知无清零
//! 语义。不把清零默认化（会破坏既有「容量归一」语义 + 多一次 memset）；
//! 泛型 `T` 无统一「清零」概念，清零动作由调用方给（缓冲类只许清已写入区，
//! 禁整块清零——bd hdugl 实测 64KiB 整块清零 190.8µs vs 已写区 300ns）。
//!
//! # 自动老化（缺口：prune_idle 无调用点 = 永不老化）
//!
//! [`ObjectPool::prune_idle_with_clock`] 接 udf [`Clock`]
//! 契约（测试注入 [`MockClock`](skeleton::clock::MockClock) 确定性推进；
//! 生产传 `SystemClock`）；**宿主用既有托管口起低频老化任务**（xray-frame
//! `spawn_idle_pruner`：FxScope 托管 + 周期 prune），**池不起后台线程**
//! 纪律不变（udf 只提供同步老化口，任务生命周期归宿主托管口）。
//!
//! # 测试锚
//!
//! 语义契约逐条钉死于 `tests/object_pool.rs`（管理面基座已在
//! `tests/pool_base.rs` 逐件覆盖，本件只测特化面）；端到端演示见
//! `examples/object_pool_multidim.rs`。
//!
//! feature `pool`（纯 std + 契约词汇，零三方增量）；由 lib.rs 以
//! `#[cfg(feature = "pool")] pub mod objpool;` 接线，crate 根 re-export
//! `ObjectPool` / `Pooled` / `Owned` / `ResetPhase` / `ObjectPoolTuning` /
//! `ObjectPoolMetrics` / `ByteBudget` 七件（照 `PoolBase`/`PooledThreadPool`
//! 的 pool 域根导出惯例）。

use std::{
    borrow::Borrow,
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    thread_local,
    time::{Duration, Instant},
};

use skeleton::{
    clock::Clock,
    pool::{
        PoolAuditEvent, PoolAuditKind, PoolAuditTicket, PoolManaged, PoolMetrics, PoolResizeError,
    },
};

use crate::pool::{AUDIT_RING_DEFAULT_CAP, PoolAuditSink, validate};
use crate::tiered_budget::{ClaimSource, TierSpec, TieredByteBudget};

// 术语表：**池宇宙** = idle 槽 + 正常借出数（硬上界 `max`）；**降级对象**在
// 宇宙之外。下文所有「宇宙」均指此口径。

/// reset 钩子相位：归还时重置（默认）/ 取出时重置。
///
/// 外部实践无统一答案（Commons Pool2 = 双端 passivate/activate 分离；
/// .NET/HikariCP = 归还时；deadpool = 取出时）→ 本件以相位枚举同时覆盖两端
/// 形态，调用方按场景选：reset 成本 ≪ 构造成本时才值得配钩子，否则优先不配。
///
/// **钩子体内不得 `acquire` 同一池**（归还路径重入 = 无限递归面）——重入被
/// 检出 ⇒ 明确 panic（归还路径 ⇒ 对象丢弃 + `reset_panicked` 留痕；本相位
/// 取出路径 ⇒ 原样传播），不是静默跳过；**跨池嵌套同样被拦**（单标志无法区分
/// 池身份，见模块文档「重入」节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetPhase {
    /// 归还时重置（默认相）：归还路径先在锁外调钩子、再判保留。
    OnReturn,
    /// 取出时重置：仅对**复用件**调用——新构造对象跳过（刚出厂即干净）。
    OnAcquire,
}

/// 运行时调参形状：池深 + 空闲槽上限（与 `memgov::MemoryTuning` 同形但语义
/// 自持——各池特化，同 `pool::ThreadPoolTuning` 先例）。
///
/// 非法组合（`max == 0` / `idle_cap == 0` / `idle_cap > max`）构造期 panic、
/// [`ObjectPool::resize`] 显式 `Err`——与 `PoolBase` 同一套规则（`validate`
/// 同源复用，禁复制第二套）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectPoolTuning {
    /// 池深：池宇宙（idle + 正常借出）总量上限，**按片均分**（余数补给前几片，
    /// 各片之和恰等于本值 ⇒ 总量硬上界不变）。降级直构不受此限——降级对象在
    /// 宇宙之外（ADR 0010：保留量硬顶、分配量由并发决定）。
    pub max: usize,
    /// 空闲槽上限（归还留存判据）：常驻保留量硬顶、**按片均分**（总和 ≤ 本值），
    /// 内存换性能不会变成 OOM。
    pub idle_cap: usize,
}

/// 指标快照：共享核心形 + 本件特有读数。经 [`Borrow`] 可达 [`PoolMetrics`]。
///
/// **`degraded` 与 `constructed` 是两个独立计数，不得混账**（口径见模块文档
/// 「借出路径」节）。
///
/// **`reset_panicked` 与 `core.dropped_overflow` 三因分账**：前者只数 reset 钩子
/// 因（钩子 panic / 重入检出，**仅 `OnReturn` 相位**——`OnAcquire` 相位原样
/// 传播不计数），后者只数容量因（idle 满 / 全池余量零 / resize 裁剪）。禁用
/// `dropped_overflow` 反推钩子故障（口径见 [`Self::reset_panicked`]）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObjectPoolMetrics {
    /// 共享核心读数（max/idle/borrowed/dropped_overflow/watermark）。
    ///
    /// **`borrowed` 含降级借出**（降级直构在宇宙之外，但仍借出给调用方），故
    /// `idle + borrowed <= max` **不成立**——`max` 只约束宇宙部分（idle + 正常
    /// 借出）；要拿「宇宙内借出数」请用 `borrowed - 降级在借数`，本件不单列该
    /// 读数（降级件「归还即释放、永不进 idle」，长期稳态下 ≈ `degraded` 的未归还
    /// 部分）。水位线 `borrowed / max` 同理可 > 1.0（形态合法，读数如实）。
    pub core: PoolMetrics,
    /// 降级直构次数（池宇宙已满时）。
    pub degraded: u64,
    /// 命中复用次数（从 idle 槽移出；分片计数求和）——**= idle 槽移出次数**，
    /// 含随后被 reset panic 销毁者（移出即计入，销毁与否归 `reset_panicked`）。
    pub reused: u64,
    /// 工厂调用总次数（含降级直构——调用发生即留痕，工厂 panic 时本计数已 +1）。
    pub constructed: u64,
    /// prune_idle 释放数。
    pub pruned: u64,
    /// reset 钩子因导致的对象销毁数（`OnReturn` 相位钩子 panic 或重入检出 ⇒ 对象
    /// 状态不可信、丢弃不入 idle）。**与 `dropped_overflow`（容量因）是两个独立
    /// 计数，不得混账**——容量因（idle 满 / 全池余量零 / resize 裁剪）只进
    /// `dropped_overflow`，钩子因只进本计数。审计事件无对应 kind ⇒ 不发事件（契约
    /// 词汇零改动），计数即留痕。
    pub reset_panicked: u64,
    /// unwind 中归还而销毁的对象数（panic 路径归还——对象不变量可能已破，禁
    /// reset 禁回池；与 `dropped_overflow` 是两个独立计数，不得混账）。
    pub panic_dropped: u64,
    /// 常驻 idle 字节合计（字节配额池：预算已认领部分；未启用恒 0）。**共享
    /// 预算池（`with_shared_byte_quota`）的读数 = 共享 [`ByteBudget`] 的全局
    /// held（含其他池的认领）**——字节记账单一账本（共享件一处），池内不双记。
    /// **分层预算池（`with_tiered_byte_quota`）同理读全局三账本合计 `held`**
    /// （含其他参与者认领、elastic 在内）——公开观测面没有按池拆分的含
    /// elastic 精确 idle 字节：按池归因只有参与者 reserve 子账
    /// [`TieredByteBudget::reserved_held`]`(participant)` 加预算**全局总账**
    /// `held()`（即本字段口径）。
    ///
    /// **共享预算下本字段不构成按池归因**（issue#20）：多池共用一份
    /// `Arc<ByteBudget>` 时只能全局看总数（[`ByteBudget::held`] /
    /// [`ByteBudget::available`]），无法分辨哪个池占了多少。需要按池归因的
    /// 部署用 [`ObjectPool::with_byte_quota`]（池私有预算）或每池各自一份
    /// `ByteBudget`——本件刻意不引入「池侧第二账本」（双记会漂移，且漂移
    /// 只能在生产撞见，运维面无法区分真占用与记账误差）。
    pub idle_bytes: usize,
    /// 池字节预算（构造期定死；未启用恒 0；tiered 预算池 = 全局 `total()`）。
    pub byte_budget: usize,
}
/// 单片配额快照（诊断面）：per-shard quota 行为的可观测出口（issue#248 B
/// 「intentional and observable」）。`idle_cap_share` / `max_share` 是本片当前
/// 生效的配额份额（[`share`] 同式，取锁前快照）；`idle` / `borrowed` / `alive`
/// 是片锁内真值。快照语义 = 逐片观测（各片取锁时刻可以不同），与池域
/// metrics 的快照口径一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub struct ShardQuotaSnapshot {
    /// 本片 idle 槽数。
    pub idle: usize,
    /// 本片借出数。
    pub borrowed: usize,
    /// 本片宇宙存活数（idle + 正常借出）。
    pub alive: usize,
    /// 本片 idle 留存份额（`share(idle_cap, shards, idx)`）。
    pub idle_cap_share: usize,
    /// 本片宇宙配额份额（`share(max, shards, idx)`）。
    pub max_share: usize,
}

impl Borrow<PoolMetrics> for ObjectPoolMetrics {
    fn borrow(&self) -> &PoolMetrics {
        &self.core
    }
}

/// reset 钩子形状收口（`type_complexity` 抑制 + 单点定义，同 `pool::AuditCallback`
/// 先例）：`Fn(&mut T)` 在锁外、独占借用下调用。
type ResetHook<T> = Box<dyn Fn(&mut T) + Send + Sync>;

/// 单件字节计量钩子：`Fn(&T) -> usize`——调用点仅**入池计量**（归还/插入路径、
/// 片锁外；issue#35 起一次计量随 `IdleSlot` 存槽，释放路径不再调用）。
///
/// **重入契约按池身份判定**（issue#117，升级于 issue#324）：钩子体内不得
/// acquire/insert **同一池**（重入 = 递归面——插入路径会再次触发计量）。执行窗
/// 以 per-thread 活动池身份栈维护：调用用户钩子**之前**查本池是否已在栈中，
/// 同池递归与间接 A→B→A 都 fail-fast panic（**debug 与 release 同判**——检查
/// 只在入池慢路径；panic unwind 逐层弹出恢复，不留脏身份）。**跨池组合合法**：
/// 钩子内调用另一个池的 `acquire` / `metrics` / `insert` 不被拦。片锁取锁点的
/// 检查保留为第二道边界（仅 debug）。
///
/// 返回值按**对象当前真实驻留字节**计（`Vec` 类 = `capacity()`，不是 `size_of`）。
type WeightHook<T> = Box<dyn Fn(&T) -> usize + Send + Sync>;

/// 进程级共享字节预算仲裁器：多池共用一个内存上限的原语（bd jovl4 缺口 1）。
///
/// **共享形态** = 同一份 `Arc<ByteBudget>` 传给多个池——各池的归还/插入在
/// `try_take` 上竞争同一份余额，谁先认领谁占用，超预算方丢弃（`dropped_overflow`
/// 容量因）。**记账 fail-fast**：`give_back` 下溢 = 记账 bug，panic（同片内
/// `take` 纪律——计数错账禁静默钳位）。
///
/// **为什么是单字原子而不是互斥量**：本预算被多个池、多个线程共享，每次借还
/// 都要过它——互斥量在 4 线程下把预算路径从 ~103 ns 拖到 ~2 µs（19-25x，
/// bd d5i 实测），是对象池里最后一个跨线程单锁点。`held` 是 `AtomicUsize`，
/// 搭配 CAS 循环：没有内核等待，`give_back` 的下溢判定仍在写盘前完成（不静默
/// 钳位）。换后同口径实测：单线程 89-91 ns（原 103-105），4 线程 0.96-1.02 µs
/// （原 1.95-2.16 µs）。**剩余 4 线程成本仍在账本（作为整体），但不在其形态选择**：
/// A/B 差分（同池同线程，唯一差异账本开/关）实测 1003 ns vs 102 ns ⇒ 约 900 ns
/// 由「存在一份共享账本」这一事实本身贡献，而非 `Mutex`/CAS/分片的形态差异
/// （争用下 take+give 一对 32-107 ns、真分片仍 696 ns——换形态都救不了）。
/// 另注：**「4 线程 / 单线程」的倍数在此是伪指标**——分母（无预算臂）跨 run 在
/// 84-418 ns 之间跳动，比值随之在 3.2x-10.8x 波动；绝对值才可比。判别手段：
/// 同 run 内跑同码 dup 臂（`benches/infra.rs`），一致则读数可信。证据见
/// `verify/2026-11-17-p3-objpool-ns-attribution/`。
///
/// **为什么不分片（片内计数 + 线程亲和）**：分片账本在任何一种形态下都要么
/// 丢掉下溢 fail-fast（`give_back` 回不到原片就无法逐片判定下溢），要么按
/// `share(total, N, i)` 拒绝大于单片份额的对象（**语义变化**：今天 ≤ `total`
/// 的对象一律可认领）。单字原子的账目是精确的：全局硬上限、下溢 fail-fast、
/// 「有余额就认领得到」（无碎片浪费、无饿死）三件都不需要额外论证。分片版
/// （`Mutex<{held, limit}>` 每片一条 line + 片间借调）实测过：4 线程 696 ns、
/// 单线程 105.65 ns——4 线程只赢 15-30%，单线程反而退化，且离目标仍差 ~5x，
/// 故不留。若未来争用再成瓶颈，先用数据指认瓶颈再换账本形态——不得静默降级。
///
/// # Examples
///
/// ```
/// use std::sync::Arc;
///
/// use skeleton_infra::{ByteBudget, ObjectPool};
///
/// let budget = Arc::new(ByteBudget::new(64 * 1024));
/// // 多池共享同一份 64KiB 预算：
/// let a = ObjectPool::with_shared_byte_quota(8, 4, Vec::<u8>::new, Arc::clone(&budget), |v| {
///     v.capacity()
/// });
/// let b = ObjectPool::with_shared_byte_quota(8, 4, Vec::<u8>::new, Arc::clone(&budget), |v| {
///     v.capacity()
/// });
/// assert_eq!(budget.available(), 64 * 1024);
/// ```
pub struct ByteBudget {
    total: usize,
    held: AtomicUsize,
}

impl ByteBudget {
    /// 构造（fail-fast：`total == 0` panic——「0 预算的池」无从起用，同
    /// `validate` 纪律；不限字节配额的池直接走 `new`/`with_reset`，不设
    /// 「无限预算」形态）。
    ///
    /// # Panics
    ///
    /// `total == 0`。
    pub fn new(total: usize) -> Self {
        assert!(total > 0, "ByteBudget::new: total must be non-zero");
        Self {
            total,
            held: AtomicUsize::new(0),
        }
    }

    /// 预算总额（构造期定死，不可 resize——字节上界是安全面）。
    pub fn total(&self) -> usize {
        self.total
    }

    /// 当前已认领字节（池内常驻对象的真实驻留合计；借出对象不计）。
    ///
    /// `Relaxed` 无锁快照：并发下是某一瞬间的观测值——每次 `try_take` /
    /// `give_back` 的**完成态**恒满足 `held <= total`，故采样值不会越过硬上限；
    /// metrics 用途，不作裁决。
    pub fn held(&self) -> usize {
        self.held.load(Ordering::Relaxed)
    }

    /// 剩余可认领字节。
    pub fn available(&self) -> usize {
        self.total - self.held()
    }

    /// 认领 `n` 字节（原子 check+act：余额足 ⇒ 认领并返回 true；不足 ⇒ 返回
    /// false，调用方按容量因丢弃）。`n == 0` 恒 true（未启用计量面的调用点
    /// 短路，零开销）。`checked_add` 兜掉超大 `n` 的回绕（回绕后“看起来有余量”
    /// 会击穿硬上限）。
    pub fn try_take(&self, n: usize) -> bool {
        if n == 0 {
            return true;
        }
        self.held
            .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |held| {
                held.checked_add(n).filter(|&end| end <= self.total)
            })
            .is_ok()
    }

    /// 回卷 `n` 字节（借出 / prune / resize 裁剪的对称面）。下溢 = 记账 bug，
    /// fail-fast panic。`n == 0` 短路。
    ///
    /// 与 [`Self::try_take`] 同款 CAS 循环（`fetch_update`）：闭包返回 `None` 时
    /// 计数**原样不写盘**，所以下溢 panic 之前账目不被 wrap 成巨值，panic 之后
    /// 仍是自洽状态。
    pub fn give_back(&self, n: usize) {
        if n == 0 {
            return;
        }
        let reverted = self
            .held
            .fetch_update(Ordering::AcqRel, Ordering::Relaxed, |held| {
                held.checked_sub(n)
            });
        assert!(
            reverted.is_ok(),
            "ByteBudget: give_back would go negative (bookkeeping bug)"
        );
    }
}

impl std::fmt::Debug for ByteBudget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ByteBudget")
            .field("total", &self.total)
            .field("held", &self.held())
            .finish()
    }
}

/// 分层字节预算绑定（opt-in）：共享 [`TieredByteBudget`] + participant 绑定形态。
///
/// 与 `budget: Option<Arc<ByteBudget>>` **构造期严格互斥**（[`ObjectPool::build`]
/// fail-fast）——两套账本并存会让同一笔驻留字节双记且回卷口径分叉。认领来源
/// （[`ClaimSource`]）只在 tiered 路径有意义，编码进 [`IdleSlot`] 的 `weight`
/// 最高位存槽、按槽回卷。两种绑定形态：
///
/// - **兼容单 participant**（[`ObjectPool::with_tiered_byte_quota`]）：
///   `participant: Some(p)` 构造期定死——全部账目动作按绑定值，既有 API
///   签名与行为零变化；`acquire_for` / `insert_for` 只收绑定值（错值
///   fail-fast 拒收，禁静默改绑）。
/// - **多 participant**（[`ObjectPool::with_tiered_byte_budget_multi`]）：
///   `participant: None`——participant 按租约逐次声明，idle 槽按
///   `(participant, ClaimSource, weight)` 三元组记账，借出按槽精确回卷、
///   归还按租约 participant 重认领。
struct TieredBinding {
    budget: Arc<TieredByteBudget>,
    /// 兼容单 participant 绑定（构造期校验越界 fail-fast）；多 participant
    /// 池为 `None`（participant 随租约逐次声明与校验）。
    participant: Option<usize>,
}

/// 按值插入的结果（issue#324）：区分「成功入槽」「容量拒收并交回」「钩子失败
/// 销毁」三态——旧 `insert` 的 `Option` 把「入槽」与「销毁」折叠成同一个
/// `None`，不可判定。模块级公开件，经 `skeleton_infra::objpool::InsertOutcome`
/// 取用（crate 根导出清单不在此扩——lib.rs 归属另行接线）。
#[derive(Debug)]
pub enum InsertOutcome<T> {
    /// 池已收下：对象入 idle 槽（宇宙 `alive` 认领、字节预算认领、`audit
    /// Returned`），调用方不再持有它。
    Stored,
    /// 池拒收（容量因：片 idle 配额 / 宇宙配额 / 字节预算全无空位）：对象所有权
    /// 交回调用方（`dropped_overflow` + `audit OverflowDropped` 已记账）。
    /// `OnReturn` 相位下 reset 钩子已跑过（与归还路径同序）。
    Rejected(T),
    /// `OnReturn` 相位 reset 钩子 panic：对象**已销毁**（`reset_panicked` +1；
    /// payload 就地消化不携带，故障可见性走计数）——绝不把已销毁对象假装退还。
    ResetFailed,
}

/// Elastic 认领来源的 `weight` 高位编码位：真实字节计量物理上不可能触达
/// （≥ 8 EiB），`budget_admit_for` 对 ≥ 该位的合成值判拒收，绝不静默截断。
const ELASTIC_W_BIT: usize = 1usize << (usize::BITS - 1);

/// 入槽存储编码：Elastic 认领置 `weight` 最高位，Reserve / 无预算池原样存。
#[inline]
fn pack_slot_weight(weight: usize, source: ClaimSource) -> usize {
    if matches!(source, ClaimSource::Elastic) {
        weight | ELASTIC_W_BIT
    } else {
        weight
    }
}

/// 入槽存储解码：还原 `(weight, ClaimSource)`（Reserve 恒不置位）。
#[inline]
fn slot_weight_and_source(stored: usize) -> (usize, ClaimSource) {
    if stored & ELASTIC_W_BIT != 0 {
        (stored & !ELASTIC_W_BIT, ClaimSource::Elastic)
    } else {
        (stored, ClaimSource::Reserve)
    }
}

/// 空闲槽：对象值 + 最近使用时间戳（归还时刷新；[`ObjectPool::prune_idle`]
/// 按龄释放的判据）+ 入池计量值。
///
/// `weight` 是**入池时一次性计量**的字节额度持有量（issue#35）：此后借出 /
/// prune / resize / 池析构的回卷一律用存储值——释放已记账对象不再调用户代码
/// （钩子在移出后 panic 曾让字节永久漏记 + 计数悬挂）。tiered 认领来源
/// （[`ClaimSource`]）编码在 `weight` 最高位（[`ELASTIC_W_BIT`]，仅 Elastic
/// 置位）。
///
/// **槽体 +8B（momus Minor-10）**：tiered 认领 participant 无法编码进 `weight`
/// 高位（已被来源位占用）⇒ 独立字段，「槽体大小与无预算池一致」的既有承诺
/// 就此修订——各池路径的 LIFO push/pop 多拷贝 8B。非 tiered 池该字段写 0、
/// 读侧账目面短路，行为不变。
struct IdleSlot<T> {
    obj: T,
    last_used: Instant,
    /// 入池计量值（[`ObjectPool::weight_of`] 的返回；未启用字节配额的池恒 0）。
    /// 最高位 = tiered Elastic 认领来源编码（[`ELASTIC_W_BIT`]）。
    weight: usize,
    /// 认领该驻留额度的 participant（tiered 记账三元组之一；非 tiered 池恒 0）。
    participant: usize,
}

/// 分片：槽位 + **片内计数**——借还热路径只碰本片锁与片内普通 `usize`，无跨线程
/// 原子 RMW。计数只在本片锁内读写，且每片独占一条 cache line（`align(64)`）：
/// 相邻片挤同一行会让 8 线程各记各的账时互相踢行（伪共享），实测足以把扩展比
/// 压到 1 以下。本片 idle 数即 `idle.len()`，不另设冗余计数。
#[repr(align(64))]
struct Shard<T> {
    /// 本片空闲槽（LIFO——热件常驻热缓存）。
    idle: Vec<IdleSlot<T>>,
    /// 本片借出数（正常件 + 归本片的降级件）。
    borrowed: usize,
    /// 本片宇宙存活数（idle + 正常借出；降级件不入宇宙——两条记账路径）。
    alive: usize,
    /// 本片命中复用数（从本片 idle 槽移出）——与借出记账同一临界区，零额外原子。
    reused: u64,
}

/// 亲和表容量：同一线程可稳定亲和 `AFFINITY_SLOTS` 个池。**单槽会互相覆盖**——
/// 宿主同时用多个池（加解密 ctx 池 + 连接池 + …）时，线程每次切换池都要重新领
/// 号，亲和等于失效（`AFFINITY_SLOTS` 是「常见宿主形态」而非上限：超出只降级为
/// 起点漂移）。
const AFFINITY_SLOTS: usize = 4;

/// 亲和表空槽键（真实池地址不可能等于 `usize::MAX`——空槽哨兵）。
const EMPTY_AFFINITY_KEY: usize = usize::MAX;

thread_local! {
    /// 线程对各池的**亲和片**表：`(池地址, 片号)` × `AFFINITY_SLOTS`，线性查
    /// （≤4 次比较，热路径零分配）。
    ///
    /// 首次用某池时向该池领一个片号（`ObjectPool::next_affinity`，每 (线程, 池)
    /// 一次），之后固定 —— 本线程的借还都优先落在自己那片，片内槽位/计数/锁的
    /// cache line 只被本线程踢，**跨核行迁移消失**（实测：轮转游标每 op 换一片
    /// 时，每片数据每 op 在不同核间往返，8 线程扩展比被压到 ~1.1x；固定亲和后
    /// 接近线性）。池不再被本线程使用后旧记录自然失效：片号只决定「起始片」，
    /// 陈旧值最坏只是起点偏一点（正确性不依赖它）。
    static AFFINITY: Cell<[(usize, usize); AFFINITY_SLOTS]> =
        const { Cell::new([(EMPTY_AFFINITY_KEY, 0); AFFINITY_SLOTS]) };
    /// last-hit 扫片提示表（issue#248 B）：`(池地址, 提示片号)` ×
    /// `AFFINITY_SLOTS`——与 [`AFFINITY`] 同形同槽宽。记录本线程对该池「上次
    /// 命中/认领/留存」的片：偏斜负载下热线程的对象常驻在非亲和片（hold 超过
    /// 片份额时的跨片认领与迁移），从提示片起扫把「取回自己刚放下的件」从全片
    /// 环扫缩到 1 锁命中。纯线程本地读写，无共享状态、无原子；陈旧值（含池
    /// 地址复用误认，同 [`AFFINITY`]）最坏只是起点偏移，正确性与上界不依赖它。
    static SCAN_HINT: Cell<[(usize, usize); AFFINITY_SLOTS]> =
        const { Cell::new([(EMPTY_AFFINITY_KEY, 0); AFFINITY_SLOTS]) };
    /// reset 钩子在途标记：钩子体内再进借还路径的 reset = 契约违规——
    /// 归还路径重入 = 无限递归（每层归还再触发钩子）+ 非重入锁自死锁面，
    /// fail-fast 检出（禁静默跳过）。**单标志无法区分池身份** ⇒ 跨池嵌套同样
    /// 判重入（保守语义；按池身份判定是未来升级路径）。
    static RESET_IN_FLIGHT: Cell<bool> = const { Cell::new(false) };
}
// 回调重入防护的**活动池身份栈**（issue#324，升级 issue#117 的单值槽）：weight
// 钩子与 factory 各一条 per-thread 栈。旧实现是「当前池身份」单值槽（仅
// debug），两个可复现盲区：①同池 insert/归还的**锁前递归面**——weight 钩子内
// 同池 insert 会在任何片锁之前再次触发计量，取锁点防呆来不及拦；②间接 A→B→A
// **身份覆盖**——B 的钩子把单值槽覆盖成 B，仍在执行的外层 A 从检查视野消失。
// 升级为 RAII 活动栈后：调用用户钩子 / 进入 factory **之前**先查本池是否已在
// 栈中，在 = 递归面 fail-fast（debug 与 release 同判——计量与构造都只发生在
// miss 慢路径）；跨池组合（A→B）仍合法；`lock` 取锁点的检查保留为第二道边界
// （仅 debug，拦钩子体内取本池片锁的读路径如 `metrics`）。
// **栈体是定容逐槽 `Cell` 数组**（原地读写单标量，避免整数组 `Cell` 按值拷贝）：
// 零堆分配——`Vec` 首推会让 factory-miss 冷窗多一次分配（objpool_alloc 冷窗
// 纪律钉死「TLS 首访零分配」）。容量 16 足够合法嵌套：同池递归在深度 2 即
// fail-fast；跨池嵌套超过 16 层本身即病态，溢出 fail-fast。
/// 活动池身份栈（安全 Rust 原地 `Cell` 槽读写）：替代 `Cell<([usize; 16], usize)>`——
/// 后者每次 `get`/`set` 都对 136B 数组整组按值拷贝，在 release 常驻守卫下给每次
/// `weight_of` 带来 ~10ns 开销；逐槽 `Cell` 只读写单个标量，无整组拷贝、零堆分配。
struct ActivePoolStack {
    slots: [Cell<usize>; 16],
    len: Cell<usize>,
}

impl ActivePoolStack {
    const fn new() -> Self {
        Self {
            slots: [const { Cell::new(0) }; 16],
            len: Cell::new(0),
        }
    }
    fn is_active(&self, pool: usize) -> bool {
        let len = self.len.get();
        self.slots[..len].iter().any(|slot| slot.get() == pool)
    }
    fn push(&self, pool: usize) {
        let len = self.len.get();
        assert!(
            len < 16,
            "objpool: hook nesting overflow (>16 distinct pools)"
        );
        self.slots[len].set(pool);
        self.len.set(len + 1);
    }
    fn pop(&self, expected: usize) {
        let len = self.len.get();
        assert!(
            len > 0 && self.slots[len - 1].get() == expected,
            "objpool: hook guard LIFO violation"
        );
        self.slots[len - 1].set(0);
        self.len.set(len - 1);
    }
}

thread_local! {
    /// weight 钩子活动池身份栈：每层在途计量推入一个池身份，guard Drop 逐层
    /// 弹出（panic unwind 路径同样逐层恢复，不留脏身份）。
    static ACTIVE_WEIGHT_POOLS: ActivePoolStack = const { ActivePoolStack::new() };
    /// factory 活动池身份栈：factory 体内同池 acquire 会再次走到 factory 调用
    /// 点（先耗尽 max 正常配额、再经降级路径无限递归）——调用点在进入 factory
    /// 之前按栈判重入。
    static ACTIVE_FACTORY_POOLS: ActivePoolStack = const { ActivePoolStack::new() };
}

/// weight 钩子执行窗（RAII：钩子 panic 时 unwind 路径逐层弹出，活动栈恢复到
/// 钩子前状态，不留脏身份）。检查与推入合并进单次 TLS 访问（计量热路径）。
struct WeightInFlightGuard(usize);

impl WeightInFlightGuard {
    #[cfg(debug_assertions)]
    fn is_active(pool: usize) -> bool {
        ACTIVE_WEIGHT_POOLS.with(|s| s.is_active(pool))
    }
    fn enter_checked(pool: usize) -> Self {
        ACTIVE_WEIGHT_POOLS.with(|s| {
            if s.is_active(pool) {
                panic!(
                    "ObjectPool: weight hook must not re-enter the same pool (recursion face: insert re-triggers the hook)"
                );
            }
            s.push(pool);
        });
        Self(pool)
    }
}

impl Drop for WeightInFlightGuard {
    fn drop(&mut self) {
        ACTIVE_WEIGHT_POOLS.with(|s| s.pop(self.0));
    }
}

/// factory 执行窗（RAII，同 weight 栈机制）：factory panic 时 unwind 路径逐层
/// 弹出。并发 factory（不同线程）各持独立线程栈，互不误判。
struct FactoryInFlightGuard(usize);

impl FactoryInFlightGuard {
    fn is_active(pool: usize) -> bool {
        ACTIVE_FACTORY_POOLS.with(|s| s.is_active(pool))
    }
    fn enter(pool: usize) -> Self {
        ACTIVE_FACTORY_POOLS.with(|s| s.push(pool));
        Self(pool)
    }
}

impl Drop for FactoryInFlightGuard {
    fn drop(&mut self) {
        ACTIVE_FACTORY_POOLS.with(|s| s.pop(self.0));
    }
}

/// std Mutex 取锁（**片锁口径**：全部分片锁必经此口）：中毒 = 持锁方已
/// panic——fail-fast 传播（同 `pool::lock` 纪律）。debug 构建额外检出 weight
/// 钩子在途时取**本池**片锁的重入（第二道边界——主检查在 `weight_of` 调用
/// 用户钩子前，debug 与 release 同判；跨池取锁合法，issue#117）。
fn lock<T>(pool: usize, mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    #[cfg(debug_assertions)]
    debug_assert!(
        !WeightInFlightGuard::is_active(pool),
        "ObjectPool: weight hook must not re-enter the same pool (recursion face: insert re-triggers the hook)"
    );
    mutex
        .lock()
        .expect("objpool lock poisoned (prior holder panicked)")
}

/// 片内计数回卷 n：减到负 = 记账 bug（fail-fast，release 同判——计数错账禁静默
/// 钳位）。
fn take(count: &mut usize, n: usize, what: &str) {
    assert!(
        *count >= n,
        "objpool bookkeeping bug: {what} would go negative"
    );
    *count -= n;
}

/// 按片均分上限：`total` 平分、余数补给前 `total % shards` 片——各片之和恒等于
/// `total`，故「各片硬上界」即「全局硬上界」。`max` / `idle_cap` 都走本函数
/// （总和 ≤ 配置值、分布更均匀）。
fn share(total: usize, shards: usize, idx: usize) -> usize {
    total / shards + usize::from(idx < total % shards)
}

/// reset 钩子调用收口（防呆）：本线程已在某 reset 钩子体内时再次进入钩子 =
/// 契约违规（归还路径重入 = 无限递归：每层归还再触发钩子——fail-fast 检出，
/// 禁静默跳过）。返回 Ok(()) 或钩子 panic payload：
/// - 归还路径（`Pooled::drop`）：payload 由外层 `catch_unwind` 语义消化 （对象丢弃 +
///   `reset_panicked` 留痕，禁 abort）——**`OnReturn` 相位不传播 payload**（Drop
///   期无日志设施可用，就地丢弃；故障可见性走 `reset_panicked` 计数，`PoolAuditKind` 无钩子故障词汇
///   ⇔ 不发审计事件）；
/// - `OnAcquire` 路径：payload 经 `resume_unwind` 原样传播（宇宙配额回滚后）。
fn run_reset_hook<T>(
    reset: &dyn Fn(&mut T),
    obj: &mut T,
) -> Result<(), Box<dyn std::any::Any + Send>> {
    let outer_in_flight = RESET_IN_FLIGHT.with(|c| c.replace(true));
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if outer_in_flight {
            panic!(
                "ObjectPool: reset 钩子重入同一池借还路径 = 契约违规（归还路径重入 = 无限递归面，禁）"
            );
        }
        reset(obj);
    }));
    RESET_IN_FLIGHT.with(|c| c.set(outer_in_flight));
    outcome
}

/// 通用对象池：池化**有状态**对象——借出期池不持强引用（值移动出槽），捞出来
/// 改参数（[`Pooled`] 的 `DerefMut`）即复用。
///
/// # 三参封顶（Less is More）
///
/// max / idle_cap 在 [`ObjectPoolTuning`]（resize 可调）；reset 钩子构造期
/// 一次性给定（[`ResetPhase`] 定时点）。其余（分片数、扫片顺序、留存裁剪时机）
/// 内部自适应，不设旋钮。
///
/// # Examples
///
/// ```
/// use skeleton_infra::objpool::ObjectPool;
///
/// let pool = ObjectPool::new(4, 2, Vec::<u8>::new);
/// let mut buf = pool.acquire();
/// buf.push(7);
/// assert_eq!(pool.metrics().core.borrowed, 1);
/// drop(buf); // RAII：Drop 即还（禁手动还）
/// assert_eq!(pool.metrics().core.idle, 1);
///
/// let again = pool.acquire(); // 复用同一件（状态跨借还保留）
/// assert_eq!(&*again, &[7]);
/// ```
pub struct ObjectPool<T> {
    /// 分片槽位 + **片内计数**：每片一把 `Mutex<Shard<T>>`（LIFO——热件常驻热
    /// 缓存）。借还热路径的全部记账都在本片锁内完成——零跨线程原子 RMW（8 线程
    /// 借还不产生 cache line 乒乓）。
    // ponytail: 每片仍是一把 Mutex（非无锁 CAS）——分片 + thread-local 轮转扫
    // 已摊薄争用；升级路径 = 无锁 Treiber 栈（`examples/memory_pool_profile.rs`
    // 有原型，ADR 0010 登记「每片一锁」为已知上限）。
    slots: Vec<Mutex<Shard<T>>>,
    /// 边界（配置面、非热路径——只有 `resize` 写）：`max` 池宇宙上限、`idle_cap`
    /// 空闲槽上限，两者**按片均分**（见 [`share`]）：各片之和恰等于配置值 ⇒
    /// 「总和 ≤ 配置值」的硬上界性质不变（改由各片自行保证）。Relaxed 序足够：
    /// 读侧终值可见性由 join 边缘保证（同 `tests/counter_concurrency.rs` 头注
    /// 契约）。
    max: AtomicUsize,
    idle_cap: AtomicUsize,
    /// 亲和片发号器：每 (线程, 池) 领一次（只增、非热路径）——见 [`AFFINITY`]。
    next_affinity: AtomicUsize,
    degraded: AtomicU64,
    constructed: AtomicU64,
    pruned: AtomicU64,
    /// unwind 中归还而销毁数（与 `dropped_overflow` 两个独立计数，不得混账）。
    panic_dropped: AtomicU64,
    /// reset 钩子因（钩子 panic / 重入检出）销毁数——与 `dropped_overflow`（容量
    /// 因）**三因分账**：同一次丢弃只进一个口径（低频面，全局原子足够）。
    reset_panicked: AtomicU64,
    dropped_overflow: AtomicU64,
    /// 审计环（`PoolAuditSink` 共用抽取件——公共逻辑写一次）。
    sink: PoolAuditSink,
    factory: Box<dyn Fn() -> T + Send + Sync>,
    reset: Option<ResetHook<T>>,
    phase: ResetPhase,
    /// 单件字节计量（与 `budget` 成对出现——构造期校验，单边 panic）。
    weight: Option<WeightHook<T>>,
    /// 字节预算（构造期定死；`None` = 不启用字节配额——借还零额外开销）。
    budget: Option<Arc<ByteBudget>>,
    /// 分层字节预算绑定（opt-in；与 `budget` 构造期互斥，见 [`TieredBinding`]）。
    tiered: Option<TieredBinding>,
}

impl<T> ObjectPool<T> {
    /// 构造（fail-fast：非法参数 panic，同 `PoolBase::new` 纪律）。无 reset
    /// 钩子——状态跨借还保留；需要重置语义用 [`Self::with_reset`]。
    ///
    /// # Panics
    ///
    /// `max == 0` / `idle_cap == 0` / `idle_cap > max`。
    pub fn new(
        max: usize,
        idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
    ) -> Self {
        Self::build(
            max,
            idle_cap,
            Box::new(factory),
            None,
            ResetPhase::OnReturn,
            None,
            None,
            None,
        )
    }

    /// 构造 + reset 钩子。`phase` 决定钩子调用时点（见 [`ResetPhase`]）；
    /// 新构造的对象不调 reset（刚出厂即干净）。
    ///
    /// # Panics
    ///
    /// 同 [`Self::new`]。
    pub fn with_reset(
        max: usize,
        idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
        reset: impl Fn(&mut T) + Send + Sync + 'static,
        phase: ResetPhase,
    ) -> Self {
        Self::build(
            max,
            idle_cap,
            Box::new(factory),
            Some(Box::new(reset)),
            phase,
            None,
            None,
            None,
        )
    }

    /// 构造 + **强制清零**（归还相位 [`ResetPhase::OnReturn`]）：含明文/密钥
    /// 对象的**指定构造路**——把「归还必清零」的意图抬到代码审查点可见
    /// （`new`/`with_reset` 的池无清零语义，review 一眼可辨）。清零动作由
    /// 调用方给（泛型 `T` 无统一清零概念）；缓冲类只许清已写入区
    /// （`[..len]`），禁整块清零（bd hdugl：64KiB 整块 190.8µs vs 已写区
    /// 300ns——清零成本必须与写入量同阶）。钩子纪律（panic 兜底/重入检出/
    /// 不回池）与 [`Self::with_reset`] 逐条同款。
    ///
    /// # Panics
    ///
    /// 同 [`Self::new`]。
    pub fn with_zeroing_reset(
        max: usize,
        idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
        zero: impl Fn(&mut T) + Send + Sync + 'static,
    ) -> Self {
        Self::build(
            max,
            idle_cap,
            Box::new(factory),
            Some(Box::new(zero)),
            ResetPhase::OnReturn,
            None,
            None,
            None,
        )
    }

    /// 构造 + **池私有字节配额**（归还/插入超预算即丢弃，`dropped_overflow`
    /// 容量因）。`byte_budget` 与 `weight` 必须成对（计量缺位 = 无从记账）；
    /// 多池共用一份上限用 [`Self::with_shared_byte_quota`] + 共享
    /// `Arc<ByteBudget>`。
    ///
    /// # Panics
    ///
    /// 同 [`Self::new`]；`byte_budget == 0`（[`ByteBudget::new`] 纪律）。
    pub fn with_byte_quota(
        max: usize,
        idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
        byte_budget: usize,
        weight: impl Fn(&T) -> usize + Send + Sync + 'static,
    ) -> Self {
        Self::build(
            max,
            idle_cap,
            Box::new(factory),
            None,
            ResetPhase::OnReturn,
            Some(Box::new(weight)),
            Some(Arc::new(ByteBudget::new(byte_budget))),
            None,
        )
    }

    /// 构造 + **共享字节预算**：`budget` 为多池共用的同一份
    /// `Arc<ByteBudget>`——各池归还/插入竞争同一份余额，超预算方丢弃。
    ///
    /// # Panics
    ///
    /// 同 [`Self::new`]。
    pub fn with_shared_byte_quota(
        max: usize,
        idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
        budget: Arc<ByteBudget>,
        weight: impl Fn(&T) -> usize + Send + Sync + 'static,
    ) -> Self {
        Self::build(
            max,
            idle_cap,
            Box::new(factory),
            None,
            ResetPhase::OnReturn,
            Some(Box::new(weight)),
            Some(budget),
            None,
        )
    }

    /// 构造 + **分层字节预算**（ADR 0013）：`tiered_budget` 为多池共用的同一份
    /// `Arc<TieredByteBudget>`，`participant` 是本池在其中的参与者槽——各池按
    /// 自身保底（[`TieredByteBudget`] 构造时的 `TierSpec.reserved_bytes`）独立
    /// 驻留，超出自身剩余保底的认领在 `elastic_enabled` 时竞争共享弹性区。
    /// 归还 / 插入在片锁内向预算认领（`try_take_for` 原子 check+act），超预算
    /// 即丢弃 + `dropped_overflow`（容量因，与件数溢出同一计数）；借出 / prune
    /// / resize / 池析构按**槽存储 weight 高位编码的 [`ClaimSource`]** 精确回卷（来源错配 =
    /// 源账下溢 fail-fast）。
    ///
    /// 与 [`Self::with_byte_quota`] / [`Self::with_shared_byte_quota`] 构造期
    /// 互斥（单池只挂一套账本）；`weight` 钩子纪律与字节配额族逐条同款
    /// （入池一次计量随槽存档、释放路径不调用户代码、重入 fail-fast）。
    ///
    /// 借出（`acquire`）命中路径不做预算判定——预算只在入池驻留判定点（同
    /// [`ByteBudget`] 纪律）；无预算池路径零新增开销（`tiered: None` 首判早退）。
    ///
    /// # Panics
    ///
    /// 同 [`Self::new`]；`participant >= tiered_budget.participant_count()`
    /// （fail-fast，不等到运行期认领才越界 panic）。
    ///
    /// # 预算语义
    ///
    /// - 预算只计**池内 idle 驻留字节**（入池认领、借出 / prune / resize / Drop
    ///   回卷），不约束已借出在途对象；对象存活数仍由 `max` / `idle_cap` 独立
    ///   约束。
    /// - 各池保底不可被他人占用：参与者 `p` 认领 `n <= reserve(p) -
    ///   reserve_held(p)` 恒成功（[`TieredByteBudget`] 结构性保证）——A 池灌满
    ///   自身保底 + 全部弹性区后，B 池仍能保住自身保底驻留。
    /// - [`Self::metrics`] 的 `byte_budget` / `idle_bytes` 在本构造路读**全局
    ///   三账本总账**（`total()` / `held()`，含其他池认领、elastic 在内）；
    ///   公开面没有「含 elastic 的单池精确 idle 字节」读数——按池归因只有
    ///   参与者 reserve 子账 [`TieredByteBudget::reserved_held`]`(participant)`
    ///   加预算全局总账 `held()`（即上两字段口径）。
    ///
    /// # Examples
    ///
    /// 两个池共享一份分层预算，各自绑定自己的参与者槽；归还的缓冲按其
    /// `weight`（`capacity()`）认领，先落自身保底（Reserve），超出再进共享
    /// 弹性区（Elastic）；池析构回卷全部 idle 认领：
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use skeleton_infra::objpool::ObjectPool;
    /// use skeleton_infra::tiered_budget::{TierSpec, TieredByteBudget};
    ///
    /// // 1KiB 总预算：A 保底 512B、B 保底 256B，共享弹性 256B。
    /// let budget = TieredByteBudget::new(
    ///     1024,
    ///     &[
    ///         TierSpec { reserved_bytes: 512, elastic_enabled: true },
    ///         TierSpec { reserved_bytes: 256, elastic_enabled: true },
    ///     ],
    /// );
    /// let a = ObjectPool::with_tiered_byte_quota(
    ///     8, 4, Vec::<u8>::new, Arc::clone(&budget), 0, |v: &Vec<u8>| v.capacity(),
    /// );
    /// let b = ObjectPool::with_shared_tiered_byte_quota(
    ///     8, 4, Vec::<u8>::new, Arc::clone(&budget), 1, |v: &Vec<u8>| v.capacity(),
    /// );
    /// // A 归还 512B 缓冲：恰落自身保底（Reserve 来源认领）。
    /// assert_eq!(a.insert(Vec::<u8>::with_capacity(512)), None);
    /// assert_eq!(budget.reserved_held(0), 512);
    /// // B 归还 256B：动用的是 B 自己的保底，不被 A 的占用挤掉。
    /// assert_eq!(b.insert(Vec::<u8>::with_capacity(256)), None);
    /// assert_eq!(budget.reserved_held(1), 256);
    /// assert_eq!(budget.held(), 768);
    /// // 池析构回卷全部 idle 认领：三账本清零（无泄漏）。
    /// drop(a);
    /// drop(b);
    /// assert_eq!(budget.held(), 0);
    /// ```
    pub fn with_tiered_byte_quota(
        max: usize,
        idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
        tiered_budget: Arc<TieredByteBudget>,
        participant: usize,
        weight: impl Fn(&T) -> usize + Send + Sync + 'static,
    ) -> Self {
        Self::build(
            max,
            idle_cap,
            Box::new(factory),
            None,
            ResetPhase::OnReturn,
            Some(Box::new(weight)),
            None,
            Some(TieredBinding {
                budget: tiered_budget,
                participant: Some(participant),
            }),
        )
    }

    /// 构造 + **共享分层字节预算**（多池别名）：与 [`Self::with_tiered_byte_quota`]
    /// 同一构造路——`tiered_budget` 本就是多池共用的 `Arc`（各池传同一份、各自
    /// 绑定自己的 `participant`），本别名只为与 [`Self::with_byte_quota`] /
    /// [`Self::with_shared_byte_quota`] 的「私有 / 共享」命名对仗保留。
    /// Panics / 预算语义同上。
    ///
    /// # Examples
    ///
    /// ```
    /// use std::sync::Arc;
    ///
    /// use skeleton_infra::objpool::ObjectPool;
    /// use skeleton_infra::tiered_budget::{TierSpec, TieredByteBudget};
    ///
    /// let budget = TieredByteBudget::new(
    ///     1024,
    ///     &[
    ///         TierSpec { reserved_bytes: 512, elastic_enabled: true },
    ///         TierSpec { reserved_bytes: 512, elastic_enabled: true },
    ///     ],
    /// );
    /// // 与 with_tiered_byte_quota 同一构造路：多池传同一份 Arc、各绑各的参与者槽。
    /// let a = ObjectPool::with_shared_tiered_byte_quota(
    ///     8, 4, Vec::<u8>::new, Arc::clone(&budget), 0, |v: &Vec<u8>| v.capacity(),
    /// );
    /// let b = ObjectPool::with_shared_tiered_byte_quota(
    ///     8, 4, Vec::<u8>::new, Arc::clone(&budget), 1, |v: &Vec<u8>| v.capacity(),
    /// );
    /// drop((a, b));
    /// assert_eq!(budget.held(), 0);
    /// ```
    pub fn with_shared_tiered_byte_quota(
        max: usize,
        idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
        tiered_budget: Arc<TieredByteBudget>,
        participant: usize,
        weight: impl Fn(&T) -> usize + Send + Sync + 'static,
    ) -> Self {
        Self::with_tiered_byte_quota(max, idle_cap, factory, tiered_budget, participant, weight)
    }

    /// 构造 + **多 participant 分层字节预算**（Path B）：账本由 `total` + `specs`
    /// 构造期内部创建（`specs.len()` 即 participant 数，上界 = [`TieredByteBudget`]
    /// 的 `MAX_PARTICIPANTS`），池**不再绑定单一 participant**——每个租约经
    /// [`Self::acquire_for`] / [`Self::insert_for`] 显式声明 participant；idle 槽
    /// 按 `(participant, ClaimSource, weight)` 三元组记账，借出按槽精确回卷、归还
    /// 按租约 participant 重认领（失败 = 丢弃 + `dropped_overflow`，不借他人
    /// reserve 名义入池——设计稿 v3 §3）。
    ///
    /// 判定点 / 拒收计数 / 回卷纪律与 [`Self::with_tiered_byte_quota`]（兼容单
    /// participant）逐条同口径；既有无 participant API（[`Self::acquire`] /
    /// [`Self::insert`]）在本构造路 fail-fast（禁按默认 participant 改绑）。
    /// 账本观测面经 [`Self::tiered_budget`]（`reserved_held(p)` 轨迹）。
    ///
    /// # Panics
    ///
    /// 同 [`Self::new`]；`total == 0` / `specs` 为空 / `Σreserved_bytes > total`
    /// / `specs.len() > MAX_PARTICIPANTS`（[`TieredByteBudget::new`] 校验纪律）。
    ///
    /// # Examples
    ///
    /// ```
    /// use skeleton_infra::objpool::ObjectPool;
    /// use skeleton_infra::tiered_budget::TierSpec;
    ///
    /// // 单池双 participant：各持保底，共享弹性区；participant 按租约声明。
    /// let pool = ObjectPool::with_tiered_byte_budget_multi(
    ///     8,
    ///     4,
    ///     Vec::<u8>::new,
    ///     1024,
    ///     &[
    ///         TierSpec { reserved_bytes: 512, elastic_enabled: true },
    ///         TierSpec { reserved_bytes: 256, elastic_enabled: true },
    ///     ],
    ///     |v: &Vec<u8>| v.capacity(),
    /// );
    /// let budget = pool.tiered_budget().expect("multi pool exposes its budget").clone();
    /// assert_eq!(pool.insert_for(0, Vec::<u8>::with_capacity(512)), None);
    /// assert_eq!(budget.reserved_held(0), 512);
    /// drop(pool);
    /// assert_eq!(budget.held(), 0);
    /// ```
    pub fn with_tiered_byte_budget_multi(
        max: usize,
        idle_cap: usize,
        factory: impl Fn() -> T + Send + Sync + 'static,
        total: usize,
        specs: &[TierSpec],
        weight: impl Fn(&T) -> usize + Send + Sync + 'static,
    ) -> Self {
        Self::build(
            max,
            idle_cap,
            Box::new(factory),
            None,
            ResetPhase::OnReturn,
            Some(Box::new(weight)),
            None,
            Some(TieredBinding {
                budget: TieredByteBudget::new(total, specs),
                participant: None,
            }),
        )
    }

    /// 构造收口（公开构造器共用）：校验 fail-fast + 分片自适应 + 片内计数清零。
    /// `weight` / `budget` 必须成对出现（字节计量与配额缺一不可记账，单边
    /// panic——半配置比不配置更危险：有预算无计量 = 恒拒收）；`tiered` 与
    /// `budget` 构造期互斥、与 `weight` 成对，participant 越界 fail-fast。
    #[allow(
        clippy::too_many_arguments,
        reason = "构造收口聚齐八个构造参数（max/idle_cap/factory/reset/phase/weight/budget/tiered），拆 builder 反而引入第二构造面"
    )]
    fn build(
        max: usize,
        idle_cap: usize,
        factory: Box<dyn Fn() -> T + Send + Sync>,
        reset: Option<ResetHook<T>>,
        phase: ResetPhase,
        weight: Option<WeightHook<T>>,
        budget: Option<Arc<ByteBudget>>,
        tiered: Option<TieredBinding>,
    ) -> Self {
        if let Err(e) = validate(max, idle_cap) {
            panic!("ObjectPool::new: {e}");
        }
        // 计量与配额成对（字节配额族任一路径缺 weight = 无从记账）；ByteBudget
        // 与 tiered 构造期互斥（单池一套账本，见 [`TieredBinding`]）。
        assert!(
            weight.is_some() == (budget.is_some() || tiered.is_some()),
            "ObjectPool: byte budget and weight hook must be provided together"
        );
        assert!(
            budget.is_none() || tiered.is_none(),
            "ObjectPool: byte budget and tiered byte budget are mutually exclusive"
        );
        if let Some(t) = tiered.as_ref() {
            // 兼容绑定才校验 participant 槽位（构造期定死）；多 participant 池
            // （None）无单一绑定，participant 由租约入口逐次校验。
            if let Some(participant) = t.participant {
                assert!(
                    participant < t.budget.participant_count(),
                    "ObjectPool: tiered participant index out of range (participant {participant}, participant_count {})",
                    t.budget.participant_count()
                );
            }
        }
        // 分片自适应（构造期定死，resize 不改——doc 钉死）。
        let shards = idle_cap.clamp(1, 8);
        Self {
            slots: (0..shards)
                .map(|_| {
                    Mutex::new(Shard {
                        idle: Vec::new(),
                        borrowed: 0,
                        alive: 0,
                        reused: 0,
                    })
                })
                .collect(),
            max: AtomicUsize::new(max),
            idle_cap: AtomicUsize::new(idle_cap),
            next_affinity: AtomicUsize::new(0),
            degraded: AtomicU64::new(0),
            constructed: AtomicU64::new(0),
            pruned: AtomicU64::new(0),
            panic_dropped: AtomicU64::new(0),
            reset_panicked: AtomicU64::new(0),
            dropped_overflow: AtomicU64::new(0),
            sink: PoolAuditSink::new(),
            factory,
            reset,
            phase,
            weight,
            budget,
            tiered,
        }
    }

    /// 借出一件：**永不阻塞、永不失败、无超时参数**（结构上不存在等待模式）。
    ///
    /// 路径顺序固定（见模块文档「借出路径」节）。`ResetPhase::OnAcquire` 相位
    /// 的 reset 只对复用件调用，panic 原样传播（宇宙配额回滚后 resume，不吞）。
    /// 三条路径的记账都在**目标片锁内**完成（片内普通 `usize`，无跨线程原子）。
    ///
    /// 多 participant 池（[`Self::with_tiered_byte_budget_multi`]）上本入口
    /// fail-fast：租约必须声明 participant（[`Self::acquire_for`]），禁按默认
    /// participant 改绑。
    pub fn acquire(&self) -> Pooled<'_, T> {
        self.assert_not_multi();
        let (home, obj, degraded) = self.pop_or_build();
        Pooled {
            pool: self,
            home,
            slot: Some(obj),
            degraded,
            participant: 0,
        }
    }

    /// `'static` 借出（同 [`Self::acquire`] 的四路径与记账，只是句柄可跨
    /// `'static` 边界）：**要求池以 `Arc` 持有**——句柄 `Drop` 时要回到池，就得
    /// 自己握一份池的强引用（`'static` 句柄无法借用池；这是唯一不泄漏的形态）。
    ///
    /// 代价 = 每借还一轮一次 `Arc` 增删（两次原子），**不是零成本**：零成本主
    /// 路径仍是借用形态 [`Self::acquire`]，只有 `'static` 位（`tokio::spawn`
    /// 闭包、`Bytes::from_owner` 的所有者——归还点是任意线程的引用计数归零）才
    /// 用它。**被否决的两种形态**：泄漏 `&'static ObjectPool`（零成本，但池永不
    /// 释放）；归还通道（mpsc）（零 `Arc`，但多一次分配 + 可能跨线程唤醒，且
    /// `'static` 通道端仍要跟着对象走）。
    ///
    /// 多 participant 池上本入口 fail-fast（同 [`Self::acquire`]——租约必须声明
    /// participant；本切片不提供 `acquire_for_owned`，`'static` × 多 participant
    /// 组合归后续票）。
    pub fn acquire_owned(self: &Arc<Self>) -> Owned<T> {
        self.assert_not_multi();
        let (home, obj, degraded) = self.pop_or_build();
        Owned {
            pool: Arc::clone(self),
            home,
            slot: Some(obj),
            degraded,
            participant: 0,
        }
    }

    /// 按租约借出（Path B）：participant 显式声明——idle 命中按**槽上三元组**
    /// 回卷原 participant/来源（谁的槽回谁的账，与租约无关）；未命中新建零账
    /// 动作；归还（Drop）按本租约 participant 重认领，失败 = 丢弃 +
    /// `dropped_overflow`（不借他人 reserve 名义入池）。
    ///
    /// # Panics
    ///
    /// 非 tiered 池（无 participant 维度）、兼容池 `P ≠ 绑定值`、participant
    /// 越界——三者一律 fail-fast panic（不静默回退 participant 0）。
    pub fn acquire_for(&self, participant: usize) -> Pooled<'_, T> {
        self.validate_lease_participant(participant);
        let (home, obj, degraded) = self.pop_or_build();
        Pooled {
            pool: self,
            home,
            slot: Some(obj),
            degraded,
            participant,
        }
    }

    /// 多 participant 池的既有无 participant 入口 fail-fast（禁按默认
    /// participant 0 改绑——跨类补贴面）。兼容 / 无预算池直接放行（兼容池
    /// 归还认领恒用绑定值，见 `claim_participant`）。
    fn assert_not_multi(&self) {
        if let Some(b) = self.tiered.as_ref() {
            assert!(
                b.participant.is_some(),
                "ObjectPool: multi-participant pool requires an explicit participant (use acquire_for / insert_for)"
            );
        }
    }

    /// 租约 participant 校验（`acquire_for` / `insert_for` 族共用）：tiered
    /// 绑定必须存在；兼容池只收绑定值；多 participant 池按账本
    /// `participant_count()` 做一次越界比较（热路径无预算判定）。
    fn validate_lease_participant(&self, participant: usize) {
        let Some(b) = self.tiered.as_ref() else {
            panic!(
                "ObjectPool: this pool has no tiered byte budget binding; acquire_for/insert_for need a participant dimension"
            );
        };
        match b.participant {
            Some(bound) => assert!(
                participant == bound,
                "ObjectPool: participant {participant} rejected: compat pool is bound to participant {bound}"
            ),
            None => assert!(
                participant < b.budget.participant_count(),
                "ObjectPool: participant {participant} out of range (participant_count {})",
                b.budget.participant_count()
            ),
        }
    }

    /// 归还重认领 participant：多 participant 池 = 租约声明值；兼容池恒绑定值
    /// （`_for` 入口只做校验，账目与既有归还路径同源）；无 tiered 池 = 0
    /// （账目面短路，值无意义）。
    fn claim_participant(&self, lease: usize) -> usize {
        match self.tiered.as_ref() {
            Some(b) => b.participant.unwrap_or(lease),
            None => 0,
        }
    }

    /// `insert` / `insert_report` 的认领 participant：兼容池 = 绑定值；多
    /// participant 池 fail-fast（必须显式 `insert_for`）；无 tiered 池 = 0。
    fn insert_binding_participant(&self) -> usize {
        match self.tiered.as_ref() {
            None => 0,
            Some(b) => b.participant.unwrap_or_else(|| {
                panic!("ObjectPool: multi-participant pool requires insert_for(participant)")
            }),
        }
    }
    /// 借出四路径（[`Self::acquire`] / [`Self::acquire_owned`] 共用）：返回
    /// (home 片, 对象, 是否降级)。①② 复用/扫片走 last-hit 提示起点；③④
    /// 宇宙认领与降级记账走亲和片起点（认领向 home 浓缩——见路径③上方的
    /// 游走回退实录）。
    fn pop_or_build(&self) -> (usize, T, bool) {
        // ①② 扫片起点 = last-hit 提示：取回自己刚放下的件 1 锁命中（issue#248 B）。
        if let Some((mut obj, home)) = self.pop_idle(self.scan_start()) {
            if self.phase == ResetPhase::OnAcquire {
                if let Some(reset) = self.reset.as_ref() {
                    if let Err(payload) = run_reset_hook(reset.as_ref(), &mut obj) {
                        // 宇宙配额回滚后 panic 原样传播（同 MemoryPool 工厂 panic 纪律）。
                        self.release(home, true);
                        resume_unwind(payload);
                    }
                }
            }
            self.sink.emit(PoolAuditKind::Borrowed);
            return (home, obj, false);
        }
        // ③④ 宇宙认领与降级记账走**亲和片**起点（不是提示片）：认领要向 home
        // 浓缩——提示追着「上次留存片」走，认领若也从提示起步会在偏斜/超份额
        // 负载下跨片游走（每步占一个新片的 alive 份额），把归还逼成处处迁移
        // （2026-12-11 OLD↔NEW 配对实测：提示起步认领 = 0.33-0.87x 吞吐回退 +
        // 尾延迟 +150-430%，修复 = 本行改回 home 起步）。
        let home = self.home_shard();
        // ③ 确有片仍有宇宙空位：工厂锁外新建（新对象不调 reset）。
        if let Some(home) = self.claim_growth(home) {
            // 同池 factory 递归检查在**进入 factory 之前**（issue#324）：重入链
            // 会先耗尽 max 正常配额、再经降级路径无限递归。检查 panic 前**先回卷
            // 本路径刚认领的预留**（否则无人回卷 = 宇宙账面泄漏）；①② 快路径零
            // 新增成本（检查只在 miss 慢路径）。
            if FactoryInFlightGuard::is_active(self.identity()) {
                self.unclaim_growth(home);
                panic!(
                    "ObjectPool: factory must not re-enter the same pool via acquire (recursion face: recursive acquire re-enters the factory)"
                );
            }
            let _factory_window = FactoryInFlightGuard::enter(self.identity());
            // 计数在工厂调用前落账：工厂 panic 时 constructed 已 +1（调用留痕）。
            self.constructed.fetch_add(1, Ordering::Relaxed);
            let obj = match catch_unwind(AssertUnwindSafe(|| (self.factory)())) {
                Ok(obj) => obj,
                Err(payload) => {
                    self.unclaim_growth(home);
                    resume_unwind(payload);
                }
            };
            self.record_borrow(home);
            self.sink.emit(PoolAuditKind::Borrowed);
            return (home, obj, false);
        }
        // ④ 全片宇宙已满：降级直构——不入池宇宙（alive 不记账）、归还即释放。
        // 计数口径与路径③同源：调用发生即留痕（工厂 panic 时已计数、不产生对象）。
        // 同池 factory 递归检查（issue#324，同路径③；降级路径无预留可回卷，
        // 直接 fail-fast）。跨池工厂组合（A→B）合法。
        if FactoryInFlightGuard::is_active(self.identity()) {
            panic!(
                "ObjectPool: factory must not re-enter the same pool via acquire (recursion face: recursive acquire re-enters the factory)"
            );
        }
        let _factory_window = FactoryInFlightGuard::enter(self.identity());
        self.constructed.fetch_add(1, Ordering::Relaxed);
        self.degraded.fetch_add(1, Ordering::Relaxed);
        let obj = match catch_unwind(AssertUnwindSafe(|| (self.factory)())) {
            Ok(obj) => obj,
            // 无宇宙配额可回滚（降级对象从未入宇宙）——panic 原样传播。
            Err(payload) => resume_unwind(payload),
        };
        self.record_borrow(home);
        self.sink.emit(PoolAuditKind::Borrowed);
        (home, obj, true)
    }

    /// 按值插入（「按值归还」口子）：把**已有**对象放进 idle 槽，供后续
    /// [`Self::acquire`] 复用——给「对象不是本池工厂造的」消费方（缓冲池按值
    /// `put(Vec<u8>)`、`Bytes::from_owner` 所有者的引用计数归零归还）开口子。
    ///
    /// 判定顺序与 [`Pooled`] 归还**同序**：`OnReturn` 相位的 reset 钩子先跑
    /// （锁外、独占借用；钩子 panic ⇒ 对象丢弃 + `reset_panicked` +1，与归还路径
    /// 同口径、不发审计事件）。**插入必须跑该钩子**：红线 2「池化对象等重、reset
    /// 负责容量归一」——按值塞进来的外部对象形态不受本池控制，跳过钩子即把脏/
    /// 异形对象投给下一个借出方（池毒化）。`OnAcquire` 相位不在此触发（钩子时点
    /// 在取出时，同归还路径）。随后**一次片锁内**完成「idle 片配额 + 宇宙配额」
    /// 双裁决并入槽（配额在片锁内读，与并发 `resize` 的收敛论证同
    /// [`Self::resize`]）；全片皆无空位 ⇒ 对象交回调用方 + `dropped_overflow` +1
    /// + `audit OverflowDropped`（容量因，与钩子因两账不混）；成功入槽发 `audit
    ///   Returned`（与归还件同一事件流，契约词汇零改动）。
    ///
    /// **宇宙记账**：插入件此前不在宇宙内 ⇒ 入槽同时认领 `alive`（同
    /// `claim_growth` 的上界保证），**不动 `borrowed`**（从未借出，不得
    /// 混账）。故 `max` 是「idle + 正常借出」的硬上界：宇宙已满时即使 idle 有空
    /// 位也拒收（溢出到宇宙外就是击穿上界）。
    ///
    /// 返回值（兼容映射）：`None` = 池已接管（已入 idle；或钩子失败被销毁——
    /// 两种情形调用方都不该再持有它，`None` 保留历史双义）；`Some(obj)` = 池
    /// 没收下（容量因），对象交回（`OnReturn` 相位下已跑过 reset）。需要可判定
    /// 区分「成功入槽 / 拒收交回 / 钩子失败销毁」用 `insert_report`
    /// （`InsertOutcome` 三态，issue#324）。
    #[must_use = "Some(obj) 表示池未收下，对象所有权回到调用方"]
    pub fn insert(&self, obj: T) -> Option<T> {
        match self.insert_report(obj) {
            InsertOutcome::Stored => None,
            InsertOutcome::Rejected(obj) => Some(obj),
            InsertOutcome::ResetFailed => None,
        }
    }

    /// 按值插入的**显式 participant 版**（Path B）：与 [`Self::insert`] 同判定
    /// 顺序（`OnReturn` reset 先跑、双配额片锁内裁决），认领按声明 participant
    /// 落账（`try_take_for` 原子 check+act）。兼容映射同 [`Self::insert`]：
    /// `None` = 池已接管（或钩子失败销毁），`Some(obj)` = 拒收交回。
    ///
    /// # Panics
    ///
    /// 同 [`Self::acquire_for`] 的 participant 校验纪律。
    #[must_use = "Some(obj) 表示池未收下，对象所有权回到调用方"]
    pub fn insert_for(&self, participant: usize, obj: T) -> Option<T> {
        match self.insert_report_for(participant, obj) {
            InsertOutcome::Stored => None,
            InsertOutcome::Rejected(obj) => Some(obj),
            InsertOutcome::ResetFailed => None,
        }
    }

    /// 按值插入的**显式结果版**（issue#324）：旧 `insert` 的 `None` 是双义——
    /// 「成功入槽」与「OnReturn reset 钩子 panic 后对象被销毁」折叠成同一个
    /// `None`，调用方只能另读可能并发变化的 `reset_panicked` 才能区分。本口
    /// 三态可判定，钩子锁外、双配额片锁内 check-and-act、所有权逐态清楚：
    ///
    /// - `Stored`：池已收下入 idle 槽（发 `audit Returned`），调用方不再持有；
    /// - `Rejected(obj)`：池拒收（容量因：片 idle 配额 / 宇宙配额 / 字节预算
    ///   全无空位），对象所有权交回（`dropped_overflow` + `audit OverflowDropped`
    ///   已记账）；`OnReturn` 相位下 reset 钩子已跑过（与归还路径同序）；
    /// - `ResetFailed`：reset 钩子 panic，对象**已销毁**（`reset_panicked` +1；
    ///   payload 就地消化不携带——与归还路径 Drop 期纪律同款，故障可见性走
    ///   计数）。绝不把已销毁对象假装退还。
    ///
    /// 旧 `insert` 保留为兼容映射：`Stored` / `ResetFailed` ⇒ `None`，
    /// `Rejected(obj)` ⇒ `Some(obj)`。
    #[must_use = "Rejected(obj) 表示池未收下，对象所有权回到调用方"]
    pub fn insert_report(&self, obj: T) -> InsertOutcome<T> {
        self.insert_report_impl(self.insert_binding_participant(), obj)
    }

    /// 按值插入的**显式结果 + 显式 participant 版**（Path B）：[`Self::insert_report`]
    /// 的三态语义（`Stored` / `Rejected(obj)` / `ResetFailed`）+ [`Self::insert_for`]
    /// 的租约 participant 校验——多 participant 池的显式认领入口；兼容池也合法
    /// （只收绑定值）。
    ///
    /// # Panics
    ///
    /// 同 [`Self::acquire_for`] 的 participant 校验纪律（非 tiered 池 / 兼容池
    /// 错值 / 越界，一律 fail-fast）。
    #[must_use = "Rejected(obj) 表示池未收下，对象所有权回到调用方"]
    pub fn insert_report_for(&self, participant: usize, obj: T) -> InsertOutcome<T> {
        self.validate_lease_participant(participant);
        self.insert_report_impl(participant, obj)
    }

    /// 插入实现收口（participant 已由入口校验）：判定顺序与 [`Self::insert`]
    /// 同——`OnReturn` reset 先跑（锁外；panic ⇒ 对象销毁 + `reset_panicked`，
    /// 零账动作），随后片锁内双裁决 + 按声明 participant 认领入槽。
    fn insert_report_impl(&self, participant: usize, mut obj: T) -> InsertOutcome<T> {
        if self.phase == ResetPhase::OnReturn {
            if let Some(reset) = self.reset.as_ref() {
                if run_reset_hook(reset.as_ref(), &mut obj).is_err() {
                    self.reset_panicked.fetch_add(1, Ordering::Relaxed);
                    drop(obj);
                    return InsertOutcome::ResetFailed;
                }
            }
        }
        match self.push_inserted(participant, obj) {
            Ok(()) => {
                self.sink.emit(PoolAuditKind::Returned);
                InsertOutcome::Stored
            }
            Err(obj) => {
                self.dropped_overflow.fetch_add(1, Ordering::Relaxed);
                self.sink.emit(PoolAuditKind::OverflowDropped);
                InsertOutcome::Rejected(obj)
            }
        }
    }

    /// 插入收口（片锁内一次完成双裁决 + 入槽 + 宇宙认领）：本线程亲和片优先、空
    /// 则轮转（同 [`Self::pop_idle`] 的扫片序——插入方与借出方同线程时热件落在
    /// 同一片）。全片无空位 ⇒ `Err(obj)` 原样交回。入池计量（[`Self::weight_of`]，
    /// 片锁外）的值随槽存档（issue#35）；钩子 panic ⇒ 对象销毁、片锁未取、账面
    /// 零变更、payload 传播——字节从未认领，无需回卷。`participant` 由入口校验
    /// 后传入（兼容池 = 绑定值，多 participant 池 = 租约声明值）。
    fn push_inserted(&self, participant: usize, obj: T) -> Result<(), T> {
        let weight = self.weight_of(&obj);
        let shards = self.slots.len();
        let start = self.scan_start();
        for i in 0..shards {
            let idx = (start + i) % shards;
            let mut shard = self.shard_lock(idx);
            // 双配额在片锁内读（同 `return_to_shard` 的 resize 收敛论证）；
            // 字节预算 `try_take` 原子 check+act（失败无副作用，逐片重试无害）。
            let idle_cap = self.idle_cap.load(Ordering::Relaxed);
            let max = self.max.load(Ordering::Relaxed);
            if shard.idle.len() < share(idle_cap, shards, idx)
                && shard.alive < share(max, shards, idx)
            {
                if let Some(source) = self.budget_admit_for(participant, weight) {
                    shard.idle.push(IdleSlot {
                        obj,
                        last_used: Instant::now(),
                        weight: pack_slot_weight(weight, source),
                        participant,
                    });
                    shard.alive += 1;
                    if idx != start {
                        self.note_scan_hint(idx);
                    }
                    return Ok(());
                }
            }
        }
        Err(obj)
    }

    /// 句柄析构收口（[`Pooled`] / [`Owned`] 共用，语义逐条见 [`Pooled`] 文档）：
    /// unwind 路径销毁不回池；降级件归还即释放；正常件 `OnReturn` reset →
    /// 入池计量（`weight` 钩子，锁外；panic ⇒ `release` 回卷借出/宇宙账目后
    /// payload 原样传播——对象不入池、字节从未认领，issue#35）→ 回 home 片 →
    /// 迁片 → 全池余量零则丢弃（`dropped_overflow` + `OverflowDropped`）。
    ///
    /// `participant` 为句柄携带的租约 participant：多 participant 池 = 租约
    /// 声明值（归还按它重认领），兼容池经 [`Self::claim_participant`] 恒映射到
    /// 绑定值（行为与既有归还路径同源）。
    ///
    /// 前提：该对象借出时在 `home` 片记过 `borrowed`（`release` / `return_to_shard`
    /// 各回卷一次，禁混账）。
    fn drop_handle(&self, home: usize, participant: usize, degraded: bool, mut obj: T) {
        if std::thread::panicking() {
            // unwind 路径归还（r2d2 #31 防御）：panic 中对象不变量可能已破——
            // 禁 reset、禁回池，销毁 + panic_dropped 留痕（无对应审计 kind）。
            self.release(home, !degraded);
            self.panic_dropped.fetch_add(1, Ordering::Relaxed);
            drop(obj);
            return;
        }
        if degraded {
            // 降级对象：宇宙从未计它——归还即释放，永不进 idle；释放无对应审计
            // kind（契约词汇零改动，降级面经 metrics.degraded 表达）。
            self.release(home, false);
            drop(obj);
            return;
        }
        if self.phase == ResetPhase::OnReturn {
            if let Some(reset) = self.reset.as_ref() {
                // 锁外 + 独占借用；run_reset_hook 兜底——Drop 期 panic 在 unwind
                // 中会 abort 进程，禁；panic（钩子 bug 或重入检出）⇒ 对象状态
                // 不可信 ⇒ 丢弃不入 idle。payload 就地消化（无日志设施，只留
                // `reset_panicked` 计数）；`PoolAuditKind` 无钩子故障词汇 ⇒ 不发
                // 事件（契约词汇零改动）。
                if run_reset_hook(reset.as_ref(), &mut obj).is_err() {
                    self.release(home, true);
                    self.reset_panicked.fetch_add(1, Ordering::Relaxed);
                    drop(obj);
                    return;
                }
            }
        }
        // 入池计量（issue#35：weight 只在入池时测一次、随 IdleSlot 存槽）；释放
        // 路径一律用存储值，不再对已记账对象跑用户代码。此处不在 unwind 中
        // （unwind 归还在上方分流），panic 传播不构成 Drop 期 abort 面。
        let weight = match catch_unwind(AssertUnwindSafe(|| self.weight_of(&obj))) {
            Ok(weight) => weight,
            Err(payload) => {
                self.release(home, true);
                drop(obj);
                resume_unwind(payload);
            }
        };
        // 放回借出时的片（LIFO 热件常驻）+ 刷新 last_used；片内记账同一临界区。
        // 重认领 participant：多 participant 池按租约，兼容池恒绑定值。
        let claim = self.claim_participant(participant);
        if let Some(overflow) = self.return_to_shard(home, claim, obj, weight) {
            self.dropped_overflow.fetch_add(1, Ordering::Relaxed);
            self.sink.emit(PoolAuditKind::OverflowDropped);
            drop(overflow);
        } else {
            self.sink.emit(PoolAuditKind::Returned);
        }
    }

    /// 指标快照（O(shards) = 逐片取锁求和；分片数 ≤ 8、非热路径、零分配）。计数
    /// 下沉进分片后读侧多付几次片锁，换热路径零跨线程原子。
    pub fn metrics(&self) -> ObjectPoolMetrics {
        let mut idle = 0;
        let mut borrowed = 0;
        let mut reused = 0u64;
        for idx in 0..self.slots.len() {
            let guard = self.shard_lock(idx);
            idle += guard.idle.len();
            borrowed += guard.borrowed;
            reused += guard.reused;
        }
        let max = self.max.load(Ordering::Relaxed);
        let (byte_budget, idle_bytes) = self.budget_snapshot();
        ObjectPoolMetrics {
            core: PoolMetrics {
                max,
                idle,
                borrowed,
                dropped_overflow: self.dropped_overflow.load(Ordering::Relaxed),
                watermark: borrowed as f64 / max as f64,
            },
            degraded: self.degraded.load(Ordering::Relaxed),
            reused,
            constructed: self.constructed.load(Ordering::Relaxed),
            pruned: self.pruned.load(Ordering::Relaxed),
            reset_panicked: self.reset_panicked.load(Ordering::Relaxed),
            panic_dropped: self.panic_dropped.load(Ordering::Relaxed),
            idle_bytes,
            byte_budget,
        }
    }

    /// 审计环回调 panic 检出数（fail-visible：回调 panic 后被摘除、环照录、池行为
    /// 不变）。与 [`PoolBase::audit_callback_panics`](crate::pool::PoolBase) 同名
    /// 同义——本件共用 `PoolAuditSink`，公开面同款呈现。
    pub fn audit_callback_panics(&self) -> u64 {
        self.sink.audit_callback_panics()
    }

    /// **投递丢弃计数**（issue#75）：实时回调投递未发生的次数（待投递 FIFO 溢出
    /// / 回调 panic 后该代次队列作废 / 订阅替换时旧代次队列作废）。与
    /// [`PoolBase::audit_delivery_drops`](crate::pool::PoolBase) 同名同义——
    /// 本件共用 `PoolAuditSink`，公开面同款呈现。**与 ring 溢出分账**。
    pub fn audit_delivery_drops(&self) -> u64 {
        self.sink.audit_delivery_drops()
    }
    /// [`PoolBase::audit_seq_exhausted`](crate::pool::PoolBase) 同名同义
    ///（G15：审计 seq `u64::MAX` 耗尽 fail-closed 的诊断读数）。
    pub fn audit_seq_exhausted(&self) -> u64 {
        self.sink.audit_seq_exhausted()
    }

    /// [`PoolBase::audit_gen_exhausted`](crate::pool::PoolBase) 同名同义
    ///（G15：订阅代次耗尽后新订阅惰性票据的诊断读数）。
    pub fn audit_gen_exhausted(&self) -> u64 {
        self.sink.audit_gen_exhausted()
    }

    /// 取走环内审计事件（随取随清；实时回调是持续观测面，本方法是批量对账面）。
    pub fn take_audit_events(&self) -> Vec<PoolAuditEvent> {
        self.sink.take_events()
    }

    /// 亲和号发放次数（诊断读侧，`#[doc(hidden)]`）：用于证明「每 (线程, 池) 只
    /// 领一次号」。**单槽亲和实现下该值会随借还次数增长**——这是本读侧唯一的
    /// 鉴别力来源（借还计数与构造计数在单槽回退时同样正确，抓不到回归）。
    #[doc(hidden)]
    pub fn affinity_issuances(&self) -> usize {
        self.next_affinity.load(Ordering::Relaxed)
    }

    /// 老化口：释放「距上次使用超过 `max_idle_age`」的 idle 对象，返回释放数。
    ///
    /// # Deprecated
    ///
    /// 用 [`Self::prune_idle_with_clock`]：时钟可注入（测试注入
    /// [`MockClock`](skeleton::clock::MockClock) 确定性推进零真实等待，生产传
    /// `SystemClock`）；本签名要求调用方自带 `Instant`，测试面只能真实 sleep
    /// 或手搓时钟，与「时钟注入」口径相悖（issue#22 退役计划）。
    #[deprecated(
        note = "use prune_idle_with_clock: inject the Clock (MockClock for deterministic tests, SystemClock in production)"
    )]
    pub fn prune_idle(&self, max_idle_age: Duration, now: Instant) -> usize {
        self.prune_idle_impl(max_idle_age, now)
    }

    /// 老化实现收口（`Instant` 入参；弃用包装 [`Self::prune_idle`] 与时钟注入
    /// 版 [`Self::prune_idle_with_clock`] 共用）。`Duration::ZERO` ⇒ 释放全部
    /// idle 对象（特判：不比时间戳直接释放——规避时钟粒度下「同一瞬间归还/
    /// 调用」的 0 龄漏放）。字节回卷用 `IdleSlot.weight` 的入池存储值——释放
    /// 路径不调钩子（issue#35：钩子在移出后 panic 曾让字节永久漏记 + 计数悬挂）；
    /// 回卷按**槽三元组**（participant × 来源 × 存储值）在片锁内逐槽完成。
    fn prune_idle_impl(&self, max_idle_age: Duration, now: Instant) -> usize {
        // ZERO 特判：不比时间戳直接释放全部（契约口径「ZERO ⇒ 释放全部」——
        // 规避时钟粒度下「同一瞬间归还/调用」的 0 龄漏放）。
        let zero_sweep = max_idle_age == Duration::ZERO;
        let mut doomed: Vec<T> = Vec::new();
        for idx in 0..self.slots.len() {
            let mut shard = self.shard_lock(idx);
            let mut i = 0;
            while i < shard.idle.len() {
                // saturating：时钟单调下 last_used 恒 ≤ now；非单调入参如实按
                // 0 龄处理，不 panic。
                let expired = zero_sweep
                    || now.saturating_duration_since(shard.idle[i].last_used) > max_idle_age;
                if expired {
                    let slot = shard.idle.swap_remove(i);
                    // 按槽三元组在片锁内逐槽回卷（预算是叶子锁，锁序同 `pop_idle`）。
                    let (w, source) = slot_weight_and_source(slot.weight);
                    self.budget_release_for(slot.participant, w, source);
                    doomed.push(slot.obj);
                    take(&mut shard.alive, 1, "universe alive");
                } else {
                    i += 1;
                }
            }
        }
        let n = doomed.len();
        self.pruned.fetch_add(n as u64, Ordering::Relaxed);
        drop(doomed); // 锁外析构（字节已随裁剪在片锁内逐槽回卷）
        n
    }

    /// 老化口（**正典口径**，Clock 注入版）：`now` 取自 udf
    /// [`Clock`] 契约——测试注入
    /// [`MockClock`](skeleton::clock::MockClock) 确定性推进（无需真实等待），
    /// 生产传 `SystemClock`（issue#22：`prune_idle` 的 `Instant` 版已弃用，
    /// 新代码一律走本口）。宿主低频老化任务（xray-frame `spawn_idle_pruner`）
    /// 走本口。
    pub fn prune_idle_with_clock(&self, max_idle_age: Duration, clock: &dyn Clock) -> usize {
        self.prune_idle_impl(max_idle_age, clock.now_instant())
    }

    /// 运行时调参（`PoolManaged::resize` 同面）：非法参数入口拒绝（`Err`，状态
    /// 不变）；缩容裁剪 idle（超限丢弃 + `dropped_overflow` 计数）；**缩容不夺
    /// 借出**——借出句柄不受影响，归还时按新边界裁决（本片 idle 满 = 丢弃 +
    /// 计数）。**不改分片数**（构造期自适应定死）；新旧 `max` / `idle_cap` 都按
    /// 片均分（`share`：各片之和恰等于配置值）。被裁件的字节按入池存储权重回卷
    /// （issue#35：释放路径不调钩子）；回卷按**槽三元组**（participant × 来源 ×
    /// 存储值）在片锁内逐槽完成。
    ///
    /// 合法中间态（doc 钉死）：裁剪逐片串行进行，并发窗口内
    /// `metrics().core.idle` 可能短暂高于新 `idle_cap`——读数如实呈现，终态收敛
    /// （裁剪完成即到新上界），不钳位（同水位线 >1.0 口径）。**收敛靠 `store`
    /// 先于裁剪 + 归还在片锁内读配额**：归还的留存裁决要么读到新值（按新配额
    /// 拒绝入片）、要么其入片被紧随其后的裁剪覆盖，两者都落到新上界之内；配额
    /// 读在片锁外则存在「旧值入片 + 裁剪已过该片」的永久击穿窗口。
    ///
    /// # Errors
    ///
    /// [`PoolResizeError`]：非法参数（拒绝路径零状态变更）。
    pub fn resize(&self, tuning: ObjectPoolTuning) -> Result<(), PoolResizeError> {
        if let Err(e) = validate(tuning.max, tuning.idle_cap) {
            self.sink.emit(PoolAuditKind::ResizeRejected);
            return Err(e);
        }
        self.max.store(tuning.max, Ordering::Relaxed);
        self.idle_cap.store(tuning.idle_cap, Ordering::Relaxed);
        // 缩容裁剪 idle：每片按「本片配额」从最冷端（front）弃起（LIFO 热件常驻）；
        // 锁外析构 + `dropped_overflow` 计数（与 `pruned` 是两个独立计数，不得
        // 混账——resize 丢弃走前者，`prune_idle` 释放走后者）。
        let shards = self.slots.len();
        let mut doomed: Vec<T> = Vec::new();
        for idx in 0..shards {
            let cap = share(tuning.idle_cap, shards, idx);
            let mut shard = self.shard_lock(idx);
            if shard.idle.len() > cap {
                let excess = shard.idle.len() - cap;
                for slot in shard.idle.drain(0..excess) {
                    // 按槽三元组在片锁内逐槽回卷（同 prune / `pop_idle` 口径）。
                    let (w, source) = slot_weight_and_source(slot.weight);
                    self.budget_release_for(slot.participant, w, source);
                    doomed.push(slot.obj);
                }
                take(&mut shard.alive, excess, "universe alive");
            }
        }
        self.dropped_overflow
            .fetch_add(doomed.len() as u64, Ordering::Relaxed);
        drop(doomed); // 锁外析构（字节已随裁剪在片锁内逐槽回卷）
        self.sink.emit(PoolAuditKind::Resized);
        Ok(())
    }

    /// 本线程的亲和片（起始片）：片号每 (线程, 池) 领一次后固定（首个领号者拿
    /// 0 号——单线程用法与旧游标起点一致，行为确定性不随线程调度漂移）。
    ///
    /// 亲和表有 `AFFINITY_SLOTS` 个槽（键 = 池地址、值 = 片号），同线程用多个池
    /// 互不覆盖；表满时覆盖 0 号槽（见 [`AFFINITY`]）。**池地址复用**（旧池析构后
    /// 新池落在同一地址）会让本线程把新池误认成旧池 ⇒ 首个号位偏移（仅影响起点，
    /// 不影响正确性与上界——片号只决定扫片起点）。
    fn home_shard(&self) -> usize {
        let key = self as *const Self as usize;
        AFFINITY.with(|c| {
            let mut table = c.get();
            for entry in &table {
                if entry.0 == key {
                    return entry.1 % self.slots.len();
                }
            }
            let slot = self.next_affinity.fetch_add(1, Ordering::Relaxed);
            // 未命中：先填空槽，无空槽则覆盖 0 号槽。
            // ponytail: 固定 4 槽线性查（热路径 ≤4 次比较，无分配）；同线程持有
            // >4 个池时它们轮流领号（起点漂移，正确性与上界不受影响）。升级路径 =
            // 按使用序淘汰最旧槽，要多一份年龄记账，先不值。
            let target = table
                .iter()
                .position(|entry| entry.0 == EMPTY_AFFINITY_KEY)
                .unwrap_or(0);
            table[target] = (key, slot);
            c.set(table);
            slot % self.slots.len()
        })
    }
    /// 扫片起点（**last-hit 提示**，issue#248 B）：本线程对该池「上次命中 /
    /// 认领 / 留存」的片；无记录时回退亲和片（[`Self::home_shard`]）。偏斜
    /// 负载下热线程的对象常驻在非亲和片（hold 超过片份额时的跨片认领与迁移），
    /// 从提示片起扫把「取回自己刚放下的件」从全片环扫缩到 1 锁命中。纯线程
    /// 本地读，无共享状态、无原子；提示只决定「起始片」，陈旧值最坏只是起点
    /// 偏移（正确性与上界不依赖它，同 [`AFFINITY`] 的失效论证）。
    fn scan_start(&self) -> usize {
        let key = self as *const Self as usize;
        let shards = self.slots.len();
        SCAN_HINT.with(|c| {
            for entry in c.get().iter() {
                if entry.0 == key {
                    return entry.1 % shards;
                }
            }
            self.home_shard()
        })
    }

    /// 记录 last-hit 提示（**只在慢路径调用**：跨片命中 / 认领成功 / 迁移留存
    /// / 插入留存到非起点片——借还快路径零 TLS 写）。无槽位时不占用（回退
    /// 亲和片起扫，正确性不依赖提示）。
    fn note_scan_hint(&self, shard: usize) {
        let key = self as *const Self as usize;
        SCAN_HINT.with(|c| {
            let mut table = c.get();
            match table.iter_mut().find(|entry| entry.0 == key) {
                Some(slot) => {
                    if slot.1 != shard {
                        slot.1 = shard;
                        c.set(table);
                    }
                }
                None => {
                    if let Some(slot) = table.iter().position(|entry| entry.0 == EMPTY_AFFINITY_KEY)
                    {
                        table[slot] = (key, shard);
                        c.set(table);
                    }
                }
            }
        })
    }

    /// 扫片移出：起始片优先、空则轮转扫其余片；锁内一并回卷本片借出数（命中即
    /// 在同一临界区完成记账）——逐片取锁、锁不嵌套。字节按**槽上三元组**
    /// （participant × 来源 × `IdleSlot.weight` 入池存储值）回卷：tiered 路径
    /// 谁的槽回谁的账（issue#35：释放路径不调钩子）。
    fn pop_idle(&self, start: usize) -> Option<(T, usize)> {
        for i in 0..self.slots.len() {
            let idx = (start + i) % self.slots.len();
            let mut shard = self.shard_lock(idx);
            if let Some(slot) = shard.idle.pop() {
                shard.borrowed += 1;
                shard.reused += 1;
                // 借出 = 不再驻留：按槽三元组回卷（与归还的 `try_take_for` 对称
                // 配平；回卷完成后对象才离开片锁）。
                let (w, source) = slot_weight_and_source(slot.weight);
                self.budget_release_for(slot.participant, w, source);
                // 跨片命中：更新 last-hit 提示——下次同池借还从该片起扫（1 锁命中）。
                if idx != start {
                    self.note_scan_hint(idx);
                }
                return Some((slot.obj, idx));
            }
        }
        None
    }

    /// 宇宙配额认领（从 `start` 片起扫、逐片取锁不嵌套）：本片 `alive` 未达**片
    /// 配额**（[`share`]）才 +1 并返回片号——并发借出下的硬上界保证（各片独立、
    /// 总和 ≤ `max`）。全片满 ⇒ `None`（降级直构，对象不入宇宙）。
    ///
    /// `max` **在片锁内读**（配额快照不许跨过临界区）：`resize` 先 `store` 新值、
    /// 再逐片加锁 ⇒ 若本片加锁发生在 `store` 之后，读到的一定是新值；陈旧快照
    /// 窗口被收到临界区内。注意 `alive` **不随缩 `max` 回溯裁剪**（缩容不夺借出，
    /// 见 [`ObjectPool::resize`]）：已认领的存活数可短时高于新 `max`（合法中间态，
    /// 随归还在新配额下收敛）。
    fn claim_growth(&self, start: usize) -> Option<usize> {
        let shards = self.slots.len();
        for i in 0..shards {
            let idx = (start + i) % shards;
            let mut shard = self.shard_lock(idx);
            let max = self.max.load(Ordering::Relaxed);
            if shard.alive < share(max, shards, idx) {
                shard.alive += 1;
                // 认领成功：last-hit 提示指向新片（归还回本片 ⇒ 下次 1 锁命中）。
                self.note_scan_hint(idx);
                return Some(idx);
            }
        }
        None
    }

    /// 配额回滚（工厂 panic，尚未交出对象）：只退宇宙存活数——`borrowed` 从未
    /// 记（`record_borrow` 只在工厂返回后调用），不得混账。
    fn unclaim_growth(&self, home: usize) {
        let mut shard = self.shard_lock(home);
        take(&mut shard.alive, 1, "universe alive");
    }

    /// 归还收口（锁 home 片一次完成记账 + 留存裁决）：借出数回卷；home 片 idle 未
    /// 达**片配额**（[`share`]）⇒ 刷新时间戳入片、返回 `None`。
    ///
    /// `weight` 由调用方在**锁外**计量后传入（入池一次性计量，issue#35：钩子只在
    /// 这一处调用，本函数与后续释放路径都不再碰用户代码）；计量 panic 的处置在
    /// [`Self::drop_handle`]——对象不入池、字节从未认领、`borrowed` / `alive`
    /// 回卷后 payload 原样传播。
    ///
    /// **迁片只发生在「归还 + home 片 idle 满」这一种情形**：轮转找仍有 idle 余量
    /// 的片迁入留存（`alive` 随件迁移、宇宙账面守恒）。按片均分 + 线程亲和下，
    /// 单线程只回自己那片，若死守本片配额则 `idle_cap / shards` 以外的额度全被
    /// 浪费（实测白丢 3/4 容量）。**迁入先记账再退 home**——账面永不低估实际存活
    /// 数，宇宙硬上界不会被击穿（代价：迁片路径多一次片锁）。全池余量为零 ⇒ 宇宙
    /// 存活数回卷、对象交回调用方锁外析构（`dropped_overflow` 由调用方记账）。
    ///
    /// 配额（`idle_cap` / `max`）**一律在目标片锁内读**：`resize` 先 `store` 新值、
    /// 再逐片加锁裁剪 ⇒ 归还要么读到新值（按新配额裁决），要么它的 push 会被紧随
    /// 其后的那次裁剪覆盖。锁外的陈旧快照没有这个收敛保证——缩容并发归还时能把
    /// idle 永久顶在新上界之外（无任何再裁剪路径）。
    ///
    /// `participant` 为重认领方（多 participant 池 = 租约声明值，兼容池 = 绑定
    /// 值，由 `drop_handle` 经 `claim_participant` 解析后传入）；认领成功随槽
    /// 存档，构成槽记账三元组之一。
    fn return_to_shard(&self, home: usize, participant: usize, obj: T, weight: usize) -> Option<T> {
        let shards = self.slots.len();
        let mut shard = self.shard_lock(home);
        take(&mut shard.borrowed, 1, "borrowed");
        let idle_cap = self.idle_cap.load(Ordering::Relaxed);
        // 字节裁决与片配额同一临界区：`try_take` 原子 check+act（失败无副作用
        // ——额度从未占住，丢弃路径无需回卷）。
        if shard.idle.len() < share(idle_cap, shards, home) {
            if let Some(source) = self.budget_admit_for(participant, weight) {
                shard.idle.push(IdleSlot {
                    obj,
                    last_used: Instant::now(),
                    weight: pack_slot_weight(weight, source),
                    participant,
                });
                return None;
            }
        }
        drop(shard); // 迁片前先放锁：逐片取锁、锁不嵌套
        for i in 1..shards {
            let idx = (home + i) % shards;
            let mut candidate = self.shard_lock(idx);
            // 迁入判定同样在候选片锁内读配额（同一收敛论证）。
            let idle_cap = self.idle_cap.load(Ordering::Relaxed);
            let max = self.max.load(Ordering::Relaxed);
            if candidate.idle.len() >= share(idle_cap, shards, idx)
                || candidate.alive >= share(max, shards, idx)
            {
                continue;
            }
            // 配额通过后才试预算（与原 `||` 短路序一致：拒收计数只数真实字节
            // 判定，不掺配额拒收）。
            let Some(source) = self.budget_admit_for(participant, weight) else {
                continue;
            };
            candidate.idle.push(IdleSlot {
                obj,
                last_used: Instant::now(),
                weight: pack_slot_weight(weight, source),
                participant,
            });
            candidate.alive += 1;
            // 迁移留存：last-hit 提示指向迁入片（下次同池借还 1 锁命中）。
            self.note_scan_hint(idx);
            drop(candidate);
            take(&mut self.shard_lock(home).alive, 1, "universe alive");
            return None;
        }
        take(&mut self.shard_lock(home).alive, 1, "universe alive");
        Some(obj)
    }

    /// 对象离开池（销毁 / `detach` 移交 / 配额回滚）：锁 home 片回卷借出数；宇宙
    /// 内对象连同宇宙存活数一并回卷（降级对象不入宇宙——两条记账路径，不得混账）。
    fn release(&self, home: usize, in_universe: bool) {
        let mut shard = self.shard_lock(home);
        take(&mut shard.borrowed, 1, "borrowed");
        if in_universe {
            take(&mut shard.alive, 1, "universe alive");
        }
    }

    /// 借出记账（工厂返回后调用）：`borrowed` 只数**真实交出**的对象——工厂 panic
    /// 的在途配额走 [`Self::release`] 回滚，不虚增借出数。
    fn record_borrow(&self, home: usize) {
        let mut shard = self.shard_lock(home);
        shard.borrowed += 1;
    }

    /// 片锁入口（**唯一取片锁口**）：debug 构建下携带本池身份做 weight 钩子
    /// 重入防呆——同池 = 递归面，跨池取锁合法（issue#117）。
    fn shard_lock(&self, idx: usize) -> MutexGuard<'_, Shard<T>> {
        lock(self.identity(), &self.slots[idx])
    }
    /// 逐片配额快照（诊断面，`#[doc(hidden)]`）：诊断、测试与基准的 per-shard
    /// quota 观测出口（issue#248 B）。O(shards) 逐片取锁，非热路径；与
    /// [`Self::metrics`] 同口径的快照语义（逐面观测、非原子复合快照）。
    #[doc(hidden)]
    pub fn shard_quotas(&self) -> Vec<ShardQuotaSnapshot> {
        let shards = self.slots.len();
        let idle_cap = self.idle_cap.load(Ordering::Relaxed);
        let max = self.max.load(Ordering::Relaxed);
        (0..shards)
            .map(|idx| {
                let shard = self.shard_lock(idx);
                ShardQuotaSnapshot {
                    idle: shard.idle.len(),
                    borrowed: shard.borrowed,
                    alive: shard.alive,
                    idle_cap_share: share(idle_cap, shards, idx),
                    max_share: share(max, shards, idx),
                }
            })
            .collect()
    }

    /// 池身份（重入防呆的比较键）：池存活期内地址唯一，且只在「钩子在场 +
    /// 片锁取锁」同一线程窗口内比较，足以区分不同池实例。
    fn identity(&self) -> usize {
        self as *const Self as usize
    }

    /// 单件字节计量（未启用字节配额的池恒 0——`weight` 与 `budget`/tiered
    /// 预算成对出现，`budget: None && tiered: None` ⇒ `weight: None`）。
    /// 调用点仅**入池计量**两处、都在片锁外：
    /// [`Self::drop_handle`]（归还计量，panic ⇒ 账目回卷后传播）与
    /// [`Self::push_inserted`]（插入计量）——值随 [`IdleSlot`] 存槽，释放路径
    /// （`pop_idle` / prune / resize / 池析构）一律用存储值，不再对已记账对象
    /// 调用户代码（issue#35）。钩子体内仍禁 acquire/insert **同一池**（重入递归
    /// 面）：调用用户钩子**之前**按活动池身份栈判重入（issue#324——锁前递归面
    /// 与间接 A→B→A 由此拦截，debug 与 release 同判）；跨池组合合法
    /// （issue#117，见 `WeightHook`）。
    fn weight_of(&self, obj: &T) -> usize {
        let Some(w) = self.weight.as_ref() else {
            return 0;
        };
        // 重入检查必须在调用用户钩子**之前**（issue#324 锁前递归面：钩子内同池
        // insert / 归还会在任何片锁之前再次到达本函数——取锁点防呆来不及拦）。
        // 活动身份栈令间接 A→B→A 同样在册；检查+推入单次 TLS 访问，逐槽标量读写。
        let _in_flight = WeightInFlightGuard::enter_checked(self.identity());
        w(obj)
    }

    /// 入池驻留字节判定：认领成功返回来源 [`ClaimSource`]（编码进 [`IdleSlot`]
    /// 的 `weight` 高位存槽，供释放路径按来源精确回卷），拒收返回 `None`
    /// （调用方按容量因丢弃、计 `dropped_overflow`），无「认领一半」形态。
    /// 无预算池路径借还热路径零新增开销；tiered 分支的 `try_take_for` 是纯
    /// 无锁原子三账本（叶子锁序安全），两预算分支构造期严格互斥。
    /// `n >= ELASTIC_W_BIT` 的合成超大计量值一律拒收——它会与 weight 高位
    /// 来源编码冲突，绝不静默截断。`participant` 由入口校验后传入（兼容池 =
    /// 绑定值，多 participant 池 = 租约声明值）。
    fn budget_admit_for(&self, participant: usize, n: usize) -> Option<ClaimSource> {
        if n >= ELASTIC_W_BIT {
            return None;
        }
        if self.budget.is_none() && self.tiered.is_none() {
            return Some(ClaimSource::Reserve);
        }
        if let Some(b) = self.budget.as_ref() {
            return b.try_take(n).then_some(ClaimSource::Reserve);
        }
        let t = self
            .tiered
            .as_ref()
            .expect("tiered claim without binding (bookkeeping bug)");
        t.budget.try_take_for(participant, n).ok()
    }

    /// 字节回卷（借出 / prune / resize 裁剪的对称面；未启用恒 0 字节，短路）。
    /// `participant` / `source` 必须与入池认领时存槽的三元组一致——tiered 路径
    /// 错配在 [`TieredByteBudget::give_back_for`] 源账下溢 fail-fast，不静默错账。
    fn budget_release_for(&self, participant: usize, n: usize, source: ClaimSource) {
        if self.budget.is_none() && self.tiered.is_none() {
            return;
        }
        if let Some(b) = self.budget.as_ref() {
            b.give_back(n);
            return;
        }
        let t = self
            .tiered
            .as_ref()
            .expect("tiered release without binding (bookkeeping bug)");
        t.budget.give_back_for(participant, source, n);
    }

    /// 池字节读数（metrics 用）：`(byte_budget, idle_bytes)`；未启用 `(0, 0)`。
    /// tiered 预算池读**全局三账本总账**（`total()` / `held()`，含其他池认领
    /// ——单一账本一处记账、池内不双记）。公开面没有按池拆分的含 elastic
    /// idle 字节读数：按池归因只有参与者 reserve 子账
    /// [`TieredByteBudget::reserved_held`] 加预算全局总账 `held()`（本返回值
    /// 口径）。
    fn budget_snapshot(&self) -> (usize, usize) {
        if let Some(b) = self.budget.as_ref() {
            return (b.total(), b.held());
        }
        if let Some(t) = self.tiered.as_ref() {
            return (t.budget.total(), t.budget.held());
        }
        (0, 0)
    }

    /// 分层字节预算观测面（Path B）：tiered 池返回其账本——兼容池 = 构造传入
    /// 的同一份 `Arc`，多 participant 池 = 构造内部创建的那份；非 tiered 池
    /// `None`。设计稿 v3 §5 实验主判据（`reserved_held(p)` 轨迹）经此读取。
    pub fn tiered_budget(&self) -> Option<&Arc<TieredByteBudget>> {
        self.tiered.as_ref().map(|b| &b.budget)
    }
}

impl<T> Drop for ObjectPool<T> {
    /// 池析构的字节回卷（bd udf-frame-m34）：idle 槽里的对象随池一起析构，它们
    /// 占住的预算额度必须同时还给 [`ByteBudget`]——共享 `Arc<ByteBudget>` 时，
    /// 否则这部分额度**永久不可用**（直到进程结束），后续池只能看到更小的上限。
    ///
    /// 纪律：未启用字节预算的池**零行早退**（`budget: None` ⇒ 字段随后照常
    /// 析构，借还路径与本路径都不产生额外开销）；逐片取锁、**锁不嵌套**（预算锁
    /// 是叶子锁，回卷在所有片锁释放后做一次）；对象**锁外**析构，字节按
    /// `IdleSlot.weight` 的入池存储权重回卷——**不调 weight 钩子**（issue#35：
    /// 释放已记账对象不再跑用户代码）。
    ///
    /// 片锁这里**直取**而不走内部 `lock` 助手：后者的 debug 重入防呆是「钩子体内再取
    /// 同一池片锁 ⇒ 自死锁」的检出，而析构期既无并发借用（`Pooled` 借住池、
    /// `Owned` 持 `Arc`），也不存在「钩子还在跑」的窗口；经 `lock()` 反而会让
    /// 「钩子体内 drop 掉另一个池」这种无死锁的合法路径误报 panic——析构期
    /// panic 不可接受。
    ///
    /// **中毒片照样取回**（`PoisonError::into_inner`）：片锁中毒的来路只剩本
    /// crate 自己的记账 fail-fast（`take` 下溢断言等片锁内 panic；issue#35 起
    /// `weight` 钩子只在入池计量、不在片锁内跑，不再是毒源）。此时数据可不可信
    /// 已无关，**账本必须归还**（否则就是 bd udf-frame-m34 修过的「额度永久
    /// 不可用」在异常路径上复现）；若析构正好发生在 unwind 中，沿用 `lock()` 的
    /// panic 还会升级成**进程 abort**。这里**只**处理 `PoisonError`，其余 panic
    /// 照常传播——禁 `catch_unwind` 吞一切，那会静默掩盖真实 bug。
    fn drop(&mut self) {
        if self.budget.is_none() && self.tiered.is_none() {
            return;
        }
        for shard_mutex in &self.slots {
            let doomed = {
                let mut shard = shard_mutex
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                std::mem::take(&mut shard.idle)
            };
            for slot in &doomed {
                // 按槽三元组回卷（此处置已在片锁块外——doomed 已整体摘出）。
                let (w, source) = slot_weight_and_source(slot.weight);
                self.budget_release_for(slot.participant, w, source);
            }
            drop(doomed); // 锁外析构
        }
    }
}

impl<T> PoolManaged for ObjectPool<T> {
    type Metrics = ObjectPoolMetrics;
    type Tuning = ObjectPoolTuning;

    fn resize(&self, tuning: ObjectPoolTuning) -> Result<(), PoolResizeError> {
        ObjectPool::resize(self, tuning)
    }

    fn metrics(&self) -> ObjectPoolMetrics {
        ObjectPool::metrics(self)
    }

    fn subscribe_audit(&self, f: impl FnMut(&PoolAuditEvent) + Send + 'static) -> PoolAuditTicket {
        self.sink.subscribe_audit(AUDIT_RING_DEFAULT_CAP, f)
    }
}

/// 借出句柄（RAII）：[`Deref`](std::ops::Deref)/[`DerefMut`](std::ops::DerefMut)
/// 到 `T`（**改参数即复用**的主能力）；**Drop 即归还**（禁手动还）。
///
/// 归还语义（正常对象）：`OnReturn` 相位先锁外调 reset（panic ⇒ 丢弃不入
/// idle，禁 abort，记 `reset_panicked`——与容量因的 `dropped_overflow` 不混账），
/// 再判保留——**优先回 home 片**（借出时的片，LIFO 热件常驻）；
/// home 片 idle 未达**片配额**（`idle_cap` 按片均分、**在片锁内读**：与并发
/// [`ObjectPool::resize`] 无陈旧快照窗口）即入片 + `audit Returned`；
/// home 片满则**迁入有余量的片**（`alive` 随迁、账面守恒）；全池余量为零才丢弃 +
/// `dropped_overflow` +1 + `audit OverflowDropped`。降级对象归还直接释放（不进
/// idle、不计宇宙、无审计事件——降级面经 `metrics.degraded` 表达）。
///
/// **panic unwind 中析构**（r2d2 #31 防御）：不调 reset、不回池，对象销毁 +
/// `panic_dropped` 留痕（语义 11，见模块文档「unwind 感知归还」节）。跨
/// `'static` 边界（任务闭包/线程）：本句柄借用池、非 `'static`，带不进
/// `'static` 闭包——要归还就换 [`ObjectPool::acquire_owned`]（句柄自带 `Arc`，
/// 见 [`Owned`]），不要复用了就 [`Pooled::detach`] 永久移交。
pub struct Pooled<'p, T> {
    pool: &'p ObjectPool<T>,
    /// 借出时的片（归还亲和：LIFO 热件常驻热缓存）。
    home: usize,
    slot: Option<T>,
    degraded: bool,
    /// 租约 participant（仅多 participant 路径填充；单 participant 路径保持 0
    /// 避免无谓写——归还重认领在兼容池恒用绑定值，见 `claim_participant`）。
    participant: usize,
}

impl<'p, T> Pooled<'p, T> {
    /// 交出所有权：对象彻底脱离池生命周期，调用方最后一个持有者放手即析构
    /// （池不钉住该对象，宇宙配额随件回吐）。
    pub fn detach(mut self) -> T {
        let obj = self
            .slot
            .take()
            .expect("pooled slot empty before detach (bookkeeping bug)");
        self.pool.release(self.home, !self.degraded);
        // 所有权已移交，归还路径不再运行（禁再回池）。
        std::mem::forget(self);
        obj
    }
}

impl<T> std::ops::Deref for Pooled<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.slot
            .as_ref()
            .expect("pooled slot empty before drop (bookkeeping bug)")
    }
}

impl<T> std::ops::DerefMut for Pooled<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        self.slot
            .as_mut()
            .expect("pooled slot empty before drop (bookkeeping bug)")
    }
}

impl<T> Drop for Pooled<'_, T> {
    fn drop(&mut self) {
        let obj = self
            .slot
            .take()
            .expect("pooled slot empty on drop (bookkeeping bug)");
        self.pool
            .drop_handle(self.home, self.participant, self.degraded, obj);
    }
}

/// `'static` 借出句柄（[`ObjectPool::acquire_owned`] 产出）：与 [`Pooled`] **同语义、
/// 同记账、同 Drop 路径**（共用 `drop_handle`），差别只在**自持
/// `Arc<ObjectPool>` 而非借用** ⇒ 可进 `tokio::spawn` 闭包 / `Bytes::from_owner`
/// 的所有者等 `'static` 位（这些位置的归还点是任意线程的引用计数归零，不可能借用
/// 池）。代价 = 每轮一次 `Arc` 增删。
///
/// **Drop 语义与 [`Pooled`] 逐条相同**：`OnReturn` 相位先锁外 reset（panic ⇒ 丢弃，
/// `reset_panicked` 留痕，禁 abort）→ 优先回 home 片 → 满则迁片 → 全池余量零才
/// 丢弃（`dropped_overflow`）；panic unwind 中析构不 reset 不回池
/// （`panic_dropped`）；降级件归还即释放。**池不再先于句柄死**——`Arc` 让池活到
/// 最后一个句柄放手，句柄永不悬垂（借用形态里这条性质反过来由编译期保证）。
pub struct Owned<T> {
    pool: Arc<ObjectPool<T>>,
    /// 借出时的片（归还亲和；跨线程 Drop 也回这一片）。
    home: usize,
    slot: Option<T>,
    degraded: bool,
    /// 租约 participant（仅多 participant 路径填充；单 participant 路径保持 0，
    /// 同 [`Pooled`]；本切片不提供 `acquire_for_owned`）。
    participant: usize,
}

impl<T> Owned<T> {
    /// 交出所有权（同 [`Pooled::detach`]）：宇宙配额随件回吐，对象彻底脱离池生命
    /// 周期。`slot` 置空后本句柄的 `Drop` 只释放那份 `Arc`（不重复归还）。
    pub fn detach(mut self) -> T {
        let obj = self
            .slot
            .take()
            .expect("owned slot empty before detach (bookkeeping bug)");
        self.pool.release(self.home, !self.degraded);
        obj
    }
}

impl<T> std::ops::Deref for Owned<T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.slot
            .as_ref()
            .expect("owned slot empty before drop (bookkeeping bug)")
    }
}

impl<T> std::ops::DerefMut for Owned<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.slot
            .as_mut()
            .expect("owned slot empty before drop (bookkeeping bug)")
    }
}

impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        // detach 后 slot 已空：这里只让那份 `Arc` 正常释放（禁 mem::forget——那会
        // 漏掉一次强引用计数，池永不析构）。
        if let Some(obj) = self.slot.take() {
            self.pool
                .drop_handle(self.home, self.participant, self.degraded, obj);
        }
    }
}

#[cfg(test)]
mod scan_hint_unit_tests {
    use super::*;

    /// 判别 `note_scan_hint` 在槽位已存在时的写回：第二次写入新片号后 `scan_start`
    /// 必须返回新片号（修复前 `Some` 分支只改栈拷贝，此断言必红）。
    #[test]
    fn scan_hint_updates_on_subsequent_notes() {
        let pool = ObjectPool::new(16, 8, || Vec::<u8>::with_capacity(16));
        let home = pool.home_shard();
        let s1 = (home + 2) % 8;
        let s2 = (home + 5) % 8;
        pool.note_scan_hint(s1);
        assert_eq!(pool.scan_start(), s1, "first hint recorded");
        pool.note_scan_hint(s2);
        assert_eq!(
            pool.scan_start(),
            s2,
            "hint must follow subsequent updates, not stay frozen at {s1}"
        );
    }

    /// 认领与留存交错更新后提示仍指向最近片（同线程多次跨片迁移场景）。
    #[test]
    fn scan_hint_tracks_repeated_shard_moves() {
        let pool = ObjectPool::new(16, 8, || Vec::<u8>::with_capacity(16));
        let h = pool.home_shard();
        pool.claim_growth(h);
        pool.note_scan_hint(h);
        for step in 1..=8 {
            let target = (h + step * 3) % 8;
            pool.note_scan_hint(target);
            assert_eq!(pool.scan_start(), target, "step {step} hint drifted");
        }
    }
}
