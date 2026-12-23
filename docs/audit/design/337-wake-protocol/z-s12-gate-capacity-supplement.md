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

#### 2.3.1 锁外阶段 B 测试停靠钩子与目标匹配（支撑 §4.4 / §4.5；全部 `#[cfg(test)]`，生产零字段零分支）

审计方 07:43 补充要求「只在测试中使用的 hooks/注入，不加生产同步、不加公开 metrics API、不加生产故障注入分支」，同时要求「在命名转换点用 barrier 停住被测方」。二者通过以下**纯 `#[cfg(test)]` 字段 + 纯无锁区钩子**同时满足：

- **4 个固定钩子点（全部位于 Gate guard 与 State guard 均为 0 的无锁区）**：
  - `H_B1_DONE`：B1 块结束（`g` guard 已 drop、`base_target` 已算出）之后、`if candidate.capacity() < target` 判断与 B2 reserve **之前**；
  - `H_RESERVE_DONE`：B2/B3 reserve 完成之后、任何 B4 动作之前（候选容量已备好，`candidate.len() == 0`）；
  - `H_PRE_B4`：即将执行 B4 `lock_gate` **之前**（该点紧邻现有 `cap_prep_once`/`cap_prep_dock` 缝，既有单次缝保留兼容）；
  - `H_STALE`：B4 `Stale` 分支内 `drop(g)` 释放 Gate **之后**、`std::thread::yield_now()` 之前（证明上一轮已判 stale、Gate 已释放、`candidate` 仍由本线程持有）。
- **按目标 `node.id` 精准拦截（非参与线程零干扰、跨测试实例零串扰）**：在 `#[cfg(test)]` `ZTestInfra` 上预分配固定槽数 `RCC_HOOK_SLOTS = 32` 的四组 `SettleGate` 数组（`cap_docks_b1_done` / `cap_docks_reserve_done` / `cap_docks_pre_b4` / `cap_docks_stale`，槽下标 `1..32`，槽 `0` 留空永不用作拦截）及对应的 `slot_target_worker_id: [AtomicU32; 32]`（每槽独立的候选目标 `WorkerId` 数组，下标 1..32，默认 `u32::MAX` 不命中任何真实 worker）。测试主线程在 `spawn_worker()` 或裸线程调用前把目标 contender 的 `node.id` 写入某空闲槽 `k`（裸线程用预分配 `WorkerId`；真实 `spawn_worker` 在主线程单点串行 spawn 且测试期间无其它 spawn 时，可读 `shared.next_worker_id.load(Relaxed)` 预取下一个将分配的 `id` 并核对 `wh.node.id == 预取值`）。钩子内部（仅 `#[cfg(test)]` 且锁外）仅当 `node.id` 与某已布防槽的目标 `id` 相等时才调用该槽 `SettleGate::park()`；**非参与 worker、其它测试实例的 worker（`ZTestInfra` 挂在各自 `Shared` 上）与主线程均不会命中槽位**。所有停靠均为 Condvar 阻塞等待，不占 CPU 自旋、不在任何 Gate/State 锁内。
- **同步纪律与超时纪律**：主线程用 `wait_entered(timeout)` 等待目标进入指定槽钩子——**返回 `false` 只判失败**：主线程必须先对全部槽调 `release()` 唤醒所有可能停靠的线程并 `join` 回收，再 `panic!`，绝不留下永久挂死线程；超时时间本身从不作为任何正确性断言。
- **与 §2.2.2 代码块的关系**：为保持 §2.2.2 已做 MSRV 1.87 逐字节验证的补丁文本可复验，**§2.2.2 代码块本身不改**；上述 `#[cfg(test)]` 钩子调用语句在获批后的**测试 commit** 中按上述 4 个锚点以 `#[cfg(test)] { ... }` 块插入（`H_B1_DONE` 处顺带用预分配原子数组记录 `(candidate.capacity(), base_target)` 序列供 §4.4.1 逐轮等价断言）。生产构建下这些 `#[cfg(test)]` 块整体消失，不引入任何生产字段、原子读、分支、锁/Condvar、`yield_now` 之外的逻辑或 fault 注入路径。
- **Phase B 在途计数探针（供 W7 setup 核验在途追赶 contender 数）**：`#[cfg(test)] ZTestInfra` 增加 `cap_in_phase_b: AtomicUsize`——进入 `prepare_waiter_spare` 时用 RAII guard 使计数 `+1`、guard `Drop`（含 panic unwind）时 `-1`（因此 `cap_in_phase_b` 恒等于**当前正处于 `prepare_waiter_spare` 执行体内部、尚未返回的 worker 线程数**）。非测试构建零字段零开销。

### 2.4 诊断与可观测性诚实边界（对齐裁决稿 §2.5）

- 当前 `Scheduler` 已核实的公开读取方法仅有 `panic_count()`（`:1411`）与 `worker_passes()`（`:1416`），**没有现成受支持的公开 metrics/diagnostics 面可挂载 stale retry 计数**。
- 因此：本提案中的 `stale_b4_count`（局部 saturating `u64` 簿记，不参与任何控制流/正确性/寿命决策）与 `cap_retry_insufficient`（`#[cfg(test)]`）**一律仅定义为内部/测试诊断探针，不宣传为「运维可观测指标」**。
- 若未来需要运维级可观测，须先确认项目受支持的诊断/metrics surface 并经单独提案获批接入；**本轮绝不为扩容诊断擅自新增公开 API**。计数更新均发生在 Gate/State 锁外，原子探针用 `Relaxed` 序。

---

## 3. 内存上界、复杂度证明与预注册

### 3.1 驻留内存与瞬时 candidate 内存：无条件精确式 vs 条件性 `α` 估算（对齐 Vec 公开契约）

定义与契约前提（明确区分「std 契约保证」与「额外假设」）：
- `P_peak` = **峰值并发存活 worker 数**（同一时刻已成功 `spawn` 且 OS 线程未终止的全部 worker 数），与任务 `set_capacity` 无关。
- `C_inst_actual(t)` = 时刻 `t` 已安装 backing `g.waiters.capacity()` 的**实际**容量；`C_peak_actual = max_t C_inst_actual(t)` 为运行期观测到的最大实际容量（探针可测）。
- `W_ptr = size_of::<Arc<WorkerNode>>()`（64 位目标为 8 字节/槽，以下公式中的 `× W_ptr` 即槽位字节）。
- **Rust `Vec` 公开契约边界**：[`Vec::try_reserve_exact`](https://doc.rust-lang.org/std/vec/struct.Vec.html) 只保证成功后 `capacity() ≥ len + additional`（下限），官方文档明确分配器**可能提供超出请求量的空间**（capacity 不必等于精确最小请求量），且标准库契约**没有给出最大超配比例的常数上界**。因此，**仅凭标准库契约，不能把实际 `capacity()` 硬折算成只依赖 `P_peak` 的上界**。

#### （A）不引入任何分配器超配假设时，严格可证明/可测的表达

1. **驻留 installed backing**：字节数**精确等于 `g.waiters.capacity() × W_ptr = C_inst_actual(t) × W_ptr`**，运行期最大值为 **`C_peak_actual × W_ptr`**。这是精确恒等式（实测 `C_peak_actual` 即得精确峰值驻留槽位字节），**不写成无条件 `O(P_peak)` 硬上界**。
2. **安装交接瞬间新旧并存**：swap 后、锁外释放旧 backing 前，旧 backing 字节数为 `C_old_actual × W_ptr`、新 backing 为 `C_new_actual × W_ptr`。由 B4 安装下限保证 `C_new_actual ≥ required_growth ≥ 2·C_old_actual`（契约下限，恒成立）⇒ 该极短窗口总字节 `= (C_new_actual + C_old_actual) × W_ptr ≤ 1.5 · C_new_actual × W_ptr`（相对新实际容量的比例界成立；绝对字节仍以实测 `C_new_actual` 为准）。
3. **并发阶段 B 候选聚合瞬时内存**：同一时刻处于阶段 B、持有未安装候选 `candidate` 的并发线程数记为 `K_live`。由 Rust 所有权与局部变量语义**可无条件证明 `K_live ≤ P_active_phaseB ≤ P_peak`**（`candidate` 是每个 OS 线程栈上非 `Clone` 的单一局部变量，一个线程同一时刻至多持有一个 candidate）。聚合瞬时候选字节**精确等于**：
   **`Σ_{j=1}^{K_live} (candidate_j.capacity() × W_ptr)`**（即「**不超过 `P_peak` 个实际 `capacity()` 项之和**」）。
   - 其中**候选个数上界 `K_live ≤ P_peak`** 是无条件可证的；
   - **但每项 `candidate_j.capacity()` 的实际字节不能仅凭 std 契约进一步收敛成只依赖 `P_peak` 的函数**（分配器超配无契约上限）⇒ 故**不引入前提时，不写无条件 `O(P_peak²)` 硬上界**。

#### （B）附加显式分配器有界超配前提 `H(α)` 时的条件性复杂度估算（条件估算，非契约保证）

- **前提 `H(α)`**：给定负载与分配器环境中，每次对空候选（`len = 0`）调用 `try_reserve_exact(target)` 实际得到的容量满足 **`target ≤ candidate.capacity() ≤ α · target`**（常数 `α ≥ 1`）。`α` **不是标准库契约值**，而是需要由测试/基准探针实测 `candidate.capacity() / target` 分布验证的经验工作负载前提。
- 在 `H(α)` 成立的前提下（生产场景 `waiters` 内均为真实 worker 节点，满表时 `len = C_old_actual ≤ P_active ≤ P_peak`）：
  - B4 请求目标 `target = max(len+1, 2·len, 4)`，满足 `target ≤ max(2·P_peak, 4) ≤ 4·P_peak`；
  - **installed backing 为条件性 `O(P_peak)`**：安装后实际容量 `C_new_actual ≤ α · target ≤ α · max(2·P_peak, 4)`，即槽位数 `≤ α·max(2·P_peak, 4)`（`α` 视为常数时 `O(P_peak)`，64 位下槽位字节数条件性不超过 `α·max(2·P_peak,4)·8`）；
  - **并发候选聚合为条件性 `O(P_peak²)`**：在 `H(α)` 下每个在途候选 `candidate_j.capacity() ≤ α·max(2·P_peak, 4)`，且 `K_live ≤ P_peak` ⇒ 聚合瞬时槽位字节满足精确条件上界式 **`Σ candidate_j.capacity() × W_ptr ≤ K_live · α·max(2·P_peak,4) · W_ptr`**（`α` 为常数时为 `O(P_peak²)`）。
- **回退关系**：一旦实测发现 `capacity()` 超配超出所设 `α`，`H(α)` 失效，结论自动退回（A）的精确求和式与实测值，不得继续用条件估算当验收硬上界。**§3.2 的摊销指针搬移证明不受 `H(α)` 影响**（§3.2 只使用 `C_new_actual ≥ 2·C_old_actual` 的**下限**事实，而 `capacity() ≥ 请求 target` 的下限由 Vec 契约无条件保证）。

#### （C）请求容量模型 / 参考预算（**不是实际驻留内存或 RSS 上界**）

> 以下表格全部是**「请求容量模型 / 参考预算」**：以假设的请求规模 `C_req` 和请求目标 `target_req` 代入公式算出参考字节数，用于规划测试宿主内存余量与压力测试档位，**绝不称为实际驻留 backing 上界、也不称为实际内存硬上限**。实际 `Vec::capacity()`、实际候选字节、分配/释放次数与峰值 RSS **一律以探针实测为准**（未测前均标 `UNVERIFIED`）；分配器超额分配与元数据/页对齐开销都会使实际占用高于模型请求字节。

| 参考档位（均为参考模型，非硬上界） | 参考并发规模参数 `P_ref`（待验证 workload envelope） | 驻留请求容量模型对应字节估算（按 `C_ref ≈ 2·P_ref` 模型代入 `C_ref × W_ptr`） | 同步 burst 候选**请求**字节参考模型（`P_ref` 个 contender 各请求 `target_req ≈ 2C_req` 代入 `P_ref × target_req × W_ptr`） | 用途说明 |
|---|---|---|---|---|
| **Ref S** | `P_ref = 64` | `128 × 8 = 1,024 B`（模型请求值，非实际驻留上限） | `64 × 128 × 8 = 65,536 B`（**64 KiB 模型请求字节**，非实际分配硬上界） | 小并发请求模型参考 |
| **Ref M** | `P_ref = 256` | `512 × 8 = 4 KiB`（模型请求值） | `256 × 512 × 8 = 1 MiB`（模型请求字节） | 中并发请求模型参考 |
| **Ref L** | `P_ref = 1024` | `2048 × 8 = 16 KiB`（模型请求值） | `1024 × 2048 × 8 = 16 MiB`（模型请求字节） | **待验证 workload envelope 的参考预算点**（`P_peak ≤ 1024` 不是已证明约束） |
| **Ref XL（压力探针档）** | `P_ref = 4096` | `8192 × 8 = 64 KiB`（模型请求值） | `4096 × 8192 × 8 = 256 MiB`（模型请求字节） | 仅压力边界测试参考；宿主必须另留超配/RSS 余量，不单凭此模型申请物理内存 |

> **超包线 reserve `Err` 的披露**：在 Windows pagefile commit 限额或严格 overcommit 系统上，高并发 burst 可能使部分 `try_reserve_exact` 真实返回 `Err` —— 按 §1 第 4 款走既有锁外静态字面量 L3 fail-visible 路径退出该失败 worker，Scheduler 其余 worker 保持开放（与 **stale B4 不退出**严格区分）。本轮不引入全局增长锁，也不设隐藏 worker 上限。

#### 3.1.2 同步 burst 测试与插桩指标（`#[cfg(test)]` 探针，随实施测试 commit 落地）

- **正确性 burst 测试**：`rcc_4_many_worker_synchronized_burst`（确定性初始满表夹具、K 人到齐前禁入 B4 的 Condvar 到齐闸、前置到齐证明与清理方式详见 §4.1 表行与 §4.1.1 展开规格）。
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

**推论（生命周期总搬移上界）**：由几何级数 `M_total = Σ C_{k-1} ≤ C_m · Σ 2^-j < C_m` ⇒ **全生命周期 Gate CS 内累计指针搬移数严格小于最终 backing 容量 `C_m`（`C_m` 为实测最终实际容量，严格式写作 `M_total < C_m`；仅在满足 §3.1（B）的 `H(α)` 条件下才折算为 `O(P_peak)`）**。**RCC 的 stale 重试在 Gate CS 内既不安装也不 drop candidate，对 `M_total` 的贡献严格为 0**；stale 轮数多少只影响锁外 `yield_now` 与追赶时间，不破坏上述摊销结论。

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

#### 3.3.1 OLD↔NEW 同口径基准协议（对齐审计方 07:43 补充 C；全部门 `FROZEN-PENDING / BLOCKED-BY-AUTH`，未授权零采数）

> **核心纪律**：不得因 RCC 在算法上避免了候选重建就口头宣称「更快」或「更省」。OLD 与 NEW 的比较必须同编译器、同目标三元组、同机器、同分配器、同负载与同测量协议，且先冻结判据再采数。正式采数前还须满足冻结 §9.5 的三层解锁序（正确性门全绿 + mutation 改坏→红→还原归档 + 维护者验收 + 实现 SHA 回填）及 G1–G8 / G-R52-1..5 前置门。**当前状态：计划已写全，正式性能采数 `BLOCKED-BY-AUTH`，零性能读数。**

- **OLD / NEW 定义与基线 SHA 锁定**：
  - **OLD**：`std-ext/src/scheduler.rs` 生产与测试基线 `3400817`（已核实与 PR #338 当前生产代码逐字节一致）；正式采数脚本在 manifest 中写入 OLD 完整 commit SHA 与 `scheduler.rs` blob 哈希。
  - **NEW**：同一基线树上**只叠加已获批的** §2.2 RCC 生产补丁与获批 C1/C2 生产补丁；正式采数脚本在 manifest 中写入 NEW 实现 commit SHA 与 `scheduler.rs` blob 哈希（未获批实现落地前不存在 NEW，禁止拿现码旧实现冒充 NEW 预跑充数）。
  - **对称测试面**：为使 `#[cfg(test)]` 探针开销两侧完全一致，**OLD 工作树在测试构建时叠加与 NEW 完全相同的 `#[cfg(test)]` 基准驱动模块与 `ZTestInfra` 探针字段定义**（OLD 的 `prepare_waiter_spare` 生产控制流保持原样：loop 内新建 candidate、stale 即 drop 重建；测试钩子采样槽照写、值自然反映 OLD 的重建行为）。这与冻结 §9.5 `M-R52-1` 采用「测试面（`cfg(test)` runner）」的口径一致；若维护者额外要求非 `cfg(test)` 面交叉核验，获批后另用纯公开 API 外部驱动 example 补测，不改本主口径。
- **工具链 / 构建 / 分配器 / 机器冻结**：编译器锁定 pinned **`cargo +1.96.0`**（与仓库正式 bench/perf 口径一致；MSRV `1.87` 仅作编译兼容门，不与 `1.96.0` 性能读数混池），manifest 记录完整 `rustc +1.96.0 -vV`、`cargo -V`、`Cargo.lock` 哈希、完整 `RUSTFLAGS`/`CARGO_*` 环境、目标三元组、CPU 型号/物理核数/微码、OS 版本/build、电源计划与性能模式。命令统一为 `cargo +1.96.0 test -p udf-std-ext --release --locked --lib <HARNESS> -- --ignored --exact --nocapture`。`udf-std-ext` 默认特性集为空、无三方运行依赖，`scheduler` 单元测试链接现码 `#[cfg(test)] #[global_allocator]`（内部严格转发 `std::alloc::System`）——OLD 与 NEW 分配器完全相同。采数机器在采集窗内关闭浏览器/索引/杀软扫描等无关负载，固定电源性能档，进程设置固定 CPU 亲和性掩码（掩码写入 manifest）。
- **驱动与真实钟**：全部 worker 层负载使用 **`SystemClock` + 真实 `sched.spawn_worker()` OS 线程**（继承 G-R52-5 / C-14：禁止用 MockClock 配真实 worker）。除特定纯 producer 吞吐层外，worker 通过公开注册/取消/周期重臂/停机 API 驱动；内部 `candidate`/`capacity()`/计数探针在同 crate `#[cfg(test)]` 测试模块内读取，**不新增任何公开 metrics API、不新增 `std-ext` 第三方依赖**。
- **子进程配对隔离（使 Peak RSS / CPU 时间可精确配对）**：基准驱动写为 `#[test] #[ignore]` 测试 harness（拟名 `z_prereg_old_new_bench`）。每个采样 block 由外层预注册 Python/PowerShell 脚本用 `std::process::Command` 语义**新起一个干净测试二进制子进程**运行，固定 `--exact` 参数与 `PREREG_SIDE=old|new` / `PREREG_STRATUM=Wk` / `PREREG_SEED` 环境参数；**OLD 与 NEW 绝不在同一进程内先后混跑**（避免堆碎片、已驻留页与 `VmHWM`/`PeakWorkingSetSize` 单调历史最大值被前序 run 污染）。每个配对 block 内 OLD/NEW 按预注册随机或交替 AB/BA 顺序相邻执行，共享同一时间段机器状态。
- **热身后丢弃与样本独立落盘**：正式采样前每个层先跑 `WARMUP_BLOCKS = 5` 个未计量配对 block（同时承担 §9.5 `G-R52-3` 的 2-block pilot 稳定性核验；warm-up 数据全部丢弃不入 CI）。每个 block 内部先跑固定时长的 warm-up（预注册 `T_WARM = 2.0s` 或固定操作数 `N_WARM`，按层预先固定写入 manifest）再进入固定时长计量窗（`T_MEAS = 3.0s`，吞吐类按固定窗内完成操作数计吞吐；**W7 例外为逐样本独立实例重复测量：预注册 `N_CLOSE = 200` 个样本（stop 与 close 在各自的每个 W7 追赶参数档 `P_W7_A`/`P_W7_B` 下各采 200 个独立样本），每个样本都新建一个全新 `Scheduler` 实例、只执行一次对应的 close 或目标 worker stop 后完整 join 回收并丢弃该实例，样本按顺序一个接一个执行 ⇒ 任一时刻最多只有 1 个存活被测环境**，因此 W7 的 Peak RSS 不会被 200 个并发/累积 `Scheduler` 叠加污染）。所有延迟样本写入**测量前一次性预分配的内存缓冲**（容量上限预注册冻结，满则计数溢出并判该 block 无效，绝不运行时扩容），测量窗结束后才统一排序计算 p50/p95/p99/p99.9/max（max 一律标注「观测极值，非数学最坏界限」）并序列化原始逐样本数组与汇总到 JSONL。外层脚本每收完一对 block **立即原子落盘**（写 `.tmp` 后 rename）并保留原始样本与当轮完整 env manifest。

#### 3.3.2 七个必测工作负载层（W1–W7；参数先验冻结，种子固定）

> **精确术语与线程核算恒等式（W3/W6 及全性能层统一执行）**：
> - `W_threads` = 当前存活的**调度器 OS worker 线程数**（全部由 `sched.spawn_worker()` 真实创建并处于 `worker_loop` 中的线程数；不含外部 producer 线程）；`P_waiters = g.waiters.len()` = Gate `waiters` **表内**等待者条目数（`set_capacity` 只限制任务注册条数，不是 worker/waiter 上限）；`P_prod` = 外部驱动/通知 producer 的独立 OS 线程数（producer 不是 scheduler worker，不计入 `W_threads`，但计入进程总线程预算）；**进程总 OS 线程数 `T_total = W_threads + P_prod`**（主控 harness 线程是否计入在 manifest 固定说明并全程一致）。
> - **表内/表外精确恒等式**（依据 `owner_out_of_table` 与 `INV-BACKUP` 不变量：`:2037–2046`）：`timer_owner` 在 `waiters` **表外**（`slot_of == None`），而 `backup`（若存在）在 `waiters` **表内**（计入 `P_waiters` 而非额外名额）；其余处于 Phase B 未入表、回调执行中（`Running` 已摘槽）、或交接途中的 worker 也不在表内。故严格成立：**`W_threads_alive = P_waiters + I(timer_owner.is_some()) + N_other_outside_non_owner`**（`N_other_outside_non_owner` = 既非 `timer_owner` 又不在 `waiters` 的存活 worker 数）。
> - **基线与 burst 最小 worker 数**：稳态无回调在途、无未入表 contender 时建立 `P_waiters = N` 的基线，需要**至少 `N + 1` 个真实 OS worker**（1 个表外 `timer_owner` + N 个表内 waiter；若有 backup 它就是这 N 个表内 waiter 之一，不再加 1）。同步 burst 对齐时若另有 `B` 个处于 Phase B 且尚未入表的 OS contender，则该对齐瞬间 **`W_threads = N + 1 + B`**，进程总线程 **`T_total = N + 1 + B + P_prod`**。
> - **性能样本只用真实 OS worker**：W1–W7 正式性能样本中**禁止放入没有对应 OS 线程的 fixture `WorkerNode` 节点冒充 `P_waiters`**（无 OS 线程的 fixture 只用于 §4.1/§4.4/§4.5 的正确性测试，绝不混入性能样本池）；所有 `P_waiters` 都由真实 `spawn_worker()` 的 idle worker 经真实 LP-3 publish 入表形成。

| 层 ID | 对应审计方负载层 | 精确负载参数（预注册值） | 核心观测指标 |
|---|---|---|---|
| **W1** `hot_uncontended_no_growth` | 无竞争 / 不扩容热路径 | 预先把 `g.waiters` 容量 warm 到 ≥ 64 并保持 `P_waiters < capacity` 恒不触满表；producer 并发度 `P ∈ {1, 8}`（主报 `P=1` 与 `P=8` 两档），闭环执行「`try_after(60s)` 注册 → 立即 `cancel`」循环；worker `W_threads = 1` 与 `W_threads = 4` 两档 | 吞吐（ops/s）、register 提交延迟 p50/p95/p99/p99.9/max、cancel 两段延迟（CAS 段 / 通知完成段）、Gate CS `Δalloc/Δdealloc`（应为 0）、`cap_installs`/`cap_candidate_created` 增量（应恒为 0） |
| **W2** `low_worker_count` | 单 worker 与低 worker 数 | `W_threads ∈ {1, 2, 4}`（逐档独立报），`P ∈ {2, 8}` producer 闭环注册 `delay ∈ {1ms, 10ms}` 到期即执行任务，回调固定为空操作 + 原子计数（回调开销两侧同一函数）；`SystemClock` | 吞吐、deadline overshoot（`fire_time − deadline`）p50/p95/p99/max、`register-to-park` 与 wake 延迟、M-R52-2 unpark 放大率、生命周期结局 |
| **W3** `many_workers_sync_growth` | 多 worker 同步扩容 | 台阶按**表内初始 `P_waiters = N`** 记：`N ∈ {4, 8, 16, 64, 256, 1024}`（`N=1024` 单独判门）；burst contender 数 `B ∈ {8, 32, 64}`（`N ≥ 256` 加测 `B=N` 档），**`B` 严格定义为对齐时处于 Phase B 且尚未入表的额外真实 OS worker contender 数**（纯增量计数，不从基线 N 里重复扣除理解）。**全部为真实 OS worker，无 fixture 替身**：预建 `N + 1` 个真实 worker（1 个成为 `timer_owner` 在表外，N 个经 LP-3 入表至 `P_waiters = N`；满表起点满足 `len == capacity`，每 block 在 manifest 记录实测初始 `(len, capacity)`），再另起 `B` 个真实 worker contender 在锁外 `Barrier`（reserve 后、B4 前）对齐同步重入。**对齐峰值调度器 worker 数 `W_threads = N + 1 + B`**（如 `N=1024, B=64` 为 `1024+1+64 = 1089` 个 worker 线程）；外加固定 `P_prod = 4` 个外部通知 producer OS 线程（执行并发 register/cancel），**对齐峰值进程总线程 `T_total = N + 1 + B + 4`**（如 `N=1024, B=64` 时 `T_total = 1093`）。`B=N` 档在 `N=1024` 时对应 `W_threads = 2049`、含 producer `T_total = 2053`，**列入超资源压力预注册子档，必须先通过真实总线程 pilot 方可正式采数，不与主包线小 B 档混池**；安装后由真实 LP-3 push 继续填表形成连续竞争 | `Gate wait / hold`（普通 push CS、安装 CS、notify CS 分层）p50/p95/p99/max、安装 `old_len` 与 `C_new_actual`、register/cancel 尾延迟、`cap_candidate_created`/`cap_reserve_calls`/`cap_retry_insufficient`、Peak RSS；manifest 必记实测 `P_waiters`、对齐点 `W_threads`（核对恒等式）与 `T_total` |
| **W4** `sustained_stale_b4_contention` | 持续 stale-B4 争用 | **性能层只保留 `W4-free` 自由竞争**：`B ∈ {8, 32}` 个真实 OS worker contender（另按 §3.3.2 恒等式预置表外 owner 与表内 `P_waiters`，写明对齐前后 `W_threads` 与 `P_waiters`）在**无任何周期等待钩子干预**的自然调度下跑固定窗 `T_MEAS = 3.0s` 的持续满表追赶循环（起跑只用一次性 `Barrier` 对齐起点，计量窗内不布防任何 `H_STALE`/`SettleGate` 周期停靠）。**原 `W4-lockstep`（`T_round = 2ms` 固定节奏）从性能层彻底移除**，移至 §4.4.6 的 `rcc_s6_w4_lockstep_diagnostic_stress` 仅作正确性/诊断压测（理由见表下说明） | 仅 `W4-free` 进入性能统计：吞吐、p50/p95/p99 延迟、`cap_candidate_created`（候选创建/重建对象计数）、`cap_reserve_calls`、stale 次数、实测 `capacity()` 与候选聚合字节、Peak RSS；满足非劣门与提升主张表（§3.3.4） |
| **W5** `notification_heavy_during_growth` | 扩容期间通知密集 | 持续触发 §3.3 W3 中高档扩容的同时，跑满四站点通知（register / cancel / rearm `Every` / reclaim 触发）closed-loop producer `P ∈ {4, 16}`；记录每次 producer 操作的 `generation` 前后差分 | 四站点各自提交与通知完成延迟 p50/p95/p99/max、M-R52-2 wake amplification（期望 ≤2 定向 unpark/事件结构账与实测并列）、M-R52-3 s1/s2/s3 overshoot |
| **W6** `large_waiter_pop_repeated_growth` | 大 waiter 群与反复扩容 | 包线主档 `P_waiters ∈ {256, 512, 1024}` **全部为真实 OS idle worker 入表形成的 `waiters` 条目**（严禁用无 OS 线程 fixture 冒充），对应稳态基线调度器 worker 线程数分别为 **`257`（1 owner + 256）、`513`（1 + 512）、`1025`（1 + 1024）**（backup 若当选包含在该 N 内不另加）。外部 producer 固定 `P_prod = 4` 线程。**churn 峰值线程上界显式封顶**：每 `10s` 滚动替换 `10%` worker，替换规则为「每小批先 spawn 新补位 worker 再 stop 旧批并 `join` 完毕」，单批同时在途重叠上限 `K_overlap = ceil(0.1·P_waiters)`（三档分别为 26/52/103），故 churn 期间调度器峰值 worker 数 `≤ P_waiters + 1 + K_overlap`（即 `283 / 565 / 1128`），进程峰值总线程 `T_total_peak ≤ W_peak + P_prod`（即 `≤ 287 / 569 / 1132`），实测峰值 `W_threads_peak` 由探针逐秒记录并写入 manifest 核验不超公式上界。**1024 档资源 pilot 必须按真实峰值总线程 `T_total = 1132`（而非只按 1024）起满线程**，实测全部 OS 线程创建成功、虚拟栈地址空间/提交内存、句柄表与 Peak RSS 无异常并归档 manifest 后，才允许开 1024 档正式采数；4096 `P_waiters` 仅作单列超包线压力档（同样按恒等式先过真实总线程 pilot，不进主包线门） | 生命周期摊销指针搬移总量（验证 §3.2 摊销模型）、`C_peak_actual × W_ptr` 序列、`cap_installs`、候选创建/丢弃次数、Peak RSS 与 CPU 时间、每采样点 `W_threads`/`P_waiters`/`timer_owner` 存活核对（验证恒等式） |
| **W7** `stop_close_latency_during_catchup` | 追赶期 stop/close 延迟 | **采用 W7 自有显式追赶参数档，不再使用 `W_threads ∈ {8, 32}` 或声称「与 W4 相同状态」（审计方选项 1）**。`W_threads` 在本表中严格指**该 `Scheduler` 实例的全部存活 OS worker 线程总数（不是子集）**。定义两个参数档（参数独立自洽，与 W4 的 `B ∈ {8, 32}` 台阶分开命名不混用）：**`P_W7_A`（小规模追赶）**：表外 Phase B contender 数 **`B_W7 = 4`** + 表内等待者 **`P_waiters_W7 = 4`** + 表外 `timer_owner` **1 个** ⇒ 按恒等式总 worker 线程 **`W_threads = B_W7 + P_waiters_W7 + 1 = 4 + 4 + 1 = 9`**；**`P_W7_B`（中规模追赶）**：**`B_W7 = 16`** + **`P_waiters_W7 = 16`** + owner **1 个** ⇒ **`W_threads = 16 + 16 + 1 = 33`**。计量窗口内活跃外部 producer 数 **`P_prod = 0`**（不额外起外部注册线程干扰计量窗，追赶上下文由已对齐的 Phase B contender 自身与既有就绪状态维持；进程总 OS 线程 `T_total = W_threads + P_prod` 与含主控线程口径均写 manifest）。**每个样本（`P_W7_A`/`P_W7_B` × stop/close 四组合各 200 个样本，顺序单实例执行）铁律不变：每样本一个全新 `Scheduler` 实例、每实例终生只执行一次 `close()` 或一次目标 `WorkerHandle` drop stop（目标 handle 新建不重复 drop）**。setup 建立方式（**对 OLD 与 NEW 同样可行**：LP-3 `PrepareCapacity` 入口条件 `!is_owner && !is_backup && slot_of.is_none() && len == capacity` 在 OLD pre-RCC `3400817` 与 NEW 中完全相同，两侧测试构建又编译同一 `#[cfg(test)]` 钩子模块）：新建实例 → 按恒等式 spawn 恰好 `W_threads = B_W7 + P_waiters_W7 + 1` 个真实 OS worker（其中 1 个先成为 `timer_owner` 停在 LP-2 空闲臂/owner 停靠缝，N 个 `P_waiters_W7` 个经真实 LP-3 publish 入表，另有 `B_W7` 个在满表条件下进入 Phase B 并被锁外 `H_PRE_B4` 钩子精准截停在 `prepare_waiter_spare` 体内）；**进 `t0` 前用探针实测并硬断言初始快照**：`g.waiters.len() == P_waiters_W7`、`g.timer_owner.is_some() == true`、`cap_in_phase_b.load() == B_W7`（精确证明恰有 `B_W7` 个 OS worker 正在 `prepare_waiter_spare` 追赶中，0 个多 0 个少）、存活 worker 总数 `== W_threads`。**setup 与 `t0→t1` 计量严格分离**：上述 spawn、入表、Phase B 对齐及快照断言全部在 `t0` 前完成；每样本 manifest 的 `setup` 字段记录并断言实测 `W_threads`、`P_waiters`、`B`（即 `B_W7`）、`owner_present`、`in_phase_b_actual`、`P_prod`、`T_total` 与 setup 耗时/失败原因（不符目标档记 `SETUP_INVALID` 留档后按预注册重补，绝不计入 `t0→t1`）。**钩子与 `unpark` 的区别说明（防测试死锁）**：`SettleGate` 阻塞在 Condvar 上，`stop`/`close` 内部的 `unpark_node`（`thread::unpark`）只设置 `thread::park` 令牌、**不会唤醒 Condvar**，因此必须显式 `release()` 对应钩子释放 Condvar 等待后，contender 才能走到 B4/LP-1 检查 `stop`/`closed_g`。**stop 计时序列统一为**：目标选 `B_W7` 个 Phase B contender 之一（停于其专属 `SettleGate` 槽），`t0` = 紧邻执行「`drop(wh)`（真实 P4′ 置 `stop`+摘槽）并紧接着对该目标槽 `SettleGate::release()`」前的 `Instant`，`t1` = 随后该目标 `JoinHandle` `join()` 返回后的 `Instant`（目标退出前在 B4 首段即见 `stop=true` 返回，不碰其他槽的钩子）；**close 计时序列**：**close** `t0` = 紧邻 `sched.close()` 前，`t1` = `close()` 返回且**全部 `W_threads` 个 worker**（含所有停在 Phase B 的 contender：为保证它们能观察到 `closed_g` 后走 LP-1 退出，统一规定计时流程为——记录 `t0` 后同一主控线程依次执行 `sched.close()`、随后立即对所有 `SettleGate` 钩子调 `release()` 放行停驻 contender，再对全部 `W_threads` 个 worker 的 `JoinHandle` 逐个 `join` 完成后读取 `t1`；因此「固定钩子 release 开销」对称计入 OLD/NEW 的 close `t1−t0` 并在 manifest 注明，绝不把停在钩子内的线程遗留在 join 之外）完成后的 `t1`（G29-D3 回调固定 1ms；stop 子样本若其它 Phase B contender 仍停在钩子上，为保证目标 worker 退出不被无关钩子等影响，stop 计量区间只 `join` 目标 worker（`t1` 在目标 `join` 完成时读取），其余 worker 的钩子 release 与全量 `close`/`join` 清理放在记录 `t1` 之后的 teardown 步骤完成，不计入目标 stop `t1−t0` 但 teardown 成败同样记入 manifest）。**OLD/NEW 配对**：同一配对序号同档使用完全相同的 setup 构造函数、同一预注册种子与逐项相等的实测快照后才开始 `t0→t1` | `t1−t0` 分布 p50/p95/p99/p99.9/max（按 `P_W7_A`/`P_W7_B` 两档独立报告不合并）、close 内部 Gate CS hold、close 后 `g.waiters` 为空与 `check_gate_invariants()` 终值、setup 字段完整率 100% |

**为什么 `W4-lockstep` 不能拿 `T_round = 2ms` 原始 wall-clock 进性能门**：每轮在 `H_STALE` 强制等待固定 2ms 后，2ms 的人为 Condvar 唤醒与调度延迟进入每轮间隔与吞吐分母，而单次候选保留节省的分配开销远小于 2ms——锁步节拍会把被测差异压在固定节拍下，测到的是「钩子节拍 + 算法」混合量而非实现本身成本。即使 OLD/NEW 都加同样 2ms 等待，节拍对齐误差、唤醒抖动与早醒后等待仍进入配对样本的墙钟分母，**不能仅凭「两侧都等 2ms」等价为由保留它的原始吞吐/p99 指标**。它仅作为正确性/诊断压测 `rcc_s6_w4_lockstep_diagnostic_stress`（§4.4.6）报告 stale 次数、候选创建/重建计数、实测容量与生命周期断言；若未来确需它的性能数据，必须另提方案把钩子等待区间从每次样本计量区间中精确剔除并用探针证明 OLD/NEW 有效执行工作量一致，经单独预注册批准后另行采集（本轮不做）。


#### 3.3.3 指标清单、探针口径（核实过现码实现）与配对统计方法

- **延迟与吞吐（性能层必报范围）**：性能层 W1、W2、W3、W4（**仅 `W4-free`**）、W5、W6、W7 必报吞吐（W7 逐样本延迟层可报告每秒完成样本数或注明以延迟分布为主）及上述各延迟的 **p50 / p95 / p99**（附 p99.9 与 max，max 注明观测极值）完整分布；原始逐样本数组全部保留进 JSONL，不只存分位数。`rcc_s6`（原 `W4-lockstep`）只报诊断计数/容量/生命周期指标，不产吞吐或延迟非劣统计。
- **分配/重建与实际容量账（严格区分已核实的探针作用域）**：
  - 已核实源码事实：现码 `gate_cs_probe_alloc_event()` / `gate_cs_probe_dealloc_event()` 在 `:1728` / `:1752` 有 **`if !in_gate { return; }`**——即 `GATE_CS_LOAD_ALLOC_BY_TAG` / `GATE_CS_LOAD_DEALLOC_BY_TAG` 与 `GATE_CS_MANUAL_*` **只统计 Gate CS 内的分配/释放**，**不统计 Gate 外的 `candidate` `try_reserve_exact`**。因此：
    - Gate CS 零分配/零释放红线由 `GATE_CS_LOAD_*_BY_TAG`（按 worker tag 独立分槽）与 `cap_drop_probe_fail` 证明；
    - **Gate 外候选分配/重建与容量**由下列计数器与实测 `capacity()` 精确记账（不借 Gate 内探针冒充，也不用 `target` 推算）：
      - 候选 `Vec` 创建次数 `cap_candidate_created`（每次 `prepare_waiter_spare` 进入建 candidate 处 +1）——作为候选对象创建计数；**候选堆 backing 分配/扩容次数**以 `cap_reserve_calls`（实际进入 `try_reserve_outside_gate` 的次数）与测试钩子实测 `capacity()` 变化联合给出（`candidate.capacity() < target` 时必发起一次真实 `try_reserve_exact` 并记录前后 `capacity()`，可直接算出每次 reserve 前后 backing 槽位差 `Δcapacity`）；
      - 实测 `C_peak_actual`：每次安装前后读 `g.waiters.capacity()` 的最大值（预注册检查点 + 安装钩子在 `swap` 前后原子写 `last_installed_candidate_cap` 汇总取 max），驻留槽位字节精确为 `C_peak_actual × W_ptr`；
      - 候选瞬时聚合容量：在各 `candidate` 存活期内的预注册采样点（`H_RESERVE_DONE` 写、安装/早退 drop 前清零）用预分配无锁原子数组 `cand_live_cap_by_slot`（每 contender 一个固定原子槽）记录其实测 `candidate.capacity()`，读取者在不持 Gate 状态下扫描全部槽求和 `Σ cap_j_actual × W_ptr` 并同步读取当前非零槽数 `K_live(t)`；明确披露这是**预注册事件/检查点采样值（记录窗口内观测最大值与积分均值）而非连续时间上的数学上确界**，同时给出按事件区间精确积分的候选-槽位·毫秒账（`∑(存活区间长度 × 实测 capacity_j)`，区间边界用测试钩子精确打点，预分配数组写入）。§3.1（A）/（B）分账规则强制保留：未引入 `H(α)` 时不写无条件 `O(P_peak)` / `O(P_peak²)` 上界，Tier 数值只作参考预算。
- **Peak RSS 与 CPU 时间（零第三方 crate 依赖、进程级精确配对）**：利用每 block 独立子进程隔离，在子进程测量窗首尾/退出前采集：
  - Windows：`#[link(name = "psapi")]` `extern "system"` 声明 `GetProcessMemoryInfo`（取 `PeakWorkingSetSize`）与 `GetProcessTimes`（核内核+用户 100ns 时钟单位），声明与调用全部限定在 `#[cfg(all(test, windows))]` 测试模块内；
  - Linux：测量窗结束后读 `/proc/self/status` 的 `VmHWM`（kB 峰值 RSS）与 `/proc/self/stat` 的 `utime+stime`（或 `getrusage`），纯 std 文件读、零 FFI、零 crate；
  - macOS：最小 `extern "C"` `getrusage(RUSAGE_SELF, ...)`（限 `#[cfg(all(test, target_os = "macos"))]` 测试模块，`ru_maxrss` 单位字节）；
  - 同时记录子进程全程墙钟（`Instant`）与 OS 报告 CPU 时间。**RSS 是进程观测指标，绝不替代 §3.1 的 Vec 槽位精确账**，两者并列报告。
- **Worker / Owner / Backup 生命周期结局（每 block 必落盘并硬判）**：记录启动 `spawned` 数、退出并 join 成功数、意外提前退出数、`l3_enter_cnt` 增量（非注入负载必须为 0）、`panic_count()` 增量（必须为 0）、最终 `closed_g` 状态、`check_gate_invariants()` 终值（必须 `true`）、`timer_owner`/`backup` 终态与角色分布。任何非零意外 L3 / panic / 不变量失败 / 未退出线程 ⇒ **该配置直接判 `FAIL`（不记 INCONCLUSIVE）**，原始日志保留。
- **配对与 log-ratio CI（方向统一：正数恒代表 NEW 开销更大/退化）**：
  - 每对第 `i` 个配对 block 计算 `M_OLD_i, M_NEW_i` 同指标汇总值（延迟类先取该 block 内对应分位数再求对数比，并辅以逐 block 均值口径并列敏感性检查）：
    - 越小越好指标（延迟、RSS、驻留/候选字节、候选创建/重建计数、reserve 次数）：`r_i = ln(M_NEW_i / M_OLD_i)`；
    - 吞吐类指标（ops/s，越大越好）：`r_i = ln(M_OLD_i / M_NEW_i)`。
  - 汇总统计量：配对 log-ratio 中位数 `median(r)` 与均值 `mean(r)`；95% CI 用**固定随机种子（种子写入预注册 manifest）的 10,000 次 pair-level percentile bootstrap** 对 `(r_1..r_n)` 重采样计算（n 为有效配对 block 数，**最少 12 对**，目标预注册 `N_PAIRS = 30` 对；bootstrap 固定种子保证任何人重跑脚本得同一 CI）。
  - 漂移与 MAD 前置：每对记录时间戳与 CPU/墙钟比；`G-R52-3` pilot 2 blocks 的 `log-ratio` MAD 必须 `≤ MDE_log/2`（噪声太大说明机器/负载未稳，未修好前不进正式采数，不拿宽 CI 蒙混）。

#### 3.3.4 预注册非劣界限、提升判据与三值裁决表（全部阈值继承冻结 §9.5，零事后发明）

所有阈值与处置规则在采数前**原样继承冻结 `z-canonical.md` §9.5**（`:1341–1350`），**零新增事后自由参数**：

- `MDE_log = ln(1.05) ≈ 0.04879`（5%）——对延迟、吞吐、RSS/字节类指标**统一作为非劣回归上界预算**（p50/p95/p99 均同此界；特别是 W1 无竞争热路径、W5 通知路径、W7 stop/close 延迟的 p50/p95/p99 非劣上界一律 `MDE_log`，不允许为小档单独放宽）；
- 有效配对 block 下限 **≥ 12**（默认采满预注册的 `N_PAIRS = 30`；若中途因 OS 干扰作废，只允许整对作废旧块并在相同预注册层重采补足，不得挑好看的 block 剔除）；
- **`>15%` 回退规则**：任一关键指标（W1/W2 吞吐或延迟、W5 通知路径 p99、W7 stop/close p99）的点估计劣化超过 15% 时，直接触发 `>15%` 强制回退评审（不得用宽 CI 洗掉）；
- 样本量与多重比较纪律：全指标全层结果**全量列表报告**，只对预注册「主非劣门指标」（W1 吞吐与 register p99、W2 deadline overshoot p99、W5 cancel 通知完成 p99、W7 stop 与 close 延迟 p99、`W4-free` 候选创建计数）给出门禁裁决，其余指标如实报告 CI 供诊断，不把「探索性指标偶然显著」包装成主结论。

| 裁决类别 | 判据（`r` 正数 = NEW 更差） | 裁决结果 | 处置规则 |
|---|---|---|---|
| **非劣门（回归门）** | 对性能层 W1/W2/W3/**`W4-free`**/W5/W6/W7 主非劣指标 + 各性能层 `C_peak_actual` / 候选聚合字节 / Peak RSS（**不含** `rcc_s6`/lockstep 的任何墙钟或吞吐指标） | `CI_hi(r) ≤ MDE_log` ⇒ **`PASS_NONINFERIOR`** | 只证明「统计与实际意义上非劣于 OLD」 |
| 非劣门失败 | `CI_lo(r) > MDE_log` 或点估计劣化 `> 15%` 触发回退线 | **`FAIL`**（点估计 `>15%` 者标注 `REVERT_REVIEW`） | 必须优化或回退；**不得以正确性绿、CI 绿或内存别项好为由合并** |
| 非劣门未定 | CI 跨过 `MDE_log` 上界但未满足失败条件（如 `[0.01, 0.08]`） | **`INCONCLUSIVE`** | **保持 `BLOCKED`、绝不改标 PASS**；只允许按采数前授权的同参数追加配对至预设上限 `N_MAX_PAIRS = 60` 对（一次性封顶，追加本身也写进 manifest 一次性记录），达 60 对仍跨上界 ⇒ 最终维持 **`INCONCLUSIVE`** 并如实上报维护者裁决 |
| **提升主张（如宣称「RCC 更快/更少重建」）** | 欲宣称某指标改善 | 仅当 `CI_hi(r) < 0` **且** `abs(median(r)) ≥ MDE_log` ⇒ **`PROVEN_IMPROVEMENT`** | 缺任一条件不得写「更快/显著改善」；若 `CI_hi(r) ≤ MDE_log` 且 `CI_lo(r) ≥ 0`（含上界跨 0 但非劣成立）⇒ 只准标 **`NONINFERIOR_NO_PROVEN_GAIN`** |
| 零膨胀计数格 | 两侧候选创建/stale/计数全为 0 的格 | **`NO-EVENT`**（继承 §9.5） | 不入 CI 分母，单独登记 manifest，不计提升也不计非劣证据 |
| **硬正确性/生命周期红线（每 block 确定性断言，非统计）** | Gate CS `Δalloc == 0 && Δdealloc == 0`；`cap_drop_probe_fail` 增量 == 0；非注入负载 `l3_enter_cnt` 增量 == 0 且 `panic_count()` 增量 == 0；worker/Owner/Backup 结局符合预期且 `check_gate_invariants() == true`；无 `open-but-zero-workers`；stop/close 后无新入 park | 全部满足 → 进入上述统计判据；任一破 → **立即 `FAIL`** | 一票否决，不记 `INCONCLUSIVE`、不允许重跑洗掉 |

> **与审计方 C 验收规则逐条对齐声明**：① 热路径（W1/W2）与通知路径（W5）必须过非劣门才可 PASS；② 争用下尾延迟与 stop/close 响应（W3/W4/W6/W7）非劣门同上；③ 分配/容量声明全部由 `cap_candidate_created`/`cap_reserve_calls` 与实测 `capacity()` 支撑，不由 `target` 推算；④ RSS 仅作进程观测指标，不替代精确 Vec 槽位账；⑤ **`INCONCLUSIVE` 永远保持 `INCONCLUSIVE`，绝不改标 PASS**。

---

## 4. 确定性测试、既有旧测试改写与定向变异计划（仓库集成测试为准）

> 全部计划均用 `dock`/`Barrier`/`Condvar`/`OnceLock` 握手精确构造交错，**禁止用 `sleep` 猜竞态**；超时（如 `wait_entered` / `recv_timeout`）**只能作为测试失败保护，绝不作为「超时后 stop worker」的 RCC 成功断言**（对齐裁决稿 §5）。在实现合入仓库并通过前，全部标记 `PENDING / UNVERIFIED`。下列测试与调整在**获批后的测试 commit** 中单独提交（与生产实现 commit 分开）。

### 4.1 裁决稿要求的 9 项 RCC 必测

| ID（拟名） | 验证目标 | 精确构造与判别断言（零 sleep） | 对应可杀变异 |
|---|---|---|---|
| `rcc_1_repeated_stale_b4_then_success` | 1. Repeated stale B4 → success | 单测 `prepare_waiter_spare`（或 worker）：用 `cap_prep_barrier`（2 方 Barrier 双 `wait()` 锁步）做 **4 轮**循环：worker 备好候选在锁外汇合 1 处等待 → 竞争者线程在 Gate **外** `try_reserve_exact` 并经 `prepare_waiter_spare` 完成安装（Gate 内只做 `append`+`swap` 零 reserve），再由真实 push 协议把新 spare 槽填满至 `len == capacity`（精确满表序列证明见 §4.4.1，避免 D 安装腾出 spare 后 C 在 B1 提前早退） → 汇合 2 放行；第 5 轮主线程不再推进表直接放行。断言：最终安装成功（`cap_installs` +1、新容量 ≥ 最后 `required_growth`），候选原序与 INV-SLOT 保持，worker 正常返回并存活。 | stale 后错误退出、B4 不查几何门槛 |
| `rcc_2_no_candidate_churn` | 2. No candidate churn | 在同一 `rcc_1` 锁步过程中记录每次汇合 1 时探针：`cap_candidate_created` 增量**恒为 1**（整次 prepare 只创建一次 candidate）；`cap_reserve_calls` 只在 `candidate.capacity() < target` 时增加；观测到的 candidate `capacity()` 序列单调不减（记录 `last_candidate_cap` 测试字段）；候选 `Drop` 在 stale 窗口内发生 **0 次**（以 `cap_drop_probe_ok` 差值只对应最终安装释放的 1 次旧 backing 验证）。不依赖 allocator 指针地址稳定性（用测试包装计数器证明）。 | stale 分支 drop candidate / 重新 `Vec::new()` |
| `rcc_3_one_worker_survival_after_stale` | 3. One-worker survival | 创建 `Scheduler` 只 spawn **1 个** worker（确保当前表 `len == capacity` 使其入表准备）。用 `cap_prep_barrier` 让**主线程充当竞争者**在锁外停靠期连续 4 轮推进 `g.waiters` 容量（夹具写测试节点），制造单 worker 多轮 stale B4。第 5 轮不再推进，随后向调度器注册 1 个到期任务并放行。断言：该唯一 worker **从未退出**（线程未结束、`worker_passes()` 持续增长）、`!sched.is_closed()`、该到期任务**由这同一个 worker 线程成功点火执行**（验证线程 id 或执行标记）；不出现 open-but-zero-workers。最后正常清理。 | stale 分支触发退出/panic/`close()`；旧退役逻辑复活 |
| `rcc_4_many_worker_synchronized_burst` | 4. Many-worker synchronized burst | **确定性夹具（完整规格见下方 §4.1.1）**：Scheduler **0 后台 worker**；`g.waiters` 预置为**精确满表 `len == capacity == C_init`**（fixture 强引用保存在主线程 `keep`）；`K` 个 ID 互不重叠、不在表内的 contender 裸线程各持独立节点直调 `prepare_waiter_spare`；在 Phase B **reserve 后、B4 前**用「`mpsc`/`Condvar` 计数到齐闸」保证**收齐 K 个到达信号前任何人不得进入 B4**。主线程 `wait_timeout_while` 等到 `arrived == K` 才统一放行（超时置释放+失败位唤醒全部线程后判失败，绝不作成功判据）。断言：`C_init` 个 fixture 指针经 `Arc::ptr_eq` 验证原序槽位前缀不变、`K` 个 contender 全部无重复入表、总 `len == C_init + K`、INV-SLOT 与 `check_gate_invariants()` 全真、capacity 单调不减、Gate CS `Δalloc == 0 && Δdealloc == 0`；结束后从 Gate `pop` 清空并锁外释放全部 fixture。 | 并发安装竞态、INV-SLOT 破坏、fixture 前缀顺序被改动 |
| `rcc_5_stop_close_during_retry` | 5. Stop/close during retry | 用 `cap_prep_barrier` 把 worker 停在锁外候选准备窗：对一组设 `node.stop` 场景（或 drop `WorkerHandle` 触发 P4′ stop），对另一组设 `close()` P5′（`closed_g = true`）；随后放行 worker 进入 B4。断言：worker 在 B1/B4 重验证立即观察到 stop/close，**不走 stale 重试循环**（`cap_retry_insufficient` 增量为 0），candidate 在**锁外**释放（`cap_drop_probe_ok` +1、`fail` +0），线程随后走既有 stop/close `StepFlow::ExitNormal` 退出且 `JoinHandle` 为 `Ok`；关闭/停止后 worker 不重新进入 park（`worker_passes()` 封口不再增长）。 | B4 忽略 closed/stop 重验证、锁内 drop |
| `rcc_6_reserve_failure_distinct_from_stale` | 6. Reserve failure | 使用现有 `reserve_overflow_inject = true`（或测试包装在指定第 N 次 reserve 注入 `Err`）注入真实 `try_reserve_exact` 失败。断言：抛出的静态 `&'static str` payload 精确等于 `panic_waiter_reserve_failed()` 文本（`"scheduler waiter backing try_reserve_exact failed (CapacityOverflow/AllocError)"`），走既有 L3 死前交接与 `resume_unwind`；`cap_retry_insufficient`（stale 计数）**增量为 0**（证明未把 reserve 失败当成 stale 重试），Gate `!is_poisoned()`。若需覆盖非 `CapacityOverflow` 的注入 `Err`，通过项目自有 `#[cfg(test)]` 包装缝注入，不碰 `TryReserveError` 内部。 | reserve Err 被当成 stale 继续循环 / 吞掉 |
| `rcc_7_arithmetic_overflow_b1_and_b4` | 7. Arithmetic overflow (B1 & B4) | ① 纯函数 `growth_target_checked`：`usize::MAX` 边界全断言（`usize::MAX` 与 `MAX/2+1` 返回 `None`，`0/0→4`、`4/4→8`、`16/16→32`）。② 协议层 B1 与 B4 两处 `None` 分支分别通过测试 seam（在 B1 后/B4 前测试窗口令目标计算输入溢出或抽纯计算函数调用其溢出路径——实施测试时提供最小 `#[cfg(test)]` 算术边界注入参数，只在测试构建启用）触发：断言溢出 panic 发生在释放 Gate **之后**、Gate `!is_poisoned()`、payload 为固定静态字面量 `"scheduler waiter growth target checked arithmetic overflow"` 或 `"scheduler waiter required growth capacity checked overflow"`（按 B1/B4 分别断言），且绝不经 `saturating` 继续 reserve `usize::MAX`。 | B1/B4 使用 `saturating_mul`/`saturating_add`、持锁 panic |
| `rcc_8_drop_and_alloc_outside_gate` | 8. Drop/lock probes | 在含多次 stale、最终安装与早退丢弃场景的混合负载中，全程开启按 tag 隔离的 `#[global_allocator]` Gate CS 分配/释放计数器与 `drop_vec_after_gate_release` 的 TLS Gate CS 深度 Drop 探针（含用户捕获物 TaskCell 析构锁外既有断言）。断言：整个窗口内 Gate CS `Δalloc == 0 && Δdealloc == 0`，Drop 探针 `fail == 0`，且 `cap_drop_probe_ok` 精确等于「安装次数 + 未安装早退返回次数」（stale 次数**不计入**释放次数）。 | 把 reserve/alloc/drop 移入 Gate；stale 分支误 drop |
| `rcc_9_generation_and_workerid_boundaries` | 9. Generation / WorkerId boundary | 见 `z-337-design-closure-supplement.md` C1.4 与 C2.5：`z_gen_1_boundary_normal_increment`（`u64::MAX-1 → u64::MAX` 正常递增不误杀）与 `z_gen_2_real_abort_subprocess`（子进程实测 `register` 与 `TaskHandle::drop` 等调用上下文下溢出均在释放 Gate 后执行 `std::process::abort()` 终止、不回绕）与 `z_wid_1`（最后一个可分配 ID `u32::MAX - 1` 正常发放、下一次起 `try_spawn_worker` 返回 `ErrorKind::Other` 且消息为 `"scheduler internal worker id space exhausted"`、计数停在哨兵不回绕、Scheduler 继续服务）。 | `generation` 或 `WorkerId` 静默 wrap / 哨兵复用 |

#### 4.1.1 `rcc_4_many_worker_synchronized_burst` 确定性夹具与「全员到齐前禁入 B4」规格

针对 07:00 复核指出的「有空闲容量时 B1 早退、或先安装者腾出空位导致后续参与者永远到不了 Barrier」两点，采用以下可证明必到齐的夹具（裸线程直调 `prepare_waiter_spare` 与现码 `z_cap_9` 的 S5/S6 裸线程测试同构，隔离 LP-1 中 owner/backup 自任命导致进入 LP-3 人数不固定的因素）：

1. **零后台 worker 前提**：创建 `Arc<Scheduler>`，**全程不调用 `spawn_worker()`**（没有任何后台驱动线程运行 `worker_loop`）。由此在准备阶段**没有任何并发线程会执行 `remove_waiter_node_safe`、`swap_remove`、claim 或 `close`**，`g.waiters` 的长度只可能被 contender 自身的安装/发布动作改变。
2. **初始精确满表（`len == capacity == C_init`）与 fixture 身份设置**：
   - 主线程在**完全不持 Gate/State 锁**处执行 `let mut fv: Vec<Arc<WorkerNode>> = Vec::with_capacity(C_target);`（`C_target = 64`），读取其实际容量 `C_init = fv.capacity()`；
   - 在锁外向 `fv` push 恰好 `C_init` 个独立节点（push 第 `i` 个元素前 `i < C_init`，故 `len < capacity` 恒成立，push 过程**绝不触发扩容** ⇒ 最终严格满足 `fv.len() == fv.capacity() == C_init`）。每个 fixture 节点用 `WorkerNode::new(shared.next_worker_id.fetch_add(1, AtomicOrd::Relaxed))` 分配互不相同 ID，设 `role.store(Role::WorkWaiter as u8, Relaxed)`、`pending_role.store(Role::WorkWaiter as u8, Relaxed)`（**不是 `Role::Running`**）、`wait_slot.store(i, Relaxed)`、`stop` 保持 `false`（不进入任何 park，因为裸节点没有线程句柄 `handle` 为 `None`，`unpark_node` 对空 `handle` 安全无操作，`:1890` 已核实）；
   - 主线程持有一份强引用备份 `keep: Vec<Arc<WorkerNode>>`（`keep[i]` 与 `fv[i]` 为同一 `Arc`，保证测试全程强引用存活）；
   - 在 `lock_gate` 内执行 `let old = std::mem::replace(&mut g.waiters, fv);`（`fv` 已在锁外分配完毕，Gate 内纯指针交换**零分配**），释放 Gate 后在锁外 `drop(old)`（旧初始空 Vec 容量为 0）；
   - **前置断言**：读 Gate 断言 `g.waiters.len() == g.waiters.capacity() == C_init`、`g.timer_owner.is_none()`、`g.backup.is_none()`，且 `sched.check_gate_invariants()` 返回 `true`（`slot_ok`：每个槽 `wait_slot == Some(i)` 且 ID 唯一；`no_running_in_table`；`owner_out_of_table` 均满足，`:2029–2050` 已核对）。
3. **K 个 contender 节点与裸线程**：`K = 32` 个 contender，各自持有新建的独立 `Arc<WorkerNode>`（ID 从同一 `next_worker_id` 单调递增取得，与 fixture 及彼此全不重叠；`wait_slot` 初始 `SLOT_NONE` ⇒ `slot_of(node_i) == None`；`stop = false`）。每个 contender 在一条专门的裸 `std::thread` 线程上执行 `prepare_waiter_spare(&shared, &node_i)`。
4. **锁外 Phase B 到齐闸（Condvar 计数 + 放行位；替代无超时的裸 `Barrier`）**：
   - 在 `ZTestInfra` 增设测试专属字段 `phase_b_gate: std::sync::Mutex<Option<Arc<PhaseBRendezvous>>>`（默认 `None` 不影响任何其它测试；`PhaseBRendezvous { st: std::sync::Mutex<(usize, bool, bool)>, cv: std::sync::Condvar }`，元组字段为 `(arrived, released, abort_flag)`）；
   - 在 `prepare_waiter_spare` 的 Phase B（candidate 备好/复用之后、**重取 Gate 进 B4 之前**，此处不持任何锁）加测试钩子：若 `phase_b_gate` 为 `Some(gate)`，锁 `gate.st` 使 `arrived += 1`、`cv.notify_all()`，然后 `while !released && !abort_flag { st = cv.wait(st) }`（Condvar 阻塞，零自旋）；
   - 主线程在 spawn 完全部 `K` 个 contender 后，对 `gate.st` 调 **`wait_timeout_while(总预算 5s, |(arrived,_,_)| *arrived < K)`** 等待到齐：
     - **若正常返回且 `arrived == K`**：先短暂读 Gate 复核 `len == capacity == C_init`（确认无人抢先安装腾出空位），随后在 `gate.st` 锁内将 `released = true` 并 `cv.notify_all()` **一次性放行全部 K 个 contender 进入 B4**；
     - **若超时（`arrived < K`）**：立即在 `gate.st` 锁内同时置 `abort_flag = true` 与 `released = true` 并 `cv.notify_all()`（把所有停在闸内的 contender 全部唤醒退出钩子以便线程能 `join` 回收，绝不留下挂死线程），随后 `panic!` 判测试失败——**超时只用于失败保护与清理，绝不作为成功判据**。
5. **「K 个 contender 必全部进入 Phase B、无一人 B1 早退」的证明**：
   - 主线程置 `released = true` 之前，没有任何 contender 能越过第 4 步的 Phase B 到齐闸 ⇒ **没有任何 contender 能执行 B4**（既不安装 backing 也不 push）；
   - 由第 1 条零后台 worker ⇒ 也没有任何其它线程能摘槽改变 `g.waiters` ⇒ 在到齐窗口内 `g.waiters.len()` 与 `g.waiters.capacity()` **始终等于初始 `(C_init, C_init)`**（`len < capacity` 对所有人恒为 false）；
   - 每个 contender 的 `node_i` 尚未入表（`wait_slot == SLOT_NONE` ⇒ `slot_of(node_i) == None`）、`stop == false`、`g.closed_g == false` ⇒ B1 的四个早退条件（`slot_of.is_some()` / `closed_g` / `node.stop` / `len < capacity`）**对每个 contender 都同时恒为 false**。
   - 因此**在任意 OS 调度交错下，K 个 contender 都必然全部通过 B1 进入阶段 B 并到达汇合点**；超时发生当且仅当代码/谓词本身存在缺陷（如 B1 条件被变异写错），触发即失败。
6. **放行后的协议行为、断言与清理**：
   - 放行后 K 个 contender 并发进入 B4（发生安装、stale 追赶或看到 spare 早退）。每个 contender 线程在 `prepare_waiter_spare` 返回后，执行与 LP-3 plain publish 等价的测试入表小段（`loop`：持 Gate 若 `slot_of(node)` 已为 `Some` 则退出循环；若 `len < capacity` 则写 `wait_slot = len`、`g.waiters.push(Arc::clone(&node))` 后退出循环；否则释放 Gate 再调一次 `prepare_waiter_spare`）使自己的节点入表后返回线程结束。
   - 主线程 `join` 全部 K 条线程（`join()` 结果均为 `Ok(())`，无 panic），断言：
     - 表中 `g.waiters.len() == C_init + K`（或扣除明确的 closed/stop 分支——本测试无 stop/close，故精确为 `C_init + K`）；
     - 全表 `id` 互不相同（`C_init + K` 个唯一 `id`，`keep` 的 fixture 与 contender 无丢失无重复），`sched.check_gate_invariants()` 为 `true`（INV-SLOT、槽位角色互斥等全满足）；
     - **原序与零 clone 搬移证据**：对全部 `i ∈ 0..C_init` 断言 `Arc::ptr_eq(&g.waiters[i], &keep[i])`（`keep[i]` 是初始 fixture 第 `i` 个原节点 ⇒ 证明多次 `append`+`swap` 保持 fixture 槽位原序前缀不变、没有把 waiter 克隆重排）；同时对 contender 的相对顺序记录最终槽位（contender 之间按并发 push 线性顺序排列，INV-SLOT 逐槽成立）；
     - `g.waiters.capacity()` 单调不减（安装序列容量记录断言相邻容量均不下降，最终 `capacity() ≥ C_init`）；
     - Gate CS 零分配/零释放：为 K 个 contender 各从测试专属全局 `NEXT_PROBE_TAG_BLOCK: AtomicUsize` 原子预留一段**互不重叠的 tag**（要求 `base + K <= GATE_PROBE_TAG_SLOTS`（常量 `128`）以避免并行测试互踩 tag），每条 contender 裸线程在入口**同时设置 `GATE_WORKER_PROBE_TAG` 为该线程 tag 且 `GATE_ALLOC_PROBE_ARMED` 为 `true`**（与现码 `worker_loop` `:2837–2839` 设置完全一致；只设 tag 不设 ARM 会导致裸线程探针不计数而空测！），在线程**返回前**先清 `GATE_ALLOC_PROBE_ARMED = false` 封口测量窗口，主线程在全部 join 完成后读取全部 tag 槽断言 Gate CS `alloc`/`dealloc` 增量之和 **`Δalloc == 0 && Δdealloc == 0`**；同时 Drop 探针 `cap_drop_probe_fail` 增量为 `0`（锁外释放）。
   - **fixture 清理方式（零泄漏、锁外析构）**：全部断言完成后，主线程在 `lock_gate` 内把 `g.waiters` 中元素逐一 `pop()` 到**锁外已预先 `reserve` 好容量**的 `drained: Vec<Arc<WorkerNode>>` 中（`Vec::pop` 纯指针出栈不分配，不触发扩容）后 `drop(g)` 释放 Gate；随后在**锁外**循环把 `drained` 中各节点 `wait_slot` 置回 `SLOT_NONE` 并 `drop(drained)`、`drop(keep)`（fixture `WorkerNode` 不含用户任务闭包，强引用归零后正常释放内存）；最后调用 `sched.close()`（因 0 后台 worker，立即幂等返回），测试无残留节点、无遗留线程。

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
| M-R3b | stale 分支以局部重试计数阈值（如 `stale_b4_count >= 3`）作为退出/退役/关闸判据 | `rcc_s5`（`m = 8` 轮 stale 后 contender 仍存活并安装/服务） |
| M-R4 | B4 只检查 `candidate.capacity() >= len + 1` 而不检查 `required_growth` | `z_cap_10` / `rcc_1`（`cap=20 < required_growth=32` 被误装 → 重试计数为 0 红） |
| M-R5 | B1/B4 使用 `saturating_mul`/`saturating_add` 代替 `checked_*` | `rcc_7`（纯函数边界断言 `None` 红） |
| M-R6 | 将 `try_reserve_exact` 返回 `Err` 当成普通 stale retry（不计 panic 而是 continue） | `rcc_6`（未按预期触发 L3 静态 panic、超时失败保护红） |
| M-R7 | 将 candidate 的 reserve/alloc/drop 移入 Gate CS 内执行 | `rcc_8`（Gate CS `Δalloc`/`Δdealloc` 或 Drop 探针 `fail` 非零红） |
| M-R8 | 在 append/swap 前改变 waiter 顺序、漏更新/错位 `wait_slot` 或 `Arc::clone` 替代 move | `z_cap_2` / `rcc_4`（INV-SLOT 与顺序断言红） |
| M-R9 | 删除 worker 入睡前 generation 最终 recheck（Wake Gate 层） | `t_zb6_h3_recheck_abandons_stale_db` 及 Wake Gate 对照表所列变异测试（见 `z-337` Wake Gate 节） |
| M-R10 | `generation` 或 `WorkerId` 静默 `wrapping`/溢出回绕 | `z_gen_2_real_abort_subprocess`（子进程退出方式断言） / `z_wid_1` |
| M-R11 | stale B4 分支改写 `node.stop`/`node.role` 为 `Exiting`/`Exited` 或调用退役/摘槽函数 | `rcc_s1` / `rcc_s2`（stale-only 窗口角色/stop 快照严格不变、WorkerId 集合不变断言红） |
| M-R12 | B4 早退后跳过 `continue 'lp1` 直接进 `PlainPark`（或用旧快照 push/park），使 closed/stop 后仍入 park | `rcc_s3` / `wrc_5` / `wrc_6`（`park_entry` 探针在终止谓词后非零红、线程未 join 退出超时失败红） |
| M-R13 | 追赶中途发生 reserve `Err` 时不立即释放 candidate 走 L3，而是当成普通 stale 继续重试或释放 candidate 放在 Gate CS 内 | `rcc_s4`（先 stale ≥1 次再注 `Err`，断言 L3 恰 1 次、`cap_retry_insufficient` 在注入轮不增、`cap_drop_probe_fail == 0`） |
| M-R14 | B2 容量判断被改为无条件 reserve，或容量不足时漏 reserve | `rcc_s1`（逐轮断言 `cap_reserve_calls` 增量 == `(cand_cap_before < target_b1) as usize` 强等价红） |

---

### 4.4 持续 RCC 争用与终止响应确定性测试规格（`rcc_s1`..`rcc_s5`，对齐审计方 07:43 补充 A.1–A.5）

> 状态：全部 `PENDING / UNVERIFIED`（提案 `PROPOSED`，仓库测试代码未改）。全部用例只用真实生产入口（`Scheduler::try_spawn_worker`/`spawn_worker`、真实 `worker_loop`→`run_one_loop_step`→`prepare_waiter_spare`、`TaskHandle`/`Scheduler` 公开 API）加 §2.3.1 纯 `#[cfg(test)]` 锁外 `SettleGate` 钩子；**不在测试里用 fake 字段写入绕过任何被测生产转换**。fixture 初始 GateState 只按既有 `GateState`/`WorkerNode` 构造语义预置（与 §4.1.1 已获审计方接受的 `rcc_4` 同法），并逐条保证 `slot_of`、`owner_out_of_table`、`INV-BACKUP`（含 `owner_busy` 前提）与 `no_running_in_table` 全部满足。
>
> **统一复用夹具与两条关键复用原语**：
> 1. **`spawn_lp3_contender`（真实 worker 线程进入 LP-3 `PrepareCapacity`）**：先用 `MockClock`（确定性测试无需真实时间流逝）创建 `Arc<Scheduler>`，在主线程完成：设置一个**存活的 fixture `timer_owner` 节点**（独立 `Arc<WorkerNode>`，`role = TimerOwner`、`wait_slot = SLOT_NONE`、不在 `waiters`、强引用存于 `keep_owner`；令 `g.owner_armed = true` 且 `g.backup = None`，满足 `owner_busy == false` 下的懒降级名册约束 `reconcile_backup` 语义 `:1961–1965` 与 `check_gate_invariants` `:2029–2050`；其 `handle` 未发布，`unpark_node` 对未发布句柄按现码 `:1890` 安全 no-op）；随后按 §4.1.1 锁外建精确满表 `waiters`（`len == capacity == C_init`、元素全为 `WorkWaiter`、ID 唯一、`wait_slot` 精确、强引用存于 `keep`）换入。**先布防目标槽位的 `SettleGate` 钩子，再调 `sched.spawn_worker()`**（主线程单点 spawn 前预读 `next_worker_id` 并核对 `wh.node.id`）——真实 `worker_loop` 首轮 LP-1 检查：`!closed_g && !stop`、已有 `timer_owner` 不自任 owner、`is_owner == false`、`is_backup == false`、`slot_of(node).is_none() && len == capacity` ⇒ **确定进入 `LoopAction::PrepareCapacity` 并停在指定锁外钩子**，零后台干扰。测试访问 `wh.node` 即取得该真实 worker 的 `Arc<WorkerNode>`。
> 2. **`force_one_stale_round(C)`（确定性制造一次 B4 stale，且不破坏满表）**：当 contender C 已停在 `H_RESERVE_DONE`（本轮 B2 reserve 已完成，实测 C 当前 `candidate` 容量记为 `C_cand`，可从测试钩子写入的原子槽读取）：
>    - 主线程先让一个**竞争者线程 D**（裸线程调 `prepare_waiter_spare`）把表容量装到新的满表档位：先让 D 以自然几何目标跑一轮 `prepare_waiter_spare` 安装扩容（Gate 内仅 `append`+`swap`，零分配）；安装后 `g.waiters` 有 spare 槽，主线程立即用**与 LP-3 plain publish 完全相同的协议**在 Gate CS 内把预创建的 `WorkWaiter` filler 节点（ID 唯一、`role`/`pending_role` 设 `WorkWaiter`、无 `Running`、强引用存于 `keep_fillers`）逐个 `wait_slot = g.waiters.len(); g.waiters.push(node)` 填满至 `g.waiters.len() == g.waiters.capacity()`（每次 push 前 `len < capacity` 成立，故 `push` 纯指针写零扩容）。若一轮 D 自然安装后的 `2*g.waiters.capacity()` 尚不足以保证 C stale，则主线程在 D 的下一轮 `try_reserve` 前用现成 `cap_target_override` 给 D 指定更大的绝对目标容量，或重复「D 安装 + filler 填满」直至条件满足（每步后表容量严格增大）。
>    - **放行 C 前的可验证充分条件（主线程实测断言，非猜测）**：当前 `g.waiters.len() == g.waiters.capacity() == Cap_now`（精确满表）且由 C 的实测 `candidate` 容量满足 **`C_cand < growth_target_checked(Cap_now, Cap_now).unwrap()`**（即 C 此刻进 B4 必判 stale 的数学充要条件！主线程用同一 `growth_target_checked` 纯函数验算通过才继续，绝不靠「大概够」）。
>    - 放行 C 的停靠闸进 B4 ⇒ C 本轮必走 `B4Step::Stale`（`cap_retry_insufficient` 恰 +1），随后停在 `H_STALE`（`drop(g)` 后、锁外），主线程用 `wait_entered` 确认 C 已到 `H_STALE` 即证明本轮 stale 已完成、Gate 已释放、C 仍存活持候选。

#### 4.4.1 `rcc_s1`（A.1 多次连续 stale-B4 追赶）与 B2 条件的逐轮等价定理

- **测试 ID**：`rcc_s1_repeated_stale_retains_one_candidate`（用真实 `spawn_worker` contender C 跑在 `worker_loop` 上）。
- **精确执行**：令 `m = 4` 轮连续 stale（容量轨迹仅 `4 → … → 64` 量级，无大内存压力）：
  1. 初始满表容量 `C_init`（通常 4）下启动 C，C 第 1 轮停在 `H_RESERVE_DONE`（或分别在 `H_B1_DONE`/`H_RESERVE_DONE` 记录本轮 B2 判断前容量与 `target`）。
  2. 主线程执行 `force_one_stale_round` 的构造段（D 安装+filler 填满，验算 `C_cand < target_now`），放行 C 进 B4，并在 `H_STALE` 等 C 停下；逐轮记录 `cap_candidate_created`、`cap_retry_insufficient`、`cap_installs`、`cap_reserve_calls`、`cap_drop_probe_ok`/`fail` 快照。
  3. 在第 `j` 轮 C 停于 `H_STALE` 时做 **`len == 0` 与存活断言**：测试钩子已在 `H_STALE` 处断言 `candidate.len() == 0`（非测试代码不可见 `candidate` 局部变量，故由同一锁外钩子内 `assert_eq!(candidate.len(), 0)` 落实），同时确认 C 所在 OS 线程仍存活阻塞于 Condvar（未退出）、`node.stop == false`、`node.role() == Role::Starting || node.role() == Role::WorkWaiter`（尚未 publish，非 `Exiting`/`Exited`）、`l3_enter_cnt` 与 `panic_count()` 增量均为 0。
  4. 第 `m = 4` 次 stale 后，主线程不再安排 D 干预（外部竞争者静止），直接放行 C 离开 `H_STALE`：C 下一轮 B1 因表仍满继续，B2 按需把保留的 candidate 追到最新 `target`，B4 无新竞争者干预 ⇒ `candidate.capacity() >= required_growth` **安装成功**，`cap_installs` +1，随后 C 经 `continue 'lp1` 走真实 LP-3 publish 入表（成为 `WorkWaiter` 并可能按 E1 选为 backup——本用例已令 `owner_armed = true` 故 `owner_busy == false`，E1 `!g.owner_armed && g.backup.is_none()` 不触发，`g.backup` 保持 `None`，C 走 `PlainPark` 入 `waiters` 成为普通 `WorkWaiter`）。主线程确认 C 已完成一次 LP-3 publish（`slot_of(&wh.node) == Some(i)` 或任务唤醒前状态）后 `sched.close()` 并用 `wh.thread.take()` + join 干净回收。
- **「同一 candidate 保留、不 drop/重建」的精确判据**：
  - 全程 `cap_candidate_created` 增量 **恒为 1**（`Vec` 实例只在 loop 外创建一次）；
  - 在每一轮 C 停于 `H_STALE`、外部竞争者 D 已返回、filler 全由主线程同步 push 完毕（无任何后台 drop 发生）的**静止核对窗口**内，读取 `cap_drop_probe_ok` 差值：**两次 stale 之间的静止窗口内差值必须为 0**（证明 stale 分支对 candidate backing **0 次释放**；最终安装那一次换出的旧 backing 释放计在最后安装返回的独立窗口，不与 stale 窗口混淆）；
  - 明确：判断「同一候选分配保留」指**同一个 `Vec` 实例未被 drop/recreate**，而非扩容前后 `candidate.as_ptr()` 物理堆地址不变（`try_reserve_exact` 合法原地 realloc 换地址）。
- **「只在实际容量低于新 target 时才增长」——必须指出的代码层数学事实与强等价断言**：
  - **不可达事实（证明）**：在当前 §2.2 控制流下，任何到达下一轮 B2 的迭代都意味着刚经历一次 B4 `Stale`（`loop` 除 stale 分支外全部 `return`）且本轮 B1 为满表（`len == capacity`，否则 B1 已返回）。B4 判 `Stale` 要求满表下 `C_cand < required_growth_b4`；又因 `g.waiters` 永不 shrink 且每次安装容量严格增大，`cur_cap` 单调不减，下一轮 B1 的 `target_b1 = max(len+1, 2·cur_cap_now, 4)`（满表下 `= 2·cur_cap_now`，最小 4）满足 **`target_b1 ≥ required_growth_b4 > C_cand`**。因此：**紧接 stale 后的满表 B2 迭代中，`candidate.capacity() < target` 在数学上恒真，「容量已够跳过 reserve」分支在 stale 后下一轮不可达**（该 `if` 守卫仍按规范保留作防御性自洽检查）。
  - **强等价测试断言（比单侧断言更强，覆盖两个方向）**：测试钩子在 `H_B1_DONE`（每轮 B2 `if candidate.capacity() < target` 判断**之前**）把本轮 `(cand_cap_before, target_b1)` 写入预分配原子记录槽。测试断言对全部观测到的循环轮次 `r = 1..=R` 有：
    `reserve_calls_delta_in_round_r == (cand_cap_before_r < target_b1_r) as usize`
    即 **`cap_reserve_calls` 在每一轮的增量与该轮实测 `(candidate.capacity() < target)` 严格一一等价**——既证明「容量不足必 reserve（不少备）」，也证明「容量够绝不 reserve（不多备）」，并同时如实断言实际观察到的多轮 stale 序列中 `cand_cap_before_r < target_b1_r` 恒成立（记录了定理实证）。若变异把 B2 改成无条件 reserve 或容量不足漏 reserve，第 1 轮该等式立即破裂判红（杀死 M-R14）。

#### 4.4.2 `rcc_s2`（A.2 争用前后 worker 群体与生命周期保持）

- **测试 ID**：`rcc_s2_worker_population_preserved_across_stale`（一组 4 个真实 `spawn_worker` contender 同时在表满场景竞争/追赶）。
- **执行与分层断言**：
  1. **stale-only 静止对照窗口（隔离 `prepare_waiter_spare` 自身副作用）**：预置 `timer_owner` 和精确满表；记录 4 个 contender 的 `node.id` 集合 `IDS`、OS 线程句柄集合、每节点 `role`/`pending_role`/`stop`、Gate 侧 `timer_owner.id()`/`backup`（此处 `None`）/`g.generation`/`g.closed_g` 及 `l3_enter_cnt`、`panic_count()` 基线。让这 4 个 contender 经历多轮 stale 追赶（用 `force_one_stale_round` 的 D+filler 机制逐轮推进，直到全部 4 个 C 都至少经历 ≥2 次 stale 并停在各自 `H_STALE` 槽）。**stale-only 期间其它 worker 活动（除受控竞争者 D 的安装外）全部静止**，断言：
     - 4 个 contender 的 OS 线程**无一退出**（仍阻塞在 `H_STALE` 钩子内），`IDS` 与初始逐一相等（WorkerId 零变化）；
     - 4 个 contender 的 `stop` 全部仍为 `false`，`role()`/`pending_role` 相对基线**逐字节不变**（未变成 `Exiting`/`Exited`）——代码依据：`prepare_waiter_spare`（§2.2 补丁全文）对 `role`/`pending_role`/`stop`/`timer_owner`/`backup`/`generation`/`closed_g` **零写入**；
     - `timer_owner.id()` 与 `g.backup`（`None`）不变、`g.closed_g == false`（`!sched.is_closed()`）、`g.generation` 在无外部通知站点触发下增量为 0（D 与 filler 均不调通知四站点）；
     - `l3_enter_cnt` 增量 == 0、`panic_count()` 增量 == 0；`check_gate_invariants()` 在每轮 `H_STALE` 检查点为 `true`。
  2. **放行收敛与群体仍存断言**：撤销全部 stale 干预、释放所有钩子，向 Scheduler 注册 4 个即时任务（各带唯一编号回调递增原子完成计数），用完成计数的 Condvar 有界等待确认 4 个任务全部执行完毕（仅超时判失败）。断言：4 个 contender 的 OS 线程**全部未退出**（`node.role() != Role::Exited`、`Arc<WorkerNode>` 身份不变，且记录每次回调的执行者 `CURRENT_WORKER_ID` 均属于该实例已创建的存活 worker 集），随后 `sched.close()` 并逐一 `join` 返回 `Ok(())`。明确：**`WorkerId` 集合与 OS 线程数是群体保持判据，角色交接只改变 `role` 值而绝不替换 OS 线程**（交叉引用 `wrc_3` 的外部 Owner handoff 测试，那里 `role` 允许按真实交接改变，但 `WorkerId` 集合与线程数仍不变）。

#### 4.4.3 `rcc_s3`（A.3 追赶期三个停靠点的 stop / close 响应）

- **测试 ID**：`rcc_s3_stop_close_at_b1_reserve_and_pre_b4`（3 个停靠点 × {`stop`, `close`} 共 **6 个独立子用例**，每子用例使用新建 `Scheduler` 实例，因为 `close` 不可逆）。
- **三个停靠点精确映射**：分别取 `H_B1_DONE`（B1 后、reserve 前）、`H_RESERVE_DONE`（reserve 后）、`H_PRE_B4`（立即 B4 前；为制造「追赶中」上下文，先在 `H_PRE_B4` 子用例的前半段让 contender 完成过 ≥1 次 stale，再停在目标钩子点——子用例统一先让 contender 至少完成 1 次 `force_one_stale_round` 停在 `H_STALE`，主线程布防本轮目标点（`H_B1_DONE` 或 `H_RESERVE_DONE` 或 `H_PRE_B4`）后再放行，确保 contender 是**再次进入该命名点**时被精确截停）。
- **终止动作（全走生产 API）**：
  - `stop` 子用例：测试侧先取 `let jh = wh.thread.take().unwrap();`，随后 `drop(wh)`——执行**真实 `WorkerHandle::drop` → P4′ `stop_worker_node`**（在 Gate CS 内置 `node.stop = true`、摘除其 `waiters` 槽（此处未入表故 `remove_waiter_node_safe` 为无副作用操作）、`role` 非 `Exited` 时置 `Exiting`、`reconcile_backup`、定向 unpark）；
  - `close` 子用例：调用真实 **`sched.close()`**（Gate CS 内 `g.closed_g = true`、清 `timer_owner`、pop 全部 `waiters` 并置 `wait_slot = SLOT_NONE` 与 unpark、`backup = None`、`owner_armed = false`，释放 Gate 后取 State 关闸清堆，`s.closed = true`）。
- **放行后断言**：
  1. 主线程释放对应槽 `SettleGate` 并 `jh.join()`（`close` 场景同样先保留 contender 的 `JoinHandle` 以便精确 join），断言 **线程在失败保护超时内以 `Ok(())` 返回**（无 panic、无 L3 resume_unwind）；
  2. `prepare_waiter_spare` 返回路径确定性断言：本次终止动作后 contender 的 `cap_retry_insufficient` **不再增加**（绝不进入新的 stale 循环）。分停靠点精确到下一个权威 Gate 检查点：① 终止于 `H_RESERVE_DONE` 或 `H_PRE_B4`（两者都在 B2 reserve 之后、B4 `lock_gate` 之前）⇒ 下一个权威 Gate 检查即 **B4 首段**，必立即观察到 `closed_g`/`stop` 走早退分支（释放 Gate 后于锁外 drop candidate，返回 `()`）；② 终止于 `H_B1_DONE`（位于 B2 判断之前）⇒ C 放行后可能先执行一次已越过 B1 的锁外私有 `try_reserve`（在 Gate 外分配，符合白名单），随后**下一个权威 Gate 检查即 B4 首段**必观察到 `closed_g`/`stop` 并走同一锁外释放早退分支返回 `()`——该路径下同样满足「终止后下一次权威 Gate 检查必见终止谓词、释放 Gate 后才 drop candidate、绝不安装、绝不 stale 重试」，且动作后 `cap_reserve_calls` 增量不超过 **1 次**（断言 `cap_reserve_calls` 动作后增量 ≤ 1）。
  3. **candidate 只在释放 Gate 后释放**：`cap_drop_probe_fail` 全程增量 == 0，`cap_drop_probe_ok` 对应释放增量 ≥ 1 且在 `IN_GATE_CS_DEPTH == 0` 下执行；
  4. **终止谓词观察后绝不新入 park**：在现有 `park_tracked`（`:2174`）加 `#[cfg(test)] park_entry_count` 原子计数（计入 §2.3 测试探针），记录「主线程完成 stop/close 动作后」到「C 线程 join 返回后」窗口内 `park_entry_count` **增量必须为 0**（`worker_loop` 的 `ExitNormal` 路径只执行 `run_p6_prime_safe` 与未布防直接返回的 `exit_dock.park()`（`SettleGate::park` 未布防时立即 return，**不进入 `park_tracked`/OS `thread::park`**），随后线程退出；`node.park_state` 全程保持 `false`）；P6′ 后 `node.role() == Role::Exited`、`slot_of(&node).is_none()`，`check_gate_invariants()` 为 `true`。

#### 4.4.4 `rcc_s4`（A.4 追赶期间注入 reserve 失败：锁外释放、L3 恰一次、与 stale 区分）

- **测试 ID**：`rcc_s4_reserve_error_during_catchup_fails_visible_once`（跑在真实 `worker_loop` 线程上，使 L3 `catch_unwind` → `p6_prime_l3_safe` → `resume_unwind` 全链为真实生产代码）。
- **与 A.3 / 算术溢出的边界澄清（防止口径混淆）**：本测试针对审计方点名的 **`try_reserve_exact` 返回 `Err`**（OOM/`CapacityOverflow`）路径——按 `z-s12` §1 第 3/4 款与现码 `panic_waiter_reserve_failed()`（`:2388–2390`），该路径是**静态字面量 panic 进入 L3**（不是 `std::process::abort()`；`abort()` 只属于 `z-337` **C1 `generation` u64 溢出**，其真实 abort 测试已另有子进程规格 `z_gen_2_real_abort_subprocess`；`z-s12` B1/B4 `checked_*` 算术 `None` 走另一固定静态字面量 panic，已在 `rcc_7` 覆盖）。
- **零新 fault-injection 分支**：直接复用**现码已有**的 `reserve_overflow_inject: AtomicBool`（`:508`，一次性 `.swap(false)`）——置 `t = usize::MAX` 调真实 `try_reserve_exact(usize::MAX)`，纯容量溢出计算确定性返回 `Err(CapacityOverflow)`、零真实内存压力。为保证注入发生在「下一次 `try_reserve_outside_gate`」且只作用于 contender C，注入时刻选在 **C 已停在 `H_STALE`（锁外）期间**，由主线程设置 `reserve_overflow_inject = true`（此刻其它 contender/filler 全部静止，没有任何并发 reserve 会抢走该一次性令牌——先证明无并发 reserve 再注入，比赌概率精准）。
- **精确步骤与断言**：
  1. C（真实 worker，`g.timer_owner` 为 fixture 非活跃节点）先完成 **≥ 2 轮** `force_one_stale_round`，断言这两轮内 `cap_retry_insufficient` 增量 ≥ 2、而 `l3_enter_cnt` 增量 == 0、线程仍存活停在 `H_STALE`（**直接证明 stale 本身不是错误、不触发 L3/退出**）。
  2. C 停在 `H_STALE` 时，主线程记录 `l3_base = l3_enter_cnt`、`stale_base = cap_retry_insufficient`、`drop_ok_base = cap_drop_probe_ok`、`drop_fail_base = cap_drop_probe_fail`，置 `reserve_overflow_inject.store(true, Relaxed)`。
  3. 放行 C 离开 `H_STALE`：下一轮 B1 表仍满 → B2 因 `candidate.capacity() < target` 调 `try_reserve_outside_gate(usize::MAX)` → 返回 `Err` → 先执行 `drop_vec_after_gate_release(shared, candidate)`（Gate/State 双锁外释放已移空的 candidate，故后续 unwind 也不会二次释放 candidate）→ `panic_waiter_reserve_failed()`。
  4. 主线程 join C 的真实线程（保留 `JoinHandle`，join 前确认无未解除测试锁）：断言
     - `l3_enter_cnt - l3_base == 1`（**L3 恰好进入一次**）；
     - join 返回 `Err(payload)`，且 `payload.downcast_ref::<&'static str>() == Some(&"scheduler waiter backing try_reserve_exact failed (CapacityOverflow/AllocError)")`（**原静态 payload 原样 `resume_unwind`**，未被吞、未被替换）；
     - 注入后 `cap_retry_insufficient - stale_base == 0`（**注入的 reserve 失败没有增加任何 stale 计数、没被当成普通 stale 重试**）；
     - `cap_drop_probe_fail - drop_fail_base == 0` 且 `cap_drop_probe_ok - drop_ok_base == 1`（**candidate 恰释放 1 次且严格在 Gate 外释放**，`drop_vec_after_gate_release` 的 TLS 深度探针与移动语义共同保证）；Gate mutex **`!shared.gate.is_poisoned()`**（panic 发生在释放 Gate 之后，Gate 未被 poison）；
     - 死前交接已发生（`handoff_done_before_unwind` 为 `true`），P6′ 后 `node.role() == Role::Exited`、`slot_of(node) == None`，`check_gate_invariants()` 为 `true`（fixture `timer_owner` 仍在，`owner_out_of_table` 保持）。

#### 4.4.5 `rcc_s5`（A.5 有限活性口径的精确表述与测试验证边界）

- **设计文本显式声明（禁止虚假有限活性承诺）**：本提案对 RCC 的活性只承诺以下精确条件命题：
  1. **条件前进性（无有限时间/步数上界承诺）**：在 contender 自身被 OS **持续调度**且其 `try_reserve_exact` **持续成功**、并且竞争性的更大容量安装流**最终归于静止（存在某个时刻之后不再有竞争者成功安装更大 backing）**的前提下，contender 在随后的 B1/B4 重验证轮次内必能观察到稳定状态（要么观察到 spare/closed/stop/slot 而返回，要么其 `candidate.capacity()` 已 ≥ 满表下的 `required_growth` 并成功安装），从而返回 `prepare_waiter_spare`。由于 `cur_cap` 在每次安装时严格增大且 contender 一旦 reserve 追到 `target ≥ required_growth(当时容量)`，若其后无人再安装更大容量，则 contender 下次进 B4 时必满足 `candidate.capacity() >= required_growth`（或表已不满而早退）⇒ 必离开循环。
  2. **不承诺的事项**：在**任意 OS 饥饿（contender 长期不被调度）**或**无限持续、永不停歇的对手更大容量安装流**下，RCC **不承诺有限完成步数或有限墙钟完成时间**（公平锁只保证每次 Gate 获取有限等待的互斥语义，不保证退出循环次数）。stale 后只做锁外 `yield_now()`，不引入 `sleep`/`park` 退避或工作自旋上限。
  3. **重试计数只是诊断，永不为退出/退役阈值**：局部 `stale_b4_count`（saturating）与 `cap_retry_insufficient` 均**绝不**参与循环终止条件（除 B1/B4 的 4 项状态谓词与安装成功条件外无其它 `break`/`return`）、绝不触发 worker 退出/`close()`/L3；生产代码无任何最大重试次数常量。
- **判别测试与变异守卫**：仓库测试验证以下两个可判定命题——① 在「竞争者停止继续安装更大容量 + contender 持续被调度且 reserve 成功」的确定性构造下，即使此前已发生多次 stale（测试取 `m = 8` 轮连续几何翻倍），contender 一旦不再受到干扰必在下一轮成功安装或正常返回并继续服务；② 重试计数器本身绝不充当退出/退役阈值。不把「在无限对手安装下也在有限时间内完成」写成断言（既违背活性事实也不可测）。
  - **测试 ID**：`rcc_s5_converges_when_growth_quiesces_and_counter_not_limit`。
  - **为什么 `m` 取 8 而不取 64**：每次 `force_one_stale_round` 都要求 `required_growth` 超过 contender 刚追平的几何 `target`，满表几何门槛决定表容量每次至少翻倍；初始最小容量 `C_init = 4` 经 `m = 8` 次翻倍后为 `4 × 2^8 = 1024` 槽（指针槽位约 8 KiB），完全在普通内存预算内；若取 `m = 64` 需 `2^68` 指针槽（远超物理内存），属于不可执行测试参数，故诚实取 `m = 8` 并在 §4.3 变异表中把「计数阈值退役」变异具体化为固定小阈值（如 `stale_b4_count >= 3` 即退出/退役/`close()`）——`m = 8 > 3` 必在该测试中判红（与 `M-R3`/`M-R3b` 联合覆盖计数器误作寿命阈值）。测试断言：8 轮后 contender 全程未退出（`role()` 非 `Exited`、线程仍存活）、`l3_enter_cnt` 与 `panic_count()` 增量为 0；停止 D/filler 推进后下一轮 `cap_installs` +1（或表已被其它真实 worker 填至 spare 前由 contender 安装）且 contender 随后可在同一 `Scheduler` 上正常处理一个到期任务（`!sched.is_closed()`）。

#### 4.4.6 `rcc_s6`（原 `W4-lockstep` 迁移归口：纯正确性/诊断压测，**不进性能门**）

- **测试 ID**：`rcc_s6_w4_lockstep_diagnostic_stress`（**正确性/诊断 stress，非性能层**；1 个测试函数 / 1 个独立 `Scheduler` 实例）。
- **为什么单独归口**：原 §3.3.2 中 `W4-lockstep` 采用每轮 `H_STALE` `T_round = 2ms` 固定节奏对齐。2ms 人为等待进入 wall-clock 后测到的是「钩子节拍 + 算法」混合值，可能淹没 RCC 避免候选重建的真实差异，故**从性能层移出**，只保留其强压测价值（验证多次强制 stale 下的算法与生命周期正确性）。本测试**不采集、不报告、不纳入任何吞吐或 p50/p95/p99 非劣/提升统计**。
- **执行与断言**：`B = 8` 个真实 OS worker contender 在满表初始态下，用 `H_STALE` 钩子做固定轮数 `m = 64` 轮锁步（每轮用 `SettleGate`/`Barrier` 握手推进到固定轮次对齐即放行——**不插入固定 2ms 墙钟节拍睡眠**，`wait_entered` 超时只作失败保护；通过交替指定不同子集 contender 作 D 安装者、其余作追赶者，保证每轮至少部分 contender 确定性经历 stale）：只断言与记录**非时间类指标与生命周期不变量**：
  - stale 累计次数（`cap_retry_insufficient` 增量）、`cap_candidate_created` 按 contender 各自一次完整 `prepare_waiter_spare` 调用的作用域计数（每调用增量为 1 且不随 stale 增加）、`cap_installs`、`cap_spare_skips`、实测 `g.waiters.capacity()` 单调不减；
  - **生命周期与正确性硬断言**：8 个 contender 的 `WorkerId` 集合与存活 OS 线程数全程不因 stale 减少；`l3_enter_cnt` 与 `panic_count()` 增量为 0；`check_gate_invariants()` 在每次检查点恒为 `true`；结束后撤销全部钩子，`sched.close()` 并 `join` 全部线程返回 `Ok(())`；Gate CS `Δalloc`/`Δdealloc` 增量均为 0、`cap_drop_probe_fail` 为 0。
- **报告标签**：诊断输出显式标注 `STRATUM_CLASS = CORRECTNESS_DIAGNOSTIC_ONLY`（而非 `PERFORMANCE`），报告生成脚本拒绝将其作为吞吐/延迟/性能收益字段写入 §3.3.4 门禁表。
---
---

### 4.5 Wake Gate × RCC 组合交错确定性矩阵（`wrc_1`..`wrc_9` 共 9 个测试函数，对齐审计方 07:43 补充 B）

> 状态：全部 `PENDING / UNVERIFIED`（提案 `PROPOSED`）。所有用例遵循审计方共同规则：在命名转换点布防 `#[cfg(test)]` 锁外钩子（`SettleGate` 或预分配固定容量记录槽），主线程确认进入后**执行竞争动作，再释放被测 contender**，最后断言终态；`sleep` 禁用，超时只作失败保护（超时必先 `release()` 全部钩子并 `join` 回收线程再判红）。所有 fixture 身份满足真实 `check_gate_invariants()`（`:2029–2050`：`slot_of` 双射、ID 唯一、`INV-BACKUP` 要求 `b ∈ waiters` 且 `owner_busy`、`owner_out_of_table`、`no_running_in_table`），不用测试 fake 状态绕过生产转换。

#### 4.5.1 三条全局判定口径（避免写出与现码不符的断言）

1. **`generation` 关系按真实站点精确断言**：`g.generation` 只在 `notify_four_sites`（`:1929`）做 `g.generation += 1`（P1′ 四站点同构通知），LP-2 owner 交接、`reconcile_backup`/`p6_e3_safe`、P6′ 角色移交本身只调 `unpark_node` **不递增 `generation`**。因此每行断言：所有路径共同满足 `gen_after >= gen_before`（单调不减，C1 溢出即 `abort()` 不回绕）；凡该行执行了 `notify_four_sites`（register 站点 1、cancel 赢家站点 2、rearm 站点 4、reclaim > 0 站点 3）则额外断言 **`gen_after > gen_before`（单次站点恰 `gen_before + 1`）**。
2. **Phase B contender 与 `notify_four_sites` / `generation` 的真实机制关系（对 B 表第 1 行措辞的机制精修）**：
   - 源码事实：① `prepare_waiter_spare`（现码与 §2.2 RCC）的 B1/B4 重验证**只查 `slot_of`/`closed_g`/`stop`/`len < capacity`**，**B4 内不做 `generation` 比较**；② LP-1 分支顺序（`:2640` `is_owner` → LP-2、`:2683` `is_backup` → LP-4、`:2713` 满表未入表非 owner 非 backup → `PrepareCapacity`）决定**进入 Phase B 的 contender 必然既不是 `timer_owner` 也不是 `backup`**；③ 而 `notify_four_sites`（`:1926–1937`）只做 `g.generation++` 并定向 unpark **`timer_owner` 和 `backup`**（self-exclusion 仅免冗余 unpark 不免 `generation++`）。
   - ∴ 不能写「B4 里比较 `generation` 防止 stale park」（B4 没有也不应有该比较——容量增长不应被无关通知代数膨胀耦合），也不能写「通知直接 unpark 了 Phase B contender」。真实防丢通知链路为：**通知侧 `notify_four_sites` 在 Gate CS 内 `generation++`（立即使任何过期 Backup H3 `g.generation == g0` 判据失效，`:2311–2317`，并定向 unpark 当前 owner/backup）→ contender 完成或跳过 Phase B 安装后返回 `()`，调用点执行 `continue 'lp1`（`:2768`）→ LP-1 首查 `closed_g`/`stop`，再按新鲜角色分派并在 LP-3 plain publish 前经 `step_state_locked` 做 **State ④ 就绪重检（`:2718–2742`，INV-PUBLISH）——有就绪任务直接 `Claim` → `fire` 执行而绝不进入 `PlainPark`；无就绪任务才入表 `push` 后 park，且 `thread::park` 具 sticky token 封闭「检查后、park 前」到达的 unpark 窗口**。
   - 该精修保留了审计方第 1 行要验证的全部实质保证（通知不丢、generation 前进、stale park 被防止），只是把因果断言落在代码真实执行的那几行上。
3. **槽位、顺序与 `swap_remove` 的适用边界**：`remove_waiter_at`（`:1896`）是 `swap_remove`（摘除时把末位移入被摘槽并同步改写被移末位 `wait_slot`）。因此：
   - **凡含并发摘除/stop/close/claim 的路径（如 `wrc_3` 外部 owner pop 交接、`wrc_8` cancel 引发后续 claim 摘槽）**：不断言下标原顺序不变，断言 **INV-SLOT 在每个 Gate 检查点全真（`slot_of(w) == Some(i)` 且 `g.waiters[i]` 与该节点 `Arc::ptr_eq`）、无重复 `id`、无幽灵槽、无双重移除**（成员关系集合与基线精确对账）；
   - **纯 `append` + `swap` 安装且无并发摘除的区间（如 `wrc_4`）**：才断言安装前快照指针序列 `before_ptrs[i]` 与安装后 `g.waiters[i]` 满足 `Arc::ptr_eq` 且下标 `i` 不变（严格前缀原序、零重排）。

#### 4.5.2 八行组合交错矩阵（`wrc_1`..`wrc_8`，全部确定性锁步）

> 每行均使用 §4.4 的 `spawn_lp3_contender` 真实 `worker_loop` 夹具（或裸线程调真实 `prepare_waiter_spare`，该行注明驱动形态）；除明确测试 fixture 的 `timer_owner` 外，竞争动作全部由对应**真实生产方法/公开 API**执行。

| ID（拟名） | 转换点与驱动形态 | 确定性交错步骤（钩子停住 → 竞争动作 → 放行） | 精确终态与关系断言（含 generation / slot / Owner / stop-close / 生命周期） | 杀死的变异（示例） |
|---|---|---|---|---|
| **`wrc_1_notify_after_b1_before_b4`** | B1 快照之后、B4 前（布防 `H_PRE_B4`；C 为真实 worker） | ① C 首轮 B1 在钩子内记录 `g0 = g.generation`（新增 `#[cfg(test)] last_b1_gen` 原子探针）并停于 `H_PRE_B4`；② 主线程 `wait_entered` 确认 C 到闸后调真实公开 API **`sched.try_after(Duration::ZERO, task)`** 注册即时到期任务（内部完成 State push + Z 站点 1 `notify_four_sites`）；③ 主线程确认 Gate 内 `generation` 已前进后放行 `H_PRE_B4`，C 完成 B4（安装或早退）→ `continue 'lp1` → LP-1 `step_state_locked` ④ 领取并 `fire` 任务 → 下一轮 C 无任务进 `PlainPark`；主线程确认 `fired` 后 `sched.close()` + join C | ① `gen_after >= g0 + 1`（Gate 内实测 `g.generation > g0`）；② `fired == true`（任务回调确由 worker 执行，用回调内读 `CURRENT_WORKER_ID` 记录执行者 `id` 并验证属于已启动 worker 集）；③ **通知未丢且未因陈旧决策 stale park**：在 C 从 B4 返回后到 `fired == true` 的区间 `park_entry_count` 增量 == 0（LP-1 State ④ 在 `PlainPark` 前截获就绪任务）；④ INV-SLOT 全成立、`check_gate_invariants()` 为 `true`、C 无 `Exited`/异常退出（终局 `close` 前 `role() != Role::Exited`）、`l3_enter_cnt`/`panic_count()` 增量为 0 | `M-R12`（跳过 LP-1 重检直接 push/park）、`M-W1`（四站点去掉 `generation++`） |
| **`wrc_2_notify_at_reserve_boundaries`**（**reserve 边界夹逼**归类，名称与 PR 索引一致） | reserve 调用前后两个边界点：`H_B1_DONE`（reserve 调用前）与 `H_RESERVE_DONE`（reserve 调用后），**2 个子相位各在全新独立 `Scheduler` 实例中顺序执行于同一 `#[test]` 函数内（共 2 个实例）**；**不宣称单靠前后钩子直接观测到了 allocator 调用内部瞬间** | ① 子相位 1（新实例）：C 停在 `H_B1_DONE`（reserve 尚未调用）→ 主线程调真实 `sched.try_after(Duration::ZERO, task)`（State 入堆 + `notify_four_sites`）→ 断言当下后放行 C 完成 reserve→B4→`continue 'lp1`；② 子相位 2（**另起全新实例**）：同法在 `H_RESERVE_DONE`（reserve 已完成、C 栈私有持有 candidate）执行通知与放行。两个子相位的通知线性化点都落在开区间 `I = (t_B1_release, t_B4_acquire)` 内，其与「通知恰好发生在 `try_reserve_exact` 执行时刻」的观察等价形式化论证见下方 **§4.5.2.1**（线性化点等价论证，不伪称中断 allocator） | ① 竞争动作执行瞬间（C 停于钩子内）：`slot_of(&node).is_none()`、`g.waiters.iter().all(|w| w.id != node.id)`（candidate 为 C 栈私有局部量，未共享、未入表）；② Gate 内 `gen_after >= g_before + 1`（`notify_four_sites` 严格推进代数）；③ 放行后任务回调最终执行（`fired == true`，经 B4 重验证后 `continue 'lp1` 的 LP-1 State ④ 或 sticky unpark 观察，通知不丢）；④ INV-SLOT、`owner_out_of_table` 与 `check_gate_invariants()` 恒真，C 在 `close()` 前未异常退出；2 个子相位实例各自 join 全部返回 `Ok(())` | `M-W1`（四站点去掉 `generation++`）、`M-R12`（Phase B 返回后跳过 LP-1 权威重检直接按旧快照 push/park） |
| **`wrc_3_owner_handoff_during_stale_retry`** | stale B4 追赶循环内（C 停在 `H_STALE`） | ① 预置一个**真实可运行的 owner worker O**（初始由 `g.timer_owner.is_none()` 自任或测试指定后由真实 LP-1 走通；本行用两个真实 `spawn_worker`：O 初始先自任为 `timer_owner` 并停在 `owner_arm_hook`/`pre_lp1_dock` 可控相位，C 为非 owner 进 Phase B）+ C 在 `H_STALE` 完成一次 stale 停靠；② C 停在 `H_STALE` 时，外部生产动作完成 **Owner handoff**：主线程向 Scheduler 提交一个即时任务并放行 O 进入 LP-2 `Claim`（`:2647–2666`：从 `g.waiters.pop()` 弹末位继任者 V 接任 `timer_owner`、`role=TimerOwner`、O 转 `Running` 跑回调——**真实 LP-2 交接，不用测试直写 `g.timer_owner`**）；主线程通过 `transfer_dock` 握手确认交接已完成；③ 放行 C 离开 `H_STALE`（随后无新扩容干扰让 C 正常完成 B4 与 LP-1） | ① C 在 Phase B 全程 `g.timer_owner` **从不指向 C 自己**（单调不变式：Phase B 中 `node` 不在 `waiters` 也不在 LP-1，既不可能自任也不可能被 `pop`/`last()` 选中——源码级定理在测试中逐检查点断言 `owner.id != node.id`）；② 交接后**恰有一个有效 Owner**：`g.timer_owner == Some(o_new)`、`o_new` 在接任时 `role == TimerOwner`（后续若接任者立即跑回调按其真实状态机核验）、`owner_out_of_table == true`（`slot_of(o_new).is_none()` 且不在 `waiters`）；③ `INV-BACKUP` 保持（`reconcile_backup`/E3 在 Gate CS 内完成重选或清空，`g.backup` 若 `Some(b)` 必满足 `b ∈ waiters` 于槽 `slot_of(b)` 且 `owner_busy(g)`）；④ 由于 contender 未入表或已合法入表，最终 INV-SLOT、`no_running_in_table` 与 `check_gate_invariants()` 在 O 跑完回调回 LP-1 后的稳定点为 `true`；⑤ C 与 O 的 OS 线程全程未因 stale 退出（C 无 `l3_enter`、未收到非预期 `stop`），测试收尾 `close()` 后全部 `JoinHandle` 正常 `Ok` | `M-R11`（stale 循环改写角色/`stop` 语义）、`M-W3`（Owner 移交后旧 owner 槽位/角色未清干净） |
| **`wrc_4_backup_activation_while_candidate_retained`** | 候选保留期（C 停在 `H_RESERVE_DONE` 或 `H_STALE`） | ① 预置 `timer_owner = Some(owner_fixture)`、`owner_armed = false`（此时 `owner_busy == true`）且初始 `g.backup = None`（满足 `inv_backup` 的 `None` 分支）、满表 `waiters`；C 为 contender 停在候选保留钩子（`candidate` 非空持有中或空 `Vec` 保留）；② 主线程在 Gate CS 内调**真实生产方法 `shared.reconcile_backup(&mut g)`**（`:1961–1980`：因 `owner_busy && !valid_backup` 把 `g.waiters.last()` 选为 `g.backup` 并 unpark 之；或等效地用 E3 `p6_e3_safe` 触发真实选举——本行主测 `reconcile_backup`，H1–H5 由真实 `BackupArm` 后续自然走通，钩子在非持锁 `H_STALE` 安全）；③ 主线程记录选举后 `g.waiters` 指针序列与 `b_id` 后放行 C 完成本次 B4 安装（`candidate.capacity() >= required_growth` 窗口） | ① **无双所有权**：`g.timer_owner` 的 `id` 与 `g.backup` 的 `id` 恒不相等（若相等由 `owner_out_of_table` 和 `b ∈ waiters` 也会冲突，`check_gate_invariants()` 必假——断言两者 `id` 不同且 `owner_out_of_table` 为真）；② **无重复槽/槽身份不变**：INV-SLOT 全真，`slot_of(b).is_some()` 且 `Arc::ptr_eq(g.waiters[slot], b)`（INV-BACKUP 成立）；③ **原序与槽身份保持**：C 的 B4 若成功安装，安装前快照指针序列 `before_ptrs` 与安装后 `g.waiters` 前 `old_len` 个元素 `Arc::ptr_eq` 且下标完全不变，`slot_of` 与位置逐一吻合（证明 `append` 是 move 而非 clone 重排，`wait_slot` 无需也不发生错位）；④ `gen_after >= gen_before`（`reconcile_backup` 本身不伪造 `generation` 膨胀）；⑤ C 未重复入表（`slot_of(node)` 要么 `None` 未入表，要么恰指向 `g.waiters` 中唯一的 `node`） | `M-R8`（`append` 重排或 `clone` 替代指针 move）、`M-W4`（E3/`reconcile_backup` 选入陈旧非表内 `Arc` 或漏 `owner_busy` 校验） |
| **`wrc_5_stop_during_reserve_or_before_b4`** | 3 个停靠点子相位（`H_B1_DONE`、`H_RESERVE_DONE`、`H_PRE_B4`），**各子相位在全新独立 `Scheduler` 实例中运行**（同一 `#[test]` 内顺序执行，共 **3 个实例**） | ① C（真实 `spawn_worker`）停在当前子相位的目标钩子（`H_PRE_B4` 子相位先让 C 完成 ≥1 次 `rcc_s1` 同法 stale 再停入该子相位钩子）；② 主线程 `let jh = wh.thread.take().unwrap(); drop(wh);` 触发**真实 `WorkerHandle::drop` → P4′ `stop_worker_node`**；③ 主线程先释放该实例所有钩子再 `jh.join()`，实例销毁后再开下一子相位新实例 | ① 终止后下一次权威 Gate 检查（B4 首段 `node.stop`，或随后 LP-1 `node.stop`）必捕获 `stop`，`prepare_waiter_spare` 正常返回 `()`，动作后 `cap_retry_insufficient` 增量为 0、`cap_reserve_calls` 增量 ≤ 1（仅 `H_B1_DONE` 子相位可能完成一次锁外私有 reserve）；② `continue 'lp1` → LP-1 `closed_g || stop` → `ExitNormal` → `run_p6_prime_safe` → `jh.join()` 返回 **`Ok(())`**（非 L3 panic）；③ 终止动作完成至线程退出间 `park_entry_count` 增量 == 0、`node.park_state` 保持 `false`（**无后续 park**）；④ candidate 锁外释放（`cap_drop_probe_fail` 增量 0）；⑤ P6′ 后 `node.role() == Role::Exited`、`slot_of(node) == None`、INV-SLOT 与 `check_gate_invariants()` 全真 | `M-R12`（终止谓词后仍入 park / 跳过 LP-1 重检）、`M-R7`（把 candidate drop 移入 Gate CS） |
| **`wrc_6_close_during_reserve_or_before_b4`** | 3 个停靠点子相位（`H_B1_DONE`、`H_RESERVE_DONE`、`H_PRE_B4`），**各子相位在全新独立 `Scheduler` 实例中运行**（同一 `#[test]` 内顺序执行，共 **3 个实例**——`close()` 不可逆，绝不在已 close 实例上测下一个子相位） | ① C（真实 `spawn_worker`，保留 `JoinHandle`）停在当前子相位的目标钩子（`H_PRE_B4` 子相位先完成 ≥1 次 stale 再停入）；② 主线程调真实 **`sched.close()`**（Gate 内 `closed_g = true`、清 `timer_owner`、pop 全部 `waiters` 并复位 `wait_slot`/unpark、清 `backup`，释放 Gate 后取 State 置 `s.closed` 清堆并在锁外 retire/析构）；③ 释放该实例所有钩子并 join C，销毁实例后再开下一子相位新实例 | ① close 优先权：C 在 B4 或 LP-1 首查 `closed_g` 返回 `ExitNormal`；**主线程 `sched.close()` 返回后的每个 Gate 快照 `g.waiters` 恒为空**（后续无 candidate `append` 把元素重装回去）；② C `join()` 为 `Ok(())`、`l3_enter_cnt` 增量 0（无意外 L3）；③ `cap_drop_probe_fail` 增量 == 0（candidate 与 backing 只在释放 Gate 后释放）；④ 动作完成后 `park_entry_count` 增量 == 0（无新 park）；⑤ `closed_g == true`、`s.closed == true`、P6′ 后 `node.role() == Role::Exited`、`check_gate_invariants()` 全真 | `M-W2`（B4 漏查 `closed_g` 导致 `close()` 清场后重装 `waiters`）、`M-R7`（Gate 内释放 candidate/backing） |
| **`wrc_7_spurious_wake_during_growth`** | **真实 park 返回边**（不用 Phase B 内不存在的「中途 spurious wake」） | ① 说明：在 `prepare_waiter_spare` 中线程不调用 `park`，故虚假唤醒只发生在 `park_tracked`/`gate_park` 返回点。本用例用现码已有的一次性测试令牌 **`z_test.park_fault` = `ForceSpurious`（`:480`）** 让另一个已入表普通 worker W 在 `PlainPark` 中发生**真实虚假唤醒返回**，W 随后停在现成无锁钩子 **`pre_lp1_dock`**（`:2613`，位于 `reclaim_cancelled`/剪墓碑后、LP-1 前，双锁未持）；② W 停在 `pre_lp1_dock` 时，竞争者 contender C 完成一轮真实 RCC 扩容安装（改变 `g.waiters.capacity()` 但不摘 W 的槽）；③ 主线程放行 W 的 `pre_lp1_dock` → W 进入下一轮真实 LP-1 | ① W 返回后走**唯一权威重检路径**（新一轮 `run_one_loop_step` 重新 `clock.now_instant()`、重取 Gate 读 `closed_g`/`stop`/角色、`step_state_locked` ④ 重检堆），不使用唤醒前缓存的 `StateStep`（断言 `worker_passes` 仅按正常步数增加、无额外 `reclaim` 风暴）；② W 的槽位身份在全程保持或按真实 LP-3 领取后合法清空（若堆中无 ready 任务，W 仍在原 `slot` 上 `slot_of(W) == Some(i)` 且 `Arc::ptr_eq(g.waiters[i], W)`，INV-SLOT 与 INV-BACKUP 全真）；③ W 不因虚假唤醒或并发增长产生重复入表（`g.waiters` 中 `id == W.id` 计数恒 ≤1）或丢失槽；④ `generation` 纯 growth 窗口满足 `gen_after >= gen_before`（不强制递增）；⑤ W 未退出（`role != Exited`），测试结束 `close()` join `Ok` | `M-W5`（虚假唤醒返回后走旁路重复 push）、`M-R3`（路径误把 worker 标退出） |
| **`wrc_8_cancel_reclaim_concurrent_with_growth`** | C 候选准备/安装全程（`H_RESERVE_DONE`/`H_STALE` 钩子控制关键交错） | ① 主线程预注册 `M = 32` 条远端任务（`delay = 1h`）并持有对应 `TaskHandle`（共 32 个 CAS PENDING 条目）；② C（及竞争者）持续做 RCC 候选准备与扩容，主线程按锁步交错执行三组真实动作：(a) 在 C 停 `H_RESERVE_DONE` 时对其余 handle 调真实 **`TaskHandle::cancel()`**（CAS `PENDING→CANCELLED` 赢家执行 `retire` 释放额度 + `cancel_epoch.fetch_add` + Z 站点 2 `notify_four_sites`；`Drop` 亦走 `cancel_inner(false)`）；(b) 用控制好的 `cancel_epoch` 推进（直接取消 ≥ `TOMBSTONE_FLOOR` 条使真实清扫阈值满足，不靠手改 epoch）后调真实 **`sched.reclaim_cancelled()`**（State 单锁扫描/重建堆，锁外析构墓碑——锁序只用 State，随后通知站点按代码先释放 State 再取 Gate）；(c) 放行 C 安装并重复若干轮 | ① **无陈旧槽/无双重移除**：每次交错后 INV-SLOT 成立（`wait_slot` 与实际槽下标双射、ID 唯一）、`slot_of` 不在表的节点恒为 `SLOT_NONE`；`check_gate_invariants()` 在稳定检查点恒 `true`；② **无丢失通知与取消正确性**：所有已取消 handle 的 `TaskCell` 状态保持终态（`!= PENDING`），取消后推进 `MockClock`（`reclaim`/`tick` 用无 worker 的控制步推进确定性验证，或在 `SystemClock` 下给 `delay` 短到期任务验证取消的永不点火）：预注册的 `M` 条取消任务的回调执行计数恒为 **0**（或仅对未取消对照组的回调计数恰为预期值），证明取消无丢通知导致误点火；③ **锁序不倒挂**：全程线程正常完成无死锁（所有 join 在有界失败保护内返回），`Gate`/`State` 中毒标志均为 `false`（证明无持锁 panic）；④ **代数分账正确**：`cancel_epoch` 单调递增且与 `g.generation` 独立（取消使 `g.generation` 按站点 2 递增，清扫代数账本不被 `generation` 覆盖——断言 `cancel_epoch` 差值 == 成功取消的 CAS 赢家次数）；⑤ worker 生命周期正常（无 worker 因并发取消/扩容意外退出或 L3） | `M-W6`（持 State 锁内嵌套取 Gate 造成 ABBA 锁序反转）、`M-W7`（`swap_remove` 漏改被移末位 `wait_slot`）、`M-R12`（跳过 State ④ 复核误 fire 取消墓碑） |

#### 4.5.2.1 `wrc_2` 的边界夹逼归类与「reserve 锁外区间内任意线性化点」观察等价论证

针对审计方 08:25 指出「`H_B1_DONE` 与 `H_RESERVE_DONE` 只是夹逼 reserve 前后，并没有强迫通知与 `try_reserve_exact` 调用发生重叠」，我们选择审计方给出的**方案一（重命名/重分类为 reserve 边界夹逼测试 + 形式化观察等价论证）**，不在全局分配器里加自旋 rendezvous（避免在分配器回调里引入锁/自旋重入风险），并已把测试重命名为 **`wrc_2_notify_at_reserve_boundaries`**：**它如实报告自己直接测的是 reserve 调用前后两个边界线性化点，不宣称单靠这两个钩子直接观测到了 allocator 内部时刻**；「通知落在 reserve 区间内任意位置（含 `try_reserve_exact` 执行中）与上述边界用例观察等价」由以下论证保证：

1. **区间 `I` 的精确定义与无共享状态访问性质**：令开区间 **`I = (t_B1_release, t_B4_acquire)`** 为 contender C 释放 B1 的 Gate guard 时刻 `t_B1_release` 到 C 在 B4 重新 `lock_gate` 的时刻 `t_B4_acquire` 之间的区间。核对现码与 §2.2 RCC 在 `I` 内执行的语句：
   - 只有局部栈变量 `candidate`（非 `Clone` 私有 `Vec`）的 `capacity()` 读、`try_reserve_exact` 调用、局部算术（`growth_target_checked`）与锁外 `yield_now()`/局部计数；
   - **零次 `lock_gate` / Gate 字段读写**（B1 的 `g` 已在 `t_B1_release` 前 drop，B4 的 `g` 要到 `t_B4_acquire` 才获取），**零次 `shared.state` State 锁获取或堆访问**（整个 `prepare_waiter_spare` 从不触碰 `shared.state`）；除 `#[cfg(test)]` 原子诊断探针外**零次共享可变状态写**。
2. **所有权保证外部通知不可能与 `candidate` 数据竞争**：`candidate` 是 C 线程栈上独占拥有的非 `Clone` 局部值，在其存活于 `prepare_waiter_spare` 栈帧期间不暴露任何引用/裸指针给其他线程。因此外部 producer 的通知操作（State 堆 push / cancel CAS + `notify_four_sites` Gate CS）**只能**修改 Gate/State 共享域，物理上不可能读到、写到、释放或干扰 C 正在 reserve 的 `candidate` 内存——`try_reserve_exact` 在 `I` 内的执行不受并发通知影响。
3. **决定性重验证步骤只取决于「相对区间端点的位置」而非区间内具体时刻**：单次通知事件 `N` 在共享状态上的可观察效应由两处线性化承载——(a) 对任务可见性：`register`/`cancel` 对 State 堆或条目状态的写入在 **State CS（或 CAS）线性化点**完成（供随后 `step_state_locked` ④ 观察）；(b) 对唤醒/失效信号：`notify_four_sites` 在 **Gate CS** 内完成 `g.generation++` 与对当前 owner/backup 的定向 unpark。记这些线性化点落在区间 `I` 内（无论恰好在 `try_reserve_exact` 开始之前、执行之中还是结束之后），则：
   - 在 `I` 内，C 对共享状态没有任何读或写 ⇒ `N` 插在 `I` 内任何位置时，C 在 `I` 内留给后续步骤的**唯一相关局部状态**是 `candidate.capacity()`——而它由 `I` 前的 `target` 和本次 reserve 决定，与 `N` 的发生时刻**无关**（在没有第三方并发容量安装的固定调度投影下，`candidate.capacity()` 在进入 B4 时的取值完全相同）；
   - C 离开 `I` 后的**第一个共享状态观察点**是 B4 在 Gate CS 内全量重读 `(slot_of, closed_g, stop, len, capacity)` 并计算 `growth_target_checked`——因为 `τ_N`（通知 State/Gate 线性化时刻）满足 `t_B1_release < τ_N < t_B4_acquire`，无论 `τ_N` 在 `I` 内的哪个精确瞬间，**B4 重读到的 Gate 状态集合与随后 `continue 'lp1` LP-1 重读到的 State 堆/`closed_g`/`stop`/角色状态完全相同**。
4. **结论、前提边界与交叉覆盖**：对「在 `I` 内无其他第三方 Gate/State 写者额外改变表容量/角色归属」的单通知投影，`τ_N ∈ I` 的任意取值（包括严格落在 `try_reserve_exact` 调用执行期间）与两个已测边界子相位（`H_B1_DONE`、`H_RESERVE_DONE` 的通知 Gate 线性化点也都满足 `τ_N ∈ I`）产生**完全相同的 Gate/State 状态转移序列、B4 分支判定与后续 LP-1 重验证结果**，这就是观察等价。两者唯一的物理差异是 C 私有 reserve 的墙钟占用时长——它只影响「在 B4 之前还能挤进来多少个额外第三方事件」，而多方并发事件流下的交错安全性由 **`wrc_8`（并发 cancel/reclaim）、`wrc_9`（每轮多类事件复合）与性能压力层 `W5`** 专门覆盖，不冒充由单通知测试承担。


#### 4.5.3 复合重复调度测试（组合 notification + Owner handoff + stale B4 + stop/close，且每步可独立诊断）

> 审计方要求「至少一个重复调度把 notification + Owner handoff + stale B4 + stop/close 组合在一起，同时保持每个单独转换可独立诊断」。
> **为什么拆成两个实例顺序执行而非同一个实例**：`close()` 是不可逆全局终态（`closed_g` 一旦为 `true` 永不回退），而定向 `stop`（`WorkerHandle::drop`）只停目标 worker、调度器其余部分继续服务。因此矩阵条目 **`wrc_9_combined_four_way_schedule`** 在**单个 `#[test]` 函数内顺序跑两个全新 `Scheduler` 实例**（内部实例变体 A（固定标签 `wrc_9_variant_stop_close`）以**终末对 contender C 定向 stop** 后接全局 `close()` 收尾，内部实例变体 B（固定标签 `wrc_9_variant_close`）直接以终末全局 `close()` 收尾），每个实例执行 **`R = 8` 个锁步轮次**。每一轮内都完整包含 stale B4、notification、Owner handoff、worker 级 stop 四类事件，使「四者组合」在每一轮重复调度里都真实发生，而不是只在最后一次性堆叠。

- **主线程独立诊断轨迹日志（零后台锁竞争污染）**：主线程持有一个本地 `Vec<StepRecord>`（测试开始前 `Vec::with_capacity(8 * 32)` 预分配，主线程独占写，**绝不**在 Gate CS 或钩子内 push）。主线程每完成一个命名阶段的握手即追加一条 `(variant, round, StepTag, 关键快照值)`；任一断言失败时 panic 消息直接打印**最后一个已完成的 `(variant, round, StepTag)` 与快照值**，把故障精确定位到「第几轮、刚完成的是哪一步、卡在哪一步之前」，诊断粒度不粗于单场景矩阵测试。
- **每轮 `r ∈ 1..=8` 固定五步锁步序列（`StepTag = S1a..S1e`）**：
  - **`S1a`（C 进入并确认一次真实 stale B4）**：contender C（真实 `spawn_worker` worker）本轮停在 `H_RESERVE_DONE`；主线程执行 `force_one_stale_round` 构造段（竞争者 D 在 Gate 外安装扩容 + filler 按真实 LP-3 push 填满 spare 至精确满表，并用 `growth_target_checked` 验算 `C_cand < target_now`），放行 C 进 B4 并在 `H_STALE` 等 C 停下。记录 `StepTag::S1a` 与 `cap_retry_insufficient` 本轮 +1 证明。
  - **`S1b`（notification 落在 C 的 stale 重试窗）**：C 仍停在 `H_STALE`（锁外持有候选）时，主线程交替执行两类真实通知源（奇数轮 `sched.try_after(Duration::ZERO, 带唯一编号回调)` 走 register 站点 1，偶数轮取消一笔预注册的远端任务 `TaskHandle::cancel()` 走 cancel 站点 2，另保证每轮同时注册一个**不取消**的即时编号对照任务用于末段「恰执行一次」核对，避免把已取消任务误算进必须执行集）。立即在 Gate 内断言 `g.generation >= gen_r_start + 1`（严格前进），记录 `StepTag::S1b`。C 此刻仍未入表，不被 `notify_four_sites` 直接 unpark——按 §4.5.1 第 2 条的机制由后续 LP-1 State ④ / owner 交接观察通知。
  - **`S1c`（Owner handoff 落在同一 stale 窗）**：C 继续停在 `H_STALE`；为保证本轮 LP-2 必走 `pop` 继任分支而非 E2 自跑，主线程先检查 Gate 内 `g.waiters`（若前序步骤恰有 pop 导致为空则按真实 push 协议补 1 个 `WorkWaiter` fixture 节点）并断言 `!g.waiters.is_empty()`。随后放行当前真实 owner worker（预先布防在其 LP-1 前的无锁 `pre_lp1_dock`）进入 LP-2 处理就绪工作/交接（`g.waiters.pop()` 弹末位继任者接任 `timer_owner`），主线程通过现成 `transfer_dock`（在发生 `handed_off == true` 交接处拦截）确认本轮至少发生了一次真实 LP-2 `handoff`（每轮只放行受控的这一次 owner 步进使交接次数可计数断言：`transfer_dock` 命中计数本轮恰 +1），断言新 `timer_owner` 已指向新继任者且 `owner_out_of_table` 成立。记录 `StepTag::S1c`。
  - **`S1d`（定向 stop 落在同一 stale 窗）**：C 继续停在 `H_STALE`；主线程对预先生成的专用辅助 worker `W_aux`（真实 `spawn_worker`）执行 `let jh_aux = wh_aux.thread.take().unwrap(); drop(wh_aux);`（真实 `WorkerHandle::drop` → P4′ `stop_worker_node` 停机），随后 `jh_aux.join()`。断言 `W_aux` 以 `Ok(())` 正常退出（无 L3、非 panic），其 `node.role() == Role::Exited`、`slot_of(W_aux).is_none()`，`g.waiters` 中不再有 `W_aux.id`。记录 `StepTag::S1d`。（每轮开轮前主线程额外 spawn 一个新的 `W_aux` 供下一轮使用，其新 `WorkerId` 单独登记到辅助 worker 名册。）
  - **`S1e`（C 离开 stale 收敛与本轮验收）**：本轮剩余时间停止 D 的容量推进，主线程放行 C 离开 `H_STALE`；C 在下一轮 B4 完成安装（或因已产生 spare/状态满足而正常返回）并经 `continue 'lp1` 回 LP-1 权威重检。主线程确认 C 的 `node` 未进入退出态（`role() != Role::Exited`、线程未结束）后记录 `StepTag::S1e`。每轮结束做一次全局不变量检查点断言：`check_gate_invariants() == true`、`l3_enter_cnt` 与 `panic_count()` 自实例启动累计增量均为 0、Gate `!is_poisoned()`。
- **终末阶段与实例收尾断言**：
  - 第 8 轮 `S1e` 完成后，主线程先做一次「所有未取消即时对照任务的效果均已可见」有界等待（Condvar/原子完成计数，仅超时判失败）：断言各轮 `S1b` 为核对专门注册的**未取消**即时对照任务（每轮 1 个，共 8 个）**每一个都恰好执行一次**（原子计数终值各 `== 1`），而各轮偶数步被取消的远端任务回调计数恒 `== 0`（两类断言分开写，证明既不丢任务、不重复点火，也不误点火已取消任务）。
  - 内部变体 A（`wrc_9_variant_stop_close`）在终末 `close()` 前再对 contender C 执行一次独立 `WorkerHandle` drop stop（`wh.thread.take()` 后 `drop(wh)` 再 `join`），断言 C 单独按 `ExitNormal` 退出而其余未停 worker 仍存活；随后主线程调 `sched.close()`。
  - 内部变体 B（`wrc_9_variant_close`）在第 8 轮后直接调 `sched.close()`；两个变体最终都 join 所有其余 worker 的 `JoinHandle`，断言全部 `join` 为 `Ok(())`、`closed_g == true`、`g.waiters.is_empty()`、`g.timer_owner.is_none()`、`g.backup.is_none()`、`check_gate_invariants() == true`，且每个变体的轨迹日志长度精确等于 `8 × 5 = 40` 条（每轮依次 `S1a..S1e`，完整证明每轮都独立经历了四类事件）。


---

### 4.6 测试函数、内部实例与变异映射唯一登记表（`z-s12`、PR #338 索引与 `z-337` 共用同一口径）

> 为解决「标题曾写两个复合规格而 PR 索引只列一个」的一致性问题，统一规定如下**唯一事实源**（PR #338 描述索引表逐项照抄本表名称与计数，`z-337` 引用本表范围）：
>
> - **B 组合矩阵测试 ID 严格为 `wrc_1`..`wrc_9`，共 9 个测试 ID（仅这 9 个编号）**。其中 `wrc_9_combined_four_way_schedule` 是**1 个测试函数（单个 `#[test]`）**，函数内部顺序新建两个独立 `Scheduler` 实例执行两个固定标签的内部变体：`wrc_9_variant_stop_close` 与 `wrc_9_variant_close`。**「B 矩阵测试函数数 = 9」与「B 矩阵独立 `Scheduler` 实例执行数 = 15」**两个数字分开表述，绝不混用。
> - **A 持续争用测试 ID 严格为 `rcc_s1`..`rcc_s5`（5 个 A.1–A.5 验收测试函数）加 1 个诊断压测函数 `rcc_s6_w4_lockstep_diagnostic_stress`（原 `W4-lockstep` 从性能层迁入，不属性能层）**，即 A/诊断侧共 **6 个测试函数**（其中直接对应 07:43 补充 A.1–A.5 的是前 5 个）。

| 组 | 测试函数 ID（完整函数名） | 对应条款 | 内部子相位/变体数与标签（各子相位均用全新独立 `Scheduler` 实例，顺序在同一测试函数内执行） | 独立实例执行数 | 定向变异映射（与 §4.3 及下方 M-W 表一致） |
|---|---|---|---|---|---|
| A | `rcc_s1_repeated_stale_retains_one_candidate` | A.1 | 1 个单实例流程 | 1 | `M-R1`/`M-R2`/`M-R4`/`M-R11`/`M-R14` |
| A | `rcc_s2_worker_population_preserved_across_stale` | A.2 | 1 个单实例流程（含 stale-only 与放行两阶段于同一实例） | 1 | `M-R3`/`M-R11` |
| A | `rcc_s3_stop_close_at_b1_reserve_and_pre_b4` | A.3 | 6 个子用例：`H_B1_DONE`/`H_RESERVE_DONE`/`H_PRE_B4` × `stop`/`close`（每子用例独立新实例） | 6 | `M-R12`、`M-R7` |
| A | `rcc_s4_reserve_error_during_catchup_fails_visible_once` | A.4 | 1 个单实例流程（先 ≥2 stale 再注 Err） | 1 | `M-R6`/`M-R13`/`M-R7` |
| A | `rcc_s5_converges_when_growth_quiesces_and_counter_not_limit` | A.5 | 1 个单实例流程（`m = 8` 轮 stale） | 1 | `M-R3`/`M-R3b` |
| 诊断 | `rcc_s6_w4_lockstep_diagnostic_stress` | 原 `W4-lockstep`（性能外诊断压测） | 1 个单实例流程（`B = 8`，`m = 64` 轮锁步） | 1 | `M-R1`/`M-R2`/`M-R3`（诊断压测下计数与存活断言） |
| B | `wrc_1_notify_after_b1_before_b4` | B 第 1 行 | 1 个单实例流程 | 1 | `M-R12`、`M-W1` |
| B | `wrc_2_notify_at_reserve_boundaries` | B 第 2 行（边界夹逼 + §4.5.2.1 等价证明） | 2 个边界子相位：`H_B1_DONE`、`H_RESERVE_DONE` | 2 | `M-W1`、`M-R12` |
| B | `wrc_3_owner_handoff_during_stale_retry` | B 第 3 行 | 1 个单实例流程 | 1 | `M-R11`、`M-W3` |
| B | `wrc_4_backup_activation_while_candidate_retained` | B 第 4 行 | 1 个单实例流程 | 1 | `M-R8`、`M-W4` |
| B | `wrc_5_stop_during_reserve_or_before_b4` | B 第 5 行 | 3 个停靠点子相位：`H_B1_DONE`、`H_RESERVE_DONE`、`H_PRE_B4` | 3 | `M-R12`、`M-R7` |
| B | `wrc_6_close_during_reserve_or_before_b4` | B 第 6 行 | 3 个停靠点子相位：`H_B1_DONE`、`H_RESERVE_DONE`、`H_PRE_B4` | 3 | `M-W2`、`M-R7` |
| B | `wrc_7_spurious_wake_during_growth` | B 第 7 行 | 1 个单实例流程 | 1 | `M-W5`、`M-R3` |
| B | `wrc_8_cancel_reclaim_concurrent_with_growth` | B 第 8 行 | 1 个单实例流程 | 1 | `M-W6`、`M-W7`、`M-R12` |
| B | `wrc_9_combined_four_way_schedule` | B 复合调度要求 | 2 个内部实例变体：固定标签 `wrc_9_variant_stop_close`、`wrc_9_variant_close` | 2 | `M-R11`、`M-R12`、`M-W1`、`M-W3` |
| **合计** | **A 5 个 + 诊断 1 个 + B 9 个 = 15 个测试函数**（B 矩阵内为 **9 个测试函数 `wrc_1`..`wrc_9`**） | — | A/诊断实例数 `1+1+6+1+1+1 = 11`；B 实例数 `1+2+1+1+3+3+1+1+2 = 15` | **全部 26 个独立实例**（A+诊断 11 + B 15） | — |

**上表引用的专属 `M-W*` 变异定义（其余 `M-R*` 定义见 §4.3，编号互不重复）**：

| 变异 ID | 注入改动（预期改坏后由右列测试杀死） | 杀死它的测试 |
|---|---|---|
| `M-W1` | `notify_four_sites` 删除 `g.generation += 1`（只做定向 unpark，代数不前进） | `wrc_1` / `wrc_2`（Gate 内 `gen_after > g0` 断言红）及既有 H3 代数测试 |
| `M-W2` | B4 首段删除 `g.closed_g` 检查，使 `close()` 清空 `waiters` 后 contender 仍 `append` 重装元素 | `wrc_6`（`close()` 返回后 `g.waiters.is_empty()` 恒真断言红） |
| `M-W3` | LP-2 Owner handoff 时未把旧 owner 槽位/角色从继任身份清干净，造成 Owner 与表槽双身份或 `waiters` 含旧 owner `id` | `wrc_3` / `wrc_9`（`owner_out_of_table` 与 `check_gate_invariants` 红） |
| `M-W4` | `reconcile_backup`/`p6_e3_safe` 选中 `wait_slot == SLOT_NONE` 的失效 `Arc` 作为 `backup`（或漏 `owner_busy` 仍挂 backup） | `wrc_4`（`INV-BACKUP` 与 `Arc::ptr_eq` 槽内指针断言红） |
| `M-W5` | `park_tracked`/`gate_park` 虚假唤醒返回后走旁路重复执行上一次 `push` 而非重新进 LP-1 判定 | `wrc_7`（`g.waiters` 中同一 `id` 出现 ≥2 次或 INV-SLOT 破红） |
| `M-W6` | 在持 `shared.state` 锁内嵌套取 `shared.gate` 锁（反转 `Gate ⊃ State` 锁序） | `wrc_8`（锁序测试探针/有界 `join` 死锁守卫判红，且不以超时作成功判据） |
| `M-W7` | `remove_waiter_at`（`swap_remove`）移动末位元素后漏更新其 `wait_slot` 为新下标 `i` | `wrc_8`（INV-SLOT `slot_of(w) == Some(i)` 断言红） |

（注：§4.3 的 `M-R7` 覆盖 candidate drop 移入 Gate CS；`M-R6` 与 `M-R13` 对应同一类 reserve Err 错误处理缺陷：`M-R6` 为通用「Err 被当 stale」变异，由 `rcc_6` 与 `rcc_s4` 共杀，`M-R13` 特指「追赶中途第 ≥1 次 stale 之后」注入该错并同时伴随释放位置异常的变体，映射与本表一致。）

---

## 5. 门禁与验收状态矩阵（严格独立，含 Availability 门）

| Gate | 完成定义 | 当前状态（commit `fcc2bfb`） |
|---|---|---|
| **Design** | 三方案比较 + RCC 算法（含调用形状、诊断边界）+ C1/C2 + CD 独立决策 + 持续争用/组合交错/OLD↔NEW 计划（§3.3/§4.4/§4.5）+ 文档交叉引用一致 | `PROPOSED`（本修订已并入 07:43 补充 A–C，并含 4 处按真实代码机制精修说明；待维护者复核裁决） |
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
4. **测试与变异 commit（紧随其后的另一个单独 commit）**：按 **§4.6 唯一登记表**实施全部计划测试（`rcc_1`..`rcc_9`；A 测试 `rcc_s1`..`rcc_s5` 与诊断压测 `rcc_s6_w4_lockstep_diagnostic_stress`；B 矩阵 9 个测试函数 `wrc_1`..`wrc_9` 及其内部子相位/`wrc_9_variant_stop_close`/`wrc_9_variant_close` 双实例变体——**完整函数名、子例实例数与变异映射与 PR #338 索引逐项一致**），按 §4.2 改写既有冲突断言、加入 §4.3 的 `M-R*` 与 §4.6 的 `M-W*` 定向变异用例；以上测试与基准 harness（§3.3.1 `z_prereg_old_new_bench`）在合入并通过前一律 **`PENDING / UNVERIFIED`（未实现、未验收）**，正式性能采数未获授权前不得运行。
5. **仓库门禁验证**：`cargo +1.87.0 check -p udf-std-ext --lib`、定向测试、`cargo +1.87.0 test -p udf-std-ext --lib scheduler`、fmt、clippy/doc `-D warnings`、全部 scheduler 测试、三平台 CI（含 feature isolation 与 MSRV job）及定向 mutation 全杀后，方可把 Correctness/Test 与 Availability 标 PASS（须维护者确认）。独立安全审计不在本计划中，Security 只按实际审计范围陈述。
6. **性能与合并**：正式性能采数单独等待 `BLOCKED-BY-AUTH` 解锁与预注册采样；PR #338 在所有适用门禁通过且获维护者**明确合并授权**前始终保持 **Draft / open**。

---

## 7. 生效与回填记录（维护者批准后方可填写）

- **当前状态**：`PROPOSED`（禁止擅自在获批前改为 `APPROVED`）。
- 待维护者批准后另建**新的独立正式 `SHA256SUMS` 文件**记录已批准文件哈希（历史冻结 `SHA256SUMS*` 与开发期 `SHA256SUMS-gate-supplement` 保持只读不改写历史版本），并在此回填批准评论 URL、批准日期与显式生效版本号。
