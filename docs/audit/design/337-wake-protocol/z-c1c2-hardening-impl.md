# Wake Protocol Post-Merge Hardening（generation / WorkerId 耗尽与 backing 驻留）实施记录

- **来源**：#337 2026-12-24 02:17:25Z 评论《Post-merge hardening review — generation / WorkerId exhaustion and retained-capacity boundary》（PR #338 合入后的增量复核）。
- **维护者授权**：维护者 2026-12-24 会话指令——评审其合理性，基于该设计补全剩余缺口后直接实施收口（不再开纯文档回合、不重开 #337 与 #339）。
- **边界**：生产公开 API 签名、依赖树、锁序、owner/backup 协议、CD-1..CD-4 与 G29-D5（未耗尽时）零变化；RCC / RCC-lite **未采纳、未实现**。冻结的 `z-337` / `z-s12` / `canonical_registry.json` 与全部历史 `SHA256SUMS*` 零字节改动（`render_registry.py` 离线校验保持 PASS；`z-s12`/`z-337` 内 `PENDING` 属冻结提案文档快照，当前落地状态以本文与 `docs/reference.md` 为准）。本文档不重写已合并 PR #338 正文。

## 1. 设计评审结论与补全点

**裁决：审计方 02:17 设计合理，采纳。** 两处 P1 在 `std-ext/src/scheduler.rs` 源码中核实成立：

1. `GateState::generation`（u64）在 `notify_four_sites` 内原为 `g.generation += 1`：debug 下持 Gate 锁溢出 panic 毒化锁，且四个真实调用上下文（宿主 `register` / 宿主 `tick` / 宿主 `cancel` / worker `fire` 重臂 / 用户回调内 `cancel` / `TaskHandle` Drop）分属无 catch、L1、L2、L3、析构五类栈，panic 会被 L1 吞成用户回调 panic、被 L2 当框架 panic 吞掉或 double-panic 非受控 abort；release 下回绕到 0 破坏 H3 `generation == g0` 相等比较的单调纪元（ABA 风险）。
2. `next_worker_id: AtomicU32` 原为 `fetch_add(1, Relaxed)`（初始值 1）：`WorkerId` 被 self-exclusion、`is_backup_node`、`wait_slot` 身份校验与 `CURRENT_WORKER_ID` TLS 用作**协议身份**而非统计标签；`fetch_add` 回绕产生身份复用会直接导致漏 unpark 唤醒或槽位身份混淆。串行累计 spawn-drop 即可推进计数器（无需 42 亿并发线程）。

**基于其设计补全/调和的 4 点**：

1. **与旧 `z-337` C1.2 未实施草案的 `drop(g)` 差异调和**：02:17 新评论明确改为「耗尽发生时 Gate mutex 正被持有、立即 `abort()`」。实现以 `advance_generation_or_abort(g: &mut GateState)` 收 `&mut GateState` 参数在**编译期证明调用方持 Gate**，`checked_add(1)` 为 `None` 时调用 `#[cold] fn generation_fail_stop() -> ! { std::process::abort(); }`（不释放 guard 即终止进程）。进程立即死亡由 OS 回收全部锁与内存，同样不 unwind、不 poison、无存活观察者看到半更新状态；`#[cold]` 保持正常热路径代码布局紧凑。此条覆盖旧 `z-337` C1.2 中未实施的 `drop(g)` 表述。
2. **子进程测试防「假绿」双保险**（02:17 原设计只写「父测试断言子进程非成功退出」）：Rust 子进程若在到达 `abort` 前意外 panic 会以退出码 `101` 退出，也是「非成功退出」——单看 `!status.success()` 会把测试脚本自身错误误判为 fail-stop 通过。本实现：
   - abort 断言加严：Unix 精确要求 `signal() == Some(6)`（SIGABRT，纯 std `ExitStatusExt`）；Windows 排除 `0` 与 `101`；
   - 每个上下文同时跑 **normal 控制组**（初值 `MAX-1`：子进程内部断言走到目标站点后的精确 `generation == MAX` 与站点专属正向状态，正常返回交 libtest 输出 `1 passed`）与 **abort 组**（初值 `MAX`）。父测试对 normal 组断言 `status.success()` **且** stdout 含 `1 passed`（排除 `--exact` 过滤器零命中空跑）。
3. **四真实站点之外补 L1 吞 panic 场景与回滚/后检查变异**：子进程矩阵 6 个上下文覆盖站点 1（`try_after`）、站点 2 显式 `cancel()`、站点 2 `drop(handle)`、站点 3 `tick()` 内 `reclaim`（用 `heap_len()==0` 证明 16 条墓碑真实被重建摘除，排除阈值早退空测）、站点 4 `every` + `MockClock` 重臂（用回调执行计数 + `live_registrations()==1` 证明真实重臂）、以及**用户回调内 `cancel()`（L1 `catch_unwind` 上下文）**（若实现退化为 panic 会被 L1 吞掉而子进程 `exit(0)`，父测试立即判红）。WorkerId 侧补「OS spawn stub 调用计数在耗尽时零增长」（杀检查后置）与「spawn 失败后 ID 不回滚」（杀 `fetch_sub` 回滚）。
4. **P2 backing 观测不混入 bench 计时区段也不新增公开 API**：`benches/std_ext.rs` 是外部 crate 视角，读不到私有 `GateState::waiters` 且不应为观测加公开接口或改现有 bench 计时负载。故在 `scheduler.rs` 内新增生命周期观测测试直接读取私有字段，并用 `Weak<Shared>` 确定性证明 drop 释放（比 allocator RSS 是否归还 OS 更强、无抖动），实测 manifest 行记录于 §4。

## 2. 生产代码改动清单（全部在 `std-ext/src/scheduler.rs`）

- `WORKER_ID_EXHAUSTED_MSG`（固定 `"scheduler internal worker id space exhausted"`）与 `allocate_worker_id_checked(&AtomicU32) -> std::io::Result<u32>`：`fetch_update(Relaxed, Relaxed)` 在 `cur < u32::MAX` 时 `Some(cur + 1)`，否则 `None` → `Err(std::io::Error::other(...))`（`ErrorKind::Other`，`Error::other` 自 Rust 1.74 稳定，MSRV 1.87 实测编译通过）。
- `try_spawn_worker`：首行调用 `allocate_worker_id_checked(&self.shared.next_worker_id)?`（位于 `WorkerNode::new`、闭包构造、`(self.shared.spawn)` 之前）；OS spawn 失败不回滚 ID；`try_spawn_worker` `# Errors` 与 `spawn_worker` `# Panics` rustdoc 已写明两类错误区分、固定消息与 ID 空洞语义（公开 rustdoc 不暴露内部宽度数值细节以外的新承诺）。
- `generation_fail_stop()`（`#[cold]`，`std::process::abort()`）与 `advance_generation_or_abort(&mut GateState)`：`checked_add(1)` 成功先写回、随后严格按原代码顺序对 owner/backup 执行 ≤2 定向 unpark；`None` 立即 abort。四个调用站点（register / cancel winner / reclaim>0 / Every rearm）不增不减，stop/close 生命周期路径未加成 generation 站点。

## 3. 测试与定向变异证据

### 新增测试（`std-ext/src/scheduler.rs` `mod tests` 内，纯私有字段注入、零生产 cfg(test) 新字段/方法）

| 测试函数 | 覆盖 |
|---|---|
| `z_gen_1_boundary_normal_increment` | `MAX-2 → MAX-1 → MAX` 真实站点 1 连续两次递增不提前 abort；debug/release 双 profile 通过 |
| `z_gen_2_real_abort_subprocess` | 6 上下文 ×（normal `MAX-1` 控制 + abort `MAX`）共 12 次独立子进程；Unix SIGABRT、Windows 非 0 非 101；normal 断言 stdout 含 `1 passed` |
| `z_gen_abort_child_entry` | 子进程入口（父进程全量 `cargo test` 时 env 未设秒退，0 成本） |
| `z_wid_1_u32_exhaustion_never_wraps_or_reuses_and_scheduler_stays_open` | `MAX-1` 成功分配、计数器到 `MAX`；随后 3 次 `try_spawn_worker` + 1 次 `spawn_worker`（带因 panic 消息含固定文本与 `Other`）全部拒绝；`ErrorKind::Other` 固定消息；OS spawn stub 调用次数不变；Gate 名册/`closed_g`/`Arc::strong_count` 零副作用；既有真实 worker 继续点火、`is_closed()==false`；close 后耗尽亦返回 `Err(Other)`（后者在 `z_wid_2` 断言） |
| `z_wid_2_os_spawn_failure_consumes_id_and_no_rollback` | 注入 OS `WouldBlock`：原样传播 `kind`、ID 1 被消耗（计数器=2）不回滚；恢复后下一 ID 为 2（空洞不复用）；close 后未耗尽遵循 G29-D5 仍 `Ok`、close 后耗尽返回 `Other` 且不再调 OS spawn |
| `z_wid_3_concurrent_exhaustion_at_most_one_winner` | `next=MAX-1` + Barrier 8 线程并发抢：恰 1 `Ok(id==MAX-1)`、7 `Err(Other)`，计数器终值 `MAX` |
| `z_waiters_backing_peak_retained_until_scheduler_drop` | P2：32 worker 峰值入表 → 全部句柄 drop 停机 → 200ms idle → `len=0` 且 `capacity` 保留 → `Weak<Shared>` 在 drop `Scheduler` 后失效（backing 完整释放） |

### 定向变异结果（手工精确注入 → 真实测试断言判红 → 逐字节还原 sha256 一致 → 全绿）

原始文件 sha256（改完后测试前状态）与还原后 sha256 完全一致（记录于 `verify/2026-12-24-c1c2-mutation/summary.json`）。**9 个变异共 11 次定向运行，11/11 全部由测试断言失败判红（`rc=101` 且非编译错误），零漏杀**：

| 变异 | 注入内容 | 杀死它的测试（实测红） |
|---|---|---|
| M-GEN-UNCHECKED-debug | helper 改 `g.generation + 1` | `z_gen_2_real_abort_subprocess`（子进程 panic 101 被识别为非 abort） |
| M-GEN-WRAP | helper 改 `wrapping_add(1)` | `z_gen_2_real_abort_subprocess`（子进程未 abort `exit(0)`） |
| M-GEN-SATURATE | helper 改 `saturating_add(1)` | `z_gen_2_real_abort_subprocess`（子进程未 abort `exit(0)`） |
| M-GEN-BYPASS-SITE3 | 站点 3 绕过 helper 直接 `wrapping_add(1)` | `z_gen_2_real_abort_subprocess`（`reclaim` ctx 红） |
| M-GEN-BYPASS-SITE4 | 站点 4 绕过 helper 直接 `wrapping_add(1)` | `z_gen_2_real_abort_subprocess`（`every_rearm` ctx 红） |
| M-WID-FETCH-ADD | 分配改回 `fetch_add(1)` | `z_wid_1`、`z_wid_3` 分别单独红 |
| M-WID-SATURATE-ALLOW-MAX | 闭包改 `saturating_add` 允许发放哨兵 | `z_wid_1`、`z_wid_3` 分别单独红 |
| M-WID-CHECK-AFTER-SPAWN | 先调 OS spawn stub 再判耗尽 | `z_wid_1`（stub 调用计数断言红） |
| M-WID-ROLLBACK-ON-SPAWN-FAIL | OS spawn Err 分支 `fetch_sub(1)` 回滚 ID | `z_wid_2`（ID 空洞与下一 ID 断言红） |

### 本地门禁与既有测试稳定性说明

- `cargo +1.96.0 test -p udf-std-ext --lib`：276/276 全绿；9 个 scheduler/G29 集成测试 target 全绿；debug 与 release 两种 profile 下 7 个新测试全绿（外部语义一致）。
- 新测试 `--test-threads=16` **20 连跑 20/20 全绿**。
- `cargo +1.87.0 test -p udf-std-ext --lib --locked`：276/276 全绿（首轮冷编译并发负载下既有测试 `reclaim_after_external_tick_wakes_parked_driver` 出现一次 2s 墙钟等待超时；非溢出值下 `advance_generation_or_abort` 写入值与原 `+=1` 完全相同，随后该单测 1.87 连跑 15/15 绿、1.87 与 1.96 全量 lib 复跑均 rc=0，判定为既有 2s 超时在负载下的偶发，未修改该无关测试）。
- feature 隔离（CI 同命令 `cargo test --no-default-features [--features ...]`）：`json`/`random`/`log-embed` 组合下 scheduler 测试全绿；宿主本机仅 `g26_paths_guards::max_path_boundary::case_sensitive_directory_breaks_ascii_fold` 因宿主 NTFS 大小写敏感配置失败（main HEAD 同样失败的既有环境问题，CI Linux/Windows/macOS 托管 runner 无此问题）。
- `clippy --all-targets -- -D warnings` 与 `--no-default-features -- -D warnings`：绿；`cargo doc --no-deps`（default / `--no-default-features` / 各 feature 单开）配 `RUSTDOCFLAGS=-D warnings`：绿；`cargo fmt -p udf-std-ext -- --check`：绿；`render_registry.py` 离线校验：PASS。

## 4. P2 backing 驻留实测 manifest 与资源账

实测输出行（`z_waiters_backing_peak_retained_until_scheduler_drop --nocapture`）：

```text
scheduler backing manifest | peak_waiters_len=31 | idle_waiters_len=0 | waiters_capacity=32 | arc_worker_node_size_bytes=8 | worker_peak_spawned=32 | retained_backing_est_bytes=256 (Vec backing 估算，非 allocator RSS) | post_drop_shared_released=true
```

- **口径区分**：`retained_backing_est_bytes = waiters.capacity() × size_of::<Arc<WorkerNode>>()` 只是 **Vec backing 元素槽位估算**（不含 Vec 结构体本身与分配器 chunk 头部开销），**不等于也不替代 allocator RSS**。32 worker 峰值时 `capacity=32`、总估算槽位 256 B（相对 32 个 worker 线程的 OS 栈与 `Thread` 句柄可忽略）。
- **合同确认**：所有 worker 停机后 `waiters.len() == 0`，但 `capacity` 保持历史峰值（32）直至 `Scheduler`/`Shared` drop——符合「不在 Gate CS 内 shrink」既有合同，**不判为泄漏**；drop 后 `Weak<Shared>::upgrade().is_none()` 证明 `GateState` 与 backing 完整释放。
- 本轮**未**加入在线 shrink、未加 worker 硬上限、未改 `prepare_waiter_spare` / LP-3 / `z_cap_5` 释放账 / `S_exact`。若未来需在线回收，另起 quiescent backing replacement 独立评审。

## 5. 相邻计数器「是否身份/协议权威」清点（§6 要求；除两处 P1 外一律不改代码）

| 计数器/算术（位置为当前工作树 `scheduler.rs` 行号） | 分类 | 是否被生产控制流读取 | 回绕/饱和后果与结论 |
|---|---|---|---|
| `GateState::generation`（helper `:1959`） | **协议权威纪元**（H3 `g.generation == g0` 相等比较） | 是（H3 握手裁决） | **已修**：`checked_add(1)` + `abort()` fail-stop，禁 wrap/saturate |
| `WorkerId` / `next_worker_id`（`:1941`） | **协议权威身份**（self-exclusion、backup、slot 校验、TLS） | 是（唤醒路由与身份判定） | **已修**：`fetch_update` 预留 + `u32::MAX` 哨兵永不发放 + 提前 `Err(Other)` |
| `cancel_epoch`（AtomicU64）/ `scanned_epoch`（u64，`:1343`） | 生命周期/取消账本（非身份） | 是（决定是否扫描清扫） | 用 `wrapping_sub` 模差：上次扫描发布以来落地取消数 `< 2^64` 时模差精确等于真实新增取消数（物理上即便 10^9 次取消/秒不间断也需约 584 年才达 `2^64`，而任何一次扫描都会把 `scanned_epoch` 推进到快照）。并发交错只会多扫（fail-safe），不会漏扫——既有代码注释 `:1338` 已写明。保持不动 |
| `panics`（`panic_count()` 读 `:1412`）、`worker_passes`（`:1417`）、`rejected`（`rejected_registrations()` `:1038`） | 诊断/观测计数器 | **否**（`load` 仅出现在各自公开 getter 内；scheduler 内全部 getter 调用点都在 `#[cfg(test)]` 测试区 `:2888+`） | `u64` 回绕在物理生命周期不可达；只影响观测读数不影响唤醒/清扫/准入决策。允许自然 wrap 语义（不改饱和逻辑） |
| `live: AtomicUsize`（准入读 `:1071`，退役赢家 `fetch_sub` `:802`，注册 `fetch_add`） | 容量账本（非身份） | 是（`cap > 0 && live >= cap` 有界准入） | 注册与退役在 State 锁/CAS 赢家配对，退役「恰好一次」释放 ⇒ 不会下溢或超 `cap` 膨胀；`usize` 溢出受物理内存/准入上限约束。保持不动 |
| `HeapState::next_seq`（`:1078`） | 同 deadline 排序 tie-break 序号 | 是（`Entry::cmp` `.then(self.seq.cmp(&other.seq))`） | `u64` 回绕物理不可达；即便假设回绕也只影响相同 deadline 的堆内先后，不改变 G29-D1（多线程执行本就无 FIFO 保证）的安全合同。保持不动 |
| `waiters` 容量算术（`checked_add(1)` `:2435`/`:2559` 一带；`snap_cap.saturating_mul(2)` `:2487`） | 容量/长度算术 | 是（LP-3 / 阶段 B 扩容准备） | `len + 1` 两处均 `checked_add`，溢出分支先 `drop(g)` 释放 Gate 再调 `panic_waiter_reserve_failed()`（锁外静态字面量 panic → L3）；`saturating_mul(2)` 仅作为非权威扩容目标 hint（candidate 真实容量仍需满足 `needed` 门槛、经 `try_reserve_exact` 在锁外分配，失败走锁外 panic）。本轮按范围约束不改 RCC 相关候选容量策略 |
| `rearm_deadline` / `fire` 过载检测 `Instant` 算术 | 时间算术 | 是 | 保留 `Instant::checked_add` 与既有超载退化固定延迟策略，未改普通加法 |

## 6. 常态路径性能与内存前后对比（仅证无回退，不宣称性能提升）

工具链 `cargo +1.96.0` release；未改任何 bench target 定义，跑既有 `std_ext` bench 的 `scheduler` 组 + 外部独立微基准 `spawn_micro`（`verify/2026-12-24-c1c2-bench/`）：

| 指标（criterion mean / 批次中位均值） | 修改前 | 修改后 | after / before 比值 |
|---|---:|---:|---:|
| `register/1000`（µs/batch） | 148.38 | 135.73 | 0.914 |
| `register/10000` | 1398.11 | 1376.85 | 0.985 |
| `register/100000` | 16393.02 | 15384.66 | 0.938 |
| `cancel/1000` | 35.47 | 35.73 | 1.007 |
| `cancel/10000` | 372.72 | 375.17 | 1.007 |
| `cancel/100000` | 4431.85 | 4314.73 | 0.974 |
| `cancel_reclaim/1000` | 127.85 | 126.20 | 0.987 |
| `cancel_reclaim/10000` | 1319.30 | 1350.41 | 1.024 |
| `cancel_reclaim/100000` | 17679.50 | 17377.02 | 0.983 |

- `scheduler bytes` 自报指标逐项不变（baseline `272 B`、100k 档 `peak_pending_control=10.10 MiB`、`after_reclaim=3.05 MiB`）——helper 与 Rustdoc 改动**零内存增量**，`GateState` 与 `WorkerNode` 字段/布局零新增。
- `try_spawn_worker` 常态 spawn 微基准（外部 crate、5 次进程采样各取 20 批次中位，独立 target 目录，临时 HEAD worktree 测前已删）：before 5 样本 `[28189.0, 26613.5, 25411.5, 25869.5, 24747.5]` ns，after 5 样本 `[25981.5, 25692.5, 25658.5, 27765.5, 27837.0]` ns，样本中位之比 **1.0043**（区间重叠，在 OS 线程创建噪声内）。
- 结论：`checked_add`（原 Gate CS 内一次非溢出整数比较）与 `fetch_update`（正常路径一次 CAS 循环同 `fetch_add` 等价原子 RMW）均**无可测常态回归**；不宣称任何性能提升。
