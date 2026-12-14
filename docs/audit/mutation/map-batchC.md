# Batch C 执行结果（2026-12-14 补记）

**runner v2.0.0 --direct 全量跑：28/28 killed，0 survived，exit=0**（base=57dac894c0，logs=verify/mutation-work/logs/，results=verify/mutation-work/results.json）。19 只新登记全部确定性 killed（杀手=HEAD 既有测试，零补测依赖）；9 只 wave2 回归一致。Test 维「变异覆盖已执行」证据闭环，数值升分归批次 H 终审统一评审。

---

# Batch C 变异 target map（G32/G34/G37/G47/G48/G53）— #266/#267 前置登记

> 性质：**只读登记**（pre-registration），对应 seven-dim-gap-index 批次 C 行（Test 10 共因①）。
> 行号锚定 **HEAD `2e6b0042`（2026-12-14）**；实施时把各 entry 逐条拷入 `mutants.json`
> （runner v1.0.0 语义：`old` 锚必须在源文件**恰命中一次**，红/绿两相）。
> 每组建义 **2–4 只代表性变异，非穷举**；总数 **19 ≤ 24**。
> `direct` 字段 = 单变异红相复现的直接 cargo 调用（绕过 runner 包装；绿相 = 同命令去变异复跑）。
> 已核对的杀手测试均为 HEAD 既有测试（本登记零补测依赖）。

## 组配置（`mutants.json` `groups` 追加/扩展形状）

| 组 key | package | features | args（现有组只列**扩展**） | timeout |
|---|---|---|---|---|
| `runtime`（G32） | udf-skeleton-infra | `runtime` | `--test causal_budget --test dispatch_outcome --test drain_handoff` | 900s |
| `fx`（G34） | udf-skeleton-infra | `tokio` | **追加** `--test fx_resource_axes`（现组 4 个 fx_* 文件不动） | 900s |
| `journal`（G37） | udf-skeleton-infra | `journal` | 无扩展（现组 `--lib --test journal_recovery --test journal_hardening` 恰好覆盖） | 900s |
| `pool`（G47） | udf-skeleton-infra | `pool` | `--test thread_pool --test pool_reject_shutdown` | 900s |
| `objpool`（G48） | udf-skeleton-infra | `pool` | `--test object_pool` | 900s |
| `shutdown`（G53） | udf-skeleton-infra | （空） | `--lib --test shutdown --test shutdown_watchdog_bound` | 900s |

face 依据：`lib.rs` 门控（runtime/tokio/journal/pool 各归其 feature；shutdown 零 feature）；
`default = ["runtime","pool"]`（Cargo.toml:27），runner 惯例为**加法式** `--features`，镜像 wave2 矩阵。

## G32 排除面（派单硬约束）

**池预算面变异只落在纯记账/比较/预留逻辑上，避开 host 计时层**：`runtime.rs:544/547`
（`Instant::now()` 截止助手，唯一时钟读数点）不列靶点、禁变异——时钟语义变异会把
「预算缺陷」混淆成「计时缺陷」，且宿主时钟不可注入。下述 3 只靶点全部与时钟无关。

## 逐变异登记

### G32 同步运行时核心（3 只，runtime.rs）

```json
{
  "id": "M-runtime-01",
  "group": "runtime",
  "file": "skeleton-infra/src/runtime.rs",
  "symbol": "forward_effects::Effect::Emit 臂（回灌因果预留闸）",
  "line": 3991,
  "description": "回灌后代预算预留恒通过：撞预算的后代不再停放，全部涌入主队列（issue#105/#144 per-root 上界被击穿）",
  "mutation_type": "reserve-bypass（判定恒假）",
  "old": "                // 不计数。\n                if !parent.try_add_descendant(budget) {",
  "new": "                // 不计数。\n                if false {",
  "anchor_check": "`if !parent.try_add_descendant(budget) {` 全文件 2 处（1352 外部准入同款 / 3991 回灌转发）；加 3990 前置注释行（16 空格缩进，1350 处为不同文案 `不计数——停放/…`）后恰 1 处",
  "expected": "killed",
  "killers": [
    "causal_budget::per_root_budget_parks_excess_and_reports_deferred",
    "causal_budget::per_root_budget_counts_every_level_of_the_tree"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features runtime --test causal_budget per_root_budget_parks_excess_and_reports_deferred"
}
```

```json
{
  "id": "M-runtime-02",
  "group": "runtime",
  "file": "skeleton-infra/src/runtime.rs",
  "symbol": "回灌深度预算止步块（feedback_exceeded 留痕）",
  "line": 3545,
  "description": "预算止步计数冻结：停放与续接照常，但 `feedback_budget_exceeded()` 恒 0（病理终点不可见，fail-visible 断）",
  "mutation_type": "counter-freeze（fetch_add 1→0）",
  "old": "            inner.feedback_exceeded.fetch_add(1, Ordering::SeqCst);",
  "new": "            inner.feedback_exceeded.fetch_add(0, Ordering::SeqCst);",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "dispatch_outcome::deferred_is_not_reported_as_completed",
    "close_report_contract::deferred_actions_are_a_separate_population_from_pending_effects"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features runtime --test dispatch_outcome deferred_is_not_reported_as_completed",
  "note": "次杀手 close_report_contract 需 runtime+tokio 双 feature 面；组 face 用 runtime 时只跑主杀手"
}
```

```json
{
  "id": "M-runtime-03",
  "group": "runtime",
  "file": "skeleton-infra/src/runtime.rs",
  "symbol": "per-drain 租约让出点（ADR-0011 §2.4）",
  "line": 3490,
  "description": "让出等值点后移一条：恰到界（work==budget）不交租约，多吞一条再让（FIFO 顺序不破坏，让出节奏漂移）",
  "mutation_type": "comparison-flip（>=→>）",
  "old": "                if budget > 0 && work >= budget && !queue.is_empty() {",
  "new": "                if budget > 0 && work > budget && !queue.is_empty() {",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "causal_budget::yield_on_plain_thread_without_tokio_runtime",
    "drain_handoff::sender_silent_state_returns_at_completion_under_yields"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features runtime --test causal_budget yield_on_plain_thread_without_tokio_runtime",
  "note": "killer 依赖奇数深度不对称：W=3 断言恰 3 次让出（翻转后 2 次）、W=2/7 条断言恰 3 次（翻转后 2 次）；`drain_budget_yields_and_continues_in_fifo_order`（W=4/10 子代，偶对称）对该翻转**盲**，勿选为主杀手"
}
```

### G34 异步效果作用域（3 只，fx.rs；与既有 M-fx-01..03 不重叠——本批全落准入轴）

```json
{
  "id": "M-fx-04",
  "group": "fx",
  "file": "skeleton-infra/src/fx.rs",
  "symbol": "FxScope::reserve_slot（tracked 轴上界）",
  "line": 1075,
  "description": "保留轴等值翻转：tracked==max 时不再拒发，超收 1 条（typed TrackedFull 契约在等值点失守）",
  "mutation_type": "comparison-flip（>=→>）",
  "old": "        if caps.tracked >= max_tracked {",
  "new": "        if caps.tracked > max_tracked {",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "fx_resource_axes::never_reaped_entries_are_observable_and_tracked_bound_rejects"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features tokio --test fx_resource_axes never_reaped_entries_are_observable_and_tracked_bound_rejects"
}
```

```json
{
  "id": "M-fx-05",
  "group": "fx",
  "file": "skeleton-infra/src/fx.rs",
  "symbol": "FxScope::reserve_slot（pending 轴上界）",
  "line": 1087,
  "description": "等待轴等值翻转：waiting==max_pending 时不再拒发，多收 1 条等待档（typed PendingFull 契约在等值点失守）",
  "mutation_type": "comparison-flip（>=→>）",
  "old": "                    if caps.waiting >= max_pending {",
  "new": "                    if caps.waiting > max_pending {",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "fx_resource_axes::pending_overflow_is_typed_rejection"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features tokio --test fx_resource_axes pending_overflow_is_typed_rejection"
}
```

```json
{
  "id": "M-fx-06",
  "group": "fx",
  "file": "skeleton-infra/src/fx.rs",
  "symbol": "SlotGuard::promote（等待档→持有档迁移）",
  "line": 600,
  "description": "迁移漏 waiting 回卷：拿到许可后 `active` 照加但 `waiting` 不减（账本双计数失配，终态 waiting 永不归零）",
  "mutation_type": "DRY-pair-drop（回卷腿剥除）",
  "old": "        caps.waiting -= 1;\n        caps.active += 1;\n        self.holds_slot = true;",
  "new": "        caps.active += 1;\n        self.holds_slot = true;",
  "anchor_check": "`caps.waiting -= 1;` 另一处（629 `SlotGuard::drop` else 臂）无 `active += 1` + `holds_slot` 后缀 → 3 行组合恰 1 处",
  "expected": "killed",
  "killers": [
    "fx_resource_axes::pending_overflow_is_typed_rejection"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features tokio --test fx_resource_axes pending_overflow_is_typed_rejection",
  "note": "同测尾部 `assert_eq!(scope.counts().waiting, 0)`（release 后）确定性红"
}
```

### G37 JSONL 账本（4 只，journal.rs；与既有 M-journal-01..03 不重叠——本批全落写入/格式面）

```json
{
  "id": "M-journal-04",
  "group": "journal",
  "file": "skeleton-infra/src/journal.rs",
  "symbol": "tagged_line（BoundedSink 帧开销预留）",
  "line": 946,
  "description": "记录上限松 9 字节：帧开销（`{\"t\":\"a\",` + `}` + `\\n`）不再从 cap 预扣，超限行落盘（16 MiB 上界含换行的契约失守）",
  "mutation_type": "bound-loosen（预留剥除）",
  "old": "        cap: limit.saturating_sub(prefix.len() + 1),",
  "new": "        cap: limit,",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "journal_hardening::record_limit_boundary_write_and_read",
    "journal_recovery::jr246_limit_arithmetic_boundaries"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features journal --test journal_hardening record_limit_boundary_write_and_read"
}
```

```json
{
  "id": "M-journal-05",
  "group": "journal",
  "file": "skeleton-infra/src/journal.rs",
  "symbol": "tagged_line（顶层保留键 \"t\" 探测）",
  "line": 967,
  "description": "保留键探测反转：携带顶层 \"t\" 的载荷被放行 → 平铺成重复键 → serde_json 后键覆盖 → replay 把该行当未知 tag 静默跳过（真相源丢史）",
  "mutation_type": "comparison-flip（is_some→is_none）",
  "old": "    if probe.get(\"t\").is_some() {",
  "new": "    if probe.get(\"t\").is_none() {",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "journal::tests::reserved_top_level_t_key_rejected_fail_closed"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features journal --lib reserved_top_level_t_key_rejected_fail_closed",
  "note": "杀手为 lib 单元测试（journal.rs:1739）；组 args 已含 --lib"
}
```

```json
{
  "id": "M-journal-06",
  "group": "journal",
  "file": "skeleton-infra/src/journal.rs",
  "symbol": "append_action（毒锁拒绝闸）",
  "line": 994,
  "description": "poison 态放行写入：写失败毒化后 append 不再拒绝，后续记录继续落盘（#106③ fail-closed 契约失守，账本半健康态不可见）",
  "mutation_type": "gate-elision（检查剥除）",
  "old": "        self.reject_if_poisoned()?;\n        // 有界序列化先于任何字节落盘（#217 R2）：超限=Err 且 writer/文件保持不变。\n        let line = tagged_line(\"a\", action, self.max_record_bytes)?;",
  "new": "        // 有界序列化先于任何字节落盘（#217 R2）：超限=Err 且 writer/文件保持不变。\n        let line = tagged_line(\"a\", action, self.max_record_bytes)?;",
  "anchor_check": "`self.reject_if_poisoned()?;` 共 3 处（686 flush / 994 append / 1093 snapshot）；带 #217 注释行 + `tagged_line(\"a\"` 后缀的组合恰 1 处",
  "expected": "killed",
  "killers": [
    "journal::tests::append_write_failure_poisons_writer_until_reopen"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features journal --lib append_write_failure_poisons_writer_until_reopen"
}
```

```json
{
  "id": "M-journal-07",
  "group": "journal",
  "file": "skeleton-infra/src/journal.rs",
  "symbol": "append_action（snapshot_every 自动 flush 闸）",
  "line": 1004,
  "description": "自动 flush 空转：到节拍不再 flush，BufWriter 64 KiB 缓冲滞留——进程崩溃窗内已 append 记录丢失（重开不可见）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "            if self.append_count.is_multiple_of(n) {",
  "new": "            if false {",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "journal::tests::with_snapshot_every_auto_flushes"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features journal --lib with_snapshot_every_auto_flushes",
  "note": "杀手用第二句柄重开断言可见性（journal.rs:1676），不依赖 drop 兜底 flush"
}
```

### G47 线程池（3 只，pool.rs）

```json
{
  "id": "M-pool-01",
  "group": "pool",
  "file": "skeleton-infra/src/pool.rs",
  "symbol": "submit（拒绝计数留痕）",
  "line": 1347,
  "description": "拒绝计数冻结：shutdown/饱和拒发照常退还任务，但 `metrics().rejected` 恒 0（策略触发不可见）",
  "mutation_type": "counter-freeze（+= 1→+= 0）",
  "old": "                g.rejected += 1;",
  "new": "                g.rejected += 0;",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "thread_pool::abort_policy_hands_task_back",
    "thread_pool::execute_after_shutdown_is_rejected"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test thread_pool abort_policy_hands_task_back"
}
```

```json
{
  "id": "M-pool-02",
  "group": "pool",
  "file": "skeleton-infra/src/pool.rs",
  "symbol": "ReservationGuard::rollback（SpawnGate panic 双守卫）",
  "line": 1188,
  "description": "回滚漏 workers 腿：Gate panic 回滚时 reservations 照退但 workers 留幻影（join 等「存活计数归零」的入口不变量被破坏）",
  "mutation_type": "DRY-pair-drop（双守卫腿剥除）",
  "old": "        g.workers = g.workers.saturating_sub(1);\n        g.reservations = g.reservations.saturating_sub(1);",
  "new": "        g.reservations = g.reservations.saturating_sub(1);",
  "anchor_check": "`g.workers = g.workers.saturating_sub(1);` 共 2 处（1188 回滚 / 1769 resize 路径）；`g.reservations = …saturating_sub(1)` 全文件仅 1189 一处 → 2 行组合恰 1 处",
  "expected": "killed",
  "killers": [
    "thread_pool::resize_partial_spawn_failure_keeps_pool_valid"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test thread_pool resize_partial_spawn_failure_keeps_pool_valid",
  "note": "杀手断言 `m.workers == 1 \"计数 = 实际存活 worker（幻影已回滚）\"`（确定性）；镜像变异（漏 reservations 腿）被现测盲区覆盖，登记为已知非目标"
}
```

```json
{
  "id": "M-pool-03",
  "group": "pool",
  "file": "skeleton-infra/src/pool.rs",
  "symbol": "PoolHandle::replace_oldest（DiscardOldest 弃队头分账）",
  "line": 920,
  "description": "已接收任务弃件计数冻结：队头照弃、新任务照入，但 `metrics().discarded` 恒 0（与 rejected 的分账口径失守）",
  "mutation_type": "counter-freeze（+= 1→+= 0）",
  "old": "            g.discarded += 1;",
  "new": "            g.discarded += 0;",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "pool_reject_shutdown::discard_oldest_still_swaps_head_when_queue_is_full_before_shutdown"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test pool_reject_shutdown discard_oldest_still_swaps_head_when_queue_is_full_before_shutdown"
}
```

### G48 对象池（2 只，objpool.rs；按派单指定两类）

```json
{
  "id": "M-objpool-01",
  "group": "objpool",
  "file": "skeleton-infra/src/objpool.rs",
  "symbol": "pop_or_build 路径①②（复用件 reset 验收）",
  "line": 960,
  "description": "复用验收缓存化：OnAcquire 相位取出复用件时跳过 reset 钩子（按「已验收」缓存处理）——脏/异形对象直投下一借出方（池毒化，红线 2）",
  "mutation_type": "acceptance-skip（判定恒假）",
  "old": "            if self.phase == ResetPhase::OnAcquire {",
  "new": "            if false {",
  "anchor_check": "该代码行全文件恰 1 处（另两处 `ResetPhase::OnAcquire` 为 28/921 行 doc 注释反引号引用，文本不同）",
  "expected": "killed",
  "killers": [
    "object_pool::reset_on_acquire_restores_fields_keeps_hot_state",
    "object_pool::zeroing_reset_erases_payload_across_borrows",
    "object_pool::reset_on_acquire_panic_propagates_and_pool_stays_consistent"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test object_pool reset_on_acquire_restores_fields_keeps_hot_state"
}
```

```json
{
  "id": "M-objpool-02",
  "group": "objpool",
  "file": "skeleton-infra/src/objpool.rs",
  "symbol": "pop_idle（借出双计数同临界区配对）",
  "line": 1401,
  "description": "DRY 归并漏配对：借出记账对（borrowed+reused 同一锁内成对）丢 reused 腿——`reused` 读数恒 0，「= idle 槽移出次数」分账契约失守",
  "mutation_type": "DRY-pair-drop（配对腿冻结）",
  "old": "                shard.borrowed += 1;\n                shard.reused += 1;",
  "new": "                shard.borrowed += 1;\n                shard.reused += 0;",
  "anchor_check": "`shard.borrowed += 1;` 共 2 处（1400 pop_idle / 1523 归还路径），但 1523 无 `shard.reused += 1` 相邻行 → 2 行组合恰 1 处",
  "expected": "killed",
  "killers": [
    "object_pool::reset_on_return_restores_fields_keeps_hot_state",
    "object_pool::cross_shard_reuse_is_counted_without_new_construction"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test object_pool cross_shard_reuse_is_counted_without_new_construction"
}
```

### G53 停机编排（4 只，shutdown.rs）

```json
{
  "id": "M-shutdown-01",
  "group": "shutdown",
  "file": "skeleton-infra/src/shutdown.rs",
  "symbol": "register_inner（phase 闸）",
  "line": 474,
  "description": "注册窗闸剥除：停机中/后 register 不再返回 Err(RegisterError::Closed)，组件被静默吞掉（fail-visible 断，组件永不执行）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "        if !matches!(g.phase, Phase::Open) {\n            return Err(RegisterError::Closed);\n        }",
  "new": "        if false {\n            return Err(RegisterError::Closed);\n        }",
  "anchor_check": "`if !matches!(g.phase, Phase::Open) {` 全文件恰 1 处（shutdown() 的 Phase::Open 分支走 `Phase::Open => {}` 不同文本）",
  "expected": "killed",
  "killers": [
    "shutdown::register_after_shutdown_is_rejected",
    "shutdown::register_during_shutdown_is_rejected"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --test shutdown register_after_shutdown_is_rejected"
}
```

```json
{
  "id": "M-shutdown-02",
  "group": "shutdown",
  "file": "skeleton-infra/src/shutdown.rs",
  "symbol": "WatchdogPermit::acquire（容量闸）",
  "line": 161,
  "description": "容量闸等值翻转：live==cap 时再放行一个 watchdog（硬上界被超收 1，with_max_watchdogs 契约在等值点失守）",
  "mutation_type": "comparison-flip（>=→>）",
  "old": "            if g.live >= cap {",
  "new": "            if g.live > cap {",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "shutdown_watchdog_bound::watchdog_cap_rejects_component_when_capacity_exhausted"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --test shutdown_watchdog_bound watchdog_cap_rejects_component_when_capacity_exhausted",
  "note": "杀手三重红：第三组件必须 Failed(watchdog capacity exhausted) / started==2 / live==2"
}
```

```json
{
  "id": "M-shutdown-03",
  "group": "shutdown",
  "file": "skeleton-infra/src/shutdown.rs",
  "symbol": "await_watchdog（Disconnected join-Ok 臂）",
  "line": 335,
  "description": "谎报停机：watchdog 未上报即干净退出的不可达路径改报 Stopped（「禁谎报 Stopped」装甲失效，组件实际未跑停机闭包）",
  "mutation_type": "payload-forgery（Failed→Stopped）",
  "old": "            Ok(()) => OutcomeKind::Failed {\n                reason: \"watchdog 线程未上报即干净退出（不可达路径，如实上报）\".into(),\n            },",
  "new": "            Ok(()) => OutcomeKind::Stopped,",
  "anchor_check": "全文件恰 1 处（该字符串字面量全文唯一）",
  "expected": "killed",
  "killers": [
    "shutdown::tests::await_watchdog_disconnected_join_ok_reports_honest_failure"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --lib await_watchdog_disconnected_join_ok_reports_honest_failure",
  "note": "杀手为 lib 单元测试（四分支钉死，shutdown.rs:688）；组 args 已含 --lib"
}
```

```json
{
  "id": "M-shutdown-04",
  "group": "shutdown",
  "file": "skeleton-infra/src/shutdown.rs",
  "symbol": "shutdown（终态报告提交）",
  "line": 582,
  "description": "报告提交空转：phase→Done 照常但 report 槽恒 None——二次叫/并发叫在 Done 分支 expect panic（共享 canonical 报告契约断裂，确定性红非挂死）",
  "mutation_type": "payload-forgery（Some→None）",
  "old": "        g.report = Some(report.clone());",
  "new": "        g.report = None;",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "shutdown::second_shutdown_returns_first_report",
    "shutdown::concurrent_shutdown_waits_for_first_and_shares_report"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --test shutdown second_shutdown_returns_first_report",
  "note": "首叫返回本地 `report` 不受影响；红相来自 Done 分支 `.expect(\"phase=Done 时首叫报告必已就位…\")`——panic 而非 HANG，900s timeout 内确定性收口"
}
```

## 覆盖说明与边界

- **与 wave2 九变异零重叠**：M-journal-01..03 全落 `open_with_limit` 恢复事务，M-fx-01..03
  全落 DrainOwner 排空序/发布/截止计数；本批 journal 4 只落写入/格式面、fx 3 只落准入轴。
- **每组建义 2–4 只**：G32=3 / G34=3 / G37=4 / G47=3 / G48=2 / G53=4，**合计 19 ≤ 24**。
- **非目标（登记备查）**：① G47 ReservationGuard 漏 reservations 腿的镜像变异——现测面
  无 reservations 直读断言，预计 survivor，留待补测后登记；② G32 深度预算 `>`→`>=`
  等值翻转——现有 EmitSelf 测只断言 `>=1`/`retained:1`，翻转不红，需要「恰 64/65 层」
  边界向量后才可登记；③ runtime.rs:544/547 host 计时层——派单约束禁变异。
- **实施顺序建议**：runner `--dry-run` 复核 19 锚唯一性 → 逐组 `--group` 跑红/绿 →
  结果并入 `results.json`/报告；`fx` 组 args 扩展后 M-fx-01..03 复跑一遍防 face 漂移。
