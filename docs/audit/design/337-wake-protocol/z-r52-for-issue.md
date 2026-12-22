# Z r5.2（Owner + 单 Backup Observer）设计增量——交付 issue 版

**承兑**：维护者 A–D 定案之 D-Z1（waiter 带锚超时 + 单 backup observer 强制形态）、D-Z2（#52 窄修订）、D-Z3（最小槽表）、D-Z-loom（不引入 loom）；对应下一轮交付清单 1–4。本文自足可独立阅读（r5.1 承重原语以内联摘要给出）；完整证明与行号级细节见工作稿（库内 verify 面）。

## 0. 承重原语（r5.1 内联摘要，零外部引用依赖）

- **Wake Gate**：一把专用 mutex（区别于任务堆的 State 锁），保护 `generation`、`timer_owner`、`waiters`（槽表）、`closed_g`。锁序仅 Gate→State；Gate 临界区白名单：角色/槽位/信标 store/`Thread::unpark`/Vec 原语；禁 Clock、堆访问/重建、分配、析构、callback、IO。
- **sticky token**：`unpark` 先于 `park` ⇒ park 立即返回（token 饱和合并）——封闭「Gate 释放后、park 前」全部丢失唤醒窗。
- **INV-OWNER**：任意 Gate 线性化点至多一个 owner；任命/转移/置空全在 Gate 内。
- **INV-SLOT**：槽位字段与表成员互为充要；swap_remove 同 CS 改写被移动节点槽位。
- **交接规则**（承重）：owner 领取任务时若空闲表非空 ⇒ 先转移 owner 角色再执行 callback（否则违反即红，既有 M-Z9/T-Z4 钉）。
- **INV-PUBLISH**：worker 发布为空闲 waiter 的线性化点上堆内无 ready 条目。
- **B_obs**：owner 继任界 = ρ_wake + C_gate + C_state + C_tomb + C_claim + B_chain。
- **r5.1 残留窗 R-Z1**：owner 忙（callback 中）且无生产者事件时，自然到期的任务无人观察，延迟 = 剩余 callback 时长。**本文机制即 D-Z1 对该窗的裁决兑付。**

## 1. 机制规格（增量）

**Gate 字段增量**（WorkerNode 零新增字段）：`owner_armed: bool`（true ⇔ owner 已武装锚臂=可观察）；`backup: Option<WorkerId>`（备份观察者，须为空闲表成员）。新不变量：

- **INV-BACKUP**：`backup=Some(b) ⇒ b∈waiters ∧ owner 存在 ∧ ¬owner_armed`。
- **INV-BACKUP-COVER**：`owner 存在 ∧ ¬owner_armed ∧ waiters≠∅ ⇒ backup 已武装 ∨ owner 处于有界转换`（转换 = 刚任命未及首次堆复检；由协议强制的新鲜锚饱和检查覆盖）。

**六个账目点**（全部单 Gate 临界区内，原子性 = Gate 互斥）：

| 点 | 事件 | 动作 |
|---|---|---|
| E1 | 空闲 worker 入表时 owner 忙 ∧ 无 backup | 入表 + 当选 backup **同一 CS** |
| E2 | owner 领取时表空 → 转 Busy | `owner_armed=false`（busy 态唯一入口：表非空必走交接） |
| E3 | backup 被移出表（stop/退出/领取） | 移除 + 清账 + **即席重选**（余表非空 ∧ owner 忙 ⇒ 提升末位 + unpark）同 CS |
| D1 | owner 重新武装 | `owner_armed=true` + backup 懒降级清账（不 unpark；旧 backup 醒后自降，每 episode ≤1 次冗余醒） |
| D2 | backup 被 pop 为继任 owner | 身份移交：backup=None ∧ timer_owner=该节点（**接管/重新成为 owner 的原子交接点**） |
| D3 | close | 广播清扫含 backup 清账；关闸后观察义务消灭 |

**producer 双醒**（register/cancel 成功/reclaim>0 三站点；O(1) 保持）：Gate 内 `generation++` → unpark(owner)（**owner 优先**，D-Z1 字面）→ 若 backup 存在 unpark(backup)。双醒必要性：owner 忙时锚更新若不达 backup，早于其武装锚的 deadline 出现 (旧锚−新锚) 窗无臂守——违反「callback 不成为观察上界」。成本：Cancel 同步段 = CAS（锁外，#109 语义原样）+ Gate ×1 + ≤2 unpark；零扫描/遍历/分配、锁内无 callback/析构。

**备份臂 timeout 策略**（可测量/可配置/可解释，D-Z1 硬条款）：

```text
d_b = 最近有效 deadline（跳墓碑，现码 next_pending_deadline 形态）
timeout = Some(d_b) → d_b − now（锁外取样；饱和 0 = 已过期 → 立即醒重检）
          None      → BACKUP_ARM_CAP（堆空惰性哨兵节拍；常量 ⧗FP-R52-1）
```

backup 超时醒后：Gate 复检 stop/closed → Gate⊃State 读堆：有 ready ⇒ **清账 + E3 重选（同 CS）+ 竞争领取**（State 互斥下 claim，与 owner 返回竞争者各自重检收敛）⇒ 以普通 worker 执行，**不接 owner**（唯一性零触碰）；无 ready ⇒ owner 已武装则自降级，否则重臂。**overshoot 合同换算**：backup 路径观察上界 **B_duo = ρ_b + C_gate + C_state + C_tomb + C_claim**（重选路径 + ρ_wake + C_gate）——backup 自领取自执行，无交接链项；与 owner 路径 B_obs 并列入合同。

## 2. 状态机与覆盖不变量（交付清单 1）

角色：`OWNER_ARMED / OWNER_BUSY / BACKUP / WAITER_PLAIN / RUNNING_PLAIN / EXITED`。五形态 × 角色迁移表（callback 返回/stop/自然退出/panic/close）在工作稿全列；关键承接：

- **owner callback 期间到期**：E1 已使恰一 backup 武装 ⇒ 到期即醒、重检、领取。延迟 ≤ B_duo——**R-Z1 窗条件性闭合**（存在空闲 worker 时由「剩余 callback 时长」收敛为可测量协议界）。
- **backup stop/退出/panic**：E3 同 CS 重选（panic 经 L3 handler 先交接后 resume_unwind，沿用 r5.1 §4.5b u0-u6 拓扑，新增 ub 行）。
- **owner stop/panic 退位**：P6 继任 pop 到 backup ⇒ D2 身份移交（覆盖零断档）；pop 到 plain ⇒ backup 保留覆盖继任者转换窗。
- **close**：广播清账，义务消灭。

> **INV-DUAL**：任意 Gate 线性化点，对堆内最早有效 deadline 条目 e*：①owner 武装 ⇒ owner 覆盖（含 token 封闭的重臂转换）；②owner 忙/转换 ∧ 空闲表非空 ⇒ 恰一 backup 覆盖（含 E3 重选的有界转换）；③owner/backup 在 Gate CS/r→p 窗/醒后重检前 ⇒ 协议强制重采样（sticky token 或饱和臂）；④claim 在途 ⇒ 臂 C；⑤**条件句**：全部非 owner worker 忙 ⇒ 延迟 ≤ 剩余 callback（劳动力界，诚实申报——现状全员观测实现在同窗同样无人臂守，非新增退化）；⑥**双撤除排除**：owner 与 backup 的全部身份变更点 Gate 串行且每个变更 CS 出口处覆盖重新成立或条件句接管——不存在单一线性化点同时撤除两者而无承接。

## 3. 确定性交错测试与 mutation 规格（交付清单 2）

停靠钩构造（SettleGate 形态，确定性来自持 Gate 停车，非 sleep 竞速；SystemClock + OS 时钟有界断言，禁虚拟钟+worker）：

| 测试 | 场景（D-Z1 点名四项全覆盖） | 判别力（变异→红） |
|---|---|---|
| T-ZB1 | owner callback 持住，deadline 期间自然到期，backup 领取 | M-ZB-a（E1 缺失→滞留至 owner 返回） |
| T-ZB2 | owner callback **超长/无限**：早锚中途注册界内点火 + armed_count 恒 ≤1 + 空堆 CAP 哨兵节拍上界 | M-ZB-a / M-ZB-h（双选举） |
| T-ZB3 | **backup 并发 stop**（E3 停靠两轮）：继任 backup 接管覆盖；无幽灵账 | M-ZB-c（无重选→滞留）/ M-ZB-d（不清账→探针红） |
| T-ZB4 | **backup panic**：join 重抛同一 payload；handler E3 接任；界内点火 | M-ZB-e（handler 去 E3） |
| T-ZB5 | **锚更新传播**：早于当前臂的注册须界内点火（证非睡满旧臂） | M-ZB-f（双醒缺失→迟至旧锚） |

增补 M-ZB-g（领取不清账）/M-ZB-b（醒后不重读堆）；与既有 M-Z8b-a/b/c（owner 身份轴）正交，合取覆盖双撤除两侧。**退化条款**（D-Z1 末句）：若任何未枚举交错击穿 INV-BACKUP-COVER ⇒ 升级为全 waiter 有界重检（r5.1 备选 B 本体），禁静默留空窗。

## 4. 合同修订草案要点（交付清单 3；冻结正文不动，逐句草案待维护者确认）

- **#52**：「zero-lock」→「**O(1) cancel + bounded synchronization**」（构成：CAS 锁外 + Gate ×1 + ≤2 定向 unpark；无扫描/遍历/分配/锁内 callback 析构）；锚观察者集合句（Owner 主 + Backup 备）；**overshoot 合同条目**（B_obs/B_duo/CAP 五条，无「最终会醒」表述）；stop 虚假醒登记句更新 + 懒降级披露。非性能豁免：非劣门越界即优化或回退。
- **#109**：「锁外取消」明确为「不取 State 锁」；Gate ≠ State 锁；reclaim_gate 停靠面保持 + 新增 Gate 侧同形停靠测试义务。
- **rustdoc**：模块头双观察者段（INV-DUAL/B_duo/CAP 职责边界）、worker_loop 三臂 park 与分派序、drop/close 定向语义、锚观察者句、懒降级披露。
- **DAR**：MADR-lite 条目（被否决备选：全员超时/自晋升/周期哨兵各带理由；非劣门槛；重审触发 = ρ_b 超界或 idle 超预算）。

## 5. prereg 增补要点（交付清单 4；Y↔Z 配对，不改 prereg 本体）

| 指标 | 方法 | 闸 |
|---|---|---|
| idle CPU/哨兵节拍（全闲 + owner-busy-堆空两相位） | 探针差分密度；CAP 三候选档 | 冻结 FP-R52-1 |
| wake amplification（每 producer 操作 unpark 数，Armed/Busy 分层） | per-node 计数探针，停靠相位确定性分层 | 预期 ≤2/事件；Y 对照 |
| deadline overshoot（s1 owner 武装 / s2 backup 领取（callback 10ms/100ms 档）/ s3 锚传播） | 事件级时戳；**回调效果可见与 retire 落账为独立观察事件分别时戳**（flake5b 反哺） | s2 p99 ≤ B_duo×系数（FP-R52-2）且非劣 |
| Cancel/Register 尾延迟 | 锁外时戳 + 预分配环；12 blocks log-ratio 95% CI | **D-Z2 非劣门**：越界即优化或回退 |

统计纪律全继承（MDE_log=0.04879、INCONCLUSIVE 不计胜出、pilot 前置）；正式采数解锁 = 正确性门全绿 + 维护者验收 + 实现 SHA 回填。

## 6. 禁止事项自查（D-Z2/D-Z3/D-Z-loom）

Cancel O(1)：双醒零堆访问/零遍历/零分配/锁内无 callback 析构 ✔；锁序：零新嵌套（增行均 G⊃S 或顺序两段）✔；Gate 白名单：backup 臂时钟锁外取样、堆只读经既有嵌套段 ✔；槽表最小化：backup 为 Gate 内 id（非名册/非节点），WorkerNode 零新增字段，E3/D2/D3 同 CS 摘除（幽灵账=M-ZB-d 红），O(W) 驻留 churn 测试 + backup 探针断言，#87 spawn 语义不变 ✔；loom 不引入，停靠+案例表+mutation+CI 压力循环，不宣称穷举 ✔。

## 7. UNVERIFIED（一律视为未通过项）

CAP 默认值（FP-R52-1）；ρ_b 分布（B_duo 兑现实测）；停靠钩间指令级交错置信度（loom 缺位，案例表为终态）；T-ZB 停靠 flake 率（CI 压力绿窗）；W 极大双醒热点；无限 callback 长跑哨兵稳定性。设计闭合 ≠ 验证通过；PASS/FAIL 判定归审计方按交付清单 5 出具。

---

**章节→裁决条款映射**：D-Z1 五规则→§1（owner 优先=双醒序；有界 park=臂规则；callback 非上界=INV-DUAL②+B_duo；单 backup 原子交接=E1/E3/D2；timeout 可测量=臂规则+overshoot 条目）；退化条款→§3 尾；清单 1→§2；清单 2→§3；清单 3→§4；清单 4→§5；D-Z2→§6+§4；D-Z3→§6；D-Z-loom→§3/§6。现码锚（@cc27ef2 实测）：:718/:910/:976/:1127/:1232（通知站点）、:854（锚相）、:742（claim）、:564/:672（注册入口）、:279（spawn 注入缝）、:295-362（SettleGate 形态）、:1202-1205（join 重抛）、:58-67/:1240-1245（rustdoc 义务落点）。
