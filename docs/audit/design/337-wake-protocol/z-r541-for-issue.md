# Z r5.4.1 修订——issue 自足贴票版（维护者 r5.4 复核裁决 7945988195 三项闭合）

【(1/2)】**park 三源统一（token / timeout / spurious）+ 一致性直接修正要点 + 替换表（一）**

**票**：#337 · 候选 Z r5.4.1 增量（4 份工作稿/计划文件 + 本贴票版）。**零产品码（src/ 只读）/ 零 benchmark / 不动 #52 与 #109 冻结正文 / 不改动 r5.1–r5.4 既有文件字节**。
**裁决锚**：维护者复核裁决 comment `7945988195`（前次三项主阻断已在文档层实质处理，Z 主候选与 Y 基线保留；新增 2 个正确性闭合点 + 1 处文档一致性；正典继续增量、独立审计 PASS 后再合并唯一规范正文）+ PM 承诺 `7946249296`。
**现码锚**：`std-ext/src/scheduler.rs` @ `3ef40d98296f57a0fdebd1c01f4e376e1798f63f`（行号逐行实拍）；替换表目标行号锚 = `docs/audit/design/337-wake-protocol/` canonical r5.4（commit `6d84a3d`，与 `3ef40d9` 下文件内容相同；`verify/` 同名副本字节相同）。
**统一纪律**：下文 T-ZB6（扩为 84 格）、T-Z8b-L3、M-ZC-h、M-Z8b-L3-x 与 self-exclusion 全部为**规格/证明文本，未执行 ≠ PASS**；**U-ZB2 / U-ZB3 / U-ZB4 / U-ZB5 / U-ZB6 / U-ZC-1 六项维持 UNVERIFIED**，不因任何测试绿或 CI 绿改标 PASS；PASS/FAIL 归审计方。

### 1. spurious return 三源统一（兑付裁决 §1）

**std 契约**：`std::thread::park` / `park_timeout` 允许**无 `unpark`、不消费任何 token 而 spurious return**（https://doc.rust-lang.org/std/thread/fn.park.html）；`ParkTimeoutResult` 的 `timeout()` 也不能把非超时返回唯一归因为「消费了 token」（spurious 同样非超时）。因此 discharged 迁移只看「park 返回」事实本身，不从 std 返回值反推归因；三源枚举用于协议规则全覆盖与测试注入分类。

| 返回源 | 是否消费 token | 三相迁移与重检义务 | 标签归属 |
|---|---|---|---|
| **token** | 消费本轮 token | `pending → discharged`（返回点醒后第一语句）；必回 LP-1 循环顶重检（P2b④ 或 H1/H2 重臂），**禁复用旧 `d_b`** | 矩阵 B4 离场 **T**；`wake_source=token` |
| **timeout** | 通常零消费（并发置位 token 则 sticky 兜底） | 同上，`pending → discharged`，禁复用旧 `d_b` | 显式态 **B6**（继续专指 timeout）；`wake_source=timeout` |
| **spurious** | **否——不消费 token、不算 token 消费**；若原 token 仍在则 sticky 存续令下次 park 早醒一次（安全向多一次重检） | 同上，`pending → discharged`，禁复用旧 `d_b` | 覆盖标签 **`SD`（spurious-discharge）**；`wake_source=spurious`；**不伪装成 timeout、不进 B6 标签** |

**三相与 spurious-discharge（SD）归属/转移**：`none` ─H3 CS 出口→ `committed`（H3 出口→H5 进入点，含 H4；B3）─H5 进入点→ `pending`（仅 H5 睡中段；B4）─**token/timeout/spurious 任一返回**→ `discharged`（返回点 `phase←discharged`）→ LP-1 分派消化回 `none` 分支或重入 H1。`SD` 不是第 7 个名册态而是**矩阵覆盖子窗标签**：`B4(O,PR) ─spurious 离场码 SD→ SD(O,PR)`，协议读取的决策输入集 `{closed_g,w.stop,timer_owner,backup,generation,State 快照,Clock}` 不含上次 park 返回源 ⇒ **`Cover(SD, O, PR) = Cover(B6, O, PR)`**（O1/O2/O4 不可达、O3 各 PR 结论与结论模板同 B6 行）。B4 按 park 返回源的离场三边互斥 = **token→T / timeout→TO(B6) / spurious→SD**（S/X 关闸另按 OV 展开）。spurious 后未消费 token 若仍在，只令下一次 park 早醒多检一次，绝不构成「沿旧锚继续睡」的许可。

**探针账修正（同时修正 r5.4 一处恒等式不严）**：原 3/4 写「`discharge_count + unpark_count` = park 返回总数」在 sticky 语义下本就不成立（两次 unpark 可合并为一个 token，或打在 RUNNING 线程只留 token 不对应返回）。改为测试返回点按三源互斥分类计数 `tok_ret_cnt` / `timeout_ret_cnt`（取代原 `discharge_count` 名）/ `sp_ret_cnt`，与总返回计数 `h5_return_total` 满足 **`h5_return_total == tok_ret_cnt + timeout_ret_cnt + sp_ret_cnt`**；`unpark_count` 仅作发侧独立指标。spurious 分支探针另断言 token 消费计数不增。全部 `#[cfg(test)]` 零生产字段。

**T-ZB6 扩三值与格账 84 格**：`wake_source ∈ {token, timeout, spurious}`。总 **84 格 = token 36（e0–e5×6）+ timeout 24（τ0×6 + e0/e1/e2×6）+ spurious 新增 24（τ0_sp×6 + e0/e1/e2×6）**；`τ0_sp` 与 τ0 同为「H5 返回点与 LP-1 之间」停靠位置，按注入源区分。e3/e4 对 spurious 同样不扩：spurious 是 park 返回事件，只发生于 H5 内，e3/e4 尚未进 H5 结构不可达。τ1–τ5 五必选用例在三种 `wake_source` 下参数化全跑（注入点已含 84 格内，不重复计数）。

**可注入 spurious-return 接缝（不依赖 OS 偶发）**：在统一薄包装 `gate_park(park_dur, mode_tag)`（backup H5 / owner ⑧ / plain ⑧ 共用，调用前已释放 Gate 锁）内部、`thread::park`/`park_timeout` 调用之前放 `#[cfg(test)]` 一次性注入分支：`if let Some(ParkFault::ForceSpurious) = TEST_PARK_FAULT.take_one_shot()` ⇒ 记 `sp_ret_cnt+1` 并**直接 return 返回 H5 包装（不调 OS park、不调 unpark、不动任何 token/Gate/State 字段）**，随后**真实执行生产第一语句 `phase ← discharged`**。对协议状态机而言与真实 spurious return 完全等价（协议能观察到的全部效果就是控制流返回且无 token 消费语句执行），确定性 100%、零 sleep，可与 `SettleGate`（现码 :294–:362）停靠于 τ0_sp。未注入测试与生产编译走唯一真实 `park`/`park_timeout` 行，生产构建零分支残留。

**新增 mutation `M-ZC-h`（命名未与 M-ZC-a..g/M-ZB 冲突）**：spurious return 后错误沿旧锚再次 park（H5 返回后跳过 LP-1 的 P2b④/H2 重检、携旧 `d_b` 重设 `phase=pending` 再入 H5）。判别测试 **`T-ZB6-MZC-h-spurious-recheck`**：B 睡远锚 `d_b=D_old` → 注入 ForceSpurious → 停 τ0_sp → 放行。主断言点（**不被 token 掩护**）= **跨 H5 必经 H2 重检序断言**：测试探针 `h2_state_read_seq`（每次 H2 State 读完成 +1），断言 spurious 返回后下一次进 H5/park 前 `h2_state_read_seq` 至少 +1（EXIT 除外且无二次进 H5）——变异体跳过重检在第二次进 H5 挂钩点立即红。不用纯早锚超时当唯一判据的理由：τ0_sp 若用 register 注早锚会附送 unpark token 掩护变异体（M-ZC-a 同类掩护）；辅证可用 cfg(test) 直推不发 unpark 的早到期项断言工程阈值 SLO 点火红。

**对 self-exclusion 的影响**：spurious 使本线程自行醒来并立即回 LOOP 重检，不制造任何留在旧臂上的睡眠者 ⇒ self-exclusion 三身份结论保持成立（self 更无需等 unpark 来发现自提交）。

### 2. 一致性直接修正原则（兑付裁决 §3，详见 (2/2) CON 表）

直接改写 2/4 :17 `pending` 原表行（与 spurious 三源合成一行替换）并删除 :20 旧「接管补」整行，同步图（:25）、H1–H5 注记（:58 H0 前置与 SP-05 的 `gate_park`）、committed 行物理段（:16）和矩阵 B3 补注（3/4 :37）到唯一边界：**`phase=committed` = H3 CS 出口→H5 进入点（含 H4，B3）；`phase=pending` = H5 进入点→H5 返回点（不含 H4，仅 H5 睡中，B4）；`phase=discharged` = H5 返回点醒后第一语句→LP-1 消化**。初选快径 E1 CS 出口本轮未提交，`phase←none`（2/4 :63）保持正确不改。`CON-01≡SP-01`、`CON-02≡SP-04`、`CON-04` 与 `SP-03` 同为整行删除，合并时按同位置去重执行一次。

### 3. r5.4 原文 → 替换文对照表（一）：SP 系列（16 条；审计可逐行对 canonical 核对）

格式：整行=去外层反引号且 `\|`→`|` 后与原行全等；子串=反引号内串包含于原行；行首前缀=以反引号内串（`\|`→`|`）`startswith` 匹配。全部 16 条已脚本核验与 canonical 原行匹配通过。

| # | 文件:行（节） | 类型 | 原文 | 替换后文 |
|---|---|---|---|---|
| **SP-01** | `z-r54-2-arm-lifecycle.md`:17 | 整行 | \| **arm pending**（相位） \| committed ∧ 本轮 park 尚未返回——「返回」穷尽二因：token 消费 ∨ park_timeout 自然到期。覆盖 H4（臂值计算）与 H5（park 睡中）全程；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| H3 出口 → H5 返回点 \| | \| **arm pending**（相位） \| committed ∧ 本轮 park 尚未返回——「返回」三因互斥穷尽：token 消费 ∨ park_timeout 自然到期 ∨ spurious return（不消费 token）；三相一律使本轮 arm discharged。本相位只覆盖 H5 睡中段（H4 属 committed 段）；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| H5 进入点 → H5 返回点（矩阵 B4） \| |
| **SP-02** | `z-r54-2-arm-lifecycle.md`:18 | 子串 | `**本轮 park 已返回即 discharged——无论返回原因是 token 消费还是 park_timeout 自然到期（timeout 返回即 discharged，零 token 消费也算）**` | `**本轮 park 已返回即 discharged——无论返回原因是 token 消费、park_timeout 自然到期还是 spurious 虚假返回（timeout 返回即 discharged，零 token 消费也算；spurious 不消费 token、不伪装成 timeout，同样一律 discharged）**` |
| **SP-03** | `z-r54-2-arm-lifecycle.md`:20 | 整行删除（行首前缀） | [行首前缀] `> **接管补（pending 相位边界与 H4 归属的口径统一——只补注，原表行保留）**` | **整行删除**（CON-04 同一删除指令） |
| **SP-04** | `z-r54-2-arm-lifecycle.md`:25 | 子串 | `none ──H3 全复核过──► committed ──进入 H5 park──► pending ──token 或 timeout 返回──► discharged` | `none ──H3 全复核过──► committed ──H5 进入点──► pending ──token / timeout / spurious 返回──► discharged` |
| **SP-05** | `z-r54-2-arm-lifecycle.md`:50 | 整行 | `    park_timeout(timeout)                 // 空堆变体：park()（无限；r5.3 R2）` | `    gate_park(timeout 或 None)            // 薄包装内部调 park_timeout(timeout) / park()（空堆无限；r5.3 R2）；返回三源：token / timeout / spurious` |
| **SP-06** | `z-r54-2-arm-lifecycle.md`:52 | 子串 | `token 消费 / timeout 自然到期 / spurious 返回一律 discharged；` | `token 消费 / timeout 自然到期 / spurious 虚假返回三源一律 discharged（spurious 不消费 token、不计 timeout）；` |
| **SP-07** | `z-r54-2-arm-lifecycle.md`:53 | 子串 | `spurious = 多付一次重检，安全向；token∧timeout 竞态归因不重要——` | `spurious 不消费 token：若原 token 仍在，下一次 park 立即早醒一次（多付一次重检，安全向）；三源归因不影响迁移——` |
| **SP-08** | `z-r54-3-timeout-discharged-matrix.md`:12 | 子串 | `本轮 park 已因 **timeout 自然到期**（或 token∧timeout 竞态下 timeout 获胜返回）而返回` | `本轮 park 已因 **timeout 源**返回（park_timeout 到期返回；协议正确性不依赖运行期归因，测试分类由注入模式标识）而返回——**B6 标签专指 timeout 源，不含 token 源与 spurious 源**` |
| **SP-09** | `z-r54-3-timeout-discharged-matrix.md`:13 | 子串 | `B3→B6 无直达边、B2 无 timeout 入边（论证见修订稿 2/4 §2.4）。` | `B3→B6 无直达边、B2 无 timeout 入边（论证见修订稿 2/4 §2.4）。spurious 返回一律进 phase=discharged，但不贴 B6 标签，走 §3.2 SD 覆盖标签。` |
| **SP-10** | `z-r54-3-timeout-discharged-matrix.md`:15 | 整行替换（行首前缀） | [行首前缀] `> **接管补（B6 标签与 discharged 相位的作用域对齐）**` | 相位与覆盖标签分工（r5.4.1 正文）：`phase=discharged` 是 token、timeout、spurious 三类 park 返回共有的线程本地相位。状态矩阵显式态 B6 专指 timeout 源返回后的 discharged 窗；token 源返回走 B4 行 T 结局（循环顶 P2b④／H1-H2 重检）；spurious 源返回走覆盖标签 SD（spurious-discharge 窗，见 §3.2），SD 与 B6 的覆盖格结论逐格相同。 |
| **SP-11** | `z-r54-3-timeout-discharged-matrix.md`:38 | 整行 | \| B4 \| timeout 返回 = B4 的离场边之一（另一离场 = token）：B4 →（timeout）→ B6。PR 各格结论不变，新增出口边如左 \| | \| B4 \| B4 按 park 返回源的离场三边互斥穷尽：token →（离场码 T）→ 循环顶 P2b④ 重检；timeout →（离场码 TO）→ B6；spurious →（离场码 SD，spurious-discharge 覆盖窗）→ SD(O, PR)，落格结论 = Cover(B6, O, PR)（等价依据：discharged 后协议决策输入集不含上次 park 返回源）。各格结论码不变；S/X/C 另按 OV 与身份规则展开 \| |
| **SP-12** | `z-r54-3-timeout-discharged-matrix.md`:36 | 子串 | `无 timeout 入边；作为 B6 下游：B6 →（循环顶 H0）→ B2。B2 各格结论不变` | `无 timeout/spurious 入边；作为 B6/SD 下游：B6 或 SD →（循环顶 H0）→ B2。B2 各格结论不变` |
| **SP-13** | `z-r54-3-timeout-discharged-matrix.md`:72 | 子串 | `wake_source ∈ {token, timeout}` | `wake_source ∈ {token, timeout, spurious}（三值互斥；spurious 由 cfg(test) ForceSpurious 接缝在 gate_park 内短路返回注入，不调 OS park 不消费 token）` |
| **SP-14** | `z-r54-2-arm-lifecycle.md`:110 | 子串 | `§2.1 discharged 定义（二因穷尽）+ §2.2 H5 返回点注记` | `§2.1 discharged 定义（协议迁移覆盖全部返回）+ §2.2 H5 返回点注记 + r5.4.1 三源分类（token/timeout/spurious；std 允许无 token 消费 spurious 返回，discharged 判定不依赖 std 归因）` |
| **SP-15** | `z-r54-3-timeout-discharged-matrix.md`:76 | 子串 | `` `discharge_count`（timeout 返回计数，与 `unpark_count` 分账——两者之和 = park 返回总数，账面自检） `` | `` `timeout_ret_cnt`（timeout 源返回计数）＋ `tok_ret_cnt` ＋ `sp_ret_cnt` 与 `h5_return_total`：自检恒等式改为 `h5_return_total == tok_ret_cnt + timeout_ret_cnt + sp_ret_cnt`（发侧 `unpark_count` 因 sticky 合并/在 RUNNING 置 token 不等于 token 消费返回次数，不入恒等式） `` |
| **SP-16** | `z-r54-3-timeout-discharged-matrix.md`:74-75 | 两行替换（首行子串定位） | `- 格账：既有 36 格（token 源）+ 新增 24 格 = **60 格**`（与 :75 整体替换） | 四行：① `格账（r5.4.1 三源）：总 84 格 = token 源 36 格 + timeout 源 24 格 + spurious 源 24 格。`；② `timeout 24 格 = τ0×6 + e0/e1/e2×6（18）；spurious 24 格 = τ0_sp×6 + e0/e1/e2×6（18），τ0_sp 与 τ0 同为返回点停靠位置按源区分。`；③ `e3/e4 对 timeout 与 spurious 均不扩：park 返回事件只发生于 H5（B4），未进 H5 无 park 可返回。`；④ `T-ZB6-τ1..τ5 在三源 wake_source 下全跑（不重复计数），另设 T-ZB6-MZC-h-spurious-recheck 专钉 M-ZC-h。` |

---

【(2/2)】**L3 新增控制流完整设计 + CON 一致性替换表 + 正典合并/supersede 模板要点**

### 4. R2 的 L3 列为本方案新增必需控制流（兑付裁决 §2，采用推荐项）

**事实声明与撤回**：现码 @ `3ef40d9` 的 `worker_loop`（:1246–:1343）**只有 L2** `catch_unwind(|| sched.tick())`（:1270），且命中后 `panics++`（:1271）→ 直接 `return`（:1274，**现码连 P6′ 交接都没有**）。`reclaim_cancelled`（:1259）、`next_pending_deadline`（:1262）、时钟采样（:1263）、State 锁复检（:1287/:1326）与 Condvar `wait_timeout`/`wait`（:1320/:1338）**均无 L3 catch、无 unwind 前交接**（rustdoc :1241–:1245 亦明文这些步骤 panic 沿线程 unwind）。r5.1 §4.5b 虽曾标「L3（新增）」，但 r5.4 的 R2/C7/N7 简写易被读成 L3 已是现码机制。**现正式撤回 r5.4 N7/R2 中任何「L3 已由现码覆盖」的主张，并明写：L3 不存在于现码 @3ef40d9，是本方案新增的必需控制流；未实现 L3 及死前交接时，R2 对 loop-step panic 支未满足。**

**`p6_handoff` 核查如实申报**：`p6_handoff` 函数在 `std-ext/src/scheduler.rs` @ `3ef40d9` 及全 git 历史（`git log -S`）均 **0 命中，不存在该函数实现原文**。现码真实退出代码只有裸 `return`（:1252/:1256/:1274/:1289/:1328）、`WorkerHandle::join`（:1199–:1207：先 `close()` :1200 再 `join` 后 :1204 `resume_unwind`）、`Drop`（:1228–:1233）与 `close`（:887–:913）；Z 的 P6′ 是协议伪代码（r5.1 §2.2 P6 exit、§4.5b u0–u6；r5.2 `z-r52-design.md:166–:171` P6′②/③）。据此对 P6′ 伪代码的真实 Rust 原语评估：
- **不会 panic/不分配**：`Vec::pop()`、`swap_remove`（**必须先校验 `i < len` 与 id 匹配**，否则越界 panic）、纯 `Copy` 字段写（`timer_owner`/`backup`/`pending_role`/`role`/`owner_armed`/`wait_slot=None`）、`if let Some(h)` 的 `Thread::unpark`（对已终止线程安全、不跑用户代码）。
- **有 panic/分配风险、必须换 safe 形态**：① `lock().unwrap()` 遇锁毒化会 panic → 必须 `.unwrap_or_else(PoisonError::into_inner)`（现码 :420–:422 同型）；② `handle.as_ref().unwrap()` 未发布时 panic → 禁 unwrap；③ `swap_remove` 盲信 slot → 先边界校验，失败则 `.iter().position()` 纯读有界扫（O(W) 零分配不 panic），**先摘 self 槽再做继任 pop**（pop 池无 self ⇒ self 永不被选为自己的继任者）；④ handler 内**严禁 drop 任何 `Entry`/`TaskCell`/用户闭包**（用户 Drop 可 panic/分配）——槽位只含纯值/`Option<Arc<Thread>>`，且不 `Arc::clone` 直接借引用 unpark；⑤ handler 内**禁 `embed_event!`/`eprintln!`/`format!`/`Vec::push`**（禁宿主 subscriber/IO/格式化/堆扩容，现码 :1273 纪律同守），落账只用纯原子/普通整数计数递增；⑥ E3/`owner_busy` 判定只读 Gate 内 `timer_owner.is_some() && !g.owner_armed`，**P6′ 全程不取 State 锁**。

**`p6_prime_l3_safe(gate, self_id) -> bool` 伪代码契约**：Gate 锁 `into_inner` → ① self 槽位自清（校验后 swap_remove + O(W) 槽位修正）与 `backup==self` 清理 → ② E3 规则按 Gate `owner_busy` 补选 C 并 `if let Some` unpark → ③ `timer_owner==self` 则自清后余表 pop v（≠self）置 `timer_owner=Some(v.id)`/D2 同步清 backup 并 unpark v，否则 `timer_owner=None` → ④ `role=Exited`、Gate 内提交序递增 → ⑤ 返回纯读非 panic 自洽校验 `ok`（`timer_owner!=Some(self)`、`backup!=Some(self)`、`waiters.iter().all(|s| s.id != self_id)`、槽位索引一致）。全程零分配、单锁、guard 正常 drop 释放 Gate。

**catch 覆盖范围（与 L2/L1 零重叠）**：
- **L3 内**：loop-step 全部非 tick 框架步——`worker_passes`/`stop`/`is_closed`（:1248–:1254）、`reclaim_cancelled` **整体含锁外 `drop(removed)` 用户捕获物析构**（:1259/:970 区）、`next_pending_deadline` **含锁外墓碑 `drop(entry)` 析构**（:1262/:853–:871）、时钟采样 `now_instant`（:1263，用户 Clock trait 可 panic）、定时/空堆臂 State 锁双检段（:1287–:1312/:1326–:1334）与 Condvar `wait_timeout`/`wait` 框架段（:1317–:1322/:1335–:1340）；Z 的 LP-1 分派、P2′①–⑦、P2b①–⑥、H1/H2/H3、**H4 `Clock.sample`+`saturating_sub` 至 H5 `gate_park` 前的全部非 sleep 段**，以及 `park`/`park_timeout`/`gate_park` 调用本身（进入前 Gate 已释放）。
- **不在 L3 内**：`sched.tick()` 整体归 L2（L2 内层 `catch_unwind` 消费 tick panic 后 `panics++ → p6_prime_l3_safe → return` **不 rethrow** ⇒ L3 永不见 tick panic，G29-D6 `panic_count` 只由 L2 加一次，L3 不计数）；用户 callback 归 L1（:770/:790 catch 摘除）；`WorkerHandle::join` :1204 的 `resume_unwind` 发生在调用 join 的外部线程，不属于该 worker 的 loop-step。

**持锁/锁毒化安全与唯一选型（外层包 loop-step vs 包在锁内）**：
- **唯一选型 = 外层包 loop-step（在锁临界区外）**；loop 迭代体可整体被一个外层 `catch_unwind` 包住（内层 L2 不 rethrow 故 tick panic 不会穿透到 L3），或等价分 pre-tick/post-tick 两段包。**否决「包在锁内」**：闭包外 `MutexGuard` 在 catch 捕获 Err 后仍被本线程持有 ⇒ handler 内再 `lock_gate()` 对非重入 std Mutex **同线程自死锁**，且嵌套 G⊃S 双 guard 手工释放顺序极易出错。
- 外层选型下，捕获返回 `Err` 时闭包栈帧已 unwind ⇒ **全部局部 MutexGuard 已自动 drop 释放 OS mutex ⇒ handler 起点本线程持锁数恒 = 0**（RAII 结构保证，无需手工放锁）。持锁 panic 置 poison 的锁由 handler `into_inner` 恢复。
- **ABBA 论证**：全协议锁序白名单只有单向 `Gate → State`（producer 均 State 释放后才取 Gate，无 `S→G` 等待边）。`p6_prime_l3_safe` **只取 Gate 一把锁、不取 State 锁** ⇒ handler 锁序列只有 `{G}`、不同锁间等待边为空集 ⇒ **不可能给锁图添加任何环，ABBA 结构性不可能**。锁释放先于交接（闭包 unwind 已放全部局部锁），交接原子性在 handler 自己的单个 Gate CS 内完成。

**防重复/递归 panic 与 `abort()` 兜底理由**：第一层 = 上述 safe 白名单让二次 panic 不可达；第二层 = 对 `p6_prime_l3_safe` 再套**内层 `catch_unwind`**，若内层返回 `Err(_)` 或 `ok==false` ⇒ **立即 `std::process::abort()`**（不写 assert!）。选显式 abort 而非放任二次 panic 传播：原生 double-panic 在到达运行时 abort 前还会构造第二次 panic message（潜在分配）并尝试继续展开/drop 残余栈对象，不可控；且 P6′ 只完成一半的名册不能留给其余线程按正常不变量使用。`abort()` 无分配、无 unwind、不运行析构或宿主回调，是即时干净的 fail-visible 终止。**正常路径绝不 abort、绝不吞 panic**。

**先交接再传播**：`Err(payload)`（原 `Box<dyn Any+Send>` 未动）→ L3 测试计数 → 内层 catch 跑 `p6_prime_l3_safe` → `ok==true`（Guard 已 drop，Gate mutex release 发布名册变更）→ 时序探针记录交接完成 → **`std::panic::resume_unwind(payload)` 原样移动原 payload（不 downcast 替换、不新 `panic!`）**；L3 **不增 `panic_count`**（守 r5.1 §4.5b L3 行与 G29-D6）。随后 OS 线程 unwind 终止 ⇒ `join` 返回 `Err(同一 payload)`；若经 `WorkerHandle::join` 则在 :1204 再次 `resume_unwind` 同一 payload。mutex release→join 的 happens-before 保证 join 后名册写入全部可见。L2 同样改调 `p6_prime_l3_safe` 保持交接质量一致，但 L2 维持 `panics++` 与正常 `return`（join `Ok`）合同不变。

**测试注入接缝与矩阵（规格，未执行）**：沿用 `SettleGate`（:294–:362）cfg(test) 惯例加 `#[cfg(test)] FaultHook`（`site`/`mode`/`consumed` 一次性原子旗 + 预置 `&'static str` tag 经 `panic_any(tag)` 零格式化携带）。三注入点：① `reclaim_cancelled` 内 State 锁后/锁外析构前；② 经现有 `with_spawn`（:470）注入 `#[cfg(test)] FaultClock`（包 `SystemClock` 委托转发守 G29-D11，武装时 `now_instant()` 内 `panic_any`）；③ `next_pending_deadline` 内 State 锁后/返回前。`lock_held` 变体让 panic 发生在锁 guard 存活域内以真实触发 poison。

| 测试 / 变异 | 注入或改坏 | 预期断言点（红/绿判据） |
|---|---|---|
| **`T-Z8b`**（既有保留） | L2 现码已有入口（补 P6′ 交接）与 L3 新入口两路 | L2：`panic_count`+1、P6′ 落账、正常退出；L3：`panic_count` 不变、原 payload 传出；两路名册均交接给继任并 unpark，早锚 SLO 内点火 |
| **`T-Z8b-L3`**（新增 6 格：`step ∈ {reclaim, clock, anchor}` × `poison_mode ∈ {lock_free, lock_held}`，另覆盖 Gate 锁 poison 子变体） | 三框架步骤分别注入 `panic_any("L3_FAULT_...")` | **① 交接先于线程终止**：`p6_exit_handoff_total`（P6′ 验证通过后单调递增，close 不清零）join 后增量恰 1，且线程退出析构/TLS 钩读到 `handoff_done_before_unwind==true`（mutex→join HB 保证可见）；**② 原 payload 传播**：测试线程用 `catch_unwind` 包住 join（防止 `WorkerHandle::join` :1204 在测试线程重抛），断言 `Err(e)` 的 `e.downcast_ref::<&'static str>()` 逐字等于注入 `tag`，`panic_count` 未因 L3 增；**③ 名册/ Gate 账无残留**：join 后经 cfg(test) 只读 `gate_snapshot_for_test()` 核对 `timer_owner≠死id`、`backup≠死id`、`waiters` 无死 id 槽、槽位索引一致，后继存活 worker 在阈值内点火 D，poison 锁后续 `into_inner` 操作无死锁 |
| **M-Z8b-c**（既有保留） | L2 catch 去 P6′ 直接 return | T-Z8b L2 实例红：交接计数不增、`timer_owner` 残留死 id、早锚 SLO 红 |
| **M-Z8b-L3-a**（新增） | L3 catch 存在但 handler 跳过 P6′ 直接 `resume_unwind(payload)` | T-Z8b-L3 三注入格全红：断言③名册/槽位残留 + 断言①交接计数 = 0 |
| **M-Z8b-L3-b**（新增） | handler 交接后吞原 payload 改 `panic!("L3 swallowed")` / 新 `Box` | T-Z8b-L3 断言②红：downcast 字符串 ≠ 原注入 `tag`（原 panic 被替换被抓出） |
| **M-Z8b-L3-c**（新增） | handler 内锁改 `.unwrap()` 或去掉二次 panic catch 保护 | Gate 锁 poison（loop-step Gate CS 内测试注入点）触发 handler 二次 panic ⇒ 内层 catch 失败走 `abort()`。**必须在子测试进程隔离运行**（`Command` 跑当前测试二进制 `--exact ...-child`），父进程断言子进程 `!status.success()`（abort 非零/SIGABRT）⇒ 红绿判据为「走 abort fail-stop 而非半账重抛」；**禁在主测试进程内直接跑** |

### 5. 替换表（二）：L3 撤回与 L3 新控制流（L3R-01..08）

| # | 文件:行 | 类型 | 原文 | 替换后文 |
|---|---|---|---|---|
| **L3R-01** | `z-r54-4-self-exclusion.md`:16 | 整行 | - **义务 R2（死前必交接）**：L2 tick 驱动段 catch 与 L3 loop-step catch 命中后，必须先执行 `P6′①–④`（含 owner 继任 pop / backup 的 E3 重选 / 清账并 unpark 承接者）再 `return` / `resume_unwind`。对应测试钉 = T-Z8b、M-Z8b-c（L2 catch 出口去交接必红）。 | - **义务 R2（死前必交接；L3 为本方案新增控制流）**：现码 @3ef40d9 **只有 L2** tick catch（:1270，且现码 L2 命中后仅 panics++ 直接 return :1274，无交接）；**L3 loop-step catch 不存在于现码，是本方案新增的必需控制流设计义务**。Z 落地后：L2（tick catch）与 L3（外层包 loop-step 非 tick 框架步的 catch）任一命中，都必须先调用经毒化恢复与内层 catch→abort 包装的 P6′（p6_prime_l3_safe），验证完成后 L2 `return`、L3 `resume_unwind(原 payload)`。对应测试钉 = T-Z8b、T-Z8b-L3、M-Z8b-c、M-Z8b-L3-a/b/c（全部为规格，未执行 ≠ PASS）。 |
| **L3R-02** | `z-r54-4-self-exclusion.md`:68 | 子串 | `入口三因：stop / closed / L2-L3 panic handler。` | `入口三因：stop / closed（现码裸 return 路径在 Z 下改为先 P6′ 正常清账再退出）/ L2（现码 :1270 catch，Z 增加交接）或 L3（本方案新增 catch，现码无）panic handler。` |
| **L3R-03** | `z-r54-4-self-exclusion.md`:90 | 整行 | `- **C7**：框架 panic 退出（L2 / L3 catch 入口）——先 P6′ 交接后线程终止（见 §4.4 与 §4.2.2 panic 源核查）。` | `- **C7**：框架 panic 退出（L2 为现码已有 catch :1270；**L3 为本方案新增 catch，现码 @3ef40d9 不存在**）——在 Z 的完整控制流设计下，二者命中后均先执行经 L3 安全包装的 P6′ 交接并验证，再分别 return（L2）/ resume_unwind(原 payload)（L3，先交接再传播）；未实现 L3 时 C7 的 loop-step panic 支不得声称已满足 R2（完整论证见 r5.4.1 L3 专件）。` |
| **L3R-04** | `z-r54-4-self-exclusion.md`:143 | 整行替换（行首前缀） | [行首前缀] `\| **N7 框架步 panic（L2 tick 段 / L3 loop-step）** \|` | \| **N7 框架步 panic（L2 现码已有 / L3 本方案新增）** \| 非 callback 框架步 panic（callback panic 归 N1 L1）。**现码 @3ef40d9 只有 L2 catch（:1270）且无交接直接 return :1274；loop-step 各框架步无 L3 catch** \| 若 panic 发生在本轮 push 之后：是 \| Z 目标控制流：L2 Err ⇒ panics++ ⇒ p6_prime_l3_safe ⇒ return；L3（外层包 loop-step，捕获时局部锁 guard 已全部 drop）Err(payload) ⇒ p6_prime_l3_safe（Gate 单锁 into_inner + 二次 catch 失败即 abort）+ 验证通过 ⇒ resume_unwind(原 payload)，均先交接后终止、不再 park \| P6′②/③ 在 Gate CS 内移交 owner 继任 v 或置空（unpark v）并 backup=None+E3（unpark C），承接者 ≠ self 且交接 unpark 不被豁免；未实现 L3 时本支不成立 \| 线程终止不再 park ⇒ 死 handle 无 token 消费者；存活观察者由 P6′ 对非 self 承接者 unpark 与继任首入口 ④ 覆盖（U-Z1 仅辅助） \| |
| **L3R-05** | `z-r54-4-self-exclusion.md`:179 | 整行 | `3. **L2/L3 死前交接缺失**：若实现漏在 L2 tick catch / L3 loop-step catch 的退出前插入 P6′①–④（M-Z8b-c 形态），则 N7 路径的名册残指死线程 ⇒ 根因是交接缺失而非 self token，但在此缺陷存在时 self-exclusion 证明不可用；由 M-Z8b-c / T-Z8b 强制钉红。` | `3. **L2/L3 死前交接或 L3 控制流缺失**：L3 是新增必需控制流（现码只有 L2 且无交接）。未建立外层 L3 catch，或 L2/L3 漏 P6′（M-Z8b-c / M-Z8b-L3-a）、替换原 payload（M-Z8b-L3-b）时，N7 名册残指死线程 ⇒ self-exclusion 对 C7 支证明不可用。规格判红测试 = T-Z8b / T-Z8b-L3 / M-Z8b-c / M-Z8b-L3-a/b/c（未执行 ≠ PASS）。` |
| **L3R-06** | `z-r54-for-issue.md`:179 | 整行 | `- **承重义务 R2（死前必交接）**：L2/L3 panic catch 先执行 P6′①–④（继任/E3/清账并 unpark 承接者）再 return/resume_unwind。测试钉：T-Z8b / M-Z8b-c。` | `- **承重义务 R2（死前必交接；L3 为本方案新增必需控制流）**：现码 @3ef40d9 只有 L2 tick catch（:1270，且无交接直接 return :1274），L3 loop-step catch 不存在于现码、为本方案新增设计义务。L2 与新增 L3 命中后均先执行经毒化恢复/内层 catch→abort 包装的 P6′，验证后 L2 return / L3 resume_unwind(原 payload)。测试钉（规格，未执行）：T-Z8b / T-Z8b-L3 / M-Z8b-c / M-Z8b-L3-a/b/c。` |
| **L3R-07** | `z-r54-for-issue.md`:229 | 整行替换（行首前缀） | [行首前缀] `\| **N7** \| 框架步 panic` | \| **N7** \| 框架步 panic（L2 :1270 现码已有但现码无交接；L3 loop-step catch 为本方案新增、现码不存在） \| 视时点可是 \| Z 目标流：L2 panics++→P6′→return；新增外层 L3（0 持锁进入 handler）→p6_prime_l3_safe→验证通过→resume_unwind(原 payload)（不吞不换、L3 不计 panic_count） \| P6′ Gate CS 移交非 self 承接者 v/C 并 unpark；未实现 L3 本支不算满足 R2；规格未执行 ≠ PASS \| |
| **L3R-08** | `z-r54-for-issue.md`:249 | 子串 | `③ L2/L3 panic handler 漏 P6′ 死前交接（R2 破，M-Z8b-c/T-Z8b 红线）。` | `③ 未实现新增 L3 loop-step catch，或 L2/L3 handler 漏 P6′ 交接、替换原 payload（R2 破；规格红线 T-Z8b / T-Z8b-L3 / M-Z8b-c / M-Z8b-L3-a/b，未执行 ≠ PASS）。` |

### 6. 替换表（三）：一致性 CON-01..09 与补丁痕迹清理 CLN-01..02（`CON-05/06/07` 仅同步旧贴票副本用，不进规范正文拼装）

| # | 文件:行 | 类型 | 原文 | 替换后文 |
|---|---|---|---|---|
| **CON-01** | `z-r54-2-arm-lifecycle.md`:17 | 整行（同 SP-01，去重） | \| **arm pending**（相位） \| committed ∧ 本轮 park 尚未返回——「返回」穷尽二因：token 消费 ∨ park_timeout 自然到期。覆盖 H4（臂值计算）与 H5（park 睡中）全程；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| H3 出口 → H5 返回点 \| | \| **arm pending**（相位） \| committed ∧ 本轮 park 尚未返回——「返回」三因互斥穷尽：token 消费 ∨ park_timeout 自然到期 ∨ spurious return（不消费 token）；三相一律使本轮 arm discharged。本相位只覆盖 H5 睡中段（H4 属 committed 段）；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| H5 进入点 → H5 返回点（矩阵 B4） \| |
| **CON-02** | `z-r54-2-arm-lifecycle.md`:25 | 子串（同 SP-04，去重） | `none ──H3 全复核过──► committed ──进入 H5 park──► pending ──token 或 timeout 返回──► discharged` | `none ──H3 全复核过──► committed ──H5 进入点──► pending ──token / timeout / spurious 返回──► discharged` |
| **CON-03** | `z-r54-2-arm-lifecycle.md`:58 | 子串 | `phase == pending ⇒ 线程必处于 H3–H5 段，结构上不在循环顶 ⇒ H1 不可达` | `phase == pending ⇒ 线程必处于 H5 睡中段（H3–H4 属 committed 段，同样不在循环顶），结构上不在循环顶 ⇒ H1 不可达` |
| **CON-04** | `z-r54-2-arm-lifecycle.md`:20 | 整行删除（同 SP-03） | [行首前缀] `> **接管补（pending 相位边界与 H4 归属的口径统一——只补注，原表行保留）**` | **整行删除**（旧后置补注由 CON-01 直接取代，合并时删除并折叠多余连续空行） |
| **CON-05** | `z-r54-for-issue.md`:53 | 整行 | \| **arm pending**（相位） \| 本轮已提交且 park 尚未返回——返回穷尽二因：token 消费 ∨ park_timeout 自然到期。`phase=pending` 专指 **H5 睡中段**；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| **H5 进入点 → H5 返回点**（对应矩阵 B4 `armed`） \| | \| **arm pending**（相位） \| 本轮已提交且 park 尚未返回——返回三因互斥穷尽：token 消费 ∨ park_timeout 自然到期 ∨ spurious return（spurious 不消费 token）；三者一律 discharged。`phase=pending` 专指 **H5 睡中段**（不含 H4，H4 属 `phase=committed` 段）；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| **H5 进入点 → H5 返回点**（对应矩阵 B4 `armed`） \| |
| **CON-06** | `z-r54-for-issue.md`:54 | 子串 | `**本轮 park 已返回即 discharged——无论 token 消费还是 park_timeout 自然到期（timeout 返回零 token 消费也算）**` | `**本轮 park 已返回即 discharged——无论 token 消费、park_timeout 自然到期还是 spurious 虚假返回（timeout 返回零 token 消费也算；spurious 不消费 token、不伪装成 timeout）**` |
| **CON-07** | `z-r54-for-issue.md`:60 | 子串 | `none ──H3 全复核过──► committed ──进入 H5──► pending ──token 或 timeout 返回──► discharged` | `none ──H3 全复核过──► committed ──H5 进入点──► pending ──token / timeout / spurious 返回──► discharged` |
| **CON-08** | `z-r54-2-arm-lifecycle.md`:16 | 子串 | `H3 CS 出口时刻置位` | `H3 CS 出口置位（相位区间：H3 出口 → H5 进入点，含 H4）` |
| **CON-09** | `z-r54-3-timeout-discharged-matrix.md`:37 | 子串 | `无 timeout 事件（未 park）；离场穷尽 {T, R, S, X}；B3→B6 直达边不存在。各格结论不变` | `覆盖含 H4 的 committed 段（未进 H5 无 park 返回事件）；B3→B6 直达边不存在。各格结论不变` |
| **CLN-01** | `z-r54-2-arm-lifecycle.md`:94 | 子串 | `**接管补：B2/B3/B4 各格到 B6 的显式映射段` | `**B2/B3/B4 各格到 B6 的显式映射段` |
| **CLN-02** | `z-r54-4-self-exclusion.md`:190 | 子串 | `（含本接管补注的 pending 边界统一）` 以及同行 `§2.4 与 §2.4 接管补的 B2/B3/B4→B6 逐格映射` | `（三相边界统一：committed 含 H4 至 H5 进入点、pending 自 H5 进入点起）` 以及同行对应替换为 `§2.4 及其 B2/B3/B4→B6 显式映射段` |

### 7. 唯一规范正文合并准备与 superseded/索引声明模板（本轮只备不执行）

- **硬时机门**：仅在独立审计对 r5.4.1 出具 **PASS** 且维护者确认后才执行合并；本轮不生成 `z-canonical.md`、不改历史字节、不标 superseded。
- **两步合并顺序**（完整逐章来源/剔除映射见工作稿 `z-r541-canonical-merge-plan.md`）：① 在临时缓冲对四份 r5.4 工作稿应用全部行级指令——同位置去重（`CON` 优先，同为整行删除合并为一次）后作用于规范拼装源的唯一条数 = **26 条**（2/4 11、3/4 9、4/4 6），组内**严格按起始行号降序**执行，每条先断言匹配再替换（纯内存 dry-run 实测 26/26 匹配通过，模拟文本 `接管补`/`二因` 残留均为 0）。② 按主题章序拼装 `z-canonical.md`（不直接 cat 拼接）：章 0 效力头 → 1 协议基座（r5.1 Gate/P1–P6 未修订部分）→ 2 E/D 账目与 P2′/P2b/P3′/P4′/P5′/P6′（r5.2，剔除空堆周期哨兵 §R5.2.0.2 与 P2b 空堆节拍）→ 3 空堆 R1–R4 与四站点（r5.3 1/5 §1.1–1.3）→ 4 H1–H5 与三相（r5.3 2/5 骨架剔除其 §2.3 旧 COMMITTED 定义 + 修正后 2/4）→ 5 四句式合同与 W/实测规格（r5.4 1/4 §1.1 + r5.3 3/5 §3.3–3.5，剔除映射/残留元数据表）→ 6 统一 6 列 B 矩阵 B1–B6（B6/SD 修正并入；S1 24 实格×4=96、展开 `24×4+48×4=288`）+ 五场景/五交错 → 7 self-exclusion + L3 完整控制流（修正后 4/4 + L3 专件）→ 8 测试/mutation 规格（T-ZB2a/2b、T-ZB6 84 格、T-Z8b-L3、M-ZB/M-ZC/M-Z8b-L3 全族）→ 9 #52/#109 与 rustdoc 接口 → 10 UNVERIFIED 六项 → 附录仅非规范溯源。旧 `for-issue`、各稿对照表/修订索引/旧术语照录表均不进规范正文。
- **superseded 默认策略（索引层标记，历史零字节改动）**：不往 18 个历史 `.md` 文件头插横幅（否则会使受跟踪 `SHA256SUMS-r51/52/53/r54` 全部失效），只改索引 `MANIFEST.md`：`z-canonical.md` 顶部声明效力并 supersede；`MANIFEST.md` 顶部写唯一规范指针并插入 superseded 登记表，逐行列出全部 **18 件**（r5.1 系 `z-candidate-role-separated.md`、`z-candidate.for-issue.md`、`z-candidate-r51-for-issue.md`；r5.2 系 `z-r52-design.md`、`z-r52-contract-amendment.md`、`z-r52-prereg-supplement.md`、`z-r52-for-issue.md`；r5.3 系 `z-r53-1-empty-heap-park.md`、`z-r53-2-arm-handshake.md`、`z-r53-3-bound-downgrade.md`、`z-r53-4-dual-wake-matrix.md`、`z-r53-5-test-mutation.md`、`z-r53-for-issue.md`；r5.4 系 `z-r54-1-timeout-contract.md`、`z-r54-2-arm-lifecycle.md`、`z-r54-3-timeout-discharged-matrix.md`、`z-r54-4-self-exclusion.md`、`z-r54-for-issue.md`）状态 = `SUPERSEDED`、取代者 `z-canonical.md`；r5.4.1 增量来源亦同表附记 superseded。历史文件与历史 SUMS 保留原样可验。
- **索引声明文案模板（合并后写 `MANIFEST.md` 首行醒目处）**：
  > **唯一规范入口：[`z-canonical.md`](./z-canonical.md)。** r5.3、r5.4 及全部 r5.1–r5.4.1 增量均已在索引标记 **SUPERSEDED**（逐文件见下方登记表，取代提交 `<MERGE_COMMIT_SHA>`）。历史文件不删不改，其 `SHA256SUMS-r51/r52/r53/r54` 原样可验，仅供审计追溯，禁止继续作为规范条款引用。
- **合并后验收门**：历史四份 SUMS 与 `SHA256SUMS-r541` 全部 `-c` OK；新建 `SHA256SUMS-canonical` OK；`z-canonical.md` grep `接管补`/`返回穷尽二因`/`覆盖 H4（臂值计算）`/`不会跨过`/`界内点火`/`BACKUP_ARM_CAP` 均 0 命中，UNVERIFIED 六项保持；`git diff` 历史 `z-*.md` 零改动。
