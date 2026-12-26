# Path B 设计稿：共享物理池 × 多逻辑 participant 的 reserve 隔离（v2 已批准）

**状态**：**v2 已批准**（2026-12-26 用户三项拍板：① Path B 批准开工；② 回池重认领失败 = 不入池丢弃；③ participant 数量「用户手动设置 + 内部自动适配」）。响应 #344 联合复审 P0-1/P0-2 与「最短执行路径」§1 路径 B。
**Gate 顺序**：~~momus 设计评审 + 用户批准~~（用户批准 ✅ 2026-12-26）→ momus 设计评审（并行）→ verify/ 最小正确性 PoC（预算层，不改产品代码）→ 产品窄切片实现（单 shard + acquire_for + 全退出路径）→ 全路径测试扩展 → 预注册隔离实验。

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
- `SubmitOptions` 不加字段（避免破坏公开 API；participant 在 acquire 侧声明，不在 submit 侧）。

## 3. 生命周期契约（复审 5 点逐条落位）

1. **槽位记账三元组**：每个 idle slot 记录 `(participant, ClaimSource, weight)`；`ClaimSource ∈ {Reserve, Elastic}` 与现账本一致。
2. **借出精确回卷**：acquire 从 idle slot 移出对象时，按 slot 原记录精确回卷原 participant 的原来源账目（先回卷后借出，失败即不借出）；禁止按「当前 acquire 者」猜账。
3. **回池按当前租约重认领**：新建对象入池与归还对象入池，都按**本次 lease 的 participant** 重新 try_take；成功入槽才保留记账。reserve 保护的是 idle-retention 的所属方——别人可以**借走**我 reserve 里的 idle 对象（借出时我的账已精确回卷），但**不能在我未借出时把我的 reserve 份额占成他的常驻 idle**。
4. **句柄携带租约身份**：`Pooled`/owned handle 持有本次 lease 的 participant 与来源；Drop、detach、panic-drop、reset panic、pool drop、resize/prune、insert/degraded 等**全部退出路径**恰好一次释放对应账目（复用现有 `budget_charged`/`note_scan_hint` 审计面模式）。
5. **反串账断言面**：participant 越界、认领失败、factory/reset panic、跨线程归还、对象被另一 participant 复用——零串账、零双重回卷、零泄漏（CountingAllocator/LeakGuard 静止窗口对账，沿用 #344 零拷贝验收方案）。

**回池重认领失败语义**：按「计量在真正回池瞬间结算」的既有契约，认领失败 = 对象不入池（等同现有 dropped/idle_cap 满路径，复用既有计数器），**不**借其它 participant 的 reserve 名义入池（防跨类补贴）。该语义与现有 `idle_cap` 满 → 丢弃行为同形，迁移成本低。

## 4. 最小正确性 PoC（verify/ 独立工程，先于一切产品改动）

窄切片：单 shard、单池、**2 个 participant**、固定对象大小、T0。确定性测试清单（复审原文逐条）：
1. A 归还形成 A 的 reserve idle；
2. B 竞争填满 elastic 时，A 仍能使用自己的未用 reserve；
3. B 借走 A 的 idle 对象后，A 的旧账先精确释放；B 归还时改由 B 认领；
4. reserve/elastic 两来源的成功、拒收、回滚与 drop 全部守恒；
5. 任一 panic/拒收/池销毁路径零泄漏、零重复释放、零错 participant 回卷。

PoC 全绿后才扩展分片、owned handle、insert、resize/prune 等路径，每类路径独立测试。

## 5. 隔离实验设计（复审 §3 口径，防「假隔离」误区）

- 对照臂：FLAT / 单 participant T0 / **单池多 participant T0**（同一物理池、相同对象大小/预算/到达序列/worker 数）；
- 负载必须制造跨 participant 竞争：B/C 持续消耗共享 elastic，同时 A 保有未用 reserve；测 A 的 admission/拒收率/命中率/p95 是否真受保护；
- W4/W16 分开裁决；保留 L4 非争抢负对照；预注册先冻结（阈值/轮数/停止规则），PM 独占窗口采数；
- 仅把三类任务标成 class 或配三个独立 ObjectPool **不等于**共享池内类别隔离——不做这种假臂。

## 6. 决策点（2026-12-26 用户已拍板）

1. **批准**新增 `acquire_for` 类公开 API（唯一不可逆面，已获用户批准）；
2. 回池重认领失败语义：**不入池丢弃**（用户确认；防跨类补贴，与现有 idle_cap 满路径同形）；
3. participant 数量：**构造时用户手动设置任意数量**（`TierSpec` 列表长度即 participant 数，`Vec` 定界、不设 API 级硬上限）；内部采用**小内联快表（8 路）+ 超限装箱自适应**保热路径缓存行布局；**不做运行时动态增删 participant**（与 #346 冻结的「静态标签、无动态学习」语义一致；运行期扩缩属未来独立票）。

## 7. 与既有账本的关系

`TieredByteBudget` 的 participant 语义不变；本设计只在 `ObjectPool` 层把「绑定单一 participant」泛化为「按租约选择 participant」。账本侧唯一新要求：`try_take_for(participant)` 已存在且语义匹配（Phase 1 消融已验证），无需改账本。
