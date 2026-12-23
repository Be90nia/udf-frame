# #52 / #109 合同逐条审阅对照与基准澄清（供维护者逐条审）

- **状态**：`PROPOSED / 供维护者逐条合同审阅`（本文件只提供审阅对照，不修改 GitHub issue 正文、不修改 rustdoc、不改 `z-canonical.md`）
- **关联票**：#337 / PR #338（对应维护者 03:30Z 复核 §4.1 门「#52/#109 对 cancel、通知与 Scheduler wake 合同的 rustdoc 差异，必须逐条完成合同审阅」）
- **代码与 rustdoc 行号基线**：`feature/337-z-wake` @ `340081724a740a44963bf7fe688ee53246f56c38`（`std-ext/src/scheduler.rs`，下文简称 `scheduler.rs`）

---

## 1. 审阅基准声明（避免拿已作废草案误判现行 rustdoc）

### 1.1 唯一审阅基准（三者并用）

1. **现行设计正典**：`docs/audit/design/337-wake-protocol/z-canonical.md`（r5.4.1）**第 9 章**（§9.1 修订 1-1 / 1-2 / 1-4、§9.2 修订 2-1 与账本独立性硬约束、§9.3 rustdoc 义务清单 3-1..3-7、§9.4 #87 边界）与 **§7.7**（L1/L2/L3 panic 合同）；
2. **外部历史合同原文**：GitHub issue **#52**（CLOSED）正文的 `Proposed design` 与 **#109**（CLOSED）正文的 `Required design` / `Non-goals`（原始承诺，本次需维护者明确批准窄修订或确认保持的部分）；
3. **PR #338 的 rustdoc 实际文本**：`scheduler.rs` 模块头（`:12–72` 与 `:109–127` 等段）及公开方法 rustdoc（下文逐处列精确行号）。

### 1.2 明确不得作为活性审阅依据的文件与作废条款（防误审清单）

`INDEX.md` 已把 `z-r52-contract-amendment.md`、`z-r52-prereg-supplement.md` 等 r5.2–r5.4.1 增量文件全部标为 **SUPERSEDED**（合并去向为 `z-canonical.md`）。若拿这些历史草案去逐字比对 PR #338 rustdoc，会在以下 **3 处** 得出错误冲突结论：

| 历史草案旧表述（已作废） | 出处 | 现行 canonical 的取代条款（已核实） | PR #338 rustdoc 状态 |
|---|---|---|---|
| **「堆空哨兵节拍 = `BACKUP_ARM_CAP`（常量，默认值 ⧗FP-R52-1）」** | `z-r52-contract-amendment.md` §1 修订 1-3 | **已废除**：`z-canonical.md:1297` 明写「**不含任何空堆周期常量或墙钟上界公式**」；`:1378` 与 §3 R2（`:222`）规定「空堆无限 `park()`，不周期醒检」 | 模块头（`:47–49`）明确写「空堆观察者无限 `park()`，不做周期轮询（R2）」，**正确** |
| **「overshoot 上界 = `B_obs` / `B_duo` 墙钟公式」** | `z-r52-contract-amendment.md` 修订 1-2 / 1-3 | **已删除**：`z-canonical.md:1388` 明写「**原 B_duo 墙钟公式与空堆周期常量条目删除**」；§9.1 修订 1-2（`:1278`）改为「四句式 + `observed_wall_clock_overshoot` 实测 SLO，不承诺墙钟上界」 | 模块头四句式（`:54–63`）逐字采用 §9.1 修订 1-2 现行口径，**正确** |
| **孤立的「Timer Owner（恒武装）」**（省略「或处于有界转换 / 忙态」） | 旧草案简写 | canonical §9.1 修订 1-2 正文（`:1278`）写的是「Timer Owner（主观察者，**恒武装或处于有界转换**）」，且 §1.1/O3 规定 owner 执行 callback 时 `owner_armed=false`（Busy 非武装） | 模块头（`:29–31`）写明「`owner_armed=true` 时为武装观察者；`owner_armed=false` 表示执行 callback 的 Busy 态」，**正确且更精确** |

**审阅结论**：PR #338 的 rustdoc 以 **canonical 第 9 章现行文本** 为准是自洽的；请维护者审 `#52/#109` 合同时直接按本文件第 2–4 节对 canonical §9 与 issue 原文逐项核，无需再比对已 `SUPERSEDED` 的 r5.2 草案。

---

## 2. Issue #52 原票条款逐条对照

#52 原始承诺（原文 `Proposed design` 英文原句）与当前实现对比如下：

| #52 原票承诺（原文） | PR #338 实现与 rustdoc | 源码位置 | 变化性质与维护者审点 |
|---|---|---|---|
| **「Preserve O(1) cancellation and avoid O(n) work on every cancel」** | cancel 仍为 **O(1)（与任务数无关）**：CAS（锁外）+ `cancel_epoch.fetch_add`（锁外）+ Gate CS `generation++` 与 ≤2 定向 `unpark`；不扫堆、不重建、不遍历 `waiters`、Gate 内零分配。rustdoc（`:1527–1530`）已明示 **非 lock-free / 非 zero-lock**。 | `cancel_inner` `:1547–1555`；`notify_four_sites` `:1926–1940`；`cancel` rustdoc `:1517–1532` | **需批准窄修订（唯一实质变更）**：由 lock-free / zero-lock 改为「O(1) 堆工作量 + 有界 Gate mutex 同步（1 次 mutex + ≤2 次 unpark）」。符合 canonical §9.1 修订 1-1（D-Z2 窄修订），**不是 O(n) 退化成扫堆** |
| **「Track cancelled-but-still-enqueued entries (weak scheduler reference / non-cyclic accounting)」** | 以锁外 `cancel_epoch` 单调代数与 `scanned_epoch` 差值记账（无循环引用，符合非环记账），配合 `State` 内堆内实况扫描重算真实墓碑数 | `cancel_inner` `:1552`；`reclaim_cancelled` 扫描触发 | **保持**（#109 epoch 机制原样） |
| **「When the tombstone count crosses both an absolute floor and a ratio threshold, compact the heap under the state lock by retaining only PENDING entries and rebuilding the heap」** | 双阈值保留且常量精确为 `TOMBSTONE_FLOOR = 16`、`TOMBSTONE_RATIO = 4`：先判锁内快照 `cancel_epoch - scanned_epoch >= 16` 扫描，再判真实墓碑 `resident >= 16` 且 `resident * 4 >= heap.len()` 才重建；在 State 锁内 `mem::take` 出旧堆、逐个元素分桶到 `kept`/`removed` 后 `BinaryHeap::from(kept)` 装回（`old` 被消费后为空壳 backing），解锁后才 `drop(removed)`。 | 常量 `:273`、`:277`；`reclaim_cancelled` `:1317–1396`（触发 `:1343`、`:1361`，重建 `:1364–1375`，锁外析构 `:1386–1389`） | **保持**（内部阈值不可配，符合原票「start with conservative internal threshold」） |
| **「If cancellation removes the current earliest deadline, wake the worker so it can recalculate its park deadline and discard/prune the tombstone promptly」** | Z 每次 `cancel` CAS 赢家都做 Gate `generation++` 并 unpark `timer_owner` 与 `backup`（**不限于被取消任务恰为当前最早 deadline 时才发**）；有 deadline 时 worker 醒后回 LP-1 重算锚。 | `:1553–1554`、`:1926–1940`；模块头 `:47–53` | **需知悉的超集披露**：通知触发比 #52 的「最早 deadline 被取消才醒」**更宽**（每次成功取消均双站点通知）。这是 Z 协议为覆盖 owner/backup 双观察者而采用的四站点统一规则（canonical §9.1 修订 1-1 同构口径），保证「取消移走最早 deadline」必被覆盖且更保守。唤醒量上界仍 ≤2 定向 unpark |
| **「Ensure task callbacks and captured-value destructors are not invoked while holding the heap mutex; move removed entries out and drop them after unlocking」** | 回收：移出条目存入局部 `removed`，释放 State 锁后于 `:1389` `drop(removed)`；堆顶锚跳墓碑：单锁 CS 每次 pop 一个墓碑到局部 `Option<Entry>` 后立即放 State 锁，再在 `:1259` `drop(entry)`（不建临时 Vec、零额外分配）。 | `reclaim_cancelled` `:1386–1389`；`prune_top_tombstones` `:1244–1263` | **保持**（锁内零用户析构；Gate CS 内亦零用户析构——`LoopAction::PruneOne` 也在双锁释放后的 `:2775` drop） |
| **「Keep tick, periodic re-arm, close, and cancellation linearization semantics unchanged. A cancelled task that has already crossed the documented check/execute window may still run once」** | 取消线性化点仍是 `TaskCell.state` 上的 CAS（`:1547` / `:1562`）；周期重臂与超载退化规则未改；`tick` 内核语义未改；`close` 的外部效果（幂等、清 pending、不 join 不等在途回调、G29-D3）保持，内部广播实现改 P5′ Gate 先行。 | `cancel_inner` `:1547`；`close` rustdoc `:1265–1276`；实现 P5′ | **外部线性化与执行语义保持**；`close` 内部锁序实现已按 canonical 更新并在 rustdoc 披露 |

**#52 需要维护者明确批准的两点汇总**：(a) cancel 由 lock-free 变为 1 次 Gate mutex 同步（canonical §9.1 修订 1-1）；(b) 成功取消的唤醒触发由「最早 deadline 取消才唤醒」扩为「每次取消均通知 owner/backup ≤2 定向 unpark」的超集口径（canonical §9.1 修订 1-1 的四站点同构通知）。其余 #52 承诺逐字保持。

---

## 3. Issue #109 原票 5 条 Required design + 2 条 Non-goals 逐条对照

| #109 原票要求（原文要点） | PR #338 实现与 rustdoc | 源码位置 | 判定 |
|---|---|---|---|
| **1. 「Couple counter reconciliation to the exact set of entries removed from the heap; do not unconditionally overwrite increments…」** | 不以重建后 `tombstones = 0` 覆写账本，使用 `cancel_epoch`（取消侧递增）与 `scanned_epoch`（扫描侧记录）差值核算 | `cancel_inner` `:1552`；`HeapState.scanned_epoch` / `reclaim_cancelled` | **保持** |
| **2. 「Prefer an exact delta/epoch scheme or a lock-coupled accounting protocol that preserves cancellations arriving during the scan and during out-of-lock destructor execution」** | epoch delta 方案原样保留；扫描期间到达的并发取消只增 `cancel_epoch`，不被 `scanned_epoch` 更新吞掉；锁外析构期间的取消同样保留在 `cancel_epoch - scanned_epoch` 差值内 | 同上 | **保持** |
| **3. 「Keep task callbacks and captured-value destructors outside the heap mutex」** | `removed` 与堆顶墓碑 `entry` 全部在 State 锁释放后析构（`:1259`、`:1389`、`:2775`） | 同第 2 节第 5 行 | **保持** |
| **4. 「Preserve O(1) cancellation and avoid turning every cancel into an O(n) heap operation」** | 取消侧 O(1)（CAS + epoch++ + Gate ×1 + ≤2 unpark），**从不执行堆扫描/重建**（reclaim 只在 worker loop 与 `tick` 内执行） | `:1547–1555` | **保持 O(1) 堆复杂度**；锁面按 §9.2 修订 2-1 增加 Gate 而不取 State |
| **5. 「Keep #52's threshold policy and the public `next_deadline` distinction unless new evidence requires changing them」** | `next_deadline` 公共面零改动，仍是 `lock(state)` 后 `s.heap.peek().map(|Reverse(e)| e.deadline)`（**含墓碑，答「堆顶是什么」**）；内部 `next_pending_deadline` 跳墓碑；阈值 `16 / 4` 不变 | `next_deadline` `:1218–1221`；`next_pending_deadline` `:1228–1238`；`next_deadline` rustdoc `:1212–1217` | **逐字保持** |
| **Non-goal 1：不在堆锁内调用用户回调或捕获物析构** | 全部满足（见第 3 项） | 同上 | **保持** |
| **Non-goal 2：不削弱取消 CAS 线性化点** | CAS 仍在锁外第一步执行（`shared.retire` / `compare_exchange`），Gate 通知发生在 **CAS 赢之后**，不影响线性化先后关系 | `:1547`（CAS 在 `:1554` Gate 通知之前） | **保持** |

**#109 唯一锁面补充（canonical §9.2 修订 2-1）**：「#109 锁外取消」的含义由「完全不取任何调度锁（zero-lock）」精确化为 **「不取 State 堆锁；CAS、epoch 递增、额度释放仍在 Gate/State 之外完成」**。账本独立性硬约束保持：`reclaim` 只读 `cancel_epoch - scanned_epoch`，绝不读 Gate `generation`（有 `M-ZC-d` 变异测试专门杀「Gate 内 `gen++` 吞并 `epoch++`」）。

---

## 4. PR #338 公开 rustdoc 变更 ↔ canonical §9.3 义务清单对账

下表把 PR 相对 `origin/main` 改动的公开 rustdoc 段落逐处映射到 canonical §9.3（行号均为 @ `3400817`）：

| canonical §9.3 义务项 | PR #338 rustdoc 落点 | 实现落点 | 一致性与待确认说明 |
|---|---|---|---|
| **3-1 模块头**：角色分离 + 四句式合同 + W 模型 + 空堆无限 park + 四站点 ≤2 unpark；无空堆周期常量/墙钟上界公式 | 模块头 `scheduler.rs:27–72`（观察者集合 `:29`、循环顶分派序 `:33`、H1–H5 `:40`、空堆与四站点 `:47`、四句式合同 `:54`、W 模型 `:64`、冗余醒披露 `:70`） | LP-1..LP-3、H1–H5、`notify_four_sites` `:1926–1940` | **一致**：含四句式、W-obs/W-duo、劳动力可用性披露、D1 每 episode ≤1 冗余醒；零 `BACKUP_ARM_CAP`、零墙钟硬界 |
| **3-2 循环描述**：三臂 park + 循环顶分派序 | 模块头 `:29–45`（观察者集合与 LP-1 分派序、H1–H5 臂）与 `spawn_worker` rustdoc `:1420–1423` | `worker_loop` / `run_one_loop_step` | **一致**：loop-step 状态机更新 |
| **3-3 `WorkerHandle::drop`**：定向唤醒 + backup 移除即席重选（E3）披露 | `impl Drop for WorkerHandle` doc `:1641–1658`（P4′ 核心句 `:1645–1649`，`stop` 字段 doc `:1613–1614` 同步） | `stop_worker_node` `:1944–1955`（Gate 内置位、摘槽、`reconcile_backup` E3、`unpark_node`） | **逐句一致**：披露 P4′ 信标在 Gate CS 置位、O(1) 摘槽、target 为 backup 时同 CS E3 重选并 unpark、定向 `unpark ×1`、无关 worker 不唤醒、在途 callback 不中断 |
| **3-4 `close` 文档**：Gate 广播含 backup 清账；不 join/不等在途回调逐字保持 | `Scheduler::close` rustdoc `:1265–1276` | P5′ 实现 | **一致**：保留「close 返回即完成，不等待在途回调」「G29-D3」「不追踪已出堆条目」，新增 P5′ Gate 段与「释放 Gate 后再取 State」锁序句；另说明「回调内重入合法（幂等）」 |
| **3-5 锚语义句**：观察者集合句（跳墓碑、超时目标、四句式②③） | 模块头 `:29–31`（观察者集合）、`:47–63`（空堆与四站点 + 四句式①②③④）与 `:152–153` 惰性墓碑段（内部锚跳墓碑） | `next_pending_deadline` `:1228–1238` 与 `prune_top_tombstones` `:1244–1263` | **一致**；同时公共 `next_deadline` rustdoc（`:1212–1217`）保留与内部口径的刻意差异 |
| **3-6 懒降级披露**：每 episode ≤1 冗余醒 | 模块头 `:70–72`（冗余醒披露段） | D1 懒降级 `reconcile_backup` `:1962–1964`（不清醒旧 backup） | **一致**（修订 1-4 同文） |
| **3-7 `worker_loop` / `panic_count` panic 合同**：区分 L1/L2/L3 与不重叠边界、P6′ 死前交接、披露 `p6_prime_l3_safe` 失败 `abort()` | 模块头 `:109–127`（三层 catch 边界段，L2 在 `:112`、L3 在 `:115–127`）与 `Scheduler::panic_count` rustdoc `:1404–1410` | L1 `fire` catch、L2 `catch_unwind` `:2788–2792`、L3 外层 loop-step catch 与 `p6_prime_l3_safe` | **一致，需向维护者点明一处文字演进**：§9.3 表 3-7 内「声明 **L3 未实现前** loop-step panic 裸 unwind 现状」是义务清单书写时（r5.4.1 设计定稿早于本 PR 实现）的**过渡态措辞**。本 PR 已把 L3 实现落地，故 rustdoc 写的是**最终实现态**（L3 先 `p6_prime_l3_safe` 死前交接、再 `resume_unwind` 原 payload 不计 `panic_count`，失败才 `abort()`），并与「L2 只包 `fire` 且消费 panic 不 rethrow、层间零重叠」严格对应。请确认接受此「过渡态描述 → 实现态描述」的自然替换 |
| **`spawn_worker` 与 `WorkerHandle` 模块配对句**（补充对账） | `spawn_worker` rustdoc `:1420–1439`（Z Owner+Backup 描述 `:1420`、「禁止虚拟钟 + 真实 park worker 组合」`:1430` 替换旧「禁止虚拟钟 + Condvar worker 组合」） | Z `park`/`park_timeout` 实现 | 将旧文档里的 `condvar` 实现细节更新为平台无关的「真实 park worker」，契约含义不变 |
| **`TaskHandle::cancel` rustdoc**（映射 §9.1 修订 1-1 与 §9.2 修订 2-1） | `TaskHandle::cancel` rustdoc `:1517–1532`（Z 同步合同段 `:1527–1530`） | `cancel_inner` `:1547–1555` | 明写「O(1) 提交 + 有界 Wake Gate 同步（不取 State 锁、不扫堆、无分配，非 lock-free / 非 zero-lock）」，与 §9.1/§9.2 草案同口径 |

---

## 5. 需要维护者在本轮合同审阅中拍板的清单（最小决策项）

1. **批准 #52/#109 锁面窄修订**：`cancel` 由 lock-free / zero-lock 改为「不取 State 锁 + 1 次 Wake Gate mutex（CS 内仅 `generation++` 与 ≤2 定向 unpark）+ 锁外 CAS/epoch」（canonical §9.1 修订 1-1、§9.2 修订 2-1）。本文件第 2–3 节已证明其余 O(1) 堆复杂度、析构锁外、账本独立性、CAS 线性化点与 `next_deadline` 公共口径全部保持。
2. **批准 §2 第 4 行的唤醒超集披露**：每次成功取消均触发 owner/backup 通知（而不仅限于最早 deadline 被取消时），维持 canonical §9.1 修订 1-1 的四站点同构规则与「≤2 定向 unpark」上界。
3. **批准 §4 表 3-7 行的过渡态→实现态表述**：L3 已实现，rustdoc 以最终实现合同为准（不含「L3 未实现前裸 unwind」过渡句）。
4. 以上合同点若需修改 rustdoc 措辞，由 PM 在 PR #338 按批注精确修订；获批前不改动 GitHub issue #52/#109 已关闭正文（维持历史原貌，合同修订记录留在 PR 与本审阅文件中）。
