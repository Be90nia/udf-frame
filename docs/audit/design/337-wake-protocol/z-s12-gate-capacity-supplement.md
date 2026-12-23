# §1.2 Gate CS 白名单与 `waiters` backing 容量补充规范（独立补充修订 · 提案）

- **状态**：`PROPOSED / 待维护者批准生效`（本文件仅为可审阅的独立规范修订提案，批准前不具规范效力）
- **关联票**：#337 / PR #338（针对维护者复核 comment 的 §3 与 §4.2 门）
- **基础规范**：`z-canonical.md`（r5.4.1，唯一规范入口）；本文件获批生效后作为其 **§1.2 的补充附件**，与 §1.2 原文冲突处以本附件对「`waiters` backing 容量增长」的专门规定为准，其余 §1.2 条款不变
- **冻结纪律**：本提案**不修改** `z-canonical.md`、`INDEX.md`、`MANIFEST.md` 或任何既有 `SHA256SUMS*`；独立文件哈希单列于同目录 `SHA256SUMS-gate-supplement`
- **代码行号基线**：`feature/337-z-wake` @ `340081724a740a44963bf7fe688ee53246f56c38`（`std-ext/src/scheduler.rs`，下文行号均指该文件）

---

## 1. Gate CS 白名单精确口径（补入 §1.2）

在 §1.2「Gate 临界区白名单」的 `Vec` 条目后增补以下 5 款（第 6 款为本附件新增的性能限定）：

1. **`push` 前置证明**：`waiters.push` 仅当在**同一 Gate CS 内已证明 `waiters.len() < waiters.capacity()`，且证明与 `push` 之间未释放 Gate** 时允许。满足该前提的 `push` 不触发 backing 分配。
2. **零分配维护**：`swap_remove`、尾部摘除及 `wait_slot` 原子槽位写仅移动既有元素或写既有 `usize` 字段，零分配、零析构。锁外摘槽允许（指在 Gate CS 内执行的不涉及 State 锁的操作）。
3. **禁止项**：Gate CS 内禁止 `Vec::reserve`、`try_reserve`、`with_capacity`、`shrink_to`/`shrink_to_fit`、`Box`/`Arc` 新分配、`format!`/String 分配，以及任何 Vec backing 或 `Arc` 元素所有权的释放（`drop`）。
4. **两阶段容量增长**：`waiters` backing 容量增长一律走第 2 节两阶段协议（Gate 外准备 + 重取 Gate 重验证 + 解锁后释放旧/未采用 backing）；禁止在 Gate 内做 `reserve` 补救，也禁止 `if let Err` 后降级到锁内扩容。
5. **失败终止语义**：阶段 B 的容量算术溢出或 `try_reserve_exact` 返回 `Err`，必须在**不持有 Gate/State guard 的区间**触发静态字面量 panic（`panic_waiter_reserve_failed()`，`scheduler.rs:2388–2390`），进入既有 L3 `catch_unwind` → `p6_prime_l3_safe`（P6′ 死前交接）→ `resume_unwind` 原 payload 路径；若交接自身二次 panic 或自洽校验失败则 `abort()`。禁止吞掉分配失败继续入表或带病灶 park。
6. **性能限定（与维护者复核意见逐字对齐）**：容量增长安装时 `candidate.append(&mut g.waiters)` 在 Gate CS 内搬移 **O(当前 waiter 数)** 个元素指针（`scheduler.rs:2536`）。**零分配不等于 O(1)，也不等于该临界区无持锁时延成本。** 在未取得维护者性能授权并完成预注册配对实验前，不得将 Scheduler 性能维度上调，也不得宣称该增长路径无退化或 O(1)。

---

## 2. 两阶段协议规范伪码与源码对账

| 阶段 | 规范动作 | 源码位置（@ `3400817`） | 锁状态与不变量保证 |
|---|---|---|---|
| **A1 预检** | LP-3 进 ④ State 锁前判 `slot_of(node).is_none() && len == capacity` ⇒ 不取 State、不生成 `StateStep`，返回 `LoopAction::PrepareCapacity` | `:2714–2717` | 持 Gate、**不取 State 锁**；出持锁块 `g` 立即释放 |
| **A2 调用** | `match action` 的 `PrepareCapacity` 臂在 `g` 已 drop 后调用 `prepare_waiter_spare` 并 `continue 'lp1` 回 LP-1 顶 | `:2764–2770` | 调用点 **0 Gate / 0 State guard**、0 过期 `StateStep` |
| **B1 快照** | 短持 Gate 读 `(len, capacity)`；若 `slot_of(node)` 已有、或 `closed_g`、或 `node.stop`、或 `len < capacity` 直接返回；否则记 `(snap_len, snap_cap)` 后立即释放 Gate | `:2424–2435` | 锁内纯字段读零分配；快照仅用于本次候选目标尺寸，绝不作为最终状态事实 |
| **B2 目标尺寸** | `required = checked(len+1)`（溢出走 B5）；`base_target = max(required, saturating(cap*2), MIN_WAITER_CAPACITY=4)` | `:2438–2444` | 无锁纯算术；`try_reserve_exact` 对真实不可分配尺寸仍会在 B3 返回 `Err` 走 B5 |
| **B3 锁外准备** | 创建空 `candidate` 并 `try_reserve_exact(target)`；函数级断言当前线程 Gate CS 深度为 0；测试面断言 Ok 后 `candidate.capacity() >= target` | `:2374–2384`、`:2468–2481` | **完全不持有 Gate/State guard**；测试面额外支持 `CapacityOverflow` 注入（不耗尽真实内存） |
| **B4 重验证** | 重取 Gate，**重新检查**（不沿用阶段 A 或 B1 观察）：① `slot_of(node)` 已有 → 先 `drop(g)` 再锁外 drop candidate 后 return；② `closed_g`/`stop` → 同前（丢弃 candidate，回 LP-1 按当前角色走退出）；③ `len < capacity`（他人已扩出 spare）→ 同前；④ `candidate.capacity() < len+1`（并发填入导致 candidate 不足）→ 先 `drop(g)` 再锁外 drop candidate 后 `continue` 重进 B1 | `:2498–2530` | 四条分支全部 **先释放 Gate guard，再释放 candidate**；③④ 都在当前最新 Gate 状态下重读 `g.waiters.len()` |
| **B5 安装** | 仅当 ①–④ 全不命中（未入表、未关闸、未停、当前满、`candidate.capacity() >= needed`）时在同一 Gate CS 执行：`candidate.append(&mut g.waiters)` → `std::mem::swap(&mut g.waiters, &mut candidate)` → `drop(g)` → `drop_vec_after_gate_release(shared, candidate)` → return | `:2532–2554` | `candidate` 剩余容量已证 ≥ `len` ⇒ `append` 纯指针搬移零分配；既有元素下标 `0..old_len` 不变 ⇒ `wait_slot` 与 INV-SLOT 天然保持；`swap` 后 `candidate` 为空的旧 backing，在 `drop(g)` 之后才释放 |
| **A3 入表** | 回到 LP-3 后若条件仍满足，在同 Gate CS 内 `debug_assert!(len < capacity)` → `wait_slot.store(len)` → `waiters.push` | `:2739–2743` | 满足第 1 节第 1 款「同一 CS 内证明且不放锁」 |

**锁序与锁外释放保证**：上述全部流程不存在 `Gate` 与 `State` 反向嵌套（B2/B3 在零锁区间，B4 不取 State）；所有被丢弃的候选 Vec、被换出的旧 backing Vec 均在 `drop(g)` 之后释放（由 `cap_drop_probe_ok/fail` 探针与全局分配器 dealloc 计数双重测试钉死）。

---

## 3. 资源与复杂度定量口径（消歧 + 两层账）

### 3.1 峰值内存定义消歧（将含糊的 `registered workers` 精确化）

- **规范术语**：`P_peak` = **峰值并发存活 worker 数**，定义为同一时刻已 `Scheduler::spawn_worker`/`try_spawn_worker` **成功创建且尚未终止**的 OS 驱动线程数（含 Busy 执行回调中、park 中、转换中的全部存活 worker）。
- **与任务容量无关**：`set_capacity` 约束的是**任务注册条数**（`live_registrations`），不约束也不计量 `P_peak`（#87 合同）；`P_peak` 只由宿主实际 `spawn` 且未退出的 worker 决定。因此原文英文 `O(peak concurrent registered workers)` 中的 `registered` 特指「已 spawn 未退出」，**严禁**误读为「任务 `set_capacity` 上限」或「历史累计 spawn 总数」。
- **驻留内存上界**：`waiters` backing capacity 按历史峰值 `C_peak` 保留至 `GateState` drop（不在 Gate 内 shrink），且 `C_peak` 几何增长满足 `C_peak < 2·W_reached` 的常数因子界（由 `max(len+1, 2*cap, 4)` 公式保证），故：
  - `waiters` Vec backing 本身内存上界 = `O(C_peak) = O(P_peak)`（每槽 `size_of::<Arc<WorkerNode>>()`，64 位平台 8 字节/槽，外加分配器块开销）；
  - 单个元素指针生命周期内只引用已存在的 `WorkerNode`（worker 自身持有一份 `Arc`，`waiters`/`timer_owner`/`backup` 合计每 worker 至多 2 份额外强引用），不随累计 `spawn`/`exit` churn 次数增长（由 `T-Z10` churn 测试与 §9.4 #87 合同验证）；
  - 未安装的 `candidate` 只是瞬时临时内存：并发阶段 B 至多让瞬时额外未采用分配达到 `O(同时在阶段 B 准备容量的 worker 数)`（上界不超过 `P_peak`），一旦重取 Gate 重验证或进程返回即释放，不驻留。

### 3.2 `append` 临界区复杂度两层账（瞬时最坏 O(n) + 生命周期摊销 O(1)）

为防止「零分配 = O(1)」或反之「入表都要 O(n)」两种误读，规范分两层记账：

1. **普通入表（无扩容，占绝大多数）**：满足 `len < capacity` 时执行 1 次 `usize` 原子写（`wait_slot`）+ `Vec` 末尾写 1 个指针并 `len += 1`（不动其它元素）⇒ **Gate CS 内严格 O(1) 指针操作**。
2. **容量增长单次安装（罕见事件）**：`candidate.append(&mut g.waiters)` 把 `old_len` 个 `Arc` 槽位从旧 backing 搬到新 backing。虽然每个槽是纯指针移动（非逐元素 `Arc::clone`，不触发原子引用计数 RMW），但操作步数 = `old_len` ⇒ **单次安装的 Gate CS 工作量与持有时间最坏为 `O(old_len)`（即 `O(当前 waiter 数)`）**。本规范明确不将其表述为 O(1)。
3. **生命周期摊销上界（强归纳证明：任意并发交错下每次安装容量至少翻倍）**：
   - **前提 P1（B1 只在满容量时采快照）**：B1 快照块（`scheduler.rs:2427–2435`）在 `slot_of(node).is_some() || closed_g || stop || len < capacity` 任一成立时直接 `return`；走到 `:2434` 记录 `(snap_len, snap_cap)` 时必有 **`snap_len == snap_cap = s`（满容量快照）**。
   - **前提 P2（`s` 必为历史出现过的 `capacity`）**：`s` 读取自当前 `g.waiters.capacity()`；且 `capacity` 单调不减（只在 B5 成功安装时改变、从不 shrink）。因此每个候选者的生成基数 `s` 都属于该 `GateState` **历史 `capacity` 值集合**。
   - **前提 P3（目标尺寸与 `capacity()` 精确等于目标值）**：对 `s = 0` 有 `target = max(1, 0, 4) = 4`；对 `s ≥ 4` 有 `2s ≥ s+1` 且 `2s ≥ 4`，故 `target = max(s+1, 2s, 4) = 2s`（`scheduler.rs:2438–2444`）。`Vec` 只经 `Vec::new()` + `try_reserve_exact(target)` 创建，rust 1.96.0 `alloc/src/raw_vec/mod.rs` 的 `grow_exact` 直接执行 `let cap = len.checked_add(additional)?` 与 `set_ptr_and_cap(ptr, cap)`（不读 `malloc_usable_size`），故 **`candidate.capacity()` 精确等于 `target`**，与底层全局分配器是否多给内存无关。
   - **前提 P4（安装必严格大于当前容量）**：B4 走到安装前已通过 `len < capacity` 检查，故安装瞬间当前 `waiters` 为满容量 `C_k`（`old_len = C_k`）；安装要求 `candidate.capacity() ≥ needed = C_k + 1`，故新容量满足 **`C_{k+1} = candidate.capacity() ≥ C_k + 1 > C_k`**。
   - **强归纳**：令离散倍增格 `L = {4·2^m : m ≥ 0} = {4, 8, 16, …}`。基础步 `k=0`（初始 `C_0 = 0`）：首次进入 B1 的空表必为 `len = cap = 0`（因为 B1 在 `len < cap` 时已 return，而容量为 0 时 `len = 0 = cap`），故首次快照 `s = 0`，由 P3 与 P4 得首次安装容量 `C_1 = 4 ∈ L`。归纳步：假设当前容量 `C_k ∈ L`，对任一参与安装竞争的候选者，由 P1–P3 其 `candidate.capacity() = target` 等于 `4`（当 `s=0`）或 `2s`（当 `s ∈ L`），**两种情形结果都属于同一个离散格 `L`**。又由 P4 安装成功的结果 `C_{k+1}` 必满足 `C_{k+1} > C_k`，而 `L` 中严格大于 `C_k` 的最小元素恰为 `2·C_k`，故必有 **`C_{k+1} ≥ 2·C_k`**（对任意并发线程数与任意交错顺序成立；未安装的 candidate 不安装、不改变 `capacity`）。∎
   - **推论（全生命周期摊销 ≤ 2 次搬移/入表，含任意 churn）**：设第 `j` 次成功安装后 `capacity` 为 `C_j`（第 `j` 次安装本身把 `old_len = C_{j-1}` 个元素搬入新容量，随后 `len = C_{j-1}`、`capacity = C_j`；初始 `C_0 = 0`、`C_1 = 4`）。容量只在成功安装时变化，故第 `j` 次安装刚完成到第 `j+1` 次安装发生之间，`g.waiters` 长度必然从 `C_{j-1}` 到达满容量 `C_j`。由计数恒等式 `len_末 − len_初 = 期间 push 次数 − 期间摘除次数`，该区间内的**普通入表 `push` 次数必 ≥ `C_j − C_{j-1}`**（任意并发 `drop` 摘除再重入的 churn 只会令实际 push 次数更多，绝不减少）；而由归纳结论 `C_{j-1} ≤ C_j / 2`，得该区间普通 push 次数 **`≥ C_j / 2`**。与此同时，该区间末尾的第 `j+1` 次安装恰好搬移 `old_len = C_j` 个指针，因此**每个相邻安装区间内「安装搬移指针数 ÷ 普通入表 push 次数」严格 `≤ C_j / (C_j/2) = 2`**（最后一次安装之后的尾部区间零安装搬移）。⇒ **在任意并发与任意退出/重入 churn 下，生命周期 `waiters` 容量增长带来的 Gate CS 内摊销指针搬移恒 ≤ 2 次/次入表（严格 O(1)）**，而单次安装的瞬时临界区上界仍按第 2 款如实标为 `O(n)`。
   - **提请审计方挑刺点**：以上证明完全依赖 P1（B1 非满即 return）、P2（capacity 单调不减）、P3（`RawVec::grow_exact` 精确设 cap）与 P4（满表 + `len+1` 门）四条源码事实，请重点审查是否有某条路径绕过这四条前提。

### 3.3 为什么用 `append`+`swap` 而不是「锁外 clone 快照再换入」

候选对比必须写明理由与代价，供维护者审：

- 若改为锁外 `g.waiters` 快照 clone（锁内 clone 违反白名单；锁外读 `g.waiters` 又必须取 Gate）：
  - 在锁外逐元素 `Arc::clone` 需要做 **O(n) 次原子强引用计数自增（跨核缓存行 RMW）**，CPU 成本高于 `append` 的非原子指针 memmove；
  - 锁外 clone 得到的快照在重取 Gate 时可能已因并发 `push`/`swap_remove` 过期，必须再次验证并在有变时重做——尾部并发摘除还会改变元素下标，破坏 `wait_slot`/INV-SLOT 而需额外下标修复。
- 现方案 `append`+`swap` 只在锁内做**所有权指针转移**（不改 `Arc` 引用计数、不改元素顺序、零 clone、零分配），代价即第 3.2 节第 2/3 款明确披露的「仅扩容时刻单次 `O(n)` 指针搬移、全生命周期摊销 `O(1)`」。该取舍是显式选择，非无意识遗漏。

---

## 4. 不变量与测试映射（提案配套证据现状）

以下测试已在 PR #338 `3400817` 实现并在主 CI / macOS 实跑通过（测试设施不改变上述规范合同）：

- 白名单零分配窗口实测：`z_cap_1`（首 waiter）至 `z_cap_7` 的 Gate CS 全局分配/释放探针窗口全部断言 `Δalloc == 0 && Δdealloc == 0`，并有探针灵敏度自证（主动注入锁内分配必被计数器检出）与跨测试 Scheduler tag 隔离。
- 阶段 A/B 竞争与重验证：`z_cap_3`（多候选竞争：一人安装、他人重验证走完整 retry）、`z_cap_4`（准备期并发 stop/close 身份变化重验证）、`z_cap_9`（阶段 B 守卫布尔分支真值表覆盖）。
- 锁外释放与 INV-SLOT：`z_cap_5`（drop probe 验证旧/未采用 backing 均在 Gate 锁外释放）、`z_cap_2`/`z_cap_6`（多轮增长下 `wait_slot`/顺序/INV-SLOT 与容量不变量）。
- 失败路径：`z_cap_7`（注入真实 `try_reserve_exact` `CapacityOverflow` Err → L3 P6′ 死前交接 + `WorkerHandle::join` 原 payload 逐字重抛 + 无槽位残留）。
- 测试夹具说明：`SettleGate` 测试停靠 Mutex 的 `OnceBox` 首锁装载已在 `ZTestInfra` 构造期预热（见 `3400817`），确保探针窗口内测到的只有生产协议路径分配。

---

## 5. 明确不在本补充范围内的事项

- 不改公开 API 签名、不改 `set_capacity`/cancel 任务语义、不引入 worker 上限、不引入新依赖；
- 不改 `z-canonical.md` 正文与任何历史 SUMS；生效路径为维护者批准本文件后将其状态改为 `APPROVED`（或以同哈希批准备注确认），再作为 §1.2 独立补充附件挂接；
- 不解锁性能采数（仍 `BLOCKED-BY-AUTH`），不声称性能分数提升。
