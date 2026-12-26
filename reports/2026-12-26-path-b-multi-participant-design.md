# Path B 设计稿：共享物理池 × 多逻辑 participant 的 reserve 隔离（v3，momus 修订版）

**状态**：**v3**（2026-12-26）。v1 用户三项拍板（① Path B 批准开工；② 回池重认领失败 = 不入池丢弃；③ participant 数量「用户手动设置 + 内部自动适配」）；v3 吸收 momus 设计评审（4 Major + 6 Minor 全采纳：逐路径账目动作表、insert 显式 participant、保护边界声明、Σreserve=0 对照臂 + 观测面收窄等）。响应 #344 联合复审 P0-1/P0-2 与「最短执行路径」§1 路径 B。
**Gate 顺序**：用户批准 ✅ → 预算层 PoC ✅（`verify/2026-12-26-pathb-poc/` 4/4 绿）→ momus 首审 FAIL → **v3 修订（本版）** → momus 复审 → 产品窄切片实现（单 shard + acquire_for + 全退出路径）→ 全路径测试扩展 → 预注册隔离实验。

## 1. 目标与非目标

**目标**：同一个物理共享 `ObjectPool` 内，M 个逻辑 participant 各自拥有 reserve 保底（idle 驻留份额互不侵占），共享 elastic 池化剩余容量——兑现「内存调度按类盆作为 participant 分账保底」的产品语义（用户 2026-12-24 拍板方向）。

**非目标**：
- 不改写 `TieredByteBudget` 账本模型（T0 GlobalCap 维持唯一产品账本形态，Wave 1 裁决）；
- 不按 Xray/业务类别硬编码任何 participant 映射（participant 由调用方显式声明）；
- 不在本设计内做 cache-line padding / 分片布局优化（Wave 3 另票）。

## 2. API 形态（草案，命名过 Gate 再定）

- 兼容保留现有「池构造时绑定单一 participant」的全部公开 API，行为零变化（既有调用方无感）；
- 新增显式按次选择的租约入口（命名候选 `acquire_for(participant)` / `try_take_for(participant)`，与 `TieredByteBudget::try_take_for` 现名对齐）；
- participant 参数为 `usize` 下标 + 构造时 `TierSpec` 列表定界；越界即返回错误（不静默回退 participant 0）；
- `SubmitOptions` 不加字段（避免破坏公开 API；participant 在 acquire 侧声明，不在 submit 侧）；
- **兼容配对**：`acquire_for` 仅在多 participant 构造路（显式 `TierSpec` 列表）可用；既有「绑定单一 participant」兼容池上调用 `acquire_for(P ≠ 绑定值)` fail-fast 拒收（运行期错误，不静默改绑）；
- **insert 路径（momus Major-2 已拍板）**：多 participant 池的 `insert`/`insert_report` 要求显式 participant（`insert_for(participant)` 形态，认领/回滚守恒与归还同纪律）；既有单 participant 池签名零变化。三选一取**①显式参数**——②禁用 insert 会砍掉一等公民路径，③池级默认 participant 有隐性跨类补贴风险。

## 3. 生命周期契约（复审 5 点逐条落位）

1. **槽位记账三元组**：每个 idle slot 记录 `(participant, ClaimSource, weight)`；`ClaimSource ∈ {Reserve, Elastic}` 与现账本一致。**槽体布局影响（momus Minor-10）**：`weight` 高位已被 `ELASTIC_W_BIT` 来源位占用，participant 无法再编码进高位——`IdleSlot` 新增字段、槽体 +8B，同步修订「槽体大小与无预算池一致」的既有文档承诺（LIFO push/pop 多拷贝 8B）。
2. **借出精确回卷**：acquire 从 idle slot 移出对象时，按 slot 原记录精确回卷原 participant 的原来源账目（先回卷后借出）；回卷失败（`give_back_for` 下溢）= 记账 bug，**fail-fast panic**（同既有下溢纪律，momus Minor-5：不存在优雅失败分支）；顺序保证 = 回卷完成后对象才离开片锁。禁止按「当前 acquire 者」猜账。
3. **回池按当前租约重认领**：归还对象入池按**本次 lease 的 participant** 重新 try_take；成功入槽才保留记账。新建对象入池（insert）按 §2 `insert_for(participant)` 显式认领。reserve 保护的是 idle-retention 的所属方（**字节账本维度**）——别人可以**借走**我 reserve 里的 idle 对象（借出时我的账已精确回卷），但**不能在我未借出时把我的 reserve 份额占成他的常驻 idle**。
   **保护边界声明（momus Major-3）**：reserve 只保护**字节账本的回池认领**；件数 `idle_cap` 准入、prune 按龄老化、resize 冷端裁剪保持 participant 盲共享语义（本轮不扩 scope）。推论：B 持续 churn 占满件数槽时 A 的归还照样丢弃（reserve 分文未动）；A 的 reserve idle 会被 prune/resize 正常老化。PoC 池级测试与 §5 实验前提：`idle_cap×件重 > 字节预算`（保证字节账先绑定，否则「保护」测出零伪影）。
4. **逐路径账目动作表（momus Major-1 重写；账只挂在 idle 槽，借出即回卷——句柄期无账可释）**：

   | 路径 | 账目动作 |
   |---|---|
   | acquire 命中 idle 槽 | 按**槽上三元组**回卷原 participant/来源（片锁内 `budget_release_slot`，现 `pop_idle` 序保持） |
   | acquire 未命中（新建） | 零动作（认领发生在归还入池时） |
   | 归还入池（reset 成功后的正常 Drop 路径） | 按本次 lease participant 重认领；失败 = 丢弃 + `dropped_overflow` |
   | detach / panic-drop（unwind）/ 归还期 reset-panic / factory-panic / degraded | **零账目动作**（认领在 reset 成功后才发生；`drop_handle` 现序保持） |
   | idle 槽销毁（prune `prune_idle_impl` / resize 冷端裁剪 / `impl Drop` 池析构） | 按**槽上三元组**回卷（momus N1：池本体无 close 方法——宿主/basin close 经句柄归还或溢出丢弃，已由上方对应行覆盖） |
   | insert（多 participant 池） | 按 `insert_for(participant)` 显式认领，失败 = 不入池 |

   句柄只携带 **participant**（`Pooled<'p,T>`/`Owned` 各加一个 usize 成员，momus 已核无结构冲突）；**不携带来源**——来源由归还时 `try_take_for` 现场决定，携带旧来源会诱导错源回卷。断言面参照池侧真实模式：槽上三元组按槽回卷 + `give_back_for` 下溢 fail-fast（momus Minor-8：`budget_charged` 属 tiered_basin TaskSlot、`note_scan_hint` 是扫片 TLS 提示，均非本池审计面，原引用已删）。
5. **反串账断言面**：participant 越界、认领失败、factory/reset panic、跨线程归还、对象被另一 participant 复用——零串账、零双重回卷、零泄漏（CountingAllocator/LeakGuard 静止窗口对账，沿用 #344 零拷贝验收方案）。

**回池重认领失败语义**：按「计量在真正回池瞬间结算」的既有契约，认领失败 = 对象不入池（等同现有 dropped/idle_cap 满路径，复用既有计数器），**不**借其它 participant 的 reserve 名义入池（防跨类补贴）。该语义与现有 `idle_cap` 满 → 丢弃行为同形，迁移成本低。

## 4. 最小正确性 PoC（verify/ 独立工程，先于一切产品改动）

窄切片：单 shard、单池、**2 个 participant**、固定对象大小、T0。确定性测试清单（复审原文逐条；**账本层 4 条已于 2026-12-26 完成，`verify/2026-12-26-pathb-poc/` 4/4 绿**；池级清单随窄切片实现补测，前提见 §3.3 保护边界）：
1. A 归还形成 A 的 reserve idle；
2. B 竞争填满 elastic 时，A 仍能使用自己的未用 reserve；
3. B 借走 A 的 idle 对象后，A 的旧账先精确释放；B 归还时改由 B 认领；
4. reserve/elastic 两来源的成功、拒收、回滚与 drop 全部守恒；
5. 任一 panic/拒收/池销毁路径零泄漏、零重复释放、零错 participant 回卷。

PoC 全绿后才扩展分片、owned handle、insert、resize/prune 等路径，每类路径独立测试。

## 5. 隔离实验设计（复审 §3 口径，防「假隔离」误区）

- 对照臂：FLAT / 单 participant T0 / **单池多 participant T0** / **Σreserve=0 多 participant 纯 elastic**（第四臂 momus Major-4：与第三臂同账本结构无保护，两者之差 = **纯 reserve 保护效应**，剥离「多 claimant 账本结构差」混杂）；同一物理池、相同对象大小/预算/到达序列/worker 数；
- 负载必须制造跨 participant 竞争：B/C 持续消耗共享 elastic，同时 A 保有未用 reserve；主判据按第 3 条口径（`reserved_held(p)` 轨迹 + 命中率推断 + p95 由 harness 侧计时）——「拒收率」per-participant 拆分 Wave-3 延后（momus N2：admission 在池语义下无失败形态，acquire 永不失败）；
- 观测面收窄（momus Major-4：池级/账级计数无 participant 词汇）：主判据 = `reserved_held(p)` 轨迹（账本唯一现成 per-participant 读数）+ 命中率推断；如需 per-participant 拒收/命中计数另立 Wave 3 票（注明放置层与 cache-line 纪律），本轮不扩；
- 已知混杂变量：账本 `reserved_held` 裸槽伪共享（`tiered_budget.rs:42-44` 已备案）对 W16 的影响记入预注册；
- W4/W16 分开裁决；保留 L4 非争抢负对照；预注册先冻结（阈值/轮数/停止规则），PM 独占窗口采数；
- 仅把三类任务标成 class 或配三个独立 ObjectPool **不等于**共享池内类别隔离——不做这种假臂。

## 6. 决策点（2026-12-26 用户已拍板）

1. **批准**新增 `acquire_for` 类公开 API（唯一不可逆面，已获用户批准）；
2. 回池重认领失败语义：**不入池丢弃**（用户确认；防跨类补贴，与现有 idle_cap 满路径同形）；
3. participant 数量：**构造时用户手动设置任意数量**（`TierSpec` 列表长度即 participant 数）；池侧**零新增热路径状态**——acquire 热路径不做预算判定、participant 校验是一次越界检查、数量从 `budget.participant_count()` 派生（momus Minor-6：原「内联 8 路快表」机制删除——保错了层；「自动适配」由预算派生自然满足）；有效上界 = 账本 `MAX_PARTICIPANTS = 64`，池 API 不另设；**不做运行时动态增删 participant**（与 #346 冻结的「静态标签、无动态学习」语义一致；运行期扩缩属未来独立票）。

## 7. 与既有账本的关系

`TieredByteBudget` 的 participant 语义不变；本设计只在 `ObjectPool` 层把「绑定单一 participant」泛化为「按租约选择 participant」。账本侧唯一新要求：`try_take_for(participant)` 已存在且语义匹配（Phase 1 消融已验证），无需改账本。
