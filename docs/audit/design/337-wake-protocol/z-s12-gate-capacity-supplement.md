# 独立规范补充提案 v3：Wake Gate CS 白名单与 `waiters` backing 容量所有权（§1.2 补充）

- **文档状态**：`PROPOSED v3（待维护者批准生效）` —— 本文件为独立补充提案，**不构成已生效规范**。
- **修订依据**：维护者 2026-12-23 03:57–04:01Z 审查意见（#337 A1/A2/A3）及 **05:36:11Z follow-up review（`#337` issuecomment-7980965061）第 1–4 项**。第 1、2、4 项全部接受并改正；第 3 项的重试上限理由批评接受并正式撤回 `2^32` 论证，对其示例的「L3 退出」机制附源码证据提出非 panic 优雅退役替代策略（`R-NORMAL` vs `R-L3`）供拍板。
- **与冻结正典的关系**：本文件是对 `z-canonical.md` §1.2 的**候选增补**。`z-canonical.md`、`INDEX.md`、`MANIFEST.md` 与所有既有冻结 `SHA256SUMS*` 均保持**零字节改动**。本文件获维护者批准前，冻结正典 §1.2 原文不动；获批后的生效版本、生效日期与生效 commit 回填于第 6 节。
- **关联独立文件**：
  - `z-s9-contract-review-52-109.md`（`#52/#109` 合同差异逐条审阅与独立决策记录）；
  - `z-337-design-closure-supplement.md`（`generation`/`WorkerId` 耗尽规则、统一终态矩阵与 `#337` 三方案完整对照）；
  - 三份提案的哈希单列于同目录**非冻结**文件 `SHA256SUMS-gate-supplement`（本提案自己的开发期清单，不替代任何历史 SUMS）。
- **五道门禁严格分离**：Design / Implementation / Correctness-Test / Performance / Security 各自独立判定，当前状态见第 5 节。CI 绿与 mutation 绿**只是既有实现的证据**，不代表本设计已批准或性能/合同已兼容。
- **MSRV 1.87 代码级实证（回应 05:36 review「补丁不可编译」批评后建立的新自检纪律）**：本文件 §2.2 与关联文件中 C1/C2 的**全部 Rust 代码块**均已用项目 MSRV 工具链 **`rustc +1.87.0 --edition 2021 -D warnings`** 分别按 **`--test`（5/5 单测全过）** 与非测试 **`--crate-type lib`**（覆盖 `#[cfg(not(test))]` 分支）真实编译并执行断言通过，并在 `rustc +1.96.0` 上复验通过（验证环境日志归档于 `verify/msrv-v3-verification.log`，不在 PR 提交树中）。自 v3 起，未经 MSRV 1.87 编译验证的补丁代码一律不写入提案。

---

## 1. §1.2 候选增补文本（Gate CS 白名单与容量所有权）

> **§1.2 白名单（现行）：**
> - 允许：写原子量、改普通字段、写/读 `waiters`（`push`/`swap_remove`/`pop`）、检查 `Option`、复制 `u8`/`usize`/`bool` 标量、调用纯比较器、调用 `thread::Thread::unpark`（通过引用，不 `clone` `Arc`、不分配）。
> - 禁止：任何 `Mutex`/`Condvar` 锁、回调执行、I/O、格式化、`Vec` backing **分配或释放**、任何堆分配、可能 panic 的索引访问（索引类必须用 `get`/`get_mut` 或有显式长度上界证明的下标）、循环次数不可控的迭代（≤2 次固定上界循环允许）。
>
> **（候选增补）`waiters` backing 容量与增长六款：**
>
> 1. **零容量插入前提（普通 `push`）**：`g.waiters.push(node)` 仅允许在**同一 Gate 临界区内**已经证明 `g.waiters.len() < g.waiters.capacity()` 时执行。此分支下 `push` 为纯内存指针写，**严格 O(1)**、零分配、零释放。`wait_slot` 写入与 `push` 在同一 Gate CS 内完成，保持 INV-SLOT（`waiters[i].wait_slot == i` 且 `g.waiters.len() == 表中节点数`）。
> 2. **Gate CS 零分配零释放（含扩容安装）**：Gate CS 内禁止任何 backing 分配与释放。因此：① `waiters.push` 只能在满足第 1 款时调用；② `mem::swap`/`append` 交换出的**旧 backing Vec** 不得留在 Gate guard 作用域内析构，必须在释放 Gate guard 后于锁外 drop（统一经现成锁外释放探针函数 `drop_vec_after_gate_release`，`scheduler.rs:2392`）；③ 阶段 B 产生的**未采用或候选不足被丢弃的 candidate Vec** 一律先释放 Gate guard、再于锁外释放；④ `waiters` 永不执行 Gate 内 `shrink_to*`。
> 3. **无固定 worker 上限前提下的两阶段容量增长**：worker 数量不设硬编码上限；`set_capacity` 只限制**任务注册条数**（#56/#58），**绝不**作为 worker/waiter 上限。`waiters` 容量不足时走可重试的两阶段协议：
>    - **B1 快照预检（持 Gate）**：先读 `cur_len = g.waiters.len()`、`cur_cap = g.waiters.capacity()`。若 `cur_len < cur_cap`（或已无需入表/closed/stop/slot 已占用），立即释放 Gate 返回，不进入分配。仅当 `cur_len == cur_cap`（满表）时，用 **`checked_add` / `checked_mul`**（**禁用 `saturating_*`**）计算快照目标 `target = max(cur_len.checked_add(1), cur_cap.checked_mul(2), MIN_WAITER_CAPACITY)`（其中 `MIN_WAITER_CAPACITY = 4`）。checked 算术返回 `None` 表示溢出 ⇒ 先显式释放 Gate guard（`drop(g)`）、确认不持任何锁，再触发**静态字面量 panic** 走既有 L3 失败路径（第 4 款），绝不把溢出压成假几何容量。
>    - **B2/B3 锁外候选准备（不持 Gate、不持 State 锁）**：`Vec::new()` 后调用 `try_reserve_exact(target)`（`Vec::new()` 的 `len=0`，故请求量恰为 `target` 槽位）。**公开 API 契约仅保证 `capacity() ≥ 请求量`，本设计不以任何工具链 `RawVec`/分配器内部行为推断 `capacity() == target`**。**不依赖任何 `TryReserveError` 内部分类**（`TryReserveError` 在 stable Rust 是私有字段 struct，其 `kind()` 与 `TryReserveErrorKind` 为 nightly-only `feature(try_reserve_kind)`）：`try_reserve_exact` 返回任何 `Err(_)` 都在**完全不持锁区间**先释放候选、再统一调用现码已有的静态字面量 panic `panic_waiter_reserve_failed()`（`scheduler.rs:2388–2390`，消息 `"scheduler waiter backing try_reserve_exact failed (CapacityOverflow/AllocError)"` 逐字不变）走既有 L3 → P6′ 死前交接 → `resume_unwind` 原 payload 路径。若测试需区分注入故障类别，仅使用**项目自有的测试私有枚举/字段**（如现码已有的 `reserve_overflow_inject`），不碰 std 不稳定类型。阶段 B 全程无忙等、无 Gate 锁、无 Condvar 等待。
>    - **B4 持锁重验证与实际容量几何门槛（重取 Gate）**：重取 Gate 后必须全部按**当前** Gate 状态重验证，丢弃 B1 的一切角色/身份缓存：
>      1. **槽位/生命周期重验证**：若 `node` 已不需要入表（`node.stop == true`、`g.closed_g == true`、`slot_of(node).is_some()`）⇒ 释放 Gate guard、锁外释放候选后返回（交回 LP-1 重新分派），不发布。
>      2. **已有空间早退**：若 `g.waiters.len() < g.waiters.capacity()`（并发安装或消费已腾出空间）⇒ 释放 Gate guard、锁外释放候选后返回（回 LP-1 走第 1 款 O(1) `push`）。
>      3. **满表几何安装门槛**：当前表满（`cur_len = g.waiters.len() == g.waiters.capacity()`），在锁内用 **checked 算术**计算本次安装所替换 backing 的几何门槛：
>         `required_growth = max(cur_len.checked_add(1)?, cur_cap.checked_mul(2)?, MIN_WAITER_CAPACITY)`（满表 `cur_cap == cur_len` 时数值上即 `max(2*cur_cap, 4)`）。
>         - 若 checked 算术溢出 ⇒ 先 `drop(g)`（释放 Gate 锁，使 mutex 不被 panic 毒化）并确认不持 State 锁，再触发静态字面量 panic 进入 L3；
>         - 仅当 **`candidate.capacity() >= required_growth`** 时允许安装：执行 `candidate.append(&mut g.waiters)`（空 `candidate` 搬走全部 `cur_len` 个指针、原序保持、零分配零析构）→ `mem::swap(&mut g.waiters, &mut candidate)` → `drop(g)`（释放 Gate）→ 锁外释放换出的旧 backing；
>         - **若 `candidate.capacity() < required_growth`**：不得安装。释放 Gate guard `drop(g)`、在锁外释放候选（丢弃的候选在 Gate 内搬移指针数为 **0**），随后进入受控重试计数。
>    - **有界重试与重试耗尽的显式可用性策略（v3 替代 v2 的 `32` 次 L3 方案）**：
>      - **计数范围**：`retries` 是单次 `prepare_waiter_spare` 调用的**局部计数器**（进入函数归 0），**仅**在 B4 走到「表仍满 ∧ `candidate.capacity() < required_growth`」真失败分支时 +1。B1/B4 因表已有空位（`len < capacity`）或 closed/stop/slot 已占而提前返回时**不计入 `retries`**（表已腾出空间是正向进展，不是失败竞争）。每次失败重试均先释放 Gate guard、在锁外释放候选、`retries += 1`（在 Gate 锁外以 `AtomicUsize` `Relaxed` 累加可观测计数器 `waiter_growth_retry_total`），随后 `std::thread::yield_now()` 让出 CPU 再重试（**不忙旋、不在锁内等待**）。
>      - **为什么不声称有限重试上界（正式撤回 v2 的 `2^32` 论证）**：在维护者指定的**无界并发 worker 模型 + 非实时 OS 任意公平/非公平调度**下，任何单一线程都可能在「B1 快照 → B2 分配 → B4 重取锁」之间反复被抢占并被其它成功安装者超越；因此**不存在一个可从容量比例推导出来的有限重试上界**。任何有限预算常量都只是显式的工程可用性/反忙旋策略参数，不是数学可达性证明。本文件彻底删除 v2 的「2^32 槽足够大故重试不可达」错误表述。
>      - **预算参数**：`MAX_CAPACITY_GROWTH_RETRIES = 64`（单次入表尝试最多 64 次连续 B4 不足丢弃后触发策略出口；测试构建可用项目自有 `#[cfg(test)]` 字段 `z_test.cap_max_retries_override` 覆盖以做小预算确定性测试）。取 64 而非 32 纯属**反忙旋策略参数选择**（给短暂锁竞争足够重试余量、给极端持续饥饿设硬上限），**不附带任何概率/容量推导背书**。
>      - **重试耗尽终态 = 非 panic 优雅单 worker 退役（策略推荐项 `R-NORMAL`，请维护者在 `R-NORMAL` 与 `R-L3` 之间明确拍板）**：当 `retries >= budget` 时，在锁外先递增 `waiter_growth_retire_total`（`Relaxed`）然后 `return false`；LP-3 调用点见 `false` 返回 `StepFlow::ExitNormal`（内部经 `LoopAction::Exit` 等价路径），由 `worker_loop`（`scheduler.rs:2844–2852`）既有正常退出臂执行 **`run_p6_prime_safe`（P6′ 死前交接：摘 self 槽/角色清理/继任与 E3 补选）** 后正常 `return`：
>        - OS `JoinHandle` 结果 = **`Ok(())`（线程正常结束，零 panic）**；`WorkerHandle::join()` 对该线程不会 `resume_unwind`；
>        - 不增 `panic_count`、不毒化 Gate、**不调用 `close()`、不终止 Scheduler**；
>        - 若该退出 worker 本是 owner 或 backup，P6′ 正常交接在原 Gate CS 内完成 owner 继任/backup 补选（与正常 stop 退出完全相同的路径，不新增第二套交接代码）。
>      - **为什么不采纳示例中的「走 L3 退出」（`R-L3` 反驳证据，供维护者裁决）**：维护者 05:36 项 3 的示例策略是 `(one worker exits through L3)`。核查本仓实现，L3 路径（`worker_loop` 的 `Err(payload)` 臂，`scheduler.rs:2863–2881`）在 `run_p6_prime_safe` 之后执行 **`std::panic::resume_unwind(payload)`（`:2881`）**：
>        1. 线程以**未捕获 panic** 终止，`JoinHandle` 结果为 `Err(payload)`；若宿主随后调用 `WorkerHandle::join()`（`:1629–1635`），`join` 首行先执行 `self.sched.close()` **关掉整个调度器**，随后把该 panic **`resume_unwind` 重抛进调用方线程**；
>        2. L3 是「框架内部故障」语义层（L3 覆盖合同 §7.7.5 / `l3_enter_cnt` 故障台账），把**良性并发争用限流**伪装成 L3 框架故障会污染故障预算指标，并把正常竞争者退赛放大成「宿主 `join` 即触发全调度器 close + 线程 panic」；
>        3. 因此 `R-L3` 把单纯的重试预算耗尽变成了调用方可见的 panic/关闸级联。除非维护者明确认为「宁可让宿主感知到重试饥饿 panic」更可取，否则我们推荐 **`R-NORMAL`**。若维护者明确选 `R-L3`，实现只需把 `return false` 分支换成**锁外** `panic!("scheduler waiter capacity growth retry budget exhausted")`（保持解锁后静态字面量 panic 与 L3 交接），其余 B1/B2/B4 谓词代码完全相同。
> 4. **失败与溢出路径白名单兼容性**：第 3 款事件严格区分出口：① **`try_reserve_exact` 返回 `Err(_)`** 与 **B1/B4 `checked_*` 算术溢出**：均在**释放 Gate 与 State guard 之后**的锁外代码中以静态 `&'static str` 字面量触发 panic（不执行 `format!`/字符串拼接分配），被 worker 循环外层既有 L3 `catch_unwind` 捕获 → `run_p6_prime_safe` 死前交接 → `resume_unwind` 原 payload（分配真失败与算术真溢出属真实失败，保留 L3 fail-visible）；② **重试预算耗尽**：默认推荐按 `R-NORMAL` 非 panic 正常退役（或按维护者改批的 `R-L3` 走锁外静态 panic）。L3 死前交接内部二次 panic 或自洽校验失败则统一 `std::process::abort()`（见终态矩阵第 3 行）。原 payload 不经锁内析构。
> 5. **驻留与临时内存分账**：`waiters` 驻留 backing 保留至 `Scheduler`/`Shared` drop，不设 Gate 内 shrink；驻留上界与并发未采用候选瞬时上界**严格分开记账**，禁止混写（详见 §3.1）。`set_capacity` 与 worker 数无关。
> 6. **复杂度双层披露（瞬时 ≠ 摊销，摊销 ≠ 尾延迟）**：
>    - **普通 `push`**：单次最坏 `O(1)`。
>    - **单次扩容安装（瞬时最坏）**：`candidate.append(&mut g.waiters)` 在 Gate CS 内搬移 `old_len = 当前 waiter 数` 个指针，故单次安装临界区的工作量为 **O(当前 waiter 数)**。指针搬移本身不分配内存，但**「零分配」不等于「O(1)」，也不等于「该临界区无持锁时延成本」**。一次 O(n) 安装会阻塞并发的 `cancel`（CD-1 批准后）、`register` 站点 1、P4′ stop、P5′ close 与 worker LP-1/LP-2/H3 等所有 Gate 参与者。
>    - **生命周期摊销**：在 B4 第 3 款实际安装门槛下可证摊销 `O(1)`（证明见 §3.2）。**摊销 O(1) 不建立单次临界区时长上界**，尾延迟必须由 §3.3 的预注册负载与尾延迟非劣判据验证（Performance gate 当前 `BLOCKED-BY-AUTH / UNVERIFIED`）。

---

## 2. 两阶段实现映射：当前代码 vs 拟修订补丁

源码基线：commit `9335ca0`（相对 `3400817` 生产代码与测试代码零改动，仅多 3 个提案文档）。下文行号均以 `scheduler.rs` 在该提交的行号为准。

### 2.1 当前实现状态映射（Implementation gate：部分满足候选设计，存在 4 处待修订差异）

| 阶段 | 当前源码位置与行为（已逐行核实 `9335ca0`） | 与 §1 候选规范的差异（如实披露） |
|---|---|---|
| B1 预检与快照 | `prepare_waiter_spare`（`:2422`）：锁内快照四支 OR（`slot_of(node).is_some() || g.closed_g || node.stop || g.waiters.len() < g.waiters.capacity()`）在 `:2427–2433` 直接 `return`；`:2438–2440` 已用 `snap_len.checked_add(1)`（溢出在锁外调 `panic_waiter_reserve_failed()`），但 `:2443` 对容量翻倍仍写 **`snap_cap.saturating_mul(2)`** | **差异 1**：`len+1` 已是 checked，但 `2*snap_cap` 用 `saturating_mul` 把倍增溢出静默压成 `usize::MAX`（随后变成 reserve 失败而非明确的算术溢出路径）；v3 统一为 `growth_target_checked` 纯函数全 checked 计算。 |
| B2/B3 锁外 reserve | 释放 `g` 后 `Vec::new()` + `try_reserve_outside_gate(&mut candidate, target)`（`:2468–2472`）：非持锁区间分配，`Err` 时先释放候选再调 `panic_waiter_reserve_failed()`（`:2388` 静态字面量，不分类 `TryReserveError`） | **符合**：现码这里本就没有 `TryReserveError` 变体匹配（05:36 批评的是 v2 文档里的提案代码，不是现码——现码此处无需改）。 |
| B4 重验证 | 重取 `g` 后按当前状态重查 `slot_of`/`closed_g`/`node.stop`/非满槽（`:2501–2514`）与 `needed = g.waiters.len().checked_add(1)`（`:2515–2522`，判断 `candidate.capacity() < needed`） | **差异 2**：当前门槛是 `candidate.capacity() >= old_len + 1`（只够装一个元素），未校验 `>= 2 * current_capacity` 的几何倍增门槛；当并发状态使表仍满但容量基数已变时，`>= len+1` 不足以证明倍增。 |
| B4 安装与释放 | `candidate.append(&mut g.waiters)` → `mem::swap` → `drop(g)` 后 `drop_vec_after_gate_release(shared, candidate)`（`:2535–2554`） | 符合 INV-SLOT 与原序保留、锁外释放旧 backing。 |
| 重试路径 | candidate 不足时递增测试计数、`drop(g)`、锁外 `drop_vec_after_gate_release`、`continue` 重试（`:2522–2530`） | **差异 3**：当前 `loop` 无最大重试次数上限、无退避 `yield_now`、无重试/退役计数器与终态可用性策略。 |
| 普通 `push` 与调用点 | LP-3 阶段 A 预检在 `:2714–2717` 生成 `LoopAction::PrepareCapacity`；处理臂在 `:2765–2770` 调 `prepare_waiter_spare` 后 `continue 'lp1`；普通 `push` 在 `:2739–2743`（前置 `:2741` `debug_assert!(g.waiters.len() < g.waiters.capacity())`） | 调用点现成且无锁：v3 只需把 `:2765–2770` 臂改为处理 `prepare_waiter_spare` 返回的 `bool`（`false` → `return StepFlow::ExitNormal`），`push` 分支逻辑零改动。 |
| 锁序 | 全协议单向 `Gate → State`（`close` P5′ 先释放 Gate 再取 State，`:1279–1292` → State 段）；阶段 B 不持任何锁 | 符合 §1.2。 |

### 2.2 拟议最小代码修订文本（`PENDING DESIGN APPROVAL` —— 本轮按维护者指示不落地产品代码）

> **边界与验证声明**：维护者明确要求本轮先修设计、不在同一轮擅自改产品代码。以下代码块（`growth_target_checked`/`B4Outcome`/`prepare_waiter_spare`/LP-3 调用臂，以及关联文件中的 C1/C2 块）均**已在 MSRV 1.87.0 上用 `rustc +1.87.0 --edition 2021 -D warnings` 按 test 与非 test 两种 cfg 编译，且单测执行 5/5 通过**。在写此验证时还抓出并修掉了草稿中的两个问题（`let mut budget` 在非 test cfg 触发 `unused_mut` 违反 `-D warnings`，以及 `if candidate.capacity() >= required_growth` 漏 `else` 分支导致失败落入 `Done`）——这就是本版强制 MSRV 实编实跑的价值。

#### 2.2.1 常量与纯 checked 目标计算函数（便于纯函数溢出单测，零堆分配）

在常量区 `MIN_WAITER_CAPACITY`（已存在于现码，值 `4`）处合并为：

```rust
/// Gate `waiters` 最小容量下限（0→非满的起步档；与几何倍增 `2*cur_cap` 取 max）。
const MIN_WAITER_CAPACITY: usize = 4;
/// 单次 `prepare_waiter_spare` 入表尝试允许的最大连续 B4 失败重试次数。
/// 这是显式的「防忙旋/有界退避」可用性策略参数，**不由容量倍增推导、也不证明在对抗调度下不可达**
/// （见 §1 第 3 款「重试耗尽可用性策略」对无界并发竞争模型的诚实界定）。
const MAX_CAPACITY_GROWTH_RETRIES: usize = 64;

/// 纯 checked 目标计算（B1 快照目标与 B4 安装门槛共用同一公式）：
/// `max(cur_len + 1, 2 * cur_cap, MIN_WAITER_CAPACITY)`；任一加法/倍增溢出返回 `None`。
/// 显式 `?` 传播 `None`（严禁 `Option::max` 链掩盖 `None`、严禁 `saturating_*`）。
fn growth_target_checked(cur_len: usize, cur_cap: usize) -> Option<usize> {
    let need_one = cur_len.checked_add(1)?;
    let need_double = cur_cap.checked_mul(2)?;
    Some(need_one.max(need_double).max(MIN_WAITER_CAPACITY))
}
```

#### 2.2.2 `prepare_waiter_spare` 函数补丁与调用点匹配臂

新增/修改的 `Shared` 字段（均为普通私有字段，零公开 API 变更）：
- `Shared` 新增两个常驻 `AtomicUsize`：`waiter_growth_retry_total` 与 `waiter_growth_retire_total`（均用 `Relaxed`，只在 Gate CS 外累加，初值 0；内存开销各 `usize` 一个字宽）。
- `ZTestInfra`（`#[cfg(test)]` 专属）新增一个 `cap_max_retries_override: AtomicUsize`（初值 0 = 使用默认 `MAX_CAPACITY_GROWTH_RETRIES`）。

完整 `prepare_waiter_spare` 替换文本（返回 `bool`）：

```rust
/// B4 单次持锁结果（纯标量枚举，锁外决定释放 candidate 后的动作）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum B4Outcome {
    /// 已安装成功，或当前已无需安装（表已非满 / closed / stop / slot 已占）：锁外释放 candidate 后返回 `true`。
    Done,
    /// 表仍满且 candidate 实际容量 < `required_growth`：锁外丢弃 candidate 后进入受控重试计数。
    Retry,
}

/// 返回值语义：
/// - `true`：调用方 `continue 'lp1`（交 LP-1 用最新 Gate 状态重新分派——可 O(1) `push`、改选角色或正常 Exit）；
/// - `false`：连续 B4 重试达到策略上限，触发**非 panic 优雅退役**——调用方返回 `LoopAction::Exit` →
///   `StepFlow::ExitNormal` → 走 worker_loop 既有 `run_p6_prime_safe` 正常死前交接后干净 `return`
///   （OS 线程 `join` 结果为 `Ok(())`，不触发 L3 `resume_unwind`，不调用 `close()`）。
///
/// 全部返回路径均已释放 Gate guard；未采用候选与换出的旧 backing 一律在 Gate 锁外释放。
fn prepare_waiter_spare(shared: &Arc<Shared>, node: &WorkerNode) -> bool {
    let mut retries: usize = 0;
    loop {
        // ---- B1：快照预检（满表才继续；checked 溢出先显式 drop(g) 再走锁外静态字面量 panic） ----
        let snap_target = {
            let g = lock_gate(&shared.gate);
            if slot_of(node).is_some()
                || g.closed_g
                || node.stop.load(AtomicOrd::SeqCst)
                || g.waiters.len() < g.waiters.capacity()
            {
                None
            } else {
                match growth_target_checked(g.waiters.len(), g.waiters.capacity()) {
                    Some(t) => Some(t),
                    None => {
                        drop(g); // 先释放 Gate guard，杜绝持锁 panic 毒化 Mutex
                        panic!("scheduler waiter growth target checked arithmetic overflow");
                    }
                }
            }
        };
        let Some(target) = snap_target else {
            return true; // 状态已变：交 'lp1 重查 closed/stop/slot（closed/stop 在 LP-1 最优先）
        };

        // ---- B2/B3：完全不持锁区间分配；任何 try_reserve_exact Err 统一静态字面量 panic ----
        // 绝不匹配 TryReserveError 变体、不调用 nightly-only `.kind()`（TryReserveError 为私有字段 struct）。
        let mut candidate: Vec<Arc<WorkerNode>> = Vec::new();
        if try_reserve_outside_gate(&mut candidate, target).is_err() {
            drop_vec_after_gate_release(shared, candidate);
            panic_waiter_reserve_failed(); // 复用现码既有静态字面量 panic，文本逐字不变
        }

        #[cfg(test)]
        {
            // 既有锁外测试停靠缝（现码 :2492 邻域）：candidate 已备妥、重取 Gate 之前、不持任何锁。
            if shared.z_test.cap_prep_once.swap(false, AtomicOrd::Relaxed) {
                shared.z_test.cap_prep_dock.arm();
                shared.z_test.cap_prep_dock.park();
            }
        }

        // ---- B4：重取 Gate 重验证 + 实际容量几何门槛 ----
        let outcome = {
            let mut g = lock_gate(&shared.gate);
            if slot_of(node).is_some()
                || g.closed_g
                || node.stop.load(AtomicOrd::SeqCst)
                || g.waiters.len() < g.waiters.capacity()
            {
                drop(g);
                B4Outcome::Done
            } else {
                match growth_target_checked(g.waiters.len(), g.waiters.capacity()) {
                    Some(required_growth) => {
                        if candidate.capacity() >= required_growth {
                            let old_len = g.waiters.len();
                            candidate.append(&mut g.waiters);
                            debug_assert_eq!(candidate.len(), old_len);
                            std::mem::swap(&mut g.waiters, &mut candidate);
                            debug_assert_eq!(g.waiters.len(), old_len);
                            debug_assert!(candidate.is_empty());
                            debug_assert!(g.waiters.len() < g.waiters.capacity());
                            drop(g); // 先释放 Gate guard ⇒ candidate 现为换出的旧空 backing，随后锁外释放
                            B4Outcome::Done
                        } else {
                            // 候选不足：g.waiters 原封未动，candidate 仍为原候选 Vec（锁外释放后重试）
                            drop(g);
                            B4Outcome::Retry
                        }
                    }
                    None => {
                        drop(g); // 先释放 Gate guard 防毒化
                        panic!("scheduler waiter required growth capacity checked overflow");
                    }
                }
            }
        };

        // 此处 Gate 已释放：安装时 candidate 为旧 backing（空）、未安装时 candidate 为原候选（len=0）。
        if matches!(outcome, B4Outcome::Done) {
            drop_vec_after_gate_release(shared, candidate);
            return true;
        }

        // outcome == Retry：先锁外释放未采用 candidate，再做重试计数与退避（零锁内原子计数）。
        drop_vec_after_gate_release(shared, candidate);
        #[cfg(test)]
        shared
            .z_test
            .cap_retry_insufficient
            .fetch_add(1, AtomicOrd::Relaxed);
        shared
            .waiter_growth_retry_total
            .fetch_add(1, AtomicOrd::Relaxed);

        retries += 1;
        #[cfg(not(test))]
        let budget = MAX_CAPACITY_GROWTH_RETRIES;
        #[cfg(test)]
        let budget = match shared.z_test.cap_max_retries_override.load(AtomicOrd::Relaxed) {
            0 => MAX_CAPACITY_GROWTH_RETRIES,
            ov => ov,
        };
        if retries >= budget {
            // 可用性策略出口：非 panic 退役，由调用方走既有 StepFlow::ExitNormal 正常 P6′ 交接退出。
            shared
                .waiter_growth_retire_total
                .fetch_add(1, AtomicOrd::Relaxed);
            return false;
        }
        std::thread::yield_now(); // 让出 CPU 避免忙旋（不持任何锁）
    }
}
```

LP-3 调用点（现码 `LoopAction::PrepareCapacity` 匹配臂，`:2765–2770`）替换为（保留原码 `continue 'lp1;` 只重入 LP-1 内层循环，不重跑函数序言的 `reclaim_cancelled()`/`prune_top_tombstones()`/`worker_passes` 自增；该调用臂也已在本机 `rustc +1.87.0 -D warnings` 的 `'lp1: loop { return match action { ... } }` 结构中编译验证）：

```rust
LoopAction::PrepareCapacity => {
    // `action` 块已结束 ⇒ `g`（Gate guard）已 drop、无 State guard、无 StateStep 存活。
    if !prepare_waiter_spare(shared, node) {
        // 重试耗尽策略出口：非 panic 正常退出流（与 stop/close 的 StepFlow::ExitNormal 完全同路径）。
        return StepFlow::ExitNormal;
    }
    continue 'lp1;
}
```

> **与 `run_one_loop_step` 控制流的精确衔接**：现码尾部写法是 `'lp1: loop { ... return match action { ... } }`（`LoopAction::Exit` 臂直接 `return StepFlow::ExitNormal`）。因此当维护者批准 `R-NORMAL` 时，`false` 分支直接 `return StepFlow::ExitNormal`（上方代码块写法，与 `:2771` `LoopAction::Exit => return StepFlow::ExitNormal` 完全同效，且不触发 `continue 'lp1`）；若维护者批准的是 `R-L3`，则把 `if !prepare_waiter_spare(...)` 块替换为调用一个锁外 `panic!("scheduler waiter capacity growth retry budget exhausted")` 即可）。

---

## 3. 内存上界、复杂度证明与预注册（修订核心）

### 3.1 驻留内存与瞬时 candidate 内存严格分账（修正 v1 的量纲错误）

定义：
- `P_peak` = **峰值并发存活 worker 数**（同一时刻已成功 `spawn` 且 OS 线程尚未终止的全部 worker 数，含 Busy 执行回调、park 与转换中状态）。**与任务 `set_capacity` 完全无关**（消除 `registered workers` 歧义）。
- `C_peak` = 运行历史中 `g.waiters.capacity()` 的最大值；因为入表前 `len < capacity` 而 `len ≤ P_peak`，故有 `C_peak = O(P_peak)`（几何倍增下 `C_peak ≤ max(MIN_WAITER_CAPACITY, 2·P_peak)`）。
- `W_ptr = size_of::<Arc<WorkerNode>>()` = 每个槽位的指针字节数（64 位目标为 8 字节/槽；以下预算表按 8 字节/槽列出，32 位减半）。
- `cap_j` = 第 `j` 个并发候选 Vec 的实际 `capacity()`；`req_j` = 该候选在阶段 B 向 `try_reserve_exact` 请求的元素数（`req_j = target_j`）。

| 账目 | 精确定义与最坏上界 | 复杂度量级 | 释放时机 |
|---|---|---|---|
| **A. 驻留 installed backing（`g.waiters`）** | `g.waiters.capacity() × W_ptr ≤ C_peak × W_ptr` | **`O(C_peak)` = `O(P_peak)` 字节** | 安装交换后的旧 backing 于锁外 `drop`；最新驻留 backing 保留至 `Scheduler`/`Shared` drop（不主动 shrink） |
| **B. 安装交接瞬间新旧驻留并存** | 旧 backing 释放前的极短窗口内新旧两块 backing 短暂同时在堆上：`C_new + C_old ≤ 1.5 × C_new`（因安装门槛 `C_new ≥ 2·C_old` ⇒ `C_old ≤ C_new/2`） | **`O(C_peak)` = `O(P_peak)` 字节**（常数因子 ≤ 1.5） | 释放 Gate 后立即锁外释放旧 backing |
| **C. 并发阶段 B 未采用 candidate 的聚合瞬时内存** | 设同一时刻处于阶段 B（正在分配或持有 candidate 准备重入 B4）的线程数为 `K`（`K ≤ P_peak`，因为每个 OS 线程最多持有 1 个 candidate）。每个 candidate 的实际字节数为 `cap_j × W_ptr`，聚合瞬时额外字节为 Σ_{j=1..K} `cap_j × W_ptr`。当 `K ~ P_peak` 个 worker 同时看到 `capacity ~ P_peak` 的满表、各自请求约 `2 × P_peak` 槽位时，聚合瞬时占用最坏可达 **`Σ cap_j = O(P_peak²)` 槽位 = `O(P_peak²)` 字节**（64 位下约 `16 × P_peak²` 字节量级，另加分配器管理开销；若分配器超额返回，实际 `cap_j` 还随分配器超配额上浮） | **`O(P_peak²)` 字节（最坏）** —— v1 把「并发候选个数 O(P_peak)」误当「总字节 O(P_peak)」，此处正式纠正 | 每个候选在 B4 重验证后若未安装，立即在 Gate 锁外释放；安装成功的那个变成 A 项驻留 backing，其旧 backing 也在锁外释放 |

> **关键区分（消除一切混淆表述）**：
> - **驻留（retained）内存上界是 `O(P_peak)`**，这指长期留在 `g.waiters` 里的 backing；
> - **瞬时（transient）candidate 峰值为 `O(P_peak²)` 最坏**，这指多发布者同步 burst 时锁外同时存在的未采用候选总和。两者是不同账目，不可互相替代或合并写成一句 `O(P_peak)`。
> - 在满表 `capacity = C` 且所有并发发布者都看到满表时，各候选请求量均约 `2C`（`target = max(C+1, 2C, 4) = 2C`，对 `C ≥ 4`），因此按**请求字节**计的确定性预算是 `K × max(2C, 4) × W_ptr`；按**实际分配字节**计的账必须记录分配器真实返回的 `capacity()`（分配器可超额分配，公开契约无精确上限，因此预注册与压力测试中以**分配探针实测实际字节**为证据，不预设 `cap_j == req_j`）。

#### 3.1.1 支持资源包线（Supported Operating Envelope）与资源预算提案

本提案明确区分**驻留预算**与**瞬时 burst 预算**，并给出随包线绑定的建议支持包线（最终以 §3.3 尾延迟非劣门实测裁决；未测前全部标 `PROPOSED`）：

| 包线档位 | 包线条件（建议支持包线定义） | 驻留 backing 上界（64 位，`C_peak ≤ 2·P_peak`） | 同步 burst 最坏**请求字节**瞬时 candidate 预算（`P_peak` 个发布者同刻 burst，满表快照 `C = P_peak`，`target ≈ 2C`） | 定位 |
|---|---|---|---|---|
| **Tier S** | `P_peak ≤ 64` | `≤ 128 × 8 = 1 KiB`（`2*64*8`） | `64 × 128 × 8 = 65,536 B`（**64 KiB**） | 小并发支持包线 |
| **Tier M** | `P_peak ≤ 256` | `≤ 512 × 8 = 4 KiB` | `256 × 512 × 8 = 1,048,576 B`（**1 MiB**） | 中并发支持包线 |
| **Tier L** | `P_peak ≤ 1024` | `≤ 2048 × 8 = 16 KiB` | `1024 × 2048 × 8 = 16,777,216 B`（**16 MiB**） | 拟议**常规支持包线上限**（待 §3.3 尾延迟与 burst 资源证据裁决） |
| **Tier XL（压力专用，非默认生产支持包线）** | `P_peak ≤ 4096`（快照满表 `C = 4096`） | `≤ 8192 × 8 = 64 KiB` | `4096 × 8192 × 8 = 268,435,456 B`（**256 MiB**） | **仅作预注册压力/资源边界探针档**，测试宿主必须预留 ≥ `预算 + 余量` 的 commit/物理内存；不预先承诺 XL 档延迟非劣 |

> **预算口径说明与诚实边界**：
> 1. 上表「瞬时请求字节预算」是**同步最坏齐射的理论算式上界（requested bytes）**，**不是实测读数**；实际分配器超配会令其偏大，因此压力测试必须同时报告「requested bytes」「allocator-probe measured live bytes」「reserve failure 次数」。分配探针可用现有测试面 `#[global_allocator]`（`GateAllocProbe` 同源）扩展「非 Gate CS 的 candidate Vec reserve 字节」计数实现（属测试面探针，代码落地随实施批准一起提交）。
> 2. 在 Windows（物理 commit 受 pagefile 提交限额约束）或开启严格 overcommit 的 Linux 上，Tier XL（或极端宿主的 Tier L）同步齐射可能使部分 `try_reserve_exact` **真实返回 `Err`** —— 此时按 §1 第 4 款①，**失败的 worker 走 L3 死前交接并原样静态 panic 退出（fail-visible，绝不静默吞掉）**，而 Scheduler 与其余 worker 继续服务（终态矩阵第 1 行）。注意：**只有真实 reserve `Err` 或算术溢出走 L3；单纯的重试耗尽走第 3 款策略出口（默认 `R-NORMAL` 非 panic 优雅退役）**，两者后果分开披露。超出包线的同步齐射可能导致参与 burst 的部分 worker 退出；若宿主不可接受，须约束自身 worker 启动并发（应用侧错峰 spawn，而非框架内设隐藏 worker 上限或隐藏全局锁）。
> 3. **本轮明确不引入全局增长互斥锁 / 单一 in-flight grower**（维持维护者已接受的方向）。单 grower 只在未来**获授权的正式实测**证明 `O(P_peak²)` 瞬时在支持包线内不可接受时，才作为独立后续方案评估。

#### 3.1.2 同步 burst 测试与插桩计划（正确性测试与资源度量分离）

- **正确性 burst 测试（无时序判据，可在实现批准后先行合入 CI 跑绿）**：
  - 测试名（拟）：`z_cap_burst_many_publishers_full_table_synchronized`。
  - 场景：预热使 `g.waiters.capacity()` 停在确定档位（如 64），启动 `K = 64` 个真实 worker，用 `Barrier(K)` 与锁外测试闸让所有 `K` 个发布者在 `prepare_waiter_spare` 阶段 B **进入 reserve 后、重取 Gate 前**同时在闸外对齐（停靠点绝不放在 Gate CS 内），主线程确认 `K` 个线程全部到达对齐点后一次性放行 → 全部并发重入 B4。
  - 断言（全部确定性、非概率）：① 终态所有 `K` 个节点恰好入表各一次、无重复 `id`；② INV-SLOT；③ `len == K`（或减去明确 stop 的已知数）；④ `capacity() ≥ K` 且每次安装容量单调不减；⑤ owner/backup 合法性（INV-BACKUP）；⑥ 所有释放均发生在 Gate 锁外（沿用 `z_cap_5` 的 TLS Gate CS 深度 Drop 探针，断言 `fail == 0`）；⑦ 按 tag 隔离的 Gate CS 分配计数器在 burst 全程 **`Δalloc == 0 && Δdealloc == 0`**。
- **插桩指标定义（`#[cfg(test)]` 测试面计数器，代码随实施批准落地）**：
  - `cand_reserved_bytes_total` / `cand_actual_cap_bytes_total`：B2/B3 请求字节与 Ok 后实测 `candidate.capacity() * W_ptr`；
  - `cand_discarded_bytes_total`：B4 未采用 `candidate` 在锁外释放前累加的容量字节；
  - `cand_installed_moves_total`：每次安装累加 `old_len`；
  - `cand_reserve_failures_total` / `cand_reserve_attempts_total` / `cand_retry_count_total`：reserve 失败、总尝试与 B1→B4 未安装重试次数（另外 `Shared` 常驻 `waiter_growth_retry_total` / `waiter_growth_retire_total` 始终可观测）。
  - **peak RSS 测量（仅压力/预注册脚本在授权后执行，统一换算为 MiB，注意 OS 单位差异）**：Linux `ru_maxrss`（KiB）与 `/proc/self/status` `VmHWM`（kB）；macOS `ru_maxrss`（bytes）；Windows `GetProcessMemoryInfo` 的 `PeakWorkingSetSize`（bytes，仅在测试脚本锁外收尾阶段读取）。
  - 当前这些插桩计数器**尚未实现**，相应实测数值均为 **`UNVERIFIED`（无读数，未编造）**。

### 3.2 修正后的摊销证明（只依赖 B4 安装谓词与公开 `Vec` 语义，零 allocator/std 内部假设）

**删除 v1 的 P3 与 `{4,8,16…}` 离散格归纳。** 本证明不引用 `RawVec` 源码、不假设 `capacity() == target`、不假设分配器无超额分配、也不依赖特定 Rust 工具链内部实现（跨 MSRV 1.87 成立）。

**仅用两条公开契约与算法事实：**
- **事实 F1（`Vec` 公开行为）**：`candidate.append(&mut g.waiters)` 将 `g.waiters` 的全部元素按原顺序追加到当前为空的 `candidate` 末尾。append 后、`swap` 前：`candidate.len() == old_len`（`old_len` 为 append 前 `g.waiters.len()`），`candidate.capacity()` 在已满足 `candidate.capacity() ≥ required_growth ≥ old_len` 时**不变**，`g.waiters` 变为空（`len = 0`）。随后 `mem::swap(&mut g.waiters, &mut candidate)` 后：**`g.waiters.len() == old_len`**，**新 `g.waiters.capacity() =` swap 前 `candidate.capacity()`**（记为 `C_new_actual`）。
- **事实 F2（B4 安装谓词，仅满表分支）**：任何一次成功安装（走 `swap`）发生时，必有：
  1. 安装前 `g.waiters` 满表：`old_len == C_old`（`C_old` 为被替换的旧 `capacity`）；
  2. `C_new_actual = candidate.capacity() ≥ required_growth`，而 B4 在同一 Gate 锁内用 checked 算术算出 `required_growth`（满表下等于 `max(C_old+1, 2*C_old, 4)`）⇒ **`C_new_actual ≥ max(2·C_old, 4)`**，即 `C_new_actual ≥ 2·C_old` 且 `C_new_actual > C_old`（严格增长）。

**记号**：令成功安装序列为第 `1..m` 次，第 `k` 次安装前旧容量为 `C_{k-1}`（初始 `C_0 = 0`）、安装后新容量为 `C_k`（`C_k = C_new_actual`）。由 F2，对 `k = 1` 有 `C_1 ≥ 4`；对 `k ≥ 2`（若 `C_{k-1} ≥ 4`）有 `C_k ≥ 2·C_{k-1}`（初始 `C_0 = 0` 时 `C_1 ≥ 4 > 2·C_0` 同样成立）。故全部 `k ≥ 1` 统一满足 **`C_k ≥ 2·C_{k-1}`**，且安装本身不改变表长。

**定理 T1（相邻安装区间的摊销搬移上界：每段区间 `≤ 2` 次搬移/次普通入表 `push`）**
定义区间 `I_k`（`k = 2..m`）为「第 `k-1` 次安装完成时刻」到「第 `k` 次安装开始时刻」之间的区间（Gate 互斥串行化）：
1. 区间 `I_k` 内没有任何 `swap`，普通 `push` 只在 `len < capacity` 时执行、不改变 `capacity`，因此整个 `I_k` 内 `capacity` 恒等于 `C_{k-1}`；区间起点 `len = C_{k-2}`（安装 `k-1` 不改 `len`），终点 `len = C_{k-1}`（满表）。
2. 记区间 `I_k` 内普通 `push` 次数为 `N_push(I_k)`、摘除次数为 `N_remove(I_k) ≥ 0`，则 `N_push(I_k) - N_remove(I_k) = C_{k-1} - C_{k-2}` ⇒ **`N_push(I_k) ≥ C_{k-1} - C_{k-2} ≥ C_{k-1} / 2`**（由 `C_{k-1} ≥ 2·C_{k-2}`）。
3. 区间 `I_k` 终点处第 `k` 次安装搬移的指针数为 `moves_k = C_{k-1}`。故 **`moves_k / N_push(I_k) ≤ 2`**（对任意 `swap_remove` churn 比例均成立）。
4. 初始区间 `I_1`：起点 `len` 从初始值增长到 `C_0`，首次安装搬移量为 `C_0`（现码 `GateState` 初始 `Vec::new()` 容量 `C_0 = 0` ⇒ 首次安装搬移 **0** 个指针）。尾部区间 `I_tail`（最后一次安装之后）只发生普通 O(1) `push` 和 `swap_remove`，**Gate CS 内搬移量为 0**。

**推论（生命周期累计 Gate CS 指针搬移总量 `O(C_peak)`）**
由 `C_{k-1} ≤ C_k / 2` 及容量严格单调递增，对每个 `k = 1..m` 有 `C_{k-1} ≤ C_m / 2^{m-k+1}`。因此全生命周期在 Gate CS 内搬移的总指针数：
`M_total = Σ_{k=1}^{m} C_{k-1} ≤ C_m · Σ_{j=1}^{m} 2^{-j} < C_m`。
即 **生命周期内 Gate CS 累计指针搬移总数严格小于最终一次安装后的 backing 容量 `C_m`（`M_total < C_m ≤ C_peak`）**。失败候选在锁外释放，对 `M_total` 的贡献为 0；重试预算常量（`MAX_CAPACITY_GROWTH_RETRIES` 及 `R-NORMAL`/`R-L3` 退役策略）只约束未安装重试的终止性，不改变上述对成功安装序列的结论。

**规范级结论（写入 §1 第 6 款的依据）**：
1. 单次安装临界区瞬时工作量为 **`O(当前 waiter 数)`**，不宣称单次 O(1)；
2. 摊销到每次成功入表的 Gate CS 额外指针搬移为 **`O(1)`（严格界 ≤ 2 次/入表）**，由 B4 锁内 `required_growth` 谓词保证，不依赖 allocator 或 std 内部实现；生命周期总搬移 `< C_m` 次指针移动（`O(P_peak)`）；
3. 摊销 O(1) **不构成**单次临界区时长上界，尾延迟约束由 §3.3 预注册判据承担。

### 3.3 扩容尾延迟与 `O(n)` 持锁预注册场景（补全 A3；`FROZEN-PENDING / BLOCKED-BY-AUTH`，本轮零采数）

> **正典锚点**：本节是对 `z-canonical.md` §9.5（`:1309–1351`，状态 `FROZEN-PENDING`）的**独立候选增补提案**。它不修改 `z-canonical.md` 或 `unified-prereg-r4.md` 冻结文本。全部统计参数**原样继承** §9.5 既有值：`MDE_log = ln(1.05) = 0.04879`、12 blocks、配对 log-ratio 95% CI、INCONCLUSIVE 处置、`>15%` 回退规则、pilot 前置（`G-R52-3` 2 blocks MAD ≤ MDE_log/2）、**D-Z2 非劣硬门**（非劣 CI 越上界 ⇒ 优化或回退）。本文不新增任何自由统计参数。

#### 3.3.1 负载矩阵（M-CAP-LAT）

- **waiter 数台阶 `N`**：`N ∈ {4, 8, 16, 64, 256, 1024}`；另设压力边界点 `N_stress = 4096`（标 `STRESS-ONLY`，单独报告，不与常规包线混合做非劣）。
- **同步 burst 发布者数 `B`**：`B ∈ {2, 8, 32, 64}`（另在 `N ≥ 256` 档加测 `B = N` 的「全员同时重入」极限同步档）。
- **重入同步机制（零锁内停靠）**：锁外 `Barrier`/`SettleGate` 放在阶段 B `try_reserve_exact` 之后、重取 Gate 之前的**锁外点**（可复用现成 `cap_prep_dock` 扩展多线程模式，或独立 `#[cfg(test)]` Barrier），使 `B` 个 publisher 各自完成锁外分配后集中重入 Gate。停靠点绝不放在 Gate CS 内。
- **背景干扰模式 `L_mode`**：
  - `L0`：纯 burst（隔离单次 `append` CS 成本）；
  - `L1`：并发 `cancel` 背景流（含非最早 deadline 取消以覆盖 CD-2 通知）；
  - `L2`：并发 `WorkerHandle` drop（stop P4′）与 respawn 流（触发 `wait_slot` 摘槽 `swap_remove` 与 E3 `reconcile_backup`）；
  - `L3`：并发 `close()` P5′ 阶段窗（该格只跑正确性/退出收敛与单臂延迟分布，不做 Y↔Z 非劣配对——Y 侧语义不同处单独说明）。

#### 3.3.2 测量指标与零扰动插桩要求

| 指标 ID（拟并入 §9.5 扩展编号 `M-CAP-*`） | 指标 | 精确定义与采集方法（Gate CS 内零分配） |
|---|---|---|
| `M-CAP-1` | **Gate 等待时间与持有时间**（分层：普通 push CS / `append` 安装 CS / `notify_four_sites` CS / close P5′ CS） | 进入 `lock_gate` 前后与 guard drop 前后记 `t_lock_req`/`t_acq`/`t_rel`；写入**预分配固定容量环形缓冲**（缓冲在进入测量窗前一次性分配，Gate CS 内只做原子 index 递增 + 槽位写标量，**零堆分配、零格式化、零 IO**） |
| `M-CAP-2` | **`append` 安装搬移规模与单次 hold 对应关系** | 每次安装记录 `old_len`、`C_old`、`C_new_actual`、`required_growth`、本次安装前累计 `retries`（关联到单次重试策略观察），与该次 `hold` 写同一记录槽 |
| `M-CAP-3` | **`cancel` 尾延迟（拆两段）** | (a) **线性化延迟**：`cancel_inner` 入口到 CAS 完成；(b) **通知完成延迟**：`cancel_inner` 入口到 `notify_four_sites` Gate guard 释放后。两段分别报 p50/p95/p99/p99.9/max 与 N，并给出「CAS 完成 → 通知完成」差值分布（暴露 cancel 因安装 `append` 被堵的排队时长） |
| `M-CAP-4` | **register-to-park 与提交延迟** | 注册提交延迟：`try_after` 入口 → 返回 `TaskHandle`；register-to-park 延迟：注册站点 1 Gate CS 释放时刻 → 目标 worker 在 H2 读到新锚或进入下一轮 H5 `park` 前的时刻（停靠钩限定相位防跨轮串扰） |
| `M-CAP-5` | **候选分配/丢弃、重试与退役计数** | 输出 §3.1.2 计数器：`waiter_growth_retry_total`（重试次数）、`waiter_growth_retire_total`（重试预算耗尽后按所选策略发生的退役次数——`R-NORMAL` 下为非 panic 退役计数，`R-L3` 下对应 L3 计数；正确性常规包线测试预期 0，压力测试如实记录）与 `cand_reserve_failures_total` |
| `M-CAP-6` | **峰值 RSS / 提交内存峰值** | 每轮负载前读基线、burst 结束后记录进程峰值 RSS（统一换算 MiB 并注明采集 API 与 OS 单位），仅作报告指标 |
| `M-CAP-7` | **多发布者同步 burst 延迟分位数** | 每档报 Gate wait p50/p95/p99/p99.9/max、安装 hold p50/p95/p99/p99.9/max、cancel 两段 p50/p95/p99/p99.9/max；max 一律标注「观测极值，非数学最坏界限」 |

#### 3.3.3 非劣判据与包线绑定（含最大规模尾延迟）

- **配对设计**：`Y ↔ Z` 配对 AB/BA 轮换 ≥ 12 有效 blocks，统计口径继承 `MDE_log = 0.04879`、配对 log-ratio 95% CI 与 §9.5 `G-R52-1..5` 采集前门。
- **硬非劣判据**：
  1. **`M-CAP-3` cancel 尾延迟**（两段各自）与 **`M-CAP-1` Gate wait/hold 尾延迟**：`Gate wait p99`、`安装 hold p99`、`cancel 通知完成 p99` 的配对 log-ratio 95% CI **上界不得超过 `MDE_log`**。CI 越上界 ⇒ 按 D-Z2 处置（优化或回退）；CI 跨 0 或判别力不足 ⇒ `INCONCLUSIVE`。
  2. **最大包线规模（`N = 1024`，及 stress-only `N = 4096` 单列）非劣门**：Tier S/M/L 各最大规模档必须单独满足上述 `p99` 非劣门；`N = 4096` 未过非劣不得纳入支持包线。

---

## 4. 判别测试与变异映射（A1 / A2 / A3 与 05:36 review 覆盖）

> 下列测试均不依赖时序睡眠作为判据（仅用 Condvar/`recv_timeout` 作防挂死超时保护）。代码实施随设计批准在同一实施 commit 落地；当前状态全部为 **`PENDING DESIGN APPROVAL / 未实施`**。
> 特别说明：`z_cap_12` 在 05:36 的 v3 评审前**已先在独立 MSRV 1.87 验证程序中对同一 `prepare_waiter_spare` 代码块（预算 override 设为 3、3 轮真实锁外 Condvar 停靠 + 主线程扩表竞争）实测执行通过**，验证了「3 次失败后精确 `retries == 3`、返回非 panic 正常退出流、零 panic、Gate 未毒化」。下列测试是把它移植到真实 `Scheduler` 内（测真实 `worker_loop`/`run_p6_prime_safe` 交接与 `JoinHandle` 结果）。

| 测试 ID（拟名） | 验证目标 | 精确构造与判别断言 | 对应变异（改坏→必红） |
|---|---|---|---|
| `z_cap_10_b4_rejects_sub_doubling_candidate_even_when_fits` | **A1 核心判别**：B4 不能只看 `>= len+1`，必须拒绝容量够装但不够翻倍的 candidate | 复用现码**已存在**的锁外停靠缝 `cap_prep_once`/`cap_prep_dock`（`:2492` 邻域，位于阶段 B 锁外、重取 Gate 前）：1) 预置 `g.waiters` 容量 10 并填满 `len = 10`；2) 置 `cap_prep_once = true`，worker P 在阶段 B 备好 `target = 20` 的 candidate 后停在 dock；3) 主线程（此时 P 不持任何锁）在 Gate 锁内扩 `g.waiters` 到容量 16 并填满 `len = 16`（满表）；4) 置 `cap_prep_once = false` 防止重试轮再次停靠，放行 P。此时 P 的 candidate `capacity() = 20` **满足旧门槛 `>= len+1 = 17`，但不满足新门槛 `< required_growth = 32`**。断言：P 未安装旧候选（`cap_retry_insufficient == 1`、旧 backing 未在 B4 释放前被替换）、随后重试以 `target >= 32` 新候选成功安装使 `capacity() >= 32`；全程 INV-SLOT 与无重复。 | `M-B4-DOUBLE`：把 `growth_target_checked` 中的 `cur_cap.checked_mul(2)` 改为 `cur_cap.checked_add(0)`（并去掉 `max` 影响或构造 `cur_len = cur_cap = 16` 使结果仍退化为 `17`：改 `growth_target_checked` 返回 `need_one` 直取）⇒ 首次 B4 安装 `cap=20`（`20 >= 17`）⇒ `cap_retry_insufficient == 1` 断言红（改为 `== 0`） |
| `z_cap_11_growth_checked_arithmetic_rejects_overflow_no_saturate` | **A1.4 禁 saturating + 锁外失败** | ① 纯函数单测：`growth_target_checked(usize::MAX, usize::MAX)`、`(4, usize::MAX/2 + 1)` 返回 `None`；`(0, 0) == Some(4)`、`(4, 4) == Some(8)`、`(16, 16) == Some(32)`（**本断言已在 MSRV 1.87 验证程序实跑通过**）。② 协议层测试纯 `prepare_waiter_spare` 溢出臂：通过测试缝构造 `cur_cap` 边界输入的纯函数 helper 或直接单测 `growth_target_checked` + 源码审查；对 B2 的 `Err` 臂沿用现码 `reserve_overflow_inject`（`:2457` 设 `target = usize::MAX` 真实触发 `try_reserve_exact` 的 `CapacityOverflow`）→ 断言触发静态字面量 panic、消息精确等于现码 `panic_waiter_reserve_failed()` 文本、Gate `is_poisoned() == false`、L3 原 payload 经 `resume_unwind` 重抛（与既有 `z_cap_7` 完全一致，证明**统一 `Err(_)` 处理不破现测试**）。测试若需分类「算术溢出」与「reserve 失败」，用项目自有 `#[cfg(test)] enum InjectPrepFault { TargetOverflow, ReserveFailure }` 测试私有枚举注入，不碰 std `TryReserveErrorKind`。 | `M-SATURATE`：把 `checked_mul` 换回 `saturating_mul`（并相应去掉 `?`）⇒ `growth_target_checked(4, usize::MAX/2+1)` 返回 `Some(usize::MAX)` ⇒ 纯函数断言 `== None` 必红。 |
| `z_cap_12_bounded_retry_exhaustion_policy_normal_exit`（若维护者选 `R-L3` 则为 `_policy_l3`） | **05:36 项 3：可用性策略确定性验证 + 可观测计数/诊断**（默认按推荐的 `R-NORMAL` 写） | 1) 创建 `Arc<Scheduler>` 并保留**另一个正常 worker `h_keep` 存活**（验证退役单个 worker 不影响服务）；预置 `g.waiters` 满表。2) 设置 `z_test.cap_max_retries_override = 3`，`cap_prep_once = true` 并用条件变量握手循环 3 轮：每轮等 P 停在锁外 `cap_prep_dock` → 主线程扩满 `g.waiters` 容量到足够大使 `required_growth` 超过 P 的候选 → 放行 P。3) 断言：`waiter_growth_retry_total` 精确 `== 3`（且第 3 次后不再 reserve）；P 经 `StepFlow::ExitNormal` 走 `run_p6_prime_safe`（`z_test.p6_exit_handoff_total` +1）退出，提取 `JoinHandle` 结果为 **`Ok(())`**（非 panic）；`waiter_growth_retire_total == 1`；`sched.worker_panic_count() == 0`（零 `panic_count` 增量）；Gate `!is_poisoned()`。4) 继续向调度器注册一个到期任务，断言仍由存活 worker `h_keep` 或 `sched.tick()` 正常执行（证明服务未中断）；随后 `h_keep.join()` 干净收尾。**若维护者批 `R-L3`**：同一构造断言改为 `JoinHandle` 结果为 `Err(payload)` 且 payload 为静态字面量 `"scheduler waiter capacity growth retry budget exhausted"`，`waiter_growth_retire_total` 语义同步替换为 L3 计数说明。 | `M-RETRY-UNBOUNDED`：删除 `if retries >= budget { ... return false; }` ⇒ worker 永不退役，测试主线程用 `recv_timeout` 收到超时后 `stop` 掉 worker 并报失败红。`M-RETRY-WRONG-BRANCH`：把 `Retry` 分支的 `retries += 1` 移到 B1 成功进入时 ⇒ B1 快照计数与 B4 失败计数分离，计数断言红。`M-RETRY-PANIC-EXIT`：把 `return false` 偷改成 `panic!` ⇒ `JoinHandle` 变 `Err` ⇒ `Ok(())` 断言必红。 |
| `z_cap_try_reserve_stable_signature` | **05:36 项 1 防回归**：`TryReserveError` 不分解、不调 `kind()` | 编译期即保证（代码不含 `TryReserveError::` 与 `.kind()`），配合 `cargo +1.87.0 check -p udf-std-ext` 与 CI MSRV 1.87 job 实跑通过。 | 任何加回 `TryReserveError::CapacityOverflow` / `.kind()` 的改动在 MSRV 1.87 直接 E0599 编译红（已在本机 `rustc +1.87.0` 复现证实）。 |
| `z_cap_burst_many_publishers_full_table_synchronized` | **A2/A3 同步 burst 正确性与锁内零分配/锁外释放** | 见 §3.1.2 的 `K = 64` 全齐射测试；断言零重复、INV-SLOT、容量单调不减、Drop 探针 `fail == 0`、按 tag 的 Gate CS `Δalloc == 0 && Δdealloc == 0`。 | `M-GATE-ALLOC-IN-INSTALL`：在 B4 `candidate` 不足时改为持锁执行一次兜底 `reserve`/`push` ⇒ tag 分配计数器 `> 0` ⇒ 必红。 |
| `z_cap_interleave_cancel_close_stop_exit_matrix` | **B 节取消与关闭/停止/退出交错确定性覆盖** | 见 `z-s9-contract-review-52-109.md` §3.3 的确定性测试清单。 | 对应各测试注明的门控撤销变异。 |

---

## 5. 五道门禁分离状态表（禁止跨门混推）

| 门禁 | 当前独立状态 | 证据与缺口说明 |
|---|---|---|
| **Design** | `PROPOSED v3 — 待维护者复核` | 已按 05:36 review 修订 `TryReserveError` 处理、撤回 `2^32` 理由并给出显式重试耗尽策略选择（`R-NORMAL` 推荐 / `R-L3` 备选）。未获批前不生效。 |
| **Implementation** | `PARTIAL（相对候选 v3 规范）` | 生产代码仍保持 `3400817` 版本（本轮按指示未改产品代码）：B1 `saturating_mul`（`:2443`）、B4 仅 `>= len+1`（`:2515–2522`）、无重试预算与计数器（`:2522–2530`）+ `generation += 1` 溢出策略缺失（`C1`）+ `WorkerId` `fetch_add` 回绕（`C2`）。补丁文本在 §2.2 待批，**已用 `rustc +1.87.0 -D warnings` 在独立验证程序中实编实跑验证**。 |
| **Correctness / Test** | `PASS（针对当前实现 3400817 既有套件）+ PROVEN-IN-HARNESS (MSRV 1.87) / PENDING（针对 scheduler 内集成测试）` | 补丁代码块与 3 轮 B4 重试耗尽逻辑在 MSRV 1.87 独立程序 5/5 单测通过；§4 的在真实 `Scheduler` 内集成测试 `z_cap_10..12`、burst 测试与取消交错新测试**尚未实施**，绝不把 CI 绿当成新设计的验收。 |
| **Performance** | `BLOCKED-BY-AUTH / UNVERIFIED` | 预注册计划已补全（§3.3），但零正式采数、零延迟/RSS 读数；支持包线 `P_peak ≤ 1024` 仅为待证预算提案。 |
| **Security** | `UNCHANGED-BY-DESIGN / NOT-A-NEW-AUDIT` | 未引入新 crate、新 FFI、公开 API 或网络/文件权限面；未单独做安全渗透/审计签字。 |

---

## 6. 生效与回填记录（维护者批准后方可填写）

- **当前状态**：`PROPOSED`（维护者未批准；**禁止**擅自在获批前把本节改为 `APPROVED`）。
- 待维护者批准后回填：批准日期、维护者批准评论 URL / comment ID、生效版本号（对应 crate 版本或 tag）、本文件冻结版 SHA256（届时**另建**独立正式 `SHA256SUMS` 文件记录已批准文件哈希，历史冻结 `SHA256SUMS*` 与开发期 `SHA256SUMS-gate-supplement` 保持历史只读不改写）。
