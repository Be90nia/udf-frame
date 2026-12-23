# 独立规范补充提案 v2：Wake Gate CS 白名单与 `waiters` backing 容量所有权（§1.2 补充）

- **文档状态**：`PROPOSED v2（待维护者批准生效）` —— 本文件为独立补充提案，**不构成已生效规范**。
- **修订依据**：维护者 2026-12-23 03:57–04:01Z 审查意见（#337 中文长评 A1/A2/A3 与英文修订稿 §1–§3）及 PR #338 review（04:00:47Z，`CHANGES REQUIRED`）第 1–3、5 项。
- **与冻结正典的关系**：本文件是对 `z-canonical.md` §1.2 的**候选增补**。`z-canonical.md`、`INDEX.md`、`MANIFEST.md` 与所有既有冻结 `SHA256SUMS*` 均保持**零字节改动**。本文件获维护者批准前，冻结正典 §1.2 原文不动；获批后的生效版本、生效日期与生效 commit 回填于第 6 节。
- **关联独立文件**：
  - `z-s9-contract-review-52-109.md`（`#52/#109` 合同差异逐条审阅与独立决策记录）；
  - `z-337-design-closure-supplement.md`（`generation`/`WorkerId` 耗尽规则、统一终态矩阵与 `#337` 三方案完整对照）。
  - 三份提案的哈希单列于同目录**非冻结**文件 `SHA256SUMS-gate-supplement`（本提案自己的清单，不替代任何历史 SUMS）。
- **五道门禁严格分离**：Design / Implementation / Correctness-Test / Performance / Security 各自独立判定，当前状态见第 5 节。CI 绿与 mutation 绿**只是既有实现的证据**，不代表本设计已批准或性能/合同已兼容。

---

## 1. §1.2 候选增补文本（Gate CS 白名单与容量所有权）

> **§1.2 白名单（现行）：**
> - 允许：写原子量、改普通字段、写/读 `waiters`（`push`/`swap_remove`/`pop`）、检查 `Option`、复制 `u8`/`usize`/`bool` 标量、调用纯比较器、调用 `thread::Thread::unpark`（通过引用，不 `clone` `Arc`、不分配）。
> - 禁止：任何 `Mutex`/`Condvar` 锁、回调执行、I/O、格式化、`Vec` backing **分配或释放**、任何堆分配、可能 panic 的索引访问（索引类必须用 `get`/`get_mut` 或有显式长度上界证明的下标）、循环次数不可控的迭代（≤2 次固定上界循环允许）。
> - **`Drop` 禁令**：Gate CS 内**禁止触发任何用户回调闭包或捕获环境的 `Drop`**。所有 `Arc`/`Box`/容器 backing 的析构必须发生在释放 Gate guard 之后。
>
> **（候选增补）`waiters` backing 容量与增长六款：**
>
> 1. **零容量插入前提（普通 `push`）**：`g.waiters.push(node)` 仅允许在**同一 Gate 临界区内**已经证明 `g.waiters.len() < g.waiters.capacity()` 时执行。此分支下 `push` 为纯内存指针写，**严格 O(1)**、零分配、零释放。`wait_slot` 写入与 `push` 在同一 Gate CS 内完成，保持 INV-SLOT（`waiters[i].wait_slot == i` 且 `g.waiters.len() == 表中节点数`）。
> 2. **Gate CS 零分配零释放（含扩容安装）**：Gate CS 内禁止任何 backing 分配与释放。因此：① `waiters.push` 只能在满足第 1 款时调用；② `mem::swap`/`append` 交换出的**旧 backing Vec** 不得留在 Gate guard 作用域内析构，必须在释放 Gate guard 后于锁外 drop；③ 阶段 B 产生的**未采用或候选不足被丢弃的 candidate Vec** 一律先释放 Gate guard、再于锁外 drop；④ `waiters` 永不执行 Gate 内 `shrink_to*`。
> 3. **无固定 worker 上限前提下的两阶段容量增长**：worker 数量不设硬编码上限；`set_capacity` 只限制**任务注册条数**（#56/#58），**绝不**作为 worker/waiter 上限。`waiters` 容量不足时走可重试的两阶段协议：
>    - **B1 快照预检（持 Gate）**：先读 `cur_len = g.waiters.len()`、`cur_cap = g.waiters.capacity()`。若 `cur_len < cur_cap`（或已无需入表/closed/stop/slot 已占用），立即释放 Gate 返回，不进入分配。仅当 `cur_len == cur_cap`（满表）时，用 **`checked_add` / `checked_mul`**（**禁用 `saturating_*`**）计算快照目标 `target = max(cur_len.checked_add(1), cur_cap.checked_mul(2), MIN_WAITER_CAPACITY)`（其中 `MIN_WAITER_CAPACITY = 4`）。checked 算术返回 `None` 表示溢出 ⇒ 先释放 Gate guard、确认不持任何锁，再触发静态字面量 panic 走既有 L3 失败路径（第 4 款），绝不把溢出压成假几何容量。
>    - **B2/B3 锁外候选准备（不持 Gate、不持 State 锁）**：`Vec::new()` 后调用 `try_reserve_exact(target)`（`Vec::new()` 的 `len=0`，故请求量恰为 `target` 槽位）。**公开 API 契约仅保证 `capacity() ≥ 请求量`，本设计不以任何工具链 `RawVec`/分配器内部行为推断 `capacity() == target`**。`try_reserve_exact` 返回 `Err(TryReserveError)` ⇒ 不持任何锁，按 `TryReserveError` 类型区分「容量算术溢出」与「分配器返回错误」，统一触发**静态字面量** panic（禁带动态格式化字符串以减少 panic 路径分配面）进入既有 L3 → P6′ 死前交接 → `resume_unwind` 原 payload 路径。阶段 B 全程无忙等、无 Gate 锁、无 Condvar 等待。
>    - **B4 持锁重验证与实际容量几何门槛（重取 Gate）**：重取 Gate 后必须全部按**当前** Gate 状态重验证，丢弃 B1 的一切角色/身份缓存，但仍保留本次调用的 `node` 参数与 `try_spawn` 时的引用：
>      1. **槽位/生命周期重验证**：若 `node` 已不需要入表（`node.stop == true`、`g.closed_g == true`、`slot_of(node).is_some()` 或阶段 B 已退出本发布意图）⇒ 释放 Gate guard、锁外 `drop(candidate)` 后返回，不发布。
>      2. **已有空间早退**：若 `g.waiters.len() < g.waiters.capacity()`（并发安装或消费已腾出空间）⇒ 释放 Gate guard、锁外 `drop(candidate)` 后返回（回到 LP-3 走第 1 款 O(1) `push`）。
>      3. **满表几何安装门槛（核心修订，替代 v1 的 `>= len+1` 与离散格证明）**：当前表满（`cur_len = g.waiters.len() == g.waiters.capacity()`），在锁内用 **checked 算术**计算本次安装所替换 backing 的几何门槛：
>         `required_growth = max(cur_len.checked_add(1)?, cur_cap.checked_mul(2)?, MIN_WAITER_CAPACITY)`（`cur_cap == cur_len` 时数值上即 `max(2*cur_cap, 4)`）。
>         - 若 checked 算术溢出 ⇒ 先 `drop(g)`（释放 Gate 锁，使 mutex 不被 panic 毒化）并确认不持 State 锁，再触发静态字面量 panic 进入 L3；
>         - 仅当 **`candidate.capacity() >= required_growth`** 时允许安装：执行 `candidate.append(&mut g.waiters)`（空 `candidate` 搬走全部 `cur_len` 个指针、原序保持、零分配零析构）→ `mem::swap(&mut g.waiters, &mut candidate)` → `drop(g)`（释放 Gate）→ `drop(candidate)`（旧 backing 在锁外释放）；
>         - **若 `candidate.capacity() < required_growth`**：不得安装。释放 Gate guard `drop(g)`、在锁外 `drop(candidate)`（丢弃的候选在 Gate 内搬移指针数为 **0**），随后重入 B1 重试。
>    - **有界重试（Bounded Retry）**：同一入表尝试的 B1→B4 循环上限 `MAX_CAPACITY_GROWTH_ATTEMPTS = 32`（实现侧每次进入 B2 自增 `attempts`，`attempts > 32` 时停止分配）。超过上限说明极端并发下几何扩容持续被更高的并发安装超越 ⇒ 释放所有锁后触发静态字面量 panic 进入 L3 fail-visible 路径（**绝不无限重试、绝不在 Gate 内等待、绝不忙旋**）。
> 4. **失败与溢出路径白名单兼容性**：第 3 款所有 reserve 失败、checked 溢出、重试耗尽 panic 均发生在**释放 Gate 与 State guard 之后**的锁外代码中，由静态 `&'static str` 字面量触发（不执行 `format!`/字符串拼接分配），被 worker 循环外层既有 L3 `catch_unwind`（覆盖整个 `run_one_loop_step`）捕获：先调 `run_p6_prime_safe` 死前交接，再 `resume_unwind` 原 payload。L3 死前交接内部二次 panic 或交接后自洽校验失败则统一 `std::process::abort()`（见终态矩阵第 3 行）。原 payload 不经锁内析构。
> 5. **驻留与临时内存分账**：`waiters` 驻留 backing 保留至 `Scheduler`/`Shared` drop，不设 Gate 内 shrink；驻留上界与并发未采用候选瞬时上界**严格分开记账**，禁止混写（详见 §3.1）。`set_capacity` 与 worker 数无关。
> 6. **复杂度双层披露（瞬时 ≠ 摊销，摊销 ≠ 尾延迟）**：
>    - **普通 `push`**：单次最坏 `O(1)`。
>    - **单次扩容安装（瞬时最坏）**：`candidate.append(&mut g.waiters)` 在 Gate CS 内搬移 `old_len = 当前 waiter 数` 个指针，故单次安装临界区的工作量为 **O(当前 waiter 数)**。指针搬移本身不分配内存，但**「零分配」不等于「O(1)」，也不等于「该临界区无持锁时延成本」**。一次 O(n) 安装会阻塞并发的 `cancel`（CD-1 批准后）、`register` 站点 1、P4′ stop、P5′ close 与 worker LP-1/LP-2/H3 等所有 Gate 参与者。
>    - **生命周期摊销**：在 B4 第 3 款实际安装门槛下可证摊销 `O(1)`（证明见 §3.2）。**摊销 O(1) 不建立单次临界区时长上界**，尾延迟必须由 §3.3 的预注册负载与尾延迟非劣判据验证（Performance gate 当前 `BLOCKED-BY-AUTH / UNVERIFIED`）。

---

## 2. 两阶段实现映射：当前代码 vs 拟修订补丁

源码基线：commit `3400817`（本 PR 最近全 CI 绿的代码状态）及 `543963e`（其上纯新增 3 个提案文档，生产代码与 `3400817` 逐字节相同）。下文行号均以 `scheduler.rs` 在该提交的行号为准。

### 2.1 当前实现状态映射（Implementation gate：部分满足候选设计，存在 3 处待修订差异）

| 阶段 | 当前源码位置与行为 | 与 §1 候选规范的差异（如实披露） |
|---|---|---|
| B1 预检与快照 | `prepare_waiter_spare`（`:2422`）：锁内快照四支 OR（`slot_of(node).is_some() || g.closed_g || node.stop || g.waiters.len() < g.waiters.capacity()`）在 `:2425–2429` 直接 `return`；`:2434` `snap_len`；`:2435` 用 **`snap_len.saturating_add(1).max(snap_cap.saturating_mul(2)).max(4)`** | **差异 1**：当前使用 `saturating_add`/`saturating_mul`（把溢出静默压成 `usize::MAX`），不符合第 1 款「checked 算术、禁 saturating、溢出先解锁走静态 panic」要求。 |
| B2/B3 锁外 reserve | 释放 `g` 后 `Vec::new()` + `try_reserve_exact(target)`（`:2444–2453` 邻域）：非持锁区间分配，`TryReserveError` 转静态字面量 panic | 符合「Gate/State 锁外分配」；B4 重入前无锁。 |
| B4 重验证 | 重取 `g` 后按当前状态重查 `slot_of`/`closed_g`/`node.stop`/非空槽（`:2500–2509`）与 `candidate.capacity() < old_len + 1`（`:2512`） | **差异 2**：当前门槛是 `candidate.capacity() >= old_len + 1`（只够装一个元素），未校验 `>= 2 * current_capacity` 的几何倍增门槛；当并发状态使表仍满但容量基数已变时，`>= len+1` 不足以证明倍增。 |
| B4 安装与释放 | `candidate.append(&mut g.waiters)` → `mem::swap` → `drop(g)` 后 `drop(candidate)`（`:2534–2557`） | 符合 INV-SLOT 与原序保留、锁外释放旧 backing。 |
| 重试路径 | candidate 不足时递增计数、`drop(g)`、锁外 `drop(candidate)`、`continue` 重试（`:2520–2531`） | **差异 3**：当前 `loop` 无最大重试次数上限（理论非终止可能）；未引入 `MAX_CAPACITY_GROWTH_ATTEMPTS` 失败上限。 |
| 普通 `push` | LP-3 `LoopAction::PublishPlain`/`PublishBackup` 臂在 `prepare_waiter_spare` 返回后重取 Gate、重验证后经 `node.wait_slot.store(g.waiters.len())` + `g.waiters.push(...)` 入表（`:2698–2724`） | 当前已具备长度检查，但按 `len < capacity` 显式断言式保护的加固也包含在拟议补丁中。 |
| 锁序 | 全协议单向 `Gate → State`（`close` P5′ 先释放 Gate 再取 State，`:1292` → `:1294`）；阶段 B 不持任何锁 | 符合 §1.2。 |

### 2.2 拟议最小代码修订文本（`PENDING DESIGN APPROVAL` —— 本轮按维护者指示不落地产品代码）

> **边界声明**：维护者明确要求本轮先修设计、不在同一轮擅自改产品代码。以下给出**完整、可直接核对的精确补丁设计**，待维护者批准 B4 门槛/checked 算术/有界重试与补充规范后，再单独立实施 commit 并配 §4 的判别测试。

#### 2.2.1 常量与纯 checked 目标计算函数（便于纯函数溢出单测，零堆分配）

在常量区 `TOMBSTONE_FLOOR`（`:273`）后新增：

```rust
/// Gate `waiters` 最小容量下限（0→非满的起步档；与几何倍增 `2*cur_cap` 取 max）。
const MIN_WAITER_CAPACITY: usize = 4;
/// 单次 `prepare_waiter_spare` 允许的最大 candidate 准备/重试轮数（有界重试硬上界）。
const MAX_CAPACITY_GROWTH_ATTEMPTS: u32 = 32;

/// 纯 checked 目标计算（B1 快照目标与 B4 安装门槛共用同一公式）：
/// `max(cur_len + 1, 2 * cur_cap, MIN_WAITER_CAPACITY)`；任一加法/倍增溢出返回 None。
/// 显式 `?` 传播 None（严禁 Option::max 链掩盖 None、严禁 saturating）。
fn growth_target_checked(cur_len: usize, cur_cap: usize) -> Option<usize> {
    let need_one = cur_len.checked_add(1)?;
    let need_double = cur_cap.checked_mul(2)?;
    Some(need_one.max(need_double).max(MIN_WAITER_CAPACITY))
}
```

#### 2.2.2 `prepare_waiter_spare` 与 LP-3 调用点补丁

设计要点：
- `try_reserve_exact` 失败仍在阶段 B 锁外就地以**原静态字面量 `panic!`** 触发（与现码 `:2448–2453` 一致，`z_cap_7` 对 panic payload 的断言零改动；该点本就不持任何锁，静态字面量 panic 零分配）。
- 只有 `ArithmeticOverflow` 与 `RetriesExhausted` 两类返回 `Result::Err` 给 LP-3，由 LP-3 在不持任何锁处统一 `match` 为两条静态字面量 `panic!`；所有返回路径在返回前均已 `drop(g)`。
- `Drop` 顺序严格为：先释放内部 `g`（块尾或显式 `drop(g)`），离开块后再 `drop(candidate)`；未安装候选在锁外释放，Gate 内指针搬移为 0。

```rust
/// `prepare_waiter_spare` 的非 panic 失败原因（字段无关枚举，零分配零析构）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SparePrepError {
    /// checked 算术溢出（B1 target 或 B4 required_growth）。
    ArithmeticOverflow,
    /// 超过 MAX_CAPACITY_GROWTH_ATTEMPTS 轮重试仍未安装（有界失败出口）。
    RetriesExhausted,
}

/// B4 单次重入结果（纯标量枚举，循环内无借用逃逸）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum B4Outcome {
    /// 已安装成功，或表已非满/已 stop/closed/slot 已占（可直接返回由 LP-3 复核）。
    Done,
    /// 表仍满且 candidate 容量不足 required_growth：候选丢弃后重试。
    Retry,
    /// B4 重验证时 current_len/current_cap 的 checked 算术溢出（在锁外触发失败）。
    Overflow,
}

fn prepare_waiter_spare(shared: &Shared, node: &WorkerNode) -> Result<(), SparePrepError> {
    let mut attempts: u32 = 0;
    loop {
        // ---- B1：快照预检（满表才继续；checked 溢出先 drop(g) 再走 Err） ----
        let snap_pair = {
            let g = lock_gate(&shared.gate);
            if slot_of(node).is_some()
                || g.closed_g
                || node.stop.load(AtomicOrd::SeqCst)
                || g.waiters.len() < g.waiters.capacity()
            {
                None // 直接 Ok(())，由下方统一处理避免在块内 return 混淆
            } else {
                Some((g.waiters.len(), g.waiters.capacity()))
            }
        };
        let Some((snap_len, snap_cap)) = snap_pair else {
            return Ok(());
        };
        let target = match growth_target_checked(snap_len, snap_cap) {
            Some(t) => t,
            None => return Err(SparePrepError::ArithmeticOverflow),
        };

        attempts = attempts.saturating_add(1);
        if attempts > MAX_CAPACITY_GROWTH_ATTEMPTS {
            return Err(SparePrepError::RetriesExhausted);
        }

        // ---- B2/B3：完全不持 Gate/State 锁区间分配（原静态字面量 panic 不变） ----
        let mut candidate = Vec::new();
        candidate.try_reserve_exact(target).unwrap_or_else(|e| {
            match e {
                std::collections::TryReserveError::CapacityOverflow => {
                    panic!("scheduler waiter backing try_reserve_exact capacity overflow")
                }
                std::collections::TryReserveError::AllocError { .. } => {
                    panic!("scheduler waiter backing try_reserve_exact allocator failure")
                }
            }
        });

        // ---- B4：重取 Gate 重验证 + 实际容量几何门槛 ----
        let outcome = {
            let mut g = lock_gate(&shared.gate);
            if slot_of(node).is_some()
                || g.closed_g
                || node.stop.load(AtomicOrd::SeqCst)
                || g.waiters.len() < g.waiters.capacity()
            {
                B4Outcome::Done // 已无需扩容：LP-3 外层循环会重查槽位并走 O(1) push 或退出
            } else {
                let cur_len = g.waiters.len();
                let cur_cap = g.waiters.capacity(); // 此处 cur_len == cur_cap（满表）
                match growth_target_checked(cur_len, cur_cap) {
                    Some(required_growth) => {
                        if candidate.capacity() >= required_growth {
                            // 空 candidate 原序搬走 cur_len 个指针（零分配零析构）后交换。
                            candidate.append(&mut g.waiters);
                            std::mem::swap(&mut g.waiters, &mut candidate);
                            B4Outcome::Done
                        } else {
                            B4Outcome::Retry
                        }
                    }
                    None => B4Outcome::Overflow,
                }
            }
            // 离开本作用域时 g 在此 drop（释放 Gate）。
        };
        // 已释放 Gate、不持任何锁：安装成功时 candidate 是旧 backing；未安装时是未采用候选。一律锁外 drop。
        drop(candidate);
        match outcome {
            B4Outcome::Done => return Ok(()),
            B4Outcome::Overflow => return Err(SparePrepError::ArithmeticOverflow),
            B4Outcome::Retry => continue,
        }
    }
}
```
> 说明：上面代码块内注释 `// 离开本作用域时 g 在此 drop` 处的块尾 `g` 自动析构先于下一行的 `drop(candidate)`，因此旧 backing 与未采用候选一定在锁外释放（与现码 `:2554` 的 `drop(g)` 后 `drop(candidate)` 同序；若显式写 `drop(g)` 更清晰，实施时可显式写出 `drop(g)` 紧贴块尾使释放顺序对静态审查一目了然）。

LP-3 调用点（`LoopAction::PublishPlain` / `PublishBackup` 臂中调用 `prepare_waiter_spare` 处，`scheduler.rs:2698` 一带）在**不持任何锁**的上下文接收返回值并统一映射为静态字面量 panic（被 worker 循环外层 L3 `catch_unwind` 捕获，执行 `run_p6_prime_safe` 死前交接后 `resume_unwind` 原 `&'static str` payload）：

```rust
if let Err(err) = prepare_waiter_spare(&self.shared, node) {
    // 已不持任何锁（prepare_waiter_spare 所有返回路径均已释放 Gate）。
    match err {
        SparePrepError::ArithmeticOverflow => {
            panic!("scheduler waiter capacity growth checked arithmetic overflow")
        }
        SparePrepError::RetriesExhausted => {
            panic!("scheduler waiter capacity growth retry budget exhausted")
        }
    }
}
```
**关于现有 panic 文本兼容性**：现码 `try_reserve_exact` 的两条 panic 文本若与上方草稿字面量不同，**实施时保留现码原有的两条静态字面量文本逐字不动**（本提案示例中的文本若与现码 `:2448–2453` 字面量存在措辞差异，以现码原文为准，只把计算与退出结构改掉），确保 `z_cap_7`（`:7854`）断言的原 payload 逐字兼容。LP-3 的 `push` 仍放在 `prepare_waiter_spare` 返回 `Ok(())` 后的同一 LP-3 外层循环重验证里执行（外层重查 `slot_of`/`closed_g`/`stop`/`len < capacity` 后 `push`，若中间又被并发线程填满则自然再入外层循环，不新增第二层循环）。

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
| **B. 安装交接瞬间新旧驻留并存** | `drop(g)` 后、`drop(candidate)` 前两条相邻语句间无任何阻塞调用，新旧两块 backing 短暂同时在堆上：`C_new + C_old ≤ 1.5 × C_new`（因 `C_new ≥ 2·C_old` 时 `C_old ≤ C_new/2` ⇒ 合计 `≤ 1.5·C_new`） | **`O(C_peak)` = `O(P_peak)` 字节**（常数因子 ≤ 1.5） | 紧随其后的下一条语句 `drop(candidate)` 立即释放旧 backing |
| **C. 并发阶段 B 未采用 candidate 的聚合瞬时内存** | 设同一时刻处于阶段 B（正在分配或持有 candidate 准备重入 B4）的线程数为 `K`（`K ≤ P_peak`，因为每个 OS 线程最多持有 1 个 candidate）。每个 candidate 的实际字节数为 `cap_j × W_ptr`（分配器实际给出的块大小 `≥ req_j`），故聚合瞬时额外字节为：Σ_{j=1..K} `cap_j × W_ptr`。当 `K ~ P_peak` 个 worker 同时看到 `capacity ~ P_peak` 的满表、各自请求约 `2 × P_peak` 槽位时，聚合瞬时占用最坏可达 **`Σ cap_j = O(P_peak²)` 槽位 = `O(P_peak²)` 字节**（64 位下约 `16 × P_peak²` 字节量级，另加分配器管理开销；若分配器超额返回，实际 `cap_j` 还随分配器超配额上浮动） | **`O(P_peak²)` 字节（最坏）** —— v1 把「并发候选个数 O(P_peak)」误当「总字节 O(P_peak)」，此处正式纠正 | 每个候选在 B4 重验证后若未安装，立即在 Gate 锁外 `drop`；安装成功的那个变成 A 项驻留 backing，其旧 backing 也在锁外释放 |

> **关键区分（消除一切混淆表述）**：
> - **驻留（retained）内存上界是 `O(P_peak)`**，这指长期留在 `g.waiters` 里的 backing；
> - **瞬时（transient）candidate 峰值为 `O(P_peak²)` 最坏**，这指多发布者同步 burst 时锁外同时存在的未采用候选总和。两者是不同账目，不可互相替代或合并写成一句 `O(P_peak)`。
> - 在满表 `capacity = C` 且所有并发发布者都看到满表时，各候选请求量均约 `2C`（上限 `target = max(C+1, 2C, 4) = 2C`，对 `C ≥ 4`），因此按**请求字节**计的确定性预算是 `K × max(2C, 4) × W_ptr`；按**实际分配字节**计的账必须记录分配器真实返回的 `capacity()`（分配器可超额分配，公开契约无精确上限，因此预注册与压力测试中以**分配探针实测实际字节**为证据，不预设 `cap_j == req_j`）。

#### 3.1.1 支持资源包线（Supported Operating Envelope）与资源预算提案

审计方要求「定义 supported resource envelope / budget」。本提案明确区分**驻留预算**与**瞬时 burst 预算**，并给出随包线绑定的建议支持包线（最终以 §3.3 尾延迟非劣门实测裁决；未测前全部标 `PROPOSED`）：

| 包线档位 | 包线条件（建议支持包线定义） | 驻留 backing 上界（64 位，`C_peak ≤ 2·P_peak`） | 同步 burst 最坏**请求字节**瞬时 candidate 预算（`P_peak` 个发布者同刻 burst，满表快照 `C = P_peak`，`target ≈ 2C`） | 定位 |
|---|---|---|---|---|
| **Tier S** | `P_peak ≤ 64` | `≤ 128 × 8 = 1 KiB`（`2*64*8`） | `64 × 128 × 8 = 65,536 B`（**64 KiB**） | 小并发支持包线 |
| **Tier M** | `P_peak ≤ 256` | `≤ 512 × 8 = 4 KiB` | `256 × 512 × 8 = 1,048,576 B`（**1 MiB**） | 中并发支持包线 |
| **Tier L** | `P_peak ≤ 1024` | `≤ 2048 × 8 = 16 KiB` | `1024 × 2048 × 8 = 16,777,216 B`（**16 MiB**） | 拟议**常规支持包线上限**（待 §3.3 尾延迟与 burst 资源证据裁决） |
| **Tier XL（压力专用，非默认生产支持包线）** | `P_peak ≤ 4096`（快照满表 `C = 4096`） | `≤ 8192 × 8 = 64 KiB` | `4096 × 8192 × 8 = 268,435,456 B`（**256 MiB**） | **仅作预注册压力/资源边界探针档**，测试宿主必须预留 ≥ `预算 + 余量` 的 commit/物理内存；不预先承诺 XL 档延迟非劣 |

> **预算口径说明与诚实边界**：
> 1. 上表「瞬时请求字节预算」是**同步最坏齐射的理论算式上界（requested bytes）**，**不是实测读数**；实际分配器超配会令其偏大，因此压力测试必须同时报告「requested bytes」「allocator-probe measured live bytes」「reserve failure 次数」。分配探针可用现有测试面 `#[global_allocator]`（`GateAllocProbe` 同源）扩展「非 Gate CS 的 candidate Vec reserve 字节」计数实现（属测试面探针，代码落地随实施批准一起提交）。
> 2. 在 Windows（物理 commit 受 pagefile 提交限额约束）或开启严格 overcommit 的 Linux 上，Tier XL（或极端宿主的 Tier L）同步齐射可能使部分 `try_reserve_exact` **真实返回 `AllocError`** —— 此时按 §1 第 4 款，**失败的 worker 走 L3 死前交接并原样 panic 退出（fail-visible，绝不静默吞掉）**，而 Scheduler 与其余 worker 继续服务（终态矩阵第 1 行）。因此资源预算文档明确写明：**超出包线的同步齐射可能导致参与该 burst 的部分 worker 因分配失败而按 L3 退出**；若宿主不可接受此行为，必须约束宿主自身 worker 启动并发（应用侧错峰 spawn，而非框架内设隐藏 worker 上限或隐藏全局锁）。
> 3. **本轮明确不引入全局增长互斥锁 / 单一 in-flight grower**（采纳维护者 03:59 裁决第 2 节：「Do not introduce a global growth mutex in this revision merely to make the asymptotic bound look better」）。单 grower 只在未来**获授权的正式实测**证明 `O(P_peak²)` 瞬时在支持包线内不可接受时，才作为独立后续方案评估；届时必须先写全非阻塞 publisher、grower 取消/失败/close/stop/owner 退出与恢复语义（严禁 Gate 内等待、忙旋或固定 worker 上限）并另行审批。

#### 3.1.2 同步 burst 测试与插桩计划（正确性测试与资源度量分离）

- **正确性 burst 测试（无时序判据，可在实现批准后先行合入 CI 跑绿）**：
  - 测试名（拟）：`z_cap_burst_many_publishers_full_table_synchronized`。
  - 场景：预热使 `g.waiters.capacity()` 停在确定档位（如 64），启动 `K = 64` 个真实 worker，用 `Barrier(K)` 与测试闸 `burst_dock` 让所有 `K` 个发布者在 `prepare_waiter_spare` 阶段 B **进入 reserve 前**同时在闸外对齐（停靠点在 Gate/State 锁外），主线程确认 `K` 个线程全部到达对齐点（确认快照读到满表 `len == capacity`）后一次性放行 → 全部并发 reserve、并发重入 B4。
  - 断言（全部确定性、非概率）：① 终态所有 `K` 个节点恰好入表各一次、无重复 `id`；② INV-SLOT（`slot_of(w) == Some(i)` 对所有槽成立且 `wait_slot` 一致）；③ `len == K`（或减去明确 stop 的已知数）；④ `capacity() ≥ K` 且每次安装容量均满足 `≥ 旧 capacity`（无容量倒退）；⑤ owner/backup 合法性（INV-BACKUP）；⑥ 所有释放均发生在 Gate 锁外（沿用 `z_cap_5` 的 TLS Gate CS 深度 Drop 探针，断言 `ok == expected && fail == 0`）；⑦ 按 tag 隔离的 Gate CS 分配计数器在 burst 全程 **`Δalloc == 0 && Δdealloc == 0`**（证明锁外两阶段在最大并发竞争下 Gate 内依旧零分配）。
- **插桩指标定义（`#[cfg(test)]` 测试面计数器，代码随实施批准落地）**：
  - `cand_reserved_bytes_total: AtomicUsize`：每次 B2/B3 `try_reserve_exact` 调用前累加 `target × W_ptr`（请求字节），`Ok` 后另累加实测 `candidate.capacity() * W_ptr` 到 `cand_actual_cap_bytes_total`；
  - `cand_discarded_bytes_total`：B4 未采用 `candidate` 在锁外 `drop` 前累加 `candidate.capacity() * W_ptr`（统计被丢弃候选的容量字节）；
  - `cand_installed_moves_total`：每次安装累加 `old_len`（搬移指针个数）；
  - `cand_reserve_failures_total` / `cand_reserve_attempts_total` / `cand_retry_count_total`：分别记录 reserve 失败、reserve 总尝试、B1→B4 未安装重试次数。
  - **peak RSS 测量（仅压力/预注册脚本在授权后执行，统一换算为 MiB，注意 OS 单位差异）**：
    - Linux：`getrusage(RUSAGE_SELF)` 的 `ru_maxrss`（单位 **KiB**，除 1024 得 MiB）与 `/proc/self/status` `VmHWM`（**kB**）交叉读取（在测试主线程于 burst 结束后、所有工作线程 join 后读取一次，零锁内测量）；
    - macOS：`getrusage(RUSAGE_SELF)` 的 `ru_maxrss`（单位 **bytes**，除 `1024*1024` 得 MiB；注意 Darwin 与 Linux 单位不同）；
    - Windows：`GetProcessMemoryInfo` 的 `PeakWorkingSetSize`（**bytes**，Win32 FFI 调用仅在测试脚本锁外收尾阶段执行，不进 Gate CS）。
  - 当前这些插桩计数器**尚未实现**（本轮不改产品/测试代码），因此所有相应实测数值均为 **`UNVERIFIED`（无读数，未编造）**。

### 3.2 修正后的摊销证明（只依赖 B4 安装谓词与公开 `Vec` 语义，零 allocator/std 内部假设）

**删除 v1 的 P3 与 `{4,8,16…}` 离散格归纳。** 本证明不引用 `RawVec::grow_exact`、不假设 `capacity() == target`、不假设分配器无超额分配、也不依赖 Rust 1.96.0 特定内部实现（跨 MSRV 1.87 成立）。

**仅用两条公开契约与算法事实：**
- **事实 F1（`Vec` 公开行为）**：`candidate.append(&mut g.waiters)` 将 `g.waiters` 的全部元素按原顺序追加到当前为空的 `candidate` 末尾。因此 append 之后、`swap` 之前：`candidate.len() == old_len`（其中 `old_len` 是 append 前 `g.waiters.len()`），`candidate.capacity()` **不变**（`append` 在已保证 `candidate.capacity() ≥ required_growth ≥ old_len` 时不可能扩容，且即便扩容也只会使 capacity 更大），而 `g.waiters` 被清空（`len = 0`）。随后 `mem::swap(&mut g.waiters, &mut candidate)` 交换两个 `Vec` 结构体后：**`g.waiters.len() == old_len`**（表内元素个数与 append 前完全一致），**新 `g.waiters.capacity() =` swap 前 `candidate.capacity()`**（记为 `C_new_actual`）。旧 `Vec`（现位于局部变量 `candidate`）的全部内容在锁外 `drop` 释放，对后续容量无影响。
- **事实 F2（B4 安装谓词，仅满表分支）**：任何一次成功安装（`b4_decision` 走 `swap`）发生时，必有：
  1. 安装前 `g.waiters` 满表：`old_len == C_old`（`C_old` 为被替换的旧 `capacity`）；
  2. `C_new_actual = candidate.capacity() ≥ required_growth`，而 B4 在重取的 Gate 锁内用 checked 算术算出 `required_growth ≥ cur_cap.checked_mul(2)` 且满表 `cur_cap == C_old` ⇒ **`C_new_actual ≥ 2·C_old`**。

**记号**：令成功安装序列为第 `1..m` 次，记第 `k` 次安装前的表长与容量为 `L_{k-1} = C_{k-1}`（由 F2-1 满表前提 `L_{k-1} == C_{k-1}`，其中 `C_{k-1}` 为被替换的旧容量），安装后的容量为 `C_k`（`C_k` 为 swap 后新 `g.waiters.capacity()`，由 F1 与 F2 得 `C_k = C_new_actual`）。对每一次 `k = 1..m`（含 `k = 1`，此时 `C_0 = 0` 且 `required_growth ≥ 4` ⇒ `C_1 ≥ 4 > 2·C_0`），统一满足 **`C_k ≥ 2·C_{k-1}`**（即 `C_{k-1} ≤ C_k / 2`），且安装本身不改变表长（F1：`len` 在安装前是 `C_{k-1}`，安装后也是 `C_{k-1}`）。

**定理 T1（相邻安装区间的摊销搬移上界：每段区间 `≤ 2` 次搬移/次普通入表 `push`）**
定义区间 `I_k`（`k = 2..m`）为「第 `k-1` 次安装完成时刻」到「第 `k` 次安装开始时刻」之间的开区间（互斥锁语义下所有安装与 `push` 的线性顺序由 Gate 锁串行化决定）：
1. **容量与长度起止**：区间 `I_k` 内没有任何 `swap`（因为两次安装之间不存在其他安装），而普通 `push` 只在 `len < capacity` 时执行、不改变 `capacity`，因此整个 `I_k` 内 `capacity` 恒等于安装 `k-1` 后的容量 `C_{k-1}`。区间起点（安装 `k-1` 刚完成时）`len = C_{k-2}`（由 F1 安装不改 `len`）；区间终点（安装 `k` 开始瞬间满表）`len = C_{k-1}`。
2. **区间内普通 `push` 次数下界**：在 `waiters` 生命周期内，`len` 的每次净增加只能由普通 `push` 产生（每次 `push` 使 `len` 恰 `+1`，`swap_remove` 使 `len` 恰 `-1`）。记区间 `I_k` 内普通 `push` 次数为 `N_push(I_k)`、摘除次数为 `N_remove(I_k) ≥ 0`，则：
   `N_push(I_k) - N_remove(I_k) = C_{k-1} - C_{k-2}` ⇒ **`N_push(I_k) ≥ C_{k-1} - C_{k-2}`**。
   由容量倍增前提 `C_{k-1} ≥ 2·C_{k-2}` 有 `C_{k-2} ≤ C_{k-1}/2`，故 **`N_push(I_k) ≥ C_{k-1} / 2`**。
3. **区间末端安装的搬移量**：区间 `I_k` 终点处第 `k` 次安装搬移的指针数为 `moves_k = C_{k-1}`。故在「区间 `I_k` 内的普通入表」与「区间终点那次安装的 Gate 内搬移」配对下：
   **`moves_k / N_push(I_k) ≤ C_{k-1} / (C_{k-1}/2) = 2`**（对任意 `swap_remove` churn 比例均成立，`N_remove` 越大只会要求更多 `push` 去填满表，使比值更小）。
4. **首次安装前的初始区间 `I_1` 与尾部区间 `I_tail`**：首次安装前 `capacity = C_0`（`I_1` 起点为初始状态，`len` 从初始 `len_init` 增长到 `C_0`，`N_push(I_1) ≥ C_0 - len_init`；`C_0` 在真实生命周期为 0，首次安装的搬移量为 `C_0`：当 `C_0 = 0` 时首次安装搬移 **0** 个指针——空 Vec 的 `append` 与交换零搬移，仅发生首次容量建立）。最后一个安装之后的尾部区间 `I_tail` 只发生普通 O(1) `push` 和 `swap_remove`，**Gate CS 内搬移量为 0**。

**推论（生命周期累计 Gate CS 指针搬移总量 `O(C_peak)`）**
由 `C_{k-1} ≤ C_k / 2` 及容量单调不减（`C_k = C_new_actual ≥ required_growth ≥ cur_cap = C_{k-1}`），对每个 `k = 1..m` 有 `C_{k-1} ≤ C_m / 2^{m-k+1}`。因此全生命周期在 Gate CS 内搬移的总指针数：
`M_total = Σ_{k=1}^{m} C_{k-1} ≤ C_m · Σ_{j=1}^{m} 2^{-j} < C_m`。
即 **生命周期内 Gate CS 累计指针搬移总数严格小于最终一次安装后的 backing 容量 `C_m`（`M_total < C_m ≤ C_peak`）**。而失败候选在锁外 drop，对 `M_total` 的贡献为 0；未安装重试上限 `MAX_CAPACITY_GROWTH_ATTEMPTS = 32` 只约束未安装尝试次数，不改变上述对成功安装序列的结论。

**规范级结论（写入 §1 第 6 款的依据）**：
1. 单次安装临界区瞬时工作量为 **`O(当前 waiter 数)`**，不宣称单次 O(1)；
2. 摊销到每次成功入表的 Gate CS 额外指针搬移为 **`O(1)`（严格界 ≤ 2 次/入表）**，由 B4 锁内 `required_growth` 谓词保证，不依赖 allocator 或 std 内部实现；生命周期总搬移 `< C_m` 次指针移动（`O(P_peak)`）；
3. 摊销 O(1) **不构成**单次临界区时长上界，尾延迟约束由 §3.3 预注册判据承担。

### 3.3 扩容尾延迟与 `O(n)` 持锁预注册场景（补全 A3；`FROZEN-PENDING / BLOCKED-BY-AUTH`，本轮零采数）

> **正典锚点**：本节是对 `z-canonical.md` §9.5（`:1309–1351`，状态 `FROZEN-PENDING`，基础预注册 `unified-prereg-r4.md` 及其 G1–G8 门）的**独立候选增补提案**。它**不修改** `z-canonical.md` 或 `unified-prereg-r4.md` 冻结文本。全部统计参数**原样继承** §9.5 既有值：`MDE_log = ln(1.05) = 0.04879`、12 blocks、配对 log-ratio 95% CI、INCONCLUSIVE 处置（CI 跨 0 或 |median| < MDE 不计胜出证据）、`>15%` 回退规则、pilot 前置（`G-R52-3` 2 blocks MAD ≤ MDE_log/2）、**D-Z2 非劣硬门**（`:1266/:1274/:1330/:1350`：非劣 CI 越上界 ⇒ 优化或回退，禁以正确性理由合并）。本文不新增任何自由统计参数。

#### 3.3.1 负载矩阵（M-CAP-LAT）

- **waiter 数台阶 `N`（强制覆盖）**：`N ∈ {4, 8, 16, 64, 256, 1024}`（正合维护者要求的 6 档）；另设压力边界点 **`N_stress = 4096`**（标 `STRESS-ONLY`，仅在宿主内存满足 §3.1.1 Tier XL 预算时跑，读数单独报告、不与常规包线混合做非劣）。为对齐容量增长边界，「满表 burst」档额外构造预置 `g.waiters.capacity() == N` 且 `len == capacity == N` 的满表态（通过预发布恰好填满当前 capacity 的测试夹具构造，记录实测 capacity）。
- **同步 burst 发布者数 `B`**：`B ∈ {2, 8, 32, 64}`（另在 `N ≥ 256` 档加测 `B = N` 的「全员同时重入」极限同步档，以逼近 §3.1 的最坏 `O(P_peak²)` 齐射模型；`N=1024` 时 `B=1024` 只在 Tier L 宿主机能力许可且 reserve 失败被单独记账时运行）。
- **重入同步机制（零锁内停靠）**：测试面专用 `burst_sync_barrier`（`std::sync::Barrier` 或 `SettleGate` 放锁外模式）放在阶段 B 完成 `try_reserve_exact` 之后、重取 Gate 之前的**锁外点**，使 `B` 个 publisher 真正各自完成锁外分配后在同一起跑线**集中重入 Gate**（模拟维护者点名的最坏「候选在 Gate 外备好、集中重入」）。停靠点绝不放在 Gate CS 内（避免重演 SettleGate 锁内停驻与死锁风险）。
- **背景干扰模式 `L_mode`**（交叉覆盖维护者要求的并发 cancel/stop/close）：
  - `L0`：纯 burst（无背景扰动，隔离单次 `append` CS 成本）；
  - `L1`：并发 `cancel` 背景流（固定线程数 = `max(2, B/4)` 对已取消/未到期句柄执行 `TaskHandle::cancel`，含非最早 deadline 取消以覆盖 CD-2 通知）；
  - `L2`：并发 `WorkerHandle` drop（stop P4′）与 respawn 流（触发 `wait_slot` 摘槽 `swap_remove` 与 E3 `reconcile_backup`）；
  - `L3`：并发 `close()` P5′ 阶段窗（burst 进行到固定进展点时触发一次 `close`，记录被关闸打断的参与者退出路径与未完成 candidate 丢弃行为；该格只跑正确性/退出收敛与单臂延迟分布，不做 Y↔Z 非劣配对——Y 侧语义不同处单独说明）。

#### 3.3.2 测量指标与零扰动插桩要求

| 指标 ID（拟并入 §9.5 扩展编号 `M-CAP-*`） | 指标 | 精确定义与采集方法（Gate CS 内零分配） |
|---|---|---|
| `M-CAP-1` | **Gate 等待时间与持有时间**（分层：普通 push CS / `append` 安装 CS / `notify_four_sites` CS / close P5′ CS） | 双时戳：进入 `lock_gate` 前记录 `t_lock_req`，拿到 guard 后记 `t_acq`（wait = `t_acq - t_lock_req`）；guard drop 时记 `t_rel`（hold = `t_rel - t_acq`，因 guard drop 本身无锁内操作，用离开块前一行代码记 `t_rel` 并在 drop 后立即写入缓冲）。写入**预分配固定容量环形缓冲**（与 `M-R52-4` 的「预分配环写缓冲」约定同源，`:1330`；缓冲在进入测量窗前一次性分配，Gate CS 内只做无锁原子 index 递增 + 槽位写 `Duration`/`u64`，**零堆分配、零格式化、零 IO**） |
| `M-CAP-2` | **`append` 安装搬移规模与单次 hold 对应关系** | 每次安装记录 `old_len`（搬移元素数）、`C_old`、`C_new_actual`、`required_growth`、本次安装是第 `attempt` 次尝试，与该次 `hold` 时戳写入同一记录槽 |
| `M-CAP-3` | **`cancel` 尾延迟（拆两段）** | (a) **线性化延迟**：`cancel_inner` 入口到 `retire` CAS 完成（`:1547` 后）；(b) **通知完成延迟**：`cancel_inner` 入口到 `notify_four_sites` Gate guard 释放后（对齐 canonical `M-R52-4`「CAS/State 提交起点 → Gate CS 出口」口径 `:1330`）。两段分别报 p50/p95/p99/p99.9/max 与 N，并额外给出「CAS 完成 → 通知完成」差值分布（暴露 cancel 因安装 `append` 在 Gate 外被堵的排队时长） |
| `M-CAP-4` | **register-to-park 与提交延迟** | 注册提交延迟：`try_after` 入口 → 返回 `TaskHandle`（含 State CS、Gate 站点 1 通知）。register-to-park 延迟：注册站点 1 Gate CS 释放时刻 `t_reg_done` → 目标 worker 在 H2 读到该锚或进入下一轮 H5 `park` 前的时刻 `t_park_ready`（取该时间窗内首个消费新锚的 worker 观测点，停靠钩限定相位防跨轮串扰） |
| `M-CAP-5` | **候选分配/丢弃与重试计数** | 使用 §3.1.2 定义的测试面计数器输出：候选 requested bytes 总和、实测 capacity bytes 总和、未采用 candidate 丢弃 bytes 总和、已安装搬移指针总数 `Σ old_len`、reserve 尝试次数、reserve 失败次数、重试次数、因 `RetriesExhausted` 触发的 L3 次数（正确性测试预期 0，压力测试如实记录） |
| `M-CAP-6` | **峰值 RSS / 提交内存峰值** | 每轮负载前读取基线（Linux `/proc/self/status` `VmRSS`/`VmHWM`、macOS `mach_task_self` resident size 或 `getrusage` `ru_maxrss`、Windows `GetProcessMemoryInfo` WorkingSetSize/PeakWorkingSetSize），burst 结束后记录进程峰值 RSS（Windows 取 PeakWorkingSetSize，Linux 取 `VmHWM`，macOS 取 `ru_maxrss` 或 Mach `resident_size_max`），统一换算 **MiB** 并注明采集 API 名。仅作报告指标，非 CI 正确性断言 |
| `M-CAP-7` | **多发布者同步 burst 延迟分位数** | 每档 `(N, B, L_mode)` 报 Gate wait p50/p95/p99/p99.9/max、安装 hold p50/p95/p99/p99.9/max、cancel 两段 p50/p95/p99/p99.9/max、append 元素数分布。max 一律标注「观测极值，非数学最坏界限」 |

#### 3.3.3 非劣判据与包线绑定（含最大规模尾延迟）

- **配对设计**：`Y ↔ Z`（当前基线与候选 Z）配对 AB/BA 轮换 ≥ 12 有效 blocks，统计口径继承 `MDE_log = 0.04879`、配对 log-ratio 95% CI 与 §9.5 `G-R52-1..5` 采集前门（正确性全绿 + mutation 改坏→红→还原归档 + 维护者验收 + SHA 回填）。
- **硬非劣判据（本次补齐的核心）**：
  1. **`M-CAP-3` cancel 尾延迟**（两段各自）与 **`M-CAP-1` Gate wait/hold 尾延迟**：不仅看整体吞吐，`Gate wait p99`、`安装 hold p99`、`cancel 通知完成 p99` 的配对 log-ratio 95% CI **上界不得超过 `MDE_log`**（对应 §9.5 的 5% 非劣幅度）。CI 越上界 ⇒ 按 D-Z2 处置（优化或回退）；CI 跨 0 或判别力不足 ⇒ `INCONCLUSIVE`，**不得宣称非劣成立**。
  2. **最大包线规模（`N = 1024`，及 stress-only `N = 4096` 单列）非劣门**：Tier S/M/L 各最大规模档必须单独满足上述 `p99` 非劣门（不允许小档过线掩盖 1024 档 `append` 长临界区劣化）。`N = 4096` 报观测分布与实测值，作为扩展包线候选证据；未过非劣不得把 4096 纳入支持包线。
- **支持 waiter 包线裁决规则**：在正式采数获授权前，支持包线状态一律为 **`UNVERIFIED（PROPOSED 上限 1024 仅为预算假设，非已验证承诺）`**。正式采数后：哪些 `N` 台阶的非劣门全过且资源预算可接受，`P_peak` 支持包线就批准到哪一档；更大档位要么优化实现（如缩小安装锁内工作量或评估单 grower 后续方案），要么**从公开支持包线中剔除**，绝不把未验证的大包线写成承诺。
- **正式采数授权门（`BLOCKED-BY-AUTH`）**：本文所有预注册负载、指标、统计与非劣判据目前均为 `FROZEN-PENDING` 设计文本，**零正式性能采数、零基准数值、零 SLO 读数**。采数解锁必须同时满足：① 本补充规范及 §4 设计获维护者批准；② §2.2 代码修订与 `generation`/`WorkerId` 修订落地且正确性测试（`G-R52-1` 及 §4 新测试）全绿；③ mutation 判别证据归档；④ 维护者明确解除 `BLOCKED-BY-AUTH` 并回填实现 SHA。

---

## 4. 判别测试与变异映射（A1 / A2 / A3 覆盖）

> 下列测试均不依赖时序睡眠作为判据（除有界 `recv_timeout` 作防挂死超时保护）。代码实施随设计批准在同一实施 commit 落地；当前状态全部为 **`PENDING DESIGN APPROVAL / 未实施`**。

| 测试 ID（拟名） | 验证目标 | 精确构造与判别断言 | 对应变异（改坏→必红） |
|---|---|---|---|
| `z_cap_10_b4_rejects_sub_doubling_candidate_even_when_fits` | **A1 核心判别**：B4 不能只看 `>= len+1`，必须拒绝容量够装但不够翻倍的 candidate | 1) 预置 `g.waiters` 容量 `s = 10` 并填满（`len = 10`）；2) 让发布者 P 用测试停靠点在 B1 快照后、进入 B2 前停下（读到 `snap_cap = 10`），或使 P 在 B4 前观察到 target=20 的候选；3) 主线程在 P 停靠锁外期间把 `g.waiters` 容量扩到 `16` 并填满到 `len = 16`（`len == capacity == 16`）；4) 放行 P 重入 B4。此时 P 的 candidate `capacity() = 20`：**满足旧门槛 `20 >= len+1 = 17`，但不满足新门槛 `20 < required_growth = 32`**。5) 断言：P 在 B4 拒绝安装（用测试面计数器观测到一次 `candidate_insufficient` 计数 +1 且该 candidate 的指针未装进表），随后 P 重试并以新 target ≥ 32 安装使容量翻倍到 `≥ 32`，全程 INV-SLOT 与无重复。 | `M-B4-DOUBLE`：把 B4 `required_growth` 中的 `cur_cap.checked_mul(2)` 改为 `cur_cap.checked_add(0)`（退化成只比 `len+1`）⇒ 首次 B4 会安装 `cap=20`、不触发重试计数 ⇒ 断言必红 |
| `z_cap_11_growth_checked_arithmetic_rejects_overflow_no_saturate` | **A1.4 禁 saturating + 锁外失败** | 纯函数单测：`growth_target_checked(usize::MAX, usize::MAX)` 与 `growth_target_checked(1, usize::MAX/2 + 1)` 必须返回 `None`；`growth_target_checked(0, 0) == Some(4)`、`(3, 4) == Some(8)`、`(16, 16) == Some(32)`。协议层注入（测试面设置 `g.waiters` 满表并通过测试钩使 B1 `cur_cap` 计算输入为 `usize::MAX/2 + 1` 的纯 helper 注入路径）验证 Err 分支：panic 发生在**无锁区**、Gate 未被毒化（注入后外部线程 `try_lock` 立即成功）、原 `&'static str` payload 被 L3 `resume_unwind` 原样重抛。 | `M-SATURATE`：把 `checked_mul` 换回 `saturating_mul` ⇒ `growth_target_checked(1, usize::MAX/2+1)` 返回 `Some(usize::MAX)` 而非 `None` ⇒ 单测必红 |
| `z_cap_12_bounded_retry_exhaustion_fails_visible_outside_gate` | **A1.6 bounded retry 硬上限** | 测试面注入「B4 每次候选均不足」故障模式（在 B4 校验后、drop 前用测试钩子强制返回不足结果 `MAX_CAPACITY_GROWTH_ATTEMPTS + 5` 次机会），断言：精确在 `attempts` 达上限 `32` 次后**不再发起第 33 次 reserve**（reserve 尝试计数器冻结在 ≤32），返回 `RetriesExhausted` 并在锁外触发静态字面量 panic，Gate 立即可获取、原 payload 经 L3 交接后 `resume_unwind`、死前交接计数器按规则 +1。 | `M-RETRY-UNBOUNDED`：删除 `if attempts > MAX... { return Err(RetriesExhausted); }` ⇒ 测试的计数器超过 32 继续涨 ⇒ 在窗口断言处红（测试带超时防挂死） |
| `z_cap_burst_many_publishers_full_table_synchronized` | **A2/A3 同步 burst 正确性与锁内零分配/锁外释放** | 见 §3.1.2 的 `K = 64` 全齐射测试；断言零重复、INV-SLOT、`len == K`、容量单调不减、Drop 探针 `fail == 0`、按 tag 的 Gate CS `Δalloc == 0 && Δdealloc == 0`。同时输出 §3.1.2 的测试面 candidate 字节计数器读数供测试日志报告（只对计数器一致性做内部不变量断言，如 `cand_installed_moves_total` 等于各次安装 `old_len` 之和，不对性能值设阈值）。 | `M-GATE-ALLOC-IN-INSTALL`：在 B4 `candidate` 不足时改为持锁执行一次兜底 `reserve`/`push`（模拟 Gate 内分配）⇒ tag 分配计数器 `> 0` ⇒ 必红 |
| `z_cap_interleave_cancel_close_stop_exit_matrix`（细分多个独立 `#[test]`） | **B 节取消与关闭/停止/退出交错确定性覆盖**（详见 `z-s9-contract-review-52-109.md` §3） | 见合同对照文件 §3.3 的确定性测试清单 | 对应各测试注明的门控撤销变异 |

---

## 5. 五道门禁分离状态表（禁止跨门混推）

| 门禁 | 当前独立状态 | 证据与缺口说明 |
|---|---|---|
| **Design** | `PROPOSED v2 — 待维护者复核` | 本文件已按 A1/A2/A3 修正精确容量假设（删除 P3/离散格证明、改 B4 锁内 `required_growth` 实际容量谓词）、`O(P_peak²)` 瞬时内存模型与预算包线、`O(n)` 尾延迟预注册计划。未获批前不生效。 |
| **Implementation** | `PARTIAL（相对候选 v2 规范）` | `3400817`/`543963e` 生产代码已实现两阶段锁外 reserve 与基础重验证，但仍有 3 处差异（§2.1：`saturating_*`、B4 仅 `>= len+1`、无重试上限）+ `generation += 1` 溢出策略缺失（见 `z-337-design-closure-supplement.md` C1）。按维护者指示本轮未改产品代码，补丁文本在 §2.2 待批。 |
| **Correctness / Test** | `PASS（针对当前实现 3400817 既有套件）+ PENDING（针对 v2 新增测试）` | 既有实现 CI 全绿与 mutation 20/20 绿只证明当前实现；§4 的 `z_cap_10..12`、burst 测试与取消交错新测试**尚未实施**，相应正确性验证状态为 `PENDING`，绝不把 CI 绿当成新设计的验收。 |
| **Performance** | `BLOCKED-BY-AUTH / UNVERIFIED` | 预注册计划已补全（§3.3），但零正式采数、零延迟/RSS 读数；支持包线 `P_peak ≤ 1024` 仅为待证预算提案。 |
| **Security** | `UNCHANGED-BY-DESIGN / NOT-A-NEW-AUDIT` | 未引入新 crate、新 FFI、公开 API 或网络/文件权限面；§1.2 Gate 内禁分配保持降低内核锁内 OOM 风险，同步 burst 极端超包线 OOM 风险已如实写入资源预算（fail-visible L3）。未单独做安全渗透/审计签字。 |

---

## 6. 生效与回填记录（维护者批准后方可填写）

- **当前状态**：`PROPOSED`（维护者未批准；**禁止**擅自在获批前把本节改为 `APPROVED`）。
- 待维护者批准后回填：批准日期、维护者批准评论 URL / comment ID、生效版本号（对应 crate 版本或 tag）、本文件冻结版 SHA256（届时**另建**独立正式 `SHA256SUMS` 文件记录已批准文件哈希，历史冻结 `SHA256SUMS*` 与本提案开发期 `SHA256SUMS-gate-supplement` 保持历史只读，不改写任何已冻结清单）。
