# 独立规范补充提案：Wake Gate CS 白名单与 `waiters` backing 容量所有权（§1.2 补充，RCC 方案）

- **文档状态**：`PROPOSED`
- **版本标识**：v4 RCC 文档修订（仅用于追踪修订轮次，状态本身恒为 `PROPOSED` 直至维护者批准）。
- **修订依据**：维护者 2026-12-23 06:20:11Z RCC 设计（[#337 issuecomment-7982049846](https://github.com/Be90nia/udf-frame/issues/337#issuecomment-7982049846)）、06:21:37Z 调用形态澄清（[issuecomment-7982086560](https://github.com/Be90nia/udf-frame/issues/337#issuecomment-7982086560)）及 **06:29:20Z《Wake Protocol — 完整设计裁决稿（RCC + Wake Gate）》（[issuecomment-7982283815](https://github.com/Be90nia/udf-frame/issues/337#issuecomment-7982283815)，本修订的唯一后续基线）**。容量增长重试机制统一为 **RCC（Retained-Candidate Catch-up，保留候选追赶）**，替代此前一切按固定重试次数触发 worker 退出的方案。
- **与冻结文件的关系**：本文件是 `z-canonical.md` §1.2 的候选增补提案。`z-canonical.md`、`INDEX.md`、`MANIFEST.md`、所有历史 `SHA256SUMS*`、`#52/#109` 原 issue 正文**零字节改动**；本提案哈希仅记于同目录非冻结清单 `SHA256SUMS-gate-supplement`。获批后的生效版本与正式哈希另建独立正式记录，不回填改写历史清单。
- **关联独立文件**：
  - `z-s9-contract-review-52-109.md`（`#52/#109` 合同差异对照与 CD-1..CD-4 独立决策记录，均保持 `PROPOSED`）；
  - `z-337-design-closure-supplement.md`（`generation`/`WorkerId` 边界、统一终态矩阵、三方案对照与可用性验收）。
- **门禁分离声明**：正确性、可用性、Gate 持锁性能、内存行为、合同变更各自独立验收。当前分支 `scheduler.rs` 生产与测试代码**仍为未实现 RCC 的原状**（与 `3400817` 一致）：独立 rustc snippet 编译通过、文档代码块测试或旧实现 CI 绿**均不构成仓库 RCC 实现验收**。

---

## 1. §1.2 候选增补文本（Gate CS 白名单与容量所有权）

> **§1.2 白名单（现行）：**
> - 允许：写原子量、改普通字段、写/读 `waiters`（`push`/`swap_remove`/`pop`）、检查 `Option`、复制 `u8`/`usize`/`bool` 标量、调用纯比较器、调用 `thread::Thread::unpark`（通过引用，不 `clone` `Arc`、不分配）。
> - 禁止：任何 `Mutex`/`Condvar` 锁、回调执行、I/O、格式化、`Vec` backing **分配或释放**、任何堆分配、可能 panic 的索引访问（索引类必须用 `get`/`get_mut` 或有显式长度上界证明的下标）、循环次数不可控的迭代（≤2 次固定上界循环允许）。
>
> **（候选增补）`waiters` backing 容量与 RCC 增长六款：**
>
> 1. **零容量插入前提（普通 `push`）**：`g.waiters.push(node)` 仅允许在**同一 Gate 临界区内**已经证明 `g.waiters.len() < g.waiters.capacity()` 时执行。此分支下 `push` 为纯内存指针写，**严格 O(1)**、零分配、零释放。`wait_slot` 写入与 `push` 在同一 Gate CS 内完成，保持 INV-SLOT。
> 2. **Gate/State 锁内零分配零释放**：Gate CS 与 State CS 内禁止任何 backing 分配与释放，也不执行用户捕获物析构。① `waiters.push` 只能在满足第 1 款时调用；② `mem::swap` 换出的旧 backing 必须在释放 Gate guard 后于锁外释放（沿用 `drop_vec_after_gate_release`）；③ 未采用或函数退出时仍持有的 candidate 必须在释放 Gate guard 后于锁外释放；④ **stale B4（候选容量过时）分支绝不释放 candidate**；⑤ `waiters` 永不执行 Gate 内 `shrink_to*`。
> 3. **无固定 worker 上限下的两阶段 RCC（Retained-Candidate Catch-up）**：worker 数量不设硬编码上限；`set_capacity` 只限制任务注册条数（#56/#58），绝不作为 worker/waiter 上限。
>    - **函数与调用点形状锁定**：保持现码 `fn prepare_waiter_spare(shared: &Arc<Shared>, node: &WorkerNode)`（返回 `()`）。LP-3 调用者（`scheduler.rs:2765–2770`）**原样不动**：正常 `return` 后由既有调用者执行 `continue 'lp1`，重新取样 Clock 与 Gate 的 closed/stop/角色/槽位状态。函数内不允许通过返回值向外传播容量竞争，不允许把容量竞争转成任何退出路径。
>    - **单候选所有权**：在函数 retry loop **外**创建一次 `let mut candidate: Vec<Arc<WorkerNode>> = Vec::new();`。在 B4 安装发生之前，`candidate.len()` **恒为 0**；整个本次 `prepare_waiter_spare` 调用期间只有这一个 candidate Vec 结构体，stale 重试**绝不 drop、绝不重新 `Vec::new()` 重建**。
>    - **B1 快照预检（持 Gate）**：读取当前 `g.waiters.len()` 与 `g.waiters.capacity()`。若 `node` 已有 slot、`g.closed_g == true`、`node.stop == true` 或 `len < capacity` ⇒ 释放 Gate 并正常返回，交 LP-1 权威重检（close/stop 由 LP-1 优先处理，绝不因容量准备重新入 park）。否则用纯 checked 算术计算 `target = max(checked_add(len,1), checked_mul(cap,2), MIN_WAITER_CAPACITY)`（`MIN_WAITER_CAPACITY = 4`，**禁用 `saturating_*`**）；任一 checked 运算溢出 ⇒ 先显式 `drop(g)` 释放 Gate guard，再在完全不持锁处触发**静态字面量 panic** 走既有 L3 fail-visible 路径。
>    - **B2/B3 按需锁外追赶（不持 Gate/State）**：仅当 `candidate.capacity() < target` 时，调用既有 `try_reserve_outside_gate(&mut candidate, target)`。**必须传绝对 `target`**：因 `candidate.len() == 0`，`try_reserve_exact(additional)` 的 `additional` 相对 `len`（0）即要求 `capacity() ≥ len + target = target`；**严禁传 `target - candidate.capacity()`**（那会相对 `len=0` 少备）。当 `candidate.capacity() >= target` 时跳过 reserve（纯 no-op）。返回 `Err(_)` ⇒ 先在锁外释放 `candidate`，再调用现码 `panic_waiter_reserve_failed()`（静态字面量逐字不变）走既有 L3 路径；**不解构 `TryReserveError`、不调用 nightly-only `.kind()`**。成功后只认实际 `candidate.capacity()`，不要求精确等于 `target`。
>    - **B4 重验证与安装（重取 Gate）**：禁止沿用 B1 快照，必须按当前 Gate 状态重查 `slot_of`/`closed_g`/`stop`/`len < capacity` 并重新用 `growth_target_checked` 计算当前 `required_growth`：
>      - 已无需扩容（slot 已占 / closed / stop / 已有 spare capacity）⇒ 释放 Gate、锁外释放 `candidate`、正常返回 `()`；
>      - 当前表满且 **`candidate.capacity() >= required_growth`** ⇒ 在同一 Gate CS 内执行 `candidate.append(&mut g.waiters)`（Arc 指针 move 不 clone、保持原序与 `wait_slot` 索引）→ `mem::swap(&mut g.waiters, &mut candidate)` → 确认新 `g.waiters` 有空闲容量 → 释放 Gate → 在锁外释放 `candidate`（此时它是换出的旧空 backing）→ 正常返回 `()`；
>      - 当前表满但 **`candidate.capacity() < required_growth`**（**stale B4**）⇒ 释放 Gate、**保留同一个 `candidate`（不 drop）**，仅做 `yield_now()` 前的诊断计数（局部 saturating 计数与 `#[cfg(test)]` 探针），在**所有锁外**执行 `std::thread::yield_now()`，然后回到 B1；下一轮仅当 `candidate.capacity() < 新 target` 时才再次 reserve。
>    - **退避纪律（初版仅 `yield_now`）**：每次 stale B4 后仅做锁外 `std::thread::yield_now()`。在获得实测竞争证据及 stop 通知响应语义论证之前，**不引入 `sleep`/`park` 延迟、不引入无界睡眠、不引入任何导致 worker 退出或关闭调度器的退避分支**。
> 4. **错误与生命周期边界分离**：**stale B4 仅是竞争导致的候选容量过时**，绝不触发 worker 退出、panic、`close()`、L3 或任何 worker 生命周期变化。只有**真实 checked 算术溢出**与**真实 `try_reserve_exact` 返回 `Err`** 才在释放所有 guard 后以静态 `&'static str` 字面量 panic 进入既有 L3 路径（`run_p6_prime_safe` → `resume_unwind` 原静态 payload；交接内部二次 panic 或自洽失败按既有 L3 合同处理）。`stop`/`close` 在重试期间发生时，下一次 B1 或 B4 重验证观察到即正常返回，走原有 stop/close 路径。重试期不修改 `g.waiters`，因此 neither close 语义 nor drain/Deferred 既有合同被改变。
> 5. **内存账目与生命周期披露**：驻留 `g.waiters` backing 按历史峰值保留至 `Scheduler`/`Shared` drop（不在 Gate 内 shrink）；驻留与瞬时 candidate 严格分账（§3.1）。RCC 复用候选消除了每次 stale 的分配/释放抖动，但**可能延长大容量 candidate 的存活时间**（在持续竞争追赶期间该候选 backing 一直驻留在锁外局部变量里直到安装或不再需要的早退）——必须测量同步 burst 下的峰值，且 **`try_reserve_exact` 请求值不是物理内存硬上限，Vec 实际 `capacity()` 才是观测值**。
> 6. **复杂度双层披露**：普通 `push` 单次最坏 `O(1)`；单次扩容安装 `candidate.append` 在 Gate CS 内搬移 `O(当前 waiter 数)` 个指针（零分配但**非 O(1)**，会延迟并发 Gate 参与者）；生命周期摊销指针搬移为 `O(1)`（§3.2 证明，不依赖 allocator 内部行为）。**摊销 O(1) 不建立单次临界区时长上界**，尾延迟须由 §3.3 预注册非劣判据单独验证。

---

## 2. 两阶段实现映射：当前代码 vs 拟修订 RCC 补丁

源码基线：PR 当前 head `fcc2bfb` 的 `std-ext/src/scheduler.rs`（生产与测试代码与 `3400817` 完全一致）。**截至该 head，RCC 尚未在仓库代码中实现**：现码 candidate 在 loop 内每次新建、`:2443` 对 `2*snap_cap` 仍用 `saturating_mul`、`:2515–2522` B4 仅查 `>= len+1`、`:2528–2530` 不足分支直接 `drop` candidate 后重试。下文所有实现与集成测试门禁均为 **`PENDING`**。

### 2.1 当前实现与 v4 RCC 规范的精确差异

| 阶段 | 当前源码位置与行为（行号对 `fcc2bfb` 实测） | 与 RCC 规范的差异（全部待获批后实施） |
|---|---|---|
| 候选生命周期 | `prepare_waiter_spare`（`:2422`）内 `let mut candidate = Vec::new()` 在 loop 体内（`:2468`），不足分支 `drop` 后 `continue`（`:2528–2530`） | **差异 1**：需把 `Vec::new()` 提升到 loop **外**，stale 分支**删除 `drop_vec_after_gate_release(candidate)`**，保留同一候选跨 stale 复用。 |
| B1 目标计算 | `:2438–2444`：`snap_len.checked_add(1)` 已是 checked，但 `snap_cap.saturating_mul(2)` 把倍增溢出压成 `usize::MAX` | **差异 2**：统一改用纯函数 `growth_target_checked`（`checked_add` + `checked_mul`，溢出 `None` → `drop(g)` 后锁外静态字面量 panic）。 |
| B2/B3 reserve 条件 | `:2469` 每轮无条件调用 `try_reserve_outside_gate(&mut candidate, target)`（每次新空 Vec） | **差异 3**：改为 `if candidate.capacity() < target Ellipsis`，传绝对 `target`；保留候选已有容量足够时不重复 reserve。 |
| B4 安装门槛 | `:2515–2522` 仅计算 `needed = len.checked_add(1)` 并判断 `candidate.capacity() < needed` | **差异 4**：改用 `growth_target_checked(g.waiters.len(), g.waiters.capacity())` 计算实际容量几何门槛 `required_growth`（满表即 `2*cur_cap`）。 |
| stale 退避与计数 | `:2522–2530` 无 `yield_now()`，仅测试面 `cap_retry_insufficient` 计数 | **差异 5**：stale 分支释放 Gate 后在锁外做 `stale_b4_count.saturating_add(1)`（局部诊断）、锁外递增测试探针 `cap_retry_insufficient`、锁外 `std::thread::yield_now()`，绝不退出函数。 |
| 调用点与 helper | LP-3 匹配臂 `:2765–2770`：`prepare_waiter_spare(shared, node); continue 'lp1;`；`try_reserve_outside_gate`（`:2374–2384`）接收 `&mut Vec` | **零改动（符合 06:21:37Z 澄清）**：helper 签名已支持对传入的同一 `&mut Vec` 原地扩容；调用臂 3 行完全不动，也不引入新的公开 API 或返回类型。 |

### 2.2 拟议 RCC 代码补丁文本（`PENDING DESIGN APPROVAL` —— 本阶段不落地仓库代码）

> **MSRV 1.87 实证**：下方两个 Rust 代码块与验证程序 `verify_v4_rcc.rs` 中的块**逐字节一致**，已通过 `rustc +1.87.0 --edition 2021 -D warnings` 的 `--test`（4/4 单测通过，含 C1 溢出测试）和非测试 `--crate-type lib` 编译，并在 `rustc +1.96.0` 复验通过（日志见本地 `verify/msrv-rcc-v4-verification.log`）。该验证**只证明代码块语法与局部逻辑正确**，不替代仓库集成测试。

#### 2.2.1 常量与纯 checked 目标计算函数

```rust
/// Gate `waiters` 最小容量下限（0→非满的起步档；与几何倍增 `2*cur_cap` 取 max）。
const MIN_WAITER_CAPACITY: usize = 4;

/// 纯 checked 目标计算（B1 快照目标与 B4 安装门槛共用同一公式）：
/// `max(cur_len + 1, 2 * cur_cap, MIN_WAITER_CAPACITY)`；任一加法/倍增溢出返回 `None`。
/// 显式 `?` 传播 `None`（严禁 `Option::max` 链掩盖 `None`、严禁 `saturating_*`）。
fn growth_target_checked(cur_len: usize, cur_cap: usize) -> Option<usize> {
    let need_one = cur_len.checked_add(1)?;
    let need_double = cur_cap.checked_mul(2)?;
    Some(need_one.max(need_double).max(MIN_WAITER_CAPACITY))
}
```

#### 2.2.2 RCC 版 `prepare_waiter_spare`（签名 `fn ... -> ()` 与现码一致，局部 `enum B4Step` 不逃逸函数）

```rust
/// RCC（Retained-Candidate Catch-up）：跨 stale B4 竞争保留同一个空候选 Vec，锁外追平最新几何目标。
///
/// 签名与返回类型与现码完全一致（返回 `()`）：函数内部循环直到「安装成功」或「已无需安装（槽位已占 /
/// closed / stop / 表已有空位）」，正常 `return` 交调用点既有 `continue 'lp1` 重新分派。
/// 绝不因 stale B4 退役 worker、绝不触发 `close()`、绝不 panic；只有真实算术溢出与真实 `try_reserve_exact`
/// 返回 `Err` 才在释放 Gate 后走既有静态字面量 L3 失败路径。
fn prepare_waiter_spare(shared: &Arc<Shared>, node: &WorkerNode) {
    enum B4Step {
        Done,
        Stale,
    }

    // 整个入表准备尝试只创建一次 candidate，且重入 B4 安装前始终保持 len() == 0。
    let mut candidate: Vec<Arc<WorkerNode>> = Vec::new();
    #[cfg(test)]
    shared
        .z_test
        .cap_candidate_created
        .fetch_add(1, AtomicOrd::Relaxed);
    let mut stale_b4_count: u64 = 0;

    loop {
        // ---- B1：Gate 锁内快照预检（满表才继续；溢出先释放 g 再于锁外静态 panic） ----
        let base_target = {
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
                        drop(g);
                        panic!("scheduler waiter growth target checked arithmetic overflow");
                    }
                }
            }
        };
        let Some(base_target) = base_target else {
            return; // 已无需扩容：释放 g 后直接 return，调用方 continue 'lp1 重判 closed/stop/角色
        };

        #[cfg(test)]
        let target = {
            let mut t = base_target;
            let ov = shared.z_test.cap_target_override.swap(0, AtomicOrd::Relaxed);
            if ov != 0 {
                t = ov;
            }
            if shared
                .z_test
                .reserve_overflow_inject
                .swap(false, AtomicOrd::Relaxed)
            {
                t = usize::MAX; // 真实触发 try_reserve_exact 的 CapacityOverflow（无真实内存压力）
            }
            t
        };
        #[cfg(not(test))]
        let target = base_target;

        // ---- B2/B3：完全不持锁区间按需追赶容量 ----
        // candidate.len() == 0 ⇒ try_reserve_exact(target) 的 additional 参数相对 len=0，即保证 capacity >= target。
        // 严禁传 (target - candidate.capacity())（reserve 相对 len 而非 capacity，会少备！）。
        // 不解构 TryReserveError、不调用 nightly-only kind()。
        if candidate.capacity() < target {
            if try_reserve_outside_gate(&mut candidate, target).is_err() {
                drop_vec_after_gate_release(shared, candidate); // 锁外释放（Gate/State 均未持有）
                panic_waiter_reserve_failed(); // 现码既有静态字面量 panic，逐字不变
            }
            #[cfg(test)]
            shared
                .z_test
                .cap_reserve_calls
                .fetch_add(1, AtomicOrd::Relaxed);
        }

        #[cfg(test)]
        {
            debug_assert_eq!(candidate.len(), 0, "candidate 在安装前恒为空");
            shared
                .z_test
                .cap_prepared_outside
                .fetch_add(1, AtomicOrd::Relaxed);
            // 可选多轮确定性锁外同步缝（OnceLock 自 Rust 1.70 稳定；测试主线程用 Barrier 锁步推进）。
            if let Some(bar) = shared.z_test.cap_prep_barrier.get() {
                bar.wait(); // 汇合 1：candidate 已备好、不持任何锁
                bar.wait(); // 汇合 2：等待主线程完成并发推进后放行重入 B4
            }
            // 保留原有单次测试停靠缝（现码 :2492 原逻辑，兼容既有 z_cap_4/5/9 等测试）：
            if shared.z_test.cap_prep_once.swap(false, AtomicOrd::Relaxed) {
                shared.z_test.cap_prep_dock.arm();
                shared.z_test.cap_prep_dock.park();
            }
        }

        // ---- B4：重取 Gate 按当前状态全量重验证 + 实际容量几何门槛 ----
        let step = {
            let mut g = lock_gate(&shared.gate);
            if slot_of(node).is_some()
                || g.closed_g
                || node.stop.load(AtomicOrd::SeqCst)
                || g.waiters.len() < g.waiters.capacity()
            {
                drop(g);
                B4Step::Done // No longer needed：释放候选后正常返回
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
                            #[cfg(test)]
                            shared
                                .z_test
                                .last_installed_candidate_cap
                                .store(candidate.capacity(), AtomicOrd::Relaxed);
                            #[cfg(test)]
                            shared.z_test.cap_installs.fetch_add(1, AtomicOrd::Relaxed);
                            drop(g); // 先释放 Gate ⇒ candidate 现为换出的旧空 backing，随后锁外释放
                            B4Step::Done
                        } else {
                            // Stale：表仍满但候选容量不足；保留同一 candidate（绝不 drop），释放 Gate 后追赶
                            drop(g);
                            B4Step::Stale
                        }
                    }
                    None => {
                        drop(g);
                        panic!("scheduler waiter required growth capacity checked overflow");
                    }
                }
            }
        };

        match step {
            B4Step::Done => {
                // 安装成功时 candidate 为换出的旧空 backing；未安装返回时 candidate 为原候选。均在锁外释放。
                drop_vec_after_gate_release(shared, candidate);
                return; // 返回类型为 ()，调用点原样执行 continue 'lp1
            }
            B4Step::Stale => {
                debug_assert_eq!(candidate.len(), 0);
                // 绝不调用 drop_vec_after_gate_release(candidate)：candidate 保留所有权供下一轮复用与追赶。
                stale_b4_count = stale_b4_count.saturating_add(1);
                let _ = stale_b4_count; // 纯诊断局部计数（saturating），绝不参与正确性或 worker 寿命决策
                #[cfg(test)]
                shared
                    .z_test
                    .cap_retry_insufficient
                    .fetch_add(1, AtomicOrd::Relaxed);
                std::thread::yield_now(); // Gate/State 双锁外让出 CPU；不 sleep/park、无无界延迟
            }
        }
    }
}
```

#### 2.2.3 调用点与既有 helper —— **零改动声明**

现码 `LoopAction::PrepareCapacity` 匹配臂（`:2765–2770`）与 `try_reserve_outside_gate`（`:2374–2384`）保持原样，不写入任何替换代码：
- 调用臂继续执行 `prepare_waiter_spare(shared, node); continue 'lp1;`（函数返回 `()` 后自然落到 `continue 'lp1`）。
- `try_reserve_outside_gate(&mut candidate, target)` 内部即 `candidate.try_reserve_exact(target)`（含测试断言 Gate CS 外调用守卫 `!in_gate_cs_for_reserve_check()`），直接支持传入保留的 `&mut candidate`。

### 2.3 测试面辅助探针字段（仅 `#[cfg(test)]` `ZTestInfra`；生产 `Shared` 零新增字段、公开 API 零变化）

为写判别测试，在 `#[cfg(test)]` `ZTestInfra` 上增补/复用以下测试专属字段（**绝不进入非测试构建、绝不暴露公开 API**）：
- 复用现有：`cap_retry_insufficient`（stale B4 次数）、`cap_installs`、`cap_spare_skips`、`cap_drop_probe_ok`/`cap_drop_probe_fail`、`cap_prepared_outside`（阶段 B 准备轮次计数）、`last_installed_candidate_cap`、`cap_target_override`、`reserve_overflow_inject`、`cap_prep_once`/`cap_prep_dock`。
- 新增测试探针：
  - `cap_candidate_created: AtomicUsize`（每次 `prepare_waiter_spare` 进入时创建 `candidate` 处 +1；`Relaxed`）——用于证明一次 prepare 尝试内候选**只创建一次**；
  - `cap_reserve_calls: AtomicUsize`（仅在 `candidate.capacity() < target` 且实际调用 `try_reserve_outside_gate` 分支内 +1，`Relaxed`）——用于证明保留候选容量足够时不发起多余 reserve；
  - `cap_prep_barrier: OnceLock<Arc<std::sync::Barrier>>`（`OnceLock` 自 Rust 1.70 稳定；装运行时测试注入的 `Barrier`，非声明期固定值）——供多轮确定性锁步竞争测试使用。

### 2.4 诊断与可观测性诚实边界（对齐裁决稿 §2.5）

- 当前 `Scheduler` 已核实的公开读取方法仅有 `panic_count()`（`:1411`）与 `worker_passes()`（`:1416`），**没有现成受支持的公开 metrics/diagnostics 面可挂载 stale retry 计数**。
- 因此：本提案中的 `stale_b4_count`（局部 saturating `u64` 簿记，不参与任何控制流/正确性/寿命决策）与 `cap_retry_insufficient`（`#[cfg(test)]`）**一律仅定义为内部/测试诊断探针，不宣传为「运维可观测指标」**。
- 若未来需要运维级可观测，须先确认项目受支持的诊断/metrics surface 并经单独提案获批接入；**本轮绝不为扩容诊断擅自新增公开 API**。计数更新均发生在 Gate/State 锁外，原子探针用 `Relaxed` 序。

---

## 3. 内存上界、复杂度证明与预注册

### 3.1 驻留内存与瞬时 candidate 内存严格分账（含 RCC 存活时长披露）

定义：
- `P_peak` = **峰值并发存活 worker 数**（同一时刻已成功 `spawn` 且 OS 线程未终止的全部 worker 数），**与任务 `set_capacity` 完全无关**。
- `C_peak` = 运行历史中 `g.waiters.capacity()` 的最大值；几何倍增与满表安装门槛下 `C_peak = O(P_peak)`（`C_peak ≤ max(MIN_WAITER_CAPACITY, 2·P_peak)` 量级）。
- `W_ptr = size_of::<Arc<WorkerNode>>()`（64 位为 8 字节/槽，下表按 8 字节列示）。

| 账目 | 精确定义与最坏上界 | 复杂度量级 | 释放时机（RCC） |
|---|---|---|---|
| **A. 驻留 installed backing（`g.waiters`）** | `g.waiters.capacity() × W_ptr ≤ C_peak × W_ptr` | **`O(C_peak)` = `O(P_peak)` 字节** | 被下一次安装 swap 替换或 `Shared` drop 时在锁外释放 |
| **B. 安装交接窗口新旧并存** | 安装 swap 完成到锁外释放旧 backing 之间：`C_new + C_old ≤ 1.5 × C_new`（因 `C_new ≥ 2·C_old`） | **`O(P_peak)` 字节** | 释放 Gate 后立即锁外释放旧 backing |
| **C. 并发阶段 B 持有 candidate 的聚合瞬时内存** | 设同时处于阶段 B 的线程数为 `K`（`K ≤ P_peak`），每个线程至多持有 1 个 `len=0` 的 candidate，实际占用 `cap_j × W_ptr`；同步 burst 最坏聚合 `Σ cap_j` 可达 **`O(P_peak²)` 槽位字节**（64 位约 `16·P_peak²` 字节量级）。**RCC 特有性质**：stale 竞争期间该 candidate 不被提前释放，因此其 backing 内存的**存活时长**可能持续多轮 stale 直到安装成功或 B1/B4 早退，但总量上界仍受 `K ≤ P_peak` 个在途候选约束、**不会随 stale 重试次数累积增长**（复用同一 Vec） | **`O(P_peak²)` 字节（最坏）** | stale 重试期间**保留不释放**；安装成功（此时装的是旧 backing）或早退返回时在锁外一次性释放 |

> **关键口径（对齐裁决稿 §6 内存）**：
> - RCC **减少** stale retry 的分配/释放 churn（每轮不再 drop+新建），但**可能延长**大容量 candidate 的存活时间；两者必须在同步 burst 压测里同时测量峰值 RSS 与实际存活字节，不能只报 churn 减少。
> - **`try_reserve_exact` 请求值不是物理内存硬上限**：分配器元数据开销与超额分配会让真实块更大；实际观测以 Vec `capacity()` 与探针字节计数为准。
> - 下表 `P_peak ≤ 1024`（Tier L）若继续使用，**只能标为待验证的 workload envelope（待证负载包线），不能写成已证明约束**。

| 包线档位（全部 `PROPOSED` 待证负载包线） | 包线条件 | 驻留 backing 上界估算（64 位） | 同步 burst 最坏**请求字节**候选预算（`target ≈ 2C` 估算） | 定位 |
|---|---|---|---|---|
| **Tier S** | `P_peak ≤ 64` | `≤ 1 KiB` | `64 × 128 × 8 = 64 KiB` | 待验证小并发负载档 |
| **Tier M** | `P_peak ≤ 256` | `≤ 4 KiB` | `256 × 512 × 8 = 1 MiB` | 待验证中并发负载档 |
| **Tier L** | `P_peak ≤ 1024` | `≤ 16 KiB` | `1024 × 2048 × 8 = 16 MiB` | **待验证常规候选负载包线（未证明）** |
| **Tier XL** | `P_peak ≤ 4096` | `≤ 64 KiB` | `4096 × 8192 × 8 = 256 MiB` | 仅压力探针档（须预留足够宿主内存/commit，不预先承诺非劣） |

> **reserve `Err` 的溢出环境披露**：在 Windows pagefile commit 限额或严格 overcommit 系统上，Tier XL 同步齐射可能使部分 worker 的 `try_reserve_exact` 真实返回 `Err`——此时走第 4 款既有 L3 静态 fail-visible 路径退出该失败 worker，Scheduler 与其余 worker 保持开放（终态矩阵第 1 行）。这与 **stale B4（不退出、保留候选）** 完全不同。本轮不加全局扩容锁，也不设隐藏 worker 上限。

#### 3.1.2 同步 burst 测试与插桩指标（`#[cfg(test)]` 探针，随实施测试 commit 落地）

- **正确性 burst 测试**：`rcc_4_many_worker_synchronized_burst`（见 §4 测试表）。断言无重复/丢失 waiter、INV-SLOT、capacity 单调、Gate 内 `Δalloc == 0 && Δdealloc == 0`、stale 期无 candidate drop。
- **测试面资源度量指标（仅测试探针，非运维公开 API）**：记录各轮实际 `target` 请求字节、`candidate.capacity() × W_ptr` 实际容量字节、stale 次数（`cap_retry_insufficient`）、实际 reserve 调用次数（`cap_reserve_calls`）、丢弃候选字节与已安装搬移指针数（`Σ old_len`）。
- **peak RSS 测量（仅获授权后的预注册/压测脚本，统一换算 MiB 并标采集 API）**：Linux `ru_maxrss`（KiB）与 `VmHWM`（kB）；macOS `ru_maxrss`（bytes）；Windows `PeakWorkingSetSize`（bytes）。当前这些指标**均未实测（`UNVERIFIED`）**。

### 3.2 RCC 下的摊销证明（只依赖 B4 安装谓词与公开 `Vec` 语义）

**零 allocator/std 内部实现假设**（不引用 `RawVec` 源码、不假设 `capacity() == target`）。

**事实 F1（公开 `Vec` 行为）**：安装前 `candidate` 为空（`len = 0`），B4 已证 `candidate.capacity() ≥ required_growth ≥ cur_len`。`candidate.append(&mut g.waiters)` 把 `old_len = g.waiters.len()` 个 Arc 按原序 move 进 `candidate`（不 clone，`candidate.capacity()` 不变，`g.waiters` 变空）；随后 `mem::swap` 后新 `g.waiters.len() == old_len`、新容量 `C_new_actual =` swap 前 `candidate.capacity()`。换出的旧空 backing 在锁外释放。

**事实 F2（B4 安装谓词）**：每次成功安装必发生在满表（`old_len == C_old`）且 `C_new_actual ≥ required_growth = max(C_old+1, 2·C_old, 4) ≥ 2·C_old`（`C_old = 0` 时 `C_new_actual ≥ 4 > 2·C_0`）。

**定理 T1（区间摊销）**：令成功安装序列为 `1..m`，安装后容量为 `C_k`。由 F2，`C_k ≥ 2·C_{k-1}`。相邻安装区间 `I_k`（第 `k-1` 次安装完成到第 `k` 次安装开始）内：
- 无其它 `swap`，普通 `push` 不改容量 ⇒ 容量恒为 `C_{k-1}`，区间起点 `len = C_{k-2}`、终点 `len = C_{k-1}`；
- 区间内普通入表 `push` 次数 `N_push(I_k) ≥ (C_{k-1} - C_{k-2}) ≥ C_{k-1}/2`（`swap_remove` 摘除越多需要的补偿 `push` 越多）；
- 区间末端安装搬移 `moves_k = C_{k-1}` 个指针 ⇒ **`moves_k / N_push(I_k) ≤ 2`**。初始 `C_0 = 0` 首次安装搬移 0 个指针，尾部区间安装后不再搬移。

**推论（生命周期总搬移上界）**：由几何级数 `M_total = Σ C_{k-1} ≤ C_m · Σ 2^-j < C_m` ⇒ **全生命周期 Gate CS 内累计指针搬移数严格小于最终 backing 容量 `C_m`（`O(P_peak)`）**。**RCC 的 stale 重试在 Gate CS 内既不安装也不 drop candidate，对 `M_total` 的贡献严格为 0**；stale 轮数多少只影响锁外 `yield_now` 与追赶时间，不破坏上述摊销结论。

**结论**：单次安装 CS 瞬时 `O(当前 waiter 数)`（不吹 O(1)）；摊销到每次成功入表的 Gate CS 指针搬移 `≤ 2`（O(1)）；摊销结论**不构成**单次 CS 时长上界，尾延迟由 §3.3 判据承担。

### 3.3 扩容尾延迟与 `O(n)` 持锁预注册场景（`FROZEN-PENDING / BLOCKED-BY-AUTH`，本轮零采数）

> 对齐裁决稿 §6「Gate 临界区尾延迟」与 `z-canonical.md` §9.5。本节不修改冻结正典或 `unified-prereg-r4.md`，统计参数**原样继承** §9.5（`MDE_log = ln(1.05) ≈ 0.04879`（5%）、≥ 12 有效 AB/BA 配对 blocks、配对 log-ratio 95% CI、INCONCLUSIVE 处置、`>15%` 回退规则、pilot 前置 `G-R52-3`）。正式性能采数保持 **`BLOCKED-BY-AUTH`**，未获明确采数授权前不得以任何 benchmark snippet 或旧实现数据替代。

- **负载矩阵**：waiter 台阶 `N ∈ {4, 8, 16, 64, 256, 1024}`（压力档 `4096` 单列不并入包线）；同步 publisher burst `B ∈ {2, 8, 32, 64}`（`N ≥ 256` 加测 `B = N` 齐射档）；用**锁外** `Barrier`（重入点位于 `try_reserve_exact` 之后、重取 Gate 之前）集中对齐候选入 B4。背景模式：`L0` 纯 burst、`L1` 并发 `cancel`（含非最早取消）、`L2` 并发 `WorkerHandle` drop（stop P4′）/respawn、`L3` 并发 `close` 窗口（只报退出收敛与单臂分布）。
- **测量指标**（Gate CS 内只写预分配无锁环形缓冲槽，零分配零格式化零 IO）：
  - `M-CAP-1` Gate acquire wait / hold（分层：普通 push、安装 CS、`notify_four_sites` CS）p50/p95/p99/max（观测极值注明非数学最坏）；
  - `M-CAP-2` 每次安装 `old_len`、`C_old`、`C_new_actual`、安装 CS hold 时长与安装前 stale 次数；
  - `M-CAP-3` `cancel` 两段延迟（线性化 CAS 段 / 通知完成段各自 p50/p95/p99/max 与差值分布）；
  - `M-CAP-4` register 提交延迟与 register-to-park 延迟；
  - `M-CAP-5` 候选 requested bytes / 实际 `capacity()` bytes、同时存活候选数、`cap_retry_insufficient`（stale B4 次数）与 `cap_reserve_calls`（实际 reserve 次数）、候选 drop 次数、reserve 失败次数；
  - `M-CAP-6` 峰值 RSS（按 OS 单位换算 MiB 并注明采集 API）；
  - `M-CAP-7` publisher throughput 与 worker wake latency 分布。
- **硬非劣判据与可用性并列**：`Gate wait p99`、`安装 hold p99`、`cancel 通知完成 p99` 的配对 log-ratio 95% CI 上界不得超过 `MDE_log`（越上界按 D-Z2 优化或回退；跨 0/判别力不足记 `INCONCLUSIVE`）；Tier S/M/L 各最大规模档（含 `N = 1024`）单独过门，不允许小档掩盖大档 O(N) CS 劣化。**性能非劣必须与可用性分开报告（正确性不能替代性能，性能不能替代可用性）**。

---

## 4. 确定性测试、既有旧测试改写与定向变异计划（仓库集成测试为准）

> 全部计划均用 `dock`/`Barrier`/`Condvar`/`OnceLock` 握手精确构造交错，**禁止用 `sleep` 猜竞态**；超时（如 `wait_entered` / `recv_timeout`）**只能作为测试失败保护，绝不作为「超时后 stop worker」的 RCC 成功断言**（对齐裁决稿 §5）。在实现合入仓库并通过前，全部标记 `PENDING / UNVERIFIED`。下列测试与调整在**获批后的测试 commit** 中单独提交（与生产实现 commit 分开）。

### 4.1 裁决稿要求的 9 项 RCC 必测

| ID（拟名） | 验证目标 | 精确构造与判别断言（零 sleep） | 对应可杀变异 |
|---|---|---|---|
| `rcc_1_repeated_stale_b4_then_success` | 1. Repeated stale B4 → success | 单测 `prepare_waiter_spare`（或 worker）：用 `cap_prep_barrier`（2 方 Barrier 双 `wait()` 锁步）做 **4 轮**循环：worker 备好候选在锁外汇合 1 处等待 → 主线程在 Gate 锁内把 `waiters` 扩到容量 ≥ 候选 target 的更大值并填满 `len == capacity` → 汇合 2 放行；第 5 轮主线程不再推进表直接放行。断言：最终安装成功（`cap_installs` +1、新容量 ≥ 最后 `required_growth`），候选原序与 INV-SLOT 保持，worker 正常返回并存活。 | stale 后错误退出、B4 不查几何门槛 |
| `rcc_2_no_candidate_churn` | 2. No candidate churn | 在同一 `rcc_1` 锁步过程中记录每次汇合 1 时探针：`cap_candidate_created` 增量**恒为 1**（整次 prepare 只创建一次 candidate）；`cap_reserve_calls` 只在 `candidate.capacity() < target` 时增加；观测到的 candidate `capacity()` 序列单调不减（记录 `last_candidate_cap` 测试字段）；候选 `Drop` 在 stale 窗口内发生 **0 次**（以 `cap_drop_probe_ok` 差值只对应最终安装释放的 1 次旧 backing 验证）。不依赖 allocator 指针地址稳定性（用测试包装计数器证明）。 | stale 分支 drop candidate / 重新 `Vec::new()` |
| `rcc_3_one_worker_survival_after_stale` | 3. One-worker survival | 创建 `Scheduler` 只 spawn **1 个** worker（确保当前表 `len == capacity` 使其入表准备）。用 `cap_prep_barrier` 让**主线程充当竞争者**在锁外停靠期连续 4 轮推进 `g.waiters` 容量（夹具写测试节点），制造单 worker 多轮 stale B4。第 5 轮不再推进，随后向调度器注册 1 个到期任务并放行。断言：该唯一 worker **从未退出**（线程未结束、`worker_passes()` 持续增长）、`!sched.is_closed()`、该到期任务**由这同一个 worker 线程成功点火执行**（验证线程 id 或执行标记）；不出现 open-but-zero-workers。最后正常清理。 | stale 分支触发退出/panic/`close()`；旧退役逻辑复活 |
| `rcc_4_many_worker_synchronized_burst` | 4. Many-worker synchronized burst | `K = 64`（或包线档）个 worker 在锁外 `Barrier(K+1)` 对齐于阶段 B `try_reserve_exact` 后、B4 前，主线程确认全部就绪后一次性放行集中重入 Gate。断言：每个节点恰入表一次、`ids` 无重复无丢失、INV-SLOT 全成立、`len` 符合预期、每次安装 `capacity` 单调不减、`check_gate_invariants()` 为真、按 tag 的 Gate CS 分配探针 `Δalloc == 0 && Δdealloc == 0`。 | 并发安装竞态、INV-SLOT 破坏 |
| `rcc_5_stop_close_during_retry` | 5. Stop/close during retry | 用 `cap_prep_barrier` 把 worker 停在锁外候选准备窗：对一组设 `node.stop` 场景（或 drop `WorkerHandle` 触发 P4′ stop），对另一组设 `close()` P5′（`closed_g = true`）；随后放行 worker 进入 B4。断言：worker 在 B1/B4 重验证立即观察到 stop/close，**不走 stale 重试循环**（`cap_retry_insufficient` 增量为 0），candidate 在**锁外**释放（`cap_drop_probe_ok` +1、`fail` +0），线程随后走既有 stop/close `StepFlow::ExitNormal` 退出且 `JoinHandle` 为 `Ok`；关闭/停止后 worker 不重新进入 park（`worker_passes()` 封口不再增长）。 | B4 忽略 closed/stop 重验证、锁内 drop |
| `rcc_6_reserve_failure_distinct_from_stale` | 6. Reserve failure | 使用现有 `reserve_overflow_inject = true`（或测试包装在指定第 N 次 reserve 注入 `Err`）注入真实 `try_reserve_exact` 失败。断言：抛出的静态 `&'static str` payload 精确等于 `panic_waiter_reserve_failed()` 文本（`"scheduler waiter backing try_reserve_exact failed (CapacityOverflow/AllocError)"`），走既有 L3 死前交接与 `resume_unwind`；`cap_retry_insufficient`（stale 计数）**增量为 0**（证明未把 reserve 失败当成 stale 重试），Gate `!is_poisoned()`。若需覆盖非 `CapacityOverflow` 的注入 `Err`，通过项目自有 `#[cfg(test)]` 包装缝注入，不碰 `TryReserveError` 内部。 | reserve Err 被当成 stale 继续循环 / 吞掉 |
| `rcc_7_arithmetic_overflow_b1_and_b4` | 7. Arithmetic overflow (B1 & B4) | ① 纯函数 `growth_target_checked`：`usize::MAX` 边界全断言（`usize::MAX` 与 `MAX/2+1` 返回 `None`，`0/0→4`、`4/4→8`、`16/16→32`）。② 协议层 B1 与 B4 两处 `None` 分支分别通过测试 seam（在 B1 后/B4 前测试窗口令目标计算输入溢出或抽纯计算函数调用其溢出路径——实施测试时提供最小 `#[cfg(test)]` 算术边界注入参数，只在测试构建启用）触发：断言溢出 panic 发生在释放 Gate **之后**、Gate `!is_poisoned()`、payload 为固定静态字面量 `"scheduler waiter growth target checked arithmetic overflow"` 或 `"scheduler waiter required growth capacity checked overflow"`（按 B1/B4 分别断言），且绝不经 `saturating` 继续 reserve `usize::MAX`。 | B1/B4 使用 `saturating_mul`/`saturating_add`、持锁 panic |
| `rcc_8_drop_and_alloc_outside_gate` | 8. Drop/lock probes | 在含多次 stale、最终安装与早退丢弃场景的混合负载中，全程开启按 tag 隔离的 `#[global_allocator]` Gate CS 分配/释放计数器与 `drop_vec_after_gate_release` 的 TLS Gate CS 深度 Drop 探针（含用户捕获物 TaskCell 析构锁外既有断言）。断言：整个窗口内 Gate CS `Δalloc == 0 && Δdealloc == 0`，Drop 探针 `fail == 0`，且 `cap_drop_probe_ok` 精确等于「安装次数 + 未安装早退返回次数」（stale 次数**不计入**释放次数）。 | 把 reserve/alloc/drop 移入 Gate；stale 分支误 drop |
| `rcc_9_generation_and_workerid_boundaries` | 9. Generation / WorkerId boundary | 见 `z-337-design-closure-supplement.md` C1.4 与 C2.5：`z_gen_1_boundary_normal_increment`（`u64::MAX-1 → u64::MAX` 正常递增不误杀）与 `z_gen_2_real_abort_subprocess`（子进程实测 `register` 与 `TaskHandle::drop` 等调用上下文下溢出均在释放 Gate 后执行 `std::process::abort()` 终止、不回绕）与 `z_wid_1`（最后一个可分配 ID `u32::MAX - 1` 正常发放、下一次起 `try_spawn_worker` 返回 `ErrorKind::Other` 且消息为 `"scheduler internal worker id space exhausted"`、计数停在哨兵不回绕、Scheduler 继续服务）。 | `generation` 或 `WorkerId` 静默 wrap / 哨兵复用 |

### 4.2 必须同步改写/移除的既有测试清单（实读当前测试代码确认，实施测试 commit 逐项处理）

除裁决稿点名的「删除把固定重试耗尽视为 worker 正常退役或 L3 错误的测试」外，我们核对了 `fcc2bfb` 现有 `z_cap_*` 测试，**以下 3 处旧断言与新几何门槛 / RCC 保留语义直接冲突，若不同步改写，实施 RCC 后 CI 必红**（提前如实列出）：

1. **`z_cap_3_concurrent_candidate_insufficient_retries`（`:7428`，具体 `:7538–7561` 及 `:7500` 注释文案）**
   - 现断言：`d_prep >= d_retry` 与 `all_prep > all_retry`，注释明写「放行后每次不足 retry 都必须重新备新 candidate / 重新分配新 candidate」；`:7500` 断言文案写 `"unlock→drop→retry 分支"`。
   - **RCC 改写**：把 `cap_prepared_outside` 保持为阶段 B 轮次计数，但断言改为 **候选复用判据**：窗口内 `cap_candidate_created` 增量对应每个发布者**恰 1 次**创建（stale 不增创建数），`cap_retry_insufficient > retry0` 仍证明 stale 分支非空命中，`cap_drop_probe_fail == 0` 保留，断言文案改为 `"unlock→retain-candidate→yield→retry 分支"`，删除「每次 retry 必须重新分配新 candidate」的旧断言。
2. **`z_cap_5_old_and_candidate_drops_happen_outside_gate`（`:7683`，具体 `:7738–7742` 恒等式）**
   - 现断言：`assert_eq!(ok1 - ok0, (ins1 - ins0) + (sk1 - sk0) + (rt1 - rt0))`——**强制每次 stale `rt` 都必须对应一次 Drop 释放**，RCC 下 stale 不 drop，必红。
   - **RCC 改写**：恒等式改为 `ok1 - ok0 == (ins1 - ins0) + (sk1 - sk0)`（释放次数只来自「安装换出的旧 backing」与「无需安装而返回释放的候选」，stale 重试释放 0 次），并增补一个**确定性 stale 子场景**断言「stale 发生期间 `ok` 增量恰为 0 且 `fail` 增量为 0，直到最终安装/早退才释放 1 次」——这比旧等式更强地同时钉住了「stale 保留候选」与「释放全在锁外」。同步更新 `:7729` 注释中「两者都经锁外 drop」的不精确括注（spare skip 会 drop，stale retry 不 drop）。
3. **`z_cap_9_stage_b_guard_clauses_exact` 中的 `S_exact` 子用例（`:8216–8277`）**
   - 现构造：`push_fixture_nodes(..., 4)` 使 `l = c = 4`（满表），设 `needed = l + 1 = 5`，注入 `cap_target_override = 5`，断言「0 次 retry、`last_installed_candidate_cap == 5`」——这是按**旧 `len + 1` 门槛**设计的临界相等用例；在新几何门槛下 `required_growth = 2*4 = 8`，`cap=5` 已属于 stale 会重试到容量 8。
   - **改写**：把 `S_exact` 的 `needed` 改为 `growth_target_checked(l, c).unwrap()`（`4,4` 时为 `8`），保留 `cap_target_override = needed` 与全部断言结构不变——这样 `candidate.capacity() == required_growth == 8` 依然是「恰好等于几何门槛」的临界用例，**继续钉住 `<` vs `<=` 边界变异**（M-B4-LE：`required_growth` 比较从 `<` 改成 `<=` 仍会在 `S_exact` 多退一次循环而被杀红）。
   - `z_cap_9` 的 `S1`–`S4` 与 `S5`/`S6` 经逐行核对均为 B1/B4 早退守卫或 spare 跳过路径，RCC 下语义不变（实施测试 commit 跑全套确认并在回执附证据）。

### 4.3 定向变异必测清单（10 项，对应裁决稿 §5）

| # | 注入变异（改坏后预期测试必红） | 杀死它的测试 |
|---|---|---|
| M-R1 | stale B4 分支调用 `drop`/`drop_vec_after_gate_release` 释放 candidate | `rcc_2`（候选创建数与释放计数断言）、`rcc_8` |
| M-R2 | stale B4 分支重新 `candidate = Vec::new()` 重建候选 | `rcc_2`（`cap_candidate_created` 变成 `1 + stale数` 红） |
| M-R3 | stale B4 分支返回退出信号 / 调 `close()` / `panic!`（退役或关闸路径） | `rcc_3`（单 worker 存活与执行断言）、`rcc_1` |
| M-R4 | B4 只检查 `candidate.capacity() >= len + 1` 而不检查 `required_growth` | `z_cap_10` / `rcc_1`（`cap=20 < required_growth=32` 被误装 → 重试计数为 0 红） |
| M-R5 | B1/B4 使用 `saturating_mul`/`saturating_add` 代替 `checked_*` | `rcc_7`（纯函数边界断言 `None` 红） |
| M-R6 | 将 `try_reserve_exact` 返回 `Err` 当成普通 stale retry（不计 panic 而是 continue） | `rcc_6`（未按预期触发 L3 静态 panic、超时失败保护红） |
| M-R7 | 将 candidate 的 reserve/alloc/drop 移入 Gate CS 内执行 | `rcc_8`（Gate CS `Δalloc`/`Δdealloc` 或 Drop 探针 `fail` 非零红） |
| M-R8 | 在 append/swap 前改变 waiter 顺序、漏更新/错位 `wait_slot` 或 `Arc::clone` 替代 move | `z_cap_2` / `rcc_4`（INV-SLOT 与顺序断言红） |
| M-R9 | 删除 worker 入睡前 generation 最终 recheck（Wake Gate 层） | `t_zb6_h3_recheck_abandons_stale_db` 及 Wake Gate 对照表所列变异测试（见 `z-337` Wake Gate 节） |
| M-R10 | `generation` 或 `WorkerId` 静默 `wrapping`/溢出回绕 | `z_gen_2_real_abort_subprocess`（子进程退出方式断言） / `z_wid_1` |

---

## 5. 门禁与验收状态矩阵（严格独立，含 Availability 门）

| Gate | 完成定义 | 当前状态（commit `fcc2bfb`） |
|---|---|---|
| **Design** | 三方案比较 + RCC 算法（含调用形状、诊断边界）+ C1/C2 + CD 独立决策 + 文档交叉引用一致 | `PROPOSED`（本修订按 06:29 裁决稿同步；待维护者复核文档一致性后裁决） |
| **Implementation** | RCC/C1/C2 实际进入生产代码，`prepare_waiter_spare(...) -> ()` 与 LP-3 调用者合同未变 | **`PENDING`**（当前分支仍是旧实现，尚未获批改生产代码） |
| **Correctness/Test** | 仓库集成确定性测试、全 scheduler tests、定向 mutation、MSRV 1.87 全过 | **`PENDING`**（旧实现 CI 与独立 snippet 验证均不计入 RCC 验收） |
| **Availability** | 单 worker 与同步 burst 不发生 stale 引起的 worker 退役/零 worker；stop/close 正确；无 open-but-zero-workers | **`PENDING RCC 集成证据`** |
| **Performance** | 授权后按预注册 ≥12 配对采样，尾延迟/吞吐/RSS 结论完整 | **`BLOCKED-BY-AUTH / UNVERIFIED`**（本轮零采数） |
| **Contract** | `#52/#109` 与 CD-1..CD-4 有维护者明确逐项批准记录 | **`PROPOSED`（未批准）** |
| **Security** | 仅声明变更面及审计范围 | 未新增第三方依赖/FFI/公开 API 攻击面，但**未进行独立安全审计，不标安全通过** |

---

## 6. 后续执行顺序（对齐裁决稿 §7 与 §9，未获批前停在第 1 步）

1. **本轮（文档-only）**：仅同步本文件、`z-337-design-closure-supplement.md`、相关交叉引用与非冻结 `SHA256SUMS-gate-supplement`；不碰生产代码与测试代码、不碰冻结 canonical 与历史 SUMS、`#52/#109` 原票正文。所有提案维持 `PROPOSED`。
2. **设计复核门**：维护者审阅文档一致性与合同边界（含 CD-1..CD-4 是否单独批准——未单独批准前即使其它实现获批也不默认改 `cancel` 合同）。
3. **生产实现 commit（获批后，单独一个 commit）**：只实现 RCC 与 C1/C2 生产代码改动（保持 `prepare_waiter_spare(...) -> ()` 和 LP-3 调用者原形，不新增公开 API/依赖），不与设计文档或测试改动混在同一 commit。
4. **测试与变异 commit（紧随其后的另一个单独 commit）**：按 §4.1 新增确定性测试、按 §4.2 改写既有冲突断言、加入 §4.3 定向变异用例。
5. **仓库门禁验证**：`cargo +1.87.0 check -p udf-std-ext --lib`、定向测试、`cargo +1.87.0 test -p udf-std-ext --lib scheduler`、fmt、clippy/doc `-D warnings`、全部 scheduler 测试、三平台 CI（含 feature isolation 与 MSRV job）及定向 mutation 全杀后，方可把 Correctness/Test 与 Availability 标 PASS（须维护者确认）。独立安全审计不在本计划中，Security 只按实际审计范围陈述。
6. **性能与合并**：正式性能采数单独等待 `BLOCKED-BY-AUTH` 解锁与预注册采样；PR #338 在所有适用门禁通过且获维护者**明确合并授权**前始终保持 **Draft / open**。

---

## 7. 生效与回填记录（维护者批准后方可填写）

- **当前状态**：`PROPOSED`（禁止擅自在获批前改为 `APPROVED`）。
- 待维护者批准后另建**新的独立正式 `SHA256SUMS` 文件**记录已批准文件哈希（历史冻结 `SHA256SUMS*` 与开发期 `SHA256SUMS-gate-supplement` 保持只读不改写历史版本），并在此回填批准评论 URL、批准日期与显式生效版本号。
