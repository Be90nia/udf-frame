<!--
导出说明：本文 = 候选 X 设计工作稿的 issue 就绪版，与工作稿**同一内容**（差异仅为
引用形态：对同批设计包文件名的指称改为批内称谓并内联其承重结论；对 tracked 源码的
行号引用原样保留）。PM 亲验后贴 #337；入库 tracked 路径归 PM 处置。
-->

# 候选 X：A+B+C 完整设计（Global Epoch + Shared Wake Coordinator + Sharding + Demand-driven Wake）

**票**：#337 第三轮设计任务书（审计 2026-12-22 03:42 评论）· 候选 X
**基线**：HEAD `cc27ef2`（#335 C 节修复态，树净）；裁决链：方案 1 已拒（任意 W cancel=Θ(W)，定理 B 已采信）；方案 2 = PRIMARY CANDIDATE（Wake Gate + generation，方案 2 细化单）；方案 3 淘汰。
**性质**：纯设计/证明/尽调/预注册草案。**零产品码改动、零采数、#52/#109 冻结正文不动、方案 2 细化单 与 方案 2 预注册冻结单 不动**（本文对其只有引用）。
**X 的记账定位（任务书 §七 规则，全文强制）**：X 把 Θ(W) 传播工作移出 cancel 调用窗，**只许称「cancel latency 优化 / 关键路径转移」，禁止称「总成本 O(1)」**。定理 B′（§3）证明 Θ(W) 总工作量在给定约束下不可消除。
**诚实声明**：全部判定按证据强度标注（证明 / 论证 / UNVERIFIED）；判不成立的一律判不成立（§6 对 demand-driven 通用索引的主判定）。

---

## 0. 机制规格（Mechanism Spec）

**规格地位**：本章把任务书 §一 的 5 个结构要素落到**可实现级**——数据结构、逐操作内存序、精确算法伪代码、每个线性化点（与方案 2 细化单 §2/§6 同规格）。机制按最优上限设计；O(1)/Θ(W) 结论由证明章节（§3/§6/§11）说话，本章不因预判结果简化机制。

**内存序总则（M-0）**：全协议原子操作一律 **SeqCst**（与仓内 `cancel_epoch/scanned_epoch` 纪律及方案 1 第二轮 R3 裁定一致：不为一处省序引入独立论证负担）。逐字段标注见 §0.1；两处理论上 Relaxed 足够的点（`node.gen` 递增、测试计数器）仍取 SeqCst，保持统一审计面。跨原子 HB 骨架 = `unpark` sync-with `park`（std 文档语义）+ SeqCst 全序；两把 mutex（state / registry）各自独立互斥，**零嵌套**（§8.2）。

### 0.1 数据结构总表（逐字段内存序）

结构体定义见 §2.2；本表补全**每字段的写者/读者/内存序/语义**：

| 字段 | 写者（序） | 读者（序） | 语义 |
|---|---|---|---|
| `wake_epoch` | register / reclaim(reclaimed>0) / cancel(仅判 wake-all)：`fetch_add(1, SeqCst)` | 协调者 `load(SeqCst)`；worker 快照与醒后验证 `load(SeqCst)` | hint 载体；equality-only、永不归零（回绕论证引用方案 2 细化单 §5，不重写） |
| `valid_top_wm` | register / reclaim / tick / close：`store(SeqCst)`，**仅 state 锁内**（I-3） | cancel `load(SeqCst)`（无锁）；无其他读者 | 最早 PENDING deadline 编码；空堆 = `u64::MAX`；写侧全序 = 锁序 |
| `wm_base` | 构造期一次（非原子） | 编码侧 | nanos 基准（U-X6 单调钟契约） |
| `node.state` | worker 自己 `store(EXITED, SeqCst)` | 扇出过滤 `load(SeqCst)` | S0–S5 生命周期位（§8.1） |
| `node.gen` | worker 退出 `fetch_add(1, SeqCst)`（与 EXITED 同临界区） | 观测 | 单调节点序 = gen-stamped 平凡满足（无复用 ⇒ 无 ABA，§8.2） |
| `node.handle` | 线程体首指令构造（经名册锁内 append 才可见，无原子发布面） | 扇出 `unpark()` | immortal ⇒ deref 恒安全（无 UAF） |
| `coordinator_thread` | 协调者线程首指令 `OnceLock::set` | 生产者 `get()`（运行期恒 Some，构造屏障 §0.4） | 无锁读（U-X7） |
| `coordinator_close` | close `store(true, SeqCst)` | 协调者/shard `load(SeqCst)` | 关闭信标 |
| `registry` | spawn append / 无摘除（Mutex） | 协调者 + shard + close 扇出 `lock()` | 冷路径锁；与 state 锁零嵌套 |
| `shard_handles` | 各 shard 线程首指令 `OnceLock::set`（仅 S>1；§2.2 表外新增） | 协调者扇出 `get()` | 构造屏障保证运行期恒 Some（L-S1） |

### 0.2 机制 1：Global Epoch——发布点与 cancel 精确算法

**epoch 语义面（任务书红线兑付）**：`wake_epoch` 只表达「调度视图已失效，版本 n」——**不携带、不压缩任何任务身份**。任务身份的三条独立通道：①tombstone 记账 = `cancel_epoch`/`scanned_epoch`（#123 原样，HeapState 路径）；②判别载荷 = `valid_top_wm`（deadline 编码标量）；③消费 = worker 醒来全量重采样（不读版本差异做决策）。**禁止形态**：把「取消了哪个任务」编码进 epoch 值或 hint 载荷——那是方案 1 路 a 的注册表谓词形态，已被审计记账口径否决。

**epoch 写者全集（无第四者）**：register（每次成功插入）、reclaim（reclaimed>0）、cancel（仅本地判别为 wake-all 时）。close/tick **不写** epoch：close 直扫、tick 属锚点自醒例外（§6.3 升向完备性）。

```rust
// ── register 通知段（:718 既有临界区 + 尾部扩展；行内注释=新增）──────────
let mut s = lock(&shared.state);            // state mutex（毒锁纪律原样）
/* 既有原样：closed 检查 / cap 裁决 / heap.push / next_seq / live++ */
publish_wm(&shared, &s);                    // 新增：wm = encode(peek())；store(SeqCst)；锁内 ⇒ I-3
drop(s);                                    // 先放 state 锁（零嵌套纪律）
shared.wake_epoch.fetch_add(1, SeqCst);     // 新增：hint 发布 —— L-R1（传播请求线性化点）
unpark_coordinator(&shared);                // 新增：OnceLock.get → unpark；**程序序禁换**（M-X7 变异对象）

// ── cancel 通知段（:1127；全程零锁，#109 原样）──────────────────────────
if task.state.compare_exchange(PENDING, CANCELLED, SeqCst, SeqCst).is_ok() {
    // 唯一线性化点 = 此 CAS（不变）；以下全部 O(1)、与 W/S 无关（§11 行 1）
    shared.cancel_epoch.fetch_add(1, SeqCst);        // #123 tombstone 记账（原样）
    let wm = shared.valid_top_wm.load(SeqCst);       // 无锁读（引理 X-2 的判别输入）
    if encode(D) <= wm {                             // D ≤ wm ⇒ 可能存在锚==D ⇒ 保守 wake-all
        shared.wake_epoch.fetch_add(1, SeqCst);      // L-Ca1（传播请求线性化点）
        unpark_coordinator(&shared);
    }                                                // D > wm ⇒ 到此为止：0 hint / 0 unpark / 0 名册访问
}

// ── reclaim 通知段（:976；reclaimed>0 才有通知面，今日语义原样）─────────
let (removed, n) = { lock(state); /*既有快照/扫描/重建/scanned_epoch 原样*/
                     let n = removed.len(); publish_wm(&shared, &s); (removed, n) };
drop_destructors_outside_lock(removed);      // 析构锁外（原样）
if n > 0 {
    shared.wake_epoch.fetch_add(1, SeqCst);  // L-Rc1；位置 = 析构后（今日 notify 位置；D-4 式前置为备选）
    unpark_coordinator(&shared);
}

// ── close（:910；wm 发布 + 名册直扫，不经协调者）────────────────────────
let drained_heap = { let mut s = lock(state);
    /* closed=true; mem::take(heap); scanned_epoch 原样 */
    shared.valid_top_wm.store(u64::MAX, SeqCst);    // wm=∅（+∞ 保守）
    std::mem::take(&mut s.heap) };
for node in shared.registry.lock().iter() {           // 直扫：退出 liveness 不挂协调者（§9）
    if node.state.load(SeqCst) != EXITED { node.handle.unpark(); }    // L-Cl1（逐 worker）
}
shared.coordinator_close.store(true, SeqCst);         // L-Cl2
unpark_coordinator(&shared);                          // 触发协调者退出路径（转达 shard，§8.3）
join_workers(); join_coordinator(); join_shards();    // 无环序（§8.3）

// ── tick 点火（worker 循环内 catch_unwind 包裹，原样）───────────────────
// state 锁内 pop+DONE 后追加一行：publish_wm(&shared, &s)
// wm 上升；无 hint——锚点自醒例外（§6.3；方案 2 细化单 §7.2 tick 例外登记同款论证）

// ── stop（:1232；定向单目标，不广播）───────────────────────────────────
{ lock(state); worker_beacon.store(true, SeqCst); }   // 置位仍在 state 锁内（原样语义）
if let Some(node) = shared.registry.get(worker_id) {          // node index = spawn 返回值，节点永不摘除 ⇒ 恒有效
    if node.state.load(SeqCst) != EXITED { node.handle.unpark(); }    // L-St1：定向单目标
}
```

### 0.3 机制 2：Shared Wake Coordinator——接收结构、合并与传播算法

**接收结构**：无队列、无邮箱——「接收」= 生产者对 `wake_epoch` 的 RMW；「合并」= drain 到当前值（k 个并发 hint → 1 次扇出；无载荷 ⇒ 合并无损，§7.1 证明）。协调者本地仅一个栈上游标 `drained: u64`（单线程所有，非原子）。

```rust
fn coordinator_loop(shared: &Shared) {                    // C1 起（句柄已发布）
    let mut drained = shared.wake_epoch.load(SeqCst);     // 启动追平：C0 期 hint 无丢失（epoch 是持久记录）
    loop {
        // 终止谓词：closing 且追平 —— L-Cx3（关闭判定读定）
        if shared.coordinator_close.load(SeqCst)
            && drained == shared.wake_epoch.load(SeqCst) {
            exit_fanout_shards(shared);                    // 最后一击：unpark 全部 shard（token sticky 保证送达）
            return;                                        // C4
        }
        let target = shared.wake_epoch.load(SeqCst);      // predicate 检查
        if target == drained {
            park();                                       // token sticky：三案例封闭（§4.2 表）
            continue;                                     // 醒后重读（park 允许虚假返回 ⇒ 重算，无损耗）
        }
        drained = catch_unwind(|| drain_upto(shared, target)).unwrap_or(drained);  // U-X4 容纳
    }
}

fn drain_upto(shared: &Shared, target: u64) -> u64 {
    // 合并提交 —— L-Cx2：k 个 hint（target−drained 个版本）→ 1 次扇出
    if SHARDS == 1 { fanout_slice(shared, 0); }
    else { for i in 0..SHARDS { unpark_shard(shared, i); } }   // 根→shard 一跳；token 合并
    target                                                // 游标推进 = 合并完成
}

fn fanout_slice(shared: &Shared, shard: usize) {
    let reg = shared.registry.lock().unwrap_or_else(PoisonError::into_inner);
    for (i, node) in reg.iter().enumerate() {
        if i % SHARDS != shard { continue }               // 静态分片：index % S（无存储字段）
        if node.state.load(SeqCst) == EXITED { continue } // U-1 面收窄（竞速窗残余，§8.2）
        node.handle.unpark();                             // L-F1（逐 worker 唤醒发出点；锁内外部调用，U-X7 评审点）
    }
    // 锁随 reg drop 释放；持锁期间无分配/无用户代码/无 HeapState（CW1 零分配对账）
}

fn shard_loop(shared: &Shared, shard: usize) {            // 仅 S>1
    loop {
        park();                                           // 根多次 unpark 在 token 中合并（天然 coalescing）
        if shared.coordinator_close.load(SeqCst) { return }   // 先醒后查：根退出路径保证最后一击送达
        fanout_slice(shared, shard);
    }
}

fn unpark_coordinator(shared: &Shared) {
    if let Some(t) = shared.coordinator_thread.get() { t.unpark(); }   // 运行期恒 Some（构造屏障）；None = 防御分支
}
```

**职责边界形式化（任务书 §一-1-2 红线）**：

**不变式 B-1（协调者可达面白名单）**：协调者/shard 线程全程可达操作集合 ≡ {`wake_epoch.load`, `coordinator_close.load`, `registry.lock`, `node.state.load`, `node.handle.unpark`, `park`, 本地游标读写}。集合外任一操作 = 协议违约（HeapState 读写、用户回调、析构、Clock、telemetry、堆分配、任何第二把调度锁）。fitness function：实现 PR 附扇出函数体符号清单审计（白名单外符号 = 拒收）。

**不变式 B-2（无 HeapState 知识依赖）**：drain 决策不需要堆拓扑——判别已在生产侧完成（cancel 本地 1-bit / 锁内 wm 发布 / close 直扫）。这是「协调者不承担 HeapState 操作（连只读 peek 都不做）」可满足的机制前提：**判别与传播分离**（判别 = O(1) 标量不等式，生产侧；传播 = 无判别 wake-all，协调侧）。

### 0.4 机制 3：Sharded Coordinator 结构规则（含各自线性化点）

| 规则项 | 具体规则 | 线性化点 |
|---|---|---|
| shard 数选择 | S = 构造期配置 `wake_shards`（默认 **1**；建议域 {1,2,4,8}；选取模型见 §5.2）；**运行期不可变** | —（配置面） |
| 创建 | `Scheduler::new` 一次性 spawn 根协调者 +（S>1）S 个 shard；每线程首指令发布 `thread::current()` 入各自 OnceLock；**构造屏障**：`new` 返回前有界等待全部句柄发布（构造期一次性，µs 级；spawn 失败 = 构造期 typed 错误面） | **L-S1** = 各 shard 句柄 OnceLock 发布；屏障完成 ⇒ 运行期无「句柄未发布」窗 ⇒ 扇出恒可达（对比：协调者无屏障需求——C0 期 hint 已入 epoch，启动追平覆盖） |
| 运行 | shard 只被根 unpark 驱动（token 合并）；不读 `wake_epoch`（无载荷 hint ⇒ 无需游标；启动追平在屏障下为空集） | 扇出点 = L-F1（§0.3） |
| 销毁 | close 序：直扫 workers → `coordinator_close=true` + unpark 根 → 根退出路径 unpark 全部 shard（最后一击）→ join 序 = workers → 根 → shards（无环，§8.3） | **L-S3** = shard 读定 close 后 return；join 完成即回收 |
| 扩容 | **不支持**（运行期改 S 的 quiescence/迁移协议被否，§5.3 留档） | 变体定义 **L-S2\***：S 配置交换点，前置 = 全 worker parked quiescence（被否形态仅留档） |
| 迁移 | 主形态 **N/A**：分片归属 = `node_index % S` 纯函数，无存储字段 ⇒ 无迁移状态；worker 亲缘随节点序恒定 | 同 L-S2\* |
| 故障恢复 | 根与 shard 的循环体整体 `catch_unwind`（容纳后继续，**无重启**——重启需求被否：句柄原子交换面需 ArcSwap 类能力，§8.3）；panic=abort 构建下进程同亡（U-X4 契约披露）；close/stop/workers 直连路径与协调者存活解耦（§9 故障隔离） | —（容纳非重启） |

### 0.5 机制 4：Demand-driven Wake——最接近可行结构、否决链与幸存形态

**最接近可行的完整结构（AnchorIndex，按最优上限设计后否决——判不成立 ≠ 不给结构）**：

```rust
// 候选结构：worker 锚有序索引（小顶堆形态，支持「锚 ≥ D」范围查询 → 定向唤醒 k 个）
struct AnchorIndex { inner: Mutex<BinaryHeap<(u64 /*encode(anchor)*/, u32 /*node_id*/)>> }
// worker 每轮锚写回：lock → push((encode(d), id)) → unlock            —— O(log W′) 锁内
// worker 醒来/退出：lock → pop 自身条目 → unlock                      —— O(log W′) 锁内
// cancel：lock → 收集 {a ≥ encode(D)} 的 node_id → unlock → 逐个定向 unpark
//         （堆顶取消形态 k = W′ ⇒ 退化为 wake-all——判别力自动坍缩到 1-bit）
```

**否决链（四环，每环独立成立）**：
1. **区分力坍缩（引理 X-1，§6.1）**：多 worker 对等互抢 pop（F3，无分区归属）⇒ 稳态全部 parked 锚相等（同一堆顶）⇒ 「受影响集合」只有 ∅ / 全体两态 ⇒ range 索引的区分力在稳态为**零**；判别所需全部信息 = 「D 是否为有效堆顶」= 1 bit，可由 O(1) 标量（wm）承载。
2. **热路径锁税（§6.2）**：锚写回在 worker 每轮循环 ⇒ 每轮 2 次 O(log W′) 全局 Mutex 段 ⇒ worker 热路径新增全局锁面 + 锁争用——违反「热路径不新增锁面」预算纪律；而其收益（非堆顶取消 0 唤醒）已被 wm 判别以 O(1) 拿到。
3. **无载体（std 面）**：`BinaryHeap`/`BTreeMap` 非并发安全；锁free 有序结构须自造 ⇒ 第二套机制（红线）+ 无锁读一致性难题（方案 1 第二轮 §3.4-i/ii 同判原样适用）。
4. **定向收益不存在（①的推论）**：「定向唤醒 k≪W′」只在锚多样世界有价值；锚多样世界在本架构中不存在 ⇒ 该结构的全部复杂度都在为不存在的区分力付费。

**幸存形态（部署机制）** = watermark 单标量 + cancel 本地 1-bit 判别 + wake-all 扇出：

```rust
fn publish_wm(shared: &Shared, s: &HeapState) {              // 仅 state 锁内调用（I-3）
    let wm = match s.heap.peek() {
        Some(Reverse(e)) if e.task.state.load(SeqCst) == PENDING => encode(e.deadline),
        _ => u64::MAX,                                        // ∅ / 堆顶非 PENDING ⇒ +∞ 保守
    };
    shared.valid_top_wm.store(wm, SeqCst);
}
// cancel 判别与 wake-none 健全性 = 引理 X-2（§6.3 四象限表），此处不重复
```

（保守化说明：peek 命中墓碑时 wm 记 +∞ 会把下一次 cancel 的 `D ≤ wm` 判别推向 over-wake——方向安全；更精确值由 reclaim/tick 的下一次 publish 修正。）

### 0.6 机制 5：Worker 协议——park 前注册、epoch 二次验证与四线性化点

```rust
fn worker_loop(sched: Arc<Scheduler>, stop: Arc<AtomicBool>) {
    // L-W1【register】：名册 append（handle = thread::current()）——早于首次 park（任务书
    // 「park 前完成注册」）；append 提交即线性化；此后扇出/stop 直连可命中本 worker；
    // 早到的 unpark 最坏 = token 置位 ⇒ 首 park 即返（sticky 闭环，非 UNVERIFIED）。
    let my_node = register_into_registry(&sched.shared);

    loop {
        sched.shared.worker_passes.fetch_add(1, SeqCst);            // 既有计数（原样）
        // ② 终态检查（无锁，原样）
        if stop.load(SeqCst) || sched.is_closed() { exit_path(&my_node); return; }
        // ③ 清扫（原样）
        sched.reclaim_cancelled();
        // ④ 锚相（原样）：state 锁内墓碑弹出 + 堆顶 PENDING 确认；Clock 锁外取样（issue#101）
        let park_until = sched.next_pending_deadline();
        let now = sched.shared.clock.now_instant();
        match park_until {
            Some(d) if d <= now => { tick_caught(); }               // 既有点火（catch_unwind 原样）
            Some(d) => {
                // ⑤ 终检（state 锁内，原样三项：stop/closed、更早 deadline、堆顶墓碑）
                // ⑥ park 前 epoch 二次验证的取值侧（任务书 §一-1-5）：
                let e_snap = sched.shared.wake_epoch.load(SeqCst);
                drop(state_guard);                                   // 放 state 锁（X：无锁入睡）
                // ⑦ 无锁入睡：「终检—入睡」窗由 token sticky 封闭（§4.2 三案例对 worker
                //    同构：此窗内任何 hint/直扫/stop 的 unpark ⇒ token 置位 ⇒ park 即返；
                //    今日 F13 ns 级残余窗在此结构性闭合，§10.2-4）
                park_timeout(d - now);
                // ⑧ 醒来（unpark/超时/虚假）→ 版本验证 + 全量重采样（任务书「验证版本并重算锚」）
                if sched.shared.wake_epoch.load(SeqCst) != e_snap { note_drift(); }  // 观测位（见下）
                continue;                                            // 回 ②：不沿用旧 deadline
            }
            None => {
                // 终检（原样）→ epoch 快照 → 无限期 park（零自旋关键面；token sticky 同封闭）→ 同 ⑧
                park();
                continue;
            }
        }
    }
}

fn exit_path(node: &WorkerNode) {                 // L-W3【exit】
    node.gen.fetch_add(1, SeqCst);                // 先 gen 后 state ⇒ 扇出读到 EXITED 时 gen 已新
    node.state.store(EXITED, SeqCst);             // 扇出过滤闸；此后 unpark 仅剩竞速窗（U-1 残余）
}                                                 // 线程 return；handle Arc 由节点 immortal 持有（§8.2）
```

**epoch 快照/验证的诚实定性（禁夸大）**：token sticky 已使 unpark 不可能丢失（§4.2/§10.2），故 ⑥⑧ 的版本对比**不承载 liveness**——它的协议角色 = ①漂移观测位（M-X 系变异的量化证物：丢 unpark 变异下 drift 计数与墓碑睡满断言双红）；②非 sticky 原语（gate/Condvar 退化形态，§4.3）下的必要防线预埋；③任务书 §一-1-5 的字面兑付。**禁把它写成「防止丢唤醒的机制」——那是 sticky 的功劳**。

**四线性化点汇总**：

| 点 | 定义 | 形态 |
|---|---|---|
| **L-W1 register** | 名册 append 提交（线程体首指令，早于首 park）；早到的生产者 unpark 最坏 = token 置位 ⇒ 首 park 即返 | 主形态 |
| **L-W2 migrate** | 主形态 **N/A**（分片归属 = `index % S` 纯函数，无迁移状态，§0.4）；被否 resize 变体中定义为「S 配置交换点（前置 quiescence）」 | 变体留档 |
| **L-W3 exit** | `gen++` + `EXITED` store（同临界区，先 gen 后 state）⇒ 扇出从此跳过本节点 | 主形态 |
| **L-W4 restart** | worker 重启 = 宿主 `try_spawn_worker` 新线程 = 新节点 append（L-W1 重演）；旧节点永驻 EXITED ⇒ **无槽复用 ⇒ restart 无 ABA**（方案 1 第二轮 U-3a/U-7 结构性回避，§8.2）；worker panic 既有语义（panics 计数 + 退出）原样 | 主形态 |

## 0.9 对照清单（任务书条款 → 本文落点）

| 任务书条款 | 落点 |
|---|---|
| §一-1 要素 1 Global Epoch（发布点结构/内存序/cancel 精确算法/不压缩红线） | **§0.1、§0.2** |
| §一-1 要素 2 Shared Wake Coordinator（提示结构/传播伪代码/职责边界形式化） | **§0.3** |
| §一-1 要素 3 Sharded Coordinator 结构规则（数量/创建销毁/扩容/迁移/故障恢复+线性化点） | **§0.4**（复杂度账另见 §5） |
| §一-1 要素 4 Demand-driven（索引具体结构；判不成立时给最接近可行结构与否决链） | **§0.5**（判定证明另见 §6） |
| §一-1 要素 5 Worker 协议（park 前注册+epoch 二次验证/醒来验证重锚/四线性化点） | **§0.6** |
| §一-1 目标结构五条（组件契约与红线逐条） | §2（机制级伪代码见 §0） |
| §二 C-1 不可能性边界（原语无关推广 + 三本账 + 关键路径转移标注） | §3 |
| §二 C-2 Coordinator 自身状态机与「检查—发布—park」交错 | §4 |
| §二 C-3 分片三模型（固定 S / S 随 W / 分层 tree）复杂度账 | §5 |
| §二 C-4 Demand-driven 索引维护成本（允许判不成立） | §6（主判定：通用索引不成立；幸存形态 = 单标量 watermark） |
| §二 C-5 事件合并语义（可合并 vs 不可丢弃；tombstone 记账分离证明） | §7 |
| §二 C-6 生命周期/ABA/迁移/回收（S0–S5、gen-stamped slot、coordinator 崩溃/重启） | §8 |
| §二 C-7 有界队列/背压/公平（若适用——本文判定：适用但形态特殊） | §9 |
| §六 统一正确性验收 7 项 | §10（10.1–10.7） |
| §四 统一复杂度记账格式（三本账 + 五行账，avg/摊销/最坏） | §11 |
| §五 统一性能预注册 | §13（修订草案，引用冻结单 §0.1 修订规则；**未合并、未采数**） |
| §七 统一对照矩阵 + 推荐排序位置与前提 | §12 |
| 原语三难承重约束（futex 无 notify_all / park 严格单线程 / Condvar 广播=方案 2 gate） | §1 F12、§4.2、§12 |

---

## 1. 承重事实基线

继承方案 1 第二轮设计提交（#337，2026-12-22）的 F1–F12（全部在 cc27ef2 源码核实，行号有效；本文内联 X 直接承重的子集）：

| # | 事实 | 证据 |
|---|---|---|
| F1 | 无 worker 注册表是现状；worker 数无上限（无 MAX_WORKERS，模块文档明文） | `scheduler.rs:18-19`、`:1048-1062` |
| F3 | 生产建议单 worker；多 worker 为对等冗余点火器（互抢 pop，无 leader 语义） | `scheduler.rs:1003`、`:19-20` |
| F4 | 现行 cancel：retire CAS → `cancel_epoch++` → `signal.notify_all()`（代码面 O(1)；内核面 O(waiters) 从未记账——F11 口径） | `scheduler.rs:1113-1135` |
| F5 | 5 个生产通知站点：register `:718` / close `:910` / reclaim `:976`（reclaimed>0） / cancel `:1127` / 停信标 `:1232`（+测试 teardown 3 处） | HEAD 逐行核对（方案 1 第二轮 §1、方案 2 细化单 §4.1 勘误口径一致） |
| F6 | worker 锚 = `next_pending_deadline()`（跳过堆顶墓碑后的最早 PENDING deadline）；parked worker 的锚恒等于其入睡前最后一次有效堆顶读值；None 分支无限期 park | `scheduler.rs:854-884`、`:1246-1353` |
| F7 | 「驱动不为墓碑多醒一拍」是模块文档明文契约（堆顶墓碑剪除 + 取消堆顶后必须重算锚） | `scheduler.rs:90`、`:857-861` |
| F8 | 「取消堆顶后 worker 必须重算锚」有确定性回归测试钉死 | `scheduler.rs:2241-2266` |
| F11 | 审计记账口径：O 记账 = 代码面算法操作数（注册表访问、原子操作、唤醒调用数渐近），内核 syscall 数不记账（与现行 notify_all 同基） | 审计 03:09 §二 R-b |
| F12 | 原语三难：`AtomicU64::wait/notify_*` stable E0599 双探针（1.96.0+1.87.0）；`park/unpark` 严格单线程定向但 **token sticky（unpark-then-park 即返，1.0.0 文档语义）**；Mutex+Condvar 有广播但即方案 2 的 gate | 方案 1 尽调判定矩阵 #1/#5；E0599 双探针（pinned 1.96.0 与 MSRV 1.87.0 上 `AtomicU64::{wait,notify_one,notify_all}` 均 E0599）随第一/二轮提交归档 |
| F13 | 现行 cc27ef2 残余窗口：cancel CAS 落在 worker「堆顶终态复检与 wait 原子放锁之间」（ns 级）——全闭合需取消侧持锁，被 #109 停靠测试禁止 | `scheduler.rs:1308-1321` 注释原文 |
| F14 | `OnceLock`（1.70 稳定）、`Thread::unpark/park/park_timeout`（1.0）、`catch_unwind`（1.0）全部 ≤ MSRV 1.87，纯 std，零依赖（ADR-0007 不触） | std 文档版次 |
| F15 | worker 全部 park 形态都在**持 state 锁**下 `wait/wait_timeout`（Condvar 原子放锁）；X 改为无锁 park()，检查-park 窗由 token sticky 封闭（§4.2、§10.2） | `scheduler.rs:1322-1353` |

---

## 2. 架构总览与组件契约

> 机制级伪代码与内存序逐点标注集中在 §0 机制规格；本章只留组件契约、数据结构与红线。

### 2.1 组件分解（任务书 §一-1 五条逐一对号）

```
生产者（5 站点，全部保持/收敛为 O(1) 同步路径）
  register :718    → state 锁内堆操作（原样）→ 锁内 watermark 发布 → 锁外 hint（epoch RMW）→ unpark(根协调者)
  cancel  :1127    → CAS → cancel_epoch++ → watermark 本地读判别 ─┬─ D>watermark ⇒ 无需唤醒：到此为止（0 通知）
                     （全程零锁，#109 原样）                      └─ D≤watermark ⇒ hint + unpark(根协调者)
  reclaim :976    → state 锁内清扫（原样）→ 锁内 watermark 发布 → 锁外 hint → unpark(根协调者)
  close   :910    → state 锁内关闸清堆（原样）→ watermark=∅ → 注册表直扫逐 worker unpark（**不经协调者**）
  stop    :1232   → 信标置位（原样）→ **定向 unpark 本 worker**（不经协调者、不广播）
                                   │
  ▼ hint = 无载荷的「调度视图失效」版本号递增（全局 epoch，单调）
根协调者（1 线程，park token 入睡）
  drain hint →（S=1 时本体即分片）→ 按 shard 扇出 unpark(shard 协调者)
                                   │
  ▼ S 个 shard 协调者（各 1 线程，park token 入睡；S=1 时无此层）
  各自遍历名册自分片（node_index % S）→ 逐 worker unpark（Θ(⌈W/S⌉) 并行）
                                   │
  ▼ worker（park token 入睡，锚相协议与今日同形 + epoch 快照防御位）
  醒来（unpark/超时/虚假）→ 全量重采样 → 重算锚 → 重 park
```

- **A Global Epoch**：`wake_epoch: AtomicU64`（单调、永不归零、equality-only 语义面）=「调度视图失效版本」。**任务书红线兑付**：具体任务取消事件**不压缩进 epoch**——任务身份走 `cancel_epoch`（#123 tombstone 记账，原样）与 watermark（deadline 编码标量，§6.3）；`wake_epoch` 只回答「视图变过没有」，不回答「谁变了」。
- **B Shared Wake Coordinator**：专职传播线程。**不承担**：业务回调、HeapState 读写（连只读 peek 都不做——watermark 把判别前移到 cancel 本地与锁内生产者，§6.3）、用户析构、Clock 取样。协调者全程**零锁**（只碰 `wake_epoch` 原子与名册锁 §8.2——名册锁为冷路径锁，§11 记账）。
- **C Sharding**：名册按 `node_index % S` 静态分片；S 在 Scheduler 构造期定死（默认 1），**不支持运行期改 S**（理由与被否的 resize/migration 方案见 §5.3、§8.4）。
- **Demand-driven Wake**：**幸存形态 = cancel 本地 1-bit 判别**（D vs watermark，O(1)，§6.3 证明）。通用「deadline→worker 有序索引」判不成立（§6.2）。
- **Worker**：park 前完成名册注册（线程体首条指令 append node）+ epoch 快照（防御位，诚实定性见 §2.3-④）；醒来全量重采样重算锚（同今日）。注册/退出/关闸均有线性化点（§10.1）。

### 2.2 新增数据结构（签名级，非实现）

```rust
struct Shared {
    …现有字段全部不动…

    /// A：调度视图失效版本（hint 载体）。生产者只在「需要 wake-all」时递增；
    /// 协调者 drain 到当前值。equality-only + 永不归零（回绕论证与
    /// 方案 2 细化单 §5 同款：u64、µs 窗、584 年@10^9/s，不重写）。
    wake_epoch: AtomicU64,
    /// 最早 PENDING deadline 的 nanos-since-base 编码（§6.3）；空堆 = u64::MAX。
    /// 只由 **state 锁内** 的临界区发布（锁序串行化 ⇒ 写侧全序）；cancel/协调者
    /// 无锁 SeqCst 读。
    valid_top_wm: AtomicU64,
    /// 构造期基准 Instant（Clock 单调前提，U-X6）。
    wm_base: Instant,
    /// B/C：worker 名册（追加不摘除，§8.2）。冷路径锁：spawn/close/协调扇出用。
    registry: Mutex<Vec<Arc<WorkerNode>>>,
    /// B：协调者线程句柄（worker 首指令发布；OnceLock::get 无锁读，U-X7）。
    coordinator_thread: OnceLock<Arc<Thread>>,
    /// 关闭信号（协调者退出条件，§8.3）。
    coordinator_close: AtomicBool,
}
struct WorkerNode {
    handle: Arc<Thread>,      // 永不释放（随 Shared::drop 统一回收）⇒ 无 UAF
    gen: AtomicU64,           // 单调 node 序（= gen-stamped slot 的平凡满足，§8.2）
    state: AtomicU8,          // S0–S5 生命周期位（§8.1）；EXITED 被扇出过滤
    // 无 anchor 字段：X 的协调者扇出是 wake-all，不做逐槽谓词读（§6.1/§6.2 判定）
}
```

### 2.3 组件职责边界表（红线对号）

| 组件 | 碰什么 | 不碰什么（任务书 §一-1 红线） |
|---|---|---|
| cancel 同步路径 | TaskCell CAS、`cancel_epoch++`、`valid_top_wm` 无锁读、`wake_epoch++`（仅 wake-all 时）、`unpark(协调者)` | **零 mutex、零堆操作、零注册表读、零回调/析构**——#52 三子句与 #109 全保持、**零契约修订**（对比方案 2 需修订 #52/#109，§12） |
| 协调者/shard | `wake_epoch` 读、名册锁、`unpark(worker)` | HeapState（连读都不做）、回调、析构、Clock、telemetry |
| watermark 发布者 | state 锁内 1 次 SeqCst store（register/reclaim/tick/close 四类既有临界区尾部） | 不新增临界区、不加锁段长度 |
| worker | 今日循环原样 + epoch 快照 + 名册注册（仅 spawn 一次） | 锚相/双检/析构/Clock 全原样 |

配置边界（单列，骨架纪律）：`wake_shards: usize`（构造参数/模块配置面；默认 **1**；作用域 = 每 Scheduler 实例；**不支持热更新**，重启生效；改动 S = 结构性选型非调参）。协调者/shard 线程数 = 1 + (S>1 ? S : 0)。无密钥、无权限面。关闭协议不受此配置影响（close/stop 直连路径与 S 无关，§9）。

---

## 3. C-1：Cancel O(1) 与即时全员唤醒的不可能性边界（定理 B′，原语无关）

### 3.1 三本账定义（全文记账骨架）

| 账 | 定义 | 观察者 |
|---|---|---|
| **cancel 同步路径** | `cancel()` 调用窗内执行的算法操作（调用者等待的延迟） | cancel 调用方 |
| **通知传播路径** | cancel 返回**之后**发生的枚举/扇出/逐 worker 唤醒工作 | 系统总账（非调用方） |
| **worker 重算路径** | 每个被醒 worker 重采样-重锚的一次性成本 | 各 worker |

### 3.2 定理 B′（原语无关形式）

**约束集**（全部为已裁决/已冻结的合同事实）：

- (i) W 无上限（F1，MAX_WORKERS 未获批）；
- (ii) worker 可无限期 park（None 分支，F6；无定期自醒、无有界陈旧——方案 3 已淘汰）；
- (iii) cancel 同步路径可用原语类中**无广播唤醒**：每次唤醒发出的操作至多命中 1 个 parked 线程（park 体系 token 语义；futex 广播 stable 不可用，F12）——此为**原语类公理**，不绑定 park/unpark 实现；
- (iv) 不为墓碑多醒一拍契约保持（F7/F8/F9）：每个锚失效的 parked worker 必须在其陈旧锚 deadline 到来前被重锚；
- (v) worker 不轮询共享事实（重检只在醒后执行——「共享事实比对」需先醒，不能替代唤醒本身）；即 cancel 负责触发重检。

**引理 1（继承 方案 1 第二轮 §3.2，原样）**：cancel 取消当前有效堆顶任务 ⇒ 全部 parked worker 的稳态锚同时失效（K = W）。

**定理 B′**：在 (i)–(v) 下，「cancel 返回前所有受影响 worker 已被唤醒」与「cancel 同步总工作量 O(1)」不可同时成立。更强地：无论传播工作放在哪个线程，**受影响 parked worker 的唤醒发出操作数下界为 Θ(K)**，且（无广播下）命中 K 个独立 parked 线程需要对每线程定向发出 ⇒ 总工作量 Θ(W) 在最坏形态（堆顶取消）不可消除，只可在「cancel 调用窗内」与「cancel 调用窗外」之间**选址**。

**证明（论证级）**：
1. 由 (iv)+(v)，每个锚失效的 parked worker 必须被唤醒事件触达才能重锚；触发它的只能是指向它的唤醒发出操作（(iii)：单发至多命中 1 线程；(v)：排除自醒与轮询）。
2. 命中 K 个不同的 parked 线程需要 ≥ K 次这样的发出操作（每次至多覆盖 1 个目标；无广播原语不存在 1 次发出覆盖 K 线程的形态）。
3. 这 K 次发出操作是**算法操作**（F11 口径计入渐近）。若全部落在 cancel 调用窗内 ⇒ cancel 同步账 Θ(W)，违背 O(1)。若非全部落在窗内 ⇒ cancel 返回时存在已失效锚的 worker 尚未被触达 ⇒ 「返回前全员已醒」不成立。∎

**出口枚举（为何每个出口都在 X 领地之外/之内如实标注）**：

| 出口 | 定性 |
|---|---|
| E1 MAX_WORKERS（W 常数化） | 合同变更，审计已拒（禁人为常数化除非独立容量需求+维护者批准）——X 不采用 |
| E2 广播原语 | stable std 不存在（F12 双探针）——X 不采用 |
| E3 定期自醒/有界陈旧 | 方案 3 领地，已淘汰——X 不采用 |
| E4 leader/follower（受影响集缩到 1） | 改变 worker 对等模型（F3），超出本票领地——X 不采用 |
| **E5 关键路径转移（协调者异步传播）** | **X 采的唯一出口**：Θ(W) 发出操作由协调者/shard 在 cancel 窗外执行；总账不变，cancel 调用窗 O(1) |

### 3.3 X 在定理下的记账定位（任务书 §七 规则兑付）

- cancel 同步账：O(1)（§11 行 1）。**#52 三子句全保持且零契约修订**（无锁可锁、无堆可扫、操作数与 W 无关；unpark 不是锁）。
- 传播账：**Θ(R) 读 + Θ(W′) 发出**（R=名册累计节点，W′=在册 worker），**全程标注：关键路径转移，非 O(1) 化**。协调者本身唤醒的墙钟 = O(S hops + ⌈W/S⌉)（§5）。
- worker 重算账：O(1)/次 × 受影响数 ⇒ 堆顶取消形态聚合 Θ(W)。
- **任何把 X 描述成「总成本 O(1)」的文本都违反本文纪律**；X 的收益限定为：①调用窗缩到常数；②非堆顶取消**完全零唤醒**（§6，继承 方案 1 第二轮 引理 1 的非堆顶=0 唤醒结论，且以 O(1) 判别达成——这是对路 a Θ(W) 读扫的实质改进）；③墙钟扇出 ÷S。

---

## 4. C-2：Coordinator 自身状态机与 lost-wakeup 封闭

### 4.1 状态机（C0–C5）

```
C0 未启动           OnceLock 空；hint 可发布（epoch 已递增），无人 unpark —— 无害：协调者
 │                   启动后首轮 drain 会追平（epoch 是持久记录，hint 不丢）
 │ spawn → 线程体首指令 thread::current() → OnceLock 发布
C1 运行/已发布       生产者可 unpark
 │ load(wake_epoch)==drained 且 !closing
C2 空闲入睡          park()（token sticky）
 │ token 消费 / 虚假返回
C3 drain 中          读 wake_epoch 当前值 → 扇出（S=1：直接遍历名册；S>1：unpark S 个 shard
 │                   —— shard 侧同构三案例握手，token sticky 同款封闭）
 │ drained==当前值
 ├─ !closing → 回 C2
 └─ closing（coordinator_close==true 且 drained 追平）→
C4 退出中            return（无线程持有锁、无句柄泄漏）
 │ join（close 顺序：先 join workers → 置 closing → unpark → join 协调者，§8.3）
C5 已退出并回收
```

线性化点：hint 发布 = `wake_epoch.fetch_add`（SeqCst）；drain 提交 = 协调者本地 `drained` 游标推进（单线程，无需原子）；关闭判定 = `closing && 追平` 的读定。

### 4.2 「最后 predicate 检查 — 通知发布 — 进入 park」交错封闭证明

协调者入睡原语选择：**`Thread::park`（token sticky）**。生产者序（P-X-A，程序序强制）：`状态提交（CAS/锁内堆操作）→ [watermark 发布（仅锁内生产者）] → wake_epoch.fetch_add → unpark(协调者)`。

SC 全序下三案例穷尽（协调者视角：load(wake_epoch) 记 L，park 记 P，生产者 hint RMW 记 H、unpark 记 U）：

| 案例 | SC 序 | 结果 |
|---|---|---|
| 1 | H → U → L | L 见新值 ⇒ 不 park，直接 drain ✓ |
| 2 | L → H → U → P | token 已置位（sticky：unpark-then-park 即返，F12）⇒ P 立即返回 ⇒ drain ✓ |
| 3 | L → P → H → U | park 被 U 唤醒 ⇒ drain ✓ |

无第四案例（SC 全序无并列，同 方案 1 第二轮 §8-A1）。**happens-before 链**：H 序前于 U（程序序 + SeqCst）；U sync-with P（park 文档语义，方案 1 尽调 §4.5）；P 返回后对 `wake_epoch` 的 SeqCst 读必见 H ⇒ **协调者不可能在 hint 已发布的情况下入睡不醒**。这就是方案 2 用 gate mutex + 同锁 notify 才买到的原子性，X 用 token sticky 等价买到——**前提是唤醒目标唯一**（协调者/shard 各 1 线程），这正是 park 体系擅长而 Condvar 不需要的 1:1 形态（三难约束的正面利用）。

shard 层同构：根 unpark(shard_i) 的三案例同表成立；shard 无需读 `wake_epoch`（hint 无载荷，§7），其 park→扇出→park 循环只受 token 驱动；多次根 unpark 在 token 中合并（天然 coalescing）。

### 4.3 诚实结论（任务书预期的「递归出 gate」问题）

- **本设计（token 变体）不内嵌方案 2 组件**：协调者入睡用 park token，workers 入睡也用 park token（§2.1），全协议无第二把 mutex；协调者握手与方案 2 的 C4 证明**同构但不同原语**—— rendezvous 问题的证明模式继承自 C4/方案 1 第二轮 四落点法，载体是 stickiness 而非「同锁 notify」。
- **条件性如实申报**：若实现波次否决 park_timeout 的点火精度（U-X1，§10.7）而回退 Condvar 形态，则 workers 的等待-交接必须回到方案 2 的 gate 协议，**X 即整体退化为「方案 2 + 协调者中继 + cancel 判别」的内嵌形态**——该退化形态仍自洽（gate 变体在 §12 矩阵单列），但「零契约修订」优势消失（cancel 过 gate mutex 需 #52/#109 修订，与方案 2 同账）。**选择 token 变体为主形态的理由**：它是唯一同时保住 #52 零修订 + lost-wakeup 结构性消除的形态（§12）。

---

## 5. C-3：分片三模型复杂度账

记 R = 名册累计节点数（≥ W′=在册 worker；§8.2 追加不摘除），c_u = 单次 unpark 成本，c_h = 一跳中继成本。

### 5.1 三模型对照

| 模型 | cancel 同步账 | 传播墙钟 | 传播总工作量 | 资源/内存 | 重平衡 | 判定 |
|---|---|---|---|---|---|---|
| **固定 S（X 主形态）** | O(1)（1 unpark 打根） | **O(S·c_h + ⌈W′/S⌉·c_u)**（S 路 shard 并行） | Θ(R 读 + W′ 发出)——**不随 S 减少总量** | 1+S 线程常驻（parked ≈ 零 CPU） | 无（`index % S` 静态、追加稳定） | **采纳**。诚实细则：固定 S 只把墙钟常数除以 S，**渐近上仍是 Θ(W′)**——「O(W/S)」是并行加速比表述，不是渐近改善，禁写成后者 |
| S 随 W（S=⌈W′/K⌉） | O(1) | O(K + log 因子) 近常数 | 同上 Θ(R+W′) | **S=Θ(W) 条线程**——把 Θ(W) 以线程资源形态重新付出；F2 无上限 ⇒ 线程数无上限 | S 变化 ⇒ 分片重映射 = migration 协议（§8.4 被否） | **不采纳**（W=2048 ⇒ 数百线程睡岗；「O(1) cancel」在字面存活只因 W 条线程先于 cancel 存在——这是记账游戏，如实拒绝） |
| 分层 tree（B 叉 × L 层） | O(1)（打根） | O(L·c_h + (W′/B^L)·c_u) | Θ(R+W′) 同上；每中继节点 O(B) 扇出 | 1+ΣB^i 线程 | re-parenting 迁移窗口（复杂度高于静态模型一档） | **不采纳，登记为被否备选**：对现实 W（生产建议 1，预注册上限 2048）flat S≤8 已把墙钟压到 ~µs×(W/S)；tree 只在 W 数万级才回本，且迁移协议把 C-6 复杂度抬高一层——过度工程 |

### 5.2 取 S 的模型（任务书 §一-1-3 要求明确 shard 数量规则）

- S 默认 1：单协调者形态已经获得 X 的全部判别收益（cancel 零唤醒）与关键路径转移，只放弃并行墙钟（W′ 大时的扇出墙钟 = Θ(W′) 单线程——今日 notify_all 的内核面同量级，F11 同基）。
- S>1 的判据：预注册 CX3/CX4 实测「扇出墙钟」构成可观测瓶颈且宿主形态确有多 worker（W′≥8）时，按构造期配置取 S ∈ {2,4,8}；**S 与预期并发挂钩，不由 W 运行期自动伸缩**。
- 创建/销毁：Scheduler 构造期一次性 spawn；close 期统一 join（§8.3）。故障恢复：catch_unwind 容纳（§8.3）。扩容/迁移：不支持（§5.3）。

### 5.3 被否的运行期 resize（诚实登记）

运行期改 S 需要「在途 hint 清算 + 名册重映射 + worker-shard 亲缘迁移」三层协议，其正确性窗口（迁移中 hint 的 shard 归属歧义）需要又一代数/quiescence 判定——成本类别与 方案 1 第二轮 §7.3 槽复用 ABA 同族（该族问题 方案 1 第二轮 已证明未闭合）。静态分片使整个 migration 问题**结构性不存在**：任务书 C-6 的 migrate 态在 X 主形态=不适用（理由=上式），resize 变体在 §8.4 以「被否备选」留档。

---

## 6. C-4：Demand-driven 索引——主判定与幸存形态

### 6.1 锚等价引理（为什么通用索引不需要）

**引理 X-1（锚坍缩）**：parked worker 的稳态锚 = 其入睡前最后一次 `next_pending_deadline()` 读值（F6）= 当时最早 PENDING deadline。多 worker 互抢 pop（F3，无 leader、无分区归属）⇒ **稳态下全部 parked 锚彼此相等**（都等于同一堆顶）。因此「受影响 waiter 集合」只有三个可能值：

| cancel 形态 | 受影响 parked worker | （方案 1 第二轮 已证） |
|---|---|---|
| 非堆顶取消（D > 有效堆顶） | **∅（0 唤醒）** | 方案 1 第二轮 §3.2 引理 1 后半 + §4 末注 |
| 堆顶取消（D == 有效堆顶） | **全部（K=W′）** | 同上引理 1 前半 |
| （瞬态：重锚窗口内的中间锚值） | 至多「已由 register/reclaim hint 覆盖」的形态 | §6.3 引理 X-2 案例 3 |

**判别是 1-bit 的，不是 range 查询**：判定「D 是否为当前有效堆顶」⇔ 「D vs watermark」（§6.3）。任何按范围查询的 deadline→worker 有序索引都** Provably 不必要**——它排序的对象（各 worker 锚）在稳态是同一个值；索引的全部区分力在堆顶本身上，而堆顶已有 O(1) 索引（watermark）。

### 6.2 通用有序索引成本表（判定：不成立）

| 索引形态 | 查询 | 维护成本 | 并发载体（纯 std） | 判定 |
|---|---|---|---|---|
| 锚最小堆/有序数组（「谁锚在 ≥ D」） | O(log W′+k) | **每次锚写回 O(log W′)**，锚写回发生在 worker 每轮循环（哨兵+真值两次）⇒ 每轮两次 O(log W′) 且需**互斥**（BinaryHeap/BTreeMap 均非并发安全）⇒ worker 热路径新增一把全局锁 + 锁争用 | Mutex 全局 | **不成立**：把 wake 门面成本换成每轮 O(log W′) 锁内维护；热路径加锁违反预算纪律（热路径不新增锁面），且区分力被引理 X-1 清零 |
| 锁free 有序结构（跳表等） | O(log W′) | 写侧 CAS 链 + 读一致性难题 | 无 std 现成件，自造=第二套机制（红线） | **不成立**（同 方案 1 第二轮 §3.4-i/ii 判定，原样适用） |
| 每 worker 邮箱/队列（"哪队受影响"） | O(受影响分片) | 每事件路由 + 队列背压问题（C-7 全套） | mpsc 每事件堆分配（方案 1 尽调 §4.1.4 已否） | **不成立** |
| **单标量 watermark（X 幸存形态）** | O(1) 一次 SeqCst 读 | **每次堆顶变化 O(1) 一次 SeqCst store**（并入既有 state 锁临界区，零新增锁段） | 原子标量 | **采纳**：这是「可证明的索引/依赖关系」的最小实现——依赖关系 = 引理 X-2 的不等式 |

**主判定（任务书明文允许）**：demand-driven wake 的通用形态（按范围索引唤醒受影响 waiter）**不成立**——区分力不存在（6.1）+ 维护成本压不进热路径预算（6.2）。幸存并采纳的是它的**退化充分形态**：cancel 本地 1-bit 判别 + wake-all 扇出，它拿到了 demand-driven 在本系统里全部可拿的收益（非堆顶取消 0 唤醒），且没有为不存在的区分力付索引税。

### 6.3 watermark 协议与 cancel 本地判别的健全性

**协议**：`valid_top_wm` = 最早 PENDING deadline 的 nanos 编码（base + saturating as_nanos，U-X6 单调钟前提）；空堆 = `u64::MAX`（+∞ 语义）。**发布者与时机**：register / reclaim / tick(fire 出堆) / close 四类既有 state 锁临界区**尾部**各加 1 次 SeqCst store（锁序串行化 ⇒ 写侧与堆演化全序一致，无 ABA）；cancel **不写**（#109 锁外原样）。

**cancel 判别规则**：CAS 赢家后读 `wm = valid_top_wm.load(SeqCst)`：`D > wm ⇒ 不发 hint（0 通知）`；`D ≤ wm ⇒ hint + unpark(协调者)`。

**引理 X-2（wake-none 健全性）**：若 cancel 读得 `D > wm`，则任何 parked worker 都不需要因本次 cancel 唤醒。
**证**：parked 锚 a 的取值只有两类——(a) `a ≤ wm_now`：锚发布于 park 时刻的堆顶读值；此后 watermark 只被 state 锁临界区改动，若 wm 已变到 > a（升）则见案例 (b)，若 wm == a 或 wm < a 见下；由 `a ≤ wm`（稳定态）与 `D > wm` 得 `a ≠ D` ⇒ cancel 不使锚失效 ✓。(b) `a > wm_now`（register 插入更早 deadline 使 wm 下降后的瞬态）：使 wm 下降的事件 = register，而 register **无条件发 hint**（P-X-A 序：锁内发布 wm → 锁外 hint → unpark），该 worker 已有在途 wake（协调者必 drain，§4.2 封闭）⇒ 不依赖 cancel ✓。两案例穷尽（wm 变化仅此两向：register 降 / reclaim-tick 升，升向不产生 a > wm）∎

**四象限竞速复核**（cancel 的 wm 读 vs register 的 wm 写 × hint 顺序）：

| register 的 wm 写 / hint | cancel 读到 | 判定 |
|---|---|---|
| 写后、hint 前 | 旧 wm（=D） | D ≤ wm ⇒ 发 hint（wake-all）——正确（D 当时确是堆顶） |
| 写后、hint 后 | 新 wm（< D） | D > wm ⇒ 不发——由 register 的 hint 覆盖锚==旧堆顶（含 ==D）者 ✓ |
| 写前 | 旧 wm | 同行 1 ✓ |
| （tick 升 wm 与 cancel 竞速） | wm 已升 | cancel(D==旧顶) 的 CAS 已先赢 ⇒ D 条目已 CANCELLED；若 wm 已跳过 D 说明 reclaim/tick 已摘其墓碑且该事件自带 hint/自醒覆盖 ✓ |

**升向完备性**：wm 升 = 堆顶墓碑被摘（reclaim：**必发 hint**，与今日 reclaimed>0 即 notify 同语义）或堆顶被点火消费（tick：parked-at-该锚 worker 在锚点**自醒**（闹钟就是它）⇒ 无需 hint，与今日 tick 不通知同语义，方案 2 细化单 §7.2 例外登记同款）。两类都覆盖对应 parked worker ⇒ 引理 X-2 的 (b) 案例闭合。

**over-wake 残余（如实披露）**：`D ≤ wm` 是保守向——同 deadline 集群（多任务同堆顶 deadline）里取消其一 ⇒ wake-all，其中部分为多余唤醒（醒来重锚后锚未变）。方向安全（多余唤醒 = 今日虚假唤醒同形态，模块文档已登记可接受）；消除它需要「统计同 deadline PENDING 数」= 又一层堆读 ⇒ 判定为不值（同为 §6.2 精神）。

---

## 7. C-5：事件合并语义

### 7.1 hint 的可合并性（结构保证）

X 的 hint 是**无载荷**的版本递增（§2.1/§7 引言）——判别已前移（cancel 本地 1-bit；register/reclaim 保守 wake-all；close/stop 直连不经协调者）。因此「合并」= 协调者 drain 到当前值：k 个并发 hint → 1 次扇出。

**合并不丢义务的证明**：hint 携带的义务全集 = {重锚加速（wake-all 效应覆盖）, close 后退出（worker 醒后循环顶查 `closed` ⇒ wake-all 效应覆盖）, 清扫加速（worker 每轮循环体首 `reclaim_cancelled()` 原样 ⇒ 任意 wake 触发）}。**每次合并后的 wake-all 效应 ⊇ 每个被合并 hint 的义务** ⇒ 合并无损。∎

### 7.2 不可丢弃/不经协调者的事件（义务承载路径分离）

| 事件 | 路径 | 为何不经协调者 |
|---|---|---|
| task-specific cancel（tombstone 记账） | CAS + `cancel_epoch++`（#123 原样，HeapState/reclaim 路径） | **tombstone 记账在 HeapState 路径不在 wake 事件**：清扫资格/真实墓碑数/回收全部由堆状态 + cancel_epoch/scanned_epoch 派生，与 hint 无关 ⇒ 丢任意 hint 不丢墓碑、不丢额度释放、不丢析构（析构在 reclaim/close 的锁外段，原样）。hint 只是重锚与清扫的**加速器** |
| per-worker stop | 信标（state 锁内，原样）+ 定向 unpark 本 worker | 单目标定向唤醒本就是 park 体系本职；走协调者反而加一跳且把退出 liveness 挂到协调者存活上 |
| close | 直扫名册逐 worker unpark（Θ(R) on close 路径——生命周期事件非热路径，与今日 notify_all 的 O(waiters) 同账） | close 的退出 liveness **不得依赖协调者**（§9 故障隔离） |

**mutation 联动**：「协调者永不醒」变异下，close/stop 退出仍工作，但堆顶取消的墓碑睡满违约（F7）会红（§10.5 M-X 系）——证明 hint 对**正确性契约（F7/F8）**是义务载体，对记账不是。这条不对称正是 §7.1 证明的内容。

---

## 8. C-6：生命周期、ABA、迁移与回收

### 8.1 worker 状态机（继承 方案 1 第二轮 §7.1 S0–S5，X 增量标注）

```
S0 槽空闲    （X：无"槽"概念——追加式名册无复用 ⇒ S0 仅存于语义模型）
 │ spawn：spawn 线程成功后，worker 线程体首指令抢名册锁 append node（S1 线性化点）
S1 已认领/已注册   handle=Arc::new(thread::current()) 发布；此后生产者可经名册命中本 worker
 │ 循环：stop/closed 检查 → reclaim → 锚相 → 终检 → epoch 快照 → park
S2 循环运行/park 交替（unpark-early：S1 后、首次 park 前的 unpark = token 置位 ⇒ 首 park 即返，
 │                   sticky 语义闭环，非 UNVERIFIED——方案 1 第二轮 §7.1 同款论证）
S3 退出中     state=EXITED（gen++ 同临界区）→ return（此后扇出过滤本 node）
S4 线程终止   （OS 层；handle Arc 由 node 持有不释放）
S5 已回收    node 随 Shared::drop 统一析构（**永不提前摘除**，§8.2）
```

- **gen-stamped slot**：X 以「节点永不复用 + 单调 node 序」**平凡满足** gen-stamp 的目的（ABA 防护）——无复用 ⇒ 无 ABA ⇒ 无需 tagged pointer；方案 1 第二轮 U-3a（槽复用 ABA 未闭合）/U-7（tagged pointer 漏选收敛未证明禁采信）在 X 形态下**结构性回避**（不是解决了，是不再需要）。
- **migrate**：主形态不适用（§5.3 静态分片）；resize 变体的迁移窗口以被否备选留档（§8.4）。

### 8.2 名册（registry）与 UAF/扇出安全

- 追加式 `Vec<Arc<WorkerNode>>`；节点 immortal（handle Arc 永不释放直到 Scheduler drop）⇒ 协调者/shard 遍历时 deref 恒安全，**无 UAF**。代价 = 最坏滞留资源 O(累计 spawn 数) 个 `Arc<Thread>`+节点（每节点 ~指针+两原子，~几十 B 量级）——**上限披露**：worker churn 密集的宿主线性增长；缓解 = 无（compaction 被否：摘除节点重新引入 方案 1 第二轮 §7.3 族难题）。作为前置决策 P-X2 交维护者（§12）。
- 扇出过滤：node.state==EXITED 跳过 unpark ⇒ U-1 面（unpark 已退出线程）缩到「EXITED 写与扇出读的竞速窗」；窗内 unpark 打在 immortal handle 上 = token 置位/内核空放，预期无 UB——**保持 U-1 UNVERIFIED**（方案 1 第二轮 原登记继承，探针义务不变）。
- 名册锁次序：registry 锁与 state 锁**零嵌套**（worker 不碰名册；生产者不碰名册；协调者/shard 只碰名册不碰 state；close 先放 state 再取名册——顺序持锁非嵌套）⇒ 锁等待图无环（同 方案 2 细化单 §3.2 论证形态）。
- spawn 路径短暂取名册锁（冷路径）；协调者扇出**持锁遍历并 unpark**（避免快照克隆的每次 drain 堆分配——CW1 金丝雀约束）：锁内外部调用仅 `unpark`（不可阻塞的用户可控操作，token 置位/一次 syscall）——披露为评审接受点（替代方案=快照克隆的稳态分配，更差）。

### 8.3 Coordinator 崩溃/重启与关闭序

- **崩溃容纳（主形态，无重启）**：drain 循环体整体 `catch_unwind`——协调者持有的状态只有本地游标（栈上）与名册锁（临界区内无 panic 点：unpark/原子读不 panic）⇒ panic 被摘除后循环继续 ⇒ hint 流水不中断。**panic=abort 构建下全进程同亡，本节 moot**（披露，U-X4）。
- **重启 = N/A（理由如上）**；若维护者要求「可重启协调者」为独立需求，需要 OnceLock → 原子句柄交换面（std 无 ArcSwap ⇒ 锁或裸指针，两者都引新难题）——登记为被否备选。
- **关闭序（无循环 join、无锁内析构）**：close 线程：state 锁（closed/清堆/wm=∅，原样）→ 放锁 → 名册锁直扫 unpark 全体 → 放锁 → `coordinator_close=true` + unpark(协调者) → join(workers) → join(协调者/shards)。协调者/shard 不 join 任何人 ⇒ **无环**；join 前双方均已退出判据明确（worker: closed/stop；协调者: closing∧追平）。hint 残留（close 前未 drain 的加速 hint）：协调者退出前最后 drain 一轮；即便残留，其义务已被 close 直扫覆盖（⊇，§7.1）。
- 并发 reclaim 与 close 竞争：既有 state 锁语义原样；X 新增面只有 wm/hint 顺序（P-X-A 序），无新竞速（§10.2 复核）。

### 8.4 被否备选留档（迁移变体）

运行期 S resize 的迁移协议草图（仅留档不采纳）：gen-stamped shard 亲缘 + 双写过渡期（旧 shard 与新 shard 并行扇出直至 quiescence）+ quiescence 判定协议。被否理由：quiescence 判定 = 又一层「全员静止」同步（方案 2 细化单 §5 对排干重置的同款否决理由）；收益（不重启改并发度）不抵复杂度。

---

## 9. C-7：背压、公平与有界性

- **无队列可失守（结构性）**：hint = 单原子计数器，生产永不排队、永不投递失败、永不「队列满丢弃」——合并是计数器语义的本体。不存在 backlog 容器 ⇒ 任务书的「队列满不得静默丢弃必要通知」在 X 中由**结构**满足而非协议满足。
- **公平性**：hint 无序（版本流），扇出无序（遍历序）——与今日 notify_all 的唤醒序同样未承诺公平；worker 间点火公平性由互抢 pop 语义承载（F3 原样）。无新公平面。
- **持续过载的传播延迟（任务书点名，如实答）**：hint 速率 > 协调者 drain 吞吐 ⇒ `wake_epoch` 领先 `drained` 的**滞后无界增长 = 无界传播延迟**。损害边界：加速类 hint 的最坏后果 = 重锚/清扫推迟到**锚自身 deadline 的自然醒**（锚是真 deadline ⇒ 迟到上界 = 锚时长，不丢任务、不丢记账）；**close/stop 不走协调者** ⇒ 退出 liveness 与协调者过载解耦。即：X 在过载下的失败模式 = 「加速退化到锚点自然醒」，不是「丢唤醒」也不是「挂死」。协调者过载的形态 = drain 循环连续运转（≈满核单线程）——资源面披露， prereg CX4/CX-lag 量测。
- 虚假唤醒放大：扇出 wake-all 对无关 worker = 多余重算（今日 notify_all 同形态，已登记可接受）；非堆顶 cancel 的 0 唤醒是 X 对该指标的净改善（§11 行 2）。

---

## 10. §六 统一正确性验收（7 项）

### 10.1 完整状态机与线性化点汇总

| 主体 | 状态机 | 线性化点 |
|---|---|---|
| cancel | （无状态） | TaskCell CAS = 取消唯一线性化点（#109 原样）；hint RMW = 传播请求点；wake-none 判定 = 本地读（无全局点，由引理 X-2 背书） |
| register/reclaim/tick/close | 既有临界区语义原样 | 既有堆操作点原样 + wm store（临界区尾，与堆演化同锁序） |
| 协调者 | C0–C5（§4.1） | hint 发布 RMW / drain 游标推进 / 关闭判定读定 |
| shard | park→扇出→park | 扇出内逐 unpark = 各自唤醒发出点 |
| worker | S0–S5（§8.1） | 名册 append = 注册点；锚 commit = 重锚点；park = 入睡点；EXITED 写 = 退出闸 |

### 10.2 happens-before / 内存序

- **全协议 SeqCst**（与仓内 cancel_epoch/scanned_epoch 及 方案 1 第二轮/方案 2 细化单 口径一致；不为省序引入独立论证负担）。关键 HB 链：
  1. 生产者：`状态提交 → wm store → epoch RMW → unpark`（程序序 + SeqCst）；
  2. `unpark` sync-with `park`（std 文档语义，方案 1 尽调 §4.5）⇒ 接收侧醒后的 SeqCst 读必见发布侧全部先序写（含 wm 与 cancel_epoch）；
  3. worker 醒后全量重采样（今日语义原样）⇒ 不依赖任何「醒后沿用旧读值」的路径；
  4. wm 写全在 state 锁内 ⇒ 写-写全序 = 锁序；cancel/协调者无锁读 wm 与写侧的可见性由 SeqCst 全序覆盖（引理 X-2 案例表 §6.3）。
- **F13 残余窗闭合声明**：今日「CAS 落在复检与原子放锁之间」的 ns 级窗，在 X 由 token sticky 封闭（cancel 的 hint/unpark 无论落在 worker 检查前后，park 即返/被唤醒二选一，§4.2 案例表对 worker 同构成立）——与方案 2 的 gate 等价闭合，但无需 #109 修订。

### 10.3 生产通知入口覆盖矩阵（5 生产站点勘误口径）

| 站点（行号） | 今日形态 | X 形态 | wm | 经协调者 | 漏唤醒封闭 |
|---|---|---|---|---|---|
| register `:718` | notify_all（广播） | hint（保守 wake-all）+ wm 发布 | ✔ | ✔ | §4.2 三案例 + §6.3 |
| close `:910` | notify_all | wm=∅ + **名册直扫 unpark** | ✔ | ✘（直连） | 直连 sticky + 循环顶 closed 检查 |
| reclaim `:976`（reclaimed>0） | notify_all | wm 发布 + hint | ✔ | ✔ | §4.2 + §6.3 升向完备性 |
| cancel `:1127` | notify_all | **本地判别**：D>wm ⇒ 0 通知；D≤wm ⇒ hint | ✘（只读） | 按判别 | 引理 X-2 + §4.2 |
| 停信标 `:1232`（+测试 3 处） | notify_all（全广播） | **定向 unpark 本 worker** | ✘ | ✘（直连） | sticky + 信标在 state 锁内置位（原样） |
| （非站点）tick 点火 | 无通知（例外登记） | wm 发布，无 hint | ✔ | ✘ | 锚点自醒（方案 2 细化单 §7.2 同款例外论证原样适用） |

**无裸通知审计**：实现后 `grep -n "unpark\|notify" std-ext/src/scheduler.rs` 白名单 = 协调者/shard 扇出处、close 直扫、stop 定向、SettleGate 自有 cv（与 方案 2 细化单 §3.2-5 同款纪律）。

### 10.4 确定性交错测试规格（SettleGate 形态停靠钩，cfg(test)）

| 测试 | 停靠/钩 | 断言 |
|---|---|---|
| T-X1 sticky 闭合 | cancel 完整跑完后再放 worker 进 park | park 立即返回（unpark-then-park），锚重算，无墓碑睡满 |
| T-X2 协调者交错 | 停协调者于 load 后、park 前；注入 hint+unpark；放行 | drain 立即发生（案例 2 实证） |
| T-X3 非堆顶取消 0 唤醒 | 多 worker 全 parked；取消非堆顶任务 | 全员 unpark 计数 == 0（计数钩：每 node AtomicU64 unpark_count） |
| T-X4 堆顶取消全员唤醒 | 同上，取消堆顶 | 全员计数 ≥1，且无人在墓碑 deadline 上睡满（F8 多 worker 版） |
| T-X5 协调者失效降级 | 注入协调者 panic（钩）；随后 close | workers 全部退出、join 成功（直连路径证明） |
| T-X6 wm 竞速窗 | 停 cancel 于 wm 读后；注入 register（更早 deadline）+hint；放行 cancel | cancel 判 wake-none 且 worker 仍被 register 路径唤醒重锚（引理 X-2 案例 b 实证） |
| T-X7 过载滞后 | hint 风暴注入，协调者滞后 N | close 后全员仍退出；加速 hint 最终追平（drain 游标 == epoch） |

### 10.5 mutation 矩阵（每条必须红）

| 变异 | 红于 |
|---|---|
| M-X1 扇出删 unpark | T-X4 |
| M-X2 cancel 判别 `D>wm` 改 `D≥wm`（边界等值漏堆顶） | T-X4 变体（D==wm 形态） |
| M-X3 register 删 wm 发布 | T-X6（引理 X-2 案例 b 失效 ⇒ 漏唤醒） |
| M-X4 register 删 hint | T-X4 变体（更早 deadline 迟到 = fire-punctuality 断言红） |
| M-X5 协调者 drain 单发化（drain 后不重读 epoch 即 park） | T-X2 变体/T-X7（后续 hint 丢失） |
| M-X6 stop 改走协调者 | T-X5（退出 liveness 挂协调者 ⇒ 红） |
| M-X7 hint RMW 与 unpark 换序 | T-X2（协调者醒早于 hint 可见 ⇒ 空 drain 后睡死） |
| M-X8 worker 删循环顶 stop/closed 检查保留依赖唤醒 | close/stop 测试全组红（结构性义务证明） |

### 10.6 loom 或等价穷举策略（当前依赖约束下的替代）

- **loom 不引入**：dev-dependency 亦入 cargo 树（ADR-0007 门按保守口径覆盖 dev 面）——引入 = 显式契约修订，不由本设计单方决定（登记为维护者决策项 D-X-loom）。若获批，loom 模型面 = 「协调者-生产者-单 worker 三方 × {wm, epoch, token} 三原子」的可穷举小模型（node 数 1、扇出目标 1 的约化形态），价值 = 验证 §4.2/§6.3 案例表无第五案例。
- **替代策略（获批前）**：①案例表穷尽证明（§4.2 三案例、§6.3 四象限——SC 全序穷尽法，方案 1 第二轮 §8 同款）；②§10.4 停靠钩确定性交错（每案例一测试）；③CI 压力循环（无 sleep 竞速，bounded 迭代 + 计数断言）。**诚实边界**：钩间区域内的任意指令级交错不可穷举——缓解 = 协议步数最少化（每路径 ≤5 个同步操作）+ 每步原子化（步内无中间态可观察）。

### 10.7 平台原语证据与 UNVERIFIED 汇总

原语证据：`Thread::unpark/park`（1.0，全平台，sticky 语义文档明文——方案 1 尽调 §4.5 摘录）；`OnceLock`（1.70 ≤ MSRV 1.87）；`catch_unwind`（1.0）；零三方依赖（ADR-0007 不触）；`AtomicU64::wait` 不用（E0599，F12）。

| # | 未验证项 | 定性 |
|---|---|---|
| U-X1 | **park_timeout 点火精度 vs Condvar wait_timeout 的过睡分布**（三平台 × deadline 档）——X Some 分支从 wait_timeout 换 park_timeout，精度若实质更差则 punctuality 回归 | 探针义务（prereg CX2 前置探针）；若不达标 ⇒ 退化 gate 变体（§4.3） |
| U-X2 | unpark 已退出/未启动线程的 benignity（ immortal handle 上 token 置位无 UB） | 继承 方案 1 第二轮 U-1，保持 UNVERIFIED，探针义务不变 |
| U-X3 | 协调者 drain 吞吐上限（hints/s）与过载滞后实测 | prereg 量测，无先验盖章 |
| U-X4 | catch_unwind 容纳完备性（panic-in-unwind 边缘；panic=abort 构建下失效=进程同亡） | 契约登记 |
| U-X5 | OnceLock::get 的 wait-free 性质（实践为原子 load+fence，文档未明文 wait-free） | 论证级，低风险 |
| U-X6 | Clock 单调性前提（mock clock 前进语义）下 nanos 编码良定义 | 仓内 deadline 语义已假设单调钟；登记为编码契约 |
| U-X7 | 名册锁内 unpark（外部调用持锁）的可接受性 | 评审面（替代=快照克隆稳态分配，更差） |

---

## 11. §四 统一复杂度记账（X 五行账；avg / 摊销 / 最坏 分列）

| 路径 | 原子操作 | 锁获取 | 扫描/遍历 | 分配 | 唤醒发出 | avg | 摊销 | 最坏 |
|---|---|---|---|---|---|---|---|---|
| **Cancel synchronous** | 3–5（CAS、cancel_epoch++、wm 读、[epoch++、1×unpark]） | **0** | **0**（无堆操作、无注册表读） | 0 | ≤1（打协调者） | **O(1)** | O(1) | **O(1)**（与 W、S 无关）——#52 三子句保持、**零契约修订** |
| **Notification propagation** | epoch 读 + 逐节点 state 读 | 名册锁（扇出期，冷路径锁） | Θ(R) 节点遍历 | **0**（持锁遍历不克隆） | Θ(W′)（+根→S 一跳 O(S)） | Θ(R+W′)/hint | 突发 k-hint 合并 ⇒ Θ((R+W′)/k)/hint | Θ(R+W′)；**墙钟 O(S·c_h+⌈W′/S⌉·c_u)**；过载滞后无界（§9，锚点兜底）——**关键路径转移账，非 O(1)** |
| **Worker park handshake** | epoch 快照 1 load + park/unpark 对 | state 锁 ×2（锚相+终检，**与今日完全同形**）；名册锁 **0** | 0 | 0 | 接收侧 | O(1) | O(1) | O(1) |
| **Anchor/index maintenance** | wm store 1（仅堆顶变化临界区） | 并入既有 state 锁段（+1 store，零锁段增长） | 0（**无逐 worker 索引**，§6.2 判定） | 0 | — | O(1)/变化 | O(1) | O(1)；worker 锚计算 = 今日原样 |
| **Shutdown/reclaim** | closing 置位 + 终轮 drain | state 锁（原样）+ 名册锁（直扫） | Θ(R) 直扫 | 0 | Θ(W′) 直扫 + join 全员 | Θ(R+W′) 一次性 | —（生命周期事件不摊销） | 最坏滞留 = immortal 节点 O(累计 spawn) 直至 Scheduler::drop；hint 残留 = 加速级、锚点兜底；**无循环 join、无锁内析构**（§8.3） |

对照基线（同表格式口径）：今日 cancel = 2 原子 + 1×notify_all（内核面 O(waiters) 不记账，F11）+ 每次取消 W′ 次虚假唤醒的放大账归 worker 重算行；X 的净差 = 同步行 −notify_all、放大账 −（非堆顶取消的 W′ 次重算）＋ 新增 1–(1+S) 条 parked 线程与传播账（关键路径转移）。

---

## 12. 统一对照矩阵（X 行）与 §七 推荐位置

### 12.1 对照矩阵

| 维度 | 方案 1（park/unpark epoch-token） | 方案 2（Wake Gate + generation） | 优化方案 2（候选 Y，按任务书 §三 目标定义†） | **候选 X（本文）** |
|---|---|---|---|---|
| lost-wakeup 结构性消除 | ✔（token sticky + 四落点穷尽） | ✔（gate 同锁 notify + C4 二分） | 继承方案 2 基线（C1–C7 不弱化） | **✔**（sticky 三案例 + 直连 close/stop + §6.3 引理） |
| cancel 同步账 vs #52 | **✗ 任意 W**（定理 B：Θ(W) 读+堆顶形态 Θ(W) 唤醒） | ✔ 但需修订（gate mutex 上 cancel） | 同方案 2（分片 gate 减争用，**O(S) 通知须公开**） | **✔ O(1) 零锁零修订**（同步账 3–5 原子 + ≤1 unpark） |
| 契约修订需求 | 分级账重述（U-8，维护者面） | **#52+#109+Rustdoc/DAR 全套**（D-2/D-3） | 继承方案 2 全套 | **零修订**（新增 wm 不变量 I-1..I-3 归实现票 rustdoc，不动冻结正文） |
| 依赖/MSRV/ADR-0007 | ✔ 纯 std 1.0 | ✔ std Condvar | ✔（若不引 loom） | ✔ 纯 std（park/OnceLock/catch_unwind ≤1.87） |
| 三本账（同步/传播/worker） | Θ(W)/0/Θ(W) | O(1)/O(1 调用内广播)/Θ(W) | O(1)/O(S) 公开/Θ(W) | **O(1) / Θ(R+W′) 异步（转移）/Θ(W′)** |
| 额外资源 | 注册表 Θ(累计 spawn)（方案 1 第二轮 §7.3 难题未闭合） | 0 新线程 | shard gate 结构 | 1+(S>1?S:0) parked 线程 + 名册 Θ(累计 spawn)（**ABA/UAF 结构性回避** §8.2） |
| 新增风险面前三 | U-1/U-3a/U-7 | gate 争用热锁面 | 分片正确性面 | **U-X1 park_timeout 精度**/协调者过载滞后/名册锁内 unpark（§10.7） |
| 前置决策 | U-4 口径 + U-3 注册表形态 | D-2/D-3 修订批准 | 分片粒度裁决 | **P-X1 传播滞后税可接受（punctuality prereg 判）**；P-X2 名册驻留预算接受；P-X3 U-X1 探针达标 |

† Y 单独立卷（另有专单），本列只按任务书 §三 的目标结构与其义务（分片 O(S) 公开、C1–C7 不弱化）填**约束性**格子，不代 Y 下性能/设计结论。

### 12.2 X 在 §七 推荐排序中的位置与前提（交维护者，非结论）

- **X 的唯一性**：四候选中唯一「#52 O(1) + zero-locks + 零契约修订 + lost-wakeup 结构性消除」同时成立的形态（方案 1 败于任意 W；方案 2/Y 败于修订依赖）。**当契约修订不可接受或修订流程受阻时，X 是唯一可施工方向**。
- **推荐排序中的诚实定位**：方案 2 仍是 PRIMARY CANDIDATE（裁决原文）；X 以「正确性完备 + 零修订 + 判别收益」申请同台对决席位，**不先验宣称优于方案 2**（任务书 §七 原文）。X 相对方案 2 的预期优势域 = 非堆顶 cancel-heavy × 多 worker（0 唤醒 vs W 唤醒/次）+ 生产者无共享锁面；预期劣势域 = 一切生产者驱动的唤醒多一跳中继滞后（register 紧 deadline punctuality 税）+ 过载滞后无界 + 多 1–S 条线程。**胜负交 §13 统一预注册**。
- **X 的推荐前提（缺一即降级）**：P-X1 prereg CX2 punctuality 非劣（MDE 5% 内）；P-X2 维护者接受名册驻留预算（O(累计 spawn)）；P-X3 U-X1 探针达标（否则退化 gate 变体并重走修订流程）；P-X4 U-1 探针义务继承兑现。

---

## 13. 性能预注册修订草案（未合并、未采数）

按方案 2 预注册冻结单 §0.1 绑定规则：「采集开始后不可变；修正/换臂 = 新建修订版引用本单」。本节 = **修订版草案**，归预注册持有人合并；本文不采任何数。

- **沿用不动**（内联自方案 2 预注册冻结单，不指路径）：其 §2 统计协议全量（12 pairs、MDE 5%、paired log-ratio + 95% CI、种子、INCONCLUSIVE 不得宣称无回归）；P-09 环境与隔离形态；§5.3 采集器纪律。四臂对决 = 基线 cc27ef2 / 原始 gate / 优化 gate / X 同 workload 同机同纪律。
- **新增比较**（并入比较矩阵）：
  - **CX1 cancel-suppression**：M1 变体（取消池内**非堆顶**为主，#52 动机形态）× workers{2,4,8}——主判定：唤醒放大系数（Δworker_passes/Δcancel）与 cancel p99；预期 X 放大→0（判别收益面）。
  - **CX2 punctuality parity**：M3 × 三周期档（100µs/10ms/1s）——fire-punctuality p50/p99 非劣判定（**P-X1 的判决臂**；100µs 档对中继滞后最敏感）。
  - **CX3 top-cancel burst**：堆顶取消突发 × workers{8,32,128,512,2048}——最后受影响 worker 感知失效延迟（X 含中继跳，预期非劣或回退≤MDE 才过）。
  - **CX4 idle/过载**：idle CPU（+协调者线程账）；hint 风暴子臂（滞后追平时间，描述性）。
  - **PCX 阳性对照**：协调者 drain 注入 1ms 延迟 ⇒ punctuality 必判 REGRESSED（管线判别力闸，PC1 同款先采）。
  - **CWX 分配金丝雀**：稳态 drain 零分配逐位相等（持锁遍历不克隆的对账）。
- **前置探针（先于 CX 组）**：U-X1 park_timeout 精度探针（三平台 × 三档，结果入 manifest；不达标 ⇒ gate 变体分支，本修订版作废重立）。

---

## 14. 风险、证伪条件与开放问题

| # | 风险 | 证伪条件（出现即改推/降级） |
|---|---|---|
| R-X1 | park_timeout 精度差于 wait_timeout ⇒ 紧 deadline 点火回归 | U-X1 探针/CX2 非劣失败 ⇒ 退化 gate 变体（接受修订代价，X 优势只剩判别与转移） |
| R-X2 | 中继滞后在紧 deadline 形态不可接受 | CX2 REGRESSED ⇒ X 限定为「deadline ≫ 滞后」形态（#52 动机域），或退方案 2/Y |
| R-X3 | 半年后最疼处：**名册 immortal 增长**（churn 密集宿主）与「协调者单点吞吐」——两者都已在 §8.2/§9 披露上界 | churn 实测驻留超预算 ⇒ 重开 compaction 协议票（方案 1 第二轮 §7.3 难题须先解） |
| R-X4 | 引理 X-2 的案例表若被对抗审查找出第五案例（wm 读与 CAS 之间的未列举交错） | 审查推翻 ⇒ wake-none 判别撤回，cancel 恒发 hint（X 退化为纯中继形态，判别收益归零） |
| R-X5 | loom 缺位下案例表证明的置信度 | 维护者批 loom ⇒ 先跑 §10.6 约化模型再采数 |

**开放问题（交维护者/实现票）**：D-X-loom（§10.6）；D-X-shards（S 默认值与配置面归位，§2.3）；D-X-registry（名册驻留预算 P-X2）；D-X-gate-fallback（U-X1 不达标时的退化授权）。

## 15. 总判定

- **C-1**：定理 B′ 成立（原语无关），X 走唯一合法出口 E5，全程按「cancel latency 优化/关键路径转移」记账，不宣称总 O(1)。
- **C-2**：协调者以 park token 封闭三案例交错，**主形态不内嵌方案 2**；Condvar 退化形态 = 内嵌方案 2（条件性如实申报）。
- **C-3**：固定 S 采纳（墙钟 ÷S 的诚实表述）、S(W) 与 tree 判不采纳并留档。
- **C-4**：demand-driven 通用索引**判不成立**（锚坍缩引理 + 成本表）；幸存形态 = watermark 单标量 + cancel 本地 1-bit 判别（引理 X-2 健全性证明）。
- **C-5**：无载荷 hint 合并无损证明 + tombstone 记账/stop/close 义务承载路径分离证明。
- **C-6**：S0–S5 继承 + 名册 immortal 结构性回避 ABA/UAF/U-3a/U-7；协调者崩溃容纳、重启 N/A、关闭序无环。
- **C-7**：无队列结构性满足背压条款；过载传播滞后无界如实披露，损害锚点兜底，退出 liveness 解耦。
- **正确性面**：§10 七项齐备；UNVERIFIED 7 项如实（§10.7）。**X 不先验宣称优于方案 2；对决交统一预注册。**
