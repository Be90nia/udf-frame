# G18 Cache：锁外 Eq/V::clone 与 owned remove 契约并存设计验证（GH#271 / bd udf-frame-h7jl）

- 状态：设计验证完成（原型 + 确定性测试 + loom 模型 + OLD↔NEW 配对测量）
- 日期：2026-12-13；执行：Design271（只读验证 + 隔离副本原型，主线零改动）
- 原型与原始产物：`verify/2026-12-13-wave2/271-prototype/`（`old/`=HEAD 原样、`new/`=原型、
  `results/`=配对原始数据与分析脚本；verify/ 不入库）
- 推进记录：GH issue #271 评论（Design271 推进方案 + 本结论摘要）

## 0. 裁决（三出口）：**契约层完全可行；性能层全臂负收益——不建议现在实施**

- **可行（结构性证据在案）**：`Eq` 与 `V::clone` 锁外化可以与「`remove`/`pop_lru`
  移动出 owned `V` 且不需 `V: Clone`」**同时成立**。#251 时代的 Arc 化否决
  （「并发读者持 Arc 克隆期间 `try_unwrap` 必失败」）的漏洞在于它假设了
  「不等待」——引入**锁外排水等待**（强计数归 1 后 `try_unwrap`）后，否决
  不再成立。这是本次验证的核心结论：**不存在契约层的不可能性，只存在成本**。
- **不可取（当前证据下）**：在本机（Windows / 8 线程 / std Mutex / 64 键）
  的 OLD↔NEW 交替配对 ≥12 轮协议下，**全部 19 个臂位 NEW 慢**（无一中立、
  无一更快）：cheap 命中 3.6x、miss 2.5x、昂贵 Eq/Clone 面 +4~14%，
  remove p50 13x。按 issue 失败判据（噪声地板内记 INCONCLUSIVE、不得升
  Perf 分），本案是**可测退步**，故裁决为「不实施」，D-251-1 建议维持
  「`Eq`/`V::clone` 锁内 + 显式契约文档」现状。
- **何时重开**：采用方出现「锁内用户代码是实证瓶颈」的场景时本设计可直接
  复用——具体触发条件见 §8。

## 1. 现状盘点：锁内操作差集（issue 步骤 1）

`std-ext/src/cache.rs`（HEAD=dbcabbb）共享面单一 `Mutex<LruCore>`。**已在锁外**
（历次收口的成果，本设计不回退任何一条）：

| 用户代码面 | 状态 | 机制 |
|---|---|---|
| `K::Hash`/`Q::Hash` | 锁外 | #251 预哈希索引（指纹取锁前算好） |
| `K::clone` | 结构性消失 | #251 预哈希后 map 无键副本 |
| `K::drop`/`V::drop` | 锁外 | #71 退休批（解锁后析构） |
| `Clock::now_instant` | 锁外 | #101（锁内只消费不可变时间值） |
| 遥测事件订阅者 | 锁外 | #203（解锁且退休析构后发） |

**仍在锁内**（本设计针对的差集）：

| 用户代码面 | 位置 | 契约要求 |
|---|---|---|
| `K::Eq`/`Q::Eq`（Borrow 面） | `lookup` 链上全键比较：get/peek/contains/remove/insert 覆盖判定、TTL expire 判定 | 快、不 panic、不得重入 |
| 读路径 `V::clone` | `SyncLruCache::get`/`peek`、`SyncTtlCache::get`/`peek`（共 4 调用点） | 快、不 panic、不得重入 |
| （超出本票范围，列示诚实）`K::Debug`/`V::Debug` | 共享面 `Debug` impl 在锁内格式化 | 同上 |

单线程面（`LruCache`/`TtlCache`）无锁，不在本票范围（原型未改其语义，仅随
槽布局 Arc 化做了等价改写）。

## 2. 候选状态机（issue 步骤 2）

### 2.1 机制总览（原型实现 = 本节的可执行版本）

- **槽布局**：`Slot { key: Option<Arc<K>>, value: Option<Arc<V>>, gen: u64, …原有链字段 }`。
  `Arc` 是「零 unsafe 纪律下唯一能让键/值在锁外被安全触达」的共享所有权形态
  （行内 V + 引用会随 `take()` 移动悬垂；裸指针违反零 unsafe）。
- **键侧（Eq 锁外）= 乐观快照 + 世代验证**：锁内收集同指纹候选
  `(槽号, 世代, Arc<K>)`（栈内联 4 槽，稳态链长 1 ⇒ 零堆分配；超出=同指纹
  攻击面降级 heap Vec）+ 当时**变更纪元**（`epoch`：任何 mutator 在锁内 +1）
  → 释放 core 锁 → 用户 `Eq` 逐候选（命中即停）→ 重新取锁验证
  `(槽 live ∧ gen 未变)`。**gen 未变 ⇒ 键对象同一**（live 期间键字段不可变：
  覆盖保留旧键对象、摘除与 gen 自增同临界区）⇒ 无需指针比对、无 ABA 面。
  **miss 终局化**：提交时 `epoch == 快照 epoch` ⇒ 候选集未变 ⇒ 锁外 miss 直接
  成立（insert 的无双插竞态由此闸保证）；epoch 变了 ⇒ 重试整轮。
- **值侧（clone 锁外）= 读者租约 + 排水器**：租约 = 值 `Arc` 的强引用克隆，
  在验证通过的同一临界区内发放（与 touch/过期判定原子 ⇒ 线性化点合一）；
  `V::clone` 在锁外执行，RAII `LeaseGuard` 归还租约（panic/unwind 经 Drop 保
  障归还得失）。**强计数即租约计数**——issue 提问的「reader count + Condvar」
  与「Arc strong-count」两方案在此合流为同一机制：计数取 Arc 强计数，通知走
  Condvar（Mesa monitor；无轮询、无忙等、无上界自旋）。
- **退休排水**：remove/pop_lru/覆盖/TTL 到期/容量淘汰把值 `Arc` 摘下后**不持
  core 锁等待**强计数归 1（只剩退休持有者），然后 `try_unwrap` 交还 owned `V`。
  归 1 后不可能再有新租约（退休槽已从索引/LRU 摘除，不可达 ⇒ 强计数只减不增）
  ⇒ `try_unwrap` 恒成功。键 `Arc` 无需排水：快照租约自然延命，K 在最后一个
  快照释放时析构（仍在锁外）。

### 2.2 槽状态迁移表

| 迁移 | 触发（均在 core 锁内） | 动作 |
|---|---|---|
| FREE(g) → LIVE(g+1) | insert_new 取槽 | 挂桶链/LRU、`gen+=1`（重用槽继续累加）、新 `Arc<K>`/`Arc<V>` |
| LIVE(g) → LIVE(g) | 覆盖提交 | `value.replace(Arc::new(v))`、touch、**gen 不变**（键对象同一） |
| LIVE(g) → RETIRING(g+1) | remove/pop_lru/淘汰/过期/retain 摘除 | 双链摘除 + 键值 `take()` + `gen+=1` + epoch+1 + 入 free |
| RETIRING → FREE | 同临界区（无中间态） | 摘除提交即完成；之后仅剩排水（core 锁外） |

> RETIRING 不需要独立长态：摘除与 gen 自增在同一临界区完成，排水发生在
> core 锁外、只涉及 `Arc` 所有权，不触及槽结构。这是与 issue 候选文案
> 「标记 retired 后释放锁等待」的一个实现简化——语义等价，状态更少。

### 2.3 不变量与攻击面消解（issue 要求的四条 + 两条补充）

| 不变量 | 机制 | 证伪面（何处会破） |
|---|---|---|
| **无 ABA** | 验证含 `gen`：槽号重用必经 RETIRING（gen+1）；快照 gen 过期必失败。地址重用攻击不成立（gen 已覆盖） | 若未来允许「不摘除就地换键」的 mutator，则 gen 不再充分——须同临界区 gen+1 |
| **无双重析构** | 值唯一所有权：槽 1 份（live）或退休件 1 份 + 读者租约 n 份（n 在退休时冻结，只减不增）；析构 = 最后一份 Arc drop | 引入第二份「槽侧 Arc 克隆」即破——任何 mutator 不得 clone 槽值 |
| **无 reader 泄漏** | 租约 = RAII `LeaseGuard`（Drop 归还）；panic/unwind/cancel/早退路径全走 unwind Drop；无 detach 面 | 手工 `mem::forget` 租约——类型系统外，与今日「手工 forget 守卫」同级风险 |
| **无 use-after-retire** | 读者只经 `Arc` 触达值；值析构=排水后 `try_unwrap`；退休槽不可达 ⇒ 无新租约源 | 任何绕过 `Arc` 的裸引用/指针访问即破（零 unsafe 纪律封死） |
| **线性化/TTL 无 stale**（补充） | touch/hits/租约发放/摘除/到期判定全在验证成功的同一临界区；重试无副作用（无 touch、无计数、无事件）；验证临界区内重查 `expires <= now`（不可变时间快照锁外取样不变） | 若把租约发放移出验证临界区，出现「租约在已退休值上」窗口 |
| **锁序无环**（补充） | monitor 是叶锁：等待者从不持 core 排水；读者退出只在「已释放 core」后取 monitor | 任何「持 monitor 取 core」路径即破（现原型无此路径） |

### 2.4 HashDoS 姿态（不倒退声明）

链走锁内整数遍历（+每候选一次 Arc 计数+1，非用户代码）不可免，与现状同阶；
用户 `Eq` 从「锁内串行」变「锁外并行」——同指纹攻击下**全体缓存用户的串行化
内容减少**，攻击面不扩大。快照栈内联 4 槽，溢出降级 heap（攻击面行为=今日
链长线性，无新增）。

## 3. 关键交错验证（issue 步骤 3）

三重验证面（原型 `new/std-ext/tests/`）：

1. **确定性握手测试**（`cache_lockout_271.rs`，6 条全绿；**结构性证据**，非
   try_lock 瞬时探针）：用户 `Eq`/`V::clone` 内嵌 mpsc 门，把另一线程的
   remove/insert/到期操作钉进用户代码执行窗口：
   - `eq_blocked_remove_completes_inside_eq_window`：remove 在 Eq 放行前完成
     ⇒ Eq 在 core 锁外（若在锁内，此序结构性不可能）；
   - `clone_window_remove_drains_then_returns_owned`：clone 未放行时 remove
     不得返回（排水），放行后交还 owned V；
   - `clone_panic_releases_lease_and_remove_succeeds`：clone panic → unwind
     归还租约 → remove 照常完成（**不再投毒**，见 §4）；
   - `ttl_expire_with_inflight_reader_drains_then_miss` / 
     `overwrite_with_inflight_reader_reader_sees_old_value`：到期/覆盖排水语义；
   - `owned_remove_pop_lru_require_no_v_clone`：**编译期证明** remove/pop_lru
     无 `V: Clone` bound。
2. **loom 模型检查**（`loom_cache_271.rs`，3 模型全绿，preemption bound 4
   内穷举）：get-vs-remove、get-vs-get（租约重叠）、remove-vs-remove（世代
   防重用 ABA）。cache.rs 经 `#[cfg(loom)]` import 交换直接驱动真实实现
   （loom 为 optional 依赖 + 同名 feature 门，tokio 同款手法）。
   **局限如实声明**：bound 4 是削减态（非全状态空间）；TTL 面未建模
   （`Instant` 非 loom 类型，TTL 交错由握手测试 T4 确定性覆盖）。
3. **全量回归**：原型跑通 std-ext 全套 494 测试（209 lib + 集成）零红——
   仅四处契约钉子按新契约翻转（4 个锁边界探针改断言「锁外」、1 个 poison
   测试段改「clone panic 不投毒」、alloc 锚拆为「get 命中零分配 + 覆盖插入
   1 分配/键」），翻转明细见 §6。

**交错覆盖对照**（issue 列举 → 验证面）：get-vs-remove→握手 T2 + loom 模型 1；
get-vs-evict→线性化论证（摘除/租约同临界区序，返回刚被逐值=get 线性化在前，
与今日互斥序下的可观察行为等价）；Eq-vs-replace→乐观验证（覆盖不换键对象，
gen 稳定，验证通过后读当前值=覆盖后线性化）；clone panic-vs-remove→握手 T3；
多 remove→loom 模型 3（同键恰一方 Some）；TTL expire-vs-get→握手 T4 +
验证临界区重查 expires。

## 4. remove/pop_lru 在途读者时的等待/取消/panic 语义（issue 步骤 4）

- **等待不在 core 锁下**：摘除提交（双链摘除 + gen+1 + 持有值 Arc）在验证
  临界区内完成；排水等待持 monitor（叶锁），core 全程空闲。
- **上界**：排水时长 ≤ 退休时冻结的在途租约各自的 `V::clone` 时长之和（单读
  者情形 = 该读者 clone 剩余时长）。读者只减不增 ⇒ 无活锁。**与今日对比**：
  今日 remove 阻塞在 mutex 上 = 等锁内 clone 完成，等待对象与量级相同——
  「remove 等 in-flight clone」不是新语义，只是换了等待点。**改善**：今日等
  锁期间**全体**操作阻塞；新设计只有同条目的 mutator 与该 remover 排队。
- **panic 面（契约改善，已钉测试）**：今日 `V::clone` 锁内 panic → 投毒 core
  → 后续访问全部 fail-fast。新设计 clone panic 在锁外 → core 不投毒 → 租约
  经 unwind Drop 归还 → remove 照常完成。用户代码 panic 一律不投毒（与 #71
  析构面同向归一）；临界区**簿记** panic 仍投毒 fail-fast，不弱化。
- **取消**：std 线程无外部取消面；scope/取消协程场景下租约仍是 RAII（Drop
  在 unwind 中运行），与今日 mutex guard 同级。
- **重入（自等待，如实声明）**：`V::clone` 内调**同 key** `remove` → remove
  排水等待**自身线程持有的租约** → 死锁（今日同类违规 = mutex 自死锁，同 hang
  后果，不同机制）。clone 内调**同 key** `get` → 递归租约叠计，恒定重入则栈
  溢出（今日 = mutex 自死锁；**后果变化须文档化**：hang → abort，更响但更硬）。
  clone 内调**其他 key**：今日死锁；新设计成功（真改善）。「不得重入同一缓存」
  契约**保持必要**；可选缓解（未实现，列为设计项）：新增 `try_remove` 返回
  busy 态供调用方显式处理——additive API，不动既有 remove 签名。

## 5. 配对测量（issue 步骤 5/6）

**协议**：同会话 OLD↔NEW 二进制交替配对（两份独立 `git archive` 副本 + 独立
`CARGO_TARGET_DIR`，bench 文件逐字节相同，公开 API 面）；每臂 12 轮、AB/BA
平衡（轮序×臂序奇偶定先后）；单轮墙钟/总 op 数（无线程创建污染：barrier
起跑）；判据方向无关（同号轮 ≥9/12 且中位偏离 1 超 IQR 半宽 ⇒ 定向，否则
INCONCLUSIVE）。原始数据 `results/raw.txt`，分析 `results/analyze.py`。

**结果**（i9 级 Windows、std Mutex、64 键、criterion 之外自建计时；全部臂位
同号轮 9-12/12，判定结论性）：

| 臂 | t | OLD ns/op | NEW ns/op | 比值 | 判定 |
|---|---|---|---|---|---|
| hit cheap Eq + cheap Clone | 1 | 21.6 | 77.8 | **3.59x 慢** | NEW slower |
| 同上 | 4 / 8 | 21.6 / 27.1 | 85.3 / 97.7 | 3.9x / 3.6x 慢 | NEW slower |
| hit cheap Eq + 4KiB Clone | 1 / 4 / 8 | 125-166 | 182-235 | +42~53% | NEW slower |
| hit 512B Eq + cheap Clone | 1 / 4 / 8 | 470-476 | 507-533 | +8~12% | NEW slower |
| hit 512B Eq + 4KiB Clone | 1 / 8 | 594 / 709 | 648 / 810 | +9~14% | NEW slower（t4 INCONCLUSIVE） |
| miss cheap Eq | 1 / 4 / 8 | 15-16 | 37-41 | **2.5x 慢** | NEW slower |
| miss 512B Eq | 1 / 4 / 8 | 438-444 | 455-482 | +4~9% | NEW slower |
| remove 热点（4 读者+remover） | 4 | p50 100ns / p99 ~12µs | p50 1300ns / p99 ~15µs | p50 13x 慢 | NEW slower |

**成本解剖**（为何处处更慢）：

1. **固定税 ≈ +56ns/op**：双取锁（快照 + 提交）+ 快照候选 Arc 计数 + 租约
   Arc 计数 + monitor 锁一次（租约归还）。cheap 臂被它完全支配（21.6→77.8）。
2. **昂贵的用户代码只摊薄、不翻转税**：4KiB clone（~500ns）或 512B Eq
   （~450ns）只把比值压到 +4~14%——因为**今日锁内串行的用户代码在这些争用
   度下并不是吞吐瓶颈**（4-8 读者、单锁、临界区本就短），锁外化的并行收益
   无处兑现。
3. **remove p50 13x**：热点 churn 下乐观协议重试多轮（快照→验证失败的循环）
   是主因；p99 与今日同阶（都是等 in-flight clone）。这实证了 §2 声明的
   「对抗性 churn 可饥饿读者/重试饥饿」风险在**非对抗的普通并发**下也已可见。
4. **miss 2.5x**：miss 路径也要双取锁（miss 终局化需要 epoch 复核），今日单取锁。
5. 分配面：get 命中保持零分配（快照栈内联+租约计数）；每条目 +1 分配
   （insert `Arc::new(v)`）；覆盖插入 +1 分配/次。已按新 profile 更新 alloc 锚。

> 测量诚实性声明：单轮墙钟较短（cheap 臂 ~20ms/线程），但 12 轮同号 + IQR
> 半宽 ≪ 偏离量 ⇒ 方向结论性；绝对数值只在本机本负载下成立。**未测变体**：
> 「仅租约（clone 外移），Eq 留锁内」——固定税推算可砍掉快照/重试的一半
> （约 -25~35ns/op），但仍是净正税，且收益兑现条件同上（clone ≫ 税）；
> 本票时间帽内未实现该变体，不以其数字为据。

## 6. 契约取舍表（若未来采纳，须一并接受的全部变化）

| # | 变化 | 性质 |
|---|---|---|
| 1 | `V::clone`/`K::Eq` panic 不再投毒（原样爆出，缓存照常可用） | 改善 |
| 2 | clone 重入其他 key 不再死锁 | 改善 |
| 3 | clone 重入同 key get：死锁 → 递归至栈溢出 | **后果变硬（hang→abort），须文档** |
| 4 | remove/pop_lru/覆盖/到期 latency 含排水等待（上界=在途读者 clone 时长） | 中性（等待对象与今日同，等待面变窄） |
| 5 | 全部读臂固定税 +4%~260%（负载相关，本机实测 §5） | **净退步** |
| 6 | 每条目 +1 堆分配（值 Arc）；覆盖插入 +1/次 | 登记 |
| 7 | 乐观重试在持续 churn 下可饥饿（非对抗负载已测得 remove p50 13x） | 风险显性化 |
| 8 | `K::drop` 析构时机延至最后快照释放（仍在锁外，无 use-after-free） | 中性 |
| 9 | 事件（淘汰/过期/purge）发出时刻延至各自排水完成（顺序不变） | 中性 |

## 7. 部分可行子目标（若只取一半）

- **仅 Eq 外移**（快照+世代+epoch，值保持行内、读路径锁内 clone）：保留
  「remove owned V 无 Clone」零成本不动；代价=双取锁+快照税（≈ miss 臂的
  2.5x 与 hit 臂的大部分固定税仍在）+ 乐观重试面。收益兑现条件=Eq ≫ 税
  （本机 512B Eq 仅摊到 +8%）。**独立可达成，但纯负收益概率高**。
- **仅 clone 外移**（Arc 值 + 租约 + 排水，Eq 留锁内）：单取锁保持；固定税
  减半推算（未测）；收益条件=V::clone ≫ ~30ns。**独立可达成**；owned remove
  契约由排水器保住（这是本设计对 #251 否决记录的实质修正，**不依赖** Eq 外移）。
- 两个子目标的收益均被同一事实压制：**共享面今日的临界区很短**，锁内用户
  代码在这些负载下未构成串行化瓶颈。锁外化的正确触发器是「采用方出现 µs 级
  Eq/clone 或高读争用」的实证，而非「契约洁癖」。

## 8. 何时推翻本结论（证伪条件）

1. 采用方基准显示锁内 `Eq`/`V::clone` 占缓存读路径 wall ≥30%（例如 µs 级
   加密比较/深拷贝），且读并发 ≥8——届时重跑 §5 协议，昂贵臂的并行收益
   可翻转比值（税恒定，收益随用户代码成本线性增长：**只要用户代码 ≈ 1µs，
   +56ns 税即摊薄至 <6%**，再高则 NEW 反超）。
2. 分片/多锁读面落地（读不再共享单锁）：今日「锁内串行」的前提消失，
   Eq 外移的争用收益才存在。
3. `std Mutex` 在目标平台变得昂贵（自定义内核/无 futex 环境）：双取锁税
   上升，结论会进一步偏向「不实施」，但排水机制本身的正确性结论不变。
4. 若引入 `V: Clone`（破坏性窗口）允许 Arc 语义直读：租约/排水可简化，
   重新评估。

## 9. 产物清单

- 本设计文档（主树唯一可写件）：`docs/audit/cache-lockout-design.md`
- 原型（隔离副本，不入库）：`verify/2026-12-13-wave2/271-prototype/new/`
  - `std-ext/src/cache.rs`：候选状态机完整实现（Arc 槽 + gen/epoch + 快照
    乐观协议 + Drain/LeaseGuard 排水器 + loom import 交换）
  - `std-ext/tests/cache_lockout_271.rs`：确定性握手测试 ×6（全绿）
  - `std-ext/tests/loom_cache_271.rs`：loom 模型 ×3（全绿，bound 4）
  - `std-ext/benches/cache_lock_bench.rs` + `results/run_driver.sh` +
    `results/analyze.py` + `results/raw.txt`：配对测量链
  - 测试翻转钉子：4 探针（Eq/clone 锁外断言）、poison 段（clone panic 不投毒）、
    alloc 锚（get 命中零分配 / 覆盖插入 1 分配）
- 基线（HEAD 原样 + 同一 bench 文件）：`verify/2026-12-13-wave2/271-prototype/old/`
- GH 评论：#271 推进方案（开工前）+ 结论摘要（本报告完成后）
