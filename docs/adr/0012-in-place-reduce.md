# ADR 0012：opt-in 原地 reduce（`FragmentMut` / `combine_mut` / `transactional_reduce`）

- 状态：**已采纳（2026-11-30，opt-in 增量路径）**——旧 `combine` / `combine_into` / `Fragment` / `FragmentInto` 语义与性能零改动。
- 决策人：用户（「生产化，纯增量 API，不动旧宏/旧 trait」裁定）
- 关联：
  - #238 §1（形态裁定：根边界 clone 一次 + `get_mut` 原地改，不做 patch/差量协议）、§3（真实使用方 State 样本仍缺）
  - #235 二段（融合写入 `FragmentInto`，ADR 0011 §2.2 的时间预算面）
  - ADR 0011（效果预算：溢出 ⇒ 整段原子拒绝）、ADR 0009（组合产物作根的类型约束）
  - 证据（本地留存，`verify/` 不入库）：`verify/2026-11-30-h1-land/`（pilot 原始日志 + 表 + 门禁日志）、`verify/2026-11-30-h1/REPORT.md`（原型报告）

---

## 1. 背景

旧组合契约是 `Fragment::reduce(&S) -> S`（`combine` / `combine_into` 同形）：每层必须返回新状态，于是**每层一次整份 `state.clone()`**，miss 再乘宽度。State 越大、链越深，框架层 clone 越主导。

#238 的 135 格可归因基线（`verify/2026-11-30-grid/RUN/summary.csv`）：融合写入（fused）在 s8/First 无回退（中位 0.52–0.77），但 64 KiB payload + Last（miss 密集）回退 5–16×——miss 面的 clone 是结构性开销，调参解决不了。

## 2. 决策

1. 新增 `skeleton_infra::compose_mut`（`compose` feature 门，纯增量）：
   - `FragmentMut`（状态出参 `&mut Self::State`，`State: Send` 即可，**不要求 `Clone`**）；
   - `transactional_reduce`（整拍唯一一次 `committed.clone()` 作工作副本）；
   - `combine_mut` + `CombineMut`（五参：`get_mut`/`wrap`/`unwrap`/`child`/`lift`，**无 `set`**）；
   - `BufferedMut`（旧 `Reducer` → 原地子件的适配器）。
2. **旧宏/旧 trait 不动**：`combine!` / `combine_into!` / `Fragment` / `FragmentInto` 一字不改；原地路径是 opt-in。
3. **不提供 `combine_mut!` 宏**：函数形态已够（切片表达式 `children[i]` 本就走函数形态，见夹具注释）；宏是额外维护面，等有重复调用方再加。
4. **d=1 / 单层不迁移**：实测回退（§4），判定口径 = 单层走旧路径。文档与采集器都标注这条。
5. **store 契约不变**：根仍是 `Reducer`，事务由根的 `reduce` 调 `transactional_reduce` 驱动。原型报告提出的「store 提供工作副本 API」（`prepare_working` + `reduce_in_place`）**不在此决策内**——它是 store 契约变更，需单独立项（能消 d1 的常量 move 税、抬升 d≥2 收益）。

## 3. 语义边界（契约，写进 rustdoc）

- **每拍一次根快照**：`transactional_reduce` 里 `committed.clone()` 是整拍唯一一次框架层 clone；嵌套层只改工作副本，miss = 什么都不做（旧路径 miss 要 `state.clone()` 再丢弃）。
- **工作副本隔离**：`get_mut: Fn(&mut PS) -> &mut CS` 只借出本层子切片，兄弟切片在类型层面不可达（借用检查器证明）；已提交快照从未被借用为 `&mut`。
- **无部分提交**：panic ⇒ 工作副本随栈展开丢弃、已提交状态不动；效果预算溢出 ⇒ store 按 ADR 0011 全有或全无拒绝整段、不发布副本。
- **只消框架层 clone**：用户 reducer 自己的 `&CS -> CS` 构造照旧（`BufferedMut` 包装时子自己那份 clone 保留）。
- **前置条件未新增**：根快照要求根 `State: Clone`——与旧契约相同。
- **收益不是无条件**：取决于 `size_of::<State>()`、链深与 hit/miss 比例；单层只剩常量税。

## 4. 实测包络（pilot，本机 i9-9900K / Windows 10.0.26200）

口径：`compose_matrix_multidim` 四路径同一夹具，`--no-default-features --features compose,testing` release，10 配对轮 × 25 样本 × 64 拍批次、逐轮轮换起跑序；比值 = 逐轮（每轮各路径 S 样本中位数）之比的中位数，方向无关判据见采集器。下表只取 `reduce_only`（层间机制的直接面）；`dispatch` 见括注。原始日志：`verify/2026-11-30-h1-land/pilot-timing.log`。

| 配置 | target | mut/legacy | fused/legacy |
|---|---|---:|---:|
| d1_w4_o16_f1_s8 | first | 1.139 | 0.491 |
| d1_w4_o16_f1_s8 | last | 1.243 | 1.052 |
| d1_w4_o16_f1_s65536 | first | 1.448 | 1.354 |
| d1_w4_o16_f1_s65536 | last | 1.449 | 2.515 |
| d2_w4_o16_f1_s8 | first | **0.729** | 0.518 |
| d2_w4_o16_f1_s8 | last | **0.814** | 1.681 |
| d2_w4_o16_f1_s65536 | first | **0.828** | 1.132 |
| d2_w4_o16_f1_s65536 | last | **0.818** | 3.131 |
| d4_w4_o16_f1_s8 | first | **0.704** | 0.877 |
| d4_w4_o16_f1_s8 | last | **0.699** | 3.343 |
| d4_w4_o16_f1_s65536 | first | **0.563** | 1.017（噪声内） |
| d4_w4_o16_f1_s65536 | last | **0.726** | 3.659 |

- **d≥2 全部 ≤ 1.05**（实际最差 0.828）：判据成立——「d≥2 用 mut」无时间回退。
- **d1 回退**：+14% ~ +45%（单层没有层间 clone 可省，只剩「克隆→原地改→move 回」的常量税）⇒ d1 走旧路径。
- `dispatch` 端到端（含运行时队列与效果执行）：d≥2 mut/legacy = 0.477 ~ 0.896，d1 = 1.040 ~ 1.249——方向与 reduce_only 一致，绝对值被运行时固定开销稀释。
- **clone / 复制字节**（`clones.log`，结构面）：d1 1/1、d2 6→**5**、d4 112→**85**（= 整树 `Node` 数 `T(d,w)`，与 target 无关）；Last（miss 面）fused 24→**5**、448→**85**。按 `size_of::<Node>` 折算复制字节：d2_s65536 393,360→**327,800**（−16.7%）、d4_w4_s65536 7,342,720→**5,572,600**（−24.1%）；工作副本尺寸 = 1 份根状态。
- **fan-out（f0/f1/f3）对 clone/字节零影响**（状态路径与效果路径解耦）。

机读表：`verify/2026-11-30-h1-land/pilot-table.md`。

## 5. 后果

- 采用方按需迁移：分片 `set` → `get_mut`，根 `reduce` 改调 `transactional_reduce`；旧 reducer 经 `BufferedMut` 混用。
- 新增公开面 = 1 trait + 3 函数/结构（`transactional_reduce`/`combine_mut`/`CombineMut`/`BufferedMut`），且被 `compose` feature 门覆盖——不开 `compose` 的采用方零增量。
- **反例已固化在文档与采集器**：单层迁移是回退；`README`/`reference.md` 明确写「d=1 保持旧路径」。
- 收益上限受「框架层 clone 占总耗时比例」限制：用户 reducer 自己那份 clone 不受影响。
- 本机 Windows 数字；性能数据不进 CI 正确性闸（`perf.yml` 只 schedule/dispatch，见既有约定）。

## 6. 备选与重开条件

- **B. 不采纳**（维持现状，仅文档化）：合理之处——真实使用方 State 样本仍缺（#238 §3），收益集中在 d≥2 或 miss 密集路由；若使用方 State 都很小且链浅，新增 API 面的价值有限。
- **store 工作副本 API**（`prepare_working` + `reduce_in_place`）：能消 d1 常量税并把 d≥2 收益再抬一档，但改 store 契约（发布槽语义、取消/panic 清理由 store 承担） ⇒ 单独立项，不在本 ADR。
- **patch / 差量协议**：被 #238 §1 否决（语义风险与复杂度不值）。
- **重开条件**：若出现「d≥2 + 明确 clone 主导」的反向实测（即 mut/legacy > 1.05 的稳定复现），本决策失效、路径回退为纯文档记录。

## 7. 全格复核与修订（RUN2，2026-11-30；#238 收口）

- 数据与判据：`verify/2026-11-30-grid/RUN2/summary.csv`（135 格 × 2 target × 2 层 × 4 路径 + s=64 KiB 子集 24 格），比值 = 同轮配对中位比（X/legacy）；「回退」= 中位比 > 1.05（A 档另要求同号轮 ≥ 8/10）。
- **包络修订**：§4 的 pilot 只覆盖 w=4；全格下「d≥2 且 f≥1」里 **w≥16 且 target=Last 回退**（s=8：5/40 格，最高 1.19×）⇒ 推荐包络收窄为「d≥2 且 f≥1 且非（w≥16 且 target=Last）」，收窄后 254 组配对 0 回退（0.343–1.003）。clone 数与 target 无关（§4），该回退不是 clone 主导 ⇒ 不触发 §6 的重开条件。
- **包络外幅度**（中位比最高）：d=1 为 2.54×（s=8）/ 1.54×（s=64 KiB）——§4 的「+14%～+45%」只代表 w=4 的 pilot 形状；f=0 为 2.54×；w≥16 且 Last 为 1.19×；compat（迁移期 API，无包络）为 1.25×。
- **默认路径**：fused 在 s=8 的 540 组配对 0 回退（最大 1.031）；s=64 KiB 子集 96 格仅 1 格 1.163（`d4_w4_o1024_f1` / First / dispatch，属 mut 包络，未达 A 档），其余 95 格 ≤ 1.05（First/reduce_only 全段 0.788–1.022）⇒ 包络外默认 fused。
- **H3 惰性迭代器（`no_more_items`）——NO-GO**（2026-11-30，#238 评论 7275992530；按「不显著则 ADR 记不值得」的口径补记于 2026-12-07）：判定时的 o 扫描在 F4 修复前的夹具（`4b0d700c5`）上测得，「First 残差」的绝对值后来被 #243 归因于夹具伪拷贝；修复后（RUN2）s=64 KiB / First / reduce_only 的 fused 中位比 0.788–1.022（0 格 > 1.05）——H3 针对的残差在 reduce_only 层不复存在；fused 每效果边际 ≈5 ns 且与 State 尺寸、链深无关，H3 可动的面只有「单次 `EffectBuf::push` 写入」，可省收益 ≈0。重开条件：reduce_only 层实测出现随 o 增长的显著逐效果成本。
