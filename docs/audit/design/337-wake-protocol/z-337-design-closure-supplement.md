# 独立规范补充提案：`#337` 设计边界闭合（`generation`/`WorkerId` 溢出、统一终态矩阵与三方案对照）

- **文档状态**：`PROPOSED v3（待维护者批准生效；三方案排序为维护者决策建议，非最终选型裁决）`
- **修订依据**：维护者 2026-12-23 03:57–04:01Z 裁决（C1/C2/C3/D）及 **05:36:11Z follow-up review（`#337` issuecomment-7980965061）第 2、3、4 项**（C2 `WorkerId` 耗尽改稳定 `ErrorKind::Other`、Option 2 结论措辞收紧；05:36 补丁代码均已在 MSRV 1.87 验证）。
- **与冻结文件关系**：本文件与 `z-s12-gate-capacity-supplement.md`、`z-s9-contract-review-52-109.md` 共同构成对 `#337` 裁决的**独立补充提案集**。`z-canonical.md`、`INDEX.md`、`MANIFEST.md` 及全部历史 `SHA256SUMS*` **零字节改动**；获批后的生效版本见各文件末尾回填栏。
- **源码基准**：commit `3400817`（`543963e` 在其上仅新增提案文档，生产代码完全一致）。下文未另标文件路径的 `:行号` 均指 `std-ext/src/scheduler.rs`；测试文件显式写出路径。所有测试名与行号均已对照源码核实存在。
- **本轮边界声明**：严格遵从维护者「不要只改文字把状态标成 APPROVED，也不要在同一轮擅自改产品代码或冻结正典」——**本轮未修改任何产品代码，未实施新测试，未跑正式性能采数（`BLOCKED-BY-AUTH`）**。所有拟改代码均给出精确补丁文本并标 `PENDING DESIGN APPROVAL`；未跑的新测试一律标 `UNVERIFIED` 或 `PENDING`。

---

## C1. `generation` 溢出语义闭合

### C1.1 现状与缺陷核实（真实代码缺陷）

- **唯一递增点**：`notify_four_sites`（`:1926–1940`）在 Gate 锁内执行：
  ```rust
  let mut g = lock_gate(&shared.gate);
  g.generation += 1;   // scheduler.rs:1929
  ```
  Gate `generation` 的唯一其它写点是 `GateState::new` 初始化为 `0`（及测试夹具初始化），其余读取点（如 LP-2/H3 比较 `generation == g0`）只读不写（已核对 `:3400` 前非测试代码中仅 `:1929` 一处写递增）。
- **后果**：
  - **debug 构建**：u64 加法溢出触发 panic，且该 panic 发生在**持有 Gate `Mutex` 的临界区内**，unwind 释放 `g` 会把 Gate 标记为 **poisoned**（虽然 `lock_gate` `:1861` 用 `into_inner` 恢复毒化，但持锁 panic 本身违反协议清洁性，且若发生在关键分派中间还可能留下半更新的分派状态）；
  - **release 构建**：整数回绕（wrap）从 `u64::MAX` 变为 `0`，**静默破坏 `generation` 单调性**——若 H3 正在比 `generation == g0`，回绕后极旧代数的 `g0` 可能与回绕后的新值相等（ABA），违背单调代数防旧锚提交的语义前提。
  - debug 与 release **行为分裂**，且当前无任何近溢出测试。

### C1.2 拟采用的统一策略（debug / release 完全一致，永不回绕）

**策略定义（规范条款候选）**：
> `g.generation` 为严格单调不减的 `u64` 计数器，**不允许回绕**。所有递增必须使用 `checked_add(1)`：
> - 正常情况：写入新值，继续执行 `generation` 递增先于 ≤2 定向 unpark 的协议序；
> - `checked_add(1) == None`（达到 `u64::MAX` 且需再次递增）：在 Gate CS 内**不 panic**，先 `drop(g)` 释放 Gate guard（保证 Gate 不被毒化、临界区原子状态未被破坏），随后立即调用 `generation_overflow_fail_stop()` —— **生产构建执行 `std::process::abort()`（fail-stop 终止进程）**。
>
> 选择 `abort()` 而非锁外 `panic!` 的理由：`generation` 全空间耗尽（即便以每纳秒 1 次递增也要 584 年）在物理上不可能正常到达，属于不可恢复的系统不变量越界；`abort()` 不 unwind、不执行任何析构、不依赖当前 Gate 以外的锁是否被其他暂停线程持有，在任何 release/debug/优化级别下行为完全一致，且从根上消灭 ABA 回绕可能。
>
> **与 `cancel_epoch` 的边界区分（主动说明避免混淆）**：`cancel_epoch`（`:1552`）用于墓碑清扫计数差，其消费点 `reclaim_cancelled` 明确使用 `snapshot.wrapping_sub(s.scanned_epoch)`（`:1343`）并注释了回绕方向是 fail-safe「多扫一次」（`:1341–1342`）。`generation` 用于 H3 锚版本相等比较（ABA 敏感），**不能套用 `wrapping` 模型**，故采用无回绕 + `abort()` 政策；两者账本严格独立不变（`:1551` 注释与 `z_cancel_epoch_and_gate_generation_independent` 测试 `:4401`）。

### C1.3 可测试性设计（不把测试进程 abort 掉）与精确补丁文本

为能在 `cargo test` 中对「溢出时不写回绕值、不持锁触发终止策略」做确定性断言，将 `-> !` 冷终止出口隔离成单一函数并在 `#[cfg(test)]` 下替换为**静态字面量 panic**（在 `drop(g)` 之后执行，因此测试内 unwind **不会毒化 Gate**；测试用 `catch_unwind` 捕获静态 payload 后可直接验证 Gate 立即可锁、generation 保持 `u64::MAX` 未变）。

拟议最小补丁（`PENDING DESIGN APPROVAL`）：

```rust
/// generation 计数空间耗尽的 fail-stop 出口（调用方必须已释放 Gate guard 且不持任何锁）。
#[cold]
fn generation_overflow_fail_stop() -> ! {
    #[cfg(not(test))]
    {
        std::process::abort();
    }
    #[cfg(test)]
    {
        panic!("scheduler gate generation overflow (checked_add failed; zero wrap)");
    }
}
```

`notify_four_sites` 修改（替换 `:1926–1934` 头部几行，后续 owner/backup unpark 段 `:1930–1939` 保持不变）：

```rust
fn notify_four_sites(shared: &Shared) {
    let self_id = current_worker_id();
    let mut g = lock_gate(&shared.gate);
    let Some(next_gen) = g.generation.checked_add(1) else {
        // 不在持锁 CS 内 unwind：先显式释放 Gate guard 再走 fail-stop。
        drop(g);
        generation_overflow_fail_stop();
    };
    g.generation = next_gen;
    // 以下 owner/backup ≤2 定向 unpark 段与现码 :1930–1939 完全一致……
```

同时 rustdoc 模块头/`notify_four_sites` 注释补充一句：`generation` 单调不回绕，计数空间耗尽时于释放 Gate 后 fail-stop（生产 `abort`），debug/release 行为一致。

### C1.4 确定性测试与变异设计（`PENDING`，未实施，状态 `UNVERIFIED`）

- **测试 1（纯边界 + 注入点确定性测试）**：`z_gen_1_overflow_does_not_wrap_and_unlocks_gate_before_failstop`
  - 构造：创建 `Scheduler`（不 spawn 任何 worker），用测试模块访问私有字段，在持有 `lock_gate` 时将 `g.generation` 设为 `u64::MAX` 后 `drop(g)`；
  - 调用：在当前测试线程用 `catch_unwind(AssertUnwindSafe(|| notify_four_sites(&sched.shared)))` 捕获（注意 `notify_four_sites` 在测试构建是私有 `fn`，测试模块同 crate 内可直接调用）；
  - 断言：
    1. 返回 `Err(payload)`，且 `payload.downcast_ref::<&'static str>()` 精确等于 `"scheduler gate generation overflow (checked_add failed; zero wrap)"`（证明原 payload 原样传播、未被格式化破坏）；
    2. 立即在测试线程再次 `lock_gate(&sched.shared.gate)` **成功且不阻塞**（证明 `drop(g)` 在 panic/终止策略之前完成，Gate 未毒化）；
    3. 锁内读 `g.generation == u64::MAX`（证明**未回绕、未写 0、未写任何回绕结果**）；
    4. 将 `g.generation` 改为 `u64::MAX - 2` 后 `drop(g)`，正常调用一次 `notify_four_sites` ⇒ `g.generation` 恰好递增到 `u64::MAX - 1`（证明正常路径递增精确、不误伤次最大值）。
- **生产 `abort()` 出口子进程级测试（可选独立验证）**：如需连非 `#[cfg(test)]` 分支的 `std::process::abort()` 都实测，写一个 OS 子进程测试（父进程用 `std::process::Command` 启动 `current_exe()` 传特定参数运行一条只含 `notify_four_sites` 近溢出场景的测试路径，父进程断言子进程状态为 `!status.success()` 且 `status.signal() == Some(libc/SIGABRT)`——不引 libc crate，用 `std::os::unix::process::ExitStatusExt::signal()` 断言信号 `6`，Windows 断言退出码非 0）。该子进程用例列为可选增强，未实施前同样标 `UNVERIFIED`。
- **定向变异（`PENDING`）**：
  - `M-GEN-WRAP`：把 `checked_add(1)` 改回 `wrapping_add(1)`（或直接 `g.generation += 1`）⇒ 测试 1 中 `g.generation` 变成 `0` 且不触发 `generation_overflow_fail_stop` ⇒ 断言 1 与 3 同时红；
  - `M-GEN-LOCKED-PANIC`：把 `drop(g)` 去掉直接在 `else` 里 `panic!` ⇒ 测试 1 中 panic 发生在持锁块内 ⇒ Gate 被毒化（可再用「检查 `shared.gate.is_poisoned()` 为 `false`」断言直接抓毒化位！把 `assert!(!sched.shared.gate.is_poisoned())` 加进测试断言，则「漏掉 `drop(g)` 毒化 Gate」与「正常 `drop(g)` 后测试 panic 不毒化 Gate」都能确定区分——`PoisonError::into_inner` 会恢复 `into_inner` 但 `Mutex::is_poisoned()` 位仍为 `true`）⇒ 断言必红。
  - 说明：加入 `assert!(!sched.shared.gate.is_poisoned())` 是本测试的关键判别力增强（`lock_gate` 的 `into_inner` 恢复会让后续 `lock()` 照常返回 Ok，但 `is_poisoned()` 仍为 true，若不检查它，「持锁 panic 毒化 Gate」的变异反而测不出来）。

---

## C2. `WorkerId` 耗尽与复用闭合（含 `#87` 引用校准）

### C2.1 现状与真实风险核实

- **源码位置**：
  - `type WorkerId = u32;`（`:344`，仅内部路由/身份比较用，不进公开 API、不进日志字段）；
  - `next_worker_id: AtomicU32`（`Shared` 字段 `:738`），初始化 `AtomicU32::new(1)`（`:854`）；
  - 分配点唯一（已核实非测试区 `WorkerNode::new(` 仅 1 处）：`try_spawn_worker` 内 `:1470`：
    `let id = self.shared.next_worker_id.fetch_add(1, AtomicOrd::Relaxed);`
- **真实缺陷（无符号原子 `fetch_add` 静默回绕）**：`AtomicU32::fetch_add` 在 debug 与 release 下**都会回绕**（不触发 debug overflow panic）。当一个 `Scheduler` 实例累计调用 `try_spawn_worker` 达 `2^32` 次（**不要求并发存活 42 亿线程，串行 spawn-drop 累计即可到达**）后，分配出的 `id` 回绕经过 `u32::MAX → 0 → 1 → …`，**与仍存活的旧 worker 的 `WorkerNode.id` 或当前执行线程的 TLS `CURRENT_WORKER_ID`（`:1669`）发生撞号**。
- **撞号的直接协议后果（不是纯标签重复）**：
  - `notify_four_sites`（`:1930–1939`）的 self-exclusion 用 `Some(owner.id) != self_id` / `Some(b.id) != self_id` 比较决定是否跳过对某一路的 unpark；一旦某正在 park 的真 owner 与当前执行 producer 代码的新 worker 的 `WorkerId` 撞号相等，producer 会**误判对方是自己而跳过对 owner 的 unpark**（`generation++` 仍执行，但如果 worker 已进 `park()`，靠的就是这次 unpark 唤醒——直接造成**丢失唤醒 / 早锚延迟不受控**）；
  - `is_backup_node(g, id)`（`:1878` 一带）等身份判断也会把两个不同 worker 混淆。

### C2.2 关于 `#87` 的准确归属澄清（礼貌纠正维护者措辞中的票号）

- 维护者 03:57 C.2 写「#87 负责槽位不累计的生命周期边界」，并说明「若 #87 已完整规定，引用精确条款……不要只写见 #87」。
- 经核 GitHub `#87` 原票与代码： **`#87` 的职责是「把 Scheduler OS 线程创建失败暴露为 `try_spawn_worker -> io::Result` typed 错误 + 保留 `spawn_worker` 带因 panic 面 + worker 线程命名边界（`WORKER_THREAD_NAME`）」**（代码 `:338–340` 与 `:1451–1465` rustdoc 引 `#87` 也是这两件事）。`#87` **没有任何关于 `WorkerId` 数值空间耗尽、`u32` 单调序号不复用或 `next_worker_id` 计数边界的条款**。
- 因此：**不能把 `WorkerId` 耗尽策略推给 `#87` 作为外部已满足依赖**。`#87` 在本节只提供两个**已存在的精确接口合同**可复用：
  1. `try_spawn_worker(self: &Arc<Self>) -> io::Result<WorkerHandle>` 在 OS 线程创建失败时原样返回 `io::Error` 且**失败零残留**（不构造 `WorkerHandle`、不遗留停信标或节点引用，节点从未进过 Gate，`:1454–1457` 及 `:1478`）；
  2. `spawn_worker(self: &Arc<Self>) -> WorkerHandle`（`:1440–1448`）调用 `try_spawn_worker().unwrap_or_else(|err| panic!(...))` 保留 fail-visible panic 面。
  `WorkerId` 耗尽规则必须由本节**自立**，下面给出完整规则。

### C2.3 拟采用的 `WorkerId` 分配与耗尽规则（永不回绕、永不复用任何已发 ID）

**规范条款候选**：
> 1. **ID 域与保留哨兵**：内部路由 `WorkerId` 取值域为 `1..=u32::MAX - 1`（约 42.95 亿个唯一身份）；`0` 为未使用初始值（初始化保持 `next_worker_id = 1` 不变），`u32::MAX` 保留作**耗尽哨兵**，永不发放给任何 worker。
> 2. **单调烧号不复用**：每个 `WorkerId` 在 `Shared`（`Scheduler`）的整个生命周期内**至多发放一次，永不复用**。这比「不复用仍可能被 Gate/Thread/pending_role/wait_slot 引用的 ID」更强——连早已死透、所有引用都已释放的旧 ID 也绝不重发，因此任何现存或残留的 `WorkerId` 比较、TLS `CURRENT_WORKER_ID`、`pending_role`、历史日志关联都不可能出现跨 worker 身份混淆。
> 3. **耗尽拒绝面（零 OS 线程创建、零 Gate 进入）**：当 `next_worker_id` 已到 `u32::MAX` 时，分配失败。`try_spawn_worker` 在 `fetch_update` 失败点（位于 `:1470` 位置、创建 `WorkerNode` 与 OS 线程之前）立即返回 **`Err(io::Error::new(io::ErrorKind::Other, "scheduler internal worker id space exhausted"))`**：
>    - 返回 `Err` 时不创建 `WorkerNode`、不执行 `Builder::spawn`、不产生任何 Gate 槽位或角色残留（复用 `#87` 的失败零残留合同）；
>    - `io::ErrorKind::Other` 自 Rust 1.0 起即稳定（`fetch_update` 自 Rust 1.53 起稳定），满足项目 **MSRV 1.87**（补丁已在本机 `rustc +1.87.0 --edition 2021 -D warnings` 上实编实跑验证）；`ErrorKind::Other` 采维护者 05:36 建议，**不误分类为 `OutOfMemory`**；
>    - `Scheduler` 保持开放继续服务：既有 worker 照常运行，`try_after`/`try_every` 照常注册，`tick()` 确定性内核照常点火；
>    - `spawn_worker` 便利入口因签名返回 `WorkerHandle`（不能返回 `Result`），沿用既有 `unwrap_or_else(|err| panic!(...))` 模式带因 panic（含 `Other` kind 与固定静态消息），在 `try_spawn_worker` 与 `spawn_worker` 的 rustdoc `# Panics` / `# Errors` 中补充该耗尽分支说明。

### C2.4 拟议最小代码补丁文本（`PENDING DESIGN APPROVAL`）

在模块私有辅助区新增以下已验证函数（与 MSRV 1.87 验证文件 `BLOCK-C2` 逐字节一致）：

```rust
/// WorkerId 耗尽时 `try_spawn_worker` 返回的稳定静态消息（`ErrorKind::Other`）。
const WORKER_ID_EXHAUSTED_MSG: &str = "scheduler internal worker id space exhausted";

/// 在创建 `WorkerNode`、闭包与 OS 线程之前调用（不持任何锁；`fetch_update` 自 Rust 1.53 起稳定）。
/// 返回值 `Ok(prev)` 为本次分配到的 ID（合法域 `1..=u32::MAX-1`）；`cur == u32::MAX` 时拒绝递增并返回
/// `Err(io::ErrorKind::Other)`（带固定静态消息），计数器保持 `u32::MAX` 不回绕。
fn allocate_worker_id_checked(next_worker_id: &AtomicU32) -> io::Result<u32> {
    next_worker_id
        .fetch_update(AtomicOrd::Relaxed, AtomicOrd::Relaxed, |cur| {
            if cur < u32::MAX {
                Some(cur + 1) // cur ∈ [1, u32::MAX-1] ⇒ cur+1 ∈ [2, u32::MAX]，闭包内零溢出
            } else {
                None // cur == u32::MAX：耗尽哨兵，拒绝更新
            }
        })
        .map_err(|_| io::Error::new(io::ErrorKind::Other, WORKER_ID_EXHAUSTED_MSG))
}
```

随后把 `try_spawn_worker` 的 `:1470` 单行 `fetch_add` 替换为 `let id = allocate_worker_id_checked(&self.shared.next_worker_id)?;`（`?` 直接把 `io::Error` 返回给既有签名 `io::Result<WorkerHandle>`；该调用语句也已纳入 MSRV 1.87 验证）。补充 MSRV 门禁命令：实施 commit 必须在本地与 CI 跑 `cargo +1.87.0 check -p udf-std-ext --lib` 以及完整 `MSRV 1.87` CI job（见下方行号验证）。
注意 `fetch_update` 返回的是**修改前的值 `cur`**：初始 `cur=1` 时返回 `id = 1`、计数器变为 `2`（与旧 `fetch_add` 完全同序）。当 `cur = u32::MAX - 1` 时返回 `id = u32::MAX - 1`、计数器变为 `u32::MAX`；此后所有调用 `cur == u32::MAX` → `fetch_update` 返回 `Err(u32::MAX)`（计数器不变，仍为 `u32::MAX`），永久拒绝发放且绝不回绕。`Relaxed` 内存序与现码一致即可（ID 唯一性由 `fetch_update` 的 RMW 原子性保证，跨线程可见性由 `Arc` 发布与 Gate 锁保证，不依赖 `next_worker_id` 的内存序传递其它数据）。

rustdoc 增补（`try_spawn_worker` `# Errors` 段与 `spawn_worker` 说明段）：
- `try_spawn_worker`：在 OS 创建失败之外，新增「内部 `WorkerId` 分配空间耗尽（累计发放达 `u32::MAX - 1` 个后）返回 `ErrorKind::Other`」；`#87` 原有的「OS 失败 `kind` 不改写」保持不变（ID 耗尽是框架自身生成的 typed 错误，其分类按维护者建议用 `ErrorKind::Other`，不冒充 `OutOfMemory`；框架自有错误经 `io::Error` 的标准通道携带）。
- `spawn_worker`：`# Panics` 段补充「内部 `WorkerId` 空间耗尽（`ErrorKind::Other`）时同样 fail-visible panic，绝不回绕复用身份」。

### C2.5 确定性测试与变异设计（`PENDING`，未实施，状态 `UNVERIFIED`）

1. **`z_wid_1_u32_exhaustion_never_wraps_or_reuses_and_scheduler_stays_open`**
   - 构造：创建 `Arc<Scheduler>`（尚无 worker）。**直接通过测试模块对私有 `shared.next_worker_id.store(u32::MAX - 1, AtomicOrd::Relaxed)` 注入**（单线程预置，无并发写竞争，确定性注入）。
   - 第一次 `try_spawn_worker()`：必须返回 `Ok(h1)`。内部可断言 `h1.node.id == u32::MAX - 1`（或测试内 `assert_eq!(h1.node.id, u32::MAX - 1)`），且 `shared.next_worker_id.load(Relaxed) == u32::MAX`。
   - 第二次及第三次 `try_spawn_worker()`：必须返回 `Err(e)`，断言 `e.kind() == io::ErrorKind::Other`，且 `next_worker_id` 仍保持 `u32::MAX`（不回绕到 0/1），且 `shared.live`、Gate `waiters.len()` 与调用前相比**零增长**（无节点泄漏入表）。
   - 首次 `spawn_worker()`（便利 panic 面）：用 `catch_unwind` 调用，断言触发 panic（带因消息含固定静态文本 `WORKER_ID_EXHAUSTED_MSG` `"scheduler internal worker id space exhausted"`）。`err.kind() == ErrorKind::Other` 的断言放在第 1 点 `try_spawn_worker` 返回的 `io::Error` 上验证（panic payload 本身无 `kind()` 方法）。
   - **既有 worker 与调度器继续服务**：用 `h1` 对应 worker 正常驱动——注册一个 `Duration::ZERO` 任务并等它在 `h1` 所在线程点火完成（或用显式 `sched.tick()` 验证确定性内核），断言任务被执行、`sched.is_closed() == false`（耗尽不触发关闸）；随后 `h1.join()` 清理退出（注：公开 `WorkerHandle::join` 首行会先调用 `self.sched.close()`，故本步必须放在上述 `is_closed() == false` 断言**之后**执行；h1 未 panic，`join` 返回正常）。
2. **定向变异**：
   - `M-WID-WRAP`：把 `fetch_update(...checked...)` 换回 `fetch_add(1, Relaxed)` ⇒ 第二次 `try_spawn_worker` 返回 `Ok` 且 `id` 回绕为 `0` ⇒ `Err` 断言与 `id != 0` 断言红；
   - `M-WID-ALLOW-MAX`：把 `if cur < u32::MAX` 改成 `if cur <= u32::MAX` ⇒ 在 `cur == u32::MAX - 1` 后下一次调用会发放 `cur == u32::MAX`（若用 `cur+1` 写 closure 则直接 overflow）⇒ 针对「禁止发放 `u32::MAX` 哨兵」再加一个单测断言「倒数第二次发放的合法最大 ID 恰为 `u32::MAX - 1`，下一次即 Err」直接杀红该边界变异。

---

## C3. 统一「失败与退出路径终态矩阵」（覆盖维护者要求的全部故障类与 6 列合同项）

### 3.1 列定义（对应维护者英文修订稿 §6 六项要求）

每行列出：① **事件后 `waiters` 成员资格**（`g.waiters` 与 `wait_slot`）；② **owner/backup 清理**；③ **是否仍有 designated waker**（系统是否保留至少一名观察/唤醒责任线程，或给出何时重建；`close`/`abort` 属全系统终止态不适用正常服务态 waker，单独注明）；④ **原错误/panic 如何传播**；⑤ **Scheduler 是否继续服务**（注册/`tick` 是否仍可用）；⑥ **是否有任务会被搁浅（stranded）**及防搁浅机制。末列标注**判别测试映射与验证状态**（`UNVERIFIED` 严格只给无判别测试覆盖的项；代码已推演但无精确停靠测试的格子写 `CODE-VERIFIED + 部分测试`，对应缺口单列，不把整个行涂成假 PASS）。

### 3.2 终态矩阵

| # | 故障/终态事件 | ① `waiters` 成员资格（事件后） | ② owner/backup 清理 | ③ designated waker 是否保留 | ④ 原错误/panic 传播 | ⑤ Scheduler 继续服务？ | ⑥ 任务是否搁浅 | 判别测试映射与验证状态 |
|---|---|---|---|---|---|---|---|---|
| **1** | **candidate `try_reserve_exact` 失败**（B2/B3 阶段，`AllocError` 或 `CapacityOverflow`） | **不变**：失败发生在 Gate 外无锁区，尚未改表；`g.waiters` 内容与所有 `wait_slot` 保持进入阶段 B 前原样（锁外 candidate 是独立临时 Vec，`drop` 不动 `waiters`） | 失败 worker 若持有角色则经 `run_p6_prime_safe`（`:2130`）死前交接清理：owner 退位 pop 继任（`:2087–2098`）或置 `None`（`:2100–2102`）；backup 清除并重选（`:2081–2084`）；同时移除失败 worker 的 `waiters` 槽（`:2079`） | **是**（继任 owner 或其它既有 worker 接管；极端情形若这是唯一 worker 且无其它存活 worker，退化为下方注 1 说明的「无后台 driver 但 `tick()` 可用」边界，而非静默卡死） | Gate 外**静态字面量 panic**（零格式化分配）→ worker 循环外层 L3 `catch_unwind` 捕获 → 先 `run_p6_prime_safe` 死前交接 → **`resume_unwind` 原 `&'static str` payload**。OS `JoinHandle` 结果 `Err(payload)`；若调用公开 `WorkerHandle::join()`（`:1629–1635`），注意 `join` 先 `sched.close()` 再 `resume_unwind`（详见行下注 2） | **是**：死前交接把角色交给继任；注册与 `tick()` 正常；Scheduler 不关闸（除非调用方随后主动调用 `join()` 触发 `close`，属用户 API 语义） | **否**：被交接的任务仍在 State 堆中且 `PENDING`（panic 发生在 `run_one_loop_step` 的 LP-3 入表阶段，尚未弹堆执行用户任务），继任 owner/其它 worker 在 LP-1/H2 重读 State 锚接管点火 | 既有：`z_cap_7_reserve_capacity_overflow_l3_handoff_original_payload`（`:7854`，注入真实 `CapacityOverflow`，断言 L3 死前交接与原 payload 重抛）+ `z_cap_4`（`:7588` 状态变化不发布）。**部分覆盖缺口**：`z_cap_7` 注入的是 `CapacityOverflow`（`target=usize::MAX`）；allocator 真实 `AllocError`（分配器拒绝）在 CI 上不宜真做 OOM ⇒ **05:36 review 后已取消 `TryReserveError` 内部分类设计**：现码与 v3 补丁都只有单一 `try_reserve_outside_gate(...).is_err()` 分支，因此 `CapacityOverflow` 与 `AllocError` 在代码上**共用同一条锁外静态字面量 panic 路径**（无单独 `AllocError` 分支可漏测）；`CapacityOverflow` 已有 `z_cap_7` 实测通过，`AllocError`（真分配器拒绝）不在 CI 真做 OOM ⇒ 「真实 OS OOM 注入」仍标 `UNVERIFIED`，但该分支代码路径本身与已测的 `Err` 分支为同一条（无未测独立分支）。 |
| **2** | **B1/B4 checked 算术溢出 / 重试预算耗尽策略出口**（§2.2 拟议 v3 新增保护，当前代码尚未实现） | 同第 1 行（无论 `R-NORMAL` 还是 `R-L3` 均经 `run_p6_prime_safe` → 内部 `p6_prime_l3_safe` 移除 self 槽） | 与第 1 行完全相同（`run_p6_prime_safe` 清理 owner/backup） | 同第 1 行 | **区分两种出口**：(a) B1/B4 checked 算术溢出 → 无锁区静态字面量 panic → L3 死前交接 → `resume_unwind` 静态 payload（与行 1 同形）；(b) **重试预算耗尽（默认 `R-NORMAL`）→ 非 panic 走 `StepFlow::ExitNormal` 正常 P6′ 交接后干净 `return`**，OS `JoinHandle` 为 `Ok(())`、不重抛、不关闸（若维护者改批 `R-L3` 则与 (a) 同走 L3） | **是** | **否**（原因同行 1） | **全部 `PENDING / UNVERIFIED`**（拟议代码 §2.2 待批；测试 `z_cap_11`、`z_cap_12` 见 `z-s12` §4，均已给出判别步骤与变异，尚未实施）。当前代码 B1 用 `saturating_mul`（`:2443`）、B4 仅 `>= len+1` 且无重试上限（`:2515–2530`），故这些出口均尚未存在于代码中；v3 补丁代码块本身已在 MSRV 1.87 验证程序实测通过（含预算 override=3 的 3 轮真实重试耗尽测试），真实 `Scheduler` 集成测试 `z_cap_11`/`z_cap_12` 保持 `PENDING` 待批 |
| **3** | **L3 死前交接失败**（`p6_prime_l3_safe` 内部二次 panic，或执行完但自洽校验 `ok == false`） | 进程被 `abort()` 立即终止 ⇒ 全部内存与 OS 线程资源由操作系统内核回收（不再存在有效的进程内后续 `waiters` 状态可供服务使用） | 进程终止，角色状态随地址空间销毁 | 进程终止（全系统停机，非继续服务模式） | **不传播 panic**（`catch_unwind` 已兜住内层二次 panic 或收到 `false`，`:2131–2133` 直接 `std::process::abort()`）⇒ 进程以信号/SIGABRT（Unix）或非零退出码终止 | **否**（fail-stop 设计：宁可终止进程也不让破坏内部不变量的角色状态继续服务） | 进程终止语境下无存活调用方；OS 回收全部资源（宿主持久化状态由调用方自身事务层负责，调度器内存队列随进程终止清空） | **代码路径已审（`run_p6_prime_safe` `:2130–2134`），运行时测试 `UNVERIFIED`**：当前仓库**没有**通过 OS 子进程实测 `abort` 退出码/信号的测试（进程内测试无法捕获 `abort`）。已给出可落地的子进程测试方案（见本节下方注 3），实施前保持 `UNVERIFIED`，绝不标 PASS |
| **4** | **Gate / State Mutex 中毒（poison）**（锁内发生 panic 导致 `Mutex` 置 poison 位） | 按毒化时刻临界区所处位置：所有锁内操作结构紧凑且核心不变量写在临界区前半段（角色/槽位同 CS 更新）；毒化后下一次 `lock` 通过 `into_inner` **读取并继续操作该 Mutex 内的同一 `GateState`/`HeapState`**（数据未丢失、容器指针未损坏） | Gate 毒化后 `lock_gate`（`:1861` `unwrap_or_else(PoisonError::into_inner)`）立即恢复 guard，后续 `reconcile_backup`/E3 重验证自动修正角色 | **是**（Gate 锁立即可恢复获取，角色重验证继续；State 毒化同理恢复） | `lock_gate`（`:1861`）与 State 锁 `lock`（`:788–790`）统一 `unwrap_or_else(PoisonError::into_inner)`：**从不向外传播 `PoisonError`、绝不因锁中毒二次 panic**；若某次锁内 panic 发生在 worker 循环框架步，外层 L3 捕获（交接时不因锁毒化再 panic）后按该原始 panic 的归属层传播（L3 `resume_unwind`；L2 `fire` 内已消费则 `join Ok` 且 `panic_count+1`） | **是**（State 锁注释 `:785–787` 明确说明锁内零用户代码、毒位只可能来自框架自身路径；恢复后继续服务） | **否**（锁内用户代码为 0：回调、`FnOnce` 取出后执行、捕获物析构均在锁外；State 锁内不执行外部回调 ⇒ 锁内 panic 不会吞掉回调所有权而不入堆/不交接） | 既有强覆盖（全绿）：`z_l3_reclaim_lock_held_state_poison_recovers_and_handoffs`（`:4576`）、`z_l3_gate_cs_fault_gate_poison_into_inner_recovers`（`:4586`）、`t_z8b_l3_six_grid_and_gate_poison`（`:5748–5755`，覆盖 site 1 reclaim/2 clock/3 anchor 各带 mode 1 锁毒化 + site 4 Gate 毒化共 7 个 case）。**本行状态：`TESTED (PASS)`（限已列测试断言范围）** |
| **5** | **OS 线程启动失败**（`try_spawn_worker` 的 `(self.shared.spawn)(...)` 在 `:1478` 返回 `Err(io::Error)`） | **零成员变化**：新 `WorkerNode` 只存在于未 spawn 成功的闭包捕获中，闭包被 drop 时节点释放，**从未进入 Gate、从未写 `wait_slot`**（`:1467–1469`）；现有 `waiters` 与其它 worker 完全不动 | **不变**（新节点从未担任过 owner/backup；既有 owner/backup 不受影响） | 原有 designated waker **完全保留**（若原本来就有 driver）；若是首次启动且失败 ⇒ 进程内**尚无后台 driver**（显式 `tick()` 仍可驱动） | `try_spawn_worker` 原样返回 `io::Error`（`kind` 不改写、不 panic，`:1451–1452`）；`spawn_worker`（`:1440–1448`）捕获 `Err` 后 panic（消息包含 `err.kind()` 与原始 `io::Error` Display 文本） | **是**（调度器保持 `closed == false`，注册照常受理，显式 `tick()` 正常点火） | **分模式**：若已有其它后台 worker 运行 → 不搁浅；若所有后台 spawn 全部失败且无后台线程 → **后台不会自动点火，必须由调用方显式调用 `tick()` 或重试 spawn**（这是 `#87` rustdoc `:1455–1457` 明文披露的「不假装生产调度已启动」合同，非隐藏搁浅） | 既有（全绿）：`try_spawn_worker_returns_original_io_error_without_residue`（`:3382`）、`failed_spawn_leaves_tick_kernel_intact`（`:3409`）、`spawn_worker_panics_with_io_error_cause_on_failed_os_spawn`（`:3441`）。**本行 OS 启动失败路径：`TESTED (PASS)`** |
| **6** | **`register` / `close` 并发竞态** | 按 State 锁与 Gate 锁时序细分：<br>① `register` 在 State 锁内看到 `s.closed == true`（`:1058`）：拒绝入堆，`try_after`/`try_every` 返回 `Err(AdmissionError::Closed)`，兼容 `after` 返回 `Err(Closed)`（`:893`）；<br>② `register` 在 `close` State 段（`s.closed = true` `:1298`）之前拿 State 锁入堆，即使 `close` 的 Gate 段已先设 `closed_g = true`：任务成功 push 入 `s.heap`（`:1079`）、`live` +1；随后 `close` State 段执行 `std::mem::take(&mut s.heap)`（`:1301`）把堆整体取走并在锁外对每条 `retire(CANCELLED)`（`:1309–1313`）⇒ 最终堆空、所有已登记任务 `TaskCell.state = CANCELLED` | `close` P5′ Gate 段（`:1279–1292`）：`closed_g=true`、摘 owner（unpark）、弹空 `waiters`（全部置 `wait_slot = SLOT_NONE` 并 unpark）、清 `backup` 与 `owner_armed`；worker 随后 LP-1 见 `closed_g` 走退出收尾 | 关闸后**不再需要** designated waker（全部 worker 退出；新生 worker 若 close 后 `try_spawn_worker` 仍会成功 spawn 但首轮见 `closed`/`closed_g` 空转即退，`tests/g29_worker_concurrency.rs:285` 已测） | `register` 若撞上已完成的 `close` State 段返回 `Err(Closed)`；若早于 State 段入堆则返回 `Ok(TaskHandle)`，但该句柄随后被 close 标记 `CANCELLED`（**close 的准入线性化点是 State CS 内 `:1298` 写 `s.closed = true`**；Gate `closed_g` 是驱动退出信号，不回滚已入堆的注册而是统一取消之） | **关闭后不继续受理新任务**（后续 `try_after` 恒 `Err(Closed)`）；`close` 本身幂等可重入（含回调内调 `close`，`tests/scheduler.rs:496` 验证） | **无任务在 `close()` 返回后仍 `PENDING` 滞留堆内**：`close` 返回前已持 State 锁 drain 全堆并置 `CANCELLED`；已出堆在途回调照跑完（合同 `close` 不等在途） | 既有（全绿）：`tests/scheduler.rs:468` `close_rejects_registration_and_clears_pending`、`tests/scheduler.rs:496` `close_from_within_callback_is_reentrant_safe`、`t_z9_close_broadcast_with_inflight_callback`（`:5139`）、`tests/g29_worker_concurrency.rs:230` `close_returns_immediately_and_join_is_per_worker`、`tests/g29_worker_concurrency.rs:285` `try_spawn_worker_after_close_is_pure_thread_creation_spins_out`、`tests/g29_worker_concurrency.rs:303` `close_racing_spawn_handle_terminates_regardless_of_order`、`t_z8_owner_exit_race_register_and_close`（`:5069`）。**补充边界披露**：`register` 早于 `close` State 段但晚于 `close` Gate 段的窗口内返回 `Ok` 而任务被立即 CANCELLED 是双锁分段结构的既定行为（代码已核实 `:1058` 只查 `s.closed`）——此「返回 `Ok` 后被 close 取消」特定窗口若要求专门断言可补测试，当前标 **`CODE-VERIFIED`（已有并发 close 测试覆盖收敛性，精确窗口返回值断言 `UNVERIFIED`）** |
| **7** | **`stop`（`WorkerHandle` drop P4′）落在 owner/backup 转换中**（含 H1–H5、E1 选举停靠或 owner 回调 Busy） | P4′ 在**单个 Gate CS**内完成：置 `stop` 信标（SeqCst）、从 `g.waiters` O(1) 摘除目标槽并同步 `swap_remove` 移位节点的 `wait_slot`（`remove_waiter_at` `:1897`），`stop` 目标 `wait_slot` 置 `SLOT_NONE` ⇒ 完成后目标节点**不在 `waiters`**，其它节点 INV-SLOT 不变 | 若目标是当前 owner：交接 owner 给继任/清理（P4′ 规则）；若目标是当前 `backup`：同 CS 清 backup 并执行 E3 `reconcile_backup` 重选新 backup 并 unpark（rustdoc `:1641–1649`、实现 `:1944–1955` 邻域）。若目标正在跑回调（Busy），信标不中断在途回调，待其当前迭代后退出 | **是**（E3 在**同一 Gate CS 内**完成重选，不存在「backup 被 stop 后系统空窗期无 backup 且无人补选」——这也是此前独立审查 P1-1 修复后要守的不变量） | `WorkerHandle::drop` 正常完成、**不 panic、不 join、不关闸**（#72 rustdoc `:1641–1649`）；被 stop 的 worker 线程随后正常退出（若外部显式提取 `JoinHandle` join 则为 `Ok(())`）。后续不触发 L3 | **是**：`close` 未被调用，其余 worker 与 `tick()` 继续服务（`tests/scheduler_handle_lifecycle.rs:185` 验证 drop 自己句柄不关闸） | **否**：owner 交接或继任补位 + 定向 unpark 保证 State 堆内未到期任务由其余存活 worker 接管；若宿主主动 drop 掉了**全部** worker 句柄，则后台无 driver（与行 5 相同的宿主 driver 配置边界，`tick()` 仍可驱动） | 既有（全绿）：`z_e1_unique_backup_and_e3_reelects_on_stop`（`:4006`）、`t_z3_owner_transfer_racing_stop_and_register`（`:4770`）、`t_z6_stop_owner_targeted_and_successor`（`:4964`）、`t_z7_stop_waiter_slot_compaction`（`:5031`）、`z_dock_backup_reelect_cs_reproducible_two_rounds`（`:6370` 在 E3 reelect CS 内停靠 stop 两轮复现）、`z_lp3_plain_claim_removes_waiter_slot_and_not_e3_target`（`:6202`）、`tests/scheduler_handle_lifecycle.rs:185`。**本行：`TESTED (PASS)`（已覆盖 stop 与交接/E3/停靠点并发格）** |
| **8** | **异常 worker 退出**（分 8a L1/L2 已捕获框架/回调 panic、8b L3 未消费 panic、8c 正常 stop/close 退出） | 退出必经 P6′（L1/L2 退出交接与 L3 `p6_prime_l3_safe`）或 LP-1 `stop`/`closed_g` 退出交接：self 从 `waiters` 移除、`wait_slot = SLOT_NONE`，退出自检要求 self 不在 `timer_owner`/`backup`/`waiters`（`:2119–2123`） | 8a/8b 由 P6′ / `p6_prime_l3_safe` 清 owner（pop 继任或置 None，`owner_armed=false`）与 backup（E3 重选）；8c 由 LP-1 退出路径正常交接 | **是**（只要有其它存活 worker 且池非空，继任者已被 `p6_prime_l3_safe` 置 `TimerOwner` 并 unpark 接管，或 LP-1 递补）；`close` 终止态除外（见行 6） | - **8a L1 回调 panic**：被 `fire` 内层 L1 捕获、计入 `panics`（`panic_count` +1），按任务类型处理（Once 不执行第二次；Every 按周期语义重臂或终止）worker 继续存活；**L2 `fire` 驱动段 panic**（如重臂 Clock panic）：`panic_count` +1、P6′ 交接后 worker 正常 `return`（线程退出码 `Ok(())`）；<br>- **8b L3 loop-step panic**：`panic_count` 不变，交接后 `resume_unwind` 原 payload → OS `JoinHandle` 为 `Err(payload)`，公开 `WorkerHandle::join()` 则先 `close()` 再 `resume_unwind`（注 2） | **是**（L1 原 worker 存活或 L2/L3 后继任接管；`Scheduler` 不关闸） | **否**（一旦 State 锚存在且有存活后继 worker，新 owner 以 `owner_armed=false` 任命转换态进入 H2 重读 State 锚（`:2093` 注释明写禁直接 armed 入睡）⇒ 不会因前任死在武装半途而睡死） | 既有（全绿）：8a 回调 panic `tests/g29_panic_and_memory_contracts.rs:124` `rearm_clock_panic_is_caught_counted_and_worker_exits`（该测试同时验证 L2 重臂 panic 计数与 worker 退出，`panic_count` 口径准确对应 L2）；8a L2 `t_z8b_l2_fire_panic_counted_and_p6_handoff`（`:5665`）；8b `z_l3_reclaim_lock_free_fault_handoffs_and_rethrows`（`:4571`）、`z_l3_next_pending_deadline_backup_fault_e3_recovers`（`:4581`）、`z_l3_gate_cs_fault_gate_poison_into_inner_recovers`（`:4586`）、`t_z8b_l3_six_grid_and_gate_poison`（`:5748`）、`z_cap_7`（`:7854`）；自洽直调 `t_p6_prime_synchronous_successor_invariants`（`:6024`）。**超出模型的物理强杀（外部 `TerminateThread`/OS OOM killer 直接杀掉单个线程而不经 Rust unwind/L3）：不属于安全 Rust 语义可达路径，显式标 Out-of-model（不是 UNVERIFIED 混同）** |

#### 表下注释（澄清表内交叉引用，避免歧义）

- **注 1（无后台 driver 边界）**：所有「仍保留 designated waker」的论述前提是进程内还有 ≥1 个存活 worker。若调用方没有任何 worker（首次 spawn 失败）或把所有 `WorkerHandle` drop 到 0 个存活，则协议不保证自动后台点火，调用方需显式 `tick()`（G29-D11 / #87 明示的确定性内核双层形态）。
- **注 2（`WorkerHandle::join()` 与裸 `JoinHandle` 的区别）**：公开 `WorkerHandle::join(mut self)`（`:1629–1635`）的第一步是 `self.sched.close()`，然后才 `thread.join()` 并在 `Err(panic)` 时 `resume_unwind(panic)`。因此如果调用方用公开 `join()` 去收集某个 L3 panic worker，它会**同时关闭整个调度器**；内部测试验证「不因为某个 worker L3 死亡而波及其他 worker」时，测试代码直接操作提取出的底层线程句柄或仅断言单线程 `join` 行为（具体 `z_l3_*` 辅助函数如此实现，调用方应知悉公开 `join` 的 `close` 副作用已在 rustdoc `:1622–1624` 披露）。在表中「Scheduler 是否继续服务 = 是」指 **panic 本身不关闸、其他 worker 继续服务**；若宿主随后主动调用了 `WorkerHandle::join()`，则关闸是 `join` 自身 API 语义导致的，与 panic 无关。
- **注 3（行 3 `abort` 路径的可补子进程测试）**：可写一个集成测试 `tests/scheduler_l3_abort_subprocess.rs`：父进程用 `std::env::current_exe()` + 参数 `"--exact"` 启动自身测试二进制的隐藏子用例（标记 `#[ignore]` 或直接 env 变量门控），子进程内在 `#[cfg(test)]` 故障注入缝令 `p6_prime_l3_safe` 返回 `false`（例如注入测试 seam 或把自洽检查条件强制反转仅测试构建），父进程断言子进程 `ExitStatus` 非成功（Unix 可用 `std::os::unix::process::ExitStatusExt` 检查 `signal().is_some()`，Windows 检查 `code() != Some(0)`）。**当前尚未实现该测试 ⇒ 行 3 运行验证保持 `UNVERIFIED`。**

---

## D. `#337` 三方案完整对照与推荐排序（补齐原票验收第 1 条与维护者 D 节）

### D.1 对照范围与原票问题重述

`#337` 正文 `必答问题：三种合同比较（审计裁决 §4）` 指定三方案：
- **方案 1**：保留 zero-lock `cancel` 的 **sticky-wakeup 原语调查**（要求逐平台矩阵：Linux/macOS/Windows × gnu/musl，每候选给「sticky 语义 + 多 worker 唤醒 + 零依赖」三条件判定）；
- **方案 2**：**Wake Gate + `generation`**（契约修订候选，当前候选 Z 为其 Owner + Backup 角色分离精化实现）；
- **方案 3**：**有界重检 / park 上限**（zero-lock 退化候选：保留 zero-lock cancel，以最大陈旧唤醒延迟为公开合同，承担额外 idle wake/CPU 成本）。

维护者 D 节裁决要求：**不能因为候选 Z 已实现且 CI 绿就提前终止尽调**；方案 1 不能只拿「`AtomicU64` 不稳定、第三方 crate 破 ADR」代替逐平台其余候选结论；方案 3 若给不出可接受的公开延迟上界必须**明确淘汰**；方案 2 必须把正确性、合同代价、串行化面、`O(n)` 临界区延迟、candidate 峰值内存全部纳入；最终排序必须综合正确性、平台可用性、依赖政策、内存上界、尾延迟、与 `#52/#109` 合同兼容性。

### D.2 方案 1：逐平台 sticky-wakeup 原语矩阵（无第三方 crate / 不依赖 nightly）

先明确「零依赖」口径：本项目 `std-ext` 为**纯 std 零依赖 crate**（`ADR 0007` / crate 政策禁止新增第三方依赖）。因此矩阵分两层判定：
- **A 级（纯 `std` 安全 API）**：无 `unsafe` FFI、跨平台统一接口；
- **B 级（直接 OS 公开 ABI 手写 `extern` 声明，无第三方 crate，但需 `unsafe` FFI）**：Linux 直接 `syscall(SYS_futex, ...)`（不链 `libc` crate，声明 syscall FFI 无需额外依赖 crate）、Windows `kernel32.dll` `WaitOnAddress` 系。macOS 若无公开 futex ABI 则需写明公开替代的实际语义与缺陷。

| 候选原语 | 适用平台/ABI | sticky 语义（检查后入睡不丢唤醒） | 多 worker 唤醒（一次通知唤醒 ≥2 个或指定观察臂） | 零依赖（无第三方 crate） | MSRV 1.87 / 当前 1.96.0 稳定性 | 与现有 `std::thread::park` 模型 / 其它工程前提的兼容性 | 判定（作为跨平台统一 zero-lock 合同） |
|---|---|---|---|---|---|---|---|
| **`std` `AtomicU32::wait`/`notify_all` 与 `AtomicU64::wait`/`notify_all`** | 全平台（linux-gnu/musl、macos、windows 同一 std API 门控，gnu 与 musl 无差异） | 设计上有（库内 futex/event 原子检查+入队） | 设计上有 `notify_all` | 是（纯 std） | **NO**：`#[unstable(feature = "std_atomic_wait")]`，在 MSRV 1.87 与 pinned 1.96.0 均编译失败（E0599，`#337` 原票已记录 `AtomicU64::wait/notify_all` 探针 `E0599×3`；`std_atomic_wait` 为全 target 统一的 `unstable` 特性门） | 接口本身是 `&self` 无锁等待且带超时版本；但 stable 工具链不可得 | **不可行（工具链未稳定，非 ABI 问题）**。解锁条件：MSRV 升级至该 API stable 之后 |
| **第三方 `atomic-wait` / `event-listener` 等 crate** | 依 crate 支持面 | 依 crate（多数提供原子等待） | `atomic-wait` 主要为单值 futex 语义，`notify_all` 语义或多 worker 完全等价需逐 crate 证明（原票已指出 `AtomicU32` 限定 + 多 worker `notify_all` 未证明） | **NO**（引入第三方 crate，违反 `std-ext` 零依赖 ADR 0007；替换 ADR 属跨团队决策） | 各 crate 自身 MSRV 不一 | 同样未与 `std::thread::unpark` 统一 | **不可行（破 ADR 0007 零依赖硬约束；`#337` 已认定，本轮复核一致）** |
| **Linux raw `SYS_futex`（手写 `syscall` FFI 或 `SYS_futex` extern 声明）** | `linux-gnu`（x86_64/aarch64）与 `linux-musl`（x86_64/aarch64；直接 syscall ABI 不依赖 libc 实现细节，但 syscall 号随 CPU 架构变化，需按 `target_arch` 写常量表） | **YES**（内核对 32 位字 `u32` 做值比较与进入等待队列原子完成；`FUTEX_WAIT` 传 `expected_val` 不匹配立即返回） | **YES**（`FUTEX_WAKE` 的 `val` 参数指定唤醒个数，`INT_MAX` 即广播全部等待者） | **YES（crate 层面）**：手写 `unsafe extern "C" { fn syscall(...); }` 或 `#[link(name="c")] syscall` 声明，零第三方 crate（MSRV 1.87 支持 `unsafe extern`，Edition 2024/2021 均可）；但需引入 `unsafe` FFI 与 syscall 常量表（当前 `std-ext` 纯安全 Rust） | **YES**（syscall FFI 自 Rust 早期即稳定，1.87 可用） | **重大不兼容与限制**：① `FUTEX_WAIT` 经典接口操作对象为 **32 位 `u32`、4 字节对齐**（不能直接用 `AtomicU64`；u64 generation 编码需截断或拆低 32 位并用差值模运算）；② 经典 `FUTEX_WAIT` 的 `timespec` 超时使用 **`CLOCK_REALTIME`** 墙钟（NTP 回拨/跳变会影响锚；`FUTEX_WAIT_BITSET` 虽支持 `FUTEX_CLOCK_REALTIME` 标志选择是否 REALTIME，默认反而常用 MONOTONIC 的用法与 bitset 参数细节复杂；较新的单调钟通用接口 `futex_waitv` 需内核 ≥ 5.16）；③ **`Thread::unpark`/`park` 与 futex 是两套独立睡眠机制，不能混用**：worker 若在 `park_timeout` 睡而 producer 只 wake futex 地址则叫不醒，反之亦然 ⇒ 必须整体重写 worker 睡眠栈，放弃 std `Thread` unparker 的跨平台抽象 | **不可作为全平台统一合同**（Linux 专属，破 `park` 模型、引入 unsafe FFI 与经典 futex 超时钟约束）。若未来做平台专用后端需独立立项 |
| **macOS `__ulock_wait` / `__ulock_wake`** | `macos`（arm64/x86_64） | 内核支持类 futex | 内核支持 | 虽无 crate，但属 **Apple 私有 SPI（非公开 SDK 合同 API）** | FFI 可链到系统 libSystem，但私有符号不保证 App Store/系统更新兼容 | 私有接口风险不可接受 | **不可行（非公开 ABI）** |
| **macOS `kqueue` + `EVFILT_USER`（`NOTE_TRIGGER`）**（公开 POSIX/BSD 接口，手写 FFI） | `macos`（及 BSD） | `EVFILT_USER` 带 `NOTE_TRIGGER` 会在 kqueue fd 上记录触发状态（用户态未取走时下次 `kevent` 可读）⇒ 在 fd 维度具有粘性事件记录 | **有条件成立，非一次 `notify_all` 直等**：`kevent` 多线程并发阻塞读取同一 kqueue 时，触发的一个 `EVFILT_USER` 事件只会被其中一次 `kevent` 调用取走消费（内核事件队列消费语义，不自动复制给所有并发读者）⇒ 要实现「定向 owner/backup 两路」需**每个 worker 使用独立 `ident` 或独立 kqueue fd** 分别 trigger，或每次 register 用多个 `kevent` 变更批量 trigger 多个 `ident` | 是（无 crate，但需手写 `kqueue`/`kevent` FFI 与 `struct kevent` 的 C 布局绑定） | FFI 稳定 | 需为每 `Scheduler` 创建并管理 kqueue fd 生命周期；`close(fd)` 与另一线程正在阻塞的 `kevent` 调用之间存在 OS 级关闭竞态；同样**绕过 `std::thread::park`/`Thread::unpark`**，需自建睡眠与超时（`kevent` timeout 用相对 timespec 单调语义） | **不可作为统一跨平台合同**（macOS 专属 + fd 生命周期/消费语义复杂化 + 放弃 std park） |
| **Windows `WaitOnAddress` / `WakeByAddressSingle` / `WakeByAddressAll`**（`kernel32.dll` 公开 Win32 API，手写 FFI） | `windows`（Win8+；CI `windows-latest` Win10/Server 2022+ 支持） | **YES**（内核原子比较指定地址的值与调用方传入的 `compare_address` 值，不相等立即返回；相等才原子进入该地址等待列表后挂起） | **YES**（`WakeByAddressAll` 唤醒注册在该地址上的全部等待线程；注意按**值字节宽度**参数区分组：size 1/2/4/8 字节各自匹配，`size` 参数须与等待方传入一致） | 是（无 crate，`#[link(name = "kernel32")] unsafe extern "system"`；MSRV 1.87 支持） | **YES**（Win32 `system` ABI 稳定；Windows 10 SDK 在 Windows 构建可用） | 限制：① `dwMilliseconds` 为 **`DWORD`（u32 毫秒）**，最大值 `0xFFFFFFFF`（`INFINITE`）之前最大有限等待约 49.7 天，且精度为毫秒级（亚毫秒 deadline 需向上取整或自旋余量处理），须处理时间分片；② 同样**与 `std::thread::park` 不互通**，需在 Windows 单独替换睡眠实现为 `WaitOnAddress` 并维护值代际变化触发 | **不可作为统一跨平台合同**（Windows 专属）。作为单平台 zero-lock 替代在技术上成立（与 Linux futex 同属「若自研三套 OS 睡眠栈才可用」） |

**方案 1 矩阵综合结论（回应「不得以 AtomicU64 不可用就代替全部候选结论」）**：
- 逐平台原生 OS 原语中，**Linux 的 futex** 和 **Windows 的 `WaitOnAddress`** 确实**各自在单平台上**满足「内核粘性检查+睡眠 + 多 worker 唤醒 + 无第三方 crate + MSRV 1.87 可用」三条件（这点诚实承认，不夸大说原生原语都不行）；
- 但在 **macOS** 上：公开 ABI 没有等价于 futex/`WaitOnAddress` 的简单地址值等待系统调用（`__ulock_wait` 为私有 SPI），最接近的公开 `kqueue` `EVFILT_USER` 在多 worker 共享队列唤醒上有「单消费者取走」语义、需按 `ident` 设计广播并管理 kqueue fd 生命周期；
- 更重要的是，**即便 Linux 和 Windows 各自可用，三者（futex / WaitOnAddress / kqueue）是三个互不兼容、全部绕过 `std::thread::park` 的 `unsafe` 原生睡眠栈**：要支持方案 1 跨平台合同，就必须在纯安全 std crate `std-ext` 中引入三套平台专属 `unsafe` FFI 等待循环、各自独立的超时/时钟/精度处理与测试矩阵，并放弃现有 `std::thread::unpark` 的 token 机制。
- **因此方案 1 在「纯 std 安全抽象 + 零第三方 crate + MSRV 1.87」边界下判定为不可行（正式淘汰于当前工具链基线）**，唯一重开条件是：① Rust stable MSRV 包含 `Atomic*::wait/notify`（统一 std API，届时重评原语层）；或 ② 维护者明确修改 ADR 0007 允许受审计的 OS 抽象 crate / 批准三平台 `unsafe` FFI 自研并承担维护成本（属另立 ADR 的高成本决策，不是本轮最小修复）。

### D.3 方案 3：有界重检 / park 上限（量化陈旧延迟与 idle 成本模型 → 明确淘汰）

**机制定义（保持 zero-lock `cancel`）**：`cancel` 只做 CAS 退役 + 墓碑惰性回收（不动任何锁、不发 `unpark`）；worker 在 `park_timeout` 时把睡眠时间上限封顶为固定常量 `T_cap`（即 `d = min(deadline_remaining, T_cap)`），使错过某次唤醒的 worker 最迟在睡满 `T_cap` 后自行醒来重检 State 堆。

#### （a）最大陈旧唤醒延迟合同能否成立？

- **非实时 OS 上不存在硬墙钟数学上界**：在 Linux/macOS/Windows 通用调度器上，任何线程在 `park_timeout(T_cap)` 到期后仍可能因为 CPU 争抢、优先级饥饿、虚拟机暂停或内核调度延迟而迟迟不被调度运行（`std::thread::park_timeout` 文档同样不承诺准点唤醒）。因此若把「公开最大陈旧唤醒延迟」写成**硬墙钟上界（最坏情况保证）**，**方案 1、2、3 三者一样都做不到**，不能拿这个不可能的口径硬造合同。
- **能写入公开合同的只能是「睡眠时长参数上界 + 实测 SLO」两层**（与 Z 的四句式合同同构）：
  - **睡眠参数层上界**：worker 单次在 OS 的睡眠时间上限不超过 `T_cap`（不含 spurious 提前醒与外部 unpark；注意无 Gate 的方案 3 中外部 worker 也可能执行 `unpark`？若保留 `WorkerHandle` 停机等 worker 自唤醒，`unpark` 只会提前醒不会推迟醒）。因此，**在 CPU 立即可调度且忽略 OS 调度延迟的理想条件下**，一次 cancel 从 CAS 完成到 worker 下次重检堆顶的**模型内延迟上界为 `T_cap`**；
  - **实测 SLO 层**：与 `z-canonical.md:1329` `M-R52-3` 一样标为工程阈值而非理论保证。

#### （b）`T_cap` 陈旧延迟与 idle wake/CPU 成本的量化反比（先验算术模型，非实测数字）

**先验公式（纯数学推导，全部数值均为算术示例，不是基准测试读数）**：
设某 `Scheduler` 共有 `W` 个 worker 处于空闲或远锚睡眠状态，无 token 通知唤醒它们，只依赖 `T_cap` 超时自醒。每次自醒后若无更早 deadline 则再次睡 `min(remaining, T_cap)`，因此单位时间内每个空闲 worker 的**周期自醒频率上界为 `1 / T_cap`**，全体 `W` 个空闲 worker 的合计自醒频率上界为：

> **空堆/远锚周期醒频率密度 `λ_idle ≤ W / T_cap`（次/秒）**（不含 OS 触发的少量 spurious 唤醒；若系统繁忙导致 worker 每轮多耗时 `s` 秒处理空醒，实际频率略低于 `W/T_cap`，但仍为 `O(W/T_cap)` 量级常数后台唤醒负载）。

而取消引起的陈旧 pickup 延迟（模型内参数上界）**与 `T_cap` 成正比**：

> **理想可调度下的取消重检参数上界 = `T_cap`**。

把两者的典型档位放在一张表里看**硬权衡**（全部为先验算术值，单位与计算过程列出）：

| 若选择的 `T_cap` | 取消导致非最早或漏 token 场景的理想重检参数上界 | 当 `W = 8` 空闲 worker 时的周期醒上界 | 当 `W = 64` 空闲 worker 时的周期醒上界 | 工程评价（对照 Z） |
|---|---|---|---|---|
| **`T_cap = 1 ms`** | `1 ms`（理想调度，实测墙钟还叠 OS 调度延迟） | `8 / 0.001 = 8,000` 次/秒 | `64 / 0.001 = 64,000` 次/秒 | 延迟参数看似低，但空堆每秒空醒数千至数万次；且每次自醒需做 State 锁与堆顶检查 → 直接违背正典 `M-R52-1`（`z-canonical.md:1327`）「空堆零周期醒密度（>0 即红）」硬判据 |
| **`T_cap = 10 ms`** | `10 ms` | `8 / 0.01 = 800` 次/秒 | `64 / 0.01 = 6,400` 次/秒 | 空堆仍持续数百至数千次/秒唤醒；对 1ms 级任务延迟来说 `10ms` 参数上界已经偏大 |
| **`T_cap = 50 ms`** | `50 ms` | `8 / 0.05 = 160` 次/秒 | `64 / 0.05 = 1,280` 次/秒 | 秒级任务可接受重检节奏，但取消触发的重检参数上界达 50ms，且空堆仍有常数 CPU 唤醒 |
| **`T_cap = 1 s`** | `1,000 ms`（1 秒） | `8` 次/秒 | `64` 次/秒 | 延迟上界完全不可接受（一次取消可能让被取消任务的资源捕获长达 1 秒不被清扫重检） |

**同时暴露方案 3 的第二个结构缺陷（若不靠 `Thread::unpark` 发 token）**：
若方案 3 为了保留 `zero-lock cancel` 而完全不在取消路径调用 `unpark`，则 worker 已经因 `Thread::unpark` 预存的其它 token（例如上一次 register 站点遗留的 sticky token）立即醒来的行为不受 `T_cap` 控制；反之若保留 register 的 `unpark` 但取消不调 `unpark`，则：
- **只有最早 deadline 的锚真正需要 worker 在过期前被叫醒**：取消一个非最早 deadline 在理想场景不影响 worker 当前睡眠截止时刻（因为 worker 锚 `min(remaining, T_cap)` 本就不比原最早锚更晚）；但被取消的**如果恰好是最早 deadline**（例如唯一一个 5s 后任务被取消，或者一个比当前堆顶更早被取消的新任务曾提前了 worker 的睡眠锚）——在没有 `cancel` 通知时，worker 会继续睡在原锚上，不过此时原锚是更晚的未来时刻（旧最早锚 5s 已取消 → worker 本应在 `T_cap` 内醒来换锚，但若 `remaining < T_cap` 它本来就在原锚时刻前醒，重检发现堆已空立即再睡长锚）。**关键延迟受害点**是：取消后**堆顶变成一个新的更晚锚**时并不会造成晚点火（更晚锚醒早无害，醒后重读即可）；真正受害的是**取消后需要立即释放容量/捕获资源/推进清理的及时性**，以及 `cancel` 承诺中「If cancellation removes the current earliest deadline, wake the worker」这一 `#52` 明文条款——方案 3 为了保留 zero-lock 直接放弃 `cancel` 时主动唤醒，**公开 `cancel` 唤醒语义违反 `#52` 原票第 1 句要求**！

**方案 3 明确淘汰结论（给出可证伪的具体理由，不留含糊备选）**：
1. **违反 `#52` 原票唤醒合同**：方案 3 以 zero-lock 为由在 `cancel` 不发唤醒，直接不满足 `#52`「If cancellation removes the current earliest deadline, wake the worker」；若改成调用 `unpark` 唤醒，则 `unpark` 在 `std` 上并不需要 `cancel` 加锁（见下方诚实注记！）——这里必须补充一个关键事实，见 D.3.1。
2. **无法给出硬墙钟最大陈旧延迟上界**：非实时 OS 上只存在睡眠参数上界 `T_cap`，且若把可接受陈旧延迟压到毫秒级（如 `T_cap ≤ 1–10ms`），先验模型显示 `W = 8..64` 时空堆周期醒密度达 **800 ~ 64,000 次/秒**，与正典已确立并测试通过的「空堆零周期醒」（M-R52-1）直接冲突；若放宽 `T_cap` 到 `50ms–1s` 降低空堆醒率，则取消重检参数上界恶化到 `50ms–1s`。
3. **因此方案 3 不满足「公开可接受的陈旧唤醒延迟上界」**（硬上界不成立、软上界与 idle 零周期醒不可兼得），按维护者 D.3 指示：**正式建议明确淘汰方案 3**，不作为 Z 之后的含糊备选保留。

#### D.3.1 诚实技术补充：`zero-lock cancel` 在原语层究竟卡在哪里？（供维护者理解方案 1/3 与方案 2 的真实分界）

这里有一个值得在维护者面前讲透的技术真相（防止把 `zero-lock` 概念本身神化）：
- `std::thread::park` / `thread::unpark` 本身是**锁-free（从 Rust `std` API 层面使用时不获取用户可见互斥锁）**的：如果所有 worker 共享一个全局 `AtomicUsize` 编码位图或用固定槽位 `Thread` 句柄表，producer 在 `cancel` 中不做 `Mutex` 加锁、直接找到 worker 的 `Thread` 句柄调 `unpark`（per-thread unpark 内部是否使用锁是实现细节，但在 `std` API 语义上是 lock-free token 原语）——**那为什么方案 1 还要 sticky-wakeup 原语、为什么裸 `unpark` 不够？**
- 真正卡住裸 `unpark`（没有 Wake Gate）的原因**不是 OS 没有唤醒原语，而是「角色身份（谁是 owner、谁是 backup）与锚定提交的原子一致性」**：worker 在「读 State 得锚 `d_b` → 决定自己该睡多久 → 进入 `park`」之间，若 owner/backup 身份发生变化（例如 A 本在 LP-2 想当 owner，却先被 C 抢走 owner；或 producer 按旧快照选中了 B 去 unpark，而 B 其实正要下班、真正接班的 C 没有被 unpark），会出现「**通知发给了错误的/正在退出的线程，而新 owner 已经进入无限 `park()` 永远不知道有新锚**」。`unpark` 的 sticky token 只保证**发给某个具体 `Thread` 的那一次通知不丢**，不保证「**你选的这个 Thread 就是此刻正确的观察者**」。
- 方案 1 想找的是**「不需要互斥锁就能原子地把『角色所有权/代际』与『进入睡眠』绑定」的原语**（类似 Linux futex 的 `expected_value` 检查+睡眠一体：只要值没变就睡，变了就立即失败返回，天然封死「检查后、入睡前」窗口）；而 `std` stable 上没有跨平台暴露这种原语（`Atomic*::wait` 正是这样的原语，但未 stable），所以方案 2 用一把**极短的 Wake Gate Mutex** 把「角色/槽位状态 + `generation` + 进入 park 前的最终确认（LP-2/H5 锁内判据）」原子串起来。
- 把这个原理写进决策记录，比简单说「futex 不跨平台」更能证明 PM/团队真正理解了为什么选方案 2 而不是裸 `unpark`。

### D.4 方案 2（Wake Gate + `generation`，当前候选 Z）全量账目（含审计方要求的新增维度）

| 维度 | 方案 2 / 候选 Z 的具体账目与证据状态 |
|---|---|
| **正确性与 lost-wakeup 封闭** | **协议设计消除了丢唤醒窗口，但以所列 C1/C2 溢出补丁与剩余确定性交错测试落地为前提（未全部落地前不宣称 complete correctness closure）**。机制：Wake Gate 单 `Mutex` 统一保护 `timer_owner`/`backup`/`waiters`/`generation`/`closed_g`：通知侧在同一临界区内完成「角色/槽位选择 + `generation++`」并定向 `unpark`，worker 侧在 H3/H5/LP-2 锁内重核 `generation` 与锚后进入 `park`/`park_timeout` ⇒ 封闭「最后 PENDING 检查 → 入睡」窗口（`#337` 背景要求的缺陷）。Owner + Backup 双观察者模型在 owner 执行回调 Busy 时由 backup 承接新锚；H1–H5 握手 + 三相 `discharged` 恒回 H2 使三源（token/timeout/spurious）不携旧锚再睡。现有 CI 与多轮并发交错测试通过（具体测试见 C3 矩阵）；且 `generation`/`WorkerId` 溢出两条边界当前代码有未闭合缺陷（C1/C2，已给补丁提案待批），同时精确 cancel-CAS→Gate 与 close 两阶段的部分确定性交错测试仍标 `UNVERIFIED`（见 `z-s9` §3 矩阵）。在这些补丁与测试完成前，Option 2 的准确表述为：协议设计消除了丢唤醒窗口（subject to the listed overflow patches and remaining deterministic interleaving tests）。 |
| **合同代价（`#52/#109`）** | 需两项独立合同批准：**CD-1**（`cancel` 由 zero-lock/lock-free 改为 CAS/epoch 锁外 + 1 次 Gate Mutex + ≤2 unpark，不再是 lock-free）与 **CD-2**（通知触发从仅最早 deadline 取消扩大到每次成功取消，产生良性超集唤醒）。另有 rustdoc 更新（CD-3 L3 实现态与 `#52` 唤醒/锁面描述）与 ADR/正典同步。原票正文不改写，独立补充文件记录生效版本。详见 `z-s9-contract-review-52-109.md` §2。 |
| **同步串行化面（按源码精确列出，不笼统沿用旧文「6 个点」）** | 区分**外部 producer 站点**与**worker 内部站点**，全部共享同一把 `shared.gate`：<br>**外部 producer / 生命周期 Gate CS**：① `register` 站点 1（State 释放后取 Gate，`generation++` + ≤2 unpark，`:1087–1089`）；② `cancel` 站点 2（CAS 后 `notify_four_sites`，`:1554`）；③ `close` P5′（Gate CS 置 `closed_g`、清 owner/backup/waiters 槽并逐个 unpark，`:1279–1292`，随后释放 Gate 再取 State）；④ `WorkerHandle` drop P4′（Gate CS 置信标、摘槽、E3 重选、unpark ×1）。<br>**内部/共享路径 Gate CS**：⑤ `reclaim_cancelled` 回收 >0 后的站点 3（`:1392` `notify_four_sites`）；⑥ 周期 `Every` 重臂站点 4（rearm 后 `notify_four_sites`）；⑦ worker 循环 LP-1 角色分派检查、LP-2 owner 锚采样锁内判据、LP-3 领取发布与 `prepare_waiter_spare`（两阶段）、H3 提交锁内判据、`reconcile_backup`（E3 选举/补选）等。<br>**锁序纪律**：跨锁路径只允许单向 `Gate → State`（`close` 先放 Gate 再取 State）；`unpark` 与 `generation` 更新在 Gate 内，用户回调、计时 `Clock::now`、I/O、drop 捕获环境均不在 Gate CS 内执行。 |
| **临界区时间成本（含 `O(n)` 扩容）** | 普通 Gate CS（LP-2 判据、`generation++`、≤2 unpark、普通 push/pop）为短常数工作；`swap_remove` 为 O(1)。**唯一 `O(n)` 临界区**是容量增长安装时 `candidate.append` 在 Gate 内搬移当前 `old_len` 个指针（`O(当前 waiter 数)`，瞬时 O(n)、摊销 O(1)，证明见 `z-s12` §3.2）。尾延迟非劣门 `M-R52-4`（`:1330`）与扩容预注册 `M-CAP-*`（`z-s12` §3.3）已立计划，**实测未做（`BLOCKED-BY-AUTH`）**。 |
| **内存上界（驻留 vs 瞬时，严格分账）** | **驻留 backing**：`O(C_peak) = O(P_peak)` 字节（64 位下 `≤ 2·P_peak·8` 字节量级，保留峰值至 `Shared` drop，不 Gate 内 shrink）。<br>**并发瞬时 candidate（未采用）**：最坏 **`O(P_peak²)` 字节**（方案 A 诚实披露，无全局增长锁）；在同步 `P_peak` 个满表 `capacity = P_peak` burst 下请求字节上界约 `P_peak × 2·P_peak × 8`（例：`P_peak = 1024` 时约 **16 MiB** 请求字节）。详见 `z-s12` §3.1。另有每 worker 一个 `Arc<WorkerNode>`（常数大小）与 `OnceLock<Thread>` 句柄。 |
| **依赖、平台与 MSRV** | 100% 纯安全 `std`（无第三方 crate、无 `unsafe` 平台 FFI、不依赖不稳定 API），统一 `MSRV 1.87` 与当前工具链。已在 CI 的 **Linux / macOS / Windows 三平台**编译并通过协议测试（macOS 曾有的测试夹具 Mutex 首锁探针干扰已通过构造期预初始化闭合，`3400817` 全 CI 绿）。 |

### D.5 三方案总对照表与推荐排序（提交维护者决策，非已批准结论）

| 对照维度 | 方案 1（zero-lock sticky 原语调查） | 方案 2（Wake Gate + generation / 候选 Z） | 方案 3（有界重检 / park 上限） |
|---|---|---|---|
| **1. 正确性与 lost-wakeup 封闭能力** | 理论上 futex / `WaitOnAddress` / `Atomic*::wait` 的原子值检查+睡眠能封闭单点窗口，但要同时协调 **owner/backup 角色身份迁移**仍需跨 worker 共享代际/所有权编码设计，跨三原语实现各自正确性证明成本高 | **协议设计已消除丢唤醒窗口**（角色与 `generation` 在单一 Gate 内串行化，H3 校验代际 + H2 恒重读 State），**但以所列 C1/C2 溢出补丁落地与剩余确定性交错测试（当前 `UNVERIFIED` 格）通过为前提**——不表述为已完成 complete correctness closure | **不封闭快速及时性**（只靠 `T_cap` 兜底重检；睡眠参数上界内自愈，期间观察者可长时间持有旧锚） |
| **2. 平台可用性与 MSRV 1.87** | 纯 `std` 原语未 stable（全平台 E0599）；原生 syscall 需 3 套不同 `unsafe` FFI 栈，macOS 公开原语（`kqueue`）多 worker 广播语义需额外设计、私有 `ulock` 不可用于生产 | **三平台（Linux/macOS/Windows）统一可用**，CI 三平台已跑绿；MSRV 1.87 兼容（`Thread::park`/`unpark`/`park_timeout` 为早期 stable API） | **三平台统一可用**（`park_timeout` 本身跨平台），无需 FFI |
| **3. 依赖与 unsafe / ADR 政策** | 纯 std 不可行；纯 crate 零依赖需大量手写 `unsafe extern` FFI 与 OS 布局常量；第三方 crate 破 ADR 0007 零依赖 | **零第三方 crate、零 `unsafe` FFI**，完全符合 `std-ext` 零依赖政策与 ADR 0007 | **零第三方 crate、零 `unsafe` FFI** |
| **4. 内存上界（驻留 vs 瞬时）** | 若自研 futex/`WaitOnAddress` 代际计数器，无需 `waiters` 动态 backing（但角色注册表/等待槽仍需静态槽位上限或动态存储；若限制 worker 数又与「无固定 worker 上限」冲突） | 驻留 `O(P_peak)` 字节；同步 burst 最坏瞬时 candidate `O(P_peak²)` 字节（已分账披露，支持包线预算见 §3.1） | **无额外 Gate / `waiters` 容量结构内存**（若不用角色队列），内存开销最小 |
| **5. 尾延迟与 idle 成本（空堆）** | 原语层可实现零空堆周期醒（值变即醒）；但跨三 OS 自研栈的实测尾延迟完全未知（未做） | **空堆已做到零周期醒**（M-R52-1 目标，`0` 次/秒设计值，已有测试验证）；唤醒路径为定向 ≤2 unpark；cancel 尾延迟需按 D-Z2 / M-R52-4 非劣实测 | **空堆必有非零周期醒**（上界 `W/T_cap` 次/s；要控制陈旧延迟参数上界在 1–10ms 则空堆醒密度达数百至数万次/s）；非实时 OS 无硬墙钟延迟上界 |
| **6. `#52/#109` 合同兼容性** | **无需修改** `#52` zero-lock cancel 合同（这是它唯一最大的合同优势） | **需修订**：CD-1（1 次 Gate mutex）与 CD-2（每次成功取消通知超集）须分别获批，rustdoc 与合同 delta 记录同步更新 | **部分冲突**：若完全不通知则违背 `#52`「取消当前最早 deadline 时唤醒 worker」；若通知 `unpark` 又需身份/角色映射协调（退回类似 Gate/原语问题） |
| **方案当前结论** | **当前 MSRV/零依赖基线下淘汰**（附可重开条件：MSRV 包含 `Atomic*::wait`，或另立 ADR 引入受控平台原语/抽象 crate） | **推荐首选方向（在平台可用性、零依赖、空堆零周期醒三个硬约束下唯一候选），其丢唤醒窗口由设计消除，但以 C1/C2 溢出补丁与剩余确定性交错测试完成及 CD-1/CD-2/CD-3 合同批准为生效前提** | **明确淘汰**（陈旧延迟上界与 idle 零周期醒不可兼得，且无硬墙钟上界；不留作含糊备选） |

#### 最终推荐排序（供维护者拍板）

1. **首选：方案 2（Wake Gate + generation，候选 Z）** —— 推荐条件性合并路径：维护者批准本组独立补充规范（A1 B4 谓词与 checked 算术、A2 瞬时 `O(P_peak²)` 预算与包线规则、A3 预注册计划）与 `generation`/`WorkerId` 溢出策略（C1/C2），批准独立合同决策 **CD-1 / CD-2 / CD-3**（各自独立，不打包），然后在获批后单独落地 §2.2 补丁与 C1/C2 补丁及其判别测试 + §3.3 交错测试，门禁全绿后合入 PR #338；正式性能采数仍维持 **`BLOCKED-BY-AUTH`** 直至 D-Z2/M-R52 与 `M-CAP-*` 预注册被明确解锁并跑绿。
2. **次位（重开条件保留，不作当前实施路径）：方案 1** —— 若未来 Rust stable MSRV 提供稳定的 `Atomic*::wait/notify` API，或维护者愿意另立 ADR 修改零依赖约束以引入成熟跨平台原语 crate，可重新开启原语层尽调（它的核心优势是保留 `zero-lock cancel` 合同）。
3. **末位（明确淘汰）：方案 3** —— 公开硬墙钟延迟上界在非实时 OS 不成立，参数上界 `T_cap` 与空堆零周期醒形成不可调和的线性反比（`λ_idle ≤ W/T_cap`），且完全无通知版本违反 `#52` 唤醒条款；明确淘汰，不留作备选。

> **推荐排序性质声明**：以上为 PM 提交维护者的**选型建议**，状态为 **`待维护者决策`**（对应 `#337` 验收第 3 条）。候选 Z 已有代码和 CI 绿不代表维护者已最终批准方案 2 或已批准合入 PR #338；也不代表 `#335` 评分或 G29 分数发生任何变动。

### D.6 `#337` 通用验收对照（逐项诚实状态）

| 原票通用验收项 | 当前状态 | 证据 / 缺口 |
|---|---|---|
| 精确构造「最后一次检查完成 → cancel → worker 开始 wait」交错的确定性测试；正确实现过、移除关键同步步骤的变异实现红 | 协议已有等价/强化窗口测试，针对 Z 的 H3/LP-2 检查-入睡窗口 | `t_zb6_h3_recheck_abandons_stale_db`（`:5761`，H3 前 generation 推进使旧 `d_b` 放弃提交）、`z_force_spurious_discharge_and_h2_recheck_ledger`（`:4241`）、`z_owner_arm_hook_window_token_covers_park`（`:3946`，owner_arm_hook 停在 Gate 已释放窗内 register，预存 token 使随后 park 立即返回）；正典 M-Z1..M-Z11 / M-ZC 系列定向变异在正典 G-R52-1 门中列明（其中「cancel 特有」窗口可通过 §3.3 拟补 `z_cancel_non_earliest_h3_abandons_via_generation` 强化，状态标 `PENDING`） |
| 性能证据按方案 2 预注册纪律执行（≥12 配对、MDE 5%、log-ratio 95% CI） | **FROZEN-PENDING / `BLOCKED-BY-AUTH`（未采数）** | 统计纪律已在 `z-canonical.md` §9.5（`:1341–1350`）冻结，扩容负载补充在 `z-s12` §3.3 以相同纪律冻结为提案；正式采数未授权、零性能读数、不宣称性能通过 |
| 结论 = 三合同对照表（语义/平台/依赖/性能/契约代价）+ 推荐排序交维护者决策 | **本文件 D.2–D.5 已交付完整文本** | 状态：**`PROPOSED / 待维护者决策`** |

---

## 附：获批后的实施顺序建议（不越权执行，仅供维护者排期参考）

1. **第一批复（纯设计批准）**：维护者审阅三份独立补充文件（`z-s12`、`z-s9`、`z-337-design-closure`），对 **A1 代码补丁方案、A2 包线/预算表述、C1/C2 补丁方案、CD-1 / CD-2 / CD-3** 逐项给出批准或修改意见。获批前产品代码保持 `3400817` 原样。
2. **第二批落地（获批后的实施 commit，单独立 commit 便于审 diff 与重跑 mutation）**：
   - 落地 `z-s12` §2.2 的 B4 `required_growth` 谓词 / `checked_*` 算术 / `MAX_CAPACITY_GROWTH_RETRIES = 64` 重试预算与 `R-NORMAL`/`R-L3` 策略出口（按维护者拍板）；
   - 落地 C1 的 `generation` `checked_add(1)` + 解锁后 fail-stop 策略与 C2 的 `WorkerId` `fetch_update` 不回绕分配 + `ErrorKind::Other`（带固定静态消息 `WORKER_ID_EXHAUSTED_MSG`）返回；
   - 补充纯测试代码（`#[cfg(test)]` 测试与集成测试文件，不动产品行为）：`z_cap_10..12`、burst 正确性测试 `z_cap_burst_many_publishers_full_table_synchronized`、`z_gen_1`（含 `is_poisoned()` 断言）、`z_wid_1`、`z-s9` §3.3 的三个取消交错测试；
   - 同步更新 `docs/reference.md` 和 `scheduler.rs` 对应 rustdoc 行（按获批 CD 文本逐字写入）与 PR #338 描述。
3. **第三批验证与审批闭环**：先本地跑 `cargo +1.87.0 check -p udf-std-ext --lib` 与 `cargo +1.87.0 test -p udf-std-ext --lib scheduler`，再跑 fmt/clippy/doc `-D warnings` 双面、三平台 CI（含 MSRV 1.87 job）、定向变异与 `cargo-mutants` 验证新增分支；收集新测试证据后请维护者复核 Correctness/Test 与 Implementation 门禁。性能采数（Performance gate）继续在 `BLOCKED-BY-AUTH` 中等待维护者单独解锁指令。所有批准版规范文件在获批后才把状态字段改为维护者指定的状态并生成**新的**独立哈希清单（不覆盖历史 SUMS，不改 `INDEX.md` 冻结行数）。
