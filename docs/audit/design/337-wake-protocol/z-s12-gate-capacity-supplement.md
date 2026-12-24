# 独立规范补充提案：Wake Gate CS 白名单与 `waiters` backing 容量所有权（§1.2 补充，RCC 方案）

- **文档状态**：`PROPOSED`
- **本轮合并修订**：r9 一次性合并修订（完整闭环 #337 正文追加独立复核全部 7 项及前序各轮已确认项；Master Registry 与闭环表由已入库 `registry/canonical_registry.json` 经 `render_registry.py` 渲染并可离线复现校验）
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
  - `cap_candidate_created: AtomicUsize`（**candidate `Vec` 栈值对象构造次数**：OLD 与 NEW 都紧贴实际执行 `Vec::new()` 构造 candidate 的那行之后 `fetch_add(1, Relaxed)`——即 OLD 在 loop 体内每次迭代构造处计数，NEW 在 loop 外唯一一次构造处计数；这样 OLD 计出 `PhaseB调用数 + stale重试次数`、NEW 计出 `PhaseB调用数`，二者差值恰好是 stale 驱动的候选值对象重建次数。**注意 `Vec::new()` 本身零堆分配**，它是「候选对象重建计数」而非「堆分配次数」，堆分配/释放账另由 `cap_reserve_calls`/`Δcapacity` 与 `cap_drop_probe_ok` 给出（见 §3.0.2））；
  - `cap_reserve_calls: AtomicUsize`（仅在 `candidate.capacity() < target` 且实际调用 `try_reserve_outside_gate` 分支内 +1，`Relaxed`）——用于证明保留候选容量足够时不发起多余 reserve；
  - `cap_prep_barrier: OnceLock<Arc<std::sync::Barrier>>`（`OnceLock` 自 Rust 1.70 稳定；装运行时测试注入的 `Barrier`，非声明期固定值）——供多轮确定性锁步竞争测试使用；
  - `h_pre_b4_arrived: AtomicUsize`（`H_PRE_B4` 测试钩子入口、park 之前递增）与 `every_rearm_notify_cnt: AtomicUsize`（放在现码 `scheduler.rs:1198` Every 重臂 `notify_four_sites` 调用点旁的 `#[cfg(test)]` 块内递增，不改 `notify_four_sites` 生产签名）——前者供 W7 hooked setup 精确核验到达钩子的 contender 数，后者供 W5 独立实测第 4 站点重臂通知次数（四站点独立计数对总 `Δg.generation` 对账，不做减法倒推再代回求和的恒等式假对账）。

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

### 3.0 容量单调性与对数饱和基本律（A3/A4/A5 负载设计的共同物理前提）

在讨论任何扩容/争用性能负载之前，先钉死由 §1 第 2/5 款与 §3.2 F1/F2 直接推出的**四条无分配器假设数学定律**。它们解释了为什么「一个实例固定人口在几秒内不断几何扩容/不断 stale」在物理上不成立，也是本轮重构 W4/W6、收窄 W3 的根因：

- **L1（容量只增不减且每次安装严格增长）**：`g.waiters` 永不 shrink；每次成功安装发生在满表（`len == cur_cap`）且 `C_new_actual ≥ required_growth = max(cur_cap+1, 2·cur_cap, 4) > cur_cap` ⇒ **`cur_cap` 在每次安装后严格增大**，两次安装之间 `cur_cap` 保持不变。
- **L2（单实例终身安装次数的对数上界）**：每次安装 `C_k ≥ 2·C_{k-1}`，故 `k` 次安装后容量至少为 `C_0·2^k` ⇒ 一个 `Scheduler` 实例在整个生命周期内的总安装次数满足 **`m ≤ floor(log2(C_m / C_0))`**（`C_0` 为初始实测容量，`C_m` 为终态实测容量）。对于真实 OS worker 规模（例如峰值 `P_waiters ≤ 1024`、初始容量 `C_0 ≥ 4`），单实例全生命周期几何安装次数最多约 **`log2(1024/4) = 8` 次量级**（即使容量到 8192 也只有约 11 次）——**不可能在单个实例的 3 秒计量窗内产生成百上千次持续的几何倍增安装**；达到最终容量后，剩余时间里 `len` 不涨到新 `capacity` 就不会再发生安装。
- **L3（Phase B 进入前提、自然 stale 的满表 refill 前提与精确几何判据）**：
  - LP-1 只在 worker **非 `timer_owner`、非 `backup`**（`:2633–2636`：唯一 worker 在 `timer_owner` 为空时会先自任 owner，故**单 worker 无预置 owner 永远进不了 LP-3 Phase B**）、`slot_of(node).is_none()` 且 `g.waiters.len() == g.waiters.capacity()`（满表）时才选 `LoopAction::PrepareCapacity`（`scheduler.rs:2714–2717`）进入 `prepare_waiter_spare`；B1 若看到 `len < capacity`（已有空槽）立即返回，不进入 reserve。
  - **B4 stale 的精确判定（RCC 代码块 §2.2.2 实测对应）**：B4 先重查 `len < capacity`——若表已有空位直接走 `B4Step::Done` 正常返回（不计 stale）；**只有表仍满（`len_B4 == cur_cap_B4`）且 `T_X < required_growth_B4` 才判 stale**（`T_X` 为该 candidate 的实际 `candidate.capacity()`，`required_growth_B4 = growth_target_checked(len_B4, cur_cap_B4)`）。满表下 `len_B4 = cur_cap_B4`，而 `MIN_WAITER_CAPACITY = 4` 且 `2c ≥ c+1`（`c ≥ 1`），故对一切 `cur_cap_B4 ≥ 4` 有精确恒等 **`required_growth_B4 = 2·cur_cap_B4`** ⇒ **stale 的充要条件为 `len_B4 == cur_cap_B4` 且 `T_X < 2·cur_cap_B4`**。
  - **自然 stale 必伴随容量增长与 refill（不用固定目标假设）**：B1 满表给出 `target_B1 = growth_target_checked(len_B1, C_init) ≥ 2·C_init` 且 B2/B3 后 `T_X = candidate.capacity() ≥ target_B1 ≥ 2·C_init` ⇒ `T_X / 2 ≥ C_init`。若 B4 stale 成立，必有 `cur_cap_B4 > T_X / 2 ≥ C_init`（即 **`cur_cap_B4 ≥ cur_cap_B1 + 1`，严格大于 B1 时的容量**），且在 B1 到 B4 之间**至少有一次其它线程完成的安装**把 `capacity` 推高到了 `cur_cap_B4`，同时该新 backing 在 C 到达 B4 前已被并发 publish **重新填满至满表 `len_B4 == cur_cap_B4`**（单实例 `len` 只有靠新 worker publish 才能增加；LP-3 空闲 worker 在 `len < capacity` 时会自动 publish 填表，因此 `B_ep` 个 burst  contender 离 Phase B 后即自然充当 refill 人口）。
  - **由实测容量表达的充分核验条件**：设首次安装后的实测容量为 `C^{(1)}`、候选实测容量为 `T_X`，则在满表 `len_B4 = C^{(1)}` 时刻，只要 **`T_X < 2·C^{(1)}`** 即几何条件成立（当 `T_X < 4·C_init` 且 `C^{(1)} ≥ 2·C_init` 时自动成立）；文中与测试/manifest 一律记录实测 `T_X`、`C^{(1)}` 与 `cur_cap_B4`，不硬编码假定 `T_X == 2·C_init`。
  - 推论：一旦 `capacity` 大到足以容纳全部并发 idle worker（`len` 不再回到 `== capacity`），实例就不再发生 Phase B 进入、安装或自然 stale。因此 W4 的多轮增长/候选复用压力以「预 spawn 线程池 + 固定时刻 latch 波次 + 多全新实例 epoch」重放增长阶梯，而不是假装单实例可以无限扩容。

- **L4（候选值构造 ≠ 堆分配）**：`Vec::new()` 只在栈上构造三元组，**本身不调用分配器（0 次 heap alloc）**。RCC 消除 stale 抖动在内存/分配器层面的真实因果链是：
  - **栈值层**：`cap_candidate_created` 统计 `Vec` 值构造次数（OLD 每次 stale 后 loop 内重新 `Vec::new()` ⇒ `N_phaseB + N_stale`；RCC loop 外一次 ⇒ `N_phaseB`）；
  - **堆分配侧**：`cap_reserve_calls` 统计实际进入 `try_reserve_outside_gate`（即 `try_reserve_exact`）的次数，结合实测前后 `candidate.capacity()` 差 `Δcapacity` 反映真实向分配器要 backing 的次数（RCC 在 `candidate.capacity() ≥ target` 时不调 reserve）；
  - **堆释放侧**：`cap_drop_probe_ok` 统计锁外 `Vec` 析构释放 backing 的次数（OLD 每次 stale 先 `drop` 旧候选 backing 再重建 ⇒ 每次 stale 产生 **1 次堆 free + 后续 1 次堆 alloc** 的 churn 配对；RCC 跨 stale **不 drop candidate**，stale 分支 **0 次堆 free**，候选保留到安装换出或早退才释放一次）。**因此 RCC 内存/分配器收益主张必须以 `cap_drop_probe_ok`（释放次数）与 `cap_reserve_calls`/`Δcapacity`（分配次数与实际容量）的配对数据为依据，绝不能拿 `cap_candidate_created`（栈值构造次数）冒充堆分配次数。**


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

### 3.3 扩容、通知与 stop/close 尾延迟预注册计划（`FROZEN-PENDING / BLOCKED-BY-AUTH`，本轮零采数）

> 对齐裁决稿 §6、`z-canonical.md` §9.5 与 08:59 合并复核（`issuecomment-7986395274`）A1–A5、B1–B3、C1–C4。本节所有负载参数均为**先验冻结的具体 Profile**（不再用容易实现歧义的开区间组合），统计纪律原样继承冻结 §9.5（`MDE_log = ln(1.05) ≈ 0.04879`、`≥12` 有效配对 block、`INCONCLUSIVE` 处置、`>15%` 回退规则、`G-R52-3` pilot、G-R52-5/C-14 `SystemClock` + 真实 OS worker）。**正式性能采数保持 `BLOCKED-BY-AUTH`，零正式性能读数；基准 harness 未实现、未验收。**

#### 3.3.1 OLD↔NEW 同口径协议、线程核算、事件高水位与机器可读 manifest 作废规则

- **OLD / NEW 与对称测试面**：
  - **OLD** = `std-ext/src/scheduler.rs` 基线 `3400817`（pre-RCC：loop 内 `Vec::new()`、stale 即 `drop` 重建、`saturating_mul`、B4 仅查 `>= len+1`）；manifest 写全 OLD commit SHA 与 `scheduler.rs` blob SHA256。
  - **NEW** = 同基线只叠加**获批后**的 §2.2 RCC 与获批 C1/C2 生产补丁；manifest 写全 NEW commit SHA 与 blob SHA256（未获批实现前不存在 NEW，禁止拿 OLD 冒充 NEW）。
  - **对称测试构建**：OLD 工作树在测试构建时叠加与 NEW **完全相同的 `#[cfg(test)]` 驱动模块与 `ZTestInfra` 探针字段定义**（但 OLD 生产控制流原样保留；`cap_candidate_created` 按 §2.3 对齐在各自实际 `Vec::new()` 后打点）。正式 runner 形态为 `scheduler.rs` 测试模块内 `#[test] #[ignore]` 函数 `z_prereg_old_new_bench`，用 **`cargo +1.96.0 test -p udf-std-ext --release --locked --lib z_prereg_old_new_bench -- --ignored --exact --nocapture`** 驱动。`udf-std-ext` 默认特性空、分配器为现码 `#[cfg(test)] #[global_allocator]` 转发的 `std::alloc::System`（两侧一致）。机器、CPU、电源、亲和性、`RUSTFLAGS`、`rustc -vV`、`Cargo.lock` 哈希全部入 manifest。
- **进程隔离与配对顺序**：外层脚本为每个配对 block **新起干净测试二进制子进程**（OLD/NEW 不在同进程混跑，避免 RSS 高水位与堆碎片串扰）。每对 block 按预注册种子决定 AB/BA 顺序相邻执行并共享时间段。每个性能层先跑 `WARMUP_BLOCKS = 5` 个未计量配对 block（兼做 `G-R52-3` pilot：`2` 个 pilot block 的 `log-ratio` MAD 须 `≤ MDE_log/2`，不达标说明机器/负载未稳，修好前不进正式采数）。block 内先完成各层规定的未计量 warm-up（写入 manifest），再进入计量窗；测量数据只写**预分配固定容量缓冲**，测量结束后统一计算分位数并序列化原始样本到 JSONL，每对结束立即原子落盘（`.tmp` → rename）。
- **计时窗外钩子纪律**：凡标注「计时窗内无阻塞钩子」的负载，进入计量 `t0` 前必须断言 `cap_prep_barrier.get().is_none()`、`cap_prep_once == false`、所有 `SettleGate` 相位 dock 处于 `!armed` 且 `pre_lp1_dock`/`exit_dock` 撤防；允许在 `t0` 前用一次性起跑闩锁对齐线程，但该闩锁必须在 `t0` 前已释放或于 `t0` 瞬间一次性放行且此后不再锁存任何 worker（W4/W6B/W7b 按各 Profile 规定执行）。
- **四类 OS 线程量的精确定义（取代旧 `T_total`）**：
  - `W_threads`：**调度器 OS worker 线程数**（全部由真实 `spawn_worker()` 创建；不含外部 producer、不含主控 harness 线程）；性能样本严禁放入无 OS 线程的 fixture 节点冒充 `P_waiters`；
  - `P_prod`：**外部 producer OS 线程数**（在计量窗内执行 register/cancel 等外部驱动操作的独立 OS 线程）；
  - `H_harness`：**benchmark 主控/控制 OS 线程数**（主测试驱动线程计 `1`，若另设波次/epoch 控制线程则显式枚举其数量与职责；未显式列出的辅助线程数 `T_other_explicit` 记 0）；
  - **`T_load = W_threads + P_prod`**（负载直接产生线程）；
  - **`T_process_os = T_load + H_harness + T_other_explicit`**（**进程线程期望构成的记账表达式**，不含分配器/OS 内部未显式枚举的辅助线程时只是期望构成，**不冒充 OS 历史峰值**）。
- **事件驱动存活计数与 worker 高水位（保留 `hwm_live_unjoined` 原义，仅限 scheduler worker）**：harness 维护 `#[cfg(test)]` 无锁原子计数 `h_spawned_ok`（每次 `spawn_worker()`/`try_spawn_worker()` 返回 `Ok` 后原子 `+1`）与 `h_joined_ok`（每次对应 `JoinHandle::join()` 返回后原子 `+1`），定义 **`live_unjoined = h_spawned_ok − h_joined_ok`**（从 spawn 成功到 join 返回计为「存活未回收」，是对 scheduler 存活 worker OS 线程数的**保守上界**——已退出但尚未 join 的线程仍被多计入，只可能高估不会低估存活线程数；全部 join 后精确归零）；每次递增后用 `fetch_max`（`AtomicUsize::fetch_max`，Rust 1.45 稳定，兼容 MSRV 1.87）更新高水位 **`hwm_live_unjoined`**。取代每秒 1 次轮询。
- **producer 与 harness 辅助线程同样按事件计数（Item 5）**：对非 worker 的外部 producer 线程维护独立事件计数 `p_spawned_ok` / `p_joined` 及其 `fetch_max` 高水位 **`hwm_live_unjoined_prod`**（`live_prod_unjoined = p_spawned_ok − p_joined` 的峰值）；对显式创建的 harness 辅助 OS 线程维护 `hp_spawned_ok` / `hp_joined` 与 **`hwm_live_unjoined_harness`**（主控主测试线程本身不在这两组里，固定计 **`N_main_thread = 1`**）；任何未单独归类但显式创建的外部线程必须计入 `T_other_explicit` 的对应峰值上界 `T_other_explicit_bound`（无则 0）。
- **进程线程量的两个严格分开字段（禁止把快照最大值称为 HWM）**：
  - **`T_process_bound_event_counted`（事件计数保守进程上界，主判据）**：`= N_main_thread(=1) + hwm_live_unjoined + hwm_live_unjoined_prod + hwm_live_unjoined_harness + T_other_explicit_bound`。由于每一类都是「从创建成功到 join 完成」的存活未回收峰值（或显式上界），任何时刻真实存活 OS 线程数 ≤ 该和，故它是**可证明的保守上界**（已退出未 join 只导致保守高估）；块结束全部 join 后未回收残留必须为 0。
  - **`T_process_os_snapshot_max`（瞬时快照最大值，仅诊断参考）**：在同步检查点（`t0` 前、块结束 join 前、teardown 后）读取瞬时 OS 线程数（Windows Toolhelp 快照计数 / Linux `/proc/self/status` `Threads` / macOS `task_threads` 计数）并取各次读数最大值。这些接口只返回**调用瞬间的快照**、不提供 OS 历史高水位，可能漏掉两次检查点之间短暂存活的非 worker/运行时线程——故**只命名为 `snapshot_max`（快照最大值），绝不称为 OS HWM，也不作为硬上界判据**；若 `T_process_os_snapshot_max > T_process_bound_event_counted` 差值超过 manifest 显式声明的 `T_other_explicit_bound`（提示存在未枚举的运行时/分配器辅助线程），如实记入 manifest 告警字段，不篡改事件计数上界定义。

- **Worker / Owner / Backup 生命周期结局（每 block 必落盘）**：`h_spawned_ok`、`h_joined_ok`、未 join 残留数、`l3_enter_cnt` 增量（非注入层必须 0）、`panic_count()` 增量（必须 0）、`closed_g`、`check_gate_invariants()` 终值（必须 `true`）、`timer_owner`/`backup` 与角色分布。Gate CS 分配探针（`GATE_CS_LOAD_*_BY_TAG`，注意其 `:1728`/`!in_gate` 只统计 Gate CS 内分配）与 `cap_drop_probe_fail` 全程监控锁内零分配/零释放红线。

**统一预注册资源硬上界合同（W6B/W3 强制，W4 同表登记）与部分 spawn 失败确定性清理**（回应 R10 资源预算复核）：

- **runner class 与冻结原则**：预注册 runner class 为 `runner_class ∈ { "ubuntu-latest", "windows-latest" }`（macOS GitHub-hosted 按维护者豁免不运行，统一记 `WAIVED_NOT_RUN_RESOURCE_LIMITATION`，不设采数预算、不重试）。每个 profile 在同一 `runner_class` 上 **OLD/NEW 使用完全相同的冻结预算对象 `budgets`**；预算在 **pre-freeze pilot 开始前冻结**，写入 manifest 的 `budgets` 字段与预注册附录，**看见任一臂的实测容量或线程结果后绝不放宽**。默认同一下表数值同时冻结用于 `ubuntu-latest` 与 `windows-latest`；若某 runner class 在 pre-freeze pilot 阶段因 OS 线程上限无法承载下表，必须在**正式采数开始前**仅针对该 runner class 重新 pilot 冻结一组更小预算并绑定新的 `profile_id`（此后该 `profile_id` 在该 runner class 内两臂仍旧严格相等）。
- **符号口径对齐**：公式 `T_process_bound_event_counted = 1（主控 N_main_thread） + hwm_live_unjoined（worker） + hwm_live_unjoined_prod（producer） + hwm_live_unjoined_harness（主控之外的 harness 辅助线程） + T_other_explicit_bound`。各 Profile 文中的 `H_harness = 1` 指**唯一的主控 harness 线程本身**（已含在公式的 `1` 内），因此下表 `H_aux_max = hwm_live_unjoined_harness` 上限取 `0`；`T_other_explicit_bound` 除显式列明项外均为 `0`。事件高水位 `hwm_live_unjoined`（以及 prod/harness 对应高水位）在每次成功 spawn 后按存活未 join 数做 `fetch_max` 更新，是运行期线程预算的**事件实测投影锚**。
- **冻结硬上界表（预注册常量，非事后阈值）**：

| Profile / 冻结档位 | `W_threads_max`（实例 OS worker 上限） | `P_prod_max` | `H_aux_max` | `T_process_bound_max`（`= 1 + W_threads_max + P_prod_max + H_aux_max`） | `C_STAGE_MAX` / `C_init_max` / `C_cap_max`（实测容量上限） |
|---|---|---|---|---|---|
| `W6B_cap6`（`J_plan=6`，7 个容量水平 `C_0..C_6`） | `1025` | `0` | `0` | `1026` | **逐阶段向量 `C_STAGE_MAX = [8, 32, 64, 128, 256, 512, 1024]`**（索引 `j=0..6`，即 `C_j_actual ≤ C_STAGE_MAX[j]`）；全局兜底 `C_cap_max = 1024` |
| `W4P_std`（`N_pool=448`） | `449`（`= N_pool + 1`） | `8` | `0` | `458` | 阶段 stale 资格另受 `C^{(k)} ≤ 432` 人口预算约束；运行容量兜底 `C_cap_max = 1792` |
| `W4P_wide`（`N_pool=896`） | `897`（`= N_pool + 1`） | `16` | `0` | `914` | 阶段 stale 资格另受 `C^{(k)} ≤ 864` 人口预算约束；运行容量兜底 `C_cap_max = 3584` |
| W3 `(4,8)`（`P_prod=4`） | `17` | `4` | `0` | `22` | `C_init_max = 8`；运行期 `C_cap_max = 112` |
| W3 `(8,8)`（`P_prod=4`） | `25` | `4` | `0` | `30` | `C_init_max = 16`；运行期 `C_cap_max = 128` |
| W3 `(16,16)`（`P_prod=4`） | `49` | `4` | `0` | `54` | `C_init_max = 32`；运行期 `C_cap_max = 192` |
| W3 `(64,32)`（`P_prod=4`） | `161` | `4` | `0` | `166` | `C_init_max = 128`；运行期 `C_cap_max = 448` |
| W3 `(256,64)`（`P_prod=4`） | `577` | `4` | `0` | `582` | `C_init_max = 512`；运行期 `C_cap_max = 1344` |
| W3 `(1024,64)`（`P_prod=4`） | `2113` | `4` | `0` | `2118` | `C_init_max = 2048`；运行期 `C_cap_max = 4416` |
| W3 `(1024,1024)`（`P_prod=4`） | `3073` | `4` | `0` | `3078` | `C_init_max = 2048`；运行期 `C_cap_max = 8256` |

- **W3 容量上限生成公式与预 spawn 前投影检查时点（全部在 `t0` 前未计时 setup 执行）**：W3 每档 `(N,B)` 的上界按闭式冻结：`C_init_max = 2·N`、`W_threads_max = C_init_max + 1 + B`、`T_process_bound_max = 1 + W_threads_max + 4`、`C_cap_max = 4·N + 4·B + 64`（上表即由该闭式精确算出，无手填约数）。因为 W3 的全部 worker 均在 setup 预 spawn、计量窗内**零 spawn**，所以：
  1. **setup 初始建满表每批（≤8 个）spawn/放行前**：在 Gate 锁内读当前 `capacity` 与 `len`，核验 `capacity ≤ C_init_max`、本批后累计非 owner spawn 数 `+1（owner） ≤ W_threads_max`、投影 `T_process_bound_event_counted ≤ T_process_bound_max`；任一不满足**立即停止继续 spawn**，调用下方统一清理协议（此时无任何计时样本，不产生 `FAIL_CORRECTNESS`，判 `PROFILE_INVALID_RESOURCE_BUDGET` / `INCONCLUSIVE_RESOURCE_LIMIT`）。首个满表实测 `C_init` 还须落在有效区间 `[N, C_init_max]`，超出即同规则预算中止，绝不硬顶 `try_reserve_exact` 超配。
  2. **`t0` 起跑对齐闸核验**：核对实测 `W_threads = C_init_actual + 1 + B ≤ W_threads_max`（与配对臂 `C_init_actual` 相等配对），不满足不进入计量窗。计量窗内 `W_threads` 恒定不变（预 spawn 的 `B` 个 latch contender 一次性全部放行、零新 spawn、零 retire），因此计量期间**无需也不允许为预算在 Gate 上做额外轮询**以免扰动延迟。
  3. **`t1` 计量结束后核对运行期容量上界**：读取安装完成探针已维护的实测最大安装容量字段（不在计时窗内轮询 Gate），核验 `C_peak_actual ≤ C_cap_max`；若超上限，该块按 `INCONCLUSIVE_RESOURCE_LIMIT` / `PROFILE_INVALID_RESOURCE_BUDGET` 排除出 CI（不当作正确性失败，也不当有效性能样本）。
- **统一部分 spawn 失败确定性清理协议（任何 setup/spawn 阶段发生预算超限、`spawn` 返回 `Err` 或提前中止时严格按以下 6 步顺序执行）**：
  1. **原子中止旗标 + 立即停止一切新 spawn**：`abort_setup.store(true, Ordering::Release)`；所有 spawn 循环每次迭代前先检查该旗标并立即 break；外部 producer 循环每次迭代检查旗标且一旦 `try_after`/`try_every` 返回 `Err`（closed 等）立即 break，杜绝边清理边投递。
  2. **幂等释放全部测试闸/闩锁（防死锁第一优先，先于 close）**：对所有 `pre-loop start latch`、W3 起跑闩锁以及任何测试用 `SettleGate`/`cap_prep` 钩子执行其自身的释放接口（`release()`/`notify_all()`，全部幂等执行一遍，不论是否已释放）。注意 `Condvar` 不被 `thread::unpark` 唤醒，必须调用测试闸自身的释放方法，保证**没有任何线程因卡在测试钩子而无法退出**。
  3. **全局 `sched.close()` 使调度器静止**：若 Scheduler 已创建，调用一次 `sched.close()`（幂等：置 `closed_g = true`、唤醒/放行 Gate 等待者、阻止 worker 继续进入 Phase B 安装与 park）。若失败发生在 `Scheduler` 构造完成前，跳过此步。
  4. **先回收外部 producer 与 harness 辅助线程（先停生产者，再收消费者）**：对 `producer_handles` 与 `harness_handles` 中保存的全部原始 `JoinHandle` 逐个调用 `join()`；遇到 `Err(payload)` **绝不 panic 中断清理循环**，而是把 payload 类型记入 `cleanup_join_errors` 向量并继续 join 完剩余所有句柄。
  5. **再回收全部已 spawn scheduler worker（包装壳与原始 `JoinHandle` 正确分离、不提前析构节点）**：对每个 `mut wh` 在 `Vec<WorkerHandle>` 中执行 `let raw = wh.thread.take(); drop(wh);` —— 因第 3 步 `sched.close()` 已完成，`closed_g` 已为 `true`，drop 壳触发的 P4′ 单 worker stop 为幂等安全空操作；若个别 worker 在 setup 中以未包装原始 `JoinHandle` 形式登记，则直接使用该原始句柄。随后对每个 `raw` 调用 `raw.join()`：**对应 worker 的 `Arc<WorkerNode>` 强引用持有到该 `join()` 返回之后才 drop**（防止 join 前提前释放节点 `TaskCell`/强引用改变退出时序），`join()` 返回 `Err` 同样只记入 `cleanup_join_errors` 而**继续把剩余全部 worker join 完**。
  6. **零残留机器核验、落盘与外层子进程强制隔离**：清理结束时核验事件账本 `spawned_ok == join_returned`（每一次成功 spawn 计 1 次 `spawned_ok`，每一次 `join()` **返回——不论 `Ok` 或 `Err`**——计 1 次 `join_returned`）即 **`outstanding_unjoined == 0`**，且 `live_unjoined == 0`、producer/harness 未 join 数均为 `0`；清理后再读一次 `T_process_bound_event_counted` 确认已回落至基线主控（`1`，加显式声明的常驻线程）并把 `outstanding_unjoined_after_cleanup`、`cleanup_join_errors_count` 与清理前后快照最大值写入 manifest。若清理本身超时或残留非零（外层 harness 对整个子进程的 `setup + cleanup` 设硬墙钟上限 **30s**，超时由外层脚本强制终止整个子进程并记 **`FAIL_CORRECTNESS` / `SETUP_CLEANUP_TIMEOUT`**——清理失效属生命周期红线而非资源 inconclusive），或在正常清理完成后按上条归类为 **`PROFILE_INVALID_RESOURCE_BUDGET` / `INCONCLUSIVE_RESOURCE_LIMIT`**。凡进入过部分 spawn 失败清理的子进程，外层脚本在其返回后**无条件销毁该子进程、绝不复用于后续 block**；任何补采/后续 block 一律另起全新干净子进程 ⇒ **从 OS 进程边界物理保证零跨 block 线程污染**。

**机器可读 manifest 字段与块作废规则（C2 硬门）**：

每个 block 的 manifest JSON 固定包含：`schema_version`、`stratum_id`、`profile_id`（含 pilot 冻结的 `C_init` 后缀等最终冻结参数标识）、`side`（`old`/`new`）、`runner_class`（`ubuntu-latest`/`windows-latest`）、`runner_image`（CI 环境 `ImageOS`/`ImageVersion`）、`budgets`（该 runner class 冻结的 `W_threads_max`/`P_prod_max`/`H_aux_max`/`T_process_bound_max`/`C_STAGE_MAX` 或 `C_init_max`/`C_cap_max` 完整对象）、`pair_index`、`block_index`、`ab_ba_order`、`seed`、`rustc_vv`、`cargo_lock_sha256`、`commit_sha`、`scheduler_blob_sha256`、`params`（完整冻结 Profile 参数对象）、`setup`（初始实测 `len`/`capacity` 即 `P_waiters_init`/`C_init_measured`、实测 `W_threads`/`P_waiters`/`P_prod`/`H_harness`、对齐计数、setup 耗时、失败原因列表）、`counters`（`cap_candidate_created`、`cap_reserve_calls`、`cap_drop_probe_ok`、`cap_drop_probe_fail`、`cap_retry_insufficient`、`cap_installs`、`cap_prepared_outside`、`phase_b_entry_cnt_delta`、`rebuild_scans_delta`、`gen_delta`、W5 的 `N1..N4`、实测 `hwm_live_unjoined`、`hwm_live_unjoined_prod`、`hwm_live_unjoined_harness`、`T_process_bound_event_counted`、`T_process_os_snapshot_max`（诊断快照最大值，另字段 `snapshot_unexplained_threads_delta`）、`C_peak_actual`、Peak RSS 及单位、CPU 时间）、W7 专用的 `S_pre` 前后状态向量对象与 `target_role_assertions`、W6B 的 `capacity_vector_C0_to_Cm`/`install_old_len_list`/`m_actual`/`J_plan`、W4 专用的 `stage_ledger`（逐阶段 `stage_k`/`C_stage`/`R_released_at_stage`/`pool_budget_ok`）与 `stale_event_ledger`（逐事件 `event_id`/`epoch_idx`/`stage_k`/`N_pool`/`C_stage`/`len`/`capacity`/`phase_b_contenders`/`refill_workers`/`R_released`/`budget_ok`）及块汇总 `stale_eligible_sum`/`excluded_stale_pool_budget`、`profile_budget_status`（`WITHIN_BUDGET`/`PROFILE_INVALID_RESOURCE_BUDGET`）、`resource_reason`、部分 spawn 清理字段 `outstanding_unjoined_after_cleanup`/`cleanup_join_errors_count`、样本统计（`raw_sample_count`、`valid_sample_count`、`setup_invalid_count`）、`verdict_class`（机器可读分类枚举：`PASS` / `FAIL_CORRECTNESS` / `FAIL` / `INVALID_WORKLOAD` / `INCONCLUSIVE_NO_EVENT` / `INCONCLUSIVE_RESOURCE_LIMIT` / `INCONCLUSIVE`）与 `invalid_reasons` 数组（精确枚举值）。旧「进程 OS 线程 HWM 观测值」字段名已废弃并从 schema 移除（仅历史对照见 §4.6.3 取代表）。

报告解析器在把任何 block 纳入配对 CI 之前**强制机器检查以下规则（不可人工豁免）**：

1. **正确性/硬红线优先（绝不许用「负载无效」掩盖缺陷）**：若出现 Gate CS `Δalloc`/`Δdealloc` 非零、`cap_drop_probe_fail > 0`、非注入负载 `l3_enter_cnt` 或 `panic_count()` 增量非零、`check_gate_invariants()` 为 `false`、预期线程未在失败保护预算内 join 返回、或任何硬断言破裂 ⇒ block 直接判 **`FAIL_CORRECTNESS`**（记为正确性失败证据，**不得**归类为 `INVALID_WORKLOAD` 重抽洗掉）。`W6B` 的 `M_total < C_m` 整数摊销违例与 `W5` 代数总账不符（由实现 bug 导致时）同样按正确性失败处理。
2. **负载/事件前置未满足（无正确性红线时）**：若 block 未达所属 Profile 的事件地板 / 配额 / 初始状态相等条件（如 W4 stale/install 地板未达、W5 某站点配额未达、W1 稳态出现安装、W6A 留存窗出现安装、配对两侧初始 `capacity0` 不等）⇒ 判 **`INVALID_WORKLOAD`**（标签 `NO-EVENT`），**排除出 CI 与非劣计算**，原始数据与作废原因完整落盘。
3. **资源预算与 OS 线程资源上限规则（独立分类：既不洗成 PASS，也绝不误判为 RCC correctness failure）**：
   - **(a) 预注册预算上限被突破（`profile_budget_status = PROFILE_INVALID_RESOURCE_BUDGET`）**：实测容量（`C_STAGE_MAX`/`C_init_max`/`C_cap_max`）或 spawn 前投影线程/进程上界（`W_threads_max`/`T_process_bound_max`）超出冻结预算 ⇒ **在继续 spawn 前立即中止**并执行上述 6 步确定性清理。清理完成且未触发规则 1 红线时，该块 `verdict_class = INCONCLUSIVE_RESOURCE_LIMIT` 且 `profile_budget_status = PROFILE_INVALID_RESOURCE_BUDGET` ⇒ **该 `profile_id` 整体判 `INCONCLUSIVE_RESOURCE_LIMIT` 作废：不占也不允许借用规则 2/4 的 25% `INVALID_WORKLOAD` 补采额度洗白，绝不进入配对 CI 与非劣/提升计算**。若确需更大容量/线程规模，必须在正式采数前修改负载参数/预算或增大 `N_pool`、分配**全新 `profile_id`** 重新预注册与 pilot（OLD/NEW 仍旧同一冻结预算）。`t1` 后才发现的 W3 `C_peak_actual > C_cap_max` 同样判 `INCONCLUSIVE_RESOURCE_LIMIT` / `PROFILE_INVALID_RESOURCE_BUDGET` 排除出 CI。
   - **(b) 预算未超限但 OS `spawn` 中途返回 `Err`（`OS_SPAWN_ERR`）**：立即停止后续 spawn 并完成 6 步确定性清理，确认 `outstanding_unjoined_after_cleanup == 0` 后，该块 `verdict_class = INCONCLUSIVE_RESOURCE_LIMIT`、`profile_budget_status = WITHIN_BUDGET`、`resource_reason = "OS_SPAWN_ERR"` ⇒ **明确不判为 RCC `FAIL_CORRECTNESS`**（属 OS 线程资源限制，非容量算法缺陷），排除出 CI 与非劣计算。允许按相同 `profile_id`、相同预算在**全新子进程**中成对补采替换，但此类替换尝试占比**单独收紧上限为 `≤ 10%`**（不得与 `INVALID_WORKLOAD` 的 25% 额度叠加放大），超过 `10%` 或有效配对 `< 12` 时整层判 **`INCONCLUSIVE_RESOURCE_LIMIT`**。
   - 注意顺序：若清理过程本身失败（超时、`outstanding_unjoined_after_cleanup > 0` 或清理后触发红线 1 条件），**优先按规则 1 判 `FAIL_CORRECTNESS`**，资源分类不得覆盖生命周期红线。

4. **补采与作废上限（仅适用规则 2 `INVALID_WORKLOAD`）（防挑选好看样本）**：每个预定 `pair_index` 只允许按**完全相同的预注册 Profile 参数**成对替换作废块，**单 pair 最多 3 次替换尝试**（即最多采 4 次取首个有效对），全程记录每次尝试 manifest。若某层 `INVALID_WORKLOAD` 块占全部尝试块比例 **> 25%**，或经补采后有效配对数 **< 12**，则该层/Profile 最终裁决一律为 **`INCONCLUSIVE_NO_EVENT`**（保持阻塞，**绝不标 PASS，也绝不许用来宣称 RCC 性能收益或内存收益**）。
5. **禁止看数据调参**：采数开始后绝不允许修改 `N`/`B`/`B_ep`/配额/地板/样本量或资源预算上限来「凑出效果」；任何参数修改都必须换**新的 `profile_id`** 并重新走采数前预注册审批，旧参数数据独立归档、绝不混入同一 CI 池。

#### 3.3.2 各负载层冻结 Profile 详细规格（与 §4.6.2 总登记表一一对应）

##### W1 `hot_uncontended_no_growth`（无竞争/不扩容热路径非劣门）
- 冻结 Profile：`W1_P1`（`W_threads=1, P_prod=1, H_harness=1`）、`W1_P2`（`W_threads=4, P_prod=8, H_harness=1`）。预热阶段把 `g.waiters` 实际容量 warm 到 ≥64 后进入计量；闭环 `try_after(60s)` → 立即 `cancel()`（P_prod 个 producer 各自闭环循环）。
- 计量与有效性：每 Profile ≥12（目标 30）配对 block，每块 warm-up 2s + 计量 3s，吞吐与 register/cancel 延迟 p50/p95/p99（附 p99.9 与 max 观测极值）。有效 block 必须满足计量窗内 **`cap_installs` 增量 == 0**（证明确实未触满表扩容，符合层定义），否则记 `INVALID_WORKLOAD`。

##### W2 `low_worker_count`（单/低 worker 非劣门）
- 冻结 `(W_threads, P_prod)` 组合显式枚举四档：`W2_a=(1,2)`、`W2_b=(1,8)`、`W2_c=(2,8)`、`W2_d=(4,8)`（`H_harness=1`；W_threads 含 1 个表外 owner）。producer 闭环 `try_after`（`delay ∈ {1ms, 10ms}` 两子档显式分开报）到期执行固定空操作+原子计数回调；SystemClock。
- 每 `(W,P,delay)` 档 ≥12（目标 30）配对 block；每 block 固定每 producer 完成 `Q_ops = 50,000` 次闭环周期（保证 OLD/NEW 工作量严格相等，`t1−t0` 计量这段固定配额的完成墙钟得吞吐）。报告吞吐、deadline overshoot p50/p95/p99/max、`register-to-park` 与 M-R52-2 unpark 放大率。

##### W3 `many_workers_sync_growth`（同步几何扩容与 Gate hold 证据——**不宣称 stale 证据**）
- 冻结 `(N, B)` 对显式为：`(4,8)`、`(8,8)`、`(16,16)`、`(64,32)`、`(256,64)`、`(1024,64)`，外加超资源压力子档 `(1024,1024)`（须先过真实总线程 pilot）。`P_prod=4` 外部通知 producer，`H_harness=1`。
- **线程与初始表核算（全真实 OS worker、零 fixture 节点）**：setup 时顺序 spawn 真实 worker 并等其落槽/自任角色稳定（`slot_of` 或 `timer_owner` 可确认），循环直到首次形成满表稳态 `g.waiters.len() == g.waiters.capacity()` 且实测满表容量 `C_init_actual = g.waiters.capacity()` 落入预注册有效区间 **`[N, C_init_max]`（`C_init_max = 2·N`）**（满表时表内非 owner waiter 数 `N_actual` 就等于 `C_init_actual`，不存在「`capacity` 是 `C_init` 而表内只有 `N`」的未填满落差）；此时非 owner 累计 spawn 数 == `C_init_actual`，稳态初始 worker 数 **= `C_init_actual + 1`**（1 个表外 owner + `C_init_actual` 个表内非 owner waiter）。随后再预 spawn `B` 个额外表外 contender worker（在起跑闩锁等待）并起 `P_prod = 4` 外部 producer；**全部 spawn 都在 `t0` 前 setup 完成，计量窗内零 spawn 零 worker 退出 ⇒ 起跑后 `W_threads` 恒定等于 `W_threads_actual = C_init_actual + 1 + B`**（如 `N=1024, B=64` 名义 `C_init≈1024` 时约 `1089`，精确值以实测 `C_init_actual` 为准），`T_load = W_threads_actual + 4`，且 `W_threads_actual ≤ W_threads_max = 2·N + 1 + B`。配对 OLD/NEW 要求实测 `C_init_actual` 逐值相等。
- **预注册资源硬上界与部分 spawn 失败合同（W3 专属冻结值，全部检查在计时窗之外完成）**：每档 `(N,B)` 在 `ubuntu-latest` 与 `windows-latest` 上冻结相同的 `budgets`（OLD/NEW 严格相等、采数前冻结）：`C_init_max = 2·N`（上列各档依次为 `8 / 16 / 32 / 128 / 512 / 2048 / 2048`），`W_threads_max = 2·N + 1 + B`（依次为 `17 / 25 / 49 / 161 / 577 / 2113 / 3073`），`P_prod_max = 4`、`H_aux_max = 0` ⇒ `T_process_bound_max = 1 + W_threads_max + 4`（依次为 `22 / 30 / 54 / 166 / 582 / 2118 / 3078`），运行期容量上限 `C_cap_max = 4·N + 4·B + 64`（依次为 `112 / 128 / 192 / 448 / 1344 / 4416 / 8256`）。执行规则完全按 §3.3.1 统一合同：setup 建满表每批前与预 spawn `B` 个 latch contender 前逐批核验 `capacity ≤ C_init_max` 与投影 `W_threads`/`T_process_bound_event_counted` 不超上限；`(1024,1024)` 超资源压力子档同样受此硬上界约束（其 `W_threads` 被钉死在实测 `C_init_actual + 1025`、上限 `3073`，绝不会因分配器超配滚雪球）；任一触顶或 OS `spawn` `Err` 立即停止后续 spawn 并执行 §3.3.1 的 6 步确定性清理，按 §3.3.1 规则 3 判 `PROFILE_INVALID_RESOURCE_BUDGET` 或 `INCONCLUSIVE_RESOURCE_LIMIT`（预算超限作废整个 `profile_id`；预算内 OS `spawn` `Err` 清理完成后单独 `≤10%` 替换上限，绝不判为 RCC correctness failure）。`t1` 后核对 `C_peak_actual ≤ C_cap_max`；所有作废/资源中止子进程由外层脚本立即销毁、补采一律另起全新子进程。
- **主张范围收窄（A5）**：W3 验证的是**同步扩容安装、`append` 在 Gate CS 内搬移 `old_len` 个指针的临界区 hold/wait 成本、安装容量与线程生命周期账**。特别写明对 `(1024, 1024)`：首次安装把容量从约 1024 翻倍到约 2048 腾出约 1024 个 spare 槽，而其余 `N−1 = 1023` 个 contender **不足以把所有新 spare 槽填满**（且先到者会陆续入表），因此**该档不保证发生 stale B4**。W3 全层报告实测 `cap_retry_insufficient` 与 `cap_installs` 仅作描述性计数，**不设 stale 地板、不用 W3 支撑任何 stale 争用收益主张**；主非劣指标为安装 Gate hold/wait p99 与寄存/取消尾延迟 p99。

##### W4 `multi_epoch_growth_stale_contention`（W4-free 多全新实例 epoch；实测 `C_init` pilot 冻结 + 人口/几何可行性条件）

**设计原则**：W4 仍是自然竞争基准（W4-free）——释放进 `worker_loop` 后的 LP-1/LP-3/Phase B 全程零阻塞测试钩子（`cap_prep_barrier=None`、所有 `SettleGate` 撤防、`cap_prep_once=false`）。唯一的线程起跑同步是 **worker_loop 首语句的 pre-loop start latch**（`#[cfg(test)]` 一次性闸，仅在线程进入 LP-1 角色分派**之前**等待一次放行令牌；释放后该线程永不再碰 latch）——它不是 Phase B 内钩子，作用是把 setup 期预 spawn 的多余 OS worker 按**预注册时刻表**放进调度器，保证**计量窗内零 `spawn`、零 `join`**。

**A. 两套显式初态与线程 Profile（全部参数冻结；`C_init` 精确整数值在正式采数冻结前由 pilot 回填冻结）**：

| 字段 | `W4P_std`（主档） | `W4P_wide`（宽 burst 档） |
|---|---|---|
| 初始目标容量类 `C_target` | `64` | `128` |
| **初始满表实测容量 `C_init`** | pre-freeze pilot 在参考实现构建下测出的可达安装容量整数，冻结后写入预注册附录与 `profile_id` 后缀 `C<C_init>_NP<N_pool>`（同时编码冻结初始容量与固定预 spawn 池）；有效区间 **`[32, 128]`** | pilot 实测冻结整数；有效区间 **`[64, 256]`** |
| `P_waiters_init`（`t0` 表内 `len`） | `== C_init`（全部真实 OS worker 在表，无 fixture；Gate 锁内核验 `g.waiters.len() == g.waiters.capacity() == C_init` 且 `==` 已放置非 owner 线程数，零在途隐藏 contender） | `== C_init`（同左） |
| 非 owner worker 预 spawn 池 `N_pool` | `448` 个真实 OS 非 owner worker（其中 `C_init` 个在初表内，`N_pool − C_init ≥ 320` 个在 pre-loop latch 等待释放） | `896` 个真实 OS 非 owner worker（`N_pool − C_init ≥ 640` 个在 latch 等待） |
| owner 数与位置 | 固定 `1` 个在表外 `timer_owner`（setup 首位启动者，Gate 锁内核 `g.timer_owner.is_some()`、`slot_of(owner)` 为 None、`owner_out_of_table` 不变量成立） | 固定 `1` 个（同左） |
| `W_threads_init` / `W_threads_peak` | 均为 **`N_pool + 1 = 449`**（所有 worker 在线程进入计量窗前已 spawn；epoch 期间无新 spawn 也无 worker 退出 ⇒ 初值 == 峰值 == 449） | 均为 **`N_pool + 1 = 897`** |
| 首波 burst `B_ep` 与波次表 | 首波 `B_ep = B_wave = 16`；`t0` 起每 `50ms` 一波（`τ_r = 50ms×r`，`r = 0..15` 共 **16 波**），每波从 pre-loop latch 定量放行 `16` 个预 spawn worker（总放行 `16×16 = 256` ≤ `N_pool − C_init` 下限 320，保证 latch 池永远够用） | 首波 `B_ep = B_wave = 32`；同样 `τ_r = 50ms×r`（`r=0..15` 共 16 波），每波放行 `B_wave = 32` 个（总放行 `16×32 = 512` ≤ `N_pool − C_init` 下限 640） |
| `P_prod` / `H_harness` / `T_load` | `P_prod = 8`、`H_harness = 1` ⇒ `T_load = 449 + 8 = 457` | `P_prod = 16`、`H_harness = 1` ⇒ `T_load = 897 + 16 = 913` |
| `P_other_explicit` / `T_process_bound_event_counted` | producer 与 harness 全部显式归类，`T_other_explicit_bound = 0`；`T_process_bound_event_counted = 1 + hwm_live_unjoined + hwm_live_unjoined_prod + hwm_live_unjoined_harness`（各量实测落 manifest；`T_process_os_snapshot_max` 仅作快照最大值参考） | 同左规则 |
| epoch 时长 / 每块 epoch 数 | `T_epoch = 1000ms` / 每块 **`E = 20`** 个**各自全新 Scheduler 实例**的 epoch 顺序执行（每 epoch `t0` 前重做初表 setup 与 `C_init` 核对；epoch teardown `close()` + join 全部线程在 `t1` 后、下一 epoch 前完成，不跨 epoch 叠加线程） | `T_epoch = 1000ms` / 每块 `E = 20` 个全新实例 epoch（同左） |

**`C_init` 选择与 OLD/NEW 相等规则（严格对应「pilot 选出后冻结、不假定 `try_reserve_exact` 精确 2 幂」）**：
1. setup 建初表算法：先起 owner 并确认其在表外；随后逐批释放初表 worker（每批 `8` 个）并等其完成 LP-3 publish（Gate 锁内 `g.waiters.len()` 增长至当前 `capacity` 的整数递增序列），每当 Gate 锁内实测 `g.waiters.len() == g.waiters.capacity()`（满表稳态）即记录该实测容量值；继续释放下一批直到当前满表容量 `C` 达到 pilot 选定的目标容量档，然后**停止释放任何新 worker**，核对 `g.waiters.len() == N_nonowner_in_table == capacity`（`N_nonowner_in_table` 为该实例除 owner 外已成功 spawn 的非 owner 线程数，确保没有尚在路上未入表的隐藏 worker）⇒ 满表容量恰为实测 `C_init = g.waiters.capacity()`（`len` 按整数 +1 递增，必精确经过 `C`；不假定 `try_reserve_exact` 返回请求值本身）。若某次 setup 实测满表 `C` 超出冻结目标区间或无法落在 Profile 冻结 `C_init` 值，t0 前判 setup 作废换新实例重做。
2. **pre-freeze pilot 冻结 `C_init`**：在解锁正式采数之前的 pre-freeze pilot（L0/L1 仪器自检阶段，**禁止采集/引用任何正式 OLD/NEW 优劣数据**）用固定 setup 算法测出参考构建的满表 `C_init` 整数，取该实测整数作为 `W4P_std`/`W4P_wide` 的**冻结 `C_init` 值**写入预注册冻结附录（`profile_id` 形如 `..._C<C_init>_NP<N_pool>`），且 pilot 冻结 `C_init` 时必须确认初段安装容量满足 P2 硬不等式（`C^{(1)} ≤ N_pool − B_min` 且有足够 `R_released`），此后正式采数期间不得更改。
3. **正式块配对相等硬门**：正式每个 epoch 的 `t0` 前在 Gate 锁内实测该实例 `C_init` 与 `len`；同一配对块的 OLD 与 NEW 对应 epoch 必须满足 **`C_init_OLD == C_init_NEW == C_init_frozen`**（同时 `W_threads`、`P_prod`、`H_harness` 相等）。该检查发生在任何计时动作之前，不满足的配对在 `t0` 前直接作废重配（计入 `INVALID_WORKLOAD` 25% 上限内），绝不拿不同初容样本比延迟/吞吐。

**B. 二次安装与自然 stale B4 的数学可行性条件（严格推导，不把公式当调度保证）**：
- **条件 P1（初态 burst 在满表外）**：`t0` 满表已有 `C_init` 个非 owner worker 占满 `waiters`；首波 `B_ep` 个 burst worker 要**全部处于满表外**（`slot_of` 为 None，进而走 LP-3 `PrepareCapacity` 进 Phase B），非 owner 线程总数 `N_pool` 必须满足 **`N_pool ≥ C_init + B_ep`**（本 Profile `448 ≥ 128 + 16` 与 `896 ≥ 256 + 32`，充分满足且有大裕度）。
- **条件 P2（固定预 spawn 池的人口硬预算：latch 波次只释放既有线程，绝不增加总人口）**：
  - **固定池守恒划分（先把逻辑说死）**：本实例非 owner OS worker 在 epoch `t0` 前已全部预 spawn 完成，总数在整个计量窗内恒为 **`N_pool`**（零 spawn、零 join）。任一时刻这 `N_pool` 个非 owner worker 构成**互斥且完备的划分**：`N_pool = P_in_table + P_phase_b + P_on_latch + P_other_transit`（表内占槽者、已释放到 `worker_loop` 且当前处于 Phase B 者、仍停在 pre-loop latch 等待者、其它表外过渡者）。**latch 波次唯一的作用是把 `P_on_latch` 减少 `b` 并把已释放人口增加 `b`**（即令累计释放数 `R_released` 增加 `b`），它**绝不改变 `N_pool`**。因此，当 `C^(k) > N_pool - B_min` 时，即使把 latch 上所有剩余 worker 全部放出，也不可能让 `C^(k)` 个 worker 同时占满表内槽位、同时额外留下 `B_min` 个表外 Phase-B 竞争者——**「靠后续 latch 波次接力补充超出 `N_pool` 的人口」在数学上不成立，该说法全文废止**。
  - **每个被宣称可产生 stale 证据的容量阶段 `k` 必须同时满足两条硬不等式**：
    1. **固定池总量硬上界（不可被任何波次绕过）**：**`C^{(k)} ≤ N_pool − B_min`**。本 Profile 预注册有效 stale 阶段的并发 Phase-B 竞争者需求为 **`B_min_std = 16`**（`W4P_std`，对应硬上限 **`C^{(k)} ≤ 448 − 16 = 432`**）与 **`B_min_wide = 32`**（`W4P_wide`，对应硬上限 **`C^{(k)} ≤ 896 − 32 = 864`**）。（若只要求最小 `B_min=1` 下 1 人存活，天花板为 `N_pool − 1`，但本 Profile 用更严的 `B_min_std/B_min_wide` 作预注册 stale 有效阶段准入口径，不用更弱口径放宽。）
    2. **已释放人口足够填到该容量**：截至该阶段 refill 核验时累计从 latch 放行进入 `worker_loop` 的非 owner 数 **`R_released` 必须满足 `R_released ≥ C^{(k)}`**（`R_released` 含初表已释放的 `C_init` 个；末波结束后总释放上限为 `C_init + 256`（std）或 `C_init + 512`（wide））。这一条允许**合法**使用 latch 波次——但波次只是「把 `N_pool` 内尚在 latch 的既有 worker 放出来去占表槽」，**前提永远是 `C^{(k)} ≤ N_pool − B_min` 已经先成立**。两条任一不满足 ⇒ 该容量阶段 `pool_budget_ok = false`。
  - **阶段/epoch 级 stale 证据排除与逐 stale 事件机器核验合同**：
    - **阶段账 `stage_ledger`**：每个 epoch 内每出现一个实测安装后容量阶段即追加一条 `{ "stage_k", "C_stage"（安装完成 Gate 锁内实测 `capacity`）, "R_released_at_stage"（该阶段建立时刻累计 latch 放行非 owner 数）, "B_min_profile", "pool_budget_ok"（严格布尔表达式 `(C_stage <= N_pool - B_min_profile) && (C_stage <= R_released_at_stage)`） }`。`N_pool` 为 setup 实测非 owner 预 spawn 总数（本 Profile 恒等于配置 `448` / `896`）。
    - **`stale_eligible_sum` 地板口径（不合格阶段 stale 证据一律不计入地板）**：块级 stale 地板分子改为 **`stale_eligible_sum`**——只累加发生在 `stage_ledger.pool_budget_ok == true` 容量阶段内、且对应 `budget_ok == true` 的 `cap_retry_insufficient` 增量；不满足预算不等式的阶段/epoch 内产生的 stale 数单独累加记入 **`excluded_stale_pool_budget`** 字段，**绝不得计入 `F_stale` 地板分子**（同时仍单独报告原始总量 `Δcap_retry_insufficient` 供审计对照）。当某 epoch 因容量增长超出 `N_pool − B_min` 使后续不再有任何容量阶段满足 `pool_budget_ok` 时，将该 epoch 标记 `stale_budget_exhausted = true`。
    - **逐 stale 事件明细 `stale_event_ledger`（pilot 与正式块均记录，解析器逐条机器校验）**：每个被观测 stale 事件落一条 `{ "event_id", "epoch_idx", "stage_k", "N_pool"（实测预 spawn 非 owner 总数）, "C_stage"（所属阶段实测容量）, "len"（B4 采样窗口测得的表内 `len`）, "capacity"（B4 时点 Gate 锁内 `g.waiters.capacity()` 实测值）, "phase_b_contenders"（`#[cfg(test)]` Phase-B 在途探针 `cap_in_phase_b` 实测值）, "refill_workers"（本阶段 refill 净入表增量 = `len_refill_end - len_stage_start` 实测差值）, "R_released"（当前累计 latch 放行数）, "budget_ok"（由本条字段计算 `(C_stage <= N_pool - B_min_profile) && (C_stage <= R_released)`） }`。解析器**机器强制**：凡计入 `stale_eligible_sum` 的事件必须有 `budget_ok == true`（且 `C_stage <= N_pool - B_min`）；若发现任何计入地板的事件不满足不等式，解析器直接判该块**解析/归类失败且 `verdict_class` 不得为 PASS**（记 `INVALID_WORKLOAD` 并告警契约破坏；若伴随不变量破坏则按规则 1 判 `FAIL_CORRECTNESS`）。记录这些字段与核验不等式只约束**数学人口可行性**，不把瞬态 `phase_b_contenders` 的 OS 调度顺序当作正确性硬断言（瞬态值如实记录并报告其分布）。
  - **容量阶段超出预算时的唯一合规路径（预注册前增大真实 `N_pool`，另立 `profile_id`）**：若设计上确需支撑 `C^{(k)} > N_pool − B_min` 的更大容量阶段，**必须在预注册前增大真实预 spawn 总池 `N_pool`**，并同步重算 `W_threads_init = W_threads_peak = N_pool + 1`、`T_load`、`T_process_bound_event_counted` 以及上表冻结的 `W_threads_max`/`T_process_bound_max` 资源预算；然后分配包含新 `N_pool` 的**全新 `profile_id`**（统一编码格式 `..._C<C_init>_NP<N_pool>`，只要 `N_pool` 或 `C_init` 改变 `profile_id` 必变）重新跑 pre-freeze pilot。**严禁以「后续 latch 波次」替代新增预 spawn 人口，也严禁在正式采数期间放宽 `N_pool` 或 `B_min`。**
- **条件 G1（几何 stale 判据）**：按 §3.0 L3 与 §2.2.2 RCC 代码块，某 Phase B contender X 在 B1 满表 `C_init` 下取得候选实测容量 `T_X ≥ target_B1 ≥ 2·C_init`；若中间竞争者完成安装使容量升至 `C^{(1)}` 且随后表被 publish **重新填满**（B4 实测 `len_B4 == cur_cap_B4 == C^{(1)}`），则 X 在 B4 判 stale **当且仅当 `T_X < required_growth_B4 = 2·C^{(1)}`**。由 `C^{(1)} ≥ 2·C_init` 且 `T_X` 实测记录，只要 `T_X < 2·C^{(1)}`（典型如 `T_X ≈ 2·C_init` 时恒成立）几何门槛即满足——**测试/manifest 记录实测 `T_X` 与 `C^{(1)}` 逐对核对此不等式，不用理论值替代实测值**。
- **诚实边界（调度不可由不等式保证）**：P1/P2/G1 给出使二次安装与自然 stale 在人口与容量几何上**成为可能**的必要/充分结构条件，但**精确 stale 次数仍取决于 OS 线程调度**（如 X 可能在 refill 完成前已被唤醒提前离开 Phase B）。因此本方案**绝不声称由公式保证 stale 次数达标**，而是靠下述先验事件地板 + pre-freeze pilot ≥3× 实证门兜底。

**C. 先验事件地板、pre-freeze pilot ≥3× 验证与作废纪律（不靠 epoch 数硬撑）**：
- 块级（`E = 20` 个 epoch 聚合）先验事件地板：`F_inst = 40`（`Δcap_installs`）、`F_stale = 20`（**合格阶段 stale 计数 `stale_eligible_sum`**，严格只计 `pool_budget_ok == true` 阶段的合格事件，不含 `excluded_stale_pool_budget`）、`F_pb = 200`（`Δphase_b_entry_cnt`，LP-3 `PrepareCapacity` 进入计数）。
- **解锁正式采数前的必经 pre-freeze pilot**：在 `profile_id` 最终冻结前，用同一冻结 Profile（含冻结 `C_init`）跑 **`N_pilot ≥ 12`** 个独立 pilot 块（OLD 参考实现单独验证负载强度，不采集也不比较任何候选优劣结论）；机器判定三块地板指标的 **pilot 块均值均 ≥ `3×` 各自地板**（即块均 `installs ≥ 120`、`stale_eligible_sum ≥ 60`、`Phase B 进入 ≥ 600`；不合格容量阶段的 stale 不计入 `stale_eligible_sum`），同时把 pilot 的中位数、最小值与四分位数写入 pilot manifest 附入预注册。
- **pilot 不达标处理**：若任一地板指标未达 `3×` 均值门，直接宣告当前 Profile **无效（`PROFILE_INVALID`）**，**在正式采数开始前**修改负载结构/波次参数并分配**全新 `profile_id`** 重新冻结与重跑 pilot；**严禁**在正式 OLD/NEW 结果出来后下调地板或靠 `E=20` epoch 数量凑均值。
- 正式采样块按 §3.3.1 manifest 规则检查地板：未达地板块判 `INVALID_WORKLOAD`（换全新实例按同参数重配，受 ≤25% 作废率与单块 ≤3 次补采上限约束；超限判 `INCONCLUSIVE_NO_EVENT`，绝不按 PASS/提升报告）；任何硬正确性红线违例仍直接 `FAIL_CORRECTNESS`。

##### W5 `notification_heavy_during_growth`（四站点配额冻结与「站点级独立四账」精确对账）

**代码事实核对（`std-ext/src/scheduler.rs` 分支 pre-RCC 代码逐行核实，行号对当前分支文件）**：
- 全文件对 `notify_four_sites(` 的**生产调用点恰为 4 处**（另 1 处为 `:1926` 函数定义）：**站点 1 注册 `:1089`**（在公共函数 `fn register(...)` 内，State 锁释放后调用；`try_after` 经 `:940` 与 **`try_every` 经 `:960`** 都汇入这一个 `register` 与同一个 `:1089` 通知点！）、**站点 4 Every 重臂 `:1198`**、**站点 3 重建回收 `:1394`**、**站点 2 取消赢家 `:1554`**。
- **`g.generation` 的唯一生产写点是 `:1929` `g.generation += 1`**（就在 `notify_four_sites` 函数体内、Gate 锁内）⇒ **每一次 `notify_four_sites` 调用使 `g.generation` 精确 +1**，因此在无并发遗漏且静止的边界上，`Δg.generation` 等于该区间内四个调用点被执行的总次数。
- `cancel_inner(emit: bool)` 有**两类调用方**：显式 `cancel()`（`:1534` 传 `emit=true`）与 **`TaskHandle` 的 `Drop`（`:1589` 传 `emit=false`）**——只要 `won`（CAS PENDING→CANCELLED 成功）为真，两者**都会走 `:1554` `notify_four_sites`**。故只数业务代码里 `cancel()` 调用次数会漏掉 `Drop` 赢家取消；同理只数 `try_after` 会漏掉 `:1089` 上的 `try_every` 注册。**结论：N1–N4 必须在四个站点调用点埋 `#[cfg(test)]` 独立计数器，不能靠调用方返回计数代替站点账。**

**A. 四个独立站点计数探针（全部 `#[cfg(test)]` 加在四个调用点旁，不改 `notify_four_sites` 生产函数签名，release 构建编译消除零开销）**：

| 账项 | 站点与位置 | 计数方式（独立来源） | 交叉核验（非减法倒推） |
|---|---|---|---|
| **N1**（站点 1 注册通知） | `:1089` `notify_four_sites(&self.shared)` 调用点旁 | 新增 `#[cfg(test)]` `ZTestInfra.reg_notify_cnt: AtomicUsize` 在调用点旁 `fetch_add(1, Relaxed)`（**统计经 `register` 的全部成功准入**——`try_after` 与 `try_every` 都计入，同时兜底任何其它汇入 `register` 的路径） | 与 producer 侧实测 `Q1` 次 `try_after` 的 `Ok` 返回计数及 `Q1_rej` 拒绝数核对：`N1` 增量 = 窗口内所有来源 `Ok` 准入总和（本设计基线后只允许 producer 的 `try_after` 准入 ⇒ 还应满足 `N1 == producer_ak_ok_count` 的精确相等交叉核验！若出现非 producer 的内部准入使不等，按账不平立即 `FAIL_CORRECTNESS` 暴露而非抹平） |
| **N2**（站点 2 取消赢家通知） | `:1554` `notify_four_sites(&shared)` 调用点旁 | 新增 `#[cfg(test)]` `ZTestInfra.cancel_win_notify_cnt` 在调用点旁 `fetch_add(1, Relaxed)`（**统计全部 `won` 的站点 2 通知**，显式 `cancel` 与 `:1589` `Drop` `cancel_inner(false)` 赢家一律计入） | 与外部 `cancel()` 返回 `true` 次数 + 窗口内被 drop 且赢得 CAS 的句柄数（teardown Drop 集中在 `t1` 后已知区间核对）对照，`N2` 为站点真值不做倒推 |
| **N3**（站点 3 重建回收通知） | `:1394` 重建出口（既有计数器，无需新增） | 直接使用**已存在**的 `ZTestInfra.rebuild_scans`（`scheduler.rs:503` 字段，在 `:1377–1380` 重建完成处 `fetch_add`）的窗口增量 `Δrebuild_scans` | 源码 `:1390–1394` 注释与路径已证明到达 `:1394` 必经 `:1375–1380` 重建（早退扫描在前面已 `return 0`），两者严格 1:1；同时报告 `Q3` 计划喂料回收次数作工作量参考 |
| **N4**（站点 4 Every 重臂通知） | `:1198` `notify_four_sites(&self.shared)` 调用点旁 | 新增 `#[cfg(test)]` `ZTestInfra.every_rearm_notify_cnt` 在调用点旁 `fetch_add(1, Relaxed)`（独立实测 Every 重臂通知次数） | 与 Every 回调完成次数对账（每次回调非 panic 且 `state==PENDING` 才进 `:1198` 分支），差额恰为窗口内执行中被 cancel/close 而退役的次数（独立可观测），严禁写成 `Δgen − N1 − N2 − N3` |

实现纪律：站点计数器**紧贴各自 `notify_four_sites(...)` 语句之后（同一线程顺序紧接着执行）**递增；精确对账只在下文定义的**两端静默点**读取（静默点不存在任何线程处于「已调 notify 但未递增站点计数」或「已递增站点计数但未完成 `notify_four_sites`」的中间态），因此 `Relaxed` 计数配合线程 join/屏障的 happens-before 与 `g.generation`（Gate 锁内读）构成严格线性一致快照。探针代码不引用 `log-embed` 专属局部变量 `kind_name`（避免非 `log-embed` feature 面编译失败），也不触碰 `cancel_epoch`（它与 `generation` 严格分账）。

**B. 精确会计边界与两端静默线性化点（消除基线后 `K_every` 注册与收尾在途重臂两类错位）**：
1. **setup 与基线前创建全部 `K_every`（采纳审计方选项一并加站点计数双保险）**：在基线快照 `t0` **之前**，用 `try_every(Duration::from_millis(50), cb)` 创建全部 **`K_every = 32`** 个周期任务（每个回调体只做极短 `black_box` 自旋/计数原子加，时长 `< 0.2ms`，避免回调内再注册或取消任何任务——**回调体内严禁调用 `register`/`cancel`/`reclaim`**，从根上消除未预算的内部站点调用）；全部 32 个 `TaskHandle` 存入 harness 的 `keep_every: Vec<TaskHandle>` 向量中**持有不 drop**（防止 setup 期 Drop 触发 `cancel_inner(false)` 造成基线前站点 2 计数）。32 个 `try_every` 全部返回 `Ok` 后，利用其首个 deadline 为创建时刻 `+50ms` 的时间地平线，在创建完成后立即（`< 10ms` 内）进行基线静默核验：Gate 锁内断言 `every_cb_started == 0`（原子计数器记录 Every 回调首次进入，证明 32 个 Every **尚未发生第一次点火与重臂**）、`rebuild_scans` 自实例建立以来增量为 0（setup 无墓碑，且 worker 早扫需 `resident ≥ TOMBSTONE_FLOOR=16` 才会真重建）、4 个 producer 尚未放行（全阻塞在 producer 起跑屏障上）且窗口内 producer 零准入。
2. **基线点 `t0` 快照**：在上述核验通过的同一静止窗口内，先 `lock_gate` 读 `g.generation = gen0`，紧接着读取 4 个站点计数初值 `c0 = (reg_notify_cnt, cancel_win_notify_cnt, rebuild_scans, every_rearm_notify_cnt)`（均在锁内读取本地 `AtomicUsize` 即可）；断言 `c0` 中后三者（站点 2/3/4）全为 `0` 而 `c0_1 = reg_notify_cnt` 恰等于 setup 期全部成功注册数（`K_every = 32` 若 setup 无其它注册则精确为 `32`——把精确初值记入 manifest，`N1` 用 **delta `c1_1 − c0_1`** 参与求和，因此基线前 32 次初始注册**完全不进入测量增量**！）。释放 producer 起跑屏障与波次计时，进入 `[t0, t1]`。
3. **窗口内负载与 `Q1..Q4` 配额性质**：`Q1 = 8000` 次 `try_after` 成功注册（`N`/`B` 小档增长压力配合）、`Q2 = 8000` 次 producer 发起的赢家 `cancel`、墓碑喂料用额外显式 `cancel` 构造（喂料 cancel 本身也是站点 2 调用，其通知**自然计入 N2 站点总账**）、`Q3 = 200` 次满足 `resident ≥ 32 ≥ TOMBSTONE_FLOOR` 且 `resident×4 ≥ total` 的真重建（`N3` 以站点增量核账）。**`Q1..Q4` 是先验「最小负载配额地板」而不是 `N_i` 的值**（例如 `Q3` 喂料 cancel 和 `t1` 收尾 cancel 会使站点 2 总次数 `N2` 大于 producer `Q2` 计数），所以验收只用「工作量配额下限达标」+「站点四账之和与 `Δgen` 精确相等」，**从不强行断言 `N2 == Q2`**。
4. **结束静默点 `t1` 快照（把收尾取消/重臂干净包进窗口或排除在静默后）**：达到固定计量时长 `T_W5` 后依次执行：① 置 producer 停止旗标并 **join 全部 `P_prod` 个 producer 线程**（此后站点 1 不再有任何来源，producer 侧站点 2 也停止）；② 主线程对 `keep_every` 中全部 32 个句柄逐个调用 `cancel()`（**这部分收尾取消通知属于测量窗口内站点 2 的合法组成，计入 `N2` delta**，不偷偷放在 `t1` 快照之后！）；已 CANCELLED 的句柄此后即使 `Drop` 走 `cancel_inner(false)` 也因 CAS 失败 `won=false` 而**不再触发站点 2**；③ 等待所有在途回调完成与重臂残余排空：反复在 Gate 锁内读取五元组快照 `V = (g.generation, reg_notify_cnt, cancel_win_notify_cnt, rebuild_scans, every_rearm_notify_cnt)`，直到**相邻两次读取（间隔 `100ms`）的 `V` 逐元素完全相等**，且此刻所有 `K_every` 任务状态均已非 `PENDING`（已取消/退役，不会再有新重臂启动）⇒ 第二个相同快照的读取时刻即为**线性一致静默点 `t1`**（读 `gen1` 与 `c1` 同一 Gate CS 内完成）。
5. **非恒等式精确对账断言**：计算窗口增量 `N1 = c1_1 − c0_1`、`N2 = c1_2 − c0_2`、`N3 = c1_3 − c0_3`、`N4 = c1_4 − c0_4`（四个**独立来源**的差值，任何一个都不由其它三个相减得出），`Δgen = gen1 − gen0`。硬断言 **`N1 + N2 + N3 + N4 == Δgen`**：因为 `g.generation` 只在 `notify_four_sites` 内 `:1929` 递增，而全仓只有 4 个 `notify_four_sites` 生产调用点且每个点旁各有一个对应独立计数，两边统计的是同一组调用的两个独立观测。若实现里某站点漏调 `notify_four_sites`、多调、或绕开 `notify_four_sites` 私自改 `generation`（或由代码演进新增了第 5 个调用点而漏补计数器——测试 setup 亦用源码静态核对或 `M-W1` 变异验证），该等式立即破裂 ⇒ 判 **`FAIL_CORRECTNESS`**（不记 `INCONCLUSIVE`、不允许重跑洗掉）。

**C. 增长压力与指标统计**：并行小档增长压力 `N = 64, B = 32`（复用 W3 准入但本层只作增长背景压力不作无限增长宣称）；报告增长期各站点通知完成延迟 p50/p95/p99（每站点每块配额样本 ≥8,000 的层块级尾部充足，统计规则见 §3.3.3）与 `Δgen`、四账增量，目标 `N_PAIRS = 30`（≥12）配对块做块级配对 CI；地板/配额未达按 `INVALID_WORKLOAD` 规则处理，代数总账破直接 `FAIL_CORRECTNESS`。

##### W6A `large_waiter_population_bounded_churn`（留存容量复用与 churn 生命周期；**不支撑重复增长/`M_total`**）
- 冻结 Profile：`W6A_256`、`W6A_512`、`W6A_1024`（对应目标 `P_waiters ∈ {256, 512, 1024}` 的真实 OS idle worker，无 fixture）。外部 producer `P_prod = 4` 维持基础通知活动，`H_harness = 1`。
- **精确线程数与零重叠替换规则**：预热至 `P_waiters = N`（稳态无未入表 contender、无回调在途时 `W_threads = N + 1`：1 owner + N waiter；三档为 `257 / 513 / 1025`）。churn 每批替换 `10%`（`K_ch = 26 / 52 / 103`），规则为**「先把本批旧 worker stop 并全部 `join` 完毕（`h_joined_ok` 增加对应数），然后才 spawn 等量新 worker」** ⇒ 存活 worker 数严格在 `[N + 1 − K_ch, N + 1]` 内波动、**峰值绝不超过基线 `N + 1`**（三档峰值 `W_threads_max = 257 / 513 / 1025`）；`T_load_max = W_threads_max + 4 = 261 / 517 / 1029`，`T_load_max = T_load 峰值`（261 / 517 / 1029）与事件计数上界 `T_process_bound_event_counted`（pilot 按此核验事件计数上界 **`T_process_bound_event_counted`**、worker 高水位 `hwm_live_unjoined` 与诊断用快照最大值 `T_process_os_snapshot_max`）。
- **计量与有效性（反饱和诚实披露）**：因 `capacity` 留存不缩且新批并发数不超过已建立的峰值人口，稳态 churn 计量窗内 **`cap_installs` 增量预期严格为 `0`**——**把 `cap_installs` 增量 `== 0` 设为本层有效 block 的身份判据**（若 >0 说明人口波动突破了预热留存容量，记 `INVALID_WORKLOAD` 并附实测数，绝不把它改称「反复扩容证据」）。本层报告 churn 吞吐、worker 生命周期延迟、留存容量 `C_inst_actual` 稳定性、`cap_spare_skips`、Peak RSS 与 CPU，用来证明「有界人口 churn 下 backing 留存复用且不反复扩容」，**不得用于支撑 `M_total` 摊销或重复增长收益主张**。每档 ≥12（目标 30）配对 block。

##### W6B `large_waiter_pop_staircase_growth`（按实测容量驱动的确定性单调阶梯；唯一支撑 `M_total` 主张）

**核心修正（回应实测容量 vs 名义人数）**：阶梯不再预设固定名义人数 `P_stage = [16,32,…]` 去等 `len == N_j`，而是**每一步都以 Gate 锁内实测 `C_{j-1}_actual = g.waiters.capacity()` 为锚**，算法化驱动到精确满表谓词 `len == capacity` 再跨边界。

**A. 使阶梯严格确定的两条结构性简化（数学性质）**：
1. **阶梯全程注册 0 个任务**（`P_prod = 0`，不调用任何 `try_after`/`try_every`）：worker 没有任何任务可领取，一旦经 LP-3 publish 进入 `g.waiters` 后就停在 `PlainPark` 睡眠，**绝不会因 claim 回调而摘槽离表**（`remove_waiter_node_safe` 在 claim 分支不会被触发，也无外部 stop/close）。因此 `g.waiters.len()` 在整个阶梯期间**严格单调不减**，且每个已入表 worker 永久持有其固定槽位（`INV-SLOT`）。
2. **每阶段恰好 1 次安装的数学保证**：进入第 `j` 阶段（`j = 1..J_plan`）前，Gate 锁内确认当前处于满表稳态 `len == capacity == C_{j-1}_actual` 且该实例累计成功 spawn 的非 owner 线程总数 `N_nonowner_spawned` **恰好等于 `C_{j-1}_actual`**（即所有已 spawn 的非 owner worker 全部在 `waiters` 表内，没有任何线程滞留在 Phase B 或 LP-1 途中——验证方式：每批新增 worker 放行后，主线程轮询 Gate 锁直到 `g.waiters.len()` 等于当前累计非 owner spawn 数，因 `len` 单调不减且只有全部入表才会达到该数，到达即证明零在途；同时断言 `capacity` 在该 fill 子步内未变）。

**B. 算法化阶段规则（每个 block 一个全新 Scheduler 实例，依次执行 `J_plan` 个安装阶段）**：
- **初始化 `j = 0`（setup，`t0` 前或首阶段前基线）**：创建全新 Scheduler；先 spawn 1 个 worker 并核它成为表外 `timer_owner`（`g.timer_owner` 存在、`slot_of` 为 None，此后 owner 在 `OwnerPark` 睡眠不占表槽）；随后分批 spawn 真实 OS worker 直至形成第一个满表稳态 `len == capacity`（首批容量由 `MIN_WAITER_CAPACITY = 4` 起算）。记录 **`C_0_actual = g.waiters.capacity()`（实测值）**；预注册有效区间 **`C_0_actual ∈ [4, 8]`**（名义期望 `4`；由 `C_0` 实测区间与 `J_plan=6` 控制终态人口规模），且要求配对 OLD/NEW 的 `C_0_actual` 相等。此时非 owner 累计 spawn 数 `= C_0_actual`，`W_threads = C_0_actual + 1`（1 owner + `C_0` 表内 worker）。所有 `WorkerHandle` 的原始 `JoinHandle` 由 harness 保留（`wh.thread.take()` 后包装不触发提前 P4′，或存好 wrapper 到统一收尾），阶梯期间**不 join 也不 stop 任何已 spawn worker**（保证已入表人口留存）。
- **第 `j` 阶段（`j = 1..J_plan`，`J_plan = 6` 主档 `W6B_cap6`）**，分两个子步：
  - **子步 B1（跨界 1 人波，观测安装）**：记录阶段开始前计数 `inst_before = cap_installs`。再 **spawn 恰好 1 个**新的真实 OS worker（非 owner 总人口从 `C_{j-1}_actual` 变为 **`C_{j-1}_actual + 1`**），不阻塞钩子、自由进入 LP-1。由于起点 `len == capacity == C_{j-1}_actual` 已满表，该新 worker **无法走普通 `push` 入表**（第 1 款要求 `len < capacity`），必须进入 Phase B `PrepareCapacity`；又由于其余全部非 owner worker 都已 sleeping 在 `waiters` 中（无人与它争装），只有它一个 Phase B 安装者。它安装出实测新容量 **`C_j_actual = candidate.capacity()`**，随后 `continue 'lp1` 入表，使 `g.waiters.len()` 从 `C_{j-1}_actual` 变为 **`C_{j-1}_actual + 1`**。
    - **不可能发生第二次安装的证明**：第 `j` 阶段内非 owner 存活 worker 总数恒为 `C_{j-1}_actual + 1`（本阶段只 spawn 了 1 个，旧 worker 零退出零离表）；第一次安装后新容量满足 **`C_j_actual ≥ 2·C_{j-1}_actual`**（`growth_target_checked` 在满表 `len == cur_cap ≥ 4` 下等于 `2·cur_cap`，`try_reserve_exact` 成功保证 `candidate.capacity() ≥ target`）。因为 `C_{j-1}_actual ≥ 4` 有 **`C_{j-1}_actual + 1 < 2·C_{j-1}_actual ≤ C_j_actual`**，即便把本阶段全部 worker 都塞进 `waiters` 也填不满新 backing（`len ≤ C_{j-1}+1 < C_j_actual` 永远有空位），后续 LP-3 `push` 只走第 1 款零分配分支，**绝不可能触发第二次 Phase B 扩容**！
    - **确定性同步条件**：主线程在 Gate 锁外有界轮询直到 `g.waiters.len() == C_{j-1}_actual + 1`（且该新 worker `slot_of` 为 Some、`role == Role::WorkWaiter` 已入表）。由上述论证，此刻**恰好发生了 1 次安装** ⇒ 硬断言 **`cap_installs − inst_before == 1`**！在 Gate 锁内同时读取并记录本阶段实测 `C_j_actual = g.waiters.capacity()`，以及本阶段安装前 `old_len_j`（安装前满表 `old_len_j = C_{j-1}_actual`；同时由实现测试探针在 `candidate.append` 前记录的 `last_install_old_len` 序列逐条核对 `old_len_j == C_{j-1}_actual` 双源一致！）。
  - **子步 B2（fill 补齐至新实测满表，观测零额外安装）**：本阶段目标是把非 owner 总人口补到刚实测的 **`C_j_actual`**（而不是某个假想的 2 幂名义数）：尚缺 worker 数 **`Δn_j = C_j_actual − (C_{j-1}_actual + 1)`**（因为 `C_j_actual ≥ 2·C_{j-1}_actual` 且 `C_{j-1}_actual ≥ 4`，恒有 `Δn_j ≥ C_{j-1}_actual − 1 > 0`）。分批（每批 ≤32）spawn 这 `Δn_j` 个新真实 OS worker，每批等待 `g.waiters.len()` 追上累计非 owner spawn 数后才放下一批（确保不超过当前 spare 而意外触发计划外安装）。全部 `Δn_j` 个 spawn 完后，在 Gate 锁内核验终态：累计非 owner spawn 数 `== C_j_actual`、`g.waiters.len() == g.waiters.capacity() == C_j_actual`（**精确满表 `len == capacity`**）、`cap_installs` 相对子步 B2 开始**增量 == 0**（fill 全程未多安装！）。随后记录 stage `j` 状态并进入第 `j+1` 阶段。

**B-Guard 预注册资源硬上界预检（spawn 前强制投影检查）与统一失败清理合同**：
- **冻结预算对象（runner class `ubuntu-latest` 与 `windows-latest` 默认同值冻结，OLD/NEW 严格相同、采数前冻结绝不看臂放宽）**：逐阶段容量上限 **`C_STAGE_MAX = [8, 32, 64, 128, 256, 512, 1024]`**（索引 `j = 0..J_plan`），实例 worker 上限 **`W_threads_max = 1025`**，进程保守线程上界 **`T_process_bound_max = 1026`**（对应 `P_prod_max = 0`、`H_aux_max = 0`、`N_main = 1`；另兜底容量上限 `C_cap_max = 1024`）。
- **B1 跨界 spawn 之前（第 1 道预检）**：在 Gate 锁内确认满表 `len == capacity == C_{j-1}_actual`，检查：
  1. `C_{j-1}_actual ≤ C_STAGE_MAX[j-1]`；
  2. 投影跨界后 worker 数 `W_cross_proj = C_{j-1}_actual + 2`（owner 1 + 表内 `C_{j-1}` + 本跨界 worker 1）满足 `W_cross_proj ≤ W_threads_max`；
  3. 投影进程保守上界 `T_cross_proj = 1 + W_cross_proj`（`N_main=1` 加全部投影存活 worker）满足 `T_cross_proj ≤ T_process_bound_max`。
  三项全部通过才允许 spawn 这 **1 个**跨界 worker；任一不满足 ⇒ **禁止执行该 spawn**，立即进入统一清理协议。
- **B1 安装测得 `C_j_actual` 之后、B2 spawn 任何 fill worker 之前（第 2 道关键预检——防 `try_reserve_exact` 超配引爆大规模 fill）**：在 Gate 锁内读实测 `C_j_actual = g.waiters.capacity()` 与 `len`，先按 B1 原规则核对确定性安装性质，再计算 `Δn_j = C_j_actual − (C_{j-1}_actual + 1)` 与填满后投影：
  1. `C_j_actual ≤ C_STAGE_MAX[j]` 且 `C_j_actual ≤ C_cap_max`；
  2. 填满后投影 worker 数 **`W_fill_end_proj = C_j_actual + 1`**（1 owner + `C_j_actual` 表内非 owner）满足 **`W_fill_end_proj ≤ W_threads_max`**；
  3. 填满后投影进程保守上界 **`T_fill_end_proj = 1 + W_fill_end_proj`**（`N_main=1` 加全部投影 worker，`P_prod=0`、`H_aux=0`）满足 **`T_fill_end_proj ≤ T_process_bound_max`**；
  4. `Δn_j ≥ 0`（由 `try_reserve_exact` 合同 `capacity ≥ target ≥ 2·C_{j-1}` 保证；若实测 `C_j_actual < 2·C_{j-1}_actual` 属分配/容量正确性异常，按规则 1 红线处理而非预算问题）。
  **四项全部通过之前绝不 spawn 任何 B2 fill worker**。任一项不满足 ⇒ 立即进入统一清理协议，并按 §3.3.1 规则 3(a) 判 **`INCONCLUSIVE_RESOURCE_LIMIT`** 且 **`profile_budget_status = PROFILE_INVALID_RESOURCE_BUDGET`**（该 `profile_id` 整体作废，**不得**当成 RCC correctness failure，也不许继续硬顶线程数）。
- **B2 fill 每批（≤32 个）spawn 之前（第 3 道逐批投影检查）**：核验 Gate 锁内 `capacity` 仍等于本阶段 `C_j_actual`（若变说明发生计划外安装，按正确性规则核查，不当普通预算作废洗掉）且本批后累计非 owner spawn 数 `N_nonowner_after_batch + 1 ≤ W_threads_max` 且 `N_nonowner_after_batch ≤ C_j_actual`；通过才 spawn 该批 `b` 个 worker。
- **部分 spawn `Err` 与清理完成后的裁决与隔离**：setup/阶梯任一 `thread::spawn` 返回 `Err` 时立即停止 spawn 并执行 §3.3.1 的 6 步确定性清理。清理验证通过（`outstanding_unjoined_after_cleanup == 0`、无红线 1 触发）后：若是预算超限引起 ⇒ 按上段 `PROFILE_INVALID_RESOURCE_BUDGET` 处理；若是预算内 OS `spawn` `Err` 引起 ⇒ 该块判 **`INCONCLUSIVE_RESOURCE_LIMIT`**（`resource_reason = "OS_SPAWN_ERR"`），**明确不是 RCC correctness failure**，按 §3.3.1 规则 3(b) 在 `≤10%` 独立替换上限内用全新子进程重配。OLD/NEW 两臂预算对象逐字节相等并落 manifest `budgets` 字段；凡进入过清理的子进程一律由外层脚本销毁不复用。

**C. 整数摊销审计与 `M_total < C_m`（只按实际安装计）**：
- 全阶梯结束后的实际安装次数 `m_actual` 与安装容量序列、安装前 `old_len` 序列**全部来自逐阶段实测记录**（非名义计划值）：硬断言 **`m_actual == J_plan == 6`**（计划安装边界全部真实跨越；若任何阶段未发生安装、超额安装或 fill 误触安装，立即 `FAIL_CORRECTNESS` 或 Profile 失败，绝不放过）；每次安装实测满足 **`C_k_actual ≥ 2·C_{k-1}_actual`** 且严格递增序列 `C_0_actual < C_1_actual < … < C_6_actual`。
- 整数摊销不等式按**实际成功安装**序列计算：由 §3.2 定理（`candidate.append` 搬移数 = 安装前 `old_len_k`），逐实例硬断言 **`M_total_measured = Σ_{k=1}^{m_actual} old_len_k` 严格 `< C_m_measured`**（`C_m_measured = C_{J_plan}_actual` 终态实测 `g.waiters.capacity()`），并把 `M_total_measured`、`C_m_measured`、每次 `old_len_k` 与 `C_k_actual` 写入 manifest。任何实例破不等式判 `FAIL_CORRECTNESS`（确定性整数审计，不进统计 CI，也不许重跑洗掉）。
- **禁止理想模型和当证据**：本 Profile 不引用任何理想化 2 幂名义人数求和模型作为证明或预期依据；报告与结论只使用上述实测 `M_total_measured`、实测容量向量和定理不等式本身。

**D. 配对规则、线程与统计口径**：
- **OLD/NEW 实测实际容量向量相等配对**：每个 block 产出的实测容量向量为 `V_cap = (C_0_actual, C_1_actual, …, C_J_actual)`（7 元组）。配对 OLD 与 NEW 的对应块**必须满足 `V_cap_OLD == V_cap_NEW` 逐值相等**（向量相等自动蕴含初始容量、终态 `C_m`、人口峰值及 `M_total` 基数完全同口径）；若不等，该配对在配对汇总前判 **`INVALID_WORKLOAD`**（换全新实例按原参数重配，计入 ≤25% 作废上限，超限判 `INCONCLUSIVE_NO_EVENT`），**绝不在不同实际容量向量上做性能/耗时对比**。
- 计划档：`W6B_cap6`（`J_plan = 6`，主预注册档，7 个容量水平 `C_0..C_6`）；可选超包线 `W6B_cap8`（`J_plan = 8`）须另经 pre-freeze pilot 验证线程规模与资源预算后单独冻结启用，不作默认必测档。阶段末人口 `W_threads`（实测存活 OS worker 总数）= `C_j_actual + 1` 逐级记录；`P_prod = 0`、`H_harness = 1`；`N_PAIRS = 30`（≥12）配对块（每 block = 1 个全新实例完整 `J_plan` 阶梯）。阶段转换耗时（子步 B1 跨界安装段耗时）按同 stage 做配对 CI 作为辅助预注册非劣参考，**结构摊销 `M_total < C_m` 与 `m == J_plan` 是确定性逐实例硬门而非统计指标**。

##### W7（拆成两个严格分离的工作负载：`W7_hooked_diag` 诊断 vs `W7_unhooked_gate` 唯一产品性能门）

**所有权铁律（对两个 W7 子负载同时适用，源码依据已核）**：
- `WorkerHandle::drop` 只执行 P4′ `stop_worker_node` 并丢弃其内部 `thread`（`Option<JoinHandle>` 为 `Some` 时丢弃即 detach OS 线程，`:1640–1663`）；公开 **`WorkerHandle::join()` 会调用 `self.sched.close()`（全局关闸！）且只 join 一个 worker（`:1629–1637`）**——因此**测单 worker 停机时严禁调用公开 `join()`**，测全局 close 也禁止通过逐个 `WorkerHandle::join()` 反复调 close 来计时。
- 统一正确做法（模块内 harness 可直接访问私有字段）：**在 `t0` 之前**用 `let join = wh.thread.take().expect("take raw join handle");` 把原始 `JoinHandle` 取出由 harness 保管：
  - **stop 样本**：对每个目标只 `let join_target = wh_target.thread.take().expect(...)`；随后计时中执行 `drop(wh_target)`（`wh_target.thread` 已为 `None`，Drop 不会 detach 任何线程，只执行真实 P4′ 停机），harness 手里的 `join_target.join()` 精确等待该 OS 线程终止；其余非目标 worker 包装向量保留到测量之后统一清理。
  - **close 样本**：在 `t0` 前把所有 worker 的原始句柄收集进 `raw_joins: Vec<JoinHandle<()>>`，同时把 `WorkerHandle` 包装本体保留在 `wrappers: Vec<WorkerHandle>` 中**不 drop**（提前 drop 包装会触发每个 worker 的 P4′ `stop_worker_node`，污染 close 测量！）；调用一次 `sched.close()` 后逐个 `raw_joins.into_iter().map(|j| j.join())` 等待全部 worker 退出；计时记录完成后才统一 `drop(wrappers)`（此时 `closed_g` 已为 true、worker 已 `Exited`，`stop_worker_node` 对已退出节点幂等安全）。**全程不调用任何公开 `WorkerHandle::join()`。**

**A. `W7_hooked_diag`（`SettleGate` 钩子保持的收敛诊断 —— 明确非产品响应性能门）**：
- 参数档：沿用已核准的 `P_W7_A`（`B_W7 = 4` 表外 Phase B contender + `P_waiters_W7 = 4` 表内 waiter + `1` 表外 owner ⇒ `W_threads = 9`）与 `P_W7_B`（`B_W7 = 16` + `P_waiters_W7 = 16` + `1` owner ⇒ `W_threads = 33`）。`P_prod = 0`，`H_harness = 1`。每组合 `N_diag = 100` 个全新 `Scheduler` 实例顺序执行（同一时刻最多 1 个存活实例）。
- setup 精确核对（`t0` 前完成，全部满足才放行计量）：对每个目标 contender 使用各自专属 `SettleGate` 槽，主线程对全部 `B_W7` 个目标槽逐一 `wait_entered` 返回 `true`（**逐槽到达证明，不能只靠总计数**），并断言：`h_pre_b4_arrived == B_W7`（在 `H_PRE_B4` 钩子入口、Condvar 等待之前 `fetch_add` 的原子计数）、`cap_in_phase_b == B_W7`、钩子里 `assert_eq!(candidate.len(), 0)` 成立（由测试钩子内的 `#[cfg(test)]` 断言落实）、Gate 内 `P_waiters == P_waiters_W7` 且 **`g.waiters.len() == g.waiters.capacity()`（满表）**、`timer_owner.is_some()` 且 `owner_out_of_table`。
- **分离时间戳（分开记录不混淆）**：`t0` 前记 `t_api0` → 执行 `drop(wh_target)`（stop）或 `sched.close()`（close）→ 记 `t_api1` 得 **`T_api_stop = t_api1 − t_api0`** / **`T_api_close = t_api1 − t_api0`**（纯 API 调用自身耗时，不含测试闸 release）；随后释放对应测试钩子（stop 释放目标槽，close 释放全部槽）并用保留的原始 `JoinHandle` 完成 `join`，记 **`T_worker_exit_hooked`**（自 `t_api0` 至目标 raw join 完成，含测试闸 release 与 hook 唤醒开销）/ **`T_all_workers_joined_hooked`**（自 `t_api0` 至全部 raw join 完成）。报告标签强制写 **`HOOKED_CONVERGENCE_DIAGNOSTIC`**，只报中位数/四分位/最大范围等描述统计（`N=100` 不报 p99 门），**绝不进入 §3.3.4 非劣门或任何产品响应/性能收益结论**；该用例在正确性层面的退出无新 park/不变量断言同时并入 `rcc_s3` 验证。setup manifest 记录实测 `W_threads`、`P_waiters`、`B`（`B_W7`）、`owner_present`、`h_pre_b4_arrived`、`cap_in_phase_b`、`T_process_os` 参数向量。

**B. `W7_unhooked_gate`（无阻塞钩子、冻结目标角色与初态向量 —— 唯一供给产品 stop/close 响应性能门的数据源）**：

- **基底 Profile（worker 人口规模）**：`U_small`（表内普通 `WorkWaiter` 目标基线 `P_waiters_base` 由基底实测满表人口定为 `8`、外加 1 个 owner 与为 stop/Running 层准备的运行/补充 worker，精确总 worker 数冻结 **`W_threads_base = 9`**）与 `U_large`（`W_threads_base = 33`）两套基底；每个 stratum 在 `t0` 前记录精确实测存活 worker 数 `W_threads_live`（配对 OLD/NEW 必须相等，且对同一 Profile 各有效样本冻结为同一常数值：`U_small` 为 **`W_threads = 9`**，`U_large` 为 **`W_threads = 33`**——见下方各 stratum 的目标与角色数量构成表，不靠事后抽样凑数）。`P_prod = 4` 外部 producer 线程、`H_harness = 1` 主控线程；`T_load = W_threads + P_prod`（`U_small` 为 13、`U_large` 为 37）。每样本一个全新 `Scheduler` 实例、每实例只测一次 stop 或 close 动作，顺序执行（同时最多 1 个存活实例；**严禁对同一个已 close 实例重复测 `close()` 空转**）。
- **计量路径零阻塞钩子**：`t0` 前撤防全部 `SettleGate` / `cap_prep_barrier` / `pre_lp1_dock` 并断言撤防完成（无 `H_PRE_B4` 等钩子保持，钩子的释放时间绝不混入本层任何产品指标）；`t0` 核验只用**非阻塞的 Gate/State 锁内字段快照读取与原子标志比对**（不 park 任何被测 worker），核验完释放锁后**立即记录 `t0` 并执行动作**（核验锁释放到动作之间的代码指令固定为数十条普通整数/时钟读取指令，无系统调用与 IO）。

**B.1 四个显式 stratum（stop 按目标角色分层，close 冻结全局初态层；未列出的 backup/Phase-B 单独层本层不申领）**：

| Stratum ID | 目标与 `t0` 前角色断言（Gate 锁内逐字段核实，全部字段在分支 `scheduler.rs` 实测存在） | 各角色精确人口构成（`t0` 前） |
|---|---|---|
| **`W7U_stop_owner_idle`**（stop 门：空闲 timer owner） | 目标 `tid` 满足：`g.timer_owner.as_ref().map(|o| o.id) == Some(tid)`、`node.role() == Role::TimerOwner`、`slot_of(node).is_none()`、`owner_armed == true`（owner 空闲已臂，不在回调中）、`node.park_state == true`（`#[cfg(test)]` 字段 `scheduler.rs:402`，已入 park 睡态）、`!g.closed_g`、`node.stop == false`、且因 `owner_armed == true` 有 **`g.backup.is_none()`**（`reconcile_backup` D1 分支 `:1962` 保证） | owner 恰 `1` 个（即目标本身）；在途回调 `Role::Running` 恰 `C_inflight = 4` 个（跑在 4 个其它非目标普通 worker 上，claim 后已离表）；表内普通 `WorkWaiter` 其余非 Running 非 backup worker 全在 `waiters`（`N_phase_b = 0`）；总 `W_threads` 等于基底冻结值（`U_small` 9 / `U_large` 33） |
| **`W7U_stop_waiter_plain`**（stop 门：普通表内 WorkWaiter） | 目标 `tid` 满足：`slot_of(node).is_some()` 且 `Arc::ptr_eq(&g.waiters[slot_of(node)], &node_arc)`（`INV-SLOT`）、`node.role() == Role::WorkWaiter`、`!is_backup_node(&g, tid)`、`g.timer_owner.id != tid`、`node.park_state == true`（parked 空闲 waiter 非 Phase B）、`owner_armed == true`、`g.backup.is_none()`、`!g.closed_g`、`node.stop == false` | owner 恰 `1` 个（非目标）；普通表内 `WorkWaiter` 目标 `1` 个（被选中目标）；其它非目标在途回调 `Running` 恰 `C_inflight = 4` 个（claim 出表）；其余非目标空闲普通 worker 全在 `waiters`；`N_phase_b = 0`；总 `W_threads` = 9 或 33 |
| **`W7U_stop_running_cb`**（stop 门：正在执行回调的 Running worker） | 目标 `tid` 满足：`node.role() == Role::Running`、`slot_of(node).is_none()`（claim 时已摘表槽 `scheduler.rs:2730–2733`）、`g.timer_owner.id != tid`、`!is_backup_node(&g, tid)`、`node.stop == false`、`!g.closed_g`；且全实例所有存活 node 中 `role == Role::Running` 计数恰为 **`C_inflight = 4`** | 目标本身为 `C_inflight = 4` 个 Running 回调 worker 之一；另有 `3` 个其它 Running 回调 worker；`1` 个表外 `timer_owner`；其余 `W_threads − 4 − 1` 个非 owner worker 全部在 `waiters`（`N_phase_b = 0`、`owner_armed` 若为 true 则 `backup=None`，若 owner 参与 Running 本层**禁止**——owner 限定空闲，故 `owner_armed == true`、`g.backup.is_none()` 恒成立！） |
| **`W7U_close_base`**（close 门：冻结全局关闭初态层） | close 不按单目标角色分层；Gate⊃State 锁序核验：`!g.closed_g`、所有 worker `node.stop == false`、`g.timer_owner.is_some()` 且 `slot_of(owner)` 为 None、`owner_armed == true`（owner 空闲）且 `g.backup.is_none()` | `owner` 1 个在表外；在途 `Running` 回调恰 `C_inflight = 4` 个（在 4 个普通 worker 上）；表内 `WorkWaiter` 为其余非 Running worker（`W_threads − 1 − 4` 个：`U_small` 为 4 个、`U_large` 为 28 个）；`N_phase_b = 0`；总 `W_threads` = 9 或 33 |

**B.2 回调形状、pending/在途状态与 `S_pre` 冻结向量（配对逐字段相等才允许动作）**：
- **定长回调形状（消除回调代码与频率漂移歧义）**：所有用于制造在途负载的用户回调统一为 `spin_ms(D_cb)`：记录入口 `let start = Instant::now(); let mut acc = 0u64; while start.elapsed() < Duration::from_millis(D_cb) { acc = acc.wrapping_add(black_box(1)); } black_box(acc);`（`black_box` 防优化），固定墙钟时长 **`D_cb = 20ms`**——与编译器 codegen 浮点/整数指令数无关、OLD/NEW 耗时形状相同；回调内**禁止**调用 scheduler 的 `register`/`cancel`/`close`/`spawn`（纯本地 CPU 循环，不碰 State/Gate 锁与 generation）。
- **在途回调 `C_inflight = 4` 的确定性窗口构造**：4 个专用 producer-side 任务（走固定辅助普通 worker 而非 owner：先确保这些任务 deadline 就绪并由非 owner LP-3 领取；若出现 owner 领取迹象则在 `t0` 核验 `owner_armed == true` 时发现——因 `S_pre` 含 `owner_armed == true` 硬门，若 owner 曾转 Busy 则该样本在动作前判 setup 无效换实例，不带病计时）同时起跑 `20ms` 回调并各在首语句把原子 `cb_started` 计数 +1。harness 自旋等 `cb_started == 4` 记录 `t_last_cb_start` 后立即做 Gate 锁内核验，**要求从最晚一个回调首语句时间戳到即将进入 `t0` 动作点的经过时间 `< 8ms`**（硬窗口，小于 `D_cb = 20ms` 的 40%，给线程调度留足余量而绝不触达回调自然结束）⇒ 这 4 个回调在 `t0` 动作瞬间**严格全部仍在执行中**（对 `W7U_stop_running_cb` 层，额外断言目标自身回调已运行时长 `target_cb_elapsed_ms ∈ [0, 8)` 且 OLD/NEW 配对样本该值差 **`≤ 1.0ms`**，使目标剩余回调时长也同相位可比）。
- **固定 pending 任务数 `P_pending = 128`**：每个样本 setup 在 `t0` 前通过主控线程预注册 **恰好 128 个** `try_after(Duration::from_secs(5), noop_cb)` 未来任务（首注册时刻到 `t0` 严格 `< 200ms` 远小于 `5s`，故全部 128 个任务在 `t0` 前不可能到期触发——在 `t0` 前 `Gate⊃State` 锁序内直接遍历 `s.heap` 统计状态为 `PENDING` 且未退役的堆条目数断言 `== 128`（若期间有清理扫墓碑等导致总数差异，记录精确 `heap.len()` 于 `S_pre` 并以**未到期活跃条目数 == 128** 与实测 `heap.len()` 双重入向量，配对 OLD/NEW 全等）；全部 128 个 `TaskHandle` 存入 harness 向量持有，样本动作与计时完成前**绝不 drop/cancel** 它们，避免提前站点 2 通知或改变堆内容）。close 层的 `T_api_close` 因此包含固定 128 条 pending 的清堆/retire 成本，OLD/NEW 完全同口径。
- **`S_pre` 状态向量与配对相等硬门**：`t0` 前最后一次 `Gate⊃State` 锁内核验并冻结结构体 `S_pre = { target_role_u8, W_threads_live, P_waiters_len, P_pending_active, heap_len_state, C_inflight_running, N_phase_b, owner_armed, backup_present, closed_g(false), target_cb_elapsed_ms(仅 running_cb 层), cap_installs_cum, cap_prepared_outside_cum }`；`N_phase_b` 在 Gate 锁内由存活 node 列表中满足「非 owner、非 backup、`slot_of` 为 None、role 非 `Running`/`Exiting`/`Exited`」的数量精确计算（本层目标值恒 `0`）。**配对规则**：`pair_id` 把相邻顺序执行的一个 OLD 样本与一个 NEW 样本配成一对（执行顺序 AB/BA 交替平衡一阶漂移，均跨 `pair_id` 配对记录），**只有 `S_pre` 除连续量 `target_cb_elapsed_ms`（差 ≤1ms）外所有字段逐值相等时才允许执行 `t0` 动作并计时**；否则该对在动作前直接作废（记 `SETUP_INVALID`，不消耗 10,000 配额，换新实例重配，单块尝试上限与作废率上限沿用 §3.3.1 `≤25%` / `≤2×` 规则）。

**B.3 producer 行为区间与四个产品时间戳的精确定义（OLD/NEW 同构）**：
- **producer 固定循环操作**：4 个外部 producer 线程（`P_prod = 4`）在 `t0` 前已进入固定循环：每轮做 `{ let h = sched.try_after(Duration::from_secs(5), noop_cb); if let Ok(h) = h { let _ = h.cancel(); } }` 并 `std::thread::yield_now()`（每轮有界、注册后立即取消赢家，不向用户回调引入额外负载；cancel 失败说明并发状态已变但代码有界退出当轮）。每轮循环开头检查 `stop_producers: Arc<AtomicBool>` 与 `try_after` 的 `Err(AdmissionError::Closed)`（任一成立立即 `break` 退出线程循环）。
- **Stop 样本的 producer 规则（贯穿 `T_api_stop` 与 `T_worker_exit`，目标 join 后停发并 join）**：
  - `T_api_stop`：`t_a0`（紧邻 `drop(wh_target)` 前取 `Instant::now()`）→ `t_a1`（`drop(wh_target)` 返回后立即取时）＝ **`t_a1 − t_a0`**（真实 P4′ 停机 API 调用墙钟；`wh_target.thread` 已在 `t0` 前用 `wh_target.thread.take()` 取出交 harness，故 Drop 不 detach 线程只做 P4′）。producer **全程持续运行发操作**贯穿 `[t_a0, t_a1]`。
  - `T_worker_exit`：`t_before_drop`（与 `t_a0` 同一 `t_a0` 起点）→ `t_after_join`（harness 随后立即对保管的目标原始 `JoinHandle` 调 `join_target.join()` 并断言 `Ok(())` 返回后的取时点）＝ **`t_after_join − t_before_drop`**。在这段窗口内 producer **同样持续运行**（保持与 `T_api_stop` 相同的外部锁竞争背景直到目标退出确认）；harness 在 `join_target.join()` 返回后**才**置 `stop_producers = true` 并对 4 个 producer 线程 `join()`（producer 各自的退出与 join 耗时不计入 `T_api_stop` 或 `T_worker_exit`），最后实例清理。
- **Close 样本的 producer 规则（贯穿到 `sched.close()` 返回，随后自停；join 归属写死）**：
  - `t0` 前预取全部 worker 的原始句柄进 `raw_joins: Vec<JoinHandle<()>>`，`WorkerHandle` wrapper 全部保留在 `wrappers: Vec<WorkerHandle>` 中**不 drop**（提前 drop 会触发各 worker 的 P4′ 污染 close 测量）。
  - **`T_api_close`**：`t_close_a0`（紧邻 `sched.close()` 前）→ `t_close_a1`（`sched.close()` 返回后立即取时）＝ **`t_close_a1 − t_close_a0`**（含 close 在 State 锁内置 `closed`、清堆 retire/析构及其内部 Gate/锁序成本；**区间不含任何 producer join、不含 worker `raw_joins` join、不含 wrapper drop**）。producer 从 `t_close_a0` 到 `t_close_a1` **持续尝试发操作**直至 `close()` 置位 `closed` 使其 `try_after` 返回 `Err(Closed)` 自停（或 `t_close_a1` 后 harness 置 `stop_producers = true` 兜底）。
  - **`T_all_workers_joined`**：`t_before_close`（与 `t_close_a0` 同一时刻）→ `t_all_joined`（依次完成全部 `raw_joins.into_iter().map(|j| j.join())` 且全部返回 `Ok(())` 后取时）＝ **`t_all_joined − t_before_close`**。**producer 的退出确认与 join 显式包含在本区间内**：在 `t_close_a1` 之后、`raw_joins` join 循环开始之前，harness 先置 `stop_producers = true` 并 join 全部 4 个 producer 线程（每个 producer 至多再完成 1 轮有界操作或遇 `Err(Closed)` 即退出），然后逐个 join 全部 worker `raw_joins`。全部读数记录完毕后统一 `drop(wrappers)`（此时 `closed_g` 已为 true 且 worker 已 `Exited`，幂等安全）。**全程禁止调用公开 `WorkerHandle::join()`**（它走全局 `close()` 且只等单线程，语义不符）。
- **样本量、分位数与配对块 bootstrap（继承 B1 已核准口径，只对每 stratum 独立计算）**：上述 **4 个 stratum × 2 个基底档（`U_small`/`U_large`）**，对各自适用的指标（stop 三层各门 `T_api_stop` 与 `T_worker_exit`，close 层门 `T_api_close` 与 `T_all_workers_joined`）分别独立采集：预注册 **`B_PAIRS = 20` 个配对块**，每块对每臂收满 **`n_block = 500` 个有效原始样本** ⇒ **每臂 × 每基底档 × 每 stratum × 每门控指标恰 `10,000` 个原始观测**。nearest-rank 分位数 `Q_p = x[ceil(p·n) − 1]`（`x` 升序、1-indexed 秩）；**只门禁 p99**（p50/p95 附报，`max` 仅标观测极值，不报也不门 p99.9）。点估计 `r_point = ln(Q_pooled_99_NEW / Q_pooled_99_OLD)`；`10,000` 次 replicate 从 `20` 个配对块中有放回抽 `20` 个块索引（同一组索引同时抽 OLD 与 NEW 保持配对），每次把抽中块的 500 个原始样本拼接成恰 10,000 个池化观测并**重新计算池化 p99**，取 2.5% / 97.5% 分位得 95% CI，按 §3.3.4 `MDE_log` 判非劣/收益；绝不采用「先算块 p99 再对 20 个块 p99 做 bootstrap」。实测活动计数（如块内 `cap_prepared_outside`、`cap_installs`、`cap_retry_insufficient` 增量）与每次 `S_pre` 全量入 manifest 供审计追溯。`W7_hooked_diag` 保持上方 A 节纯诊断描述统计，**不与本节任何门控指标混算**。

#### 3.3.3 通用指标与统计口径（非 W7 负载的块级配对规则）

- **适用面划分**：本节通用块级配对规则适用于 W1、W2、W3、W4（多块 epoch 聚合块指标）、W5、W6A、W6B 阶段耗时（同 stage 配对）。**W7 不适用本节逐块分位数法**，只按上方 W7 专用规则（`W7_unhooked_gate` 池化 p99 + 重抽配对块重算池化 p99；`W7_hooked_diag` 仅诊断描述统计）。`rcc_s6` 与 `W7_hooked_diag` 一律不产性能非劣/收益统计。
- **延迟与吞吐**：各性能层报告吞吐（ops/s 或固定配额完成速率）及延迟 p50/p95/p99（非 W7 层可附 p99.9 与 max，max 标观测极值）。原始逐样本或逐 epoch 记录全部保留进 JSONL。
- **内存与分配账（执行 §3.0 L4 三层分账）**：
  - 候选 `Vec` 值构造计数 = `cap_candidate_created`：**探针放置规则在 OLD 与 NEW 各自的源码位置上对称贴 `Vec::new()` 旁**——在 OLD（pre-RCC，`scheduler.rs:2468` 位于 loop 内）贴在 `:2468` `Vec::new()` 后一行，计 **每次 `Vec` 结构体值构造次数**（OLD 含 stale 重建所以增量 = Phase B 循环轮数）；在 NEW（RCC §2.2.2 代码块，`Vec::new()` 已提升到 loop 外）贴在 loop 外 `Vec::new()` 后一行（§2.2.2 代码块已含该 `fetch_add(1)`），计 **单次调用恒 1 次**。两值对比的正是 L4 的「候选栈值构造次数差」（OLD ≈ Phase B 调用数 + stale 轮数 vs NEW == Phase B 函数进入数），并**明确披露它是栈值构造非堆分配**；
  - **Phase B 函数进入计数 `phase_b_entry_cnt`**（供 W4 地板 `F_pb` 与分层使用）：在 OLD 与 NEW **同一控制流位置**——LP-3 `LoopAction::PrepareCapacity` 分支（`scheduler.rs:2714–2717` 选中 PrepareCapacity 处）各加一个 `#[cfg(test)]` `fetch_add(1, Relaxed)`（位置对称 ⇒ OLD/NEW 同口径统计「进入 Phase B 函数次数」，不受 candidate 在 loop 内还是 loop 外影响）；配合既有 `cap_prepared_outside`（`scheduler.rs:511` 已存在，RCC §2.2.2 中在 B2/B3 尾部每轮递增）区分「进入 Phase B 次数」与「实际完成 B2/B3 备妥的轮次数」；
  - 堆分配侧 = `cap_reserve_calls`（`z-s12` §2.2.2 RCC 代码块中位于 `if candidate.capacity() < target` 块内 `try_reserve_outside_gate` 成功后的 `fetch_add`——**需随 RCC 落地新增到 `ZTestInfra` 的 `#[cfg(test)]` 字段**，`scheduler.rs` 当前 pre-RCC 尚未定义该字段；OLD 侧移植到对应 `try_reserve_outside_gate` 成功后的同一语义位置）、实测前后 `candidate.capacity()` 与安装容量序列、`C_peak_actual × W_ptr`（驻留精确槽位字节）；
  - 堆释放侧 = `cap_drop_probe_ok`（**已存在**于 `scheduler.rs:516`，锁外释放计数）、`cap_drop_probe_fail`（**已存在**于 `:517`，Gate 内释放红线必须 0）；
  - 其余既有探针（**已在分支 `scheduler.rs` 的 `ZTestInfra` 中存在**）：`cap_prepared_outside`（`:511`）、`cap_installs`（`:512`）、`cap_retry_insufficient`（`:513`）、`cap_spare_skips`（`:514`）、`last_candidate_cap`（`:520`）、`last_installed_candidate_cap`（`:522`）、`rebuild_scans`（`:503`）、`l3_enter_cnt`（`:498`）；**§2.2.2 代码块已引用但需随 RCC 实施 commit 补入 `ZTestInfra` 的新 `#[cfg(test)]` 字段**：`cap_candidate_created`、`cap_reserve_calls`；**W5 四账拟随测试 commit 新增**的站点计数器：`reg_notify_cnt`、`cancel_win_notify_cnt`、`every_rearm_notify_cnt`（`N3` 复用既有 `rebuild_scans`）；**W6B/W4 对称拟增**：`phase_b_entry_cnt`（OLD/NEW 同控制流位置）与 W6B `last_install_old_len`（安装 `append` 前 `old_len` 最近值记录槽）。以上全部为 `#[cfg(test)]`，生产构建无字段零指令、不改任何生产函数签名。
  - 候选瞬时聚合 = `Σ candidate_j.capacity() × W_ptr`（由预分配原子槽 `cand_live_cap_by_slot` 在各存活检查点精确求和并记录观测最大值与区间积分，声明检查点性质非数学连续上确界；个数 `K_live ≤ P_peak`）；§3.1 的无条件精确式 vs `H(α)` 条件估算与参考预算规则强制保留。
- **Peak RSS 与 CPU 时间**（进程观测指标，不替代 Vec 槽位精确账）：Windows `psapi!GetProcessMemoryInfo` 的 `PeakWorkingSetSize` 与 `GetProcessTimes`；Linux `/proc/self/status` `VmHWM` 与 `/proc/self/stat` `utime+stime`；macOS `getrusage` `ru_maxrss`——全部只在测试 harness 模块（零三方 crate、零 `std-ext` 依赖变更），独立子进程每 block 隔离测量。
- **非 W7 配对 log-ratio 与 CI**：方向统一「`r` 正数 = NEW 更差/开销更大」：越小越好指标 `r_i = ln(M_NEW_i / M_OLD_i)`，吞吐 `r_i = ln(M_OLD_i / M_NEW_i)`。块汇总指标 `M_i` 取 block 内汇总值（W4 为 20 epoch 聚合吞吐/总计数、W5 为达标块的各站点延迟分布对应分位数——**仅 W5/W1 等每块样本量足够大（每站点每块 ≥8,000 操作）时，块级 p50/p95/p99 本身有充足尾部样本，可对块级指标 `r_i` 做配对 bootstrap；明确披露这与 W7 的区别**：W5 每块单站点已有 ≥8,000 样本故块级 p99 尾部群体充足，而 W7 小块只有 500 故必须池化重算）。CI 用固定种子 `10,000` 次 pair-level percentile bootstrap（目标 `N_PAIRS = 30`，最少 12 对有效块），报 `median(r)` 与 CI。

#### 3.3.4 预注册非劣界限、提升判据与三值裁决表（继承冻结 §9.5，零事后阈值）

阈值与参数全部原样继承冻结 `z-canonical.md` §9.5（`:1341–1350`）：`MDE_log = ln(1.05) ≈ 0.04879`（5%）、有效配对 block **≥12**（默认目标 30，W7 为 20 对块 × 500 = 10,000 原始观测）、**`>15%` 回退规则**（关键主指标点估计劣化 >15% 直接触发强制回退评审）、`G-R52-3` pilot MAD 前置。

**预注册主非劣门指标清单（只有下列指标进入非劣 PASS 裁决；其余探索指标全量如实报告 CI 但不作 PASS 依据）**：
1. **W1** 热路径吞吐（`W1_P1`/`W1_P2`）与 register 提交 p99（须计量窗 `cap_installs == 0` 有效块）；
2. **W2** 各 `(W,P,delay)` 档 deadline overshoot p99 与固定配额吞吐；
3. **W3** 各冻结 `(N,B)` 档安装 Gate hold p99（`O(n)` 安装临界区）与 register p99（**只判同步增长负载表现，不判 stale 收益**；`N=1024` 各档单独判门）；
4. **W4** `W4P_std` 与 `W4P_wide` 的多 epoch 聚合吞吐（及候选堆释放计数 `cap_drop_probe_ok`、reserve 次数 `cap_reserve_calls` 的非劣与提升检验——**仅对满足 `installs/stale/PhaseB` 三事件地板的有效 block 集合计算**）；
5. **W5** `W5_std` 的四站点通知完成延迟 p99 与 register/cancel 提交 p99（**仅对四配额达标且四账对账成立的有效块计算**）；
6. **W6A** 有界 churn 吞吐与生命周期 churn 延迟 p99（只判留存容量下的 churn 表现，不作增长摊销结论）；**W6B** 的 `M_total < C_m` 走**每次实例确定性整数硬断言**（不计入统计 CI 表），阶段耗时同 stage 配对 CI 作为辅助预注册非劣门；
7. **W7** **仅限 `W7_unhooked_gate`** 的 `T_api_stop`/`T_api_close`/`T_worker_exit`/`T_all_workers_joined` 四项 **p99**（10,000 原始样本池化 + 配对块重采样 CI）。**`W7_hooked_diag` 与 `rcc_s6` 被明确排除在任何非劣 PASS 与性能收益宣称之外。**

| 裁决类别 | 判据（`r` 正数 = NEW 更差） | 裁决结果 | 处置规则 |
|---|---|---|---|
| **非劣门（回归门）** | 上述各主非劣门指标 + 各性能层 `C_peak_actual` / 候选聚合字节 / Peak RSS（**不含** `rcc_s6` 与 `W7_hooked_diag`） | `CI_hi(r) ≤ MDE_log` ⇒ **`PASS_NONINFERIOR`** | 只证明统计与实际意义上非劣于 OLD |
| 非劣门失败 / 结构或正确性红线失败 | `CI_lo(r) > MDE_log` 或点估计劣化 `> 15%` 触发回退线；或任何实例破 `M_total < C_m`、硬红线/不变量 | **`FAIL`**（点估计 `>15%` 标注 `REVERT_REVIEW`；结构违例标注 `CORRECTNESS_FAIL`） | 必须优化或回退；不得以 CI 绿、正确性其他项绿或别项内存好为由合并 |
| 非劣门未定 | CI 跨过 `MDE_log` 上界但未满足失败条件 | **`INCONCLUSIVE`** | 保持 `BLOCKED`、绝不改标 PASS；仅允许按采数前一次性授权的预注册规则追加配对至预设上限 `N_MAX_PAIRS = 60`（W7 则为追加至预设上限块数并同步保证总样本规则一致），仍跨上界 ⇒ 最终维持 **`INCONCLUSIVE`** 上报 |
| 负载事件地板/配额未达且补采超限 | `INVALID_WORKLOAD` 尝试占比 >25% 或有效配对 <12（或 W7 有效观测未达规定量） | **`INCONCLUSIVE_NO_EVENT`** | **绝不标 PASS 或宣称收益**，归档全部作废块 manifest 与原因 |
| **提升主张**（如「RCC 更快/更少堆释放」） | 欲宣称某指标改善 | 必须 `CI_hi(r) < 0` **且** `abs(median(r)) ≥ MDE_log`（W7 p99 则用配对块 bootstrap 分布的 `CI_hi(r*) < 0` 且 `abs(r_point) ≥ MDE_log`）⇒ `PROVEN_IMPROVEMENT` | 非劣成立但无显著提升证据 ⇒ 只准标 **`NONINFERIOR_NO_PROVEN_GAIN`**；禁止因算法上少了重建就口头宣称更快 |
| 零膨胀计数格 | 两侧计数全为 0 的格 | **`NO-EVENT`** | 按 §9.5 不入 CI 分母并登记 manifest |
| 资源预算超限 / OS spawn 失败（部分 spawn 确定性清理已完成且未触红线 1） | 实测或投影容量/线程数突破冻结 `budgets`（`PROFILE_INVALID_RESOURCE_BUDGET`），或预算内 `OS_SPAWN_ERR` | **`INCONCLUSIVE_RESOURCE_LIMIT`**（预算超限时同时 `profile_budget_status = PROFILE_INVALID_RESOURCE_BUDGET` 作废整个 `profile_id`） | **绝不标 PASS/提升，也不判 RCC `FAIL_CORRECTNESS`**；预算超限不得用 25% 补采洗白（须预注册前改参新 `profile_id`），`OS_SPAWN_ERR` 单独 `≤10%` 替换上限；清理失败/残留非零按红线 `FAIL_CORRECTNESS` |
| **硬正确性/生命周期红线** | Gate CS `Δalloc/Δdealloc == 0`、`cap_drop_probe_fail == 0`、非注入 `l3`/`panic` 增量 0、invariants 全真、worker 退出符合预期、`W6B` 每实例 `M_total < C_m` | 任一破 ⇒ **立即 `FAIL`** | 一票否决，不记 `INCONCLUSIVE`，不允许重跑洗掉 |
---

## 4. 确定性测试、既有旧测试改写与定向变异计划（仓库集成测试为准）

> 全部计划均用 `dock`/`Barrier`/`Condvar`/`OnceLock` 握手精确构造交错，**禁止用 `sleep` 猜竞态**；超时（如 `wait_entered` / `recv_timeout`）**只能作为测试失败保护，绝不作为「超时后 stop worker」的 RCC 成功断言**（对齐裁决稿 §5）。在实现合入仓库并通过前，全部标记 `PENDING / UNVERIFIED`。下列测试与调整在**获批后的测试 commit** 中单独提交（与生产实现 commit 分开）。

### 4.1 裁决稿要求的 9 项 RCC 必测

> **全局防自任 owner 与防空测前置（对 `rcc_1`..`rcc_9` 及 `rcc_s*` 全适用）**：源码 `:2633–2636` 决定 LP-1 中只要 `g.timer_owner.is_none()`，当前 worker 就先摘自身表槽并自任 `timer_owner`（进 LP-2），即便 `len == capacity` 也不会进 LP-3 `PrepareCapacity`。因此：① 凡通过真实 `spawn_worker()`/`worker_loop` 驱动 contender 进入 LP-3 Phase B 的测试（`rcc_3`、`rcc_5`、`rcc_6` 等），**必须在 spawn contender 前预置一个非 contender 自身的 `timer_owner`**（本组统一用预创建的非线程 fixture `timer_owner` 节点：`role = TimerOwner`、`wait_slot = SLOT_NONE` 不在 `waiters`、`owner_armed = true`、`g.backup = None`、`handle` OnceLock 不发布句柄使 `unpark_node` 安全 no-op，强引用由 `keep_owner` 持有——该拓扑满足 `owner_out_of_table` 与 `INV-BACKUP` 的 `None` 分支）；或明确写「裸测试线程直调 `prepare_waiter_spare`」绕过 LP-1 角色分派（`rcc_1`/`rcc_2`/`rcc_4` 用裸线程直调）。② **防空测正向事件断言**：生存/重试类测试必须断言预期的 Phase B 进入与 stale 事件**确实以正数发生**（如 `cap_retry_insufficient` 增量 ≥ 规定轮数、`cap_prepared_outside` ≥ 预期进入数），绝不允许一个「worker 根本没进 Phase B、原地空转」的实现靠「最后还活着」蒙混过关。


| ID（拟名） | 验证目标 | 精确构造与判别断言（零 sleep） | 对应可杀变异 |
|---|---|---|---|
| `rcc_1_repeated_stale_b4_then_success` | 1. Repeated stale B4 → success | 裸测试线程直调 `prepare_waiter_spare`（不经 LP-1 角色分派），用 §4.4.1 的确定性原语 `force_one_stale_round` 做**恰好 4 轮** stale：每轮 C 停在 `H_RESERVE_DONE` 后由竞争者 D 在 Gate **外** reserve 并经 `prepare_waiter_spare` 安装扩容（Gate 内仅 `append`+`swap` 零分配）、再用真实 push 协议把 spare 填满至 `len == capacity`、主线程验算 `C_cand < growth_target_checked(Cap_now, Cap_now).unwrap()` 后放行 C 进 B4 判 stale 并停在锁外 `H_STALE`。第 5 轮停止 D 干预放行。 | **`cap_retry_insufficient` 增量精确 == 4**（正向证明 4 次 stale 真发生，防空测）；随后安装成功（C 侧安装导致 `g.waiters.capacity()` 增大且 ≥ 当时 `required_growth`，`cap_installs` 增加），既有元素按 `Arc::ptr_eq` 前缀原序不变、INV-SLOT 与 `check_gate_invariants()` 全真，`cap_candidate_created` 增量 == 1，C 线程正常返回未退出。 | stale 后错误退出、B4 不查几何门槛 |
| `rcc_2_no_candidate_churn` | 2. No candidate churn | 与 `rcc_1` 相同的 4 轮 `force_one_stale_round` 锁步（裸线程直调 `prepare_waiter_spare`，所有竞争者线程在静止核对窗口前均已返回/filler 已由主线程同步 push 完，无后台释放干扰 `cap_drop_probe_ok` 全局计数）。 | 全程 `cap_candidate_created`（栈 `Vec` 值构造计数）增量**恒 == 1**（证明一次 prepare 内未因 stale 重建 `Vec` 对象）；`cap_reserve_calls` 每轮增量满足 `== (cand_cap_before < target) as usize` 强等价；实测 `candidate.capacity()` 序列单调不减；每两次 stale 之间的**静止核对窗口**内 `cap_drop_probe_ok` 增量 **== 0**（证明 stale 分支未释放任何候选 backing；堆释放只发生在最终安装换出旧 backing 后的那一次锁外释放），`cap_drop_probe_fail == 0`。 | stale 分支 drop candidate / 重新 `Vec::new()`（对应堆释放数或创建数偏离） |
| `rcc_3_single_real_contender_survives_repeated_stale`（原名 `rcc_3_one_worker...` 已废弃，见 §4.6.3） | 3. Single real contender survival after repeated stale（**单一真实 contender 在多轮 stale 后存活**——不是「无预置 owner 的单 worker Scheduler」） | **精确角色与线程账**：Scheduler 只有 **1 个真实 OS worker 线程 `W_threads = 1`**（contender C，由真实 `sched.spawn_worker()` 创建、在真实 `worker_loop` 中跑）；但 `g.timer_owner` **预置为一个非线程的 fixture owner 节点**（`role = TimerOwner`、`slot_of = None`、`owner_armed = true`、`handle` 未发布句柄、`g.backup = None`，强引用存 `keep_owner`，**不是 C 自己**）⇒ C 在 LP-1 因 `timer_owner.is_some()` 不自任 owner、`is_owner=false`、`is_backup=false` 走 LP-3。表内预置 `C_init` 个非线程 fixture `WorkWaiter` 填充节点（ID 与 C 及彼此不同、`wait_slot == i`、`keep` 持有强引用）使初始严格 **`len == capacity == C_init`**，启动前布防 C 的 `H_STALE` 锁外钩子后 `spawn_worker`。随后主线程按 §4.4.1 `force_one_stale_round` 为 C 制造 **4 轮**真实 stale（C 在 `H_STALE` 逐轮确认，竞争者 D 在 C 停 `H_STALE` 期间跑完并返回），第 5 轮不再干预。 | ① **正向事件前置**：4 轮后 `cap_retry_insufficient` 增量 **≥ 4**（证明 C 真经历了多次 stale，而不是从未进 Phase B 空转）、`cap_candidate_created` 增量 == 1、`l3_enter_cnt` 与 `panic_count()` 增量为 0；② **同一 OS 线程存活**：C 未提前退出（仍处于 Phase B 循环/随后正常服务而非 `Role::Exited`），`!sched.is_closed()`；③ 第 5 轮放行 C 安装收敛后，注册 1 个即时任务（`try_after(Duration::ZERO, cb)`，回调内记录 `CURRENT_WORKER_ID` 到原子变量并递增执行计数）：断言任务被执行、**回调执行者 `CURRENT_WORKER_ID == Some(C.node.id)`** 且执行次数恰为 **1**（因为 C 是全实例唯一活着的 OS worker 线程，亲自完成点火即证明是同一个 contender OS 线程存活并执行工作）。最后 `close()` 并 join 返回 `Ok`。 | stale 分支触发退出/panic/`close()`；候选未保留；旧退役逻辑复活 |
| `rcc_4_many_worker_synchronized_burst` | 4. Many-worker synchronized burst | **确定性夹具（完整规格见下方 §4.1.1）**：Scheduler **0 后台 worker**；`g.waiters` 预置为**精确满表 `len == capacity == C_init`**（fixture 强引用保存在主线程 `keep`）；`K` 个 ID 互不重叠、不在表内的 contender 裸线程各持独立节点直调 `prepare_waiter_spare`；在 Phase B **reserve 后、B4 前**用「`mpsc`/`Condvar` 计数到齐闸」保证**收齐 K 个到达信号前任何人不得进入 B4**。主线程 `wait_timeout_while` 等到 `arrived == K` 才统一放行（超时置释放+失败位唤醒全部线程后判失败，绝不作成功判据）。断言：`C_init` 个 fixture 指针经 `Arc::ptr_eq` 验证原序槽位前缀不变、`K` 个 contender 全部无重复入表、总 `len == C_init + K`、INV-SLOT 与 `check_gate_invariants()` 全真、capacity 单调不减、Gate CS `Δalloc == 0 && Δdealloc == 0`；结束后从 Gate `pop` 清空并锁外释放全部 fixture。 | 并发安装竞态、INV-SLOT 破坏、fixture 前缀顺序被改动 |
| `rcc_5_stop_close_during_retry` | 5. Stop/close during retry | **预置非线程 fixture `timer_owner`**（同 `rcc_3` 拓扑，避免 worker 自任 owner 进不了 Phase B），真实 `spawn_worker` contender C 在 `cap_prep` 锁外钩子窗内先完成 **≥1 轮**真实 stale（确认 C 处于追赶循环中）；随后对一组执行目标 `WorkerHandle` stop（先 `wh.thread.take()` 保留原始 `JoinHandle` 再 `drop(wh)` 触发真实 P4′），对另一组（**独立新建实例**，因 close 不可逆）执行 `sched.close()`，释放测试钩子后 join。 | **正向前置**：动作前 `cap_retry_insufficient` 增量 ≥ 1；动作后 C 下一次 B1/B4 权威重验证立即见 `stop`/`closed_g` **正常返回 `()`**、动作后 `cap_retry_insufficient` **不再增加**，candidate 在释放 Gate 后锁外释放（`cap_drop_probe_fail == 0`），线程走 `ExitNormal` 经 P6′ 后原始 `JoinHandle::join()` 返回 `Ok(())`（不用公开 `WorkerHandle::join()` 做单 worker stop 测试），动作完成后 `park_entry_count` 增量 == 0（不重新进入 park）。 | B4 忽略 closed/stop 重验证、锁内 drop、stop 后仍入 park |
| `rcc_6_reserve_failure_distinct_from_stale` | 6. Reserve failure | 使用**真实 `worker_loop` 线程 + 预置非线程 fixture `timer_owner`**（保证 C 走 LP-3 Phase B 而非自任 owner；布防钩子确保注入时无其它并发 reserve 抢一次性令牌）或 `rcc_s4` 同款锁外静止窗口，使用**现码已有** `reserve_overflow_inject = true`（把 target 置 `usize::MAX` 触发真实 `try_reserve_exact` `Err(CapacityOverflow)`，零大内存压力）注入一次失败。非 `CapacityOverflow` 的分配器 `AllocError` 注入包装属可选扩展，未实现前不冒充已覆盖。 | 走既有 L3：C 先 `drop_vec_after_gate_release` 在锁外释放 candidate 再 `panic_waiter_reserve_failed()`，L3 捕获 → `run_p6_prime_safe` → `resume_unwind`；断言 join `Err` 的 `&'static str` payload 精确等于 `"scheduler waiter backing try_reserve_exact failed (CapacityOverflow/AllocError)"`、`l3_enter_cnt` 增量 **恰为 1**、`cap_retry_insufficient` 在注入调用上**增量 == 0**（未把 reserve 失败当 stale 重试）、`cap_drop_probe_fail == 0`、Gate `!is_poisoned()`。 | reserve Err 被当成 stale 继续循环 / 吞掉 / 锁内 drop |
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
| M-R3 | stale B4 分支返回退出信号 / 调 `close()` / `panic!`（退役或关闸路径） | `rcc_3`（`rcc_3_single_real_contender_survives_repeated_stale`：真实 contender 4 轮 stale 后仍存活且亲自点火回调）、`rcc_1` |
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

<!-- MASTER-REGISTRY:BEGIN -->
### 4.6 跨文档唯一测试与工作负载总登记表（Master Registry）与取代/闭环对照表

> **唯一正典与可复现校验（Item 7）**：本节由已入库的 `registry/canonical_registry.json` 经 `registry/render_registry.py` 渲染，非手工维护。PR #338 描述中的注册表块、本文件 §4.6 块与 `pr338-registry-block.md` 在 `<!-- MASTER-REGISTRY:BEGIN/END -->` 标记之间**逐字节相等**；`z-337` 末尾闭环表与下文 §4.6.4 同出自 `closure_rows`。
> **离线复现命令**：`python docs/audit/design/337-wake-protocol/registry/render_registry.py`（校验所有标记块字节一致与 CD-4 状态一致并打印 SHA-256）；加 `--check --live-pr` 可额外经 `gh` 拉取线上 PR #338 正文做逐字节比对。本表内 RCC 基准矩阵测试/负载 harness 均 **`PENDING / NOT IMPLEMENTED`（RCC 未实现、未合入）**；候选 Z Wake Gate 本体与 CD 确定性测试已实现并通过。CD-1..CD-4 已由维护者于 2026-12-24 逐项 **`APPROVED`**（见 `z-s9` §6）；macOS CI 按豁免记 `WAIVED_NOT_RUN_RESOURCE_LIMITATION`。

#### 4.6.1 计划测试函数与实例唯一登记表

| 分组 | 测试函数全名 / 唯一 ID | 对应验收项 | 子实例 / 锁步要点摘要 | 实例数 | 定向变异映射 |
|---|---|---|---|---|---|
| RCC 基础 | rcc_1_repeated_stale_b4_then_success | RCC 9 必测 1 | 裸线程直调 prepare_waiter_spare + §4.4.1 force_one_stale_round 4 轮后收敛，单实例 | 1 | M-R3 / M-R4 / M-R11 |
| RCC 基础 | rcc_2_no_candidate_churn | RCC 9 必测 2 | 同 rcc_1 四轮确定性 stale；静止窗口 drop 探针与 cap_candidate_created 对账，单实例 | 1 | M-R1 / M-R2 / M-R14 |
| RCC 基础 | rcc_3_single_real_contender_survives_repeated_stale | RCC 9 必测 3（已改名） | 1 真实 OS worker contender C + 非线程 fixture timer_owner + C_init 个 fixture WorkWaiter 满表；4 轮 stale 后同一 C 线程亲自执行回调 | 1 | M-R3 / M-R3b / M-R11 |
| RCC 基础 | rcc_4_many_worker_synchronized_burst | RCC 9 必测 4（§4.1.1） | 0 后台 worker + 精确满表 fixture + K=32 Condvar 到齐闸，单实例 | 1 | M-R8 等（§4.1 行） |
| RCC 基础 | rcc_5_stop_close_during_retry | RCC 9 必测 5 | 预置 fixture timer_owner + 先完成 ≥1 stale 证实处于追赶后再 stop 或 close；2 子用例（stop/close）各用全新实例 | 2 | M-R12 / M-R7 |
| RCC 基础 | rcc_6_reserve_failure_distinct_from_stale | RCC 9 必测 6 | 真实 worker_loop + 预置 fixture timer_owner 进入 Phase B；复用 reserve_overflow_inject 注 Err，断言 L3 恰 1 次 | 1 | M-R6 / M-R13 |
| RCC 基础 | rcc_7_arithmetic_overflow_b1_and_b4 | RCC 9 必测 7 | 纯函数边界 + B1/B4 两处 None 分支子相位（各用全新实例，释放 Gate 后 panic 不毒化锁） | 2 | M-R5 |
| RCC 基础 | rcc_8_drop_and_alloc_outside_gate | RCC 9 必测 8 | 混合 stale/安装/早退负载全程开启 Gate CS 分配探针与 TLS drop 探针，单实例 | 1 | M-R7 |
| RCC 基础 | rcc_9_generation_and_workerid_boundaries | RCC 9 必测 9（交叉映射条目） | 交叉映射条目：实际执行实例计入下方 C1/C2 行，此处实例数记 0 不重复计数 | 0 | M-R10 |
| A 持续争用 | rcc_s1_repeated_stale_retains_one_candidate | 07:43 A.1 | 单实例 4 轮连续 stale + B2 逐轮强等价断言 | 1 | M-R1/M-R2/M-R4/M-R11/M-R14 |
| A 持续争用 | rcc_s2_worker_population_preserved_across_stale | 07:43 A.2 | 单实例 stale-only 静止窗口 + 放行收敛阶段 | 1 | M-R3 / M-R11 |
| A 持续争用 | rcc_s3_stop_close_at_b1_reserve_and_pre_b4 | 07:43 A.3 | 6 子用例（3 锁外钩子点 × stop/close），各用全新实例 | 6 | M-R12 / M-R7 |
| A 持续争用 | rcc_s4_reserve_error_during_catchup_fails_visible_once | 07:43 A.4 | 单实例先 ≥2 stale 再注 reserve Err（真实 worker_loop L3） | 1 | M-R6 / M-R13 / M-R7 |
| A 持续争用 | rcc_s5_converges_when_growth_quiesces_and_counter_not_limit | 07:43 A.5 | 单实例 m=8 轮几何 stale（4→1024 槽）后竞争静止收敛 | 1 | M-R3 / M-R3b |
| 诊断压测（非性能层） | rcc_s6_w4_lockstep_diagnostic_stress | 原 W4-lockstep 归口 | 单实例 B=8、m=64 轮锁步（无 2ms 节拍睡眠），只报非时间计数/容量/生命周期 | 1 | M-R1 / M-R2 / M-R3 |
| B 组合交错 | wrc_1_notify_after_b1_before_b4 | B 第 1 行 | 单实例；LP-1 State④ + sticky unpark 真实机制断言 | 1 | M-R12 / M-W1 |
| B 组合交错 | wrc_2_notify_at_reserve_boundaries | B 第 2 行（边界夹逼） | 2 子相位 H_B1_DONE / H_RESERVE_DONE 各用全新实例 + §4.5.2.1 等价证明 | 2 | M-W1 / M-R12 |
| B 组合交错 | wrc_3_owner_handoff_during_stale_retry | B 第 3 行 | 单实例；外部真实 owner LP-2 pop 交接 | 1 | M-R11 / M-W3 |
| B 组合交错 | wrc_4_backup_activation_while_candidate_retained | B 第 4 行 | 单实例；真实 reconcile_backup 选举 | 1 | M-R8 / M-W4 |
| B 组合交错 | wrc_5_stop_during_reserve_or_before_b4 | B 第 5 行 | 3 停靠点子相位（H_B1_DONE/H_RESERVE_DONE/H_PRE_B4）各用全新实例 | 3 | M-R12 / M-R7 |
| B 组合交错 | wrc_6_close_during_reserve_or_before_b4 | B 第 6 行 | 3 停靠点子相位（H_B1_DONE/H_RESERVE_DONE/H_PRE_B4）各用全新实例 | 3 | M-W2 / M-R7 |
| B 组合交错 | wrc_7_spurious_wake_during_growth | B 第 7 行 | 单实例；park_fault 真实虚假唤醒 + pre_lp1_dock 与并发增长 | 1 | M-W5 / M-R3 |
| B 组合交错 | wrc_8_cancel_reclaim_concurrent_with_growth | B 第 8 行 | 单实例；真实 cancel CAS + reclaim 重建锁步 | 1 | M-W6 / M-W7 / M-R12 |
| B 组合交错 | wrc_9_combined_four_way_schedule | B 复合调度要求 | 1 个测试函数内含 2 个全新实例变体：wrc_9_variant_stop_close、wrc_9_variant_close（各 8 轮五步 S1a..S1e） | 2 | M-R11 / M-R12 / M-W1 / M-W3 |

**交叉引用的其它组（独立维护在 `z-337` 正典章节，不混入上方 24 条目 / 36 实例合计以免重复计数）**：

| 组 | 测试函数与计数口径 | 规范出处 | 当前状态 |
|---|---|---|---|
| C1 generation 溢出 | `z_gen_1_boundary_normal_increment`（1 函数/1 实例）、`z_gen_2_real_abort_subprocess`（1 父测试函数，子进程数 = `z-337` C1.4 上下文矩阵行数）、`z_gen_abort_child_entry`（1 子进程入口测试函数，由父进程 `--exact` 拉起） | 见 `z-337` C1.4 | PENDING / UNVERIFIED |
| C2 WorkerId 耗尽 | `z_wid_1`（1 测试函数 / 1 实例） | 见 `z-337` C2.5 | PENDING / UNVERIFIED |
| Wake Gate 既有必测 | 沿用 `z-canonical` 第 8 章与 `z-337` C4 对照表所列既有测试与变异（非本轮新增，不重复计入下表新增测试函数总数） | 见 `z-337` C4 与 `z-s12` §4.3 M-R9 | 既有测试已存在；本轮未改 |

- **计数与命名硬约束**：① B 组合矩阵严格为 `wrc_1`..`wrc_9` 共 9 个测试函数、15 个独立实例（`wrc_9` 内含 `wrc_9_variant_stop_close` 与 `wrc_9_variant_close` 两个内部实例变体，全文不存在其它 `wrc` 编号）；② A 组 `rcc_s1`..`rcc_s5` 为 5 个验收测试函数，外加性能外诊断压测 `rcc_s6_w4_lockstep_diagnostic_stress` 共 6 个函数 / 11 实例；③ `rcc_1`..`rcc_9` 共 9 个编号，其中 `rcc_3` 唯一有效名为 `rcc_3_single_real_contender_survives_repeated_stale`，`rcc_9` 作为映射条目实例计 0。④ 全部新增测试均为 `PENDING / UNVERIFIED`（未实现、未验收），在获批后的独立测试 commit 落地并通过门禁前不得标绿。

#### 4.6.2 预注册负载与工作负载唯一登记表（全部未实现、未采数、采数 `BLOCKED-BY-AUTH`）

| 负载层 / 子负载 | 冻结 Profile ID 与参数 | 关键参数与线程核算摘要 | 证据角色（性能门 vs 诊断/结构审计） | 样本量与统计口径 | 有效性地板 / 机器可读作废规则 |
|---|---|---|---|---|---|
| W1 `hot_uncontended_no_growth` | `W1_P1` (`W_threads=1, P_prod=1`)；`W1_P2` (`W_threads=4, P_prod=8`) | 预热容量 ≥64 保持 len<capacity；H_harness=1 | 性能非劣门（无增长热路径） | ≥12（目标 30）配对 block × 3s 计量窗；块级配对 log-ratio CI | Gate CS Δalloc/Δdealloc=0 硬红线；计量窗 cap_installs 增量==0 方为本层有效 block |
| W2 `low_worker_count` | `W2_a` (`W=1,P_prod=2`)、`W2_b` (`W=1,P_prod=8`)、`W2_c` (`W=2,P_prod=8`)、`W2_d` (`W=4,P_prod=8`) | W_threads 为全实例 worker 总数（1 owner 在表外）；SystemClock + 真实 OS worker；H_harness=1 | 性能非劣门（低 worker 负载） | 每档 ≥12（目标 30）配对 block，每 producer 固定 Q_ops 工作量；块级配对 CI | 完成规定 Q_ops 且 deadline overshoot/吞吐统计完整；红线失败即 FAIL |
| W3 `many_workers_sync_growth` | `(N,B)` 冻结对：`(4,8),(8,8),(16,16),(64,32),(256,64),(1024,64)`；另列超包线纯增长档 `(1024,1024)` | 配对 `(N,B)` 全真实 OS worker、零 fixture：`C_init`（首满表实测 `capacity`）须落 `[N, 2*N]`，非 owner 入表数 `N_actual = C_init`，`W_threads = C_init + 1 + B` 恒定（`t0` 前全部预 spawn 完成并释放 latch，计量窗内零 spawn 零 join），`P_prod = 4` 外部 producer、主控线程 1（`H_aux = 0`）；预注册冻结资源上界（ubuntu-latest 与 windows-latest 同值，OLD/NEW 严格相同，采数前冻结）：`(4,8)`→`C_init_max=8`、`W_threads_max=17`、`T_process_bound_max=22`、`C_cap_max=112`；`(8,8)`→`C_init_max=16`、`W_threads_max=25`、`T_process_bound_max=30`、`C_cap_max=128`；`(16,16)`→`C_init_max=32`、`W_threads_max=49`、`T_process_bound_max=54`、`C_cap_max=192`；`(64,32)`→`C_init_max=128`、`W_threads_max=161`、`T_process_bound_max=166`、`C_cap_max=448`；`(256,64)`→`C_init_max=512`、`W_threads_max=577`、`T_process_bound_max=582`、`C_cap_max=1344`；`(1024,64)`→`C_init_max=2048`、`W_threads_max=2113`、`T_process_bound_max=2118`、`C_cap_max=4416`；`(1024,1024)`→`C_init_max=2048`、`W_threads_max=3073`、`T_process_bound_max=3078`、`C_cap_max=8256` | **仅同步几何扩容、Gate hold/wait 与线程核算证据**（**不宣称 stale-B4 争用证据**，N=1024,B=N 首装腾出 N 个 spare 而剩余 N−1 人填不满） | 每档 ≥12（目标 30）配对 block；报告 Gate hold/wait、安装 old_len 与描述性 stale/install 计数 | 零新增 stale 地板（`cap_retry_insufficient` 与 `cap_installs` 仅描述性记录）；新增 **spawn 前资源预算硬门**：全部容量与线程预算检查均在未计时 setup 内、`t0` 前逐批执行（每批 spawn 前核对 Gate 锁内 `capacity <= C_init_max`、投影 `W_threads` 与 `T_process_bound_event_counted` 不超上限，超则零新增 spawn 直接走统一确定性清理）；`t1` 计量结束核对实测 `C_peak_actual <= C_cap_max`（安装探针记录峰值，不额外在计时窗内轮询 Gate）；任一预算上限被突破 ⇒ 块判 **`INCONCLUSIVE_RESOURCE_LIMIT`** 且 `profile_budget_status = PROFILE_INVALID_RESOURCE_BUDGET`（**该 `profile_id` 整体作废、禁止用 25% 补采洗白、不进 CI**）；预算未超但 OS `spawn` 中途 `Err` ⇒ 完成确定性清理且 `outstanding_unjoined == 0` 后判 **`INCONCLUSIVE_RESOURCE_LIMIT`**（`OS_SPAWN_ERR`，**不判 FAIL_CORRECTNESS**、不占 25% 名额、替换占比单独 `<=10%` 上限）；凡进入部分 spawn 清理的子进程由外层脚本立即销毁不复用，替换块另起全新子进程 |
| W4 `multi_epoch_growth_stale_contention`（W4-free 多全新实例 epoch，实测 C_init 由 pre-freeze pilot 冻结） | `W4P_std`（`C_target=64`，pilot 实测冻结可达 `C_init` 整数且须落在 `[32,128]`；`N_pool=448` 非 owner worker + 1 owner ⇒ `W_threads_init=W_threads_peak=449`；`B_wave=16`）；`W4P_wide`（`C_target=128`，冻结 `C_init` 须落在 `[64,256]`；`N_pool=896` 非 owner worker + 1 owner ⇒ `W_threads_init=W_threads_peak=897`；`B_wave=32`） | `W4P_std`（`C_target=64`，冻结 `C_init ∈ [32,64]` 或 pilot 在预算内实测可达整数且落 `[32,128]`；`N_pool=448` 非 owner worker + 1 owner ⇒ `W_threads_init=W_threads_peak=449`；`B_wave=16`，预注册并发 Phase-B 需求 `B_min_std=16` ⇒ 硬 stale 阶段人口预算 `C^(k) <= N_pool - B_min = 432`）；`W4P_wide`（`C_target=128`，冻结 `C_init ∈ [64,256]`；`N_pool=896` + 1 owner ⇒ `W_threads=897`；`B_wave=32`，`B_min_wide=32` ⇒ 硬预算 `C^(k) <= 864`）。`profile_id` 统一编码 `..._C<C_init>_NP<N_pool>`；1 个表外 `timer_owner`；`P_prod`（std=8 / wide=16）与主控线程 1 显式分列；所有 `N_pool` 个非 owner worker 在 epoch `t0` 前预 spawn 完毕（其中 `C_init` 个在初满表、其余阻塞在 pre-loop start latch），计量窗内零 spawn 零 join；冻结资源上界（两 runner class 同值、两臂相等）：`W4P_std` `W_threads_max=449`、`T_process_bound_max=458`、`C_cap_max=1792`；`W4P_wide` `W_threads_max=897`、`T_process_bound_max=914`、`C_cap_max=3584` | 自然竞争性能层（W4-free：释放进 worker_loop 后 `cap_prep_barrier=None`、全部 SettleGate 撤防、`cap_prep_once=false`，Phase B 内零阻塞钩子；主张多 epoch 增长与真实竞争非劣） | 每实例 epoch 固定时长 `T_epoch=1000ms`，按预注册时刻 `τ_r = 50ms×r`（`r=0..15`，共 16 波）从 pre-loop latch 定时定量释放 `B_wave` 个 worker（首波在 `t0` 释放，初态 burst 数 `B_ep=B_wave`；std 共放 `16×16=256` 个 held worker，wide 共放 `16×32=512` 个，均 ≤ `N_pool - C_init` 保证 latch 池充足）；聚合 1 个 epoch 的 20 实例/或 20 epoch 块级指标（块 = `E=20` 个新实例 epoch 聚合），目标 `N_PAIRS=30`（≥12）配对块，块级配对 log-ratio + pair bootstrap CI | 先验事件地板按块级（`E=20` epoch）冻结：`cap_installs` delta≥40、`stale_eligible_sum`≥20（**只计合格阶段 stale**）、`phase_b_entry_cnt`≥200；**固定池人口硬约束（禁止 latch 波次超池补人）**：每一被宣称产生 stale 的容量阶段 `k` 必须满足 `C^(k) <= N_pool - B_min` **且** `C^(k) <= R_released`（累计 latch 放行非 owner 数），不满足即标记 `pool_budget_ok=false`、该阶段/epoch stale **不得计入 `stale_eligible_sum` 地板**（另记 `excluded_stale_pool_budget`）；`stale_event_ledger` 逐事件记录 `N_pool`/`C_stage`/`len`/`capacity`/`phase_b_contenders`/`refill_workers`/`R_released`/`budget_ok` 并由解析器机器核验，计入地板的事件不满足不等式即判解析失败；需更大容量阶段时只能在预注册前增大真实 `N_pool`、重算 `W_threads_max`/`T_process_bound_max` 并另立带新 `NP<N_pool>` 的新 `profile_id` 重跑 pilot；pre-freeze pilot ≥12 块要求三块地板（`installs`/`stale_eligible_sum`/`Phase B`）块均值均 ≥ `3×` 地板，不达标正式采数前改参重立 `profile_id`；正式块地板未达判 `INVALID_WORKLOAD`（≤25% 上限，全新子进程重配） |
| W5 `notification_heavy_during_growth`（四站点配额 + 站点级独立四账对账） | `W5_std`：`P_prod=16` 闭环 producer、`K_every=32` 个 period=50ms `try_every` 周期任务（全部在基线快照前创建并持 `TaskHandle` 于向量中防 Drop）、并行小档增长压力 `N=64,B=32`；`P_prod`/`W_threads`/`H_harness=1` 在 manifest 分列 | 精确配额（先验最小工作量门）：`Q1=8000` 次成功 register（`try_after` Ok）、`Q2=8000` 次 producer 赢家的 `cancel`（另加墓碑喂料 cancel，均进 N2 站点总账）、`Q3=200` 次喂够 ≥32 墓碑且 `resident×4≥total` 的真重建（`rebuild_scans` 核账）、`Q4` 期间自然发生足量 Every 重臂；`K_every` 在 t0 基线快照前全部创建完成，利用首触发期限 50ms 地平线且断言 `every_cb_started==0` 取得零重臂静默基线 `(gen0, c0_1..c0_4)` | 增长期通知完成延迟与四站点代数对账非劣（增长量本身不作无限增长宣称） | 每块四站点最小配额 `Q1/Q2` 达标且四账恒等成立；目标 `N_PAIRS=30`（≥12）配对块，块级指标配对 CI（每站点每块样本数千级，块级 p99 尾部充足，见 §3.3.3） | 四个 `notify_four_sites` 调用点各自独立 `#[cfg(test)]` 站点计数（不改生产签名）：N1=`:1089` `reg_notify_cnt`（覆盖 `try_after` 与 `try_every` 共用 `register` 的全部成功准入，另断言窗口内 `Q1` 返回值交叉核对）、N2=`:1554` `cancel_win_notify_cnt`（含 `:1589` Drop `cancel_inner(false)` 赢家的全部站点 2 通知）、N3=既有 `rebuild_scans` delta（`:1379` 与 `:1394` 重建出口一一对应）、N4=`:1198` `every_rearm_notify_cnt`；`Q1..Q4` 是工作量地板不与 `N_i` 强行画等号；`t1` 先 join 全部 producer、cancel 全部 `K_every` 句柄并等 Gate 锁内 `(g.generation,N1..N4)` 两次快照（间隔 100ms）逐位相等取得静默线性化点 `t1`；硬断言 `N1+N2+N3+N4 == g.generation(t1)-g.generation(t0)`，由实现漏通知/重通知导致不符判 `FAIL_CORRECTNESS` |
| W5 `notification_heavy_during_growth` | `W5_std` (P_prod=16 闭环 producer；K_every=32 个 period=5ms 周期任务；并行小档增长压力 N=64,B=32) | 每块四站点配额先验冻结：Q1=8000 次成功 register（Ok 返回）；Q2=8000 次**赢家的 cancel**（`cancel()==true` 才计，幂等重复取消不计！）；Q3=200 次真重建回收（每次先喂 ≥32 个墓碑满足 TOMBSTONE_FLOOR=16 且 resident×4≥total，`rebuild_scans` 增量核账）；Q4=8000 次 Every 重臂（由 `:1198` 调用点旁纯 `#[cfg(test)]` 计数器 `every_rearm_notify_cnt` 独立实测，不改生产函数签名；N4 不由减法倒推） | 性能非劣门（四站点通知混合负载，禁止把未触发的站点算作覆盖） | 每块跑至四配额齐或 30s 失败保护上限；≥12（目标 30）配对 block；块级配对 CI | 四配额 N1≥Q1,N2≥Q2,N3≥Q3,N4≥Q4 全满足且 N1+N2+N3+N4==Δg.generation（四路独立计数对总 generation 差做非恒等式对账） 才为有效 block；任一未达且无红线=INVALID_WORKLOAD |
| W6B `large_waiter_pop_staircase_growth`（按实测容量驱动的确定性单调阶梯，取代名义 P_stage） | `W6B_cap6`（主预注册档：计划安装次数 `J_plan=6`、共 7 个实测容量水平 `C_0..C_6`，起始实测容量 `C_0_actual` 由 setup 实测且须落在 `[4,8]`（名义期望 4，由首次安装 `MIN_WAITER_CAPACITY=4` 起算），要求配对 OLD/NEW `C_0` 相等）；可选超包线 `W6B_cap8`（`J_plan=8`）仅当独立 pilot 通过后才另立启用 | `W6B_cap6`（`J_plan = 6` 个安装阶段，主预注册档；起始 `C_0_actual` setup 实测且落在 `[4,8]`，须与配对侧相等）；预注册逐阶段容量上限 **`C_STAGE_MAX = [8, 32, 64, 128, 256, 512, 1024]`**（`j=0..6`），实例线程与进程预算上限 **`W_threads_max = 1025`**、**`T_process_bound_max = 1026`**（`P_prod=0`、主控 1、`H_aux=0`；`ubuntu-latest` 与 `windows-latest` 冻结同值、OLD/NEW 严格相等、采数前冻结绝不看臂放宽）；阶梯全程 0 任务注册保证人口只增不减，每阶段只 spawn 1 跨界 worker 并在数学上排除第二次安装，随后 fill 到刚实测的 `C_j_actual` | **唯一支撑 `M_total` 结构摊销主张的确定性审计**（`M_total < C_m` 逐实例整数硬判据）+ 各 stage 转换耗时（辅助非劣参考，P_prod=0、H_harness=1） | `N_PAIRS=30`（≥12）配对块，每 block = 1 个全新实例跑完整 `J_plan=6` 阶梯（记录 7 个 `C_j_actual` 向量与每次 `old_len_k`）；结构整数审计确定性逐实例判 PASS/FAIL，阶段耗时按同 stage 配对 CI 附报 | 每实例硬断言：`m_actual == J_plan == 6`、`M_total_measured < C_m_measured`、OLD/NEW 7 元实测容量向量 `V_cap` 逐值相等（违例按原正确性/配对规则判 `FAIL_CORRECTNESS` 或 `INVALID_WORKLOAD`）；**spawn 前资源预算硬门**：① B1 跨界 spawn 前检查 `C_{j-1}_actual <= C_STAGE_MAX[j-1]` 与 `W_cross_proj = C_{j-1}_actual + 2 <= W_threads_max` 且 `T_proj <= T_process_bound_max`；② B1 安装测得 `C_j_actual` 后、**B2 spawn 任何 fill worker 之前**检查 `C_j_actual <= C_STAGE_MAX[j]`、`W_fill_end_proj = C_j_actual + 1 <= W_threads_max`、`T_fill_end_proj = 1 + W_fill_end_proj <= T_process_bound_max` 且 `Δn_j >= 0`；③ B2 每批（≤32）spawn 前检查容量未变且累计 spawn 不超 `C_j_actual`；任一超限 ⇒ **立即停止后续 spawn** 并执行统一 6 步确定性清理（释闸→`sched.close()`→先 join producer/harness→持节点强引用逐个 `raw.join()` 收完所有 `wh.thread.take()` 原始句柄→核验 `spawned_ok == join_returned` 与 `outstanding_unjoined == 0`→外层销毁本子进程）；预算超限块判 `verdict_class = INCONCLUSIVE_RESOURCE_LIMIT` 且 **`profile_budget_status = PROFILE_INVALID_RESOURCE_BUDGET`**（该 `profile_id` 整体作废、禁 25% 补采洗白、不进 CI）；预算内 OS `spawn` `Err` 清理完成后判 `INCONCLUSIVE_RESOURCE_LIMIT`（`OS_SPAWN_ERR`），**绝不当作 RCC correctness failure**，替换占比上限单独 `≤10%` |
| W7a `W7_hooked_diag`（原 Condvar 钩子保持 W7） | `P_W7_A` (B_W7=4, P_waiters=4, owner=1 ⇒ W_threads=9)；`P_W7_B` (B_W7=16, P_waiters=16, owner=1 ⇒ W_threads=33) | 每样本全新 Scheduler；setup 在 H_PRE_B4 按槽 SettleGate 停住 B_W7 个 contender；P_prod=0、H_harness=1；先 `wh.thread.take()` 取原始 JoinHandle（close 时保留 wrapper 不 drop 防 P4′ 污染），**禁止用公开 `WorkerHandle::join()`**（它会触发全局 close） | **钩子保持收敛 / 正确性诊断（非产品响应性能门）**：输出带 hooked 标签，不进性能非劣或收益结论 | 每组合 N_diag=100 个新实例顺序执行；只报描述性统计（中位数/范围，不报 p99 门） | setup 逐槽 wait_entered 全真且 `h_pre_b4_arrived==B_W7`、`cap_in_phase_b==B_W7`、钩子内 `candidate.len()==0`、精确 `P_waiters`、owner 在场、`len==capacity` 全满；并分别记 `T_api_stop`/`T_api_close` 与 `T_*_hooked` |
| W7b-stop-owner `W7U_stop_owner_idle`（无钩子 stop 性能门：空闲 timer_owner 层） | `U_small`（`W_threads` 基线 9）/ `U_large`（`W_threads` 基线 33）基底 + stop-owner 角色层；目标 `tid` 在 `t0` 前 Gate 锁内断言：`g.timer_owner.id == tid`、`node.role()==Role::TimerOwner`、`slot_of` 为 None、`owner_armed==true`（owner 空闲非回调在途）、`node.park_state==true`（`#[cfg(test)]` 字段 `scheduler.rs:402`）、`!g.closed_g`、`node.stop==false`、`g.backup.is_none()` | 每样本一个全新 Scheduler（每实例仅 1 次 stop 动作，顺序执行，同时最多 1 个存活实例）；`t0` 前 `S_pre` 冻结并核验：`W_threads_live` 等于基底档值、`P_waiters` 基底定值、`P_pending=128`（预注册 128 个 `+5s` 未来到期 `try_after` 句柄持于 harness 向量）、`C_inflight_running=4`（4 个非目标普通 worker 跑 `D_cb=20ms` 定长 `Instant` 忙转 `black_box` 回调，从最晚回调开始后 <8ms 内完成核验并进入 `t0`，Gate 锁内数 `role==Role::Running` 恰为 4）、`N_phase_b=0`、`heap_len` 记录实测值；配对 OLD/NEW 必须 `S_pre` 全字段逐值相等（不等在动作前判 `SETUP_INVALID` 重配，≤25% 上限）；计量全程零 SettleGate/Barrier 钩子 | 无钩子产品 stop 响应非劣门（owner 定向 stop） | 每臂×每基底档（`U_small`/`U_large`）×每指标：20 配对块 × 每块 500 有效原始样本 = **10,000 原始观测**；仅门 nearest-rank p99（配对块 bootstrap 重算池化 p99，§3.3.2 W7 统计细则）；p50/p95/max 仅附报 | producer（`P_prod=4`）在 stop 样本**贯穿 `T_api_stop` 与 `T_worker_exit` 持续发固定操作**，直到 `join_target.join()` 返回（`t_after_join`）后 harness 置停止旗标、producer 在有界 1 轮操作内退出并 join（producer 退出/join 不计入两指标）；区间：`T_api_stop`=`drop(wh_target)` 前后墙钟，`T_worker_exit`=`t_before_drop` 到目标原始 `JoinHandle.join()` 返回（`wh.thread.take()` 预取，严禁公开 `join()`）；硬红线：Gate 分配/释放探针、非注入 L3/panic、不变量破坏即 `FAIL_CORRECTNESS` |
| W7b-stop-waiter `W7U_stop_waiter_plain`（无钩子 stop 性能门：普通表内 WorkWaiter 层） | `U_small` / `U_large` 基底 + 普通表内 waiter 角色层；目标 `tid` 在 `t0` 前 Gate 锁内断言：`slot_of(node).is_some()`（且 `g.waiters[slot_of]` 的 `Arc` 指针等于该 node，`INV-SLOT`）、`node.role()==Role::WorkWaiter`、`!is_backup_node(&g, tid)`、`g.timer_owner.id != tid`、`node.park_state==true`、`!g.closed_g`、`node.stop==false`、`owner_armed==true`、`g.backup.is_none()` | 同 `W7U_stop_owner_idle` 的每样本全新实例、`S_pre` 冻结向量与配对逐字段相等规则（`P_pending=128`、`C_inflight_running=4` 在其它非目标普通 worker 上、`N_phase_b=0`、`heap_len` 配对相等、20ms 回调窗口保护），`t0` 前撤防全部测试钩子 | 无钩子产品 stop 响应非劣门（普通 WorkWaiter P4′ 定向 stop） | 每臂×每基底档×每指标：20 块×500 = **10,000 原始观测**；仅门 nearest-rank p99 + 配对块 bootstrap 池化 p99 CI | producer 区间规则与 `W7U_stop_owner_idle` 相同（贯穿 `T_api_stop` 与 `T_worker_exit` 至 `join_target.join()` 返回后停发 join）；`T_api_stop` 与 `T_worker_exit` 定义同上，目标 raw `JoinHandle` 预取 |
| W7b-stop-cb `W7U_stop_running_cb`（无钩子 stop 性能门：在途回调 Running worker 层） | `U_small` / `U_large` 基底 + 在途回调角色层；目标 `tid` 在 `t0` 前 Gate 锁内断言：`node.role()==Role::Running`、`slot_of` 为 None（claim 时已摘表槽，`scheduler.rs:2730–2733`）、`g.timer_owner.id != tid`、非 backup、`node.stop==false`、`!g.closed_g`；并核全实例 `role==Role::Running` 总数恰为 `C_inflight_running=4` | 每样本全新实例；目标在 `t0` 前正在执行其 `D_cb=20ms` 定长回调（从目标回调原子 `cb_started` 置位到 `t0` 经过时间 <8ms 硬窗口检查，确保目标回调在 `t0` 尚未自然结束）；其余 `S_pre` 字段（`P_pending=128`、`P_waiters` 剩余表内数、`heap_len` 等）OLD/NEW 配对逐字段相等，零钩子 | 无钩子产品 stop 响应非劣门（P4′ 不打断在途回调、观察退出收敛） | 每臂×每基底档×每指标：20 块×500 = **10,000 原始观测**；仅门 nearest-rank p99 + 配对块 bootstrap 池化 p99 CI | producer 区间与上述 stop 层一致；因目标回调定长 20ms，`T_worker_exit` 自然含剩余回调执行时长（OLD/NEW 配对同相位窗口 `<8ms` 使起算剩余回调时长近似且由 `S_pre` 中记录 `target_cb_elapsed_ms` 并要求配对差 `≤1ms` 进一步收紧） |
| W7b-close `W7U_close_base`（无钩子 close 性能门：冻结全局关闭初态层） | `U_small` / `U_large` 基底 close 层（close 为全局终态不按单目标角色分层）；`t0` 前 Gate⊃State 锁序核验：`!g.closed_g`、所有 worker `!node.stop`、`g.timer_owner.is_some()`、`owner_armed` 与 `g.backup` 状态记录进 `S_pre` 并要求配对一致 | 每样本一个全新 Scheduler、每实例仅 1 次 `sched.close()`（严禁对同实例重复 close 测空转）；`S_pre` 冻结：`P_pending=128` 未来任务、`C_inflight_running=4`（4 个 20ms 回调在途）、`N_phase_b=0`、`P_waiters` 基底定值、`heap_len` 实测记录，OLD/NEW `S_pre` 全字段相等配对；预取全部原始句柄 `raw_joins: Vec<JoinHandle<()>>`，`WorkerHandle` wrapper 向量 `wrappers` 保留至计时结束后才统一 drop（防提前 P4′ 污染） | 无钩子产品 close 响应非劣门（`sched.close()` API 与全局 worker 收敛） | 每臂×每基底档×每指标（`T_api_close`、`T_all_workers_joined`）：20 块×500 = **10,000 原始观测**；仅门 nearest-rank p99 + 配对块 bootstrap 池化 p99 CI | producer 区间精确冻结：4 个 producer 在 `close()` 调用期间**持续发操作直至 `sched.close()` 返回 `t_close_a1`**（close 置 `closed` 后其后续 `try_after` 返回 `Err(Closed)`，producer 遇 `Err(Closed)` 或 `t_close_a1` 置位的 `stop_producers` 立即退出，至多完成 1 轮有界在途操作）；`T_api_close`=`[t_close_a0, t_close_a1]`（**不含** producer join 也不含 raw worker join）；`T_all_workers_joined`=`[t_before_close, t_all_joined]` 区间**包含** close 返回后立即 join 全部 producer（在 `raw_joins` 逐个 join 之前完成 producer join）与全部 `raw_joins` join；硬红线同 §3.3.1 |

#### 4.6.3 跨文档取代与状态对照表（旧表述一律作废，以此表新口径为准）

| 旧 ID / 旧口径（已被取代） | 新权威 ID / 新口径（以此为准） | 取代理由 | 生效文档版本 | 当前状态 |
|---|---|---|---|---|
| `rcc_3_one_worker_survival_after_stale`（「只 spawn 1 个 worker」） | `rcc_3_single_real_contender_survives_repeated_stale`（1 真实 contender + 预置非线程 fixture `timer_owner` + fixture 满表项） | 单 worker 在 LP-1 必自任 `timer_owner`（`:2633–2636`）永不进 `PrepareCapacity` | 8f6003c 之后本轮合并修订 | 已修订文档，测试未实现（PENDING） |
| W7 Condvar 钩子保持样本直接当产品 stop/close 延迟 | `W7a W7_hooked_diag`（仅诊断）与 `W7b W7_unhooked_gate`（无阻塞钩子，唯一产品响应性能门）分离 | `SettleGate` 用 Condvar，`unpark` 唤不醒它；钩子 release 时间混入墙钟 | 本轮合并修订 | 已修订文档，基准未实现 |
| W7 每臂 200 样本报 p99/p99.9 并对块级 p99 bootstrap | 每臂/档/动作 10,000 原始样本（20 块×500），只门 p99，nearest-rank + 重抽配对块重算池化 p99 的 bootstrap | 200 样本估 p99 只有约 2 个尾部样本，p99.9 无有效尾部群体 | 本轮合并修订 | 已修订文档 |
| `T_total = W_threads + P_prod` 称为「进程总线程数」、每秒 1s 轮询峰及把 OS 瞬时快照称「进程 HWM」 | `T_load` / `T_process_os`（期望构成）+ `T_process_bound_event_counted`（`1 + hwm_live_unjoined + hwm_live_unjoined_prod + hwm_live_unjoined_harness + T_other_explicit` 事件计数保守上界）与 `T_process_os_snapshot_max`（OS 瞬时快照最大值，非历史 HWM）分列 | 1s 轮询漏瞬时峰且漏算主控线程；OS 线程接口只给瞬时快照不给历史 HWM；事件计数存活未 join 才构成可证保守上界 | 本轮最终合并修订 | 已修订文档（旧 `T_total` 废弃，`T_process_os_hwm_observed` 字段名废弃） |
| W4-free 单实例 3s 连续几何扩容/stale；W6 一比一 churn 称重复增长；W3 `B=N` 当 stale 证据 | 对数饱和基本律（`m≤log2(C_m/C_init)` 与自然 stale 前置条件）；W4 多 epoch 新实例+事件地板；W6A 留存 churn / W6B 单调阶梯；W3 只作增长证据 | `capacity` 只增不减且每次安装至少翻倍；一比一替换不超过已留存容量 | 本轮合并修订 | 已修订文档 |
| W5 不设站点配额，或 N1 只算 try_after、N2 只数用户 cancel() 返回值、N4 由减法倒推 | Q1..Q4 配额地板 + 四个 `notify_four_sites` 调用点各自独立站点计数（`reg_notify_cnt` / `cancel_win_notify_cnt` / 既有 `rebuild_scans` / `every_rearm_notify_cnt`）与两端静默快照 `N1+N2+N3+N4 == Δg.generation` | `try_every` 共用 `register` 的 `:1089` 通知；Drop 走 `cancel_inner(false)` 也会赢 CAS 触发 `:1554`；减法倒推是恒等式空断言 | 本轮最终合并修订 | 已修订文档 |
| PR 索引只列 `wrc_s`/`wrc` 部分表、与 `z-s12` 标题曾出现的多余 `wrc` 编号不一致 | 唯一 §4.6 Master Registry（含全部 rcc/rcc_s/wrc 与 C1/C2/Wake Gate 索引及 W1–W7 全负载档）+ PR 索引同源生成逐项一致 | 消除多处各自维护清单的漂移 | 本轮合并修订 | 已修订并脚本核对一致 |
| 旧 Gate 本地测试证据标「最新 head `8680112`」 | 已改标为「采集时代码 commit `8680112` 历史本地记录」并区分 `3400817` 三平台 CI 与当前文档 head | `8680112` 非当前 head，旧 CI/旧实现 ≠ RCC 证据 | 8f6003c 已修 | 持续保留 |
| W4 只写「W3 准入建满表」不冻结 `P_waiters_init`/`C_init`/`B_ep`，假定容量恰为名义 2 幂 | 显式冻结 `W4P_std`/`W4P_wide` 初态 Profile（`P_waiters_init=C_init` 实测满表、`C_init` 由 pre-freeze pilot 实测冻结整数、OLD/NEW `C_init` 相等、`B_ep`、`N_pool`、`W_threads_init=W_threads_peak`、owner/producer/harness 数）+ 人口不等式与几何 stale 不等式 `T_X < 2*C^{(1)}` + pilot ≥3× 地板验证 | `try_reserve_exact` 实际容量不可由请求值假定；初容与 burst 关系决定二次安装/refill 是否可行 | 本轮最终合并修订 | 已修订文档 |
| W6B 固定名义 `P_stage` 序列并引用理想模型求和值 | `W6B_cap6` 按实测 `C_{j-1}_actual` 驱动的算法阶梯（0 任务注册单调人口、每阶段放 1 个跨界 worker + fill 补齐，每 stage `Δcap_installs==1`、`m==J_plan=6`），实测 `M_total<C_m` 与 OLD/NEW 实测容量向量相等配对 | `capacity()` 可能大于名义请求数导致 `len=N_j` 未满表不安装；理想模型和不是实测证据 | 本轮最终合并修订 | 已修订文档 |
| `W7_unhooked_gate` 仅写自然混合负载、不锁定 `t0` 目标角色与 pending/在途回调/producer 状态 | 拆 `W7U_stop_owner_idle`、`W7U_stop_waiter_plain`、`W7U_stop_running_cb` 与 `W7U_close_base` 四层，`t0` 前 Gate 锁内断言角色 + 冻结 `S_pre`（20ms 定长回调、P_pending=128、C_inflight=4 等）且 OLD/NEW `S_pre` 逐字段相等配对，producer 行为与四个时间区间精确规定 | owner/普通 waiter/Running 回调/pending 堆深度与 producer 锁竞争均改变 stop/close 尾延迟，事后快照不等于样本可比 | 本轮最终合并修订 | 已修订文档 |
| `z-s9` CD-4 标「方向获维护者认可，随本提案整体批准而生效」 | `CD-4` 统一为 `PROPOSED`（方向获维护者方向性知悉/认可，未生效；须按 `z-s9` §2 批准规则在明确批准事件中单独给出 `APPROVE` 方生效，不随整体提案或 CI 自动生效） | 原标签与同文件「维护者必须逐项给出 APPROVE / REJECT / MODIFY 结论后各决策才生效」批准规则冲突 | 本轮最终合并修订 | 已修订文档（z-s9 §2.4 与全局 CD-1..CD-4 状态一致 PROPOSED 未生效） |
| 声称「同一数据源生成 §4.6 与 PR 索引」但生成器仅在未入库的本地 verify/ 下，评审无法复现 | 入库唯一正典 `registry/canonical_registry.json` + 生成/校验器 `registry/render_registry.py` + 镜像快照 `registry/pr338-registry-block.md`；离线 `python docs/audit/design/337-wake-protocol/registry/render_registry.py` 字节级校验全部标记块与 CD-4 状态，`--check --live-pr` 可拉取线上 PR 正文核验 | 评审纪律要求生成来源可复现，不可复现的「同源」只是口头声明 | 本轮最终合并修订 | 已入库可复现（机器校验通过） |
| W4 P2 声称 `C^(1) > N_pool − B_min` 时可靠后续 latch 波次补充新人口接力 refill/Phase B | W4 固定池守恒：latch 波次只释放 `N_pool` 内既有 worker，每阶段硬需 `C^(k) <= N_pool - B_min` 且 `C^(k) <= R_released`（逐事件 `stale_event_ledger` 机器核验；`profile_id` 含 `NP<N_pool>`） | 预 spawn 总人口 `N_pool` 固定，波次只改释放时机不增加总人口；超上限阶段不计入 `stale_eligible_sum` 地板 | R10（c787f88 后合并修订） | `PROPOSED`（新口径替代旧句，待短 closure re-review） |
| W6B/W3 按 `C_j_actual` 差值或超资源子档无容量/线程上限硬撑 spawn，部分 spawn 失败清理未合同化 | 预注册按 runner class 冻结的 `W_threads_max`/`T_process_bound_max`/`C_STAGE_MAX`（W6B）与 `C_init_max`/`C_cap_max`（W3）+ 超限时 spawn 前中止 + 6 步确定性清理与全新子进程隔离 | 防分配器超配把线程规模推至失控；OS spawn Err 与超预算归为 `INCONCLUSIVE_RESOURCE_LIMIT` / `PROFILE_INVALID_RESOURCE_BUDGET` 而非 RCC correctness failure | R10（c787f88 后合并修订） | `PROPOSED`（新口径替代旧空白，待短 closure re-review） |
| 把 macOS GitHub-hosted runner 排队取消当代码失败或要求为 PR #338 重试至绿 | 维护者 macOS CI 豁免：Required = Ubuntu + Windows + MSRV 1.87 + feature isolation + mutation audit 等非 macOS 门；macOS 记 `WAIVED_NOT_RUN_RESOURCE_LIMITATION`（非 success、非代码失败、不重试、不阻塞） | 维护者明确豁免（GitHub macOS runner 高负载期约 15 分钟未分配回收）；文档不得声称当前 head 有 macOS runtime test evidence，历史 `3400817` macOS 绿只作历史证据标注 | R10（维护者豁免生效） | `WAIVED_NOT_RUN_RESOURCE_LIMITATION`（验收策略生效；其余门禁状态不变） |

> 上述 `M-W1`..`M-W7` 变异定义（与 §4.3 `M-R*` 编号互不重复）：

| 变异 ID | 注入改动 | 杀死它的测试 |
|---|---|---|
| M-W1 | `notify_four_sites` 删除 `g.generation += 1` | `wrc_1`/`wrc_2`（`gen_after > g0` 断言红）及既有 H3 代数测试 |
| M-W2 | B4 首段删除 `g.closed_g` 检查，使 `close()` 后 contender 重装 `waiters` | `wrc_6`（`close()` 后 `waiters.is_empty()` 恒真红） |
| M-W3 | LP-2 Owner handoff 未清干净旧 owner 槽位/角色导致双身份 | `wrc_3`/`wrc_9`（`owner_out_of_table` 与 `check_gate_invariants` 红） |
| M-W4 | `reconcile_backup`/`p6_e3_safe` 选入 `wait_slot == SLOT_NONE` 陈旧 `Arc` 或漏 `owner_busy` | `wrc_4`（`INV-BACKUP` 与 `Arc::ptr_eq` 红） |
| M-W5 | 虚假唤醒返回后走旁路重复执行上一次 `push` 而不重进 LP-1 | `wrc_7`（同 `id` 重复入表或 INV-SLOT 破红） |
| M-W6 | 持 `shared.state` 锁内嵌套取 `shared.gate` 反转 `Gate ⊃ State` | `wrc_8`（锁序探针/有界 join 死锁守卫判红，超时只作失败） |
| M-W7 | `remove_waiter_at`（`swap_remove`）漏改被移末位 `wait_slot` | `wrc_8`（INV-SLOT 断言红） |

#### 4.6.4 最新合并复核闭环对照表（R10 三项：W4 P2 人口预算、W6B/W3 资源护栏与清理、macOS CI 豁免；R9 七项已获复核接受归档）

| 复核项（编号与问题） | 修订落点（章节 / 正典位置） | 证明与机制要点 | 验证方法与判据 | 当前状态 |
|---|---|---|---|---|
| R10-1（设计修正 1）W4 P2 人口补充逻辑矛盾：固定 `N_pool` 不能靠后续 latch 波次凭空增加总人口 | `z-s12` §3.3.2 W4 §B 条件 P2 全条重写 + §C 事件地板口径（`stale_eligible_sum`）+ `profile_id` 编码规则；§3.3.1 manifest `stale_event_ledger`；`canonical_registry.json` 的 W4 行、取代表与本闭环表 | 守恒划分 `N_pool = P_in_table + P_phase_b + P_on_latch + P_other_transit`：latch 波次仅把 `P_on_latch` 转为已释放人口、绝不增加 `N_pool`。每个 stale 合格阶段硬需 `C^(k) <= N_pool - B_min`（std `B_min=16` → `<=432`；wide `B_min=32` → `<=864`）且 `C^(k) <= R_released`；不满足的阶段/epoch stale 一律排除出 `stale_eligible_sum` 地板证据（另记 `excluded_stale_pool_budget`）。需更大容量阶段时只能在预注册前增大真实 `N_pool`、重算线程与资源预算并另立含 `NP<N_pool>` 的新 `profile_id` | pilot 与正式块均落 `stage_ledger`（逐阶段 `C_stage`/`R_released_at_stage`/`pool_budget_ok`）与 `stale_event_ledger`（每事件 `N_pool`/`C_stage`/`len`/`capacity`/`phase_b_contenders`/`refill_workers`/`R_released`/`budget_ok`）；解析器机器核验所有计入地板的事件满足 `C^(k) <= N_pool - B_min` 与 `C^(k) <= R_released`，违例判解析失败且块不得 PASS；预算不足致地板不达按 `INVALID_WORKLOAD`/`PROFILE_INVALID`/`INCONCLUSIVE_NO_EVENT` 处理 | `PROPOSED`（待短 closure re-review；性能仍 `BLOCKED-BY-AUTH`） |
| R10-2（设计修正 2）W6B/W3 实际容量驱动缺资源硬上界与部分 spawn 失败确定性清理合同 | `z-s12` §3.3.1 新增「统一预注册资源硬上界合同与部分 spawn 失败确定性清理」块 + manifest 字段/`verdict_class`/作废规则第 3 条（补采规则顺移为第 4、5 条）+ §3.3.4 资源裁决行；§3.3.2 W6B 新增 B-Guard 预检块、W3 新增资源预算与固定线程公式块；`canonical_registry.json` W3/W6B 行与取代表 | 按 runner class 冻结（`ubuntu-latest`/`windows-latest` 默认同值、OLD/NEW 同预算、采数前冻结绝不看臂放宽）：W6B `C_STAGE_MAX = [8, 32, 64, 128, 256, 512, 1024]`、`W_threads_max = 1025`、`T_process_bound_max = 1026`，在 B1 跨界前、B1 安装后 B2 fill 前及每批 fill 前做投影预检；W3 每 `(N,B)` 档冻结 `C_init_max=2N`、`W_threads_max=2N+1+B`、`T_process_bound_max=2N+B+6`、`C_cap_max=4N+4B+64`，全部检查在未计时 setup（`t0` 前）与 `t1` 后完成（计量窗零新 spawn、无额外 Gate 轮询扰动）。超限即零新增 spawn 并走 6 步清理（停 spawn/旗标→释放全部测试闸防 Condvar 死锁→`sched.close()`→先 join producer/harness→`wh.thread.take()`+`drop(wh)` 取原始句柄、持 `Arc<WorkerNode>` 到 join 后、收完所有 `Err` 也继续 join→核 `spawned_ok == join_returned` 且 `outstanding_unjoined == 0` 并由外层销毁本子进程换全新子进程） | 预算超限：块 `INCONCLUSIVE_RESOURCE_LIMIT` + `profile_budget_status = PROFILE_INVALID_RESOURCE_BUDGET`，该 `profile_id` 整体作废、禁用 25% 补采洗白、不进 CI；预算内 OS `spawn` `Err`：清理验证完成后判 `INCONCLUSIVE_RESOURCE_LIMIT`（`OS_SPAWN_ERR`），明确不判 `FAIL_CORRECTNESS`，单独 `≤10%` 替换上限。manifest 增 `runner_class`/`budgets`/`resource_reason`/`outstanding_unjoined_after_cleanup` 字段，解析器强检 | `PROPOSED`（待短 closure re-review；测试/实现仍 `PENDING`） |
| R10-3（验收策略）维护者 macOS GitHub-hosted CI 豁免的正式落盘与证据归类 | `z-s12` §5 门禁矩阵新增 CI 验收/macOS 豁免行并修订 §6 步骤 5；`z-337` 步骤 5 CI 门与历史三平台表述加注当前豁免边界；#337、#335 正文与 PR #338 description 同步写入 | Required CI 门禁 = `ubuntu-latest` + `windows-latest` 主 `fmt / test / bench / clippy`、MSRV 1.87、feature isolation、consumer fixture 及 `mutation audit` 等非 macOS 门；macOS GitHub-hosted 记为 **`WAIVED_NOT_RUN_RESOURCE_LIMITATION`**——非 `success`、非代码测试失败、**停止一切重试**、不作为当前设计审查/G29/PR #338 的等待条件。明确声明本 head 未获得 macOS runtime test evidence（仅有平台原语可移植性分析；`3400817` 的 macOS 绿仅作历史 commit 证据标注，不充当当前 head 或 RCC 证据） | `render_registry.py` 离线 drift 校验断言 `WAIVED_NOT_RUN_RESOURCE_LIMITATION` 在 `z-s12`、`z-337` 与 PR 镜像块中均存在；PM 不触发任何 macOS job 重试；后续仅在资源恢复或自托管 runner 可用时另行补跑，不阻塞当前复核 | `WAIVED_NOT_RUN_RESOURCE_LIMITATION`（豁免策略生效，其余门禁状态不变） |
<!-- MASTER-REGISTRY:END -->

---

## 5. 门禁与验收状态矩阵（严格独立，含 Availability 门）

| Gate | 完成定义 | 当前状态（截至当前文档复核轮；macOS 豁免按维护者授权生效） |
|---|---|---|
| **Design** | 三方案比较 + RCC 算法 + C1/C2 + CD 独立决策 + 对数饱和律约束下的负载与事件地板计划（§3.0/§3.3）+ 测试/组合矩阵 + 唯一 Master Registry 与取代表（§4.6） | `PROPOSED`（本轮已按 08:59 合并复核一次性收敛全部 A/B/C 项；待维护者一次性独立复核） |
| **Implementation** | RCC/C1/C2 实际进入生产代码，`prepare_waiter_spare(...) -> ()` 与 LP-3 调用者合同未变 | **`PENDING`**（当前分支仍是旧实现，尚未获批改生产代码） |
| **Correctness/Test** | 按 **§4.6.1 唯一登记表**（`rcc_1`..`rcc_9` 含新名 `rcc_3_single_real_contender_survives_repeated_stale`、`rcc_s1`..`rcc_s6`、`wrc_1`..`wrc_9` 及 C1/C2 对应项）实施并通过，配 §4.3/§4.6 定向变异全杀与 MSRV 1.87 绿 | **`PENDING`**（全部新测试尚未实现、未验收；旧 CI 与代码块验证均不计入） |
| **Availability** | 单 worker 与同步 burst 不发生 stale 引起的 worker 退役/零 worker；stop/close 正确；无 open-but-zero-workers | **`PENDING RCC 集成证据`** |
| **Performance** | 授权后按 **§3.3 / §4.6.2** 冻结 Profile 采样：W1–W6 块级配对 CI 及事件/配额地板门禁、W6B 逐实例 `M_total < C_m` 整数审计、**W7 仅 `W7_unhooked_gate` 四 stratum 各自 p99（每 stratum×基底档×指标 10,000 原始样本池化+配对块 bootstrap，`S_pre` 相等配对）**；`W7_hooked_diag` 与 `rcc_s6` 仅诊断不作性能证据 | **`BLOCKED-BY-AUTH / UNVERIFIED`**（基准未实现、本轮零采数） |
| **CI Acceptance / macOS Waiver** | 本轮及 G29 当前验收的 **Required CI 门禁** = **`ubuntu-latest` 与 `windows-latest` 主 `fmt / test / bench / clippy`**、**MSRV 1.87**、**feature isolation 矩阵**、sync-only/consumer fixture 及 **`mutation audit` 等所有非 macOS 门禁**。维护者明确豁免 GitHub-hosted `macos-latest`：停止一切 macOS 重试，不作为本设计审查或 PR #338 的等待条件；macOS job 因队列回收/取消或未分配 runner 时统一记 **`WAIVED_NOT_RUN_RESOURCE_LIMITATION`**（**既非 `success`，也非代码测试失败**）。任何文档或审计结论**不得声称当前 head 或 RCC 实现已获得 macOS runtime test evidence**（只陈述平台原语可移植性分析；`3400817` 等历史提交的 macOS 绿灯仅标注为该历史 commit 的历史证据）。后续仅在资源恢复或自托管 runner 可用时另行补跑，不阻塞当前复核 | **策略生效：macOS = `WAIVED_NOT_RUN_RESOURCE_LIMITATION`**；Required 非 macOS CI 门当前 pre-RCC head 已绿，RCC 实现/测试落地后仍须重跑 Required 门保持绿 |
| **Contract** | `#52/#109` 与 **CD-1..CD-4 硬门**：Wake Gate 使 `cancel` 由 zero-lock 变为 CAS/`retire` 原子 + Gate `Mutex` 同步 + `generation`（C1 checked 溢出 fail-stop）+ ≤2 定向 unpark（**不再是 lock-free/zero-lock**，最坏竞争受互斥锁等待约束）；CD-1..CD-4 **全部 `PROPOSED` 未生效**，必须各自单独显式 `APPROVE` 才生效（CD-4 方向性知悉/认可同样不等于批准、不随整体提案批准自动生效），并逐字批准 cancel/Drop/close/锁序/最坏争用下的公开 rustdoc 精确措辞 | **`PROPOSED`（未批准未生效——RCC 文档或 CI 通过绝不隐含批准任何 CD 项）** |
| **Security** | 仅声明变更面及审计范围 | 未新增第三方依赖/FFI/公开 API 攻击面，但**未进行独立安全审计，不标安全通过** |

---

## 6. 后续执行顺序（对齐裁决稿 §7 与 §9，未获批前停在第 1 步）

1. **本轮（文档-only）**：仅同步本文件、`z-337-design-closure-supplement.md`、相关交叉引用与非冻结 `SHA256SUMS-gate-supplement`；不碰生产代码与测试代码、不碰冻结 canonical 与历史 SUMS、`#52/#109` 原票正文。所有提案维持 `PROPOSED`。
2. **设计复核门**：维护者审阅文档一致性与合同边界（含 CD-1..CD-4 是否单独批准——未单独批准前即使其它实现获批也不默认改 `cancel` 合同）。
3. **生产实现 commit（获批后，单独一个 commit）**：只实现 RCC 与 C1/C2 生产代码改动（保持 `prepare_waiter_spare(...) -> ()` 和 LP-3 调用者原形，不新增公开 API/依赖），不与设计文档或测试改动混在同一 commit。
4. **测试与变异 commit（紧随其后的另一个单独 commit）**：严格按已入库 `registry/canonical_registry.json` 同源渲染的 **§4.6.1 唯一 Master Registry** 实施全部测试函数与内部子实例（含 `rcc_1`..`rcc_9`、A `rcc_s1`..`rcc_s5` 与诊断 `rcc_s6`、B `wrc_1`..`wrc_9` 及 C1/C2 对应项），按 §4.2 改写既有冲突断言、加入 §4.3 `M-R*` 与 §4.6 `M-W*` 定向变异；全部新测试在合入并通过前保持 **`PENDING / UNVERIFIED`**。性能 harness（`z_prereg_old_new_bench` 按 §4.6.2 全部冻结 Profile）也仅在获批后的测试 commit 落地，采数仍需 `BLOCKED-BY-AUTH` 单独解锁。
5. **仓库门禁验证**：`cargo +1.87.0 check -p udf-std-ext --lib`、定向测试、`cargo +1.87.0 test -p udf-std-ext --lib scheduler`、fmt、clippy/doc `-D warnings`、全部 scheduler 测试、Required CI 门禁（`ubuntu-latest` 与 `windows-latest` 主门禁、feature isolation、MSRV 1.87 job 与 `mutation audit` 等非 macOS 门；**macOS GitHub-hosted 按维护者豁免记 `WAIVED_NOT_RUN_RESOURCE_LIMITATION`——非 success、非代码失败、不重试、不阻塞**，也不把 `3400817` 等历史 macOS 绿当当前 head 证据）及定向 mutation 全杀后，方可把 Correctness/Test 与 Availability 标 PASS（须维护者确认）。独立安全审计不在本计划中，Security 只按实际审计范围陈述。
6. **性能与合并**：正式性能采数单独等待 `BLOCKED-BY-AUTH` 解锁与 §3.3/§4.6.2 预注册授权，解析器必须强制执行 §3.3.1 机器可读 manifest 作废规则（`FAIL_CORRECTNESS` 不可洗白、`INVALID_WORKLOAD` 超 25% 判 `INCONCLUSIVE_NO_EVENT`）。PR #338 在所有适用门禁通过、CD-1..CD-4 合同显式获批且获维护者**明确合并授权**前始终保持 **Draft / open**。

---

## 7. 生效与回填记录（维护者批准后方可填写）

- **当前状态**：`PROPOSED`（禁止擅自在获批前改为 `APPROVED`）。
- 待维护者批准后另建**新的独立正式 `SHA256SUMS` 文件**记录已批准文件哈希（历史冻结 `SHA256SUMS*` 与开发期 `SHA256SUMS-gate-supplement` 保持只读不改写历史版本），并在此回填批准评论 URL、批准日期与显式生效版本号。
