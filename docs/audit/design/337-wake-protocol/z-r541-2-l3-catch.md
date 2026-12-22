# Z r5.4.1 增量 2/3：L3 loop-step catch 列为本方案新增必需控制流（R2 完整控制流设计）

**票**：#337 · 候选 Z r5.4.1 增量 · 纯设计文档 · **零产品码改动（src/ 只读）/ 零 benchmark / 不动 r5.1–r5.4 既有文件**
**裁决锚**：维护者 r5.4 复核裁决 comment `7945988195` §2（采用其**推荐选项**：把 L3 明确列为本方案新增的必需控制流）+ PM 承诺 `7946249296` §2。
**现码锚**：`std-ext/src/scheduler.rs` @ `3ef40d98296f57a0fdebd1c01f4e376e1798f63f`（下文所有现码行号均在该提交逐行实拍核对）。
**规格纪律**：L3、P6′、测试缝、mutation 全部为**设计/测试规格文本，未实现、未执行 ≠ PASS**；U-ZB2/3/4/5/6/U-ZC-1 六项维持 **UNVERIFIED**。本轮不改历史正典；替换指令供审计 PASS 后合并唯一规范正文使用（编号 `L3R-xx`）。

---

## §1. 事实声明与对 r5.4 表述的撤回

### 1.1 L3 在现码不存在

- **现码事实（@3ef40d9 `worker_loop` :1246–:1343 实拍）**：现码只有 **L2** —— `catch_unwind(AssertUnwindSafe(|| sched.tick()))`（:1270），命中后 `panics.fetch_add`（:1271）→ 直接 `return`（:1274，**现码连 P6′ 交接都没有**）。worker_loop 其余框架步骤：`stop`/`is_closed`（:1249/:1254）、`reclaim_cancelled`（:1259）、`next_pending_deadline`（:1262）、时钟采样（:1263）、定时臂与空堆臂的 State 锁复检（:1287/:1326）与 Condvar `wait_timeout`/`wait`（:1320/:1338）——**全部无 L3 `catch_unwind` 包裹**，panic 时沿 OS 线程 unwind，直接经 `join` 重抛（`WorkerHandle::join` :1202–:1205 或 Drop 不可观察），无 unwind 前交接。现码 rustdoc 亦明文（:1241–:1245）：`panic catch 覆盖范围（G29-D6）：只包 tick() 点火驱动段……循环其余框架步骤……的 panic 沿线程 unwind`。
- **r5.1 溯源与 r5.4 的表述漂移**：r5.1 B 项加固稿（`z-candidate-role-separated.md` §4.5b）当时已把 L3 标为「L3（新增 loop-step catch）」并在现行为列写「无 catch 沿线程 unwind」——即 L3 从设计之初就是**拟新增的 catch**。但 r5.4 `z-r54-4-self-exclusion.md` 在 §4.1 R2、§4.3 C7、§4.4 N7 等处简写为「L2 tick 驱动段 catch 与 L3 loop-step catch 命中后……」，并在 N7 同行并列写「命中 L2 catch（现码 :1270……）或 L3 loop-step catch」，读起来像两者皆为现码已有机制。**现正式声明并撤回**：r5.4 N7/R2/C7 中任何把 L3 当作「现码已存在/已覆盖」的主张一律撤回；**L3 不存在于现码 @3ef40d9，它是本方案新增的必需控制流设计义务**——产品实现若未落地 L3 及死前 P6′ 交接，R2 未满足，self-exclusion 证明的「不回 LOOP 且旧 arm 未兑付」退出支即不成立。

### 1.2 关于派单提示中 `p6_handoff` 符号的事实核查（如实申报，不虚构代码）

按指令检索并实读 `std-ext/src/scheduler.rs`：
- `p6_handoff` 在 `std-ext/src/scheduler.rs` @ `3ef40d9` **不存在**（全文检索 0 命中）；`git log -S p6_handoff --oneline` 在仓库 git 历史中亦 **0 命中**。全 `std-ext/` 源码无 `fn *handoff` 函数（测试里有 `handoff` 字样注释与测试名，但无 `p6_handoff` 实现函数）。
- 因此不存在一份「`scheduler.rs` 中 `p6_handoff` 的真实函数体」可供逐行引用。真实存在的对应物只有两类，本稿据实分两类评估：
  1. **现码真实退出/teardown 代码**（`scheduler.rs`）：`worker_loop` 的五个 `return` 点（:1252 stop、:1256 closed、:1274 L2 panic、:1289 定时臂复检 stop/closed、:1328 空堆臂复检 stop/closed）——全部裸 `return`、零名册交接；`WorkerHandle::join`（:1199–:1207）：先 `self.sched.close()`（:1200）再 `thread.join()`，Err 时 `std::panic::resume_unwind(panic)`（:1204）；`WorkerHandle::drop`（:1228–:1234）：State 锁内置 `stop=true`（:1230）后 `notify_all`（:1232）；`Scheduler::close`（:887–:913）：State CS 置 `closed=true`（:893）+ `std::mem::take(&mut s.heap)`（:896）+ 锁外逐条 `retire(CANCELLED)`（:904–:908）+ `notify_all`（:910）。这些代码**不涉及 Z 的 Gate 名册**（现码无 `timer_owner`/`backup`/`waiters` 字段）。
  2. **Z 协议 P6 / P6′ 伪代码**（设计文档，非编译代码）：r5.1 `z-candidate-role-separated.md` §2.2 `P6 exit` ①–⑤ 与 §4.5b handler `u0–u6`；r5.2 `z-r52-design.md` §R5.2.0.3 P4′/P6′（:166–:171，含 `P6′②` owner 继任 pop + D2、`P6′③` `backup=None + E3`、panic 入口「P6′①-④ 含 backup 身份交接…程序序先于 resume_unwind」）。

### 1.3 对 P6′ 伪代码逐项原语的分配 / 锁 / panic 行为评估与 L3 专用 safe 包装要求

下表把 P6′ 伪代码展开为其在 Rust 中必然使用的标准原语，逐项给出真实行为（依据 std 原语语义与现码锁惯例）及 L3 handler 内的强制包装规则。包装后的安全执行体记为设计函数 **`p6_prime_l3_safe`**（伪代码级规范，非本轮产品代码）。

| P6′ 步骤 / 原语 | 常规写法中的分配/锁/panic 风险 | 不会 panic / 安全面 | 必须替换成的 L3 safe 形式 |
|---|---|---|---|
| Gate 锁获取 `lock_gate()` | `Mutex::lock()` 在另一线程持锁 panic 后返回 `Err(PoisonError)`；若 `.unwrap()` 会 **panic**（在 L3 handler 内即二次 panic）；若 OS 锁永久被持可阻塞（见 §3：外层 catch 保证本线程 unwind 后不再持锁，其他线程的持锁 CS 为 O(1) 白名单） | 正常无竞争或短时等待后获得；`into_inner` 恢复本身不 panic、不分配 | 固定 `gate.lock().unwrap_or_else(PoisonError::into_inner)`（现码 `lock()` :420–:422 同型），**禁 `.unwrap()`**；且整段 P6′ 只取 **Gate 单锁**（不取 State） |
| 自清 `w.wait_slot` 从 `waiters` 表移除（`swap_remove(i)`） | `swap_remove(i)` 在 `i >= table.len()` 时 **越界 panic**；若 slot 簿记因 panic 发生在中途而不可信，盲信 `w.wait_slot` 有风险 | 纯 Vec 索引移动与长度减 1，**不分配、不缩容 realloc**（容量不变）；`Vec::pop()` 返回 `Option` 不 panic | 先校验 `i < table.len()` 且 `table[i].id == self_id`；不符（防御）则在 `0..table.len()` 内按 `.iter().position(|s| s.id == self_id)` **纯读扫描**定位（O(W) 有界循环、零分配、不 panic）；找到才 `swap_remove`，并做 O(W) 槽位反向索引修正（纯字段写） |
| 继任 pop（`P6′②` 从余表 pop 末位 v） | 若先 pop 再发现 pop 出的是 self（self 未先摘槽），会把死线程重新任命为 owner | `Vec::pop()` 不分配不 panic | **顺序强约束：先在同一 Gate CS 内完成 self 的 waiters 摘槽与 `backup` 清除，再执行继任 pop** ⇒ pop 池内已无 self ⇒ self 永不可能被选为自己的继任者 |
| 字段写入（`timer_owner = Some(v.id)` / `timer_owner = None` / `backup = None` / `pending_role = OWNER` / `role = Exited` / `owner_armed = false` / `w.wait_slot = None`） | 纯字段赋值，无分配、无 Drop、无锁 | **不 panic、不分配** | 原样保留为纯字段写（值类型均为 `Copy` 的整数 id / bool / 枚举 / `Option<WorkerId>`） |
| 继任者 `handle.unpark()` / E3 提升后 `unpark(C)` | 若写 `slot.handle.as_ref().unwrap().unpark()`，当 handle 尚未发布（None）时 **unwrap panic**；`Thread::unpark` 本身非阻塞、对已终止线程安全 | `Thread::unpark` 对有效 `Thread` 引用无 panic 路径（sticky token 存原子/内部 futex，不执行用户代码）；Gate 槽中已存 `Option<Arc<Thread>>`，不 clone `Arc`（直接借引用调方法） | 一律 `if let Some(h) = &slot.handle { h.unpark(); }`（与 r5.1 P4′④「if target.handle 已发布」原文一致），**禁 `unwrap()`、禁在 unpark 前额外 `Arc::clone`**（槽位内直接借引用调用无需 clone 引用计数） |
| 移除槽位的临时对象析构 | 若槽位或临时变量含 `Entry` / `TaskCell`（内含 `Arc<TaskKind>` 用户闭包）⇒ `Drop` 会执行**用户捕获对象的析构代码**，用户 `Drop` 可 panic、可分配、可 IO | Z Gate `waiters` 表槽位设计只含 `Copy` id/role/slot 与 `Option<Arc<Thread>>`；`Arc<Thread>` 最后引用释放走 std 内部释放（无用户回调、不 panic） | handler 内**严禁引入或临时持有任何 `Entry`/`TaskCell`/任务闭包对象**；不调用 `retire`、不调用 `close()`、不清任务堆。被 `swap_remove` 换出的槽位只做值交换并留在表尾由 `pop` 移出为局部值，局部值类型限定纯数据/`Arc<Thread>`（drop 无用户代码） |
| 交接后日志/埋点 `embed_event!(...)` | tracing 事件构造与 subscriber 调用可分配、可阻塞；尽管 `emit_embedded_event`（lib.rs:98）内 catch 了 subscriber panic，闭包环境准备仍在 | 与正确性无关的纯观测面 | **handler 内一律不调 `embed_event!`/`eprintln!`/`tracing`**（现码 :1273 注释纪律原样继承：teardown 有界路径禁止同步调 host subscriber）。需要留痕只用预分配静态计数器 `AtomicU64::fetch_add(1, Ordering::Relaxed)`（测试 `p6_handoff_count` / `l3_entry_count`） |

**`p6_prime_l3_safe` 伪代码骨架（签名与控制流契约，非函数体实现）**：
```text
p6_prime_l3_safe(gate: &Mutex<Gate>, self_id: WorkerId) -> bool:   // 返回 true = 交接且自洽性校验通过
    g = gate.lock().unwrap_or_else(PoisonError::into_inner)        // 唯一一把锁：Gate；不取 State、零分配
    1) self 槽位自清（先验证 index，失败则线性扫；找到则 swap_remove + O(W) 槽位反向修正；w.wait_slot=None）
    2) if g.backup == Some(self_id): g.backup = None；随后 E3-safe：
           若 g.owner_busy 且 自清后余表非空 ⇒ 从余表 pop/末位取一非 self 槽 c（c.id != self_id），
           g.backup = Some(c.id)，修正其槽位索引并 if let Some(h) unpark(c)；否则保持 g.backup = None
    3) if g.timer_owner == Some(self_id):
           若 自清后余表非空 ⇒ pop 末位 v（已保证 v.id != self_id）：g.timer_owner = Some(v.id)；
               若 v 原即 g.backup 则按 D2 令 g.backup=None（并维持 INV-BACKUP 一致：此处保守令 backup 由 E3 规则重算，
               确保 v 成为 owner 后不残留自我 backup 双身份）；v.pending_role=OWNER；if let Some(h) unpark(v)
           else：g.timer_owner = None
       else if g.owner_busy 且 g.backup.is_none() 且余表非空 ⇒ 按 E1 补选或按既定 INV-BACKUP 规则收敛（纯字段与 unpark）
    4) g.role_of(self_id) = Exited（纯枚举字段写）；局部单调计数 p6_commit_seq.fetch_add(1)（Gate 内普通 u64 亦可）
    5) 非 panic 验证（全部纯字段/切片迭代读取，禁 assert!/debug_assert!）：
           ok = (g.timer_owner != Some(self_id)) && (g.backup != Some(self_id))
                && g.waiters.iter().all(|s| s.id != self_id)       // 切片迭代无分配不 panic
                && 槽位反向索引抽查/全查（s.slot 与实际下标一致）   // O(W) 纯比较
       return ok                                                  // guard 随返回正常 drop 放 Gate
```

> 关于步骤 2/3 与 `owner_busy` 判定：r5.2 P6′③ 的 E3 前件为 `owner_busy`（`owner_armed == false`）。为保证 **INV-BACKUP（`backup=Some ⇒ owner 存在 ∧ ¬owner_armed`）** 在纯 Gate 内可验证而不读 State，`owner_busy` 直接读 Gate 内既有 `owner_armed` 字段（`timer_owner.is_some() && !g.owner_armed`），全部在 Gate CS 内自洽，**不需要 State 锁**。步骤 2 与步骤 3 若同时命中（理论上 owner 与 backup 不同 id 不会同时 self，但防御双写）按先清 backup 再处理 owner 的顺序一次完成。§4.3 验证失败（返回 `false`）由外层统一 `std::process::abort()`。

---

## §2. L3 catch 覆盖范围（哪些在内、哪些不在，与 L2 边界零重叠）

### 2.1 唯一选型与控制流结构：外层包「非 tick loop-step」，L2 内层独立

```text
worker_loop 外层 loop（每个迭代分三段，catch 互不重叠）：
  [段 A —— L3 保护段 1：pre-tick 框架步]
      resA = catch_unwind(AssertUnwindSafe(|| { worker_passes++; 检查 stop/closed; reclaim_cancelled(); next_pending_deadline(); clock.now_instant(); … }))
  [段 B —— L2 保护段：仅 sched.tick()（现码 :1270 原样内层于 L3 结构之外/之内均可，只要 L2 自己 catch 不 rethrow）]
      若段 A 返回「到期需 tick」⇒ 执行既有 L2 catch_unwind(tick)：Err ⇒ panics++ → p6_prime_l3_safe（L2 版死前交接，见 §3.5）→ 正常 return（G29-D6 L2 计数/退出形态保持）
  [段 C —— L3 保护段 2：分派/握手/锚计算/Condvar 或 park 等待框架步]
      resC = catch_unwind(AssertUnwindSafe(|| { LP-1 分派 Gate/State CS（Gate⊃S 白名单）/ P2′④⑥′⑥″⑦ / P2b④ / H1 / H2 / H3 / H4 非 sleep 段 / 进 park 前非 sleep 段 / park / park_timeout / condvar wait_timeout / wait }))
  段 A 或段 C 的 Err(e) ⇒ 统一进入 L3 handler（§4.2：p6_prime_l3_safe + 验证 + resume_unwind(e)）
```

采用「段 A、段 C 各自在**锁临界区外**被 L3 包、段 B（tick）独立走 L2 catch」的等价替代说明：也可以只用一个外层 `catch_unwind` 包住整个 loop 体（内部含 L2 catch）——因 L2 `catch_unwind` 把 tick panic 消费为 `Err` 后不 rethrow（只返回或正常退出闭包），外层 L3 `catch_unwind` **同样永远收不到 tick panic**。两种画法在控制流语义上等价；本稿规范采用**单外层 loop-step catch 包住整个 loop 体迭代步（不含 `loop` 条件本身），L2 catch 严格位于其内层且不 rethrow**——结构最简、漏包缝隙为零。下面边界列表以该统一结构为准：

| 类别 | 步骤（现码行号 @3ef40d9 + Z 增量节点） | 是否在 L3 `catch_unwind` 内 |
|---|---|---|
| **L3 覆盖内** | `worker_passes.fetch_add` :1248；`stop` 信标读取 :1249；`is_closed()`（内含 State 锁）:1254 | **在** |
| **L3 覆盖内** | `reclaim_cancelled()` :1259 **整体**——含 State CS 内快照/扫描/`Vec::with_capacity` 重建（:932–:963）、`reclaim_gate.park()` 测试停靠，以及**锁外 `drop(removed)`（:970 邻域）析构被摘条目的 `Arc<TaskCell>` → 用户闭包捕获物的 `Drop`**（用户 Drop 是 L3 必须接住的 panic 源） | **在**（含锁外析构段） |
| **L3 覆盖内** | `next_pending_deadline()` :1262（函数 :853–:871：State 锁、墓碑 peek/pop :859–:866、**循环内 `drop(entry)` 锁外析构**、末次 State peek :870–:871） | **在** |
| **L3 覆盖内** | 时钟采样 `clock.now_instant()` :1263 与 Z owner `Clock` 采样、backup **H4** `now_s ← Clock.sample()` 与 `saturating_sub`、**H4 至 H5 进入 `gate_park` 前的全部非 sleep 段**（零锁算术与局部量赋值） | **在** |
| **L3 覆盖内** | loop-step 全部 State 锁段与 Condvar 框架段：定时臂 State 锁 :1287–:1312（双检 `continue`、墓碑 SeqCst load）、`wait_timeout` :1317–:1322（含 LockResult 恢复）、空堆臂 State 锁 :1326–:1334 与 `wait` :1335–:1340 | **在** |
| **L3 覆盖内** | Z 的 LP-1 循环顶分派、P2′ idle 协议（① Gate→④ Gate⊃S State CS/claim/`next_pending_deadline`→⑥′/⑥″ 名册与槽位写→⑦ unlock）、P2b 路径（①–⑥）、H1（Gate 身份与 `g0` 读）/H2（State `d_b` 采样）/H3（Gate 复核与 arm 提交）/H4，以及 **H3 unlock 后到 `gate_park` 之前的白名单段**，连同 `gate_park`（`park`/`park_timeout`）调用本身（调用时已无 Gate 锁） | **在**（H5/⑧ park 内本身不持 Gate 锁；若 std park 内部 panic 或外部测试注入 panic，闭包内无任何残留 guard，L3 捕获后直接 P6′ 交接退出，不再回旧臂） |
| **不在 L3 内（归 L2）** | `sched.tick()` 整体（现码 :1270 L2 `catch_unwind` 内）：含 `tick` 内 `reclaim_cancelled`（:733 在 L2 内另跑一次属现码原样）、`heap.pop`（:742）、`fire`（:747，含 L1 callback catch 与重臂 push :818）等非 callback 框架 panic——全部由 L2 接住：`panics++` → P6′ 交接 → 线程正常 `return`（join 见 `Ok`），**L2 不 rethrow ⇒ L3 永不见 tick panic**（层间严格内层、零重叠，G29-D6 计数面不双计） | **不在（归 L2；L3 不重复捕获）** |
| **不在 L3 内（归 L1）** | 用户 callback 本体（Once :770 / Every :790 的 `catch_unwind` 内）——用户 panic 在 L1 即被摘除计数并 `retire`，从不传播到 tick 或 loop-step | **不在（归 L1）** |
| **不在 L3 内（非 worker loop-step）** | `WorkerHandle::join` 在 :1204 对 `Err(panic)` 调 `resume_unwind` ——发生在**调用 join 的外部线程**上，不在该 worker 的 loop-step 内，不应也不需被该 worker 的 L3 捕获 | **不在** |

---

## §3. 持锁 / 锁毒化下的安全完成与防递归 panic

### 3.1 唯一选型：「外层包 loop-step（临界区外）」，否决「包在锁内」

| 候选 | panic 捕获时刻本线程持锁状态 | 致命问题 | 结论 |
|---|---|---|---|
| **A. 外层包 loop-step（包在锁临界区之外）——唯一选型** | `catch_unwind` 返回 `Err` 时，被包闭包的栈帧已完成 unwind ⇒ 闭包内全部局部 `MutexGuard`（State guard、Gate guard、Condvar `wait_timeout` 返回 guard）**已随析构 drop 释放 OS mutex**。进入 handler 时本线程持锁数恒为 **0**（RAII 结构性保证，不靠手工 drop） | 无自死锁；Guard drop 在 unwind 途中自动释放锁并置 poison 位，handler 随后 `into_inner` 恢复即可 | **采用** |
| B. 包在锁内（`let g = lock_gate(); let r = catch_unwind(|| { 临界区 })`） | `g` 在 `catch_unwind` **之外**存活，捕获 `Err` 进入 handler 时 **`g` 仍被本线程持有** | ① handler 内 P6′ 再 `lock_gate()` 对同一线程非重入 `std::sync::Mutex` ⇒ **同线程立即自死锁**；② 若在临界区内同时持有 Gate⊃State 两把锁，须手工保证先放哪把，顺序稍错即持 S 取 G；③ panic 点在 `swap_remove` 半途中，外层 guard 未走临界区收尾 | **否决** |

### 3.2 锁毒化恢复与「不做跨 panic 临界区残留下毒假设」

- **进入 handler 先做什么**：**什么都不必先释放——因为外层选型保证 `Err` 分支执行第一行时本线程已 0 锁**（所有局部 guard 已 drop）。随后 `p6_prime_l3_safe` 直接对 Gate 调 `.lock().unwrap_or_else(PoisonError::into_inner)`。
- **锁 poison 的含义与恢复**：本线程持锁 panic 使 Gate/State mutex 进入 poison 状态。现码 `lock(&state)` 已实现 `state.lock().unwrap_or_else(PoisonError::into_inner)`（:420–:422，注释 :417–:419 论证「锁内零用户代码，状态无跨调用不变量可破坏，恢复继续」）；Z Gate 锁规范明文采用**同一中毒恢复纪律**（r5.1 §4.5b u2 已写 `P6① lock_gate()（中毒恢复 :419-422 形态）`，现重申为硬性实现义务，**禁止在 Gate lock 上写 `.unwrap()`**）。
- **poison 后不变量为何仍可用**：协议所有 Gate CS 均短小且保持「单次自洽提交」（身份字段改写在同一 CS 内完成；若 panic 恰好发生在 CS 中间——如改了 `timer_owner` 未改 `backup`——`p6_prime_l3_safe` 的步骤 5 用 **Gate 内字段一致性检查**（`timer_owner != Some(self)`、`backup != Some(self)`、无 self 槽位残留）兜底，并在 E3/D2 整理时顺带恢复 INV-BACKUP；若连整理都无法使步骤 5 通过 ⇒ 返回 `false` ⇒ 外层 `abort()`，不把不一致名册留给其余线程）。
- **持锁测试注入的真实性**：测试 fault 钩若要测「持锁 panic → poison」，必须让 panic 发生在测试钩所在的**锁 guard 存活作用域之内**（例如 `reclaim_cancelled` State CS 内测试钩 :932 之后、`next_pending_deadline` State CS :855 之后、Gate CS 内测试钩）；因为外层 catch 包在临界区外，该 guard 在 unwind 中 drop 自动置 poison，真实走到 `into_inner` 恢复分支（与「未持锁 panic 锁不 poison」两组对照，测试格 `poison_mode ∈ {lock_held, lock_free}` 缺一不可）。

### 3.3 防重复 / 递归 panic：内层 `catch_unwind` + `std::process::abort()` 显式兜底

**两层防线（结构性防二次 panic + 显式 fail-stop 兜底）**：
1. **第一层（让二次 panic 不可达）**：`p6_prime_l3_safe` 严格遵守 §1.3 白名单——单 Gate 锁 + `into_inner`、无 `.unwrap()/.expect()`、无 `assert!/debug_assert!`、无直接 `[i]` 索引（用校验后 `get`/`swap_remove` 前置判断 + 纯读迭代）、零堆分配（只 `pop`/`swap_remove`/字段写）、不析构任何含用户代码的对象、不发 `embed_event!`/日志 IO、不获取 State 锁。
2. **第二层（万一内部仍 panic 立即 abort）**：L3（以及共用该 safe 包装的 L2）handler 对 `p6_prime_l3_safe` 调用本身再套一层 `catch_unwind(AssertUnwindSafe(...))`；内层若返回 `Err(_)`，或 `p6_prime_l3_safe` 返回自洽验证 `false`，**立即调用 `std::process::abort()`**。

**为什么选显式 `std::process::abort()` 而非放任二次 panic 继续传播**（要求写入代码注释的理由）：
- Rust 对「unwind 过程中再次 panic（double panic）」的原生处理就是 **abort 进程**，但在到达运行时 abort 判定前，第二次 `panic!` 宏可能执行格式化参数求值/构造新 panic message（潜在分配）并启动第二轮 unwinding 语义尝试，沿途还会尝试析构栈上尚未 drop 的其余局部对象；在名册已半更新且原 panic 尚未传播的脆弱时刻，这些额外行为不可控且拖慢 fail-stop。
- 另一半原因：**P6′ 只完成了一半的名册不能留给其余 worker 继续按正常不变量使用**（例如 `timer_owner` 指向垂死线程而 `backup` 已清）。显式 `std::process::abort()` 在第二现场第一时间由内核终止整个进程，不依赖 unwinding、不运行任何析构器或宿主回调、不分配内存——是干净、即时、可预期的 fail-visible 终止（测试在独立子进程观察非零退出/信号即可验证）。
- 该设计**不吞原 panic**：正常路径下 `p6_prime_l3_safe` 成功且验证 `true` 后，一定走到 `std::panic::resume_unwind(original_payload)`；只有「交接本身已失败到不可安全代表协议继续」的绝境才 abort。正常二次 panic 路径不存在时，进程表现与原 G29-D6 逐字一致。

### 3.4 ABBA 与锁序论证（固定 G 单锁，不触 State）

- **全协议既有锁序**：Z 的白名单嵌套方向恒为 **`Gate → State`（G⊃S）**（仅 LP-1/P2′④/P2b④ claim 段既有方向）；producer 四站点（register/cancel/rearm/reclaim）全部为「先 State CS、释放 State、再 Gate CS」的**顺序两段获取**，**任何代码路径都不存在「持有 State 锁的同时等待获取 Gate 锁」（`S→G` 等待边）**；close 亦为先 Gate 后放再 State（P5′）。因此全系统锁依赖图只有 `G→S` 一种有向边（加上单锁自获取 `G→G` / `S→S` 被非重入禁止），天然无环。
- **L3 handler 的锁序列**：进入 handler 时持锁数 = 0；`p6_prime_l3_safe` **只获取 Gate 一把锁且全程不获取 State 锁、不获取任何其他 mutex**（继任者需要的堆新鲜度由继任者被 unpark 醒来后走自己的首入口 ④/H2 获取 State 读重检——这正是 r5.1 P6 ①–④ 与 r5.2 P6′ 的原设计，H-Z-r53「任命→直接 park 禁止」已保证）。⇒ handler 的锁获取边集合为 **空集**（单锁内部不存在不同锁之间的等待边）⇒ **不可能在锁图里添加任何环，ABBA 死锁结构性不可能**。
- **「先释放锁再做交接还是临界区内交接」**：L3 外层 catch 已经保证**先释放所有 loop-step 局部锁再执行交接**（由闭包 unwind 完成）；交接自身的名册原子性在 **`p6_prime_l3_safe` 内部单独持 Gate 一个临界区**内完成（释放 State 之后的独立 Gate CS，符合 producer 同型的两段序，不与任何 `G⊃S` 嵌套段竞争成环）。交接 CS 内的 `unpark` 调用与 P4′/P1′ 白名单一致（在 Gate CS 内 unpark 目标线程是 Z 协议既定白名单原语）。

### 3.5 与 L2 的关系及 G29-D6 合同保持

- L2（现码 :1270）在 Z 中的义务维持 r5.1 §4.5b：`Err ⇒ panics++ ⇒ P6′①–④（改用同一 p6_prime_l3_safe 及其内层 catch→abort 保护）⇒ return`；`panic_count` +1、线程正常结束（`join` 得 `Ok`）的合同逐字不变。因 L2 在 tick 外 catch（tick 内 State 锁/局部 guard 已随 L2 闭包 unwind drop），进入 L2 的交接包装时本线程同样 **0 锁**。
- L3 计数面严格守 r5.1 §4.5b L3 行：Err ⇒ `p6_prime_l3_safe` + 验证 ⇒ `std::panic::resume_unwind(payload)`，**不递增 `panic_count`**，payload 为原 `Box<dyn Any + Send + 'static>` 按值移动、**绝不 downcast 后替换、绝不重新 `panic!("...")`**。于是经 `WorkerHandle::join`（:1202–:1204）或底层 `JoinHandle::join` 观察到的 `Err(payload)` 与原始 panic **同一指针/同一标记**。

---

## §4. 先交接再传播的完整控制流与可观测落账

```text
L3 捕获点（位于 loop 迭代体外层、临界区外）：
  match catch_unwind(AssertUnwindSafe(|| run_one_loop_body_iteration(...))) {
      Ok(StepFlow::Continue)    => 继续外层 loop,
      Ok(StepFlow::ExitNormal)  => {           // stop / closed 正常退出（原 return 点）在 Z 下同样先做正常 P6′ 清账
          let r = catch_unwind(AssertUnwindSafe(|| p6_prime_l3_safe(...)));
          if r.is_err() || r.ok() != Some(true) { std::process::abort(); }
          return;                              // 正常 return（G29-D6 close/stop 正常结束）
      },
      Err(payload)              => {           // L3 panic 入口（payload 为原 panic Box，未被动过）
          l3_enter_cnt.fetch_add(1, Relaxed);  // 测试面 cfg(test) 计数
          let r = catch_unwind(AssertUnwindSafe(|| p6_prime_l3_safe(&sched.gate, self_id)));
          if r.is_err() || r.ok() != Some(true) { std::process::abort(); }   // 二次 panic / 自洽验证失败 ⇒ 显式 abort
          // 此刻 P6′ 已完成、验证已过、Gate guard 已 drop、名册变更在 Gate mutex 全序上已发布：
          // 测试面时序探针：记录 p6_done_seq = seq_clock.fetch_add(1)（先于 resume_unwind）
          std::panic::resume_unwind(payload);  // 原 payload 原样传播，不吞不换；L3 不计 panic_count
      }
  }
```

- **「先于线程终止落账」的可观测判据**：`p6_prime_l3_safe` 在持有 Gate 的 CS 内完成全部 `timer_owner`/`backup`/`waiters`/`role` 写入后才释放 Gate（释放锁 = mutex release）；随后 `p6_done_seq` 递增并 `resume_unwind`；Rust 线程体 unwind 完毕 ⇒ OS 线程终止 ⇒ `join` 返回 `Err(payload)`。按 mutex release/acquire 与 join HB：**任何在 `join` 返回后读取 Gate 快照的线程都 happens-before 在 P6′ 写入之后**。无需靠「先落账探针再 join」的竞态时序猜测——HB 由 join 保证。为避免 `WorkerHandle::join` 自带的 `close()`（:1200）把现场混淆，测试面同时维护**单调只增落账计数** `p6_exit_handoff_total`（P6′ 完成且验证通过后才 +1，close 不清零），并区分 close 前后快照：close 前已经完成的 P6′ 计数保留，join 后核对 `timer_owner != Some(死id)`、`backup != Some(死id)`（close 本也会清 backup，但 `timer_owner` 的继任值与 `p6_exit_handoff_total` 增量不会被 close 洗掉）。

---

## §5. 测试与 mutation 注入规格（规格 ≠ PASS，未执行）

### 5.1 测试注入接缝（仅 `#[cfg(test)]`，不改现码生产语义）

沿用现码 `SettleGate` 测试基建（`scheduler.rs` :294–:362，字段 `register_gate`/`reclaim_gate` 在 :389/:394 仅在 cfg(test) 构造）的惯例，新增一个 `#[cfg(test)]` 故障注入器 `FaultHook`（生产构建零字段零分支）：
- 结构（概念）：`site: AtomicU8`（武装的目标步骤编码：`0=off, 1=reclaim_cancelled, 2=clock_sample, 3=next_pending_deadline`，外加 L3 测试内部变体码）+ `mode: AtomicU8`（`0=锁外注入, 1=State/Gate 锁持有中注入`）+ `consumed: AtomicBool`（`swap(true)` 一次性触发，保证只炸一次、handler 内绝不重触发）+ `payload_tag: &'static str`（预置静态字面量，如 `"L3_FAULT_RECLAIM"`, `"L3_FAULT_CLOCK"`, `"L3_FAULT_ANCHOR"`，`panic_any(tag)` **零堆分配格式化**携带可 downcast 的精确标记）。
- 三个注入点具体位置（在 Z 实现落地时按下列位置接线，本轮 src/ 不动）：
  1. **`reclaim_cancelled`**：函数内 `lock(&self.shared.state)` 成功之后（锁内变体测 poison）与 State 锁释放之后锁外 `drop(removed)` 之前（锁外变体）各设一个 `fault_hook.check(Site::Reclaim)` 测试点。
  2. **时钟采样**：采用**测试专用 `Clock` 包装 `FaultClock`**（`#[cfg(test)]` 构造 `Arc<dyn Clock>` 注入 `with_spawn`（:470）——复用现有 `with_spawn` 构造缝而非新造构造入口）。`FaultClock` 内包 `SystemClock`（遵守 G29-D11 配对约束：`SystemClock` 语义 + 真实 park，不混 MockClock 与真实 condvar worker），未武装时把 `now_instant()` 原样委托给内层 `SystemClock`（零行为变化）；武装且命中 `Site::ClockSample` 时在 `now_instant()` 内 `panic_any("L3_FAULT_CLOCK")`。这真实覆盖 `worker_loop` :1263 时钟采样调用行与 Z H4 `Clock.sample`。
  3. **`next_pending_deadline`**：在函数 `next_pending_deadline`（现码 :853–:871）State 锁获取后（锁内变体）与函数返回前的末次 State 读前/测试钩点（锁外变体）设 `fault_hook.check(Site::NextPendingDeadline)`；同时验证锁外墓碑 `drop(entry)` 路径用 `Drop` 触发 fault 的捕获闭包对象亦可作为补充构造（可选非必选格）。

### 5.2 测试套件与注入步骤矩阵

| 测试名 | 参数与注入 | 断言①（P6′ 交接先于线程终止落账） | 断言②（原 panic 原因/payload 传播，fail-visible） | 断言③（名册与 gate 账目无残留，join 后核对） |
|---|---|---|---|---|
| **`T-Z8b`**（既有保留，口径修订） | L2 入口（tick 框架段 hook）与 L3 入口两路 | L2：panics++ 与 P6′ 在 `return` 前完成（`p6_exit_handoff_total` 增 1）；L3 同 §4 HB 序 | L2：`panic_count` +1 且正常退出（G29-D6）；L3：`panic_count` **不变**且原 payload 传出 | 同 §4 ③，继任者醒后首 ④ 在工程阈值内点火早锚（SLO 口径） |
| **`T-Z8b-L3`**（新增主套件，6 格参数化） | `step ∈ {reclaim_cancelled, clock_sample, next_pending_deadline}` × `poison_mode ∈ {lock_free（锁外/不持锁）, lock_held（State 锁持有中或 Clock 调用无锁）}`；环境：owner A 是死前 holder（名册 `timer_owner=Some(A)` 或 `backup=Some(A)`），余表含 B（继任者），堆内有到期/将到期锚任务 D；若测 owner=AnotherBusy 场景可另设 backup 参数子格 | join 返回 `Err` 后（mutex release→join HB）读 `p6_exit_handoff_total` 增量恰 == 1；并设时序证据：在 `resume_unwind` 前一刻测试探针记录 `handoff_done_before_unwind == true`（线程退出清理回调/TLS 析构中读取该 flag 已为 true，证明交接落账先于线程退出落账——用 TLS/线程退出析构观察而非事后猜时序） | 在测试线程用 `catch_unwind(AssertUnwindSafe(|| handle_or_raw_join()))` 包住 join，断言得到 `Err(e)` 且 `e.downcast_ref::<&'static str>() == Some(&tag)`（`&'static str` payload 的字符串内容逐字等于注入 tag）；并核对 `panic_count` 未因 L3 增加。**注意不裸调 `WorkerHandle::join` 而不接 panic**（它 :1204 会 resume_unwind 到测试线程）：外层 catch 接住即可核对原 payload | 经测试面只读快照（`#[cfg(test)] fn gate_snapshot_for_test()`，零生产面）核对：`timer_owner != Some(死worker.id)`（要么等于继任者 B.id，要么 None）、`backup != Some(死worker.id)`、`waiters` 中无 `id==死worker.id` 且无 self `wait_slot` 悬挂；若该格有另一存活 owner busy 且余表非空则 backup 已被 E3 重选；后续 D 由继任 owner 或新 backup 在工程测试阈值内点火（SLO 断言）；若锁 poison 变体，其他 worker 随后 `lock`（`into_inner`）正常完成一次 register/tick 无死锁 |

### 5.3 既有 M-Z8b-c 与新增变体 `M-Z8b-L3-x`（改坏→红→还原；全部规格）

| 变异编号 | 改坏内容（实现侧变异，不改测试断言） | 停靠/注入配合 | 预期红点（测试名 + 断言点） |
|---|---|---|---|
| **M-Z8b-c**（既有，原样保留并明确 L2） | L2 tick catch（:1270）出口去掉 P6′ 交接：`Err ⇒ panics++ ⇒ return`（现码裸行为） | L2 tick 框架步注入 panic；waiters={B}，堆内早锚 D | T-Z8b（L2 实例）红：`p6_exit_handoff_total` 增量 == 0 ≠ 预期 1（名册 `timer_owner` 残留死 A）；早锚 D 迟点火超工程阈值（SLO 红） |
| **`M-Z8b-L3-a`**（新增：L3 去交接） | L3 catch 已包，但 `Err(payload)` 分支**直接 `resume_unwind(payload)` 跳过 `p6_prime_l3_safe`**（等价于现码裸 unwind） | 三注入点任一（reclaim / clock / next_pending_deadline 三格各跑） | **`T-Z8b-L3` 全注入格红**：join 后核对 `timer_owner == Some(死A.id)` 或 `backup == Some(死A.id)` 或 self 槽位残留（断言③红）；`p6_exit_handoff_total` 增量 == 0 ≠ 1（断言①红）；残余 B 若依赖 E3/E1 亦触发早锚滞留 SLO 红 |
| **`M-Z8b-L3-b`**（新增：替换/吞原 panic） | L3 handler 完成 P6′ 后不 `resume_unwind(payload)`，改为 `panic!("L3 swallowed")` 或 `resume_unwind(Box::new("replaced"))`（新分配 Box） | 同三注入点 | **`T-Z8b-L3` 断言②红**：`e.downcast_ref::<&'static str>()` 得到 `Some(&"L3 swallowed")` 或 `"replaced"`，不等于注入的 `tag`（且 `panic_count` 若误走 `panic!` 路径亦偏离 L3 不计数预期）⇒ 原 panic fail-visible 被替换被确定性抓出 |
| **`M-Z8b-L3-c`**（新增：handler 内非毒化安全锁/ unwrap 触发二次 panic） | 将 `p6_prime_l3_safe` 的 `lock().unwrap_or_else(PoisonError::into_inner)` 改回 `lock().unwrap()`（或删掉内层 `catch_unwind`→abort 保护并在 `swap_remove` 前去掉边界检查），制造锁 poison 时 handler 二次 panic | `poison_mode = lock_held`（保证 Gate 或 State 锁 poison——本格需同时让 handler 对**被 poison 的那把 Gate 锁** unwrap：注入点设于 **Gate CS 内**的 loop-step 钩以令 Gate mutex poison），且测试**必须在该用例内以子进程隔离运行**（`std::process::Command` 调当前测试二进制加 `--exact T-Z8b-L3-abort-child --nocapture` 并给环境变量标记，防递归 spawn） | 父测试进程断言子进程 **`ExitStatus::success() == false`**（`std::process::abort()` 产生非零退出码/Unix SIGABRT，Windows 非零异常退出码），且子进程未打印出 `handoff_ok=true` ⇒ 证明二次 panic 走了 abort fail-stop 而非带着半更新名册继续存活传播。**严禁在主测试进程内直接跑该变异**（abort 会杀死测试 runner 进程本身） |

> 补充接线说明：为使 `M-Z8b-L3-c` 确实 poison 的是 **Gate** mutex（因 `p6_prime_l3_safe` 只取 Gate 锁），`lock_held` 变体分两类：`poison_target ∈ {state_lock, gate_lock}`；对 State 锁 poison 测的是后续 `reclaim`/`is_closed`/继任者 `④` 的 `into_inner` 恢复，对 Gate 锁 poison（loop-step 内 P2′/H1 Gate CS 测试钩注入）测的是 handler `into_inner` 恢复 Gate 锁成功。`T-Z8b-L3` 基线格覆盖两者，`M-Z8b-L3-c` 重点打 `gate_lock` poison。

---

## §6. 「原文→替换文」替换表（撤回 L3 现码读法并写明 L3 为新增必需控制流）

目标文件：`docs/audit/design/337-wake-protocol/`（与 `verify/2026-12-22-wake-design/` 同名副本字节相同），行号锚 @ canonical r5.4（commit `6d84a3d`，HEAD `3ef40d9` 同内容）。`原文` 列的整行/子串均以指定行精确匹配（可供脚本核验）。

| # | 目标文件:行（节） | 类型 | 原文（精确照录） | 替换后文 |
|---|---|---|---|---|
| **L3R-01** | `z-r54-4-self-exclusion.md`:16（§4.1 义务 R2） | 整行 | - **义务 R2（死前必交接）**：L2 tick 驱动段 catch 与 L3 loop-step catch 命中后，必须先执行 `P6′①–④`（含 owner 继任 pop / backup 的 E3 重选 / 清账并 unpark 承接者）再 `return` / `resume_unwind`。对应测试钉 = T-Z8b、M-Z8b-c（L2 catch 出口去交接必红）。 | - **义务 R2（死前必交接；L3 为本方案新增控制流）**：现码 @3ef40d9 **只有 L2** tick catch（:1270，且现码 L2 命中后仅 panics++ 直接 return :1274，无交接）；**L3 loop-step catch 不存在于现码，是本方案新增的必需控制流设计义务**。Z 落地后：L2（tick catch）与 L3（外层包 loop-step 非 tick 框架步的 catch）任一命中，都必须先调用经毒化恢复与内层 catch→abort 包装的 P6′（p6_prime_l3_safe），验证完成后 L2 `return`、L3 `resume_unwind(原 payload)`。对应测试钉 = T-Z8b、T-Z8b-L3、M-Z8b-c、M-Z8b-L3-a/b/c（全部为规格，未执行 ≠ PASS）。 |
| **L3R-02** | `z-r54-4-self-exclusion.md`:68（§4.2.3 LP-5 行） | 子串 | `入口三因：stop / closed / L2-L3 panic handler。` | `入口三因：stop / closed（现码裸 return 路径在 Z 下改为先 P6′ 正常清账再退出）/ L2（现码 :1270 catch，Z 增加交接）或 L3（本方案新增 catch，现码无）panic handler。` |
| **L3R-03** | `z-r54-4-self-exclusion.md`:90（§4.3 C7 定义行） | 整行 | `- **C7**：框架 panic 退出（L2 / L3 catch 入口）——先 P6′ 交接后线程终止（见 §4.4 与 §4.2.2 panic 源核查）。` | `- **C7**：框架 panic 退出（L2 为现码已有 catch :1270；**L3 为本方案新增 catch，现码 @3ef40d9 不存在**）——在 Z 的完整控制流设计下，二者命中后均先执行经 L3 安全包装的 P6′ 交接并验证，再分别 \`return\`（L2）/ \`resume_unwind(原 payload)\`（L3，先交接再传播）；未实现 L3 时 C7 的 loop-step panic 支不得声称已满足 R2（完整论证见 r5.4.1 \`z-r541-2-l3-catch.md\`）。` |
| **L3R-04** | `z-r54-4-self-exclusion.md`:143（§4.4 N7 行） | 整行替换（行首前缀定位） | [行首前缀] `\| **N7 框架步 panic（L2 tick 段 / L3 loop-step）** \|` | \| **N7 框架步 panic（L2 现码已有 / L3 本方案新增）** \| 非 callback 框架步 panic（callback panic 归 N1 L1）。**现码 @3ef40d9 只有 L2 catch（:1270）且无交接直接 return :1274；loop-step 各框架步（reclaim/时钟/锚计算/State/Condvar）无 L3 catch** \| 若 panic 发生在本轮 push 之后：是 \| Z 目标控制流（实现后生效）：L2 Err ⇒ panics++ ⇒ p6_prime_l3_safe ⇒ return；L3（外层包 loop-step，捕获时局部锁 guard 已全部 drop）Err(payload) ⇒ p6_prime_l3_safe（Gate 单锁 + into_inner + 内层二次 catch 失败即 abort）+ 非 panic 验证通过 ⇒ resume_unwind(原 payload)，均先交接后终止、不再 park \| P6′②/③ 在 Gate CS 内移交 owner 继任 v 或置空（unpark v）并 backup=None+E3（unpark C），承接者 ≠ self 且交接 unpark 不被豁免；未实现 L3 而仅跑现码时本支不成立（loop-step panic 无交接裸 unwind） \| 线程终止不再 park ⇒ 死 handle 无 token 消费者；存活观察者由 P6′ 对非 self 承接者的 unpark 与继任首入口 ④ 覆盖（U-Z1 仅辅助说明死 handle token 无害） \| |
| **L3R-05** | `z-r54-4-self-exclusion.md`:179（§4.6 证伪条件 3） | 整行 | `3. **L2/L3 死前交接缺失**：若实现漏在 L2 tick catch / L3 loop-step catch 的退出前插入 P6′①–④（M-Z8b-c 形态），则 N7 路径的名册残指死线程 ⇒ 根因是交接缺失而非 self token，但在此缺陷存在时 self-exclusion 证明不可用；由 M-Z8b-c / T-Z8b 强制钉红。` | `3. **L2/L3 死前交接或 L3 控制流缺失**：L3 在本方案中是新增必需控制流（现码只有 L2 :1270 且 L2 现码也无交接）。若实现未建立外层 loop-step L3 catch，或 L2/L3 handler 在退出前漏做 P6′ 交接（M-Z8b-c、M-Z8b-L3-a 形态），或 L3 handler 替换原 payload（M-Z8b-L3-b），则 N7 路径的名册残指死线程 ⇒ self-exclusion 对 C7 支的证明不可用（self-exclusion 仅在 L2/L3 均完整实现并交接时对其余路径整体成立）。规格判红测试 = T-Z8b / T-Z8b-L3 / M-Z8b-c / M-Z8b-L3-a/b/c（未执行 ≠ PASS）。` |
| **L3R-06** | `z-r54-for-issue.md`:179（(4/5) 承重义务 R2） | 整行 | `- **承重义务 R2（死前必交接）**：L2/L3 panic catch 先执行 P6′①–④（继任/E3/清账并 unpark 承接者）再 return/resume_unwind。测试钉：T-Z8b / M-Z8b-c。` | `- **承重义务 R2（死前必交接；L3 为本方案新增必需控制流）**：现码 @3ef40d9 只有 L2 tick catch（:1270，且命中后无交接直接 return :1274），**L3 loop-step catch 不存在于现码、为本方案新增设计义务**。L2 与新增 L3 命中后均先执行经毒化恢复/内层 catch→abort 包装的 P6′，验证后 L2 return / L3 resume_unwind(原 payload)。测试钉（规格，未执行）：T-Z8b / T-Z8b-L3 / M-Z8b-c / M-Z8b-L3-a/b/c。` |
| **L3R-07** | `z-r54-for-issue.md`:229（(5/5) N7 行） | 整行替换（行首前缀定位） | [行首前缀] `\| **N7** \| 框架步 panic` | \| **N7** \| 框架步 panic（L2 :1270 现码已有但现码无交接；**L3 loop-step catch 为本方案新增、现码不存在**） \| 视时点可是 \| Z 目标流：L2 panics++→P6′→return；新增外层 L3（0 持锁进入 handler）→p6_prime_l3_safe（Gate 单锁 into_inner + 二次 catch 失败 abort）→验证通过→resume_unwind(原 payload)（原 payload 不吞不换、L3 不计 panic_count） \| P6′ Gate CS 原子移交非 self 承接者 v/C 并 unpark；未实现 L3 时本支不算满足 R2；测试规格 T-Z8b-L3 / M-Z8b-L3-a/b/c 未执行 ≠ PASS \| |
| **L3R-08** | `z-r54-for-issue.md`:249（(5/5) 证伪条件） | 子串 | `③ L2/L3 panic handler 漏 P6′ 死前交接（R2 破，M-Z8b-c/T-Z8b 红线）。` | `③ 未实现新增 L3 loop-step catch，或 L2/L3 panic handler 漏 P6′ 死前交接、替换原 panic payload（R2 破；规格红线测试 T-Z8b / T-Z8b-L3 / M-Z8b-c / M-Z8b-L3-a/b，均未执行 ≠ PASS）。` |

> **替换格式统一说明**：标「整行替换（行首前缀定位）」的行以 `[行首前缀]` 标记后的反引号内字符串（`\|` 还原为 `|`）做 `line.startswith(prefix)` 匹配，并将该行整行替换为「替换后文」列；标「整行」的行要求原文去外层反引号并还原 `\|` 后与目标行逐字符相等；标「子串」的行要求原文去反引号后包含于目标行。已用脚本对 canonical 文件实测 8/8 全部匹配。
