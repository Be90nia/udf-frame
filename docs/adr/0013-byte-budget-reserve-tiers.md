# ADR 0013：字节预算保底分层（TieredByteBudget，opt-in）——闲时保底硬隔离 + 共享弹性竞争

- 状态：**提案 v5（2026-12-26，Wave 1 账本消融修订；Phase 1a 已实现合入 #347/PR #348，Phase 3 全因子已采数；T1/T2 已实现（PR #359））**。
- **v4 → v5（2026-12-26，全局 `held` 第二 CAS 冗余性证明与热路径消融计划）**：C1 证明（`reports/2026-12-26-b-ledger-c1-proof.md`）确立总量硬顶可由各来源账本静态容量**结构性**保证（定理 T1：`Σ reserved_held ≤ Σ reserved_bytes` 与 `elastic_held ≤ elastic_capacity` 逐点成立，求和即 ≤ total），全局 `held` CAS 在正确调用下永不为拒（推论 T2）、`GlobalCapFull` 不可达（T3）。据此 Wave 1 增加 T0/T1/T2 三账本形态消融：T0 = 现状（源 CAS + 全局 CAS）；T1 = counter-only（去全局准入过滤、保留 `fetch_add` 观测计数，区分 CAS 重试成本与全局写争用成本）；T2 = no-global-RMW（热路径只写成功来源账本，`held()/available()` 改来源聚合、O(P) 仅显式读数，静息精确/并发近似）。全仓扫描确认 `held()` 产品消费点仅 `metrics()` 观测面，无准入依赖 ⇒ T2 语义安全。消融裁决规则：T2 无可重复净收益则保留 T0，不为优化引入无收益复杂度；原 §3.2「双 CAS 直封顶」描述保持为 T0 形态的准确记载，T1/T2 作为 opt-in 构造变体另行实现，公开默认面零变化。Phase 3 条件切片实测：产品形态 C0P0B1 在 L3_W16 紧预算争抢 makespan 0.866 S_FASTER、W4 1.037 NO_DIFF（errata v2，`verify/2026-12-26-phase3-factorial/results/formal/ERRATA.md`）；reserve 比例敏感性（0/20/50% 同比例矩阵）归 Wave 2、待账本候选选定后执行。
- 历史状态：**提案 v4（2026-12-24，momus round-3 有条件通过 + 并行复测勘误后，待维护者拍板）**——本 ADR 只定语义与验收，不授权实现。
- 修订记录：**v3 → v4 勘误（2026-12-24，并行会话三方复测 `verify/2026-12-24-tiered-budget-ab/` 通报 + 本会话对 `cut_m.rs:46-54` 守卫公式的独立代数复核）**：B 守卫在静息态（`held = Σh_j`）下代数化简为 `h_i ≤ reserve_i + elastic_capacity`——**与 S 结构顶恒等，「B 借让闲保底 → 利用率更高」的对比不成立，撤销**；分层的真实容量代价重定位为**相对 A0 的每参与者顶**（大档 40MiB vs A0 可达 64MiB）；S 相对 B 的真实优势仅剩 O(1) 无扫描 + 无序纪律守夜 + 多线程实测更快（S/B ns 0.86–0.89）。微基准互证：S 认领 +5ns/+40% vs A0（2 CAS），按本负载认领率折算 ≈1.7% < MDE。**v3 收口（2026-12-24，momus round-3 有条件通过，报告 `reports/2026-12-24-adr0013-review-round3.md`；条件 N-a 悬空引用改指 §7.3、N-b §6.7 补承重序，均已闭合）**。**v2 → v3（2026-12-24，momus round-2 裁决「设计成立、文本打回」，报告 `reports/2026-12-24-adr0013-review-round2.md`）**：M-A 承重序修正（admit 源先于 held 是正确性不变式，phantom 压力反例入册）；M-B 私有签名返回来源与「公开面不变」解耦；m-C 回滚 checked、m-D gateway 操作定义兼顺序守夜、m-E 零字节三口径、m-F 引用行号修准。**v1 → v2（2026-12-24，momus 裁决 FAIL，报告 `reports/2026-12-24-adr0013-review.md`）**：C1 初稿「rt 镜像 + 差值守卫」的写盘顺序方向推反（自造借让后门）→ 改为**三账本各自单 CAS 直封顶**，删除推导式弹性账，整类顺序不变式移出正确性依赖；C2 分支 1 裸 `fetch_add` 的 check-then-act → 改 `fetch_update` CAS；M3 `bool` 无法区分来源 → 返回 `Option<ClaimSource>`；M4 对 PoC A1（借让守卫）的批评与实码不符（`cut_m.rs` 更新序**结构性保守**，verdict.md「读数滞后只会偏保守」成立）→ §2.1(B) 如实重写；N5–N8 引用与口径修正。v1 的错误推演保留在文末「附录：v1 教训」，防重蹈。
- 决策输入：#339 PoC 最终裁决（切口 M **STRONG_PASS**，`verify/2026-12-24-priority-immersion/results/verdict.md`；预注册 v2 SHA-256 `b0eee8b6…498519a`）；#339 审计修订稿（§2 冻结的 Reserved Entitlement + Elastic 模型）；bd `udf-frame-36te`。
- 关联：#339、#326（共享 `ByteBudget` 读数口径）、ADR 0010（`ObjectPool` 分片/留存纪律）、`docs/reference.md` §ByteBudget / §memgov 四问、bd `udf-frame-sa5f`（已收口）。
- 前序件：`skeleton_infra::objpool::ByteBudget`（单字 CAS 先到先得，`held ≤ total` 硬顶，`objpool.rs:500`）、`ObjectPool` 的 `budget_admits` / `budget_release`（`objpool.rs:1756/1763`）与 `weight` 钩子计量。

---

## 1. 背景：缺口、证据与承重历史

### 1.1 缺口（现状语义）

现行 `ByteBudget` 是**纯先到先得**：`try_take(n)` 单字 CAS，谁先认领谁占用。多池/档位共享同一份 `Arc<ByteBudget>` 时（`SizeClassPool::with_byte_budget` 全档共享是既定形态），突发大档可把共享余额吃干，稳定小档**长期认领失败**——#339 PoC 实测 A0（现语义）小档拒绝率中位 **99.998%**（饥饿瘫痪态），带保底水位的 A1 压到 **0.0%**（比值 0.0，CI [0,0]）。

### 1.2 两条承重历史（分列，不混引）

1. **全局原子 permit 否决史**（`reference.md:879`，「分片与计数」条，与「对象迁到借用方亲和片」并列的两条否决记录之一）：「每 acquire 碰全局原子」曾在 4 线程实测 **19–25× 退化**。本件绝不重蹈：预算判定只在现行 `ByteBudget` 的三个留存判定点（入池 `objpool.rs:1230`、归还 `:1641`、迁片 `:1658`，全部经 `budget_admits`），**acquire 命中路径零预算原子**。新增原子面 = 全局 `held`（与现状同级同位置）+ 逐参与者 `reserved_held`（各自独立线）+ 共享 `elastic_held`（仅 elastic 认领触碰）。
   （另一条独立记录是 ADR-0010 r2 的分片化历程 0.51x→4.5x——它给出的是「片内计数 + 亲和片」的方法论，与上条否决是两回事，本件不引用其数字。）
2. **#326 读数口径**：共享预算下逐档 `idle_bytes` 是全局 `held` 的镜像，**不是按档归因，禁止按档求和**。新类型的增值点恰是真实逐参与者归因——归因来自新类型自己的账本，不得伪造到 `SizeClassMetrics` 旧字段。

### 1.3 证据边界（诚实声明）

PoC 的 STRONG_PASS 验证的是 **B 变体（借让守卫，`cut_m.rs`）**；本 ADR 推荐的产品语义是 **S 变体（静态不外借）**。两者在小档保底认领路径上几乎同构（自身 reserve 优先 + 全局 `held` CAS），故「S 同负载下同样消灭小档饥饿」是**强合理推断但非实测**——产品实现后必须重跑同负载配对验证（§7.4）。另：PoC 的自身保底认领分支存在 check-then-act 竞态（同 participant 双 worker 可双双过检，机制与验收见 §7.3、审计基线 §2.1），其 STRONG_PASS 是负载未踩中该窗——这恰是本 ADR 把「同 participant 并发认领」列为定向验收的原因，也是 §2 对 PoC 数字保持克制的又一理由。

---

## 2. 核心决策一：保底语义取「静态不外借」（S），借让变体（B）不进产品承诺

### 2.1 两个候选的精确语义（v2 如实化）

**S（静态保底，推荐）**：每参与者 `reserved_bytes` 是**不可被他人占用的最低认领权**，未用完**不外借**；`elastic_capacity = total − Σreserve` 由开启 elastic 的参与者共享。认领无部分形态：

1. `n ≤ 自身剩余 reserve` → 走 reserve（先 CAS 自身账本、再 CAS 全局 `held`，见 §3.2）；
2. 否则若 `elastic_enabled && elastic 剩余 ≥ n` → 走 elastic；
3. 否则拒收（现有容量因丢弃口径）。

**硬保证（结构性成立，不依赖运行期守卫纪律）**：参与者 p 认领 `n ≤ reserved[p] − reserved_held[p]` 时**恒成功**。推导：他人（非 p）最多占用 = `elastic_capacity + Σ_{j≠p} reserved_j`（elastic 被自身 CAS 钉在 cap 内、各 reserve 被各自 CAS 钉在自身额度内，**任何一方都没有触碰 p 的未认领保底的路径**）⇒ `held ≤ total − unclaimed_p` 恒成立 ⇒ `held + n ≤ total` 的 CAS 必过。该推导有一条**承重前提**：`held` 只收「已过源顶」的认领，即 **admit 必须源账本先于 `held`**（§3.2 双不变式①）——若 admit 反序，未过源顶的认领可把 `held` 暂时顶到 `total` 形成 phantom 压力，虚杀保底认领（反例：total=100/Σreserve=40/cap=60、elastic 已满 60，四笔各 10 的 elastic 认领 held 先行连涨至 100 后全在源顶回滚，窗内 p 的保底 10 被 100+10 拒，真实占用仅 60）。无需驱逐、无需守卫公式；写盘顺序只剩**一条**承重不变式（§3.2）。

**B（借让守卫，PoC A1 = `cut_m.rs`，如实描述）**：自身 reserve 优先；超自身 reserve 的自由认领须满足 `g + n + Σ_j(未认领保底_j) ≤ total`（逐参与者镜像 `tier_held_j` 读数 + `saturating_sub`）。其更新序——admit 先 CAS `held` 后加镜像、release 先减镜像后减 `held`——使各 `未认领保底_j` 的滞后读数**结构性只偏高**，守卫**只会偏紧**：借让**不可侵占他人未认领保底**，且同款推导可证 B(A1) 在其序纪律下同样给出硬保底。**v1 对 B 的「滞后方向不保证偏保守」批评与实码不符，撤回**（教训见附录）。
**v4 勘误（并行复测 + 独立代数复核，`cut_m.rs:46-54`）**：静息态代入 `held = Σh_j` 后守卫条件化为 `h_i + n ≤ total − Σ_{j≠i}reserve_j = reserve_i + elastic_capacity`——**与 S 的结构顶恒等**。即 B 的「借让」在实现面上**从未外借他人闲保底**（数值验证：同负载下 B 与 S 的大档 `max_held` 都精确停在 `reserve + elastic_capacity`，如 8+32=40MiB 而非 64MiB），B 相对 S 无任何利用率增益；`held` 侧经 CAS 比对永不滞后、rem_other 滞后只偏高 ⇒ B 连瞬态都只会比 S 更紧。**B 与 S 的真实差异只剩**：①B 的借让认领每次付 O(P) 守卫扫描，S 为 O(1)；②B 的正确性依赖写盘序纪律（需守夜测试防重构破坏），S 为结构成立；③实测 S 多线程快于 B（S/B ns 0.86–0.89，w=8 CI [0.87,0.97]）。**分层利用率的真实代价是相对 A0**：每参与者顶 `reserve_i + elastic_capacity`（大档 40MiB）vs A0 单档可吃满 64MiB。

**S 与 B(A1) 的真实差异**（都硬保底，取舍在工程面）：

| 维度 | S（三账本直封顶） | B(A1)（借让守卫） |
|---|---|---|
| 保底认领路径 | 自身 `r_p` CAS + 全局 CAS，**O(1)、无守卫扫描** | 同左，但**借让认领每次要扫 P 个镜像**（O(P) 守卫） |
| 正确性的依赖面 | 两个 CAS 现值过滤 + **一条承重序**（admit 源先于 held，防 phantom 压力虚杀保底）；release 序仅影响抖动 | 依赖三处写盘顺序纪律不被未来重构破坏——纪律一旦被改，正确性静默消失（需判别测试永久守夜，见 SUPERSEDED-NOTE） |
| 利用率 | 与 B **同顶**（`reserve_i + elastic_capacity`）；两者都无「借让增益」（v4 勘误） | 与 S 同顶、瞬态只更紧；无利用率增益（v4 勘误） |
| 已测证据 | 无（§1.3，需 §7.4 复验） | 12 对 AB/BA STRONG_PASS |
| 名实与先例 | 「保底」名实一致；内核 `lowmem_reserve_ratio` 同构先例 | 「借让式保底」无外部先例 |

**推荐 S**：正确性结构性成立（免守夜）+ 保底路径 O(1) + 名实一致 + 内核先例；代价是利用率与「需自有复验数字」。若未来确需 B 的利用率，另立 ADR 增加 `lending` 显式模式（`cut_m.rs` 作参考实现），不混入首版。

### 2.2 替代方案对比（含承重假设）

| 方案 | 核心思路 | 优 | 劣 / 风险 | 承重假设 | 置信度 |
|---|---|---|---|---|---|
| **S 三账本直封顶（推荐）** | reserve 硬隔离 + elastic 独立账本各自 CAS 封顶 | 保证结构性成立；无推导守卫；实现最简 | 闲保底不外借；需自有复验数字（§7.4） | 调用方接受「保底闲置不借」换硬保证；reserve 配置克制 | 高（语义/实现）；中（收益持平 B，待实测） |
| B(A1) 借让守卫（PoC 已测） | 保守序守卫下「借让」（实为与 S 同顶的运行期守卫） | 已有 12 对数字；语义与 S 等价 | 借让认领 O(P)；正确性靠序纪律守夜；**无利用率增益（v4 勘误）** | 未来重构不破坏更新序 | 高（实测）；低（相对 S 无优势，产品化无动机） |
| C 单协调 Mutex（审计 M-A oracle 形态） | 一把锁内完成全部账本变更 | 线性化点唯一 | 归还路径全局锁热点，与 ADR-0010 r2 分片化教训正面冲突 | 接受锁形态 | 低（产品化）；高（oracle） |
| 分池不共享 | 各池独立预算 | 零共享争用 | 失去全局硬顶与弹性共享——需求本体 | 用户不需要全局上限 | 高（不满足需求） |

**Munger 反转**：①「为什么不干脆分池？」——全局硬顶是需求本体，分池失去它；②「S 会被利用率党攻击吗？」——会，Linux `lowmem_reserve_ratio` 的已知代价就是**过高保底浪费可用内存**（kernel doc 明示保护-浪费权衡）。对策：reserve 按真实保护需要配置、文档给「Σreserve ≤ 50% total」默认建议并写明权衡；确需利用率另立 `lending` ADR。

### 2.3 外部依据复核（ADR-0011 格式）

| 来源 | 承重的断言 | 成立性 | 处置 |
|---|---|---|---|
| Linux kernel doc `/proc/sys/vm/lowmem_reserve_ratio`（kernel.org Tier-1） | 跨 zone 分配压力不得侵占低 zone **静态保留页**；保留是保护-浪费权衡 | 成立（`page_alloc.c` 以 `watermark + protection[]` 判定） | 承重 S 的先例与「保底过高浪费」警告 |
| Linux mm zone watermarks（WMARK_MIN/LOW/HIGH） | 水位线是留存触发阈值，非按需均分 | 成立 | 方向借鉴；本件 reserve 是认领权，不预扣 `held` |
| #339 PoC `verdict.md`（本仓 Tier-1 实测） | B(A1) 在其负载下消灭小档饥饿、零硬顶违反、零窗口分配；其镜像更新两行承重结构性保守（admit 在 `held` CAS 后 `tier_held.fetch_add`（`cut_m.rs:62`）、release 在 `held` 减前 `tier_held.fetch_sub`（`:69`），m-F） | 成立 | 承重「保底水位方向有效」与 B 的如实记载；**不承重** S 的收益数字（§1.3） |
| 并行会话三方复测（`verify/2026-12-24-tiered-budget-ab/`，2026-12-24） | B 守卫静息代数恒等 S 顶公式（1 万随机状态 + `idle_lend` 实测双方大档 max_held 同停 40MiB）；S 微基准 +5ns/+40% vs A0（2 CAS）；多线程 S 快于 B 11–14%；B 的 C2 竞态 32 线程×300 轮未观测到超额 | 成立（本会话对 `cut_m.rs:46-54` 独立复核公式一致） | 承重 §2.1(B) v4 勘误、§6.1 代价重定位、§1.3 C2 表述补注 |
| #339 审计修订稿 §2 | 借让需守卫纪律、单协调锁作 oracle 非产品形态 | 成立 | 承重 S 的「结构性成立」诉求与 C 的 oracle 定位 |

**未找到「借让式保底」的成熟外部先例**（内核与主流池实现均为静态保留或租约显式化）——支持 S 选型。

---

## 3. 决策二：API 形状与集成点

### 3.1 新类型（独立件，`ByteBudget` 公开面零变化）

```rust
pub struct TierSpec { pub reserved_bytes: usize, pub elastic_enabled: bool }
pub enum ClaimSource { Reserve, Elastic }
pub struct TieredByteBudget { /* 见 §3.2 */ }

impl TieredByteBudget {
    pub fn new(total: usize, tiers: &[TierSpec]) -> Arc<Self>;       // fail-fast panic，同 ByteBudget::new 纪律
    pub fn try_take_for(&self, participant: usize, n: usize)
        -> Result<ClaimSource, RetentionDenied>;                     // admit（留存判定点）
    pub fn give_back_for(&self, participant: usize, source: ClaimSource, n: usize); // 对称回卷
    // 读数：total/held/elastic_capacity/elastic_held、逐参与者 reserved_bytes/reserved_held/reserved_available、认领/拒收计数
}
```

- **M3 修正**：admit 返回 `Result<ClaimSource, _>`——来源是账本回卷的必要输入，`bool` 无法承载；池侧以槽位 1 bit 记录该来源（§3.3）。
- **无 RAII 凭证、零堆分配**（票据要点③）：释放归因 = 池侧逐槽 `weight` 记账 + 槽位来源标记 + **池构造期绑定的固定 `participant`**——归属构造期定死，跨参与者错误归还在构造上不可能。`mem::forget` 类泄漏方向保守（少减不超账），且与 `ByteBudget` 池 drop 回卷面同性质。
- 校验（构造期 fail-fast，同源 `validate` 纪律）：`total > 0`；`tiers` 非空且 `len ≤ max_participants`（防不受信无限注册）；`Σreserved` **checked_add** 溢出或 `> total` ⇒ panic（禁 saturating 继续）；`reserved_bytes == 0` 合法（无保底权，仅靠 elastic）。
- 不可变：`total`/`Σreserve`/参与者表构造期定死，不可 resize/动态注册（同 `ByteBudget` 纪律）。

### 3.2 账本与并发形态（v2：三账本各自单 CAS 直封顶，无镜像、无推导守卫）

```text
held:           AtomicUsize        // 全局已认领（reserve+elastic 合计），唯一硬顶 total——与 ByteBudget 同形态
reserved_held:  Vec<AtomicUsize>   // 逐参与者 reserve 占用，各自硬顶 reserved[i]（仅绑定该参与者的线程触碰本槽）
elastic_held:   AtomicUsize        // 弹性区占用，硬顶 elastic_capacity = total − Σreserved
// 不变量：held == Σ reserved_held + elastic_held（静息/结算态断言；瞬态不要求成立，见方向性论证）
```

```text
try_take_for(p, n) -> Result<ClaimSource, RetentionDenied>:
    if n == 0: return Ok(ClaimSource::Reserve)   // m-E 三口径：①账本零接触（同 ByteBudget n==0 恒 true），但计入 reserve 成功计数；②0-weight 槽的槽位来源位约定为 Reserve 且无人消费（give_back 侧 n==0 短路）；③participant 越界 = 内部 bug（构造期绑定已验，运行期越界 expect panic）
    // 分支 1：自身 reserve——先自身 CAS（隔离顶），再全局 CAS（总量顶），失败回滚自身
    if let Some(rp) = reserved_held[p].fetch_update(|r| r.checked_add(n).filter(|s| *s <= reserved[p])):
        if held.fetch_update(|h| h.checked_add(n).filter(|s| *s <= total)).is_ok():
            return Ok(ClaimSource::Reserve)
        reserved_held[p].fetch_sub(n).expect("rollback underflow = bookkeeping bug")   // 回滚：瞬态 r_p 偏高 ⇒ 同源后续认领更严（宁严勿松）；checked 同 give_back 纪律（m-C）
        return Err(RetentionDenied::BudgetFull)
          // 注：自身剩余足够但全局顶满时，转 elastic 也必撞同一 held 顶 ⇒ 直接拒收，语义等价、省一次 CAS
    // 分支 2：elastic（自身剩余不足或为 0 且开启 elastic）
    if elastic_enabled[p]:
        if let Some(ep) = elastic_held.fetch_update(|e| e.checked_add(n).filter(|s| *s <= elastic_capacity)):
            if held.fetch_update(|h| h.checked_add(n).filter(|s| *s <= total)).is_ok():
                return Ok(ClaimSource::Elastic)
            elastic_held.fetch_sub(n).expect("rollback underflow = bookkeeping bug")   // 回滚：瞬态偏高 ⇒ 保守（m-C）
    Err(RetentionDenied::BudgetFull)

give_back_for(p, source, n):
    if n == 0: return
    held.fetch_update(|h| h.checked_sub(n)).expect("underflow = bookkeeping bug")   // 先全局
    match source:   // 后源账本；下溢同 = 记账 bug，fail-fast panic（closure 返回 None 不写盘，账目不自毁）
        ClaimSource::Reserve  => reserved_held[p].fetch_sub(n).expect(...),
        ClaimSource::Elastic  => elastic_held.fetch_sub(n).expect(...),
```

**为什么这形态消灭了 v1 的后门类错误（写盘顺序的全程推演）**：
- **双不变式（承重分级，M-A 修正；全文三处「顺序」表述以本条为准）**：①**admit 必须源账本先于 `held`**——`held` 只收「已过源顶」的认领；反序则未过顶认领先行虚占 `held`（phantom 压力，反例见 §2.1），**虚杀保底认领，属正确性不变式**。②release 先 `held` 后源账本——滞后仅使同源后续认领更严，**只影响抖动**。此外各 CAS 的 `fetch_update` 闭包拿到的都是当刻真值，不依赖任何滞后读数——合起来的「结构性成立」= **一条可枚举的承重序 + CAS 现值过滤**，而非「零序依赖」。
- **瞬态窗口逐一枚举（全部偏保守）**：admit 窗 1（源已加、`held` 未加）⇒ 同源认领者见源偏高更严；admit 回滚窗（源已回滚）⇒ 精确；release 窗 1（`held` 已减、源未减）⇒ 源偏高更严；release 完成后精确。**不存在任何「源偏低 + 被守卫消费」的组合**——v1 的问题正是它让 elastic 守卫消费一个会偏低的推导差值（教训见附录）。
- 保底恒成功推导（§2.1 S 行）在本形态下逐符号成立：他人上界 = `elastic_capacity + Σ_{j≠p} reserved_j`（两本他方账本各有 CAS 顶）⇒ `held ≤ total − unclaimed_p` ⇒ 分支 1 的 `held` CAS 必过（前提：双不变式①，admit 源先于 held）。
- Ordering：与 `ByteBudget` 同款 `AcqRel/Relaxed` `fetch_update`（失败不写盘，panic 前账目自洽）。

### 3.3 池侧接线（`ObjectPool` 内部最小改动）

- `ObjectPool` 字段 `budget: Option<Arc<ByteBudget>>`（`objpool.rs:850`）改为内部枚举 `BudgetBackend { None, Flat(Arc<ByteBudget>), Tiered(Arc<TieredByteBudget>, participant: usize) }`（`pub(crate)`）。**三处判定调用点（`:1230/:1641/:1658`）位置与判定语义不变**（M-B 修正：`budget_admits` 是池内私有 fn，**内部签名改为返回 `ClaimSource`** 以供槽位来源位——变的是私有签名，不变的是公开面、调用点位置与判定语义；不再声称「签名不变」）；`budget_release`/`budget_snapshot` 同构。
- 构造器：新增 `with_tiered_budget(...)`（opt-in，绑 participant）；与 `with_shared_byte_budget` 互斥（同池双预算构造期 panic，fail-fast）。
- 槽位来源标记：`Shard` 的 idle 槽增加 1 bit（`ClaimSource`），`give_back` 时按槽位来源回卷；**池 drop 路径按槽位标记回卷、全程不调 `weight` 钩子**（issue#35 承重假设）。
- `SizeClassPool` 接线放**票②**：每档池绑定 `participant = 档位下标`；不动 #326 镜像口径，逐档归因读数由 `TieredByteBudget` 自身暴露。

### 3.4 观测面

新类型自带读数（真实归因，非镜像）：`total/held`、`elastic_capacity/elastic_held`、逐参与者 `reserved_bytes/reserved_held/reserved_available`、计数器（认领尝试/成功/拒收，reserve 与 elastic 来源分账、拒收原因分账）。标注快照 vs 累计口径与「并发快照非同一线性化时点」（审计 §2.5）；禁止把各参与者读数相加当全局。

### 3.5 配置纪律（文档必须写明）

- reserve 按真实保护需要配置；文档给「Σreserve ≤ 50% total」默认建议并写明保护-浪费权衡（`lowmem_reserve_ratio` 同款）。
- `elastic_enabled=false` 且 `reserved_bytes=0` 的参与者永远无法留存任何对象（合法但通常无意义）——文档写明。
- 「保底」承诺范围钉死：只覆盖 `n ≤ 自身剩余 reserve` 的认领；对象大于剩余保底走 elastic 或正常拒收——机制定义，非缺陷（内核 protection 同语义）。
- **拒收分账（P1 口径）**：`reserve_exhausted_reject`（对象大于自身剩余保底且 elastic 不足的正常拒收）仅诊断计数；`reserve_isolation_violation`（他人侵占保底/超 cap）恒 0 且为硬否决——两者绝不混账。

---

## 4. 既有面核对（造轮子三道门）

| 既有件 | 结论 |
|---|---|
| `ByteBudget` | **复用不动**：默认路径零回归硬线；新件独立并存（FCFS vs 分层，语义互补非替代） |
| `ObjectPool` `budget_admits/budget_release/budget_snapshot` | **复用接线点**：内部 `BudgetBackend` 枚举分发，函数名与调用点不变 |
| 池逐槽 `weight` 记账 + 池 drop 回卷（不调钩子） | **复用**：释放归因与字节回卷基础设施现成 |
| `validate` fail-fast 纪律 | **复用**：构造期校验同源 |
| #326 镜像口径 | **遵守**：新归因读数属新类型 |
| PoC `cut_m.rs`（verify/ 内） | **不复用入库**（借让语义 + 自身保底分支含 C2 竞态）；作为已测对照臂与 `lending` 未来参考实现留档 |

---

## 5. 被否决备选（汇总）

1. **B(A1) 借让守卫作首版产品承诺**——借让认领 O(P) 守卫扫描；正确性依赖写盘序纪律守夜；**且其「借让」与 S 静态同顶、无利用率增益（v4 勘误），相对 S 无产品化动机**。「借让式保底」无外部先例。其**结构性保守序**与实测数字如实记档（§2.1），作 `lending` 未来参考实现留档。
2. **C 单协调 Mutex 产品化**——归还路径全局锁热点，与 ADR-0010 r2 分片化教训冲突；仅作差分 oracle（oracle 并发口径含同 participant 多 worker）。
3. **改 `ByteBudget` 加可选分层字段**——默认路径回归风险 + 类型污染；独立类型使零回归结构性成立。
4. **动态最大缺口优先**——审计 §2.1 已驳（CAS 无优先权、归因缺失、比较窗过期、对象不可拆、借出不可收）。
5. **v1 的「rt 镜像 + 差值守卫」推导式弹性账**——差值读数方向随写盘序摆动，初稿即把方向写反（C1）；三账本直封顶从设计里消除该类脆弱性。**引以为戒**：写盘顺序类不变式必须配反例手推，不得只写「偏保守」结论。
6. **运行期动态增删参与者 / resize**——快照一致性成本不值；构造期定死。

---

## 6. 后果与登记上限

**正**：共享预算下小档饥饿有结构性硬保证解；真实逐参与者归因补 #326 缺口；默认路径行为与字节零变化。

**负 / 登记上限**：
1. **分层容量代价（v4 重定位）**：每参与者认领顶 = `reserve_i + elastic_capacity`（大档例：8MiB 保底 + 32MiB 弹性 = 40MiB），低于 A0 单档可吃满的 `total`（64MiB）——突发方按自身保底+全弹性池受限，利用率让位硬保证（§3.5 配置纪律缓解）。注意该代价是**相对 A0** 的，**不是相对 B**（B 守卫静息代数与 S 同顶，无利用率优势，§2.1 v4 勘误）；
2. 留存判定点多一次 `reserved_held[p]` 或 `elastic_held` 原子 CAS（各自独立线；全局 `held` 与现状同级）——产品验收含 4/8 线程扩展比对照（回应 19–25× 历史）；
3. idle 槽多 1 bit 来源标记；
4. admit 的双 CAS（源+全局）与失败回滚：成功路径多一次原子 CAS；失败路径多一次回滚原子（仅竞争失败时）；
5. 参与者构造期定死，不可动态注册/注销/resize；
6. 「保底」只保护 `≤ 剩余保底` 的对象；
7. `held == Σr + e` 等式只在**静息/结算态**断言，瞬态不成立也不要求（正确性由各 CAS 现值过滤 **+ 承重序（§3.2 双不变式①）**保证，不等式方向性由 §3.2 窗口枚举给出）。

**回滚成本**：低。纯增量 → 回滚 = 删新件与接线，既有测试与 bench 两臂全程绿。

**风险与证伪**：
1. §7.4 重跑若 S 的小档拒绝率显著劣于 B 的 0%（理论上不应发生）⇒ 实现或负载假设错，回炉；
2. 默认路径或既有 bench 两臂 >MDE 回退 ⇒ 违反零回归硬线，打回；
3. 4/8 线程分层路径超线性退化（19–25× 阴影）⇒ 重评估判定点放置；
4. 消费方确需「保底闲置被利用」⇒ `lending` 模式另立 ADR；
5. 若实现票发现三账本仍有未枚举的瞬态危险窗 ⇒ 冻结实现、回本 ADR 补推演（宁停不猜）。

---

## 7. 验收证据清单（实现票必须逐条给出）

1. **正确性差分**：串行 oracle（按 §3.2 分支表逐步求值，**含同 participant 多 worker 并发口径**）对拍多线程随机序列（固定 seed 落盘）；不变量断言全绿（§3.2 四条 + 结算态等式口径 §6.7）。
2. **边界矩阵**：reserve 总和恰等/差一/超一 total；对象 = 剩余保底 / +1 / 恰等 elastic 剩余 / +1；0 字节；`usize::MAX`；checked_add 溢出构造输入；**give_back 下溢注入**（错账 panic 可观测，panic 前账目未被 wrap）。
3. **隔离性 + 并发认领（C2 定向）**：同 participant 多 worker 并发认领同一剩余保底——恰好占满不超额（`reserved_held ≤ reserved` 恒成立）；并发下 A 的任何认领序列不得减少 B 的 `reserved_available`；**gateway 测试（m-D 修正：兼作顺序守夜）**：并发 reserve/elastic 混合认领下，任一参与者保底认领被拒时，在静默点重读三账本——若 `secured + n > total`（secured = `held` 的静息真值）则确系真实无余量（合法拒收）；否则即 phantom 拒收 = admit 顺序违规，测试立即红。全程另断言线性化点上 `elastic_used ≤ elastic_capacity` 恒成立。
4. **饥饿复验（S 自有数字）**：PoC 同负载（burst large + steady small、饱和）重跑 **S vs M0** 配对 ≥12 AB/BA（判据沿用 #339 预注册 v2 阈值）；预期小档拒绝率 ≈ 0，显著劣于 B 的 0% ⇒ 触发证伪 1。
5. **零回归**：`ByteBudget` 全部既有测试绿；`size_class_acquire_drop` 等既有 bench 两臂 MDE 内不劣；无分层配置路径行为逐位一致。
6. **扩展比**：分层路径 1/4/8 线程吞吐对照（回应 19–25× 历史）。
7. **计量窗零分配**：认领/回卷路径 0 alloc（PoC 同口径）。
8. **变异**：类型系统项（参与面私有、`ClaimSource` 不可构造伪造）用非泛型具体类型 compile-fail 双态脚本；逻辑项（**admit 顺序颠倒——held 先于源（双不变式①的守夜变异，M-A）**、来源标记错、回滚漏、双顶移除其一）走 cargo-mutants，survivor 逐个书面解释。

---

## 8. 实现票拆分（本 ADR 获批后另立，均不改 CI / `.github/**`）

| 票 | 范围 | 风险 |
|---|---|---|
| ① | `TieredByteBudget` 类型 + 单元/差分/边界/变异测试（不接池） | 低：纯增量新件 |
| ② | `ObjectPool` `BudgetBackend` 接线 + 槽位来源标记 + `with_tiered_budget` + 既有面回归 | 中：零回归硬线压阵 |
| ③ | `SizeClassPool` 逐档绑定 + 归因读数 + 饥饿复验与扩展比 bench（§7.4/6） | 中：#326 口径红线 |

依赖顺序 ①→②→③；每票独立验收，禁止捆绑归因。

---

## 9. 未决问题（实现票开工前由维护者确认）

1. **最终命名**：工作名 `TieredByteBudget` / `try_take_for`；候选 `ReserveByteBudget` / `with_reserves`——公开面前定稿（0.1.0 未发布可直迁，同 ADR-0005 先例）。
2. **槽位来源标记形态**：1 bit 字段 vs 复用现有空闲槽布局空闲位——票② 定。
3. **`elastic_enabled` 去留**：保留（语义完整性）或首版砍掉（YAGNI，全员可竞争 elastic）——倾向保留，维护者拍板。
4. `SizeClassPool` 逐档归因读数呈现位置——票③ 定。

---

## 10. v4.1 补充：账本含义边界与配置有效性契约（对齐 #344 v2，2026-12-24）

针对小内存 PoC 与补充架构审查（gh-344 `comment-8028799646`），本 ADR 增补以下冻结契约，后续 Phase 1a/1b 实现必须遵守：

1. **账本只管池内 idle retention 逻辑字节**：`held`/`total_bytes` 约束的是「归还留存时计入本预算的字节」；对象借出后账本释放但对象仍存活（`in-use`/`alive` 由 `ObjectPool` 既有 `alive`/`max` 独立约束或单独计量）。它**不是进程 RSS 上限、不是所有存活对象字节上限**，不含任务队列 payload、闭包捕获或其他业务堆分配。指标与报告须分账标注 logical accounted bytes 与 RSS/allocator overhead。
2. **不替代 `ObjectPool` 既有机制**：本类型只是 idle retention 的分层准入策略，不替代 `alive`/`max`/`idle_cap` 与默认 `ByteBudget` 语义；未启用它的默认路径行为不变。
3. **配置向下取整与显式归一化输出**：`Σ reserve`、按对象尺寸对齐全部走 checked arithmetic；`reserve` 按 `floor(requested / obj_size) * obj_size` 向下取整，禁止四舍五入或向上取整导致 `Σ reserve > total_bytes`。构造成功后提供只读 `effective_reserves()` 暴露归一化后的实际 reserve 与整件对象数，禁悄悄截断不告知。
4. **最小保底对象数校验（防 reserve 取整为 0 失效）**：支持声明 `min_objects` 与 `obj_size`；标为关键保障（`min_objects >= 1`）的参与者若取整后可保底件数 `< min_objects`，构造返回 **typed configuration error**（显式要求 `reserve=0` 的非关键类除外）。小内存 PoC 已实证 `floor(total×25% / 1MiB)` 在 1.5MiB 预算下会变成 0 件——该情形必须由本校验显式呈现。
5. **死配置死角拦截**：带 `obj_size` 校验的构造路径若发现某参与者 `reserve < obj_size` 且（`elastic_enabled == false` 或 `elastic_capacity < obj_size`），导致该尺寸对象永久无任何准入路径，构造返回 typed configuration error；纯字节接口的拒绝返回值区分原因 `RejectReason`（区分总预算满 `GlobalCapFull` 与源配额不可用 `SourceQuotaUnavailable`），便于可观测性发现配置死区。
6. **变长对象尺寸存槽纪律（承接 #35 教训，约束 Phase 1b）**：接入 `ObjectPool` 时入池 `size` 与 `ClaimSource` 存进 idle 槽，借出释放账本只读槽内存值，**不在借出释放路径重新调用用户 weight 钩子**——防止池内对象 capacity 变化导致归还/借出字节错配、`held` 下溢。
7. **不依赖 TTL 回收**：预算归还/释放只认明确所有权与来源配对，关闭/归还/重复释放闭环，禁 TTL 猜测对象无人引用。

## 附录：v1 教训（防重蹈，保留错误记录）

v1 §3.2 规定「admit 先加 `reserved_total` 再 CAS `held`；release 先减 `held` 后减 `reserved_total`」，并声称该顺序使推导差值「只偏保守」。momus 复核判 C1：该顺序在 admit 窗使差值**偏低**（弹性行守卫**偏松**），给出永久超限反例（total=100/Σreserve=40/cap=60：保底认领 10 在途已加 `rt` 未占 `held`，elastic 10 以 `60+10−10≤60` 挤过，两笔落地后 `elastic_true=70>60` 永久违反，后续保底认领被虚高的 `held` 顶死）。v1 的「反例警示」把安全/危险方向整体标反；对 PoC A1 的「滞后方向不保证保守」批评也与实码相反（其序恰好结构保守）。两条教训入册：①**推导差值（h−镜像）作守卫时，写盘顺序的方向推演必须逐窗手推反例，禁止只写结论**；②能「各账本独立单 CAS 封顶」就不要「两账本差值互推」——把不变式从纪律降级为结构。

**v2 → v3 增补（round 2）**：三账本形态自身也有一条承重序——admit 必须源先于 `held`。v2 曾把「顺序只影响性能」写成定理，momus 以 phantom 压力反例证伪（`held` 先行连涨虚占满额度、源顶全在回滚在途，保底认领被虚杀）。修正后的准确表述：**admit 源先于 `held` 是正确性不变式；release `held` 先于源只影响抖动**——「结构成立」指『CAS 现值过滤 + 一条可枚举的承重序』，而非『零序依赖』。
