【(i/6)】
# 候选 X 修订版 r4：A+B+C（X-BLOCK-1..6 闭合）

**票**：#337 · 候选 X · 第四轮修订
**触发**：第三轮复核（2026-12-22 04:16）判第三轮版（r3）RETURN FOR REDESIGN — 6 阻断项。本文件逐项闭合 X-BLOCK-1..6；r3 原文不动，本文自足（承重的被继承结论均在文内给出一行摘要）。
**边界**：#52/#109 冻结正文不动；方案 2 协议单与统一预注册单不动（本文对预注册只提需求清单，合并权在预注册持有人）；零产品码改动、零采数。
**基线**：HEAD `cc27ef2` 树净。MSRV 1.87 / pinned 1.96.0；纯 std 零依赖（ADR-0007）不触。
**记账定位（沿用 r3，全文强制）**：X = cancel latency 优化 / 关键路径转移；禁称「总成本 O(1)」（定理 B′ 不变——其结论：无广播原语 + W 无上限 + 不为墓碑多醒一拍的约束下，受影响 parked worker 的唤醒发出操作数下界 Θ(K)，只可在 cancel 调用窗内外之间选址；X 走唯一合法出口 E5 = 协调者异步传播）。
**证据强度标注**：全部判定按 证明 / 论证 / UNVERIFIED 标注；UNVERIFIED 升级表见 §6。

## §0 交付映射（BLOCK-N → 修复章节 → 测试规格）

| BLOCK | 指控一句话 | 修复章节 | 修复机制一句话 | 测试规格 | 账目更新 |
|---|---|---|---|---|---|
| X-BLOCK-1 | 启动窗 `drained` 追平吞 hint + 协调者无构造屏障 ⇒ 确定性丢通知 | §3.1 | 惰性启动 + 句柄发布屏障（worker 存在 ⇒ 协调者已发布）+ 游标基线 0（双层：屏障承重、基线兜底） | T-X8a / T-X8b / T-X14 | §4 表 B worker/启动行 |
| X-BLOCK-2 | 同一把 registry 锁串行全部 shard；每 shard 扫全量 R ⇒ 并行与复杂度声称不成立 | §3.2 | 真分片 registry（每 shard 独立 `Mutex<Vec>`）+ 两段式扇出（锁内只克隆句柄、锁外 unpark） | T-X9 | §4 表 A 全表重算 |
| X-BLOCK-3 | 空堆无限期 park 在过载下无界 ⇒ liveness 失败 | §3.3 | 路线 (a)：None 分支 `park_timeout(backstop T)` 作 liveness 兜底（epoch 通知仍是正确性机制）；Some 分支锚 deadline 有界；零 timeliness 合同修订 | T-X10 / T-X10b | §4 表 B idle 行 + §3.3 rustdoc 披露 |
| X-BLOCK-4 | immortal registry = O(累计 spawn) 无界驻留 | §3.4 | 有界驻留：EXITED 门控压缩（注册线程在属主 shard 锁内 retain）+ Arc 所有权纪律（不变式 R1–R5，无 UAF/无 ABA）；撤销 immortal + P-X2 | T-X11a / T-X11b | §4 表 B 驻留行 + prereg CX-mem |
| X-BLOCK-5 | close 伪代码 `join_workers()` 与现有 API 冲突 | §3.5 | close 重写：直扫唤醒 worker + 关闸 + framework_join（join-once 注册，仅协调者/shard）+ 不 join worker + 不等在途 | T-X12 / T-X5扩 | §4 表 B 关闭行 |
| X-BLOCK-6 | 每 Scheduler 无条件后台线程破坏 tick-only 形态 | §3.6 | 协调者惰性启动于首次 spawn_worker（与 B1 同解）；tick-only 恒零线程 | T-X13 / T-X13b | §4 表 C 资源账 |

## §R 修订账（r3 → r4 显式差异清单）

| r3 位置 | r4 变更 | 驱动 BLOCK |
|---|---|---|
| §0.1 数据结构表 | `node.handle: Arc<Thread>` → `OnceLock<Arc<Thread>>`（None=未启动，扇出跳过）；`node.gen` 撤销 → `node.seq` 诊断序（无槽复用 ⇒ gen-stamp 不再需要）；`registry: Mutex<Vec>` → `registry_shards: Box<[ShardRegistry]>`（每 shard 独立锁）；新增 `start_lock / coord / coord_broken / coord_join / shard_joins / shard_threads / next_node_seq`；新增 `PARK_BACKSTOP` 常量 | B1/B2/B3/B4/B6 |
| §0.2 站点伪代码 | stop：`registry.get(worker_id)` 撤销 → handle 直达 `Arc<WorkerNode>`（零名册访问）；close：`join_workers()` 撤销，全序重写（§3.5）；其余站点（register/cancel/reclaim/tick）原样 | B2/B4/B5 |
| §0.3 协调者循环 | `drained` 初始化 `wake_epoch.load()` → **0**（基线）；fanout 改两段式 scratch + 独立 shard 锁；shard_loop 加 scratch 参数 | B1/B2 |
| §0.4 创建/销毁 | 创建从 `Scheduler::new` 移到首次 `spawn_worker`（惰性）+ 发布屏障覆盖协调者与全部 shard；销毁 = `framework_join`（join-once 注册）；新增失败路径（worker-spawn 失败不拆协调者；S>1 部分失败 = 粘滞 broken） | B1/B6 |
| §0.6 worker 协议 | None 分支 `park()` → `park_timeout(PARK_BACKSTOP)`；L-W1 重定义（handle 发布 + shard append 两步，均在首 park 前）；其余原样 | B1/B3 |
| §4.2 案例表 | sticky 三案例表不变，增第 4 行「定时到」唤醒源（只增不减，sticky 语义不受影响） | B3 |
| §5.1/§11 账 | 墙钟公式在真分片下成立；读账 Θ(S·R)→Θ(R)；新增 shard 锁持有时长账与 spawn/close 等待上界；驻留内存 O(累计 spawn) → O(W_peak + S·(K+1)) | B2/B4 |
| §7/§8/§9 | 义务承载/合并无损沿用；§8.2 immortal 撤销 → 有界驻留 + R1–R5；§8.3 close 序重写 + close∧惰性启动竞速表；§9 增 backstop 兜底行与 idle 唤醒率 | B3/B4/B5 |
| §10.4/10.5 | 新增 T-X8a/b、T-X9..T-X14 与 M-X9..M-X15；T-X5 扩展 | 全部 |
| §12 前置决策 | P-X2 撤销；P-X5 新增（backstop 默认值） | B3/B4 |
| §13 预注册 | 新增 CX-mem / CX-lag 扩展 / W=0 / 多实例 / close 延迟臂 / PCX-hintdrop（需求清单形式，§7） | 审计 §三 |

**不变部分（审计未指控，r4 原样继承；各条一行摘要）**：定理 B′（原语无关不可能性边界，见文首）；引理 X-1（多 worker 对等互抢 pop ⇒ 稳态全部 parked 锚相等 ⇒ 受影响集只有 ∅/全体两态）与引理 X-2（watermark 单标量 + cancel 本地 1-bit 判别的 wake-none 健全性：`D > wm ⇒ 0 通知`，四象限竞速表穷尽）；demand-driven 通用索引否决链（区分力坍缩 + 热路径锁税 + 无 std 载体 + 定向收益不存在）；hint 合并无损（无载荷版本递增，合并后 wake-all 效应 ⊇ 各被合并 hint 的义务）；义务承载路径分离（tombstone 记账在 HeapState/cancel_epoch，不在 hint）；sticky 三案例表（H→U→L / L→H→U→P / L→P→H→U 穷尽，token sticky 使 unpark 不可能丢失）；loom 替代策略；S 选取模型与运行期 resize 否决；#52/#109 零契约修订立场。

【(ii/6)】
## §1 承重事实增量（r3 §1 F1–F15 之外，均在 cc27ef2 核实）

| # | 事实 | 证据 |
|---|---|---|
| F16 | `Scheduler::close` 幂等早退（closed 已置 ⇒ return）；worker 退出判定在循环顶（stop/closed 无锁检查先于一切）；try_spawn_worker 的 check-spawn race 是已登记语义（close 后 spawn 返回 Ok、worker 首轮退出空转，G29-D5） | `std-ext/src/scheduler.rs` 的 `close`/`worker_loop` |
| F17 | `WorkerHandle` 独占 worker `JoinHandle`（Option 化 join-once）；**Scheduler 不持有任何 worker JoinHandle** —— 「close 全量 join worker」在现有所有权结构下不可表达 | `WorkerHandle` 定义与 `join` |
| F18 | std `JoinHandle` drop = detach；worker 线程持有 `Arc<Scheduler>` 克隆 ⇒ 在跑线程自动延长 Shared 生命周期，drop 竞态无 UAF（r4 框架线程沿用同纪律） | `worker_loop` 闭包所有权 |
| F19 | 仓内确定性交错测试基建 = `SettleGate`（状态锁窗口停靠，cfg(test)），已用于 issue#95/#109；负向断言惯例 = OS 时钟有界等待上限（300ms 形态） | `SettleGate` + `set_capacity_cannot_linearize_inside_register` |

## §2 r4 整合机制规格（变更点全集；未列项 = r3 原样）

### 2.1 数据结构总表（Δ = r4 变更）

```rust
struct Shared {
    …现有字段全部不动…
    wake_epoch: AtomicU64,           // r3 原样（hint 载体，equality-only 永不归零）
    valid_top_wm: AtomicU64,         // r3 原样
    wm_base: Instant,                // r3 原样
    coordinator_close: AtomicBool,   // r3 原样
    // Δ-B2/B4：分片名册（每 shard 独立锁；构造期一次分配，len = S）
    registry_shards: Box<[ShardRegistry]>,
    next_node_seq: AtomicU64,        // Δ：节点序（shard 归属 = seq % S；诊断序）
    // Δ-B1/B6：惰性启动运行时
    start_lock: Mutex<()>,                            // 启动串行化（叶锁，不与 state 锁叠持）
    coord: OnceLock<Arc<Thread>>,                     // 协调者句柄（线程体首指令发布）
    coord_broken: AtomicBool,                         // 启动持久失败粘滞位（仅 S>1 部分失败 / 屏障超时路径置位）
    coord_join: Mutex<Option<JoinHandle<()>>>,        // join-once 注册（close / broken-teardown 消费）
    shard_joins: Mutex<Option<Vec<JoinHandle<()>>>>,  // 同上（S>1）
    shard_threads: Box<[OnceLock<Arc<Thread>>]>,      // S>1 扇出目标句柄（构造期定长）
}
struct ShardRegistry { slots: Mutex<Vec<Arc<WorkerNode>>> }
struct WorkerNode {                  // Δ-B2/B4
    handle: OnceLock<Arc<Thread>>,   // Δ：None = 线程未启动（扇出/stop/close 跳过；不 unpark 未发布句柄）
    state: AtomicU8,                 // r3 原样（S0–S5；EXITED 过滤闸）
    seq: u64,                        // Δ：归属/诊断序（非承重；无槽复用 ⇒ r3 的 gen 撤销）
}
// WorkerHandle Δ-B2：新增 node: Arc<WorkerNode>（stop 直达；全协议无索引寻址）
// Δ-B3：PARK_BACKSTOP: Duration（模块常量；cfg(test) 构造器可覆盖；选取模型 §3.3）
```

内存序总则 M-0 沿用 r3（全 SeqCst）。**锁清单与方向**：`state`；`shard_s`（S 把，叶锁）；`start_lock`（叶）；`coord_join`/`shard_joins`（叶）。每个临界区至多持一把 ⇒ 锁等待图无边 ⇒ 无死锁（r3 零嵌套纪律守恒；r3 的单一 registry 锁被 shard_s 族替代，性质同）。

### 2.2 生产五站点（变更点）

- **register / cancel / reclaim / tick**：r3 §0.2 原样（publish_wm 锁内发布、epoch RMW、`unpark_coordinator`；程序序 P-X-A 不变：状态提交 → [wm 发布（仅锁内生产者）] → epoch RMW → unpark）。
- `unpark_coordinator` Δ：`if let Some(t) = coord.get() { if !coord_broken.load(SeqCst) { t.unpark(); } }` —— 未发布（pre-start）或损坏 = no-op；pre-start hint 由游标基线 0 + worker 首循环重采样双覆盖（§3.1）。
- **stop** Δ-B2：信标置位（state 锁内，原样）→ `if node.state.load(SeqCst) != EXITED { if let Some(t) = node.handle.get() { t.unpark(); } }` —— 直达 handle 持有的 `Arc<WorkerNode>`，**零名册访问**（r3 的 `registry.get(worker_id)` 撤销；全协议无索引寻址是 B4 无 ABA 的承重面）。
- **close** Δ-B5：全序重写（§3.5）。

### 2.3 协调者 / shard / worker 循环（变更点）

```rust
fn coordinator_loop(sched: Arc<Scheduler>) {
    coord.set(Arc::new(thread::current()));            // 首指令发布（启动屏障等待此点）
    let mut drained: u64 = 0;                          // Δ-B1：基线 0（非 wake_epoch.load() 追平）
    loop {
        if coordinator_close.load(SeqCst) && drained == wake_epoch.load(SeqCst) {
            for h in &shard_threads { if let Some(t) = h.get() { t.unpark(); } }  // 退出最后一击（屏障 ⇒ 恒 Some）
            return;                                    // C4
        }
        let target = wake_epoch.load(SeqCst);
        if target == drained { park(); continue; }     // sticky 三案例封闭（r3 §4.2 原样）
        drained = catch_unwind(|| drain_upto(target)).unwrap_or(drained);   // U-X4 容纳
    }
}

fn fanout_shard(shard: usize, scratch: &mut Vec<Arc<WorkerNode>>) {    // Δ-B2：两段式
    scratch.clear();                                   // shard 线程自有缓冲：稳态零分配（CW1 口径不变）
    { let slots = registry_shards[shard].slots.lock(); // 仅本 shard 锁；临界区 = 状态读 + Arc 克隆，无 syscall
      for n in slots.iter() {
          if n.state.load(SeqCst) != EXITED { scratch.push(Arc::clone(n)); }
      } }                                              // 锁随 guard drop 释放
    for n in scratch.drain(..) {                       // 锁外 unpark
        if let Some(t) = n.handle.get() { t.unpark(); }    // None = 未启动（未 park，首循环重采样兜底）
    }
}

fn shard_loop(shard: usize, scratch: &mut Vec<Arc<WorkerNode>>) {      // 仅 S>1
    shard_threads[shard].set(Arc::new(thread::current()));             // 首指令发布
    loop {
        park();                                        // 根 unpark 合并（token coalescing，r3 原样）
        if coordinator_close.load(SeqCst) { return; }
        fanout_shard(shard, scratch);
    }
}
```

worker 循环 = r3 §0.6 + 两处 Δ：①线程体首段 = `node.handle.set(Arc::new(thread::current()))` → 属主 shard 锁 `{ slots.push(node.clone()); if slots.len() > COMPACT_THRESHOLD { slots.retain(|n| n.state.load(SeqCst) != EXITED); } }`（Δ-B4 注册 + 压缩，均先于首 park）；②None 分支 `park()` → `park_timeout(PARK_BACKSTOP)`（Δ-B3）。

**B-1 白名单（协调者/shard 可达面）Δ**：+ { shard 自有 scratch 的 clear/push/drain、`Arc::clone`、`handle` OnceLock 读、`coord_broken` 读 }；其余不变（fitness function 审计口径沿用 r3）。

### 2.4 惰性启动运行时（Δ-B1/B6 全序）

```rust
enum StartOutcome { AlreadyRunning, StartedNow }

fn ensure_coordinator(&self) -> Result<StartOutcome, std::io::Error> {
    if coord.get().is_some() && !coord_broken.load(SeqCst) { return Ok(AlreadyRunning); }  // 快路径（无锁）
    if self.is_closed() { return Ok(AlreadyRunning); }   // 优化性跳过；正确性由协调者自退兜底（§3.1 竞速表）
    let _g = start_lock.lock();                          // 叶锁；与 state 锁零嵌套
    if coord.get().is_some() && !coord_broken.load(SeqCst) { return Ok(AlreadyRunning); }
    // spawn 协调者（S=1 即全部）；S>1 再 spawn S 个 shard。
    // 每线程有界重试 ×3；持久失败 ⇒ coord_broken=true + framework_join 已启动者 + Err（粘滞，仅 S>1 可达；
    //   默认 S=1 的单 spawn 失败 = OnceLock 未发布 = 干净 Err，可重试）。
    // 启动屏障：有界等待（上界 10s）coord + 全部 shard 的句柄 OnceLock 发布；
    //   超时 ⇒ coord_broken=true + coordinator_close=true + framework_join + Err（粘滞 fail-visible）。
    coord_join.lock().replace(coord_thread_join);        // join-once 登记（屏障通过后）
    shard_joins.lock().replace(shard_join_vec);          // （S>1）
    Ok(StartedNow)
}

fn framework_join(&self) {                               // close / broken-teardown 共用
    let cj = coord_join.lock().take();                   // None = 从未启动或已被消费 ⇒ 跳过
    let sj = shard_joins.lock().take();
    for j in sj.unwrap_or_default() { join_or_resume(j); }
    if let Some(j) = cj { join_or_resume(j); }           // Err ⇒ resume_unwind（构造上不可达：全程 catch_unwind
}                                                        //   且临界区无 panic 源——unpark/原子读/Vec 遍历不 panic）
```

**try_spawn_worker 全序**：建 node（不入册）→ `ensure_coordinator()?` → spawn worker 线程（闭包持 node 克隆 + stop 信标）→ 线程创建失败 ⇒ **协调者不拆除**（存活至 close/drop；披露与 rustdoc 修正见 §3.6），Err 原样返回（零 worker 残留：无句柄/信标/名册项，node 随闭包丢弃）→ 成功 ⇒ `WorkerHandle { thread, sched, stop, node }`。

**barrier 承重声明（B1 主机制）**：屏障完成前 `spawn_worker` 不返回、worker 线程不创建 ⇒ **worker 不可能先于协调者句柄发布而 park** —— r3 被审计构造出的「worker parked ∧ 协调者未发布」交错在 r4 结构性不可达。

### 2.5 回收规则（Δ-B4）

- **压缩触发**：注册线程在属主 shard 锁内 append 自身后，若 `slots.len() > COMPACT_THRESHOLD`（默认 K=64；cfg(test) 可调小；选取模型 §3.4）⇒ `retain(|n| n.state.load() != EXITED)`。
- **资格门控**：仅 EXITED 节点可摘（扇出/stop/close 对 EXITED 本来就跳过 ⇒ 摘除不丢任何应发唤醒，§3.4 R3）。
- 不变量 R1–R5 与证明见 §3.4。命名区分：本回收 = `compact_registry_shard`（节点槽），与 `reclaim_cancelled`（堆墓碑）无交集。

### 2.6 worker 四线性化点（r4 更新）

| 点 | 定义 | Δ |
|---|---|---|
| L-W1 register | 线程体首段：handle OnceLock 发布 → 属主 shard 锁内 append（先于首 park）；spawn 失败 = 线程未跑 = 无名册项（零残留） | Δ：由「单步 append」细化为「发布 + append」两步；append 提交仍为注册线性化点 |
| L-W2 migrate | 主形态 N/A（静态 `seq % S`；resize 被否留档） | 不变 |
| L-W3 exit | `state=EXITED` store（无锁）；扇出从此跳过 | 不变（r3 的 gen++ 撤销——无槽复用无 ABA，gen 非承重） |
| L-W4 restart | 宿主再 spawn = 新节点新 append；旧节点待压缩回收 | Δ：旧节点从「永驻」改为「EXITED 后可压缩回收」 |

【(iii/6)】
## §3 六 BLOCK 修复

### 3.1 X-BLOCK-1：Coordinator 启动窗口丢通知

**指控（审计原文要点）**：r3 的 `unpark_coordinator` 在 OnceLock 空时 no-op；根协调者不设屏障；启动游标 `drained = wake_epoch.load()` 追平 —— 三点组合出确定性交错（worker 已 park → register 递增 epoch → unpark no-op → 协调者启动把未传播 hint 当已 drain → worker 无限 park）。「epoch 是持久记录」不能自动证明不丢通知；须 A（发布前不得允许 worker 存在）或 B（从确定未消费基线开始 + 强制初始 drain）二选一并证明；**须补交确定性交错测试，不能只补文字解释**。

**修复机制（双层，A 为主承重、B 为硬纵深）**：

1. **层 A（承重）——惰性启动 + 发布屏障**：协调者（及 S>1 的 shard）不再于 `Scheduler::new` 创建；首次 `spawn_worker` 经 `ensure_coordinator` 创建，**线程体首指令发布句柄 OnceLock，spawn 侧有界屏障等待全部发布完成后才创建 worker 线程并返回句柄**（§2.4）。由此建立不变式：
   - **INV-S1**：任何 worker 线程存在时，`coord.get().is_some() == true`（且 S>1 时全部 shard 已发布）。
   - 推论：审计构造的「worker parked ∧ 协调者未发布」交错**结构性不可达**——worker 的存在以屏障为前条件；register 的 `unpark_coordinator` 在任何 worker 可 park 的时刻都命中已发布句柄（token sticky 保证送达）。
   - 与审计选项的对应：这是选项 A 在惰性启动拓扑下的适配（审计 BLOCK-6 亦明示此路线：「优先研究首次 spawn_worker 时惰性启动 Coordinator，并以启动屏障解决 X-BLOCK-1」）。
2. **层 B（兜底）——游标基线 0**：`drained` 初始化 0 而非 `wake_epoch.load()`（§2.3）。epoch 自 Shared 构造起单调、协调者是唯一 drainer ⇒ 0 是**确定的未消费基线**：任何 pre-start hint（含「register 先于首次 spawn_worker」的 tick-only 阶段 hint）在协调者首循环被 drain（target > drained ⇒ 扇出；无 hint 则 target==0==drained，无空洞）。此层使「屏障未来被放宽」的假想回归也不丢通知。即同时兑现选项 A 与 B，且明确标注层 A 为行为承重、层 B 为回归保险。
3. **close∧惰性启动竞速表**（层 A 的边界完备性）：

| 交错 | 结果 |
|---|---|
| ensure_coordinator 完整先于 close 的 state 段 | 正常启动，close 走 §3.5 全序 ✓ |
| close 的 state 段（closed=true）先于 ensure_coordinator 的 `is_closed()` 检查 | 检查见 closed ⇒ 跳过启动；close 的 framework_join 见 None ⇒ 跳过；worker（若已创建）首轮退 ✓ |
| ensure_coordinator 通过 closed 检查后、协调者发布前，close 全程跑完（close 见 OnceLock None ⇒ 跳过 join、置 coordinator_close=true） | 协调者稍后发布：首循环 `closing ∧ drained==target`（pre-start hint 至多一轮 drain 即追平）⇒ **自退**；JoinHandle 留存 coord_join，由 Shared::drop 消费（detach 已死线程无害）；线程持 `Arc<Scheduler>` ⇒ 无 UAF（F18）✓ |
| 同上窗内 worker 已创建后 close 才跑 | close 直扫可能漏掉尚未 append 的 worker ⇒ 该 worker 未 park（注册是线程体首段），首轮循环顶见 closed 即退（F16 check-spawn 语义原样）✓ |

**有界活性/终止性**：自退路径的循环次数 ≤ 1 + pre-start hint 数（有限：close 后 register 被拒、cancel 仅在途任务可赢 CAS ⇒ 有限）——论证级，与 §3.5 终止性合并。

**确定性交错测试规格**（SettleGate 形态，cfg(test)；无修复必现 / 有修复必过）：

- **T-X8a（屏障必要性）**：
  - 钩：`startup_gate`（cfg(test)）置于协调者线程体**发布句柄之前**（armed ⇒ 协调者阻塞于 pre-publication）。
  - 步：①arm startup_gate；②副线程调 `spawn_worker`（阻于屏障，不返回）；③主线程负向断言（OS 时钟有界上限 STARTUP_BLOCK_LIMIT=300ms，F19 惯例）：spawn_worker 在此窗口**不返回**；④release gate；⑤断言 spawn_worker 返回后立即可观测 `coord.get().is_some()==true`（发布先于返回）。
  - 变异 **M-X9**（删除屏障等待，spawn 直接返回）：步骤③在 OnceLock 仍 None 时即观察到返回 ⇒ 红。**这就是审计要求的「无屏障必现」构造**：闸门把交错钉死，不靠竞速。
- **T-X8b（基线 0 硬纵深）**：
  - 钩：同 startup_gate + cfg(test) `fanout_count`（每次 drain_upto 递增）。
  - 步：①arm startup_gate；②主线程 register k≥1 次（pre-start hint：epoch RMW 发生、unpark no-op）；③release gate（协调者发布、屏障放行）；④有界等待断言 `fanout_count ≥ 1`（首 drain 覆盖 pre-start hint）。
  - 变异 **M-X9b**（`drained = wake_epoch.load()` 追平）：fanout_count 恒 0 ⇒ 红。诚实标注：M-X9b 下行为面仍被「worker 首循环全量重采样」兜底不丢任务（层 A 存在时层 B 非行为承重）——本测守护的是硬纵深层与未来屏障放宽的回归面。
- **T-X14（close∧惰性启动竞速，即上表第 3 行的确定性构造）**：
  - 钩：startup_gate + cfg(test) `coordinator_exit_count`（协调者 return 处递增）。
  - 步：①arm startup_gate；②副线程 spawn_worker（阻于屏障）；③主线程 close()（有界完成：直扫空名册、coordinator_close=true、framework_join 见 None 跳过）；④release gate；⑤有界等待断言：coordinator_exit_count==1（自退）∧ 副线程 spawn_worker 返回 ∧ 其 worker 首轮退出（exit 计数）；⑥作用域结束 Scheduler drop 干净无挂死。
  - 变异 **M-X16**（协调者启动不检查 close 标志）：步骤⑤ coordinator_exit_count 恒 0（协调者睡死）⇒ 红。

**账目 delta**：见 §4 表 B「Spawn/churn」行（首次 spawn +µs 级屏障成本）与表 C（tick-only 零线程）。

### 3.2 X-BLOCK-2：Shard 扇出既不并行也不是所声称的复杂度

**指控（审计原文要点）**：r3 每个 `fanout_slice` 取**同一把** registry mutex 并对**全量** `reg.iter()` 遍历后按 `i % SHARDS` 过滤 ⇒ 全部 shard 被串行化、每 shard 扫 R 个节点、总读量 Θ(S·R)、持锁遍历使墙钟公式不成立。须提供真分片 registry / 独立锁，并重新证明 spawn、stop、close、退出、回收的同步关系；否则 S>1 形态不通过。

**修复机制（§2.1/§2.3 已列）**：
1. **真分片 registry**：`registry_shards[s].slots: Mutex<Vec<Arc<WorkerNode>>>`，S 把独立锁；节点归属 = `seq % S`（spawn 期 `next_node_seq.fetch_add` 定死，静态不可变）；`fanout_shard(s)` **只锁 shard s**、只遍历 shard s 的 Vec。
2. **两段式扇出（scratch）**：锁内阶段只做「EXITED 过滤 + Arc 克隆入 shard 线程自有 scratch」（纯内存 op，无 syscall）；锁外阶段从 scratch 逐个 unpark（syscall）。⇒ shard 锁持有时长从「Θ(R/S) × unpark syscall（µs 级/个）」降为「Θ(R/S) × refcount+状态读（ns 级/个）」，spawn/close 的名册等待从可达 ms 级降为 µs 级；稳态零分配（scratch 复用，CW1 口径守恒：首 drain 惰性增长一次，其后 clear 复用）。
3. **S=1 形态**：无 shard 线程，协调者本体以同款两段式直接扇出（r3 同构；单 shard 单锁，退化即 r3 意图形态）。

**同步关系重证（审计点名的五个操作）**：

| 操作 | 名册面 | 与扇出的同步论证 |
|---|---|---|
| spawn | node 由 spawn 创建不入册；worker 线程体首段在属主 shard 锁内 append（L-W1） | append 前不入册 ⇒ 扇出看不见 ⇒ 无需唤醒面（线程未 park，首循环重采样兜底）；append 后可见（正常扇出面）；并发 spawn 同 shard 在锁上串行 ⇒ append 全序 |
| stop | **不入册面**：handle 直达 `Arc<WorkerNode>` | 与扇出无共享锁；EXITED 预检收窄 unpark 面；beacon 在 state 锁内置位（原样语义） |
| close | 逐 shard **顺序**取锁直扫（单锁非嵌套） | EXITED / handle-None 过滤；遗漏未 append worker 由其首轮循环顶 closed 检查兜底（F16）；close 直扫持锁 unpark（一次性生命周期路径，锁持 Θ(R)·c_u 可接受——与 r3 close 同账） |
| exit（L-W3） | 原子 EXITED store（无锁，不触名册） | 扇出读 EXITED 跳过；「EXITED 写与扇出读」竞速窗残余 = U-X2 不变面（锁外 unpark 打在 scratch 持有的存活 Arc 上，无 UB 面） |
| reclaim | 不触名册（纯堆路径） | 无交集 |
| compact（B4） | 属主 shard 锁内 retain（注册线程执行） | 与扇出互斥（同锁）；EXITED 门控 ⇒ 不丢应发唤醒（§3.4 R3） |

**墙钟公式成立性（r3 §5.1 声称在 r4 兑现）**：协调者 drain = S 次顺序 unpark(shard)（O(S)·c_h）→ S 个 shard **并行**执行各自的两段式扇出（每 shard ⌈W′/S⌉ 次 unpark syscall + Θ(R/S) 读）⇒ 墙钟 = O(S·c_h + ⌈W′/S⌉·c_u + ⌈R/S⌉·c_r)。诚实细则不变：并行只除常数，渐近仍 Θ(W′)（r3 §5.1 的禁写条款原样）。证据强度：结构证明（S 把独立锁 + 归属切片）+ T-X9 实证；S>1 形态从审计的「未通过」改为「待 T-X9/CX3 实证后通过」。

**确定性交错测试规格**：

- **T-X9（shard 隔离与读界）**：
  - 钩：`fanout_gate[s]`（cfg(test)，置于 fanout_shard **取锁后、扫描前**）+ cfg(test) `scan_count[s]`（每访问一节点递增）+ per-node `unpark_count`（r3 T-X3 钩沿用）。
  - 步：①S=2，spawn 4 worker（seq 0..3 ⇒ shard0={0,2}, shard1={1,3}）；②arm fanout_gate[0]；③注入 hint（register 一个任务）；④有界等待断言：**shard1 的两个 worker unpark_count 各 ≥1**（shard1 在 shard0 被闸门持锁期间完成全量扇出）∧ shard0 的两个 worker unpark_count ==0；⑤release fanout_gate[0]；⑥有界等待断言 shard0 达标；⑦断言 `scan_count[0]==2 ∧ scan_count[1]==2`（各扫 ⌈R/S⌉，非全量 4）。
  - 变异 **M-X10a**（r3 形态：单一共享 registry 锁）：步骤④超时红（shard1 阻在 shard0 持有的锁后）。**M-X10b**（恢复全量扫+过滤）：步骤⑦ scan_count==4 ⇒ 红。两变异分别钉死「真并行」与「真分片读」。
- 证据边界：锁内无 syscall（两段式）由 B-1 白名单审计 + CWX 分配金丝雀（稳态段）约束，另由 CX3 附属探针（§7）量测锁等待分布。

**账目 delta**：§4 表 A 全表（读账 Θ(R)、锁持有账、墙钟公式）；表 B 传播行修订。

【(iv/6)】
### 3.3 X-BLOCK-3：过载下空堆 park 无 liveness 兜底

**指控（审计原文要点）**：r3 §9 承认 hint 生产率超过 drain 吞吐时传播延迟无界，却把损害边界归结为「锚点自然醒」——不覆盖 `park()` 的 None 分支（空堆无限期 park，无自然 deadline）：register 的 hint 长期得不到传播 ⇒ worker 无限期不醒 ⇒ 新任务永不执行 = liveness 失败。须为空堆等待与有 deadline 等待**分别**给出有界活性证明；不能拿「epoch 最终会被 drain」当证明；若接受无界延迟必须走调度器 API/模块语义合同变更。

**路线对比（两条都算账，按审计要求）**：

| 维度 | (a) bounded-liveness backstop（推荐） | (b) 合同变更 |
|---|---|---|
| 机制 | None 分支 `park_timeout(T)`；T 仅界恢复延迟，**正确性机制仍是 epoch 通知 + token sticky** | 把「注册即时唤醒」降级为「尽力而为、过载下延迟无界」并获维护者批准 |
| liveness | 失败**构造性消除**（下证） | 失败被合同合法化（仍是失败，只是被允许） |
| 合同代价 | **零 timeliness 修订**；仅 2 条实现波 rustdoc 追加披露（idle 圈数语义、协调者基建存活——见 §3.6，非冻结文本） | 模块 rustdoc 契约修订 + DAR 流程 + 维护者批准 |
| 测试代价 | T-X10/T-X10b 两测；CX-lag 扩展 | 仓内全部「register 后有界唤醒」类断言需复审重立 |
| 性能代价 | idle 唤醒率 1/T 每 worker（≈0：每次唤醒 = 一次有界阻塞重检）；无热路径变化 | 零运行时代价 |
| 原语依赖 | park_timeout 精度 = U-X1（**r3 已承担**——Some 分支已用 park_timeout，本路线只是同一探针增加一个消费者，边际风险≈0） | 无 |
| 退出条件 | U-X1 探针灾难性不达标 **且** gate 变体（r3 §4.3 退化形态：worker 等待回 Condvar，X 退化为「方案 2 + 协调者中继 + cancel 判别」）亦不可行 ⇒ 改推 (b) | — |

**推荐 (a)**；证伪条件如上表末行。**不选择 (b) 的实质理由**：(b) 把一个可构造性消除的 liveness 失败合法化，代价是削弱仓内已钉死的及时性测试面；而 (a) 的全部代价（1/T idle 唤醒 + 2 条 rustdoc 披露）远小于 (b) 的合同与测试迁移代价。

**有界活性证明（两分支分别，按审计要求）**：

设 `ρ` = park_timeout oversleep 上界（U-X1 探针量化；本证明的数值有效性**以探针达标为条件**，链条见下）。设 worker 于 `t_p` 进入 park，register 于 `t_r`（新任务 deadline D）。

- **None 分支（空堆）**：唤醒时刻 `wake ≤ t_p + T + ρ`（park_timeout 的定时唤醒，与 token sticky 正交）。因 `t_r ∈ [t_p, wake]` ⇒ `wake − t_r ≤ T + ρ`。worker 醒后全量重采样：若 `D ≤ wake` 则立即点火，lateness ≤ `T + ρ`；若 `D > wake` 则重锚 D、`park_timeout(D − now)` 按时点火，lateness 0。⇒ **register→执行延迟上界 = T + ρ（有界）**。r3 的「无限期不醒」被构造性排除。
- **Some 分支（有 deadline）**：唤醒 `wake ≤ d + ρ`，其中 `d` = 入睡时锚（有限、park 时刻可观测的具体 instant）⇒ 该分支**本就有界**，界 = 锚自身 deadline。新任务 D：`D ≥ d` ⇒ 醒于 `d ≤ D`，重锚后按时（lateness 0）；`D < d` ⇒ 醒于 `d` 即点火（`D ≤ now`），lateness = `d − D` ≤（register 前堆顶 deadline − D）——**有限、数据可观测**（hint 正常路径下由 register 的 wake-all 先行覆盖，实际 lateness ≈ 中继滞后，prereg CX2 判非劣）。
- **timeout 与 sticky 正交**：`park_timeout = park + 定时唤醒`；r3 §4.2 三案例表增第 4 行「定时到」——定时唤醒是**只增不减**的唤醒源，不可能使任何 token 交付丢失（案例 1/2/3 结论逐条不受影响）。⇒ lost-wakeup 封闭证明守恒。
- **零自旋守恒**：backstop 唤醒 = T 周期有界阻塞重检（非紧循环）；idle 唤醒率 = W/T 次/秒；每次 = 1 次 state 锁进出 + 重采样（µs 级）⇒ idle CPU 贡献 ≈ 0；CX4 记账。

**backstop 值选取模型（P-X5）**：T 须满足 ①`T ≥ 10 × p99.9(drain lag @ prereg 标准负载)`（正常路径下 backstop 永不先于 hint 触发——它是保险不是机制）且 ②`T ≤ 维护者给定的 liveness floor`（过载/失效场景下可接受的最坏恢复延迟）。候选域 [100ms, 1s]；**默认值由实现波按 CX-lag 数据预注册后钉死，本设计不拍无数据数字**；测试面经 cfg(test) 构造器取 200ms（CI 时长约束）。

**U-X1 不达标的失效链条（按派单要求写明）**：探针若显示 park_timeout oversleep 在某平台 p99 > T/10 ⇒ ①backstop 上界从 T 退化为 T + ρ_measured（仍有限，但保险裕度被侵蚀）；②若 oversleep 达到使 T 失效的量级（探针灾难档）⇒ r3 §4.3 的 gate 变体分支启动（worker 等待回 Condvar wait_timeout，X 整体退化为「方案 2 + 协调者中继 + cancel 判别」，接受其合同代价重走修订）⇒ ③gate 变体亦不可行时，(b) 合同变更路线成为唯一出口（本节对比表）。三级链条每级的触发判据均为**探针/prereg 数据**，非主观判断。

**确定性交错测试规格**：

- **T-X10（backstop liveness）**：
  - 钩：cfg(test) `hint_drop: AtomicBool`（置位 ⇒ `unpark_coordinator` no-op —— 模拟「hint 通道整体失效」，强于过载：过载 = 部分滞后，hint 全断都过则过载 a fortiori 过）+ cfg(test) backstop 覆盖构造器（T=200ms）。
  - 步：①SystemClock + spawn_worker（空堆 ⇒ None 分支 park）；②置 hint_drop；③register 任务 D=60s（真实钟，窗口内不会自然到期）；④有界等待断言（上限 T + 100ms 余量）：`worker_passes` 增加 ≥1（worker 被 backstop 唤醒并重采样）。
  - 变异 **M-X11**（回退 `park()`）：worker_passes 静止 ⇒ 红。**无修复必现/有修复必过**成立（hint_drop 闸使交错确定性，不靠竞速）。
- **T-X10b（backstop 准时性转化）**：
  - 步：同上，但 D = now + 2T；断言点火时刻 ∈ [D, D + T]（worker 先被 backstop 在 ≤T 唤醒、重锚 D、按时点火；hint 全断下依然准时 = liveness→punctuality 的转化实证）。
  - M-X11 红（永不点火）。本测同时是「协调者整体失效也不挂死」的故障隔离证据（与 T-X5 互补：T-X5 证 close/stop 解耦，T-X10b 证任务执行解耦）。
- MockClock 禁忌：两测必须 SystemClock（G29-D11 配对约束：虚拟钟 + worker 组合禁止）；时长 ~2T ≈ 400ms，CI 可承受。

**账目 delta**：表 B Worker 握手行（+idle 唤醒 ≤1/T）；§3.6 rustdoc 修正清单第①③条；prereg CX-lag/CX4 扩展（§7）。

### 3.4 X-BLOCK-4：immortal registry 无界驻留

**指控（审计原文要点）**：r3 §8.2 不摘除节点，资源 O(累计 spawn) 且无 compaction；长生命周期 Scheduler 在 churn 下永久积累 `Arc<Thread>`+WorkerNode 直至 drop——通用框架的无界内存增长，不能以「维护者接受 P-X2」忽略。须给出安全注销/回收设计，**证明不与 coordinator/shard 扇出产生 UAF/ABA**；可保留代数句柄或分片注册表；预注册须增加长 churn 内存曲线与上界判定。

**修复机制（§2.5 已列；本节给形式化）**：

**驻留不变式（R1–R5，逐条与扇出对证）**：

- **R1（所有权）**：任一 `WorkerNode` 的内存由强引用集合持有：{属主 shard Vec，worker 线程闭包（至 return），WorkerHandle.node，扇出 scratch（临时）}。任一持有者存活期间内存不释放 ⇒ 扇出（含**锁外** unpark 段）deref 恒安全——即使节点在锁释放后已被 Vec 摘除，scratch 的强引用仍保证内存存活。
- **R2（摘除互斥）**：摘除（retain）仅在属主 shard 锁内发生；扇出遍历亦在**同一把锁**内 ⇒ 遍历进行中的节点 Arc 计数 ≥ 1（Vec 自身持有）⇒ 无悬垂 deref。互斥由 mutex 语义直接给出，无需额外 grace epoch——**审计建议的 grace-period 方案在本结构下不需要**：扇出与摘除的互斥已被「同一把 shard 锁」覆盖（这是 B2 真分片结构免费提供的性质）。
- **R3（EXITED 门控）**：仅 `state == EXITED` 可摘。EXITED 后扇出/stop/close 全部跳过该节点 ⇒ 摘除时刻起该节点**不可能被欠唤醒**；EXITED 写（SeqCst）先于摘除观察（摘除线程与退出线程对该原子的 SeqCst 全序 + 同锁串行）⇒ 不存在「摘除了仍欠唤醒的节点」。
- **R4（无索引寻址 ⇒ 无 ABA）**：全协议**无任何组件按 (shard, 位置) 寻址节点**——stop 走 handle 直达 Arc（B2 修复），扇出/close 全遍历，迁移不存在（静态 S），**无槽复用**（r3 的 gen-stamp 承重面随之消失，gen 撤销）⇒ retain 引起的位置移动不可观察，ABA 无载体。
- **R5（句柄后语义）**：节点摘除后 `WorkerHandle` 的 stop/drop 仍安全：node Arc 存活；EXITED 预检跳过 unpark；per-worker 停信标置位语义不受名册影响（state 锁内，原样）。

**失败模式枚举**：摘除与退出竞速（remover 读得 EXITED 时线程可能尚未完全 return ⇒ 线程闭包 Arc 保证内存存活，安全）；摘除与扇出竞速（R2 互斥）；摘除与 close 竞速（close 直扫同锁，R2）；双摘除（同锁串行 + 幂等谓词）；摘除与 stop 竞速（R5）。每条均闭合于 R1–R5。

**驻留上界**：任一 shard `slots.len() ≤ max(live_s + 1, K + 1)`（append 后压缩前瞬时 ≤ K+1；压缩后 ≤ live_s+1）；总驻留 ≤ `W_peak + S·(K+1)` 节点。每节点 ≈ OnceLock + 2 原子 + u64 + Arc 头 ≈ 48–64B ⇒ S=8, K=64 时 ≈ W_peak + 520 节点 ≈ 数十 KB **有界**（对照 r3 的 O(累计 spawn) 无界）；Scheduler drop 全释放。K 选取模型：K ≥ 2×(典型 W 峰/S) 时压缩频率退化为每 K 次 spawn 一次 O(K) 扫（摊销 O(1)）；候选域 {32,64,128}，CX-mem 校准；W ≥ K 的宿主每 spawn 付 O(W) retain 扫（冷路径，有界，披露）。

**r3 撤销清单**：§8.2 的「immortal + 无 compaction + 上限披露」整段撤销；前置决策 **P-X2 撤销**（不再需要维护者豁免无界驻留）；§8.1 的 gen-stamp 表述改为「无槽复用 ⇒ ABA 结构性不存在（R4）」。

**确定性交错测试规格**：

- **T-X11a（摘除不丢活唤醒——判别性测试）**：
  - 钩：cfg(test) `registry_len()` 探针（Σ shard slots len）+ per-node `unpark_count` + cfg(test) exit 计数（exit_path 递增）+ COMPACT_THRESHOLD 覆盖（测试取 K=8 以缩短构造）。
  - 步：①S=1；②spawn w0..w9（K=8 ⇒ 第 10 次注册触发压缩）；③有界等待 exit 计数达 8（经 handle drop 停 w0..w7，留 w8、w9（空堆 parked）两活）；④w9 的注册线程已触发压缩（slots 10 → retain ⇒ 2，有界等待 registry_len ≤ 2）；⑤register 早 deadline 任务 ⇒ hint → fanout；⑥有界等待断言：**w8.unpark_count ≥ 1 ∧ w9.unpark_count ≥ 1**（两活节点均被压缩后名册正确命中）。
  - 变异 **M-X13**（retain 谓词误摘活节点）：活节点被摘 ⇒ fanout 不再命中 ⇒ 步骤⑥红。**M-X13 是本 BLOCK 的核心变异锚**：它证明「压缩只摘 EXITED」是行为承重而非注释装饰。
- **T-X11b（churn 上界）**：
  - 步：①S=1，K=8；②循环 1000 次 spawn→exit（live 恒 = 2，每次 exit 经 handle drop + 有界等待 exit 计数确认）；③**全程**断言 `registry_len ≤ K + 2`，终态 ≤ live + 1。
  - r3 immortal 形态（不压缩）在步骤③红（len 单调涨至 ~1000）。本测即审计要求的「固定 live W、累计 spawn 递增、驻留有上界」的单测形态；性能级版本 = prereg CX-mem（§7）。
- **UAF 面的诚实边界**：UAF 不可能由 R1/R2 **构造性排除**（Arc 纪律 + 同锁互斥是编译期/互斥期强制，非运行时断言），但本仓无 miri/ASAN 运行该并发路径 ⇒ 登记 **U-X8**（§6）：验证方法 = R1–R5 形式化审查 + 可选 miri 约化模型（D-X-miri）；变异 M-X12（锁外摘除）**不可单测确定性判别**（数据竞争非确定红），判别面 = R2 审查 + miri——如实标注，不以单测充数。

**账目 delta**：表 B 驻留行（O(累计 spawn) → O(W_peak + S·(K+1))）；新增 Spawn/churn 行（压缩摊销）；prereg CX-mem（§7）。

【(v/6)】
### 3.5 X-BLOCK-5：close 语义与现有 API 冲突

**指控（审计原文要点）**：r3 close 伪代码/§8.3 使用 `join_workers()`；cc27ef2 明文 close 不等在途回调、`WorkerHandle::join` 只 join 自己、join-all 由宿主逐个、Scheduler 不持有 worker JoinHandle。不得把「close = 关闸 + 清 pending」悄悄改成「close join 全部 worker」；须按现有语义重写 Coordinator/Shard 退出序：可直达唤醒 worker、关闭并 join **框架自有** Coordinator/Shard，**不 join worker、不等在途回调**；改 API 须单独提出，不得藏在 wake protocol 里。

**修复机制（close 全序，§2.2/§2.4 已列组件）**：

```text
close():
 1. state 锁：closed=true; heap=mem::take; scanned_epoch=cancel_epoch; publish_wm(∅=u64::MAX)   // 原样 + wm
 2. 放锁；retire drained（锁外析构，原样）
 3. 直扫全体 shard：逐 shard 取锁，对每个非 EXITED 且 handle 已发布的节点 unpark                    // L-Cl1：唤醒面
 4. coordinator_close=true; unpark_coordinator()（未发布/损坏则 no-op）
 5. framework_join()：join-once 注册取用（None=从未启动 ⇒ 跳过）；join 协调者+shards               // 仅框架自有线程
 6. 返回 —— 不触碰任何 worker JoinHandle（宿主面）；不等待任何在途回调（G29-D3 原样）
```

worker 退出路径：被步骤 3 唤醒（或正在在途回调中返回后）→ 循环顶 `closed` 检查 → exit_path → 线程 return → **宿主经 `WorkerHandle::join` 逐个 join**（现有契约原样）。close 的返回时刻与 worker 退出时刻**解耦**——这正是 cc27ef2 的既有语义，r4 只改唤醒载体（notify_all → 直扫 unpark）。

**与现有 close 契约逐条对表**：

| 现有契约（cc27ef2） | r4 X 形态 | 保持 |
|---|---|---|
| 注册显式 `Err(Closed)`，禁静默 | 原样（state 段不动） | ✓ |
| pending 全标 Cancelled（句柄侧可见） | 原样 | ✓ |
| **close 返回即完成，不等在途回调**（admission barrier 非 completion barrier，G29-D3） | close 不 join worker、不等回调；framework_join 仅框架自有线程（协调者/shard 不跑任何用户代码，join 时长 = 末轮 drain Θ(R)，有界） | ✓ |
| 驱动线程随后退出；join 只 join 自己的线程，join-all 宿主逐个 | worker 自退；宿主逐个 join（不变） | ✓ |
| 幂等（closed 已置 ⇒ 早退） | 原样（早退点在 state 段，framework_join 已由首次 close 完成） | ✓ |
| 回调内 close 合法（无自死锁） | close 取 state/shard 锁，回调在锁外跑 ⇒ 无冲突 | ✓ |
| **Scheduler 不持有 worker JoinHandle**（F17） | r4 不新增该所有权——framework_join 只消费框架自有线程的 join-once 注册 | ✓ |

**join 的边界论证**：
- **协调者/shard 可被 close join 的合法性**：它们是框架自有线程（惰性启动时由 spawn_worker 路径创建、join-once 注册登记），不执行用户回调 ⇒ join 时长有界（末轮 drain + 退出扇出，无用户代码）；审计明文允许（「关闭并 join 框架自有 Coordinator/Shard（若 API 允许）」——API 允许性由 join-once 注册提供：`Mutex<Option<JoinHandle>>` 是 Scheduler 内部状态，不需要新公开 API，**无 API 变更**）。
- **join Err 面**：协调者全程 catch_unwind 且临界区无 panic 源 ⇒ join Err 构造上不可达；防御性处理 = resume_unwind（与 `WorkerHandle::join` 的 fail-visible 纪律同款）。
- **post-close hint 终止性**（framework_join 有界的前提）：close 后 cancel 仍可赢 CAS（在途回调的取消）⇒ 产生 hint ⇒ 协调者退出前多 drain。来源面 = 在途回调数 ≤ W（每 worker 至多 1 个在途）+ close 已清堆 ⇒ hint 数有限 ⇒ 协调者至多再 drain 有限轮（每轮 Θ(R) 读）⇒ framework_join 有界。close 的 join 期间新 hint 不可能来自 register（closed ⇒ 拒绝）。
- **close∧惰性启动竞速**：§3.1 竞速表第 3/4 行（close 见 None 跳过 join；协调者稍后自退；JoinHandle 由 Shared::drop 消费——detach 已死线程无害；线程持 `Arc<Scheduler>` ⇒ 无 UAF）。
- **close 中途 unwind 的安全性**（retire 析构 panic 等）：closed 已置 ⇒ 幂等重入早退；协调者见 close 标志自退；join 注册残留由 Shared::drop 消费 ⇒ 无挂死无泄漏（F18 Arc 纪律）——论证级，披露。

**确定性交错测试规格**：

- **T-X12（close 不 join worker / 不等在途）**：
  - 钩：用户回调闭包内置门（mpsc：entry 信号 + release 闸，宿主侧可控）+ 负向断言上限 CLOSE_INDEPENDENCE_LIMIT=300ms（F19 惯例）。
  - 步：①SystemClock + spawn_worker；②register 回调即阻塞的任务（短 deadline 使 worker 尽快点火进入回调）；③有界等待回调 entry 信号；④主线程 close()，**负向断言**：close 在 release 闸放行前返回（≤300ms；close 不等在途）；⑤release 闸；⑥有界等待后 `WorkerHandle::join` 成功返回（worker 见 closed 自退）∧ `is_closed()==true`。
  - 变异 **M-X14**（close join 全部 worker——r3 违规形态复活）：步骤④阻塞至回调完成 ⇒ 负向断言红。**无修复必现/有修复必过**成立。
- **T-X12b（framework_join 面）**：正常 close 后断言 `coord_join.lock().is_none()`（注册被消费 = 框架线程被 join）；close 前未 spawn_worker 的形态断言注册本就 None 且 close 正常返回（惰性下 close-无协调者路径）。
- **T-X5 扩展（协调者失效降级，r3 保留 + 扩）**：协调者 panic 注入后 close：workers 全部退出、join 成功、framework_join 不挂（panic 被 catch_unwind 容纳 ⇒ 线程存活可 join；若注入为线程死亡形态 ⇒ close 走 §3.1 竞速表 + backstop/T-X10 面兜底）——直连路径与协调者存活解耦的证明保持。

**账目 delta**：表 B 关闭行（join_workers() 撤销；framework_join 有界面）；无 API 变更（join-once 注册为内部状态）。

### 3.6 X-BLOCK-6：每实例无条件后台线程破坏 tick-only 形态

**指控（审计原文要点）**：r3 §0.4 `Scheduler::new` 创建根协调者（默认 S=1 ⇒ ≥1 额外线程），而现有 Scheduler 的确定性内核可纯 `tick()` 零驱动线程；大量 tick-only/短生命周期 Scheduler 承担线程创建/栈/关闭成本；W 矩阵未覆盖 W=0/tick-only。优先研究首次 `spawn_worker` 惰性启动 + 启动屏障（并以此解 B1）；预注册增加 W=0/tick-only、多实例、创建/销毁成本与资源峰值。

**修复机制**：与 B1 同解（§2.4）：协调者/shard 只在首次 `spawn_worker` 创建；`Scheduler::new` 零线程。

**形态守恒表**：

| 形态 | r3 线程账 | r4 线程账 |
|---|---|---|
| tick-only（W=0） | 1（协调者——**违约**） | **0（守恒 = cc27ef2 现状）** |
| worker 模式 S=1 | 1 + W | 1 + W（协调者创建时机：new → 首次 spawn_worker） |
| worker 模式 S>1 | 1+S+W | 1+S+W（不变——opt-in） |
| N 个 Scheduler 实例 | N×(1+S) | 仅进入 worker 模式的实例 ×(1+S) |
| 短生命周期 worker 模式 | 每实例 1+S 创建/销毁 | 同左（不变——该形态已 opt-in worker 模式） |

**失败路径披露（诚实边界）**：
1. **worker 线程创建失败 ⇒ 协调者不拆除**：协调者一经启动存活至 close/Shared::drop（下次 spawn_worker 快路径复用，语义正确）。披露理由：拆-重启需要可重置句柄槽（`Mutex<Option>`）⇒ 热路径 unpark 从无锁 OnceLock 读退化为持锁读（U-X5 面丧失）——被否，D-X-coord-restart 留档。配套 rustdoc 修正（实现波，非冻结文本）：try_spawn_worker 的「失败零残留」句追加「已按调用方请求启动的 wake 基建线程除外」——issue#87 零残留条款的句柄/信标/名册项语义不变。
2. **S>1 部分启动失败 ⇒ 粘滞 broken**：每线程有界重试 ×3；持久失败 ⇒ `coord_broken=true` + 已启动者 join + Err（worker 模式粘滞不可用、fail-visible；tick-only 不受影响；宿主需要 worker 模式须重建 Scheduler）。**默认 S=1 不可达此路径**（单 spawn 失败 = OnceLock 未发布 = 干净 Err 可重试）。屏障超时同归 broken 路径。
3. **rustdoc 修正清单（实现波统一落地，均非 #52/#109 冻结文本）**：①idle None 分支唤醒 ≤ 1/PARK_BACKSTOP 每 worker（B3）；②「worker_passes idle 静止」句修订为「零自旋 = 有界阻塞重检，idle 圈数上界 1/T」（B3 的观测面修正）；③协调者基建存活语义（本节第 1 条）。timeliness 契约（注册即时唤醒）**零修订**。

**确定性交错测试规格**：

- **T-X13（tick-only 零线程）**：
  - 钩：spawn 注入缝（issue#87 既有 SpawnFn 注入）加 cfg(test) 计数器（协调者/shard spawn 调用次数）。
  - 步：①`Scheduler::new`；②register 若干任务；③`tick()` 循环点火；④断言：协调者 spawn 计数 == 0 ∧ `coord.get().is_none()`。
  - 变异 **M-X15**（new 即启动——r3 形态）：计数 ≥1 ⇒ 红。
- **T-X13b（惰性一次）**：①首次 spawn_worker 返回时断言 `coord.get().is_some()`（屏障保证，与 T-X8a 步⑤同源）；②第二次 spawn_worker 后协调者 spawn 计数仍 == 1（快路径，不重复创建）。
- W=0 形态的其余守护：现有 tick-only 测试组原样全绿即守恒证据（r4 不触碰 tick/register/close 的确定性内核路径）。

**账目 delta**：表 C 资源账；prereg W=0/多实例/创建销毁成本臂（§7）。

【(vi/6)】
## §4 修订后复杂度与资源账（S>1 真实扇出结构）

记 R = 名册在册节点数（≤ W_peak + S·(K+1)，有界——B4 后 R 不再是累计量），W′ = 在册 worker，c_u = 单次 unpark syscall 成本，c_h = 协调者→shard 单跳 unpark 成本，c_r = 锁内单节点扫描成本（状态读 + Arc 克隆，ns 级），ρ = park_timeout oversleep 上界（U-X1）。

**表 A：传播路径账（r3 声称 / r3 实际 / r4）**

| 项 | r3 声称 | r3 实际（审计判定） | r4 | 依据 |
|---|---|---|---|---|
| 名册读总量 | Θ(R) | Θ(S·R)（全量扫 ×S） | **Θ(R)**（每节点恰被属主 shard 读 1 次） | 分片 Vec + 归属切片 |
| shard 间并行 | 声称 S 路 | 单锁串行 | **真 S 路并行**（S 把独立锁、零嵌套） | T-X9 |
| 唤醒发出总量 | Θ(W′) | Θ(W′) | Θ(W′) | 不变（关键路径转移口径不变） |
| shard 锁持有时长 | — | Θ(R) 含 Θ(W) unpark syscall | **Θ(⌈R/S⌉) 纯内存 op**（syscall 全在锁外） | 两段式 scratch |
| spawn/close 名册等待 | — | 可达 Θ(R)·c_u（ms 级） | ≤ Θ(⌈R/S⌉)·c_r + 一次锁竞争（µs 级） | 同上 |
| 传播墙钟 | O(S·c_h+⌈W′/S⌉·c_u) | 不成立 | **成立**：O(S·c_h + ⌈W′/S⌉·c_u + ⌈R/S⌉·c_r)，S 路 shard 并行 | 本表；诚实细则：并行只除常数，渐近仍 Θ(W′) |
| 稳态分配 | 0 | 0 | 0（scratch 复用；首 drain 每 shard 惰性增长一次） | CWX 金丝雀口径不变 |

**表 B：五行账（r3 §11 等价，r4 修订）**

| 路径 | avg | 摊销 | 最坏 | Δ vs r3 |
|---|---|---|---|---|
| Cancel 同步 | O(1)（3–5 原子 + ≤1 unpark；0 锁 0 扫描 0 分配） | O(1) | O(1) | 不变（#52 三子句保持、零契约修订） |
| 传播 | Θ(R+W′)/hint | k-hint 合并 ⇒ Θ((R+W′)/k)/hint | Θ(R+W′)；墙钟见表 A；**过载传播滞后仍无界（如实保留），但 liveness 由 B3 有界化** | 读账 ÷S 修正；锁持有账新增；「锚点自然醒」边界表述由 B3 的双分支有界证明替代 |
| Worker 握手 | O(1)（epoch 快照 + park/unpark 对） | O(1) | O(1)；**idle 唤醒 ≤ 1/T 每 worker（B3）** | None 分支原语变化 |
| 锚/索引维护 | O(1)/变化（wm store 并入既有锁段） | O(1) | O(1) | 不变 |
| 关闭 | Θ(R+W′) 直扫 + framework_join（有界、无用户代码、不 join worker） | 一次性 | 同左 | **join_workers() 撤销**；post-close hint 终止性论证（§3.5） |
| Spawn/churn | O(1) + 首次调用 +µs 级屏障 | 压缩摊销 O(len) 仅 len>K 时 | O(W_peak)（W≥K 时每 spawn 一次 retain 扫，冷路径） | 新增行 |
| 驻留内存 | O(W_peak + S·(K+1)) 节点（≈数十 KB 上界） | — | 同左；drop 全释放 | **O(累计 spawn) 撤销（B4）** |

**表 C：资源账**

| 形态 | 线程 | 常驻内存 |
|---|---|---|
| tick-only | **0**（守恒） | 堆 + wm/epoch 标量；协调者字段零活跃成本 |
| worker S=1 | 1 + W | 1 parked 线程 + 名册 ≤ max(W, K+1) 节点 |
| worker S>1 | 1 + S + W | S parked 线程 + S scratch Vec（首 drain 惰性至 ⌈R/S⌉）+ 名册 ≤ W_peak + S(K+1) |

**表 D：锁清单（无环）**：`state`；`shard_s` × S（叶）；`start_lock`（叶）；`coord_join`/`shard_joins`（叶）。每临界区至多持一把 ⇒ 等待图无边。与 r3 的差异：registry 单锁 → shard_s 族（性质同，粒度细化）。

## §5 修订后正确性验收

### 5.1 测试基建（cfg(test) 新增件）

| 件 | 用途 | 使用者 |
|---|---|---|
| `startup_gate` | 协调者线程体发布句柄前停靠 | T-X8a/b, T-X14 |
| `fanout_gate[s]`（Vec，S 个） | fanout_shard 取锁后停靠（持锁态） | T-X9 |
| `hint_drop: AtomicBool` | unpark_coordinator no-op 故障注入 | T-X10/T-X10b |
| `fanout_count: AtomicU64` | drain 次数 | T-X8b |
| `scan_count[s]` | 每 shard 节点访问数 | T-X9 |
| per-node `unpark_count` | 逐 worker 唤醒计数（r3 沿用） | T-X3/T-X4/T-X9/T-X11a |
| `registry_len()` 探针 | Σ shard slots len | T-X11a/b |
| `coordinator_exit_count` | 协调者 return 计数 | T-X14 |
| exit 计数 | worker exit_path 计数 | T-X11a/b |
| backstop 覆盖构造器 | PARK_BACKSTOP 测试值（200ms） | T-X10/b |
| spawn 注入计数器 | 协调者/shard spawn 次数 | T-X13/b |
| 回调门（mpsc） | 在途回调持住 | T-X12 |

### 5.2 确定性交错测试总表

| # | BLOCK | 断言核心 | 状态 |
|---|---|---|---|
| T-X1 sticky 闭合 | — | cancel 完整跑完再放 worker 进 park ⇒ 立即返回、无墓碑睡满 | r3 保留 |
| T-X2 协调者交错 | — | 停协调者于 load 后 park 前；注入 hint+unpark；放行 ⇒ 立即 drain | r3 保留 |
| T-X3 非堆顶取消 0 唤醒 | — | 全 parked；取消非堆顶 ⇒ 全员 unpark_count==0 | r3 保留 |
| T-X4 堆顶取消全员唤醒 | — | 取消堆顶 ⇒ 全员 ≥1 且无墓碑睡满（F8 多 worker 版） | r3 保留 |
| T-X5 协调者失效降级 | B5 | panic 注入后 close ⇒ workers 全退、join 成功 | r3 保留 + 扩展 |
| T-X6 wm 竞速窗 | — | 停 cancel 于 wm 读后；注入 register+hint；放行 ⇒ wake-none 判别且仍被覆盖 | r3 保留 |
| T-X7 过载滞后收尾 | — | hint 风暴滞后 N ⇒ close 后全员退出、drain 游标追平 | r3 保留 |
| T-X8a 屏障必要性 | B1 | 发布前 spawn_worker 不返回（负向）；放行后返回即 published | **新增** |
| T-X8b 基线 0 | B1 | pre-start hint ⇒ 首 drain 必发生 | **新增** |
| T-X9 shard 隔离 | B2 | 持锁停 shard0 期间 shard1 完成扇出；scan_count==⌈R/S⌉ | **新增** |
| T-X10 backstop liveness | B3 | hint 全断下空 park worker 在 T+余量内重采样 | **新增** |
| T-X10b backstop 准时性 | B3 | hint 全断下 D=2T 任务在 [D, D+T] 点火 | **新增** |
| T-X11a 摘除不丢活唤醒 | B4 | 压缩后存活 parked worker 仍被 fanout 命中 | **新增** |
| T-X11b churn 上界 | B4 | 1000 次 churn、live=2 ⇒ registry_len ≤ K+2 全程 | **新增** |
| T-X12 close 独立性 | B5 | 在途回调持住时 close 有界返回；放行后 join 成功 | **新增** |
| T-X12b framework_join 面 | B5 | join-once 注册被消费 / 从未启动为 None | **新增** |
| T-X13 tick-only 零线程 | B6 | new+register+tick ⇒ 协调者 spawn 计数 0 | **新增** |
| T-X13b 惰性一次 | B6 | 首次 spawn_worker 返回即 published；第二次不重复创建 | **新增** |
| T-X14 close∧惰性启动竞速 | B1/B6 | 闸门构造下协调者自退、无挂死、drop 干净 | **新增** |

### 5.3 mutation 矩阵（每条必须红；r3 M-X1..M-X8 保留，新增如下）

| 变异 | 红 于 | 备注 |
|---|---|---|
| M-X9 删除启动屏障等待 | T-X8a | B1 承重层 |
| M-X9b drained 追平初始化 | T-X8b | B1 硬纵深层（行为面由首循环兜底——计数断言守护） |
| M-X10a 恢复单一共享 registry 锁 | T-X9 步④ | B2 并行性 |
| M-X10b 恢复全量扫+过滤 | T-X9 步⑦ | B2 读界 |
| M-X11 None 分支回退 park() | T-X10/T-X10b | B3 |
| M-X12 锁外摘除节点 | **不可单测确定性判别** | 判别面 = R2 审查 + 可选 miri（U-X8）——如实标注 |
| M-X13 retain 谓词误摘活节点 | T-X11a | B4 判别性锚 |
| M-X14 close join workers | T-X12 步④ | B5 |
| M-X15 new 即启动协调者 | T-X13 | B6 |
| M-X16 协调者启动不检查 close | T-X14 | B1/B6 竞速自退 |

### 5.4 loom 替代策略

沿用 r3 §10.6 原样（loom 不引入 = ADR-0007 dev 面保守口径；案例表穷尽 + 停靠钩确定性交错 + CI 压力循环三件套；钩间指令级交错不可穷举的诚实边界不变）。r4 新增闸均为 SettleGate 形态，纳入同一纪律。

## §6 UNVERIFIED 升级表（验证方法 / 责任方 / 解锁条件）

| # | 未验证项 | 验证方法 | 责任方 | 解锁条件 |
|---|---|---|---|---|
| U-X1 | park_timeout 精度 vs wait_timeout 过睡分布（**两个消费者**：Some 分支点火 punctuality + None 分支 backstop ρ） | 前置探针 bench：三平台 × 三 deadline 档 × oversleep 分布 p50/p99/p99.9；结果入 manifest | 实现波次（采集），prereg 持有人（归档） | 探针报告归档 ∧ 点火面 CX2 非劣 ∧ ρ_p99 ≤ T/10（backstop 有效档）；不达标 ⇒ gate 变体分支（§3.3 链条），本修订版该面作废重立 |
| U-X2 | unpark 已退出/未启动线程 benignity | 平台探针（exit 后 unpark 循环 + std 文档语义引证）；r4 已收窄面：handle-None 跳过（未启动不再 unpark）+ EXITED 预检，残余 = EXITED 写与扇出读竞速窗 | 实现波次 + 审计复核 | 探针归档 |
| U-X3 | 协调者 drain 吞吐上限与过载滞后实测 | CX4 风暴臂 + CX-lag 扩展 | perf 波次 | prereg 解冻（正确性门通过后） |
| U-X4 | catch_unwind 容纳完备性（panic=abort 构建下进程同亡，契约披露） | 注入测试（T-X5 家族）+ abort 构建契约登记 | 实现波次 | 测试合并 |
| U-X5 | OnceLock::get 的 wait-free 性质（文档未明文） | std 源码/文档引证 + 可选微基准 | 设计岗（论证）+ 审计 | 评审接受 |
| U-X6 | wm nanos 编码的单调钟前提 | clock 契约既有测试 + 编码往返单测 | 实现波次 | 单测合并 |
| U-X7r | shard 锁持有时长与 spawn/close 等待上界（r3 的「锁内 unpark」点经两段式改写） | 锁等待探针（CX3 附属）+ 算术上界（Θ(⌈R/S⌉)·c_r） | perf 波次 + 审计 | prereg 解锁 |
| U-X8 | 回收路径 UB（无 miri/ASAN 运行证据） | R1–R5 形式化审查（已给）+ 可选 miri 约化模型（单 shard、节点数 2、摘除×扇出交错） | 实现波次（证明面）+ 维护者（miri 批准 = D-X-miri） | D-X-miri 裁决；不批准则以不变式审查为终态（如实留痕） |
| U-X9 | close∧惰性启动自退窗的行为验证 | T-X14 门构造测试 | 实现波次 | 测试合并 |
| U-X10 | PARK_BACKSTOP 默认值 | CX-lag/CX4 数据 + P-X5 模型 | perf 波次（出数）+ 维护者（拍板） | prereg 解冻后按数据预注册钉死 |

**审计纪律保持**：以上各项在推荐排序中一律视为未通过项，不得因设计闭合而视为已验证（审计原文要求）。

## §7 X 侧预注册需求清单（供预注册持有人合并；本单不冻结、不采数）

| # | 需求 | 判定 | 驱动 |
|---|---|---|---|
| P1 | W=0/tick-only 臂（基线 B 与 X 同跑）+ 多 Scheduler 实例臂（N=8/64：创建/销毁吞吐、线程峰值） | 描述性 + 资源上界 | B6 |
| P2 | CX-mem：固定 live W=4 × 累计 spawn {1e4, 1e5, 1e6} 采样驻留（registry_len + RSS delta） | **上界判定**：驻留 ≤ W_peak + S·(K+1)；超界 = FAIL | B4 |
| P3 | CX-lag 扩展：空堆 park 后 register 通知延迟分布（hint 正常/限速两态）；持续过载 liveness（无挂死断言）；backstop 唤醒率记账 | liveness 断言 + 描述性 | B3 |
| P4 | CX3 附属：S>1 每 shard 扇出墙钟 + shard 锁等待分布 | 验证表 A 墙钟公式 | B2 |
| P5 | PCX-hintdrop：hint 通道全断注入 ⇒ X（backstop）liveness 保持必过 / r3 形态必红 | 管线判别力闸（PC 系惯例） | B3 |
| P6 | close 延迟臂：close 返回时间分布（含在途回调持住形态） | 描述性 + 不 join worker 语义验证 | B5 |
| P7 | 沿用不动：12 pairs / MDE 5% / paired log-ratio 95% CI / INCONCLUSIVE 纪律 / 环境哨兵 / 分配金丝雀（稳态 scratch 复用口径） | — | — |

**范围声明**：Y 与 R 的精确差异清单、notify_all 内核成本与 gate 锁持有时长的独立记账**不在本单范围**（审计下一轮交付项 3，另有专单）；本清单仅为 X 侧需求输入，冻结权在预注册持有人。

## §8 前置决策与开放问题（P-X / D-X 更新）

| 项 | 状态 |
|---|---|
| P-X1 传播滞后税可接受（prereg CX2 punctuality 非劣，MDE 5% 内） | 保留 |
| P-X2 immortal 驻留预算豁免 | **撤销**（B4 有界驻留取代，不再需要维护者豁免） |
| P-X3 U-X1 探针达标 | 保留（消费者扩为 2） |
| P-X4 U-X2 探针义务 | 保留（面已收窄） |
| P-X5 PARK_BACKSTOP 默认值裁决 | **新增**（域 [100ms,1s]；模型 §3.3；数据后钉死） |
| D-X-loom | 保留 |
| D-X-miri | **新增**（回收路径约化模型） |
| D-X-shards（S 默认与配置面归位） | 保留 |
| D-X-gate-fallback（U-X1 不达标退化授权） | 保留 |
| D-X-coord-restart（协调者可重启 = Mutex 槽位热路径代价） | **新增留档**（被否备选，§3.6） |

## §9 风险与证伪（更新）

| # | 风险 | 证伪条件 |
|---|---|---|
| R-X1 | park_timeout 精度差 ⇒ 紧 deadline 点火回归 | U-X1/CX2 非劣失败 ⇒ gate 变体（§3.3 链条） |
| R-X2 | 中继滞后在紧 deadline 形态不可接受 | CX2 REGRESSED ⇒ X 限定「deadline ≫ 滞后」形态或退方案 2/Y |
| R-X3 | 半年后最疼处（**修订**）：shard 锁在超大 W′ 下的 spawn 等待、W≥K 时压缩的每-spawn O(W) 扫、coord_broken 粘滞语义过粗 | 三者均有界且可量测（CX3/CX-mem）；超预算 ⇒ 重开对应配置面；粘滞语义被否 ⇒ D-X-coord-restart 重估。原 immortal 增长风险**消除**（B4） |
| R-X4 | 引理 X-2 案例表被对抗审查找出第五案例 | 审查推翻 ⇒ wake-none 撤回，cancel 恒发 hint（X 退化为纯中继，判别收益归零） |
| R-X5 | loom 缺位下案例表置信度 | 维护者批 loom ⇒ 先跑约化模型再采数 |
| R-X6 | S>1 启动持久失败的粘滞态语义被判过粗 | 维护者否决 ⇒ D-X-coord-restart 重开（Mutex 槽位代价重估）；默认 S=1 不受影响 |

## §10 判定汇总

- **B1 闭合**：双层机制（发布屏障 = 承重，INV-S1 使审计交错结构性不可达；游标基线 0 = 硬纵深）；确定性测试 T-X8a/b/T-X14（含审计点名的「无屏障必现」构造）。
- **B2 闭合**：真分片（S 把独立锁）+ 两段式扇出；读 Θ(R)、真并行、锁持有 µs 级；spawn/stop/close/exit/reclaim/compact 同步关系全表重证；墙钟公式成立；S>1 形态由「未通过」改为「待 T-X9/CX3 实证」。
- **B3 闭合**：路线 (a) 推荐（两路线算账对比 + 证伪条件）；None 分支 T+ρ 有界、Some 分支锚 deadline 有界——双分支有界活性证明；**零 timeliness 合同修订**（3 条实现波 rustdoc 追加披露）；U-X1 失效链条三级写明。
- **B4 闭合**：EXITED 门控压缩 + Arc 所有权纪律；R1–R5 形式化（R2 = shard 锁互斥替代 grace epoch；R4 = 无索引寻址 ⇒ 无 ABA 载体）；驻留上界 O(W_peak + S·(K+1))；**immortal + P-X2 撤销**；T-X11a/b + CX-mem。
- **B5 闭合**：close 全序重写；现有 close 契约逐条对表全 ✓；不 join worker、不等在途；framework_join 仅框架自有线程（join-once 注册，**无 API 变更**）；post-close hint 终止性论证。
- **B6 闭合**：惰性启动；tick-only 恒零线程（守恒）；失败路径（不拆除 + 粘滞 broken）如实披露；T-X13/b。
- **记账纪律**：关键路径转移口径不变；禁称总 O(1)；定理 B′/引理 X-1/X-2/合并无损/义务路径分离全部原样继承。
- **UNVERIFIED 10 项**保持未验证（三列升级）；推荐前提 = P-X1/P-X3/P-X4/P-X5（P-X2 撤销）。
