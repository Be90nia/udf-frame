# Z r5.4.1 增量 1/3：park 返回三源统一（token / timeout / spurious）与 spurious-discharge 覆盖

**票**：#337 · 候选 Z r5.4.1 增量 · 纯设计文档 · **零产品码 / 零 benchmark / #52 与 #109 冻结正文不动 / 不改动 r5.1–r5.4 既有文件**
**裁决锚**：维护者 r5.4 复核裁决 comment `7945988195` §1 + PM 承诺 `7946249296` §1；std 契约出处：`std::thread::park` 官方文档（https://doc.rust-lang.org/std/thread/fn.park.html，其「返回值不保证因 unpark 唤醒、可能无 token 消费而 spurious return」段落同样适用于 `park_timeout` 的非超时返回）。
**现码锚**：`std-ext/src/scheduler.rs` @ `3ef40d9`（只读；本稿零行号改动）。
**规格纪律**：本稿全部测试/mutation/探针均属**规格文本，未实现、未执行 ≠ PASS**；U-ZB2/U-ZB3/U-ZB4/U-ZB5/U-ZB6/U-ZC-1 六项保持 **UNVERIFIED**。
**正典形态**：本轮只交付增量，不覆盖 r5.1–r5.4 正典文件。下文 §5「原文→替换文」替换指令供将来审计 PASS 后合并唯一规范正文时一次性应用；本轮不执行替换。`SP-xx` 为本文件替换条目编号（计数用）。

---

## §1. std 契约事实与三源统一原则

**std 契约事实（直接约束协议状态机）**：
1. `Thread::park()` 允许 **spurious return**——没有任何 `unpark` 调用、没有 token 被消费而返回；同样，token 在 `park` 返回前已存在于线程上也不保证本次返回消费了它（std 只承诺 unpark 的 token 最终可被观察，不承诺一次 park 返回对应一次 token 消费）。
2. `Thread::park_timeout(dur)` 除超时到期外同样允许 spurious return。返回值 `ParkTimeoutResult` 的 `timeout()` 只表示「是否因超时而返回」的 std 提示：**`timeout() == false` 不能区分 token 消费与 spurious**（spurious 同样返回非超时）；`timeout() == true` 时也可能恰好有并发 unpark 把 token 置上。归因结论：**discharged 迁移与协议正确性绝不依赖从返回值反推唤醒原因**。

**三源统一定义（r5.4.1 替换 r5.4 一切「二因/两类返回」表述）**：

| park 返回源 | 是否消费 token | 三相迁移（H5/⑧ 返回点） | 回到 LOOP 与旧臂义务 | 矩阵/测试标签（来源身份由**注入分类**或协议事实标识，不由 OS 返回值反推） |
|---|---|---|---|---|
| **token** | 是（本轮 token 被 park 消费；若另有并发 unpark 再置 token，新 token 另算） | `pending → discharged` | 一律回循环顶 LP-1 重检（P2b④ 或 H1/H2 重臂），**禁复用旧 `d_b`** | 矩阵走 B4 行离场 **T**（token 唤醒）；测试 `wake_source = token` |
| **timeout** | 通常零 token 消费（若并发 unpark 已置 token，sticky 存续兜底后续 park） | `pending → discharged` | 同上，禁复用旧 `d_b` | 矩阵走显式态 **B6**（timeout-discharge）；测试 `wake_source = timeout` |
| **spurious** | **否——spurious 不消费 token，也不算 token 消费**（若返回时本就有未消费 token，该 token 仍 sticky 存续） | `pending → discharged` | 同上，禁复用旧 `d_b`；若未消费 token 仍在，下一次 park 立即早醒一次（多付一次重检，安全向） | 矩阵走扩展覆盖标签 **`SD`（spurious-discharge）**，落格映射 B6 同 `(O, PR)` 格结论（§2）；测试 `wake_source = spurious` |

**三条铁律（对三源一体成立）**：
1. **返回即 discharged**：H5（或 owner ⑧/plain ⑧）`park`/`park_timeout` 返回点醒后第一语句无条件 `phase ← discharged`——**不读 `ParkTimeoutResult` 来决定进不进 discharged**。
2. **旧臂立即作废**：`d_b` 在返回点即失去当前等待臂资格；任何分支不得携带旧 `d_b` 直接重入 H5 或回 ⑧ 再睡（只能经 LP-1 → ④/H2 重新采样 + H3 gen 复核）。
3. **不伪装、不冒领**：测试与协议追踪中，spurious 不标为 timeout（不增加 timeout 计数、不进 B6 标签），不标为 token（不计入 token 消费返回计数）；spurious 只是多一次重检（协议正确性由重检保证），绝不被优化成「假醒忽略、继续睡旧 d_b」——**「假醒忽略继续睡」正是 `M-ZC-h` 要判红的变异**。

---

## §2. 三相映射、spurious-discharge（SD）归属与覆盖格

### 2.1 三相映射到 pending → discharged 的具体点

统一后的单线程推进（消除 §2.1 pending 覆盖 H4 的残句，与一致性修订件 `z-r541-3-consistency-and-index.md` 同边界）：

```text
phase = none
  ──H3 CS 出口（提交成功）──► phase = committed            [区间：H3 CS 出口 → H5 进入点，含 H4 零锁取时/减法；矩阵 B3]
  ──进入 H5 park 调用前────► phase = pending               [区间：H5 进入点 → H5 返回点，纯睡中段；矩阵 B4]
  ──H5 返回（token / timeout / spurious 任一，不区分原因）──► phase = discharged   [返回点醒后第一语句；先于此后的循环顶分派]
  ──循环顶 LP-1 分派消化──► 回 none 语义分支（P2b④ 领取 → 清账+E3 → claim 执行 / 自任或转 plain / 自降）
                            或重新走 H1 →（若仍 backup）回 committed
```
spurious 在三相中的精确点：**进入点** = H5 内 `park`/`park_timeout` 指令返回（无 token 消费、非到期或 std 判非超时）；**迁移点** = 返回后第一语句 `phase ← discharged`；**消化点** = LP-1 循环顶分派（closed/stop 优先 → owner/backup/plain 重检）。

### 2.2 矩阵标签与 SD 覆盖格（B6 继续专指 timeout，不膨胀 B 轴维数）

- **B6 标签不变**：仍专指 timeout 源返回后的 discharged 窗（`B6` 定义文字按 §5 `SP-08` 微调为明确「仅 timeout 源」）。
- **spurious-discharge 归属与覆盖标签 = `SD`**：不新设第 7 个 backup 名册状态，而定义 `SD` 为**矩阵覆盖子窗标签（非独立名册态、非 B 轴新列）**，物理相位 = `phase=discharged`、名册前提与 B6 完全相同（`backup==Some(self)`、owner busy、stop/closed 未触）。
  - **进入边（B4 离场新增）**：`B4(O, PR) ──spurious 返回（离场码 SD）──► SD(O, PR)`（着陆相位为 discharged，PR 取着陆时刻相位、只进不退）。
  - **离场边（SP 消费路径与 B6 同构）**：`SD ──LP-1──► P2b④ / H1-H2 / 执行 / B5 / EXIT`（与 B6 出场集合同一）。
- **覆盖格公式与结论**（扩展覆盖格，标签与含义显式）：
  - **标签**：`SD`（含义：**spurious-discharge 覆盖窗**——backup 因 std spurious return 醒来后处于 discharged 重检、尚未完成下一轮 H1 提交的窗口；它覆盖 B4 各格在 `wake_source=spurious` 离场后的重检段）。
  - **等价映射定理（SD ≡ B6 在协议决策上同格）**：进入 `phase=discharged` 后，协议在 LP-1 → P2b④/H1–H5 中读取的决策输入集 = `{closed_g, w.stop, timer_owner, backup, generation, State 堆快照（含墓碑 SeqCst）, Clock 当前样本}`——**该输入集不含「上次 park 由哪个源返回」**。因此从 `SD(O, PR)` 出发与从 `B6(O, PR)` 出发的合法协议后继、覆盖动作与终态码**逐格相同**（token 源由 B4 行的 T 结局走同一 LP-1 重检路径，也同构）。唯一非决策差异 = 未消费 token 可能仍置位（令下一次 park 提前返回一次），属早醒安全向且不改变任何一格的终态码或覆盖义务。
  - 故落格规则：`Cover(O, B4, PR)[离场 = SD] ⇒ Cover(B6, O, PR)`（B6 行的 O1/O2/O4 不可达列、O3 行 PR0/PR1/PR2/3 结论与结论模板原样适用）。
- **B4 离场集合（替换 r5.4 只讲 timeout/token 的写法）**：
  `B4` 正常/非 EXIT 离场原因全集 = **`{token (T), timeout (TO → B6), spurious (SD → 同 B6 格), 复核/身份承接 (R/C), stop (S), close (X)}`**。其中 R/C 在 B4 睡中段通常经由 unpark 转为 T 或被 H1/H3 前置拦截，列出为身份/名册衔接完备性，不改变主三源互斥分类：按 **park 返回事件**分类时恰三源 `{token, timeout, spurious}`；按**矩阵状态离场码**分类时 T/TO/SD 三源码分别进 B4-T 重检、B6、SD（后两者结论同格），S/X 进关闸承接。

### 2.3 测试探针账修正（顺带修正 r5.4 一处账面恒等式不严）

r5.4 3/4 §3.4 原写「`discharge_count`（timeout 返回计数，与 `unpark_count` 分账——两者之和 = park 返回总数，账面自检）」。该恒等式在 sticky token 语义下**即使无 spurious 也不成立**（两次 unpark 在睡者未消费时可合并为一个 token，或 unpark 打在 RUNNING 线程只留 token 不对应一次 park 返回 ⇒ `unpark_count` 是发侧调用数而非 token 消费数；加入 spurious 后更明显）。

r5.4.1 替换探针账（全部 `#[cfg(test)]` 零生产字段）：
- 在**测试 H5 返回包装点**按**测试分类标签**计三账：`tok_ret_cnt`（本测试场景标记的 token 源返回次数）、`timeout_ret_cnt`（timeout 源返回，取代原 `discharge_count` 别名）、`sp_ret_cnt`（经 spurious 注入分支返回次数）；
- 另设 `h5_return_total`（每次 H5 返回无条件 +1）；
- **自检恒等式改为**：`h5_return_total == tok_ret_cnt + timeout_ret_cnt + sp_ret_cnt`（按返回事件三源互斥分类计数，不用发侧 `unpark_count` 参与恒等式）；`unpark_count` 仅作发侧唤醒强度独立指标保留。
- 在 `spurious` 注入返回时**显式断言 token 消费计数不变**：`tok_consume_cnt_after == tok_consume_cnt_before`（测试 H5 封装内的 token 消费观测仅测试面统计，或等价断言 `sp_ret_cnt` 增量恰 1 而 `tok_ret_cnt` 增量 0）⇒ 从探针上钉死「spurious 不算 token 消费」。

---

## §3. T-ZB6 扩为三值 `wake_source` 与可注入 spurious 接缝

### 3.1 参数维与格账（规格，未执行）

- `wake_source ∈ {token, timeout, spurious}`（三值互斥，由测试注入模式确定）。
- **T-ZB6 总格账 = 84 格**：既有 token 源 36 格（e0–e5 × 6 操作）+ timeout 源 24 格（τ0×6 + e0/e1/e2×6）+ **spurious 源新增 24 格**（`τ0_sp` × 6 操作 = 6 格 + e0/e1/e2 三边 × 6 操作在 `wake_source=spurious` 下重跑 = 18 格）。36+24+24 = **84**。
  - `τ0_sp` = spurious 注入分支返回点停靠边（与 timeout 源的 τ0 停靠边在控制流上同为「H5 返回点醒后第一语句后、LP-1 之前」，测试停靠点共用物理位置、按 `wake_source` 区分进入方式；参数化格账分列计数）。
  - e3/e4 对 `spurious` **不扩**，理由与 timeout 同理并写明：spurious return 是 park 的返回事件，只可能发生在 H5 睡中段（B4）；e3（H3 提交后 H4 前）与 e4（H4 后 park 前）线程尚未进入 H5，无 park 可返回，spurious 事件对 e3/e4 结构不可达。
- **五必选用例参数化**：T-ZB6-τ1..τ5 五组用例全部跑 `wake_source ∈ {token, timeout, spurious}` 三源（τ1/τ2/τ5 的主注入点 τ0/τ0_sp 已计入上述 84 格，e1/e2 点在 e0–e2 参数格内；τ3/τ4 原有 e1·e2 格亦已在 e1/e2 行中，**不重复加格数**）。spurious 源每格同样断言终态码 + SLO 断言（SLO 口径遵 r5.4 修订稿 1/4 补注，工程阈值非理论保证）。

### 3.2 可注入 spurious-return 接缝设计（确定性、不依赖真实 OS 偶发）

**注入位置**：所有 worker 睡眠（backup H5、owner ⑧、plain ⑧）收口于同一薄包装函数 `gate_park(park_dur: Option<Duration>, mode_tag)`（设计层命名；生产实现中就是一个直接调用 `thread::park()` 或 `thread::park_timeout(d)` 的极薄内联函数，**不在 Gate/State 锁内调用**）。该函数内部结构（伪代码/签名级描述，非本轮写产品码）：

```text
fn gate_park(park_dur, mode_tag) -> ParkWakeTag:      // ParkWakeTag ∈ {TokenOrOther, TimedOut, InjectedSpurious}（生产侧可省略返回值）
    #[cfg(test)]
    if let Some(ParkFault::ForceSpurious) = TEST_PARK_FAULT.take_one_shot() {   // 原子 swap(0) 一次性消费注入令牌
        TEST_PARK_PROBE.note_spurious_injected();                                // sp_ret_cnt + 1；不改任何 token
        return ParkWakeTag::InjectedSpurious;                                     // 直接返回：不调 OS park、不调 unpark、不消费 token
    }
    // 生产唯一分支（测试未注入时同样走这里）：
    match park_dur { None => thread::park(), Some(d) => { thread::park_timeout(d); } }
    #[cfg(test)] TEST_PARK_PROBE.note_real_park_return();                          // 仅测试探针计数
    返回 std 返回结果（生产调用方丢弃归因，只执行 phase ← discharged）
```

- **为什么不调 OS `park` 而直接在测试分支返回**：Rust 协议侧能观察到的「spurious return」的全部效果 = 「控制流从 park 调用返回 + 协议自身未执行任何 token 消费语句」。本接缝在不调用 `park` 的同时也不调用 `unpark`、不动任何 Gate/State 字段，随后落入**完全相同的 `phase ← discharged` 第一语句** ⇒ 对协议状态机而言与真实 OS spurious return **逐状态等价**，且确定性 100%、零墙钟等待、可与 `SettleGate`（现码 :294–:362）组合精确停在 τ0_sp。这比「真睡再等 OS 偶发假醒」（可能 CI 跑百万次一次不触发）具有严格更强的判别力。
- **与真 OS park 的关系**：接缝只在 `#[cfg(test)]` 编译单元存在，生产编译产物零字段零分支；真 `park`/`park_timeout` 调用行保持唯一生产路径（未注入测试照常覆盖真 OS park 返回路径）。测试缝放在 **H5 调用点外侧/包装函数内**而非在 H5 之后模拟状态改写，因此 `phase ← discharged` 的生产语句是真实被执行的（不会被测试绕过）。
- **非 backup 臂共用**：`gate_park` 同样包住 owner ⑧ `park_timeout` 与 plain ⑧ `park()`，因此 plain/owner 路径的 spurious 返回也自动遵守同一 discharged/重检纪律（plain 醒后本就回 LP-1 ④ 重检）。

### 3.3 新增 mutation：`M-ZC-h`（命名核查：`M-ZC-a..g` 与 `M-ZB-a..h` 之外未占用）

| 项 | 内容 |
|---|---|
| **编号 / 名称** | **`M-ZC-h`：spurious return 后错误沿旧锚再次 park（skip-recheck after spurious）** |
| **变异改坏点** | 在 H5 返回点之后的 discharged 分派处：当返回来自 park 且未被判定为 closed/stop 时，**跳过 LP-1 的 P2b④/H1-H2 重检，不执行 H2 `next_pending_deadline` 采样，直接携带本轮进入 H5 前的旧 `d_b` 重新设置 `phase = pending` 并再次调用 H5 `gate_park`**（或在 `loop` 内形成「H5→H5」不回 LP-1 的短回路）。 |
| **预期行为（变异态）** | spurious 返回未带来新 token，也未改变旧 `d_b`；变异线程跳过重检按原 `d_b` 再次长睡。若真实环境偶发 spurious 恰好发生在「早于 d_b 的新 deadline 已被外部写入但通知被某缺陷吞掉/尚未送达」的边界上，旧臂将漏守至 `d_b`；即使在有 token 的场景，`d_b` 复用本身违反 discharged 分派禁令。 |
| **测试名与确定性注入构造** | 测试名 **`T-ZB6-MZC-h-spurious-recheck`**（同时作为 T-ZB6-τ1 在 `wake_source=spurious` 下的 mutation 判别实例）。构造：B 当选 backup 并提交 `d_b = D_old`（远锚）进入 H5；测试缝一次性注入 `ParkFault::ForceSpurious`；B 从 `gate_park` 返回触发 `phase←discharged` 时，经 `SettleGate` 形态停靠在 **τ0_sp（返回点与 LP-1 之间）**。 |
| **主判据断言点（不被 token 掩护）** | **结构重检簿记断言**：测试探针维护单调计数 `h2_state_read_seq`（每次 H2 `next_pending_deadline` State 读完成时 +1）与 `last_h5_entry_h2_seq`（每次进入 H5 时记录当时的 `h2_state_read_seq`）。断言：在 spurious 返回之后、下一次进入 H5（或进入 owner/plain park）之前，必有 `h2_state_read_seq_now >= last_h2_seq_at_spurious_return + 1`（或若本次直接 EXIT，则断言退出码 ∈ {stop, closed} 且无第二次 H5 进入）。**变异体未重读 H2 就重入 H5 ⇒ 在进入第二次 H5 的测试挂钩点立即 panic（断言红），确定性 100%、不依赖任何 producer token 是否在场**。 |
| **为什么不用单一「早锚点火超时」当唯一判据** | 若 τ0_sp 停靠期间用 register 注入早锚 D，站点会 unpark(B) 置 sticky token——正确实现与「只重睡一次的变异」都可能因 token 而早醒，导致 liveness 断言**被 token 掩护而假绿**（与 r5.3 M-ZC-a 同类掩护问题）。因此主判据取**跨 H5 必经 H2 的重检序断言**（直接钉住「discharged 后必须重检、禁沿旧锚直接再睡」这条协议不变量本身）。辅以零 token 场景：若需 liveness 辅助红点，用 cfg(test) 专用堆夹具在 B 睡稳后**仅写入堆不发 unpark** 放入早到期项 D（仅测试夹具隔离 token 变量，生产协议从不走该路径），断言 D 在工程阈值内点火（SLO 断言）——变异版睡旧 `d_b` ⇒ D 迟点火红。 |
| **改坏→红→还原纪律** | 改坏（插入 H5→H5 跳重检分支）→ 跑 `T-ZB6-MZC-h-spurious-recheck` 必红（簿记断言点红，记录失败信息）→ 还原 → 同测试连同 T-ZB6 spurious 24 格全绿。 |

---

## §4. 对 self-exclusion 结论的影响复核（一句话确认）

spurious 不消费 token 且一律进 `phase=discharged` 回 LP-1 重检 ⇒ 它是「本线程已被唤醒并正在执行额外一次重检」，**不会制造任何停留在旧臂上的睡眠者**；因此 r5.4.1 三源统一后 r5.4 的 self-exclusion 三身份结论**保持成立、且更无需 self-unpark**（spurious 本来就是线程自行醒来，不依赖任何 unpark 投递）。r5.4.1 仅要求把 4/4 与 for-issue 中「token/timeout 两类返回」的措辞同步为三类（见 §5 与一致性件）。

---

## §5. 「原文→替换文」替换表（供唯一规范正文合并时应用；本轮不改历史文件）

目标文件路径以归档内正典路径记：`docs/audit/design/337-wake-protocol/`（`verify/2026-12-22-wake-design/` 同名副本实测字节相同）。行号锚 = canonical @ `6d84a3d`（`3ef40d9` 内容相同）。替换类型：「整行」= 整行替换；「子串」= 仅替换该行中的指定原文子串。

| # | 目标文件:行（节） | 类型 | 原文（精确照录） | 替换后文 |
|---|---|---|---|---|
| **SP-01** | `z-r54-2-arm-lifecycle.md`:17（§2.1 pending 行） | 整行 | `\| **arm pending**（相位） \| committed ∧ 本轮 park 尚未返回——「返回」穷尽二因：token 消费 ∨ park_timeout 自然到期。覆盖 H4（臂值计算）与 H5（park 睡中）全程；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| H3 出口 → H5 返回点 \|` | `\| **arm pending**（相位） \| committed ∧ 本轮 park 尚未返回——「返回」三因互斥穷尽：token 消费 ∨ park_timeout 自然到期 ∨ spurious return（不消费 token）；三相一律使本轮 arm discharged。本相位只覆盖 H5 睡中段（H4 属 committed 段）；H4 窗内 token 先达 ⇒ sticky 存续 ⇒ H5 立即返回 \| H5 进入点 → H5 返回点（矩阵 B4） \|` |
| **SP-02** | `z-r54-2-arm-lifecycle.md`:18（§2.1 discharged 行） | 子串 | `**本轮 park 已返回即 discharged——无论返回原因是 token 消费还是 park_timeout 自然到期（timeout 返回即 discharged，零 token 消费也算）**` | `**本轮 park 已返回即 discharged——无论返回原因是 token 消费、park_timeout 自然到期还是 spurious 虚假返回（timeout 返回即 discharged，零 token 消费也算；spurious 不消费 token、不伪装成 timeout，同样一律 discharged）**` |
| **SP-03** | `z-r54-2-arm-lifecycle.md`:20（§2.1 接管补注） | 整行删除（行首前缀定位） | [行首前缀] `> **接管补（pending 相位边界与 H4 归属的口径统一——只补注，原表行保留）**` | **整行删除**（pending 定义已按 SP-01 直接改对，后置补注不再保留；详见一致性件 §1 合并指令） |
| **SP-04** | `z-r54-2-arm-lifecycle.md`:25（§2.1 生命周期图） | 子串 | `none ──H3 全复核过──► committed ──进入 H5 park──► pending ──token 或 timeout 返回──► discharged` | `none ──H3 全复核过──► committed ──H5 进入点──► pending ──token / timeout / spurious 返回──► discharged` |
| **SP-05** | `z-r54-2-arm-lifecycle.md`:50（§2.2 H5 代码块内） | 整行 | `    park_timeout(timeout)                 // 空堆变体：park()（无限；r5.3 R2）` | `    gate_park(timeout 或 None)            // 薄包装内部调 park_timeout(timeout) / park()（空堆无限；r5.3 R2）；返回三源：token / timeout / spurious` |
| **SP-06** | `z-r54-2-arm-lifecycle.md`:52（§2.2 H5 注记） | 子串 | `token 消费 / timeout 自然到期 / spurious 返回一律 discharged；` | `token 消费 / timeout 自然到期 / spurious 虚假返回三源一律 discharged（spurious 不消费 token、不计 timeout）；` |
| **SP-07** | `z-r54-2-arm-lifecycle.md`:53 | 子串 | `spurious = 多付一次重检，安全向；token∧timeout 竞态归因不重要——` | `spurious 不消费 token：若原 token 仍在，下一次 park 立即早醒一次（多付一次重检，安全向）；三源归因不影响迁移——` |
| **SP-08** | `z-r54-3-timeout-discharged-matrix.md`:12（§3.1 B6 定义） | 子串 | `本轮 park 已因 **timeout 自然到期**（或 token∧timeout 竞态下 timeout 获胜返回）而返回` | `本轮 park 已因 **timeout 源**返回（park_timeout 到期返回；协议正确性不依赖运行期归因，测试分类由注入模式标识）而返回——**B6 标签专指 timeout 源，不含 token 源与 spurious 源**` |
| **SP-09** | `z-r54-3-timeout-discharged-matrix.md`:13（§3.1 互斥行） | 子串 | `B3→B6 无直达边、B2 无 timeout 入边（论证见修订稿 2/4 §2.4）。` | `B3→B6 无直达边、B2 无 timeout 入边（论证见修订稿 2/4 §2.4）。spurious 返回一律进 phase=discharged，但不贴 B6 标签，走 §3.2 SD 覆盖标签。` |
| **SP-10** | `z-r54-3-timeout-discharged-matrix.md`:15（§3.1 接管补整行） | 整行替换（行首前缀定位） | [行首前缀] `> **接管补（B6 标签与 discharged 相位的作用域对齐）**` | 相位与覆盖标签分工（r5.4.1 正文）：`phase=discharged` 是 token、timeout、spurious 三类 park 返回共有的线程本地相位。状态矩阵显式态 B6 专指 timeout 源返回后的 discharged 窗；token 源返回走 B4 行 T 结局（循环顶 P2b④／H1-H2 重检）；spurious 源返回走覆盖标签 SD（spurious-discharge 窗，见 §3.2），SD 与 B6 的覆盖格结论逐格相同。 |
| **SP-11** | `z-r54-3-timeout-discharged-matrix.md`:38（§3.2 B4 补注行） | 整行 | `\| B4 \| timeout 返回 = B4 的离场边之一（另一离场 = token）：B4 →（timeout）→ B6。PR 各格结论不变，新增出口边如左 \|` | `\| B4 \| B4 按 park 返回源的离场三边互斥穷尽：token →（离场码 T）→ 循环顶 P2b④ 重检；timeout →（离场码 TO）→ B6；spurious →（离场码 SD，spurious-discharge 覆盖窗）→ SD(O, PR)，落格结论 = Cover(B6, O, PR)（等价依据：discharged 后协议决策输入集不含上次 park 返回源）。各格结论码不变；S/X/C 另按 OV 与身份规则展开 \|` |
| **SP-12** | `z-r54-3-timeout-discharged-matrix.md`:36（§3.2 B2 补注行） | 子串 | `无 timeout 入边；作为 B6 下游：B6 →（循环顶 H0）→ B2。B2 各格结论不变` | `无 timeout/spurious 入边；作为 B6/SD 下游：B6 或 SD →（循环顶 H0）→ B2。B2 各格结论不变` |
| **SP-13** | `z-r54-3-timeout-discharged-matrix.md`:72（§3.4 参数维 bullet） | 子串 | `wake_source ∈ {token, timeout}` | `wake_source ∈ {token, timeout, spurious}（三值互斥；spurious 由 cfg(test) ForceSpurious 接缝在 gate_park 内短路返回注入，不调 OS park 不消费 token）` |
| **SP-14** | `z-r54-2-arm-lifecycle.md`:110（§2.5 对照行） | 子串 | `§2.1 discharged 定义（二因穷尽）+ §2.2 H5 返回点注记` | `§2.1 discharged 定义（协议迁移覆盖全部返回）+ §2.2 H5 返回点注记 + r5.4.1 三源分类（token/timeout/spurious；std 允许无 token 消费 spurious 返回，discharged 判定不依赖 std 归因）` |
| **SP-15** | `z-r54-3-timeout-discharged-matrix.md`:76（§3.4 探针 bullet） | 子串 | `` `discharge_count`（timeout 返回计数，与 `unpark_count` 分账——两者之和 = park 返回总数，账面自检） `` | `` `timeout_ret_cnt`（timeout 源返回计数；原 `discharge_count` 名称的精确化）＋ `tok_ret_cnt` ＋ `sp_ret_cnt` 与 `h5_return_total`：自检恒等式改为 `h5_return_total == tok_ret_cnt + timeout_ret_cnt + sp_ret_cnt`（三源返回事件互斥计数；发侧 `unpark_count` 因 sticky 合并/在 RUNNING 置 token 不等于 token 消费返回次数，不入恒等式） `` |
| **SP-16** | `z-r54-3-timeout-discharged-matrix.md`:74-75（§3.4 格账与五必选 bullet 两行） | 两行替换（首行子串定位，两行一起换为下列四行） | 首行精确子串：`- 格账：既有 36 格（token 源）+ 新增 24 格 = **60 格**`（与紧随其后的 :75 一行整体替换） | 替换为四行：① `格账（r5.4.1 三源）：总 84 格 = token 源 36 格（既有 e0–e5 × 6 操作）+ timeout 源 24 格 + spurious 源 24 格。`；② `timeout 源 24 格 = τ0 × 6 操作（6）+ e0/e1/e2 三边 × 6 操作 timeout 源重跑（18）；spurious 源 24 格 = τ0_sp × 6 操作（6）+ e0/e1/e2 三边 × 6 操作 spurious 源重跑（18），τ0_sp 与 τ0 同为 park 返回点停靠位置、按注入源区分。`；③ `e3/e4 对 timeout 与 spurious 均不扩：两者皆为 park 返回事件，只发生于 H5 睡中（B4），H3 后未进 H5 无 park 可返回，结构不可达。`；④ `五必选 T-ZB6-τ1..τ5 在 wake_source ∈ {token, timeout, spurious} 三值下全部参数化执行（其 τ0/e0–e2 注入点已含于 84 格内，不重复计数）；新增判别用例 T-ZB6-MZC-h-spurious-recheck 专钉 M-ZC-h。` |

> 替换说明：类型列中「行首前缀定位」指以 `原文` 列去掉 `` `[行首前缀]` `` 标记后的字符串做 `line.startswith(prefix)` 匹配并整行处理；「整行/子串」均以目标文件 :行号 核对。SP-05 中 H5 代码块 `park 进入点：phase ← pending` 行（:49）保持原样不改。合并时同步删除 §5 所指两处「接管补」附注段（SP-03 删除、SP-10 转为正式正文段），保证规范正文零补丁叠补丁。mutation 映射表增补一行：`M-ZC-h`（停靠 τ0_sp，预期按旧锚重睡，红点断言 = `T-ZB6-MZC-h-spurious-recheck` 的跨 H5 必经 H2 重检序断言）随 :82 变异表追加（追加操作不改变任何既有行，见本文件 §3.3）。
