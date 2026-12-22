# Z r5.4 修订 4/4：self-exclusion 三身份证明与 A–D 落点汇总（裁决 7943474573 §4.A/C/D 兑付）

**票**：#337 · 候选 Z r5.4 修订 · 纯设计文档 · 零产品码 / 零采数 / 零 benchmark / #52 与 #109 冻结正文不动
**裁决锚**：comment 7943474573 §4.A（「必须核对 self-exclusion……给出 owner、backup、plain worker 三种身份下的逐路径证明，不能只写『RUNNING 线程 unpark 冗余』」）+ §4.C/§4.D 口径 + PM 承诺 7943505479 §4。
**现码锚**：`std-ext/src/scheduler.rs` 与 `std-ext/src/lib.rs` @ `05ab7e5`（`git diff aedab60 05ab7e5 -- std-ext/src/scheduler.rs` 实测 0 字节；下文全部行号均按 05ab7e5 工作树逐行实拍）。
**口径纪律**：本稿不重复书写两件被废禁语字面与空堆已废周期哨兵常量名（字面检索式与删除清单分别见修订稿 1/4 §1.3、r5.3 修订稿 1/5 §1.4）⇒ 本稿对上述字符串全文零命中（grep 实测）。

---

## §4.1 结论与 self-exclusion 的精确边界

**一句话结论**：在 Z 的 LOOP 结构与下述两条承重实现义务成立的前提下，**owner、backup、plain worker 三身份的 self-exclusion 全部成立，站点 4 通知义务无需修正**——任何身份下都不存在「rearm 后不回循环重检、仍按未兑付旧臂入睡且因 self-exclusion 吞掉唯一唤醒而丢失」的路径。

**承重实现义务（非静默假设；均为既有设计明文与既有 mutation 测试钉死项）**：
- **义务 R1（禁跨回调沿用旧锚）**：callback/`run_callback` 返回后**禁止**直接携带回调前的 `d`/`d_b` 进入 park；必须回 LOOP 顶分派（LP-1），并在到达任何 park 前经过一次晚于本次提交的 State 重读（owner：P2′④+⑥′ 同 CS；plain：④ 重检或 fresh publish ④；backup：P2b④ 或 H1→H2 新鲜读+H3 复核）。对应测试钉 = M-Z8b-b（任命→直接 park 必红）、M-ZC-b（携带复用跳 H2 必红）、r5.4 M-ZC-g（timeout discharge 后跳过重检必红）。
- **义务 R2（死前必交接）**：L2 tick 驱动段 catch 与 L3 loop-step catch 命中后，必须先执行 `P6′①–④`（含 owner 继任 pop / backup 的 E3 重选 / 清账并 unpark 承接者）再 `return` / `resume_unwind`。对应测试钉 = T-Z8b、M-Z8b-c（L2 catch 出口去交接必红）。

**self-exclusion 的精确定义（只豁免什么、绝不豁免什么）**：
1. **豁免面**：仅限**四站点 producer Gate CS 内的目标 unpark**（register push :708 后 / Every 重臂 push :818 后 / cancel 赢家 CAS+:1125 后 / reclaim>0 :976 后），筛选规则 = 目标槽位 worker id 不等于 producer 自身 `w.id`。实现形态（文档层建议）：producer 线程本地持有 `self_worker_id: Option<WorkerId>`（外部线程为 `None`，worker 线程闭包自带 `Some(w.id)`），Gate CS 内跳过 `Some(target_id) == self_worker_id` 的那一路 `unpark`——O(1) `Option<WorkerId>` 比较，零 OS tid 查询、零 TLS 分配。worker 侧若统一用 `self_worker_id` 判定，重入 register/cancel 也自动被同一证明覆盖（§4.5）。
2. **绝不豁免面（承重边界）**：
   - **不豁免 `generation++`**：站点 Gate CS 内 `generation += 1` 无条件执行（M-R53-1）。self-exclusion 只少打一次冗余 `unpark(self)`，不减少代数推进。
   - **不豁免身份移交/交接 unpark**：E3 提升新 backup 时的 `unpark(C)`、P6′②/D2/P3′④ 交接 pop 出继任者 `v` 时的 `v.unpark()`、P2′④ 任命 `v.pending_role=OWNER` 时的 `v.unpark()` 全部照旧——这些是「身份变更 CS 对承接者的唤醒」，不是 producer 站点对 RUNNING 观察者的冗余唤醒，**绝不适用 self-exclusion**。被选中接管者正是靠这一路 unpark（加上其首入口 ④）即时进入 LOOP。
   - **不豁免 stop 定向 unpark 与 close 广播**：stop 定向 ×1（P4′④）非 producer 额度，照旧对本 worker 发 unpark（本 worker 停信标路径自身带 unpark，见 C6）；close 广播（P5′④）独立记账、无 self-exclusion。

**正确性判据（替代「RUNNING 线程 unpark 冗余」一语带过的实质论证）**：一个 producer P 在站点 CS 跳过对自身的 `unpark` 不丢事件，当且仅当 P 自身不需要这枚 token 来发现自己的提交 S。分两种情形，互斥穷尽：
- **P 还会再 park**：则义务 R1 保证 P 在下次 park 前执行了晚于 S 的 State 快照 R。由于 S 与 R 都在同一 State mutex 保护下且程序序 `S ≺ R`，R 的 release/acquire 全序快照**必含 S 的效果**（若 S 推入的条目随后被并发 cancel 墓碑化，则该 deadline 已失效无须守；若被并发更早锚取代，R 读到的是更新且同样安全的锚）。self token 对 P 的唯一潜在用途是「打断基于 S 之前快照建立的睡眠臂」，而 P 从 callback 返回后**没有任何基于 S 之前快照的存活睡眠臂**（见 §4.3 各身份旧臂状态核查）⇒ token 对 P 自身是纯冗余。同时站点 `gen++` 已无条件执行：对其他观察者（以及 self 若随后进入 H1–H5）按 r5.3 §2.2 单调性二支闭合——站点 CS 先于 H3 ⇒ 若 H1 已读得新 gen 则 H2 视图随 mutex 全序含该提交，若 H3 见 `generation≠g0` 则弃臂回 H1/H2 重采（OK-R）；站点 CS 后于 H3 ⇒ 站点对**非 self** 槽位的 unpark 必达（OK-T），而对 self 槽位未发的 unpark 由前句「self 下次 park 前的 State 读晚于自提交」独立兜住。故他人观察者不依赖 self token，self 也不依赖自己的旧臂 token。
- **P 不再 park（退出/终止/持续不 park）**：则 P 自身永不消费任何臂，self token 无消费者。其名下观察职责由退出前 Gate CS 内的 P6′ 移交（并 unpark 非 self 承接者）或 P5′ close 清堆/广播（义务消灭 X）处置，或落入 C-10 明文无 worker 态（§4.4 逐路径表）。

---

## §4.2 LOOP 参与点枚举与现码行号锚（@05ab7e5 实拍）

### §4.2.1 现码控制流骨架（std-ext/src/scheduler.rs）

- **worker 主循环 `worker_loop`**（:1246–:1342，`loop` 头 = **:1247**）：
  1. `worker_passes` 自增 :1248；
  2. `stop.load(SeqCst)` 检查 :1249 ⇒ 为真 `return` :1252（线程退出，不回后续步骤）；
  3. `is_closed()` 检查 :1254 ⇒ 为真 `return` :1256（线程退出）；
  4. `reclaim_cancelled()` :1259（State 锁 :932、cancel_epoch 快照 :934、阈值判定 :937、reclaimed>0 通知 :976）；
  5. `next_pending_deadline()` :1262（函数 :853–:871，末次 State 锁 :870 与堆顶 peek :871）+ `clock.now_instant()` :1263；
  6. `match park_until` :1264 三支：
     - 到期臂 `Some(d) if d <= now` :1265 → **L2** `catch_unwind(AssertUnwindSafe(|| sched.tick()))` :1270：`Ok` ⇒ 回 `loop` :1247；`Err` ⇒ `panics++` :1271 → **`return` :1274**（现码直接退出线程；Z 增量 = 在 return 前插入 P6′①–④ 交接，计数与退出形态不变）。
     - 定时臂 `Some(d)` :1277 → State 锁 :1287 内复检 `stop`/`closed`（真则 `return` :1289）+ 更早 deadline 双检 `continue`（:1294–:1296）+ 墓碑双检 `continue`（:1311）→ `wait_timeout` :1320 → 醒后回 `loop` :1247。
     - 空堆臂 `None` → State 锁 :1326 + 复检 `return` :1328 / 非空 `continue` :1333 → `wait` :1338 → 醒后回 `loop` :1247。
- **回调/点火子循环 `tick`**（:730–:751）：`reclaim_cancelled()` :733 → `loop` :735 → 每轮重读 `now` :737 → State 锁 `peek`/`pop` :739–:742（非到期 `_ => return fired` :744）→ 出锁调 `self.fire(entry, now)` :747。**`tick` 循环体内零 park、零 condvar 等待**：它要么锁内 pop 下一个到期条目继续 fire，要么在堆顶未到期时 `return fired` :744 交还主循环。
- **单条目 `fire`**（:755 起，尾返 :835）：
  - 预检 `state != PENDING`（惰性墓碑）⇒ 静默 `return false`（:757–:759）。
  - `Once` 分支 callback `catch_unwind` :770（Err ⇒ panics++ :771、retire DONE，无重臂）。
  - `Every` 分支（:789）：
    - callback `catch_unwind` :790 **Err** ⇒ `panics++` :792 → `retire(DONE)` :794 → warn 埋点 :795 ⇒ **不进入重臂分支，绝不 push**（用户回调 panic 后没有新 deadline 被本路径发布）。
    - callback **Ok**（:796 起）→ `now` :799（**在 push 前**）→ `rearm_deadline` :800（函数 :1068–:1077）→ State 锁 `lock` :811 → 复核 `s.closed || state != PENDING` :812：成立 ⇒ `drop(s)` :813 + `retire(DONE)` :816（**不 push**）；不成立 ⇒ **`s.heap.push` :818–:822** + `drop(s)` :823。
  - push 之后至 `fire` 返回的全部剩余语句：注释 :824–:825、`#[cfg(feature="log-embed")] if overloaded` 的 warn `embed_event!` :827–:828、收尾 `}`、debug `embed_event!` :834、`true` 返回 :835。

### §4.2.2 push :818 后窗口的可 panic 性核查（逐行实证）

`drop(s)` :823 与 `return true` :835 之间不含锁获取、不含堆操作、不含用户闭包直接调用、不含算术溢出点（`overloaded` 已在 :804–:807 于 push 前算好）。仅有的代码发射 = `embed_event!`（:828/:834）。查 `std-ext/src/lib.rs`：宏 `embed_event!`（:143–:159）展开为 `$crate::emit_embedded_event(|| { tracing::event!(...) })`；`emit_embedded_event` 内 `std::panic::catch_unwind(std::panic::AssertUnwindSafe(emit))` 位于 **lib.rs:98**，命中 Err 只递增 `EMBEDDED_EVENT_PANIC_COUNT`（:99–:103）后返回（:106）。⇒ **宿主 subscriber panic 被封装在 `emit_embedded_event` 内部，不可能 unwind 越过 push :818 后的尾段**。（`heap.push` :818 自身若 OOM，Rust 标准分配器默认走 abort 进程终止而非可捕获 unwind——进程消亡则无任何存活观察者/线程合同可违背；`rearm_deadline` 的 `checked_add().expect` :1075 也在 :800 执行、先于 push。）

### §4.2.3 Z 协议 LOOP 参与点（循环顶分派与四角色路径）

以 r5.2 §R5.2.0.3（P2′/P2b/P3′/P4′/P6′）与 r5.3 修订稿 2/5（H1–H5）+ r5.4 修订稿 2/4（三相）为准，LOOP 参与点枚举如下（每条进 park 的边都在进 park 前列出其 State 重读点）：

| 编号 | LOOP 参与点 | 入口条件 / 动作 | 到下一次 park 前的 State 重读与代际闸 |
|---|---|---|---|
| **LP-1** | **循环顶总入口分派** | `run_callback` 正常返回后唯一归口（P2′④ 与 P2b④ 明文 `→ 回循环顶`；状态机 §2.3 `RUNNING → 回循环顶 / 回 idle 协议（禁沿用旧锚）`）。优先级：`stop/closed` → P6′ EXIT（不 park）；`timer_owner==self` → LP-2；`backup==Some(self)` → LP-4；`wait_slot.is_some()`（已在表）→ `④ 重检后按 ⑥′/⑥″/⑧ 重决`（并入 LP-2/LP-3）；其余 → pending_role / fresh publish（LP-3） | 所有非 EXIT 分支都汇入 LP-2 / LP-3 / LP-4 的 ④ 或 H2；**无 LP-1→park 直达边** |
| **LP-2** | **owner 路径（P2′/P3′）** | ④ `State CS（Gate⊃S）`：`top_ready` ⇒ claim +（`waiters≠∅` 则同 CS 交接 pop `v`、设 `timer_owner=v`、`v.unpark()`）→ `run_callback` → **回 LP-1**；否则读 `d = next_pending_deadline`（跳墓碑）→ ⑥′ `owner_armed=true` 同 CS 定稿臂（D1 懒降级旧 backup）→ ⑧ | ④ State CS 读（在自 push 之后）；owner 进入 callback 前已 `owner_armed=false`（O3/E2），无跨回调存活的 owner 臂 |
| **LP-3** | **plain / 自任 owner 入口（P2′ fresh publish）** | ① Gate ② closed/stop 检查 ③ `timer_owner.is_none()` ⇒ `timer_owner=Some(self)` ④ State CS 检查 `top_ready` / 读 `d` ⑥″ 若 `owner≠self` 且 `owner_armed==false ∧ backup.is_none()` ⇒ E1 `backup=Some(self)`（入选则走初选快径 H2–H5）→ ⑥′/⑥″/⑦ 解锁 → ⑧ | ④ State CS（或 E1 快径随后的 H2 State CS）；plain 若最终走 `park()` 则**不持有观察臂**（覆盖归 INV-BACKUP-COVER） |
| **LP-4** | **backup 路径（P2b / H1–H5）** | P2b④ `State CS`：`top_ready` ⇒ 同 CS `backup=None` + E3 重选 C（并 unpark C）+ claim → `run_callback`（w 以普通 worker 身份执行）→ **回 LP-1**；非 ready ⇒ 回 H1 重臂（或 r5.4 H0 前置 `phase∈{none,discharged}` 达 H1） | H1（Gate 读 `g0`）→ **H2（State 读 `d_b`）** → **H3（Gate 复核 `gen==g0 ∧ backup==Some(self)`）** → H5；H3 失败 ⇒ 弃 d_b 回 H1 |
| **LP-5** | **EXIT 出口（P6′）** | 入口三因：stop / closed / L2-L3 panic handler。Gate CS：② `timer_owner==Some(self)` ⇒ P6′② pop 继任 `v`（v 原 backup ⇒ D2 `timer_owner=v, backup=None`；置 `v.unpark()`）或表空 `timer_owner=None`；③/②后 `backup==self` 或槽位清理 ⇒ P6′③ `backup=None`+E3（余表非空且 owner busy ⇒ 提升 C 并 unpark C）/摘槽；`role=Exited`；解锁 → 线程终止（return 或 resume_unwind） | **不再 park**；承接者 `v`/`C`（均 ≠ self）已被同 CS unpark，且承接者首入口必经 ④ State 重检（H-Z-r53：「任命→直接 park」禁止） |

---

## §4.3 三身份逐路径证明

### 判据前置：三身份在站点 Gate CS 的精确定义与旧臂状态

self-exclusion 在站点 Gate CS 内按 Gate 字段判定身份（非按线程刚刚执行过什么代码）：
- **身份 O（owner）**：`timer_owner == Some(self)`（此时必有 `owner_armed == false`——本线程正在 callback 内、尚未回 LP-2 ⑥′ 重新置 armed；INV-BACKUP 配套下若 `backup` 槽存在则 `backup != self`）。
- **身份 B（backup）**：`backup == Some(self)`（此时必有 `timer_owner != Some(self)`；本线程正在 callback 内 ⇒ 不在 H5 park 内 ⇒ **本线程没有正在生效的 H5 睡眠臂**；其 `phase` 也不可能是 H5 内 pending 段）。
- **身份 P（plain worker）**：`timer_owner != Some(self)` 且 `backup != Some(self)`（本线程在两观察槽均不在册 ⇒ **无观察臂义务**）。

身份写点全部在 Gate CS（引理 D-串行：E1/E2/E3/D1/D2/D3/D4），站点 CS 读到的三身份与 owner/backup 槽在同一 CS 内自洽（同一 CS 内不可能既是 owner 又是 backup：backup 只从非 owner 表成员 E1/E3 选出，D2/D1 同 CS 清账）。

**统一路径编号 C1–C7**（覆盖从 :818 push 或 :812 不 push 裁决之后离开 `fire` 的全部去向）：
- **C1**：正常返回（含 `tick` 排空后 :744 返回）→ LP-1 → LP-2 owner 路径。
- **C2**：正常返回 → LP-1 → LP-3 plain/fresh publish 路径（含 E1 当选 backup 后走 H2–H5，或最终 plain `park()`）。
- **C3**：正常返回 → LP-1 → LP-4 backup 路径（P2b④ 重检后 ready 则 claim 再跑回调并回 LP-1；否则 H1–H5）。
- **C4**：`tick` 内同轮续火（push 后 `fire` 返 `true` :835 → `tick` :747–:749 回 `loop` :735 → :737–:742 再 pop 到期条目 → :747 再进 `fire`/callback），**暂不回 LOOP 顶但全程零 park**；直到 :744 返回才转 C1/C2/C3 或 LP-5。若因回调持续推钟/持续有到期条目而长时间停留在 `tick` 内，线程始终处于 RUNNING 非 park 态（无睡眠臂可被陈旧化）；其名下 owner/backup 名册观察者覆盖（或进入既有的劳动力可用性 L 条件句披露）。
- **C5**：close 打断（外部 `close` 或回调内重入 `close`）——分 close 先于/后于 :812 State CS 两支（见 §4.4 表）。
- **C6**：stop 本 worker（外部 stop/句柄 Drop 或回调内 Drop 自身 `WorkerHandle`）——`w.stop` 置位但 push 复核 :812 不查 `w.stop`（可能仍 push）；本线程回 LP-1 首优先级 `stop` → LP-5 P6′ 退出交接（见 §4.4）。
- **C7**：框架 panic 退出（L2 / L3 catch 入口）——先 P6′ 交接后线程终止（见 §4.4 与 §4.2.2 panic 源核查）。

### 身份 1：owner（站点 CS 时 `timer_owner==Some(self)`）

**控制流分派证据**：owner 身份在 Busy（跑 callback）期间保留 `timer_owner=Some(self)`（仅 `owner_armed=false`；owner 退位/移交只在 LP-1/LP-2 回 LOOP 后的 ④/P3′ 或 LP-5 发生）。owner 跑完 callback 后的正常归宿由 `tick` :744/:751 返回 → 回 LP-1：因 `timer_owner==self` 走 **C1（LP-2）**（若 closed/stop 置位则转 C5/C6 走 LP-5）。

| 路径 | owner 是否回 LOOP 重检后再 park？ | 本线程旧臂状态 | 为何不需要 self-unpark（不靠「RUNNING」一句） |
|---|---|---|---|
| C1 正常回 LP-2 | **是**：LP-1 先查 closed/stop，否则入 LP-2 ④ State CS（程序序与 mutex 序均晚于本线程 push :818）读 `top_ready`/`d`，⑥′ 同 CS 定稿新臂后才 park | 进入 callback 前已 `owner_armed=false`（O3），无旧 owner 臂 | 自 push 对 ④ 快照必可见：T_next 已到期则 `top_ready` 立即 claim 连火（不 park）；未到期则 owner 新臂 `d ≤ next_pending_deadline ≤ T_next`。**即使 owner 进 park 前一次自 unpark 都没收到，新臂已含自 push** |
| C2/C3（owner 身份经交接转非 owner） | 若 LP-2 ④ 发生交接（pop `v`，`timer_owner=Some(v)`、`v.unpark()`）：`v` 是 owner 且被交接 CS unpark；self 若继续跑/入表则按其新身份走 LP-3/LP-4 ④ 或 H2 重读 | 交接 CS 原子改册（引理 D-串行），self 不再以旧 owner 身份睡 | self 的新睡眠视图同样读于自 push 之后；被任命的 `v` 获得的 unpark 是**交接 unpark**（self-exclusion 豁免不到它），`v` 首入口必经 ④ |
| C4 tick 同轮续火 / 连跑下一个 callback | 在 `tick` 内或连续 claim 期间**不 park**；最终退出 tick/claim 后回 C1 或 LP-5 | 全程 `owner_armed=false`（busy/RUNNING），无 owner 睡眠臂 | 本线程不 park ⇒ 无 self-unpark 消费场景。且站点 4 Gate CS 对 **backup 槽**的处理：`backup` 若存在则 ≠ self（名册互异）⇒ **`unpark(backup)` 不被 self-exclusion 跳过**，备份观察者已被 token 唤醒守 T_next。若 backup 不存在（如余表空 L 条件句窗），覆盖缺口属已披露的劳动力可用性 L 条件句，且 owner 一旦回 idle 即 ④ 立即读堆自守 |
| C5 close / C6 stop / C7 panic（不回正常 LOOP 重检而退出） | **否，但去向 = LP-5 或 P5′ 清场，线程不再 park** | close 已清堆消灭义务（X）；stop/panic 由 P6′② 在退出 Gate CS 内完成继任 pop+D2/置空并 unpark 承接者 | 线程已死/将死且不再 park ⇒ self token 无消费者；旧 owner 名册槽在 P6′② 已原子转给 `v`（≠self）或置 None，T_next 由继任者醒来后 ④（或其余在表观察者）兑付；C5 下堆已清空（X）更无义务 |

**owner 身份结论**：self-exclusion **成立**，无需站点 4 修正。被选中接管（owner 自己就是 owner，或交接给 `v`）不产生漏醒：`v` 的任命 unpark 不在 self-exclusion 豁免面内。

### 身份 2：backup（站点 CS 时名册 `backup == Some(self)` 的字面情形）

先区分两个层面，避免把「P2b④ 已经清掉 backup 名册」与「名册仍是 backup」混为一谈：

1. **Z 主路径事实（P2b④ claim 已先行转册）**：按 r5.2 P2b④，backup 醒后领取任务的 CS 内已执行 `backup = None` + **E3 重选**（`owner_busy ∧ 余表≠∅` ⇒ 提升余表末位 `C` 为 `backup` 并 `unpark(C)`）→ claim → `run_callback（w 以普通 worker 身份执行，不接 owner）` → 回 LP-1。因此 backup 通过领取路径跑 Every callback 时，到 :818 push 与站点 4 Gate CS 时它的名册身份**已经是 plain worker**（归身份 3 证明），而站点 4 读到的 `backup` 目标是新提升的 `C`（`C` 从余表 pop 出，`C ≠ self`）⇒ `unpark(C)` 照常执行，**self-exclusion 对 backup 槽不触发**；E3 的 `unpark(C)` 也不属豁免面。
2. **字面名册 `backup==Some(self)` 情形（任何使 backup 槽仍指 self 时执行了 callback/rearm 的路径，含未来变体或竞态窗）**：仍须给出独立证明，不能只说「Z 主路径不会」。

| 路径（字面名册 backup==Some(self)） | 是否必回 LOOP 重检？ | 控制流与名册证据 | 为何不需要 self-unpark |
|---|---|---|---|
| C1/C2（回调后 `backup` 已被并发 E3/D1/D4 改掉或自任 owner） | 回 LP-1，按新名册走 LP-2/LP-3 ④ State 重检 | LP-1 分派按 `timer_owner`/`backup`/`wait_slot` 即时判定（r5.2 循环顶分派优先级：非 `timer_owner==self`、非 `backup==Some(self)` 则进已在表 ④ 重检或 fresh publish）；H1 复核 `backup==Some(w.id)` 失败亦自降 plain（r5.3 H1 第三支） | 自 push 先于其 LP-1 ④ / H2 State 读 ⇒ 快照含自提交；身份变更 CS 自带的 unpark（E3/D4 等）不受站点 4 self-exclusion 影响 |
| C3（回调后仍保持 `backup==Some(self)` 回 LP-4） | **必回**：LP-1 → P2b④ `State CS`（`top_ready` 则清账+E3+claim 回 LP-1，否则取 `d_b`）或 r5.4 H0→H1→H2→H3 | r5.4 2/4 H0 前置：`phase==discharged` 必经 P2b④ 或 H1 重臂；仅 H5 返回后循环顶分派。H2 重读 State（晚于自 push），H3 复核 `generation==g0` | ① 本线程刚在 callback 内（RUNNING），不在 H5 内，**无正在生效的睡眠臂**可被本次 push 漏醒；② 下次臂的 `d_b` 采自晚于自 push 的 H2 ⇒ `d_b` 含 T_next（若 T_next 已过期则 `top_ready` 或饱和 0 立即醒）；③ 站点 `generation++` 未豁免 ⇒ 任何基于站点 gen++ 之前 `g0` 的 H3 复核必败（R 弃臂回 H1/H2）。self token 唯一会起作用的场景（已按旧臂睡着）在此不成立 |
| C4（`tick` 内续火/暂不回 LOOP 顶） | 在 `tick` 内不 park；退出 tick 后回 LP-1（C1/C2/C3 或 LP-5） | 同 §4.2.1 `tick` 结构：循环内只有 State 锁 pop 与锁外 fire，无 park | 本线程无 park 消费点；若 self 在站点 CS 仍占 backup 槽、同时 owner 槽 `timer_owner=A`：owner A ≠ self（身份互异）⇒ **`unpark(owner A)` 不被豁免**（A 若 RUNNING 则 token 留存，A 返回后 ④ 重检）。若 owner 也在跑且无人醒，属 §4.3 身份 1 C4 已披露的观察转换/劳动力口径，非 self 漏醒自己的睡眠臂 |
| C5/C6/C7（close / stop / panic 退出） | 不回正常重检而**退出并不再 park** | LP-5 P6′③ / P4′③：`backup==self` ⇒ `backup=None` + **E3 同 CS 重选**（余表非空且 owner busy ⇒ 新 backup C 并 `unpark(C)`，C≠self）；close 则由 P5′④ 广播 `backup=None`（D3）并清堆 | self 已退出无 token 消费者；backup 名册与覆盖已由 E3 原子移交新 backup C（其 unpark 属身份重选，不被豁免，且新 C 醒来首入口 ④/H2 重读 State 必见自 push） |

**backup 身份结论**：无论走 Z 主路径（claim 前已 E3 换册，self-exclusion 对 backup 槽恒不触发）还是字面名册仍为 self 的情形，self-exclusion 均**成立**。

### 身份 3：plain worker（站点 CS 时 `timer_owner≠self` 且 `backup≠Some(self)`）

**一步恒等证明（主证明）**：站点 4 Gate CS 的 unpark 目标集合只从 `timer_owner` 与 `backup` 两字段读取（O(1)，不遍历 worker，见 r5.3 §4.4）。在 `timer_owner ≠ Some(self)` 且 `backup ≠ Some(self)` 的前提下，**无论是否加 self-exclusion 规则，两槽的判定结果完全相同**——两槽若存在就都不是 self，都会照常 unpark；self 本来就不是这两路 unpark 的目标！因此对名册 plain 身份，self-exclusion 是**逐位零行为差异**的操作，不存在「因豁免 self 而少发一次 unpark」这回事。

**补充闭环（plain 自 push 后的自身归宿）**：名册 plain 跑 Every callback 的来源 = backup claim 后 P2b④ 已清 backup 槽（`w 以普通 worker 身份执行`）或 worker 领工后以非 owner/backup 身份执行。其回调后路径：
- C1/C2/C3（回 LP-1）：按即时名册分派——`④` State CS 重检（晚于自 push）决定 claim（`top_ready` ⇒ 立即执行，不 park）/ ⑥′ owner 臂 / ⑥″ E1 当选 backup 转 H2–H5（H2 亦晚于自 push）/ 最终 plain `park()`。**plain `park()` 不承载 deadline 观察臂**（覆盖义务由 INV-BACKUP-COVER 归 owner/backup 两槽）⇒ 即使 plain 永远睡在无超时 `park()` 上，T_next 也由站点 CS 已 unpark 的非 self owner/backup 观察者负责；plain 不需要为「发现自己的重臂」而被叫醒。
- C4/C5/C6/C7：C4 不 park；C5/C6/C7 退出不再 park 且 P6′③/③摘槽自清（plain 退出无 backup 账，P6′③ else 分支自清 `wait_slot` 并保证槽位无残留）。全部无需 self-unpark。

**plain 身份结论**：self-exclusion **成立**（且在两槽不含 self 时是恒等规则）。

---

## §4.4 「不回 LOOP」路径逐条处置与为何不需要 self-unpark（汇总表）

下表穷尽从 callback/rearm 段出发**不走「正常回 LP-1 并 ④/H2 重检后入 LP-2/3/4 park」**的每一条路径（即裁决要求单列论证的「不回 LOOP」路径；表中「不回 LOOP」含「退出线程永不回」与「`tick` 内续火暂不回但最终必回或退出」两类）：

| 路径 | 触发条件与现码锚 | 是否执行 push :818 / 站点 4？ | 线程最终去向与是否再 park | 旧 arm / 观察义务的处置（同 CS 或锁序证据） | 为何不需要 self-unpark |
|---|---|---|---|---|---|
| **N1 用户 callback panic（L1）** | Every 回调 Err 于 `catch_unwind` :790 → `panics++` :792 → `retire(DONE)` :794 | **否**（panic 分支不重臂，不进 :812/:818） | 回 `tick` :735 继续或 :744 返回 → 正常回 LOOP 顶（worker **存活**） | 无新重臂 deadline 产生；原任务已 DONE 退役。其余条目仍由在册 owner/backup 守 | **未产生站点 4 事件**，self-exclusion 无作用对象；非「rearm 后不回循环且旧 arm 未兑付」形态 |
| **N2 close 先于重臂复核（含回调内 self `close()`）** | close State CS :889–:900（`closed=true` :893、`take(heap)` :896、notify :910）先于 :811 锁 ⇒ :812 `s.closed` 为真 | **否**（走 :813 `drop(s)` → :816 retire DONE） | 回调/fire 返回 → LP-1 `closed` 最优先 → **LP-5 P6′ EXIT，不再 park** | 堆已被 close 整体清空（:896），观察义务整体消灭 **X**（r5.3 OV-S3 / 场景 5）；close 广播（P5′④）已唤醒在册者，self 醒见 `closed` 直接 EXIT | 新 deadline **根本没 push**；self 不 park 直接退出；堆空且 closed ⇒ 无任何旧臂可睡 |
| **N3 close 后于 :818 push 的 State CS** | push :818 先提交于 State CS；close 随后取 State CS 清堆（:896）并广播（:910 / P5′④） | **是**（站点 4 Gate CS 紧随 push 后执行） | self 回 LP-1 见 `closed`（或 LP-1 前 closed 检查）→ **LP-5 EXIT，不再 park** | push 入堆的 T_next 随即被 close 在 State CS 内 `mem::take`（:896）取出并逐条 `retire(CANCELLED)`（:907）⇒ 义务被 close **物理消灭（X）**，不存在任何需要兑现它的有效 deadline | ① 堆已空且 `closed` 不可逆 ⇒ 无有效 deadline 可漏；② self 回 LP-1 必见 `closed_g`/`closed` 直接 EXIT（P2′②/H1/P2b② 多重 closed 闸）；③ self-exclusion 本来就不豁免 close 广播 |
| **N6 stop 本 worker（外部 stop / `WorkerHandle::drop` / 回调内 Drop 自身句柄）** | `w.stop` 置位（Z P4′② Gate CS；现码 Drop 在 State 锁 :1229 内置位 :1230 后 `notify_all` :1232）+ **P4′④ 定向 unpark self**（stop 非 producer 站点，self-exclusion 不豁免） | **可能**（:812 只查 `s.closed` 与任务 `PENDING`，不查 `w.stop` ⇒ 若未 closed 且任务 PENDING 则照 push） | self 持 stop 定向 token；回 LP-1 第一优先级见 `w.stop` → **LP-5 P6′ EXIT，不再 park**（LP-2/3/4 内部 ② 也有 closed/stop 双检兜住） | LP-5 P6′ Gate CS：若 self 为 owner ⇒ P6′② pop `v` 继任（D2 或 plain 移交，同 CS `unpark(v)`）或 `timer_owner=None`；若 `backup==self` ⇒ P6′③ E3 重选并 unpark C。新 push 的 T_next 由继任/在册观察者醒后 ④/H2（读于 push 之后的 State 锁获取）看到。若 self 是**最后一个退出 worker**（无 waiters、无其他 owner）⇒ `timer_owner=None`、无在表观察者 ⇒ 落入 **C-10「无 worker 态」**（现码 rustdoc :1007–:1008 明文：「所有句柄都丢弃而调度器仍开放时，注册继续入堆但不再点火，直到再起 worker 或显式 close」） | ① self 被 stop 定向 unpark **本就已拿到 token**，根本不靠站点 4 self-unpark；② self 退出不再 park，且身份账在 P6′ 原子移交（承接者 unpark 不被豁免）；③ 全员退出时 C-10 明文规定无 worker 即无点火义务（外部新起 worker 时首个 idle 入口 P2③/P2④ 必自任并先 ④ 查 State，读到 T_next）——与自站点 4 token 无关 |
| **N7 框架步 panic（L2 tick 段 / L3 loop-step）** | 非 callback 框架步 panic（callback 自身 panic 已由 N1 L1 摘除）。push 后尾段无用户代码/无锁（§4.2.2 `embed_event!` 经 lib.rs:98 catch 隔离）⇒ push 后 panic 源仅剩后续 `tick` 迭代的框架段（如 pop/retire/时钟等框架代码 bug）或 LP-1 框架步 | 若 panic 发生在本轮 push 之后：**是** | 命中 L2 catch（现码 :1270；Z 义务 `Err ⇒ panics++ ⇒ P6′①-④ ⇒ return`）或 L3 loop-step catch（`Err ⇒ P6′①-④ ⇒ resume_unwind`）：**先 P6′ Gate CS 交接，后线程终止/重抛，永不回 LOOP 也不再 park** | P6′②/③ 在 Gate CS 内把 self 的 owner 继任移交给 `v`（unpark v）或置 `timer_owner=None`（`v` 首入口 ④ 重检），把 backup 移交 E3（unpark C）——**交接 unpark 对象均 ≠ self 且不被豁免**，程序序先于 `resume_unwind`（r5.1 §4.5b u0–u6 拓扑，交接先于 panic 任何跨线程可观察点） | 线程已终止/正在终止不再 park ⇒ 对死 handle 的 `unpark` 在 std 语义安全但 token 永无消费者（r5.1 既有登记 **U-Z1**：「unpark 死 handle = token 无害」「token 随亡无害」，§4.5b/§4.5c 已多处引用）。存活观察者已由 P6′ 对非 self 承接者 unpark 唤醒 |
| **N8 越过 catch 的极端残余 / abort** | handler 白名单外深层 bug 致 handler 自身再 panic（r5.1 §4.5b 已论证 handler panic 不可达；展开中再 panic = 进程 **abort**）或 `panic=abort` 编译配置 | 视 abort 时点 | 进程级终止（abort）或 r5.1 §4.5 防御性登记残余态 | 进程 abort ⇒ 无存活进程内观察义务；r5.1 §4.5 防御登记已把「unwind 越过 P6」列为构造上不可达的防御态并配 close 广播终态 | 非协议正常运行面；与 self-exclusion 无关（即便全量 unpark self 也无法唤醒 abort 进程或已 unwind 越过循环的死线程） |
| **N9 `tick` 内同轮续火暂不回 LOOP 顶（C4）** | `tick` `loop` :735 在 push 后继续 pop 其他到期条目（:741–:747）连续回调 | 每次 Every 重臂都可能各自进站 | **暂不立即回外层 LOOP**，但 `tick` 内零 park；每轮 pop 前重读 `now` 与 State 锁 `peek`（:737–:741），最终无到期项 :744 返回后必回外层 LP-1 | 期间本线程一直处于 RUNNING（`owner_armed=false` 或不持 backup 睡眠臂），从未进入任何 park；其余在册观察者已被各站点（非 self 路）unpark/token 覆盖 | 「暂不回 LOOP」≠「带着旧臂入睡」：本线程在 `tick` 内根本不执行 park ⇒ 无旧臂可失效、self token 无消费点 |

**核查裁决点名的「handle 失效 / unpark 已退出线程」语义**：`Thread::unpark` 对已终止线程调用是内存安全的（只尝试设置一个再也不会被消费的 park token，不 panic、不复活线程）——这是 **std 层面的无害性**，不是本证明的承重理由；本证明对死线程路径的承重理由是**「线程不再执行任何 park + P6′ 已在 Gate CS 把观察职责原子移交非 self 承接者并 unpark 承接者（或 close 已清堆消灭义务）」**。handle 失效与 U-Z1 只用于说明残余 token 无副作用，不用于替代交接证明。

---

## §4.5 self 触发路径与重入路径专项（覆盖「及 self 触发路径」要求）

| self 触发形态 | 控制流实拍 | 对 self-exclusion 的影响与结论 |
|---|---|---|
| 回调内对**本 Every 任务** `cancel()` / Drop 其句柄 | `cancel_inner` CAS `PENDING→CANCELLED`（SeqCst，锁外，`retire`）→ 赢则 `cancel_epoch++`（:1125）+ notify（:1127）。随后回调返回进入 fire 重臂复核 :812：`state != PENDING` 成立 ⇒ **不 push**（retire DONE :816） | 本任务不再重臂，无站点 4 重臂事件；cancel 自身的站点 2 通知若按 `self_worker_id` 豁免 self，仍由本节 LOOP 证明覆盖（self 回 LOOP 走 ④/H2 新鲜读，且 cancel 只消灭 deadline 属早醒安全向） |
| 回调内 `self.close()`（重入 close，现码文档 :886「回调内调用合法（重入安全）」） | close 在 State CS :893 置 `s.closed=true`、:896 清堆、:910 唤醒 ⇒ 返回外层 fire :811/:812 同锁见 `s.closed=true` ⇒ 不 push | 归 **N2**：无 push、义务 X、LP-1 closed 最优先 EXIT。即便 close 在 push 后由外部并发触发也归 **N3**（堆被清、义务 X）。self-exclusion 不豁免 close 广播 |
| 回调内重入 `register`（站点 1）或 `cancel` 其他任务（站点 2） | 两函数均文档化重入安全；producer 执行线程 = 当前 worker 线程（正在外层 callback 内），但此刻**尚未发生外层 :818 push**（重入函数先完成自己的 State 提交与自己的 Gate CS，然后返回外层 callback 继续跑） | r5.3 §1.3 原口径只对 reclaim/rearm 两 worker 内站点加 self-exclusion（外部 producer 不豁免）。若实现按本稿 §4.1 统一用 `self_worker_id` 比较 ⇒ 重入 register/cancel 也会跳过 `unpark(self)`：此时外层 callback 尚未结束 ⇒ 本线程必然处于 RUNNING 不 park ⇒ 之后从外层 callback 返回到下次 park 仍走 C1–C7（④/H2 新鲜读或 LP-5 退出交接），**同一套条件 R/E 证明原样适用，无需另开豁免口**。反之若对重入 register/cancel 不豁免 self，后果只是 self 多存一枚 sticky token ⇒ 下次 park 立即醒一次重采（早醒安全，无反馈环）。两种实现选择均安全；**统一按 `self_worker_id` 字段比较最简且无身份分支** |
| Every 重臂锚的立即到期边界（period=0 或超载退化） | `rearm_deadline` :1068–:1077：`prev+period` 满足 `> now` 取周期锚，否则退化 `now+period`（period=0 时 `next=now`，在下一 State 采样时刻满足 `deadline ≤ now`） | push :818 的条目可能**立即 ready**：self 回 LP-1 后 ④ `top_ready` 立即 claim 连火（C1/C2，根本不 park），其他观察者 ④/H2 亦立判 ready。立即到期既不依赖 self-unpark 叫醒 sleep，也不引入「必须靠周期哨兵才能醒」的场景（与空堆无限 park 无冲突：堆非空且已到期） |

---

## §4.6 站点 4 通知义务结论与证伪条件（何时 self-exclusion 不成立）

**最终通知义务（维持 r5.3 站点 4 设计，不修正）**：
```text
站点 4（Every 重臂 push :818 提交并释放 State 锁之后）：
  Gate CS {
      generation += 1;                                 // 无条件，绝不豁免
      if timer_owner 有值且 id != self_worker_id：unpark(timer_owner)
      if backup.is_some() 且 backup.id != self_worker_id：unpark(backup)
  }
  // 身份移交 unpark（E3 的 unpark(C)、交接 v.unpark()）独立于本站点判定，全部照常
```
每站点 ≤2 定向 unpark 上限不变（跳过 self 只减不增）；零遍历；close 广播独立记账。reclaim>0（:976）worker 侧站点同理成立（reclaim 只删墓碑不新增 deadline，其自身线程路径与 C1–C7 同构）。

**证伪条件（出现下列任一事实 ⇒ 本证明失效，必须撤回 self-exclusion 或先修结构，禁静默沿用）**：
1. **旧锚跨回调复用落地**：若实现为省一次 State 锁，在 callback 返回后沿用回调前缓存的 `d`/`d_b` 直接进 owner `park_timeout` 或 H5 而不重读 ④/H2，则条件 R1 破 ⇒ 当 self 为唯一活跃观察者时 self-exclusion 会导致按旧 deadline 睡满 ⇒ **此实现下 self-exclusion 不成立，必须禁掉自豁免**（既有 M-ZC-b / M-Z8b-b / M-ZC-g 即为该结构纪律的红线测试）。
2. **豁免面越界**：若实现把 self-exclusion 扩大到 `generation++`（跳过自身代数递增）或扩大到 P6′②/E3/交接 CS 对承接者的 unpark ⇒ 代数单调性与承接者即时唤醒被破坏 ⇒ self-exclusion 边界被违反，须回退到 §4.1 精确边界。
3. **L2/L3 死前交接缺失**：若实现漏在 L2 tick catch / L3 loop-step catch 的退出前插入 P6′①–④（M-Z8b-c 形态），则 N7 路径的名册残指死线程 ⇒ 根因是交接缺失而非 self token，但在此缺陷存在时 self-exclusion 证明不可用；由 M-Z8b-c / T-Z8b 强制钉红。

**反向保险（design 稳健性备注）**：self-exclusion 只是**省一次冗余 token 的优化，不是正确性支点**。即使实现方保守起见不设 self-exclusion（站点 CS 对在场 owner/backup 无条件 unpark，含 self），上述全部路径同样闭合——唯一代价是 RUNNING self 被多置一枚 sticky token，使其下一次 H5/⑧ park 立即返回多重检一次（每事件 ≤1 次、醒后只重采不触发站点 ⇒ 无无界反馈环，与 r5.3 §4.4 论证一致）。因此 self-exclusion 在任何边界条件下都是「成立则省醒、删掉也安全」的非承重优化；反之它自身的成立不依赖任何未在 Z 协议中明文的假设。

---

## §4.7 裁决 §4 A–D 落点汇总（A 项本节闭环；B/C/D 口径钉死）

| 裁决项 | 裁决要求摘要 | r5.4 落点与结论 | 状态口径 |
|---|---|---|---|
| **A（空堆规则与 Every 重臂 self-exclusion）** | 空堆周期哨兵常量删除；站点 4 纳入；核对 owner/backup/plain worker self-exclusion，三身份逐路径证明 | 常量删除维持 r5.3 修订稿 1/5 §1.4（本稿零常量名引用）；站点 4 保留；三身份 self-exclusion 证明 = **本稿 §4.1–§4.6**（三身份全成立，无需修正站点 4 通知义务；N1–N9 不回 LOOP/不即时回 LOOP 路径逐条给出退出交接或零 park 证明） | 证明已给出供审计独立攻击；实现须满足 R1/R2 承重义务与豁免边界 |
| **B（H1–H5 生命周期语义入算法与矩阵）** | 保留 H1–H5；第 2、3 项生命周期语义补入算法及矩阵，不只补术语 | 修订稿 2/4 §2.1 三相定义 + 判定式替换（废除「Gate 瞬时读+未消费 token 判有效性」）+ §2.2 H1–H5 `[+]` 内嵌注记（含本接管补注的 pending 边界统一）+ §2.3 Gate 只按身份 unpark 论证 + §2.4 与 §2.4 接管补的 B2/B3/B4→B6 逐格映射；矩阵落点 = 修订稿 3/4 §3.1–§3.3（B6 显式态 + 20→24 实格 + 五交错逐格 + 结论模板）+ §3.4（60 格测试维） | 算法与矩阵均已内嵌；测试规格待执行（见 D） |
| **C（双醒与 O(1) 账目为设计目标）** | 四站点 ≤2 定向 unpark + worker self-exclusion + close 广播独立记账保留为设计目标；Cancel/epoch/reclaim 与 gen 分账 + #109 cancel_epoch 独立性验证；W-obs/W-duo 仅条件性 protocol_work_bound；实测分布禁预写 PASS | 1. **双醒 = 设计目标非已证明**：self-exclusion 证明成立**不等于**双醒已实测验证；矩阵覆盖证明（P-comp/P-uni + B6 行）仍待测试面执行与审计攻击。<br>2. **#109 cancel_epoch 独立性保持**：`cancel_epoch` 递增仍在 CAS 赢家路径锁外（现码 :1125 形态原样），Gate `generation` 为独立 mutex 内 u64；reclaim 触发只读 `cancel_epoch − scanned_epoch`（现码 :934–:937 形态），绝不读 Gate gen ⇒ Gate 机制不吞并取消账本；判别变异 = **M-ZC-d**（cancel 站点以 `gen++` 吞并 `epoch++` → 墓碑驻留计数红，r5.3 §5.4 原样保留）。<br>3. **W-obs/W-duo 条件性**：仅作 protocol_work_bound（协议步数/锁次数/复杂度 + 成立前提「锁最终授予、线程最终调度」+ 显式排除项 mutex 等待、OS 调度延迟、Clock 采样时长、callback 时长）；本稿的 self-exclusion 证明只给控制流/锁序结论，不把 mutex 或调度等待写成墙钟界限。<br>4. **实测分布禁预写 PASS**：observed_wall_clock_overshoot 只按修订稿 1/4 合同④与 r5.3 §3.4 报告格式（p50/p95/p99/p99.9/max/N/分层/平台，max 标「观测极值，非数学最坏界限」）实测出具；SLO 阈值可保留为工程断言但非 park 理论保证，实现方不得在报告中预标 PASS | 设计目标与条件模型口径保持；实测 UNVERIFIED |
| **D（测试/mutation 规格 ≠ 通过）** | T-ZB2a/2b 拆分正确；M-ZC-a 簿记探针不冒充 liveness 证明；T-ZB6 规格不等于已执行；六项 UNVERIFIED 保持 | 1. T-ZB2a/T-ZB2b 拆分与 M-ZC-a 诚实注（liveness 被 token 掩护、判别力在 `backup_arm_gen` 簿记轴）**原样保留不改**。<br>2. r5.4 T-ZB6 60 格（含 `wake_source=timeout` 24 新格、τ0 边、τ1–τ5 五必选用例）与新增 M-ZC-g + τ1–τ5 mutation 映射见修订稿 3/4 §3.4——**全部是测试规格，未执行、未采数**；本稿 self-exclusion 亦属控制流证明，未新增已执行测试声明。<br>3. **UNVERIFIED 六项保持**：**U-ZB2、U-ZB3、U-ZB4、U-ZB5、U-ZB6、U-ZC-1** 全部维持 **UNVERIFIED**（U-ZB1 已随空堆哨兵删除而删除，不复活）。任何设计闭合、代码落地或 CI 测试绿均不得把上述六项改标 PASS；PASS/FAIL 判定归审计方按交付清单独立出具 | 规格 ≠ 通过；六项 UNVERIFIED 零静默升级 |

---

## §4.8 与裁决 §4 原文逐条对照

| 裁决句（7943474573 §4） | 本稿落点 |
|---|---|
| 空堆周期哨兵删除确认（裁决原句首三字为该已废常量简称，本稿不录字面） | §4.7 A 行（以章节指认，不录常量名） |
| 「发现 Every 重臂 :818 是空堆→非空的漏通知路径……纳入第四通知站点方向正确」 | §4.6 站点 4 Gate CS 通知义务原文确认保留（:818 push 锚实拍） |
| 「必须核对 self-exclusion：只有当 producer 本身确实会在 callback/rearm 后无条件回到调度循环并重检时，才可跳过对自身的 unpark」 | §4.1 条件 R/E 精化（对「无条件回 LOOP」中 stop/close/panic 退出支与 tick 连火支作穷尽区分，不以无条件三字掩盖退出支）+ §4.2 LOOP 参与点枚举 |
| 「给出 owner、backup、plain worker 三种身份下的逐路径证明，不能只写『RUNNING 线程 unpark 冗余』」 | §4.3 身份 1/2/3 分表逐路径证明 + §4.4 N1–N9 不回 LOOP 路径处置表 + §4.5 self 触发/重入路径表 |
| §4.B H1–H5 生命周期入算法矩阵 | §4.7 B 行（指回 2/4、3/4 具体节与内嵌 `[+]` 注记） |
| §4.C 双醒目标 / #109 cancel_epoch / W 条件性 / 实测禁预写 PASS | §4.7 C 行（四子项逐条钉死，含 M-ZC-d 与现码 :1125/:938 锚） |
| §4.D 规格≠通过 / M-ZC-a 簿记注 / UNVERIFIED 六项 | §4.7 D 行（U-ZB2/3/4/5/6/U-ZC-1 逐项点名保持 UNVERIFIED） |
