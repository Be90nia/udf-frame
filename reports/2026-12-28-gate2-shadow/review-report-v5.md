# PR #365 Gate 2 增量复审报告（V5 热路径简化，06abffa → d710006）

- 审查人：EldestBeaver（独立静态复审，全程未运行 cargo/rustc/测试二进制）
- 范围：V5 prereg 5 项简化增量（joint_pops 删除 / 16-pop 摊销 / arrivals 标量 / win_due_at / 测试放宽）+ 四项重点核查
- 方法：逐行读 06abffa..d710006 全部差异（q_obs.rs 14 hunk、core.rs 2 hunk、tests 3 hunk、tiered_basin.rs 文档），复用上轮 pending_total 5 变更点审计结论重推守恒恒等式，推演摊销闭合的时长分布与标签偏移

## Critical

无。

## Important

无。

## 重点核查项裁决

### 1. 账本守恒：16-pop 摊销下仍严格成立 ✅

逐行核实（未信注释）：
- 热钩子 `q_obs_note_pop_locked`（q_obs.rs:421-437）：`win_pops += 1` **无条件先执行**，之后才在第 16 的倍数笔做 `win_due_at <= now || close_state != Open` 检查并调 `q_obs_check_window_locked` → **触发闭窗的那笔 pop 必在闭合窗内**；`pending_total` 扣减（core.rs:574）更早于钩子 → `backlog_end`（q_obs.rs:504 读取）与 `pops` 同窗配对，恒等式 `backlog_start + arrivals == backlog_end + pops` 精确成立，与 06abffa 相同论证（pending_total 全 crate 仍恰 5 个变更点，本增量零新增变更点）。
- 闭窗处新窗 `backlog_start = backlog_now`（q_obs.rs:549）与旧窗 `backlog_end` 取**同一函数入口处单次读取**（:499）→ 边界两侧同点取值，无隙。
- **摊销引入的新语义**：到期后至下一 16 倍数笔检查之间（≤15 pop）窗口继续敞开，期间的 pop 仍计入旧窗——所有事件按发生时点唯一归属，闭合时点后移不破坏恒等式（闭合只是把「至今」切片入账）。
- **close_flush 短窗清零**：`q_obs_close_window_locked` 统一清零 `win_pops / pops_since_win_check / win_joint_arrivals / win_arrivals_sum / win_claim_empty`（q_obs.rs:546-551），`pops_since_win_check` 无论非零与否均归零 ✅；close-flush 后死窗内继续 pop：热钩子 16 倍检查命中 `close_state != Open` → `check_window_locked` 被 `closing && close_flushed` 短路（:474-476）→ 无重复闭合、无空转 ✅。
- 溢出纪律：`win_pops`/`win_joint_arrivals[idx]`/`win_arrivals_sum` 改普通 `+=`（去 saturating）——单窗 ≤10s 内 2^64 次 pop/入桶物理不可达，注释明示上界论证；debug 溢出会 panic 而非静默回绕，可接受。

### 2. `win_arrivals_sum` 与 `joint_arrivals` 一致性：逐点 1:1 配对 ✅

- 变更点恰好三处且双双同步：单提交（core.rs:1666-1668，`joint[idx] += 1; sum += 1`）、批次挂钩（q_obs.rs:455-459，`joint[idx] += n_c; sum += n_c`，cnt 即全部成功入桶）、闭窗清零（q_obs.rs:547-549，两者同清）。无第四处写点（grep 穷尽）⇒ `win_arrivals_sum == Σ win_joint_arrivals` 任意时刻成立。
- **消费方分工**：分类器 drift 用 `cur.joint_arrivals`（512 向量，规则 6），`min_arrivals` 门与规则 7 用 `cur.arrivals`（= 标量）——两值恒等 ⇒ 无微妙偏差；闭窗 `arrivals = q.win_arrivals_sum` 直读（q_obs.rs:516），零 512 扫描，与向量之和一致 ✅。

### 3. 摊销闭合滞后边界 ✅（一处标签偏移见 Minor v-1）

- `pops_since_win_check` 在每次闭窗统一清零（含 claim-None 路径闭窗——同一 `q_obs_close_window_locked`）✅。
- claim-None 冷分支逐次调 `q_obs_check_window_locked`，`due = closing || now >= q.win_due_at`（q_obs.rs:479-480，整数比较）→ 空闲期**准点闭合**，与 pop 摊销互不冲突（pop 摊销只影响「有 pop 供给」的窗）。
- `q_obs_window_rem` 改 `win_due_at.checked_duration_since(now).unwrap_or(ZERO).max(1ns)`（q_obs.rs:494-497）：claim-None 分支先 check 后取 rem，走到 rem 时必 `now < win_due_at` ⇒ rem ≥ 1ns，无零超时空转；`Instant + window` 溢出防御（`unwrap_or(now)`）遥不可及。
- 高吞吐饱和流：第 16 倍笔命中到期 → `duration_ns ∈ [window, window + 15·pop间gap)`，gap 为 µs 级 ⇒ 远小于 2×window → `BacklogSaturated` 不受影响；新断言 `duration_ns ≥ 5ms && < 10ms`（tests/q_shadow.rs:350-359）把摊销闭合语义钉死且方向安全（仅作用于已判饱和窗，饱和窗整体消失会由 feed 谓词超时红兜底）。

### 4. 隔离与尺寸 ✅

- 零 `q_limit` 写点（闭窗仍只读 `s.sticky.q_limit`）；零 `s.adp`/`ledger` 触碰（diff 无任何 adp 引用）；WorkerExitGuard M-2 兜底未动。
- `joint_pops` 字段与 `win_joint_pops` 热路径写全链路删净（快照 15 字段、QObsState、闭窗、base_snap 测试），无残留死代码；`size_of::<QWindowSnapshot>()` 实测 4184B（4096 + 标量组）在 4100..=4300 闸内，ring 512 ≈ 2.1MB / 1024 ≈ 4.2MB 预算测试与模块 rustdoc、`q_shadow_snapshots` doc（≈4.2KB/槽）三处口径一致 ✅。
- V5 第 5 项：`changed.arrivals >= 200` / joint sum `>= 200` 放宽到位（上轮 m-1 核销），mix 比例断言保持严格；tests 文件头改 Rev.3（上轮 m-3 核销）；tiered_basin.rs 模块 doc 版本号同步 Rev.3。

## Minor

### v-1 慢流连续 pop 场景的窗口闭合滞后可致标签偏移 Insufficient → Coalesced（无守恒/分类正确性影响）

- 位置：`skeleton-infra/src/tiered_basin/q_obs.rs:421-437`（16-pop 摊销检查）
- 场景：持续 pop 但 pop 间距 > window/15（5ms 窗即 gap > ~333µs，如单任务 700µs 且队列恒非空、无空闲）时，到期窗要等到下一个 16 倍数笔才闭合，`duration_ns` 可越过 2×window → 判 `Coalesced`。旧实现逐 pop 检查会以 ≈window 时长闭合、判 Insufficient（pops<min_pops）或 SupplyLimited。受影响类仅「稀疏连续流」窗（每检查周期 pops ≤ 16）；饱和流（gap 微小）与纯空闲流（claim-None 准点闭合）两类主观测标签均不受影响，且 Coalesced 对「跨窗拉长的失真样本」语义上更诚实——被排除出合格窗恰是期望行为。守恒恒等式不受闭合时点影响（见核查 1）。
- 最小修改：模块 rustdoc「热路径纪律」段补一句「16-pop 摊销闭合滞后 ≤15 pop；慢流（pop 间距 > window/15）窗可能以 ≥2×window 闭合判 Coalesced」即可，行为无需改（V5 prereg 已允许摊销机制）。

## 复核确认项（无 finding）

- 热钩子 `#[inline]` 后 pop 路径仅两个标量自增 + 每 16 次一次整数比较；零读钟（`now` 复用 pop 已读值且仅 16 倍笔使用）、零 Duration/u128 运算、零数组写 ✅。
- lib 守恒测试在摊销语义下重推仍然成立：11 pop < 16 → 运行期无摊销闭窗，唯一快照为 close-flush 窗（pops=11、arrivals=11、t0c0=6/t1c1=5），Σ 守恒断言全部保持 ✅。
- 小环形容量测试（空闲闭窗路径）不受摊销影响 ✅；双影/退出守卫/close-flush 幂等语义未动 ✅。
- 上轮 m-1（批界合并放宽）与 m-3（头注版本）在本增量内核销 ✅；m-2（基线饱和理论角）状态不变，仍为理论不可达。

## VERDICT: PASS

V5 prereg 5 项简化全部按契约落地且不改分类判据/阈值；守恒恒等式在摊销语义下经逐行重推仍严格成立；`win_arrivals_sum` 与 `joint_arrivals` 三写点 1:1 配对无分歧；摊销闭合的滞后边界有真实测试钉死（饱和窗 duration ∈ [window, 2×window)）。唯一 Minor v-1 为慢流场景的良性标签偏移，建议补一行文档即可。
