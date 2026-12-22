# Z r5.2 设计增量：Owner + 单 Backup Observer（维护者 D-Z1 强制形态）

**票**：#337 · 候选 Z 第五轮 r5.2 设计增量 · 纯设计文档（与 r5.1 同规格，增量章）
**输入**：维护者裁决 D-Z1/D-Z2/D-Z3/D-Z-loom（`audit-latest.md` 2026-12-22）；【PM】采纳承诺（#337 comment 7940689480）；基础文档 r5.1（`z-candidate-role-separated.md`，本文不推翻其任何已冻结章节，仅做明确标注的增量修订）；Flake5bDiag 反哺（读侧契约：回调效果可见 ≠ retire 落账，两观察面禁假设原子）。
**边界**：零产品码、零采数、零 cargo；#52/#109 冻结正文不动（修订草案独立成文 `z-r52-contract-amendment.md`）；prereg r4 本体不动（增补独立成文 `z-r52-prereg-supplement.md`）。
**本文兑付 audit-latest 交付清单 1–3**：1→§R5.2.1/§R5.2.2；2→§R5.2.3；3→合同修订草案（独立文件）；4→prereg 增补（独立文件）。
**诚实声明**：r5.1 残留窗 R-Z1 由本文机制**条件性闭合**（有非 owner 空闲 worker 时收敛为 B_duo 协议界；全忙时为劳动力界，与现状同窗非新增退化）——即 r5.1 §3.4 备选 B 经 D-Z1 的单观察者精化，非全员超时形态。

---

## §R5.2.0 机制规格

### R5.2.0.1 Gate 保护域扩展

r5.1 §2.1 `GateState` 增量两字段；`WorkerNode` **零新增字段**（backup 身份唯一事实源 = Gate 字段，见 M-R52-3）：

```rust
struct GateState {
    generation: u64,
    timer_owner: Option<WorkerId>,
    owner_armed: bool,               // [r5.2 新增] true ⇔ owner 已发布锚臂（可观察态）；
                                     // false ⇔ owner 存在但忙（Running callback）或转换中（未臂）
    backup: Option<WorkerId>,        // [r5.2 新增] 备份观察者；Some(b) ⇒ b ∈ waiters
    waiters: Vec<Arc<WorkerNode>>,   // r5.1 原样
    closed_g: bool,                  // r5.1 原样
}
```

新不变量（编号承接 r5.1 §2.1 系列）：

- **INV-BACKUP（成员约束）**：任意 Gate 线性化点，`backup = Some(b) ⇒ b ∈ waiters ∧ timer_owner.is_some() ∧ owner_armed == false`。全部赋值/清除在 Gate CS 内（与 INV-OWNER 同构论证：Gate 互斥串行化 check-then-act）。
- **INV-BACKUP-COVER（功能覆盖，选举方向）**：任意 Gate 线性化点，`timer_owner.is_some() ∧ owner_armed == false ∧ waiters ≠ ∅ ⇒ backup.is_some() ∨ timer_owner 处于有界转换`（有界转换 = 刚被任命未及首次 ④ State 复检的窗口；该窗口由转换方**协议强制**的 fresh-arm 饱和检查覆盖，见 §R5.2.2 臂 B′）。

**INV-BACKUP-COVER 的成立性逐点核对**（每个使前件成立的线性化点，后件在**同一 CS 出口**成立）：

| 前件成立点 | 机制 | 后件兑付 |
|---|---|---|
| E2：owner 领取时 waiters 为空 → 转 Busy（owner_armed=false） | P3′⑤/P2′④ | 同 CS 内 waiters=∅ ⇒ 前件不完整（∅ 表），无需 backup；首个 waiter publish 时由 E1 兑付 |
| E1：waiter publish 时 owner Busy ∧ backup=None | P2′⑥″ | publish + 选举同一 CS：publish 完成即 backup=Some(publisher) |
| E3：backup 节点被移出 waiters（stop/exit/claim/pop 继任） | P4′③/P6′③/P2b④/P6′② | 同 CS 内：若 owner Busy ∧ 余表 ≠ ∅ ⇒ 提升余表末位为 backup + unpark；否则 backup=None 且前件不再成立（余表 ∅）或 owner 可观察（armed/转换） |
| D1：owner 重新臂（armed=true） | P2′⑥′ | 同 CS 内 backup=None ⇒ 前件第二合取支失效，无需 backup |
| D2：交接 pop 到 backup | P3′④/P6′② | backup 身份移交为 owner（timer_owner=Some(v)），backup=None；v 转换覆盖 |
| D3：close 广播 | P5′④ | closed_g=true ⇒ 观察义务整体消灭（C-10 同族），backup 随表清扫=None |

**内存序标注总表**（r5.1 M-1..M-6 全部原样保留；新增行如下；**零新增原子量**）：

| 编号 | 访问点 | 序 | 理由 |
|---|---|---|---|
| M-R52-1 | `owner_armed` 读/写 | mutex 内普通 bool | Gate 互斥给出全序（M-2 同构）；读者全部在 Gate CS 内（P1′/P2′/P2b/E3） |
| M-R52-2 | `backup` 读/写 | mutex 内普通 Option | 同上；写点穷尽 = E1/E3/D1/D2/D3/P2b③⑤（全部 Gate CS） |
| M-R52-3 | backup 身份判定（醒后）`backup == Some(self.id)` | Gate CS 内读 | 不加 per-node 缓存（避免第二事实源/漂移面）；读路径已在 Gate CS，零额外同步代价 |
| M-R52-4 | backup 臂时钟取样 `now_s` | **Gate/State 双锁外**取样（C-12 纪律） | Clock 禁入锁内；`timeout = d_b.saturating_sub(now_s)`，饱和 0 = 已过期 → 立即醒重检（park_timeout 零时长语义） |
| M-R52-5 | E3 提升的 `unpark` | Gate CS 内 | sticky token（M-5）封 r→p 窗：被提升者若已醒/未 park，token 存续至其 park 立即返回（r5.1 §4.1 waiter 侧同构论证直接继承） |

**Gate 白名单增量**（r5.1 §2.1 白名单 + 以下三项，均在白名单原语族内）：`owner_armed`/`backup` 读写、E3 提升（pop 末位 + 槽位改写 + unpark）、producer 双 unpark。**无新禁区触碰**：备份臂计算不含 Clock（M-R52-4）、不含堆访问（d_b 经既有 Gate⊃S 嵌套段读取，:854 形态）、不含分配/析构/callback/IO。

### R5.2.0.2 备份臂 timeout 策略（上界值 / 配置面 / overshoot 合同换算）

**臂规则**（backup 进入 park 臂前，Gate 内定身份、锁外取样）：

```text
d_b = next_pending_deadline()            // Gate⊃S 段读取，跳墓碑（:854 形态，C-3 锚相复用）
timeout_b = match d_b {
    Some(d)  => d.saturating_sub(now_s), // now_s 释放 Gate 后锁外取样
    None     => BACKUP_ARM_CAP,          // 堆空：惰性哨兵节拍
}
```

- **`BACKUP_ARM_CAP`**：模块级常量（配置面 = 代码常量，与 TOMBSTONE_FLOOR/RATIO :206/:210 同先例；runtime 化为独立开关面，**待维护者确认**，默认不做）。默认值 ⧗FP-R52-1（候选 {1s, 10s, 60s}，由 prereg 增补 M-R52-1 的 idle-CPU 采集冻结；零预写数字）。
- **CAP 职责边界**：只承担①D-Z1 字面合规（堆空也按节拍有界醒检，禁无限纯 park）；②堆空期防御重检。**非锚缺陷兜底**：有有效 deadline 时直接臂到该 deadline，锚新鲜度由 P1′ 双醒保证（T-ZB5/M-ZB-f 钉）。
- **被拒绝的备选**：`arm = min(d_b, now+CAP)`（周期哨兵）——远 deadline 引入周期醒而无合同收益（臂到 deadline 即兑付 INV-DUAL；防漏醒归 mutation 面，判别力更强）。记录于 DAR 被否决备选栏。

**overshoot 合同换算**（供 `z-r52-contract-amendment.md` §anchor 条款与 prereg 增补引用）：

> **B_duo（backup 路径观察上界）**：owner Busy 期间某条目 e 到期（无生产者事件），若 backup 已臂至 deadline(e)，则 e 被领取的延迟 ≤ **ρ_b + C_gate + C_state + C_tomb + C_claim**。

| 项 | 界 | 界源 |
|---|---|---|
| ρ_b | clock 超睡 + ε_sample（锁外取样延迟） | U-Z2 同池采集（三平台 × 档位；r5 采数面）；结构上 ≤ owner 臂 ρ + 一次锁外取样 |
| C_gate / C_state | 一次互斥获取；持锁段 O(1) 原语步 | r5.1 §4.5a 同源（白名单/中毒恢复 lock :420 纪律） |
| C_tomb + C_claim | 墓碑跳过 peek/pop O(log n) + claim pop O(log n) | :854-870/:742 现码形态（r5.1 B_obs 表逐项平移） |
| （重选路径增量）E3 | + ρ_wake(token) + C_gate | M-R52-5 sticky token；被提升者醒后首 ④ 必经 |

**与 r5.1 B_obs 的关系**：B_obs（owner 路径，含 B_chain）原样保留；B_duo 是 backup 路径的**独立**上界——backup 自领取自执行，**无 B_chain 项**（不发生交接链）。两界在 INV-DUAL 证明中按观察者身份分派使用。

### R5.2.0.3 协议步增量（六路径修订；未列步骤 = r5.1 原样）

#### P1′ 生产者路径（register :718 / cancel 赢家 :1127 / reclaim>0 :976 三站点同构）

```text
P1′（增量步，r5.1 P1 的 ③-⑥ 扩展）：
  ③ lock_gate()
  ④ generation += 1
  ⑤ if let Some(owner) = timer_owner（句柄已发布）：owner.unpark()      // owner 优先（D-Z1 字面）
  ⑤′ if backup.is_some()：backup.unpark()                              // [r5.2] 锚更新传播（双醒上界 ≤2）
  ⑥ unlock_gate()
```

- **双醒必要性**：owner Busy 时 producer 事件只交付 owner token；若新注册 d′ 早于 backup 当前臂 d_b 而 backup 不醒，(d_b−d′) 窗内 d′ 无人臂守 → 违反 D-Z1。backup 于 Gate CS 可读 ⇒ 判定线性化无竞态。
- **成本记账**：Cancel O(1) 构成 = CAS + Gate ×1 + generation++ + **≤2 unpark**；零扫描/遍历/分配、锁内无 callback/析构（§R5.2.5 对表）。RUNNING 线程 unpark = token 置位（R-Z4 同口径）。

#### P2′ 统一 idle 协议（r5.1 P2 全量修订视图；`[Δ]` = r5.2 增量）

```text
P2′ idle_protocol(w)：
  ① lock_gate()
  ② if closed_g ∨ w.stop：unlock → EXIT（P6′）
  ③ if timer_owner.is_none()：timer_owner = Some(w.id)                // r5.1 原样（owner_armed=false 起）
  ④ State CS（Gate⊃S）：if top_ready：claim
       → 交接规则（先交接再执行，M-Z9 承重）：
           if waiters ≠ ∅：v = pop 末位；timer_owner = Some(v.id)；owner_armed = false
           if v 原为 backup：backup = None                             // [Δ] D2
           v.pending_role = OWNER；v.wait_slot = None（swap_remove + 修被移节点）；v.unpark()
           → unlock → run_callback（全锁外）→ 回循环顶
       else：d = next_pending_deadline（跳墓碑）
  ⑤ …（r5.1 原样）
  ⑥′ [Δ] 若 w 为（或将任）owner：owner 臂定稿：owner_armed = true；
         if backup.is_some() { backup = None }                        // [Δ] D1：懒降级（不 unpark，见下）
  ⑥″ [Δ] 若 w 为普通 publish（owner ≠ self）：
         if owner_armed == false ∧ backup.is_none()：                 // E1 选举（Gate 内 check-then-set 原子）
             backup = Some(w.id)                                      // 身份与入表同 CS
  ⑦ unlock_gate()
  ⑧ park 臂（三分）：
     - owner：park_timeout(d − now_s)                                // r5.1 原样
     - backup（⑥″ 当选，或 E3 提升醒后保持）：park_timeout(timeout_b) // [Δ] §R5.2.0.2 臂规则
     - plain waiter：park()                                          // r5.1 原样（其覆盖义务由 INV-BACKUP-COVER 归 backup）
  ⑨ 醒后回循环顶
```

**循环顶分派优先级**（r5.1 P2⑤ 的 pending_role 分派之上新增 backup 分派）：

```text
stop/closed → EXIT（P6′）→ timer_owner == self → owner 路径（P3′）
→ backup == Some(self) → backup 路径（P2b）[Δ]
→ wait_slot.is_some() → 已在表（懒降级醒来的旧 backup / token 假醒）：④ 重检后按 ⑥′/⑥″/⑧ 重决 [Δ]
→ 其余：pending_role 分派（r5.1 原样）→ fresh publish（⑥″）
```

- **懒降级披露**（D1 不 unpark）：旧 backup 醒后经分派第三支自降 plain；每 episode ≤1 次冗余醒（有界零领取，入 rustdoc 义务）。不选急降级：owner 每轮锚臂都触发会退化为周期互醒；懒降级频度 = episode 频度。

#### P2b backup 醒后路径（[Δ] 新增路径）

```text
P2b backup_wake(w)：                                    // 分派条件：backup == Some(self)
  ① lock_gate()
  ② if closed_g ∨ w.stop：→ P6′（P6′③ 自清含 backup=None + E3）
  ③ if backup != Some(self)：→ 分派第三支（已在表 plain 分支）          // 懒降级醒来的旧 backup
  ④ State CS（Gate⊃S）：
       if top_ready：
         backup = None；E3（owner_busy ∧ 余表≠∅ ⇒ 提升末位：backup=Some、unpark）   // 同 CS 原子交接
         → claim → unlock(State) → run_callback（w 以普通 worker 身份执行，不接 owner）
         → 回循环顶
     else：d_b = next_pending_deadline
  ⑤ if owner_armed == true：backup = None → 分派第三支（自降级；owner 已可观察）
  ⑥ 保持 backup → 回 P2′⑥′⑧ backup 臂（重臂 timeout_b）
```

- backup 领取**不改 owner 唯一性**（INV-OWNER 零触碰）；领取语义与 tick pop 同锁同形（:742）。「竞争领取」（D-Z1）= State 互斥下 claim 竞争，输者经各自 ④ 重检收敛，无饿死。
- **空堆节拍**：④ 无 ready ∧ owner 仍 Busy → 重臂 CAP；无限 callback = 恒定 1/CAP 哨兵（T-ZB2 钉；idle CPU 入 prereg M-R52-1）。

#### P3′ owner 醒循环（交接增量）

- ④ 交接：pop 到 backup 时 `backup = None`（身份随 pop 移交为 owner-transitioning；D2）。pop 到 plain waiter 时 **backup 保留**（覆盖 v 的转换窗 + 若锚事件先到，双醒打 backup 重臂——比清除多一层覆盖，清除省一次醒；保留的代价 = backup 在新 owner 臂后 D1 懒降级，≤1 冗余醒，与 D1 同账）。
- ⑤（waiters 空直接跑）分支定名 **E2**：`owner_armed = false` 显式置位后 unlock 跑 callback——这是 owner Busy 态的唯一入口（owner 领取时表非空必走交接，Busy-with-waiters 不可达，见 §R5.2.2 推论 C-1）。

#### P4′ stop（target）/ P6′ exit（三入口）

- P4′③：target==backup ⇒ 摘槽 + `backup=None` + **E3 原子重选**；target==owner（Busy）：信标照置（非中断），backup 覆盖至 owner 退位。
- P6′②（owner 退位继任）：pop 末位 v；**v 原为 backup ⇒ 身份原子移交 owner**（D2，D-Z1「接管/重新成为 owner」触发点）；v 为 plain ⇒ backup 保留覆盖 v 转换窗。表空 ⇒ owner=None（INV-BACKUP 给出 backup⊆waiters ⇒ 结构性无幽灵）。
- P6′③：backup==self ⇒ backup=None + E3。
- **panic 入口**（§4.5b L2/L3 handler）：P6′①-④ 含 backup 身份交接，沿用 u0-u6 拓扑新增 **ub 行**（handler Gate CS 内清账/重选+unpark），程序序先于 resume_unwind ⇒ 变更先于 panic 任何跨线程可观察点（u5 同形）。backup 自身框架步 panic：handler 交接后线程亡，覆盖已移交余表（T-ZB4）。

#### P5′ close

r5.1 P5 ④ 广播清扫 waiters 时**顺带 `backup = None`**（同一循环、同一 CS）；closed ⇒ INV-DUAL 各臂整体失效（义务消灭）。其余逐字保持。

### R5.2.0.4 选举/交接/退位线性化点登记表

| # | 事件 | 位置（Gate CS 内） | 原子性依据 |
|---|---|---|---|
| E1 | backup 随 publish 当选 | P2′⑥″（publish + 选举同 CS） | Gate 互斥 check-then-set；INV-PUBLISH 前置 ④ 不受影响 |
| E2 | owner 转 Busy | P3′⑤/P2′④-claim-empty | 同 CS 置 owner_armed=false；此时表必空（交接规则） |
| E3 | backup 移除即席重选 | P4′③/P6′③/P2b④ | 移除+重选+unpark 同 CS；sticky token 封 r→p |
| D1 | owner 臂降级 backup | P2′⑥′ | 同 CS：owner_armed=true ∧ backup=None |
| D2 | backup 随 pop 接管为 owner | P3′④/P6′② | 身份移交单 CS：backup=None ∧ timer_owner=v |
| D3 | close 清扫 | P5′④ | 广播循环内清账 |
| D4 | 懒降级自清 | P2b⑤/分派第三支 | worker 自醒自降，Gate CS 内读改 |

---

## §R5.2.1 状态机（三角色全形态迁移；五形态 = callback 返回 / stop / 自然退出 / panic / close）

角色全集（每 worker 恰一态）：`STARTING → OWNER_ARMED | OWNER_BUSY | BACKUP | WAITER_PLAIN | RUNNING_PLAIN | EXITED`。（OWNER_BUSY = r5.1 RUNNING-owner；BACKUP/WAITER_PLAIN = waiter 表内两态；RUNNING_PLAIN = 表外执行者。）

**五形态 × 角色迁移表**（每格：→ 目标态 ∣ Gate 动作 ∣ 覆盖承接）：

| 形态＼角色 | OWNER_ARMED | OWNER_BUSY | BACKUP | WAITER_PLAIN | RUNNING_PLAIN |
|---|---|---|---|---|---|
| **callback 返回**（回 idle 协议） | 不适用（未在跑） | → P2′：有 ready∧表≠∅ → 交接（变 RUNNING_PLAIN，owner=v）；有 ready∧表∅ → 保持 BUSY 再跑；无 ready → **OWNER_ARMED**（D1 降级 backup） | 不适用（未在跑） | 不适用 | → P2′④ 领取（臂C）或 publish：E1 当选 → **BACKUP**（臂至 d_b）/ plain → **WAITER_PLAIN** |
| **stop（定向信标+unpark）** | → 醒见信标 → **EXITED**（P6′② 继任 pop：v=backup 则 D2 身份移交） | 信标置位不中断；callback 返回后 → **EXITED**（同左继任） | → 醒见信标 → **EXITED**（P4′③/P6′③：E3 重选） | 同左（E3 仅在 owner Busy 时需要） | 信标照置；callback 返回后 → **EXITED**（无表务） |
| **自然退出**（循环顶见信标/关闸） | 同 stop 行 | 同 stop 行 | → **EXITED**（P6′③ 自清 + E3） | → **EXITED**（自清） | → **EXITED** |
| **panic（框架步；callback panic 归 L1 不入本表）** | unwind→L3 handler→P6′①-④（继任/D2）→resume_unwind→**EXITED** | Busy 态无框架步；panic 必发生在返回后（同 OWNER_ARMED 行） | handler：E3 重选 → resume_unwind → **EXITED** | handler 自清 → **EXITED** | handler 无表务 → **EXITED** |
| **close（Gate 广播）** | token → 醒见 closed_g → **EXITED** | callback 返回 → 醒见 closed_g → **EXITED**（D3：backup 已随广播清账） | 广播摘槽+unpark → 醒 → **EXITED** | 同左 | callback 返回 → 醒 → **EXITED** |

迁移完备性：每格唯一迁移族，无「未定义」格。**不可达态排除**：`OWNER_BUSY ∧ waiters≠∅ ∧ backup=None` 违反 INV-BACKUP-COVER；唯一成因入口 E2 在表空时成立，表非空领取走交接（M-Z9）⇒ 不可达（§R5.2.2 推论 C-1）。

---

## §R5.2.2 覆盖不变量 INV-DUAL（形式化 + 证明骨架）

### R5.2.2.1 形式化

> **INV-DUAL（owner+backup 双覆盖）**：任意 Gate 线性化点 λ，记 e* = 堆内最早有效 deadline 的 PENDING 条目（无则本不变量对 e* 空真），W_idle = 非 owner 的非 RUNNING worker 全体（waiters 表）：
>
> - **臂 A′（owner 武装）**：owner_armed=true ⇒ owner parked 且锚 ≤ deadline(e*) ∨ token 封闭的重臂转换（r5.1 §4.1 四落点原样）。
> - **臂 A″（backup 武装）**：owner_armed=false ∧ timer_owner.is_some() ∧ W_idle ≠ ∅ ⇒ 恰一 backup∈W_idle 已臂 `arm ≤ deadline(e*)` ∨ backup 处于有界重臂/重选转换（E3 提升后 ρ_wake+C_gate 内达；锚更新由 P1′⑤′ 双醒强制传播）。
> - **臂 B′（有界转换义务）**：owner 或 backup 处于 Gate CS / r→p 窗 / 醒后重检前，其协议强制重采样（sticky token 或 fresh-arm 饱和：park_timeout(≤0) 立即返回）先于任何再 park。
> - **臂 C（in-flight）**：某 worker claim→callback 间（State CS 内刚 pop），与 r5.1 同。
> - **条件句（劳动力界，诚实申报）**：owner_armed=false ∧ W_idle=∅（全部非 owner worker 忙）⇒ e* 的执行延迟 ≤ 剩余 callback 时长（劳动力可用性界，r5.1 §5 口径；**现状全员观测实现同窗存在**：全员忙时同样无人臂守，非 r5.2 新增退化）。
> - **双撤除排除**：不存在交错使臂 A′ 与 A″ 的持有者同时消失而覆盖无承接——owner 与 backup 的全部身份变更点（E1/E2/E3/D1/D2/D3）在 Gate 全序上串行，且每个变更 CS 出口处臂 A′/A″/B′ 重新成立或条件句如实接管。

与 r5.1 INV-COVER 的关系：臂 A′/B′/C 语义承袭三臂之 A/B/C；臂 A″ 新增；r5.1 臂 B 中「owner 忙 = 臂 B 延迟 ≤ 剩余 callback」在 W_idle≠∅ 时被臂 A″ **替换为 B_duo 协议界**——即残留窗 R-Z1 的条件性闭合。

### R5.2.2.2 证明骨架（逐形态；每步引用既有 lemma 或本文件新证）

**引理 D-串行**（新证）：身份账（timer_owner/backup/owner_armed）全部写点 = E1/E2/E3/D1/D2/D3/D4，全在 Gate CS ⇒ 任意两写点全序可比、无并发写窗（M-R52-1/2 + Gate 互斥，INV-OWNER 同构）。

**引理 D-传播**（新证）：owner Busy 期间任何锚变化（P1′ 三站点）⇒ backup token 已交付（⑤′）⇒ 醒后 P2b④ 重读 State ⇒ 臂新鲜。反例封闭：⑤′ 缺失则 (d_b−d′) 窗无臂守 → T-ZB5 红（M-ZB-f）。

**逐形态覆盖承接**：

1. **owner callback 期间到期**（T-ZB1）：E2 后首个 publish 触发 E1 → 臂 A″；到期 → backup 醒 → P2b④ claim → 臂 C。界 = B_duo；表空 → 条件句。
2. **owner 忙期间 stop(owner)**：信标非中断；返回后 P6′② 继任：pop 到 backup ⇒ D2 零断档；pop 到 plain ⇒ backup 保留覆盖转换窗（A″+B′）。
3. **backup stop/自然退出**（T-ZB3）：同 CS E3：余表≠∅ ⇒ 新 backup 臂（界 += ρ_wake+C_gate）；余表=∅ ⇒ 条件句。移除与重选同 CS（引理 D-串行）⇒ 无「双 backup/无 backup 空窗」中间态可被观察。
4. **backup panic**（T-ZB4）：handler ub 行先重选后 resume_unwind ⇒ 承接先于任何跨线程可观察点（u0-u6 继承）。
5. **close**：D3 清账 + closed ⇒ 义务消灭（C-10 同族）。

**推论 C-1（Busy-with-waiters 不可达）**：`OWNER_BUSY ∧ waiters≠∅` 的成因必经「owner 领取时表空」（E2），其后任一 worker 入表即 E1 选举 → INV-BACKUP-COVER 兑付 ⇒ 不存在「Busy ∧ 有表 ∧ 无 backup」线性化点。变异钉：M-Z9（交接缺失）在 r5.1 已红（T-Z4）；M-ZB-a（选举缺失）在 r5.2 由 T-ZB1 红。

**推论 C-2（双撤除排除，完备枚举）**：owner 覆盖撤除 = {交接（承接者 v 同 CS）、转 Busy（义务移交 backup 账/条件句/E1）、退位死亡（P6′② 同 CS）、close}；backup 覆盖撤除 = {退出/stop（E3 同 CS）、claim（P2b④ 同 CS）、接管为 owner（D2：以 owner 身份续）、owner 臂（D1：归还 A′）、close}。每事件承接动作与其触发同 Gate CS（引理 D-串行）⇒ 任何交错前缀上「双覆盖皆空 ∧ 义务存续」不可达。枚举完备性 = 写点穷尽（引理 D-串行）。

### R5.2.2.3 「两者不被同时撤除」的反例攻击记录（自查）

攻击 1（双 stop 并发）：stop 序 Gate 串行；owner 侧不中断、B 侧立即退 + E3 ⇒ owner 返回退位时 P6′② 再继任 ⇒ 任意时刻 ≥1 承接。非反例。
攻击 2（E3 提升者未醒窗）：= 臂 B′ 有界转换（强制 fresh ④ 先于任何 park，token 饱和兜底）⇒ 被 B′ 承接非撤除；其「有界」依赖 ⑦⑧ 间零调用纪律（r5.1 P-2 停靠钉同款，停靠面见 §R5.2.3 基建）。
攻击 3（无限 callback + 恒新 publisher）：旧 backup 醒后分派第三支重决，无漏醒；双醒窗 ≤ 1 episode，T-ZB2 钉冗余醒上界。

---

## §R5.2.3 交错测试与 mutation 规格（确定性构造 + 变异判据）

### R5.2.3.1 测试基建增量（cfg(test)；全部 SettleGate 形态平移，:295-362 先例；生产构建零残留）

| 件 | 形态 | 使用者 |
|---|---|---|
| `backup_elect_dock` | E1 CS 内停靠（持 Gate） | T-ZB1/T-ZB2 |
| `backup_reelect_dock` | E3 CS 内停靠（持 Gate） | T-ZB3/T-ZB4 |
| `callback_gate: mpsc` | callback 持住（r5.1 基建复用） | T-ZB1/T-ZB2/T-ZB5 |
| `backup_armed_count()` 探针 | Gate 内快照：`backup.is_some() as usize`（+ per-node 臂态旗，测试面） | T-ZB2/T-ZB3（恰一 backup 断言） |
| per-node `unpark_count` | r5.1 基建复用 | T-ZB3/T-ZB5 |

确定性声明：交错全部以**停靠点构造**（持 Gate 停车，非 sleep 竞速）；时界断言 = SystemClock + 有界窗（C-14 配对，禁虚拟钟+worker）；「GateClock 注入锚」兑付为注入 Clock 的锚点由停靠钩钉线性化序（确定性来自停靠非来自钟）。钩间指令级交错不可穷举的诚实边界承 r5.1 §10-6/D-Z-loom。

### R5.2.3.2 测试总表（deliverable 2 四场景逐项）

| # | 名称 | 构造 | 停靠/断言 | 判别力（变异 → 红） |
|---|---|---|---|---|
| T-ZB1 | **deadline 于 owner callback 期间到期**（headline） | owner A 领取（表空，E2）→ callback_gate 持住；B 入表（backup_elect_dock 验证 E1）；远锚任务 T@d；时钟越 d | 断言：T 在 [d, d+B_duo×系数] 点火（OS 时钟）；期间 owner 未返回（gate 仍持） | M-ZB-a（E1 缺失）→ T 滞留至 A 返回 → 红 |
| T-ZB2 | **owner callback 超长/无限** | 同 T-ZB1，但 A 的 callback 无限持住；堆空期 CAP 哨兵 + 中途注册 d′<d_b 早锚 | 断言：(i) d′ 界内点火（A 仍持住）；(ii) backup_armed_count 恒 ≤1；(iii) 哨兵节拍 wake 计数 ≈ 经历时间/CAP（上界断言，非精确） | M-ZB-a → (i) 红；M-ZB-h（双选举）→ (ii) 红 |
| T-ZB3 | **backup 并发 stop** | owner Busy 持住；waiters={B(backup), C}；stop(B) 与「注册早锚」在移除 CS 两侧交错（backup_reelect_dock 停 E3 前后两轮） | 断言：早锚界内点火（经 E3 继任）；B 界内退出；armed_count ≤1；E3 恰一次 | M-ZB-c（E3 缺失）→ 早锚滞留 → 红；M-ZB-d（不清账）→ 探针 INV-BACKUP 违约 → 红 |
| T-ZB4 | **backup panic** | B 于框架步（臂取样点 hook）注入 panic；waiters={C}；早锚任务在堆 | 断言：join(B) 重抛 payload 同一（:1202-1205 合同）；C 经 handler E3 接任 backup 并界内点火早锚 | M-ZB-e（handler 去 E3）→ C 永睡/幽灵账 → 红 |
| T-ZB5 | **锚更新传播（双醒）** | owner Busy 持住；B 已臂 d_b=远；注册 D=d_b−δ（早于当前臂） | 断言：D 在 [D, D+B_duo×系数] 点火，**不晚于 d_b**（证非「睡满旧臂」） | M-ZB-f（P1′⑤′ 缺失）→ D 迟至 d_b → 红 |

现码可行性：callback 持住 = `mpsc::Receiver::recv`（r5.1 §6.2 同款）；受控线程 = `SpawnFn`（:279，#87 不变）；due 注册 = `try_after`（:564/:672）；停靠 = SettleGate 平移。全部公开 API + cfg(test) 面。

### R5.2.3.3 mutation 清单（M-ZB 族；每条改坏→红→还原）

| # | 变异 | 红于 | 钉住的不变量 |
|---|---|---|---|
| M-ZB-a | E1 选举删除（publish 恒 plain） | T-ZB1/T-ZB2 | INV-BACKUP-COVER 选举方向 |
| M-ZB-b | backup 醒后不重读 State（直接重臂旧值） | T-ZB1（领取缺失红）+ 哨兵空转暴露 | P2b④ 强制重检（D-Z1「竞争领取」） |
| M-ZB-c | E3 重选删除（backup 移除即清账不提升） | T-ZB3 | 交接原子性/覆盖接续 |
| M-ZB-d | backup 移除不清账（幽灵 backup） | T-ZB3（探针 INV-BACKUP）+ T-ZB2（后续选举被幽灵抑制） | INV-BACKUP 成员约束 |
| M-ZB-e | panic handler 去 E3（直接 resume_unwind） | T-ZB4 | §4.5b ub 行承重序 |
| M-ZB-f | P1′⑤′ 双醒删除（只醒 owner） | T-ZB5 | 引理 D-传播（锚新鲜度） |
| M-ZB-g | backup claim 不清账不重选 | T-ZB3 变体（B 领取后第二到期滞留） | P2b④ 出口账目 |
| M-ZB-h | 双选举（E1/E3 不查已有 backup） | T-ZB2（armed_count ≤1 探针） | backup 唯一性 |

与 r5.1 M-Z8b 族的关系：M-Z8b-a/b/c 钉 **owner 身份轴**（panic 交接/醒后即观察/L2 出口）；M-ZB 族钉 **backup 身份轴**（选举/重选/传播/唯一性）。两轴正交（不同 Gate 字段、不同 Docking 面），合取覆盖双撤除排除的两侧变异面。结构性变异（无运行时红，如实登记）：锁序不变项由 r5.1 附录 C 承接（r5.2 无新嵌套）；Gate 白名单违规 = grep 闸。

### R5.2.3.4 退化条款登记（D-Z1 末句兑付）

证明责任在 §R5.2.2（C-1/C-2 + D-串行/D-传播）。若发现未枚举交错击穿 INV-BACKUP-COVER：**退化 = 全 waiter 有界重检**（r5.1 备选 B 本体：全员臂 timeout_b；改动局部 = ⑧ 并入 timeout_b + 撤 E1/E3）；发现即升级并在票面登记，禁以「罕见」降级、禁静默留空窗。

---

## §R5.2.4 与 r5.1 既有证明的合并表

| r5.1 章节 | r5.2 处置 |
|---|---|
| §2.1 Gate 结构/INV-SLOT/INV-HANDLE/INV-OWNER/M-1..M-6/INV-PUBLISH | 原样保留；新增两 Gate 字段 + M-R52 系（§R5.2.0.1）；E1 同 CS 于 ④ 纯度检查后，纯度线性化点不位移 |
| §2.1 INV-COVER 三臂 | **dual 重述为 INV-DUAL**（§R5.2.2）：A/B/C 承袭 + A″ 新增 + 条件句 + 双撤除排除；R-Z1 条件性闭合 |
| §2.2 P1-P6 / §2.3 状态机与 L-Z 线性化点 | 增量修订（P1′/P2′/P2b/P3′/P4′/P5′/P6′）；未列步骤逐字保持；线性化点集扩而不改（+E1/E2/E3/D1-D4） |
| §3.1-§3.3 精确化/反例/六窗 | 原样保留；窗 2 臂 B 延迟界在 W_idle≠∅ 时改由 B_duo 兑付（更强）；§3.2 反例历史有效性不变 |
| §3.4 R-Z1 + 三备选 | 备选 B 经 D-Z1 精化为本文机制，R-Z1 条件闭合（表空=劳动力界申报）；备选 A 被 P1′⑤′ 吸收（目标收敛为 backup，无路由面扩张）；备选 C 不采纳（协议面更大，B_duo 已闭合主窗） |
| §4.1-§4.4 四落点/唯一性/槽位/close | 原样保留；§4.1 waiter 侧同构论证直接覆盖 backup 臂（park→park_timeout 换元 + 饱和子情形）；无新锁面 |
| §4.5/§4.5a/§4.5b/§4.5c/附录 C | 原样保留 + panic handler ub 行 + B_duo 并列 B_obs（无 B_chain）+ 交错/锁序矩阵增 backup 行（**零新嵌套**，§R5.2.5）；u0-u6 零改 |
| §5 及时性 | 第 2 条劳动力界范围收窄为表空情形（口径收紧非矛盾）；其余原样 |
| §6/§7 T-Z/M-Z | 原样保留（T-Z11 语义不变：idle 返回者 ④ 先于 publish/选举，领取路径零改）；新增 T-ZB1..5 + M-ZB-a..h；两轴正交 |
| §8/§9 复杂度/通知矩阵 | Cancel/Register 构成更新（≤2 unpark）+ backup 行（臂/重检/重选 O(1)，空堆哨兵 1/CAP）；驻留不变（backup=Gate 内 8B id，非节点）；三站点行改「owner + backup（若在）」，义务集合不变，寻址粒度 +1 |
| §10-§13 UNVERIFIED/对照/风险/修订义务 | U-Z 系继承 + U-ZB 系（§R5.2.5）；R-Z1 行改「条件闭合，残余=表空劳动力界」、R-Z4 双醒微增；§13 由合同修订草案文件承接，本文零 diff |

---

## §R5.2.5 一致性自查与禁止事项对照表

**与 r5.1 零矛盾核对**：①全部行号锚复核仍指原语义（:718/:910/:976/:1127/:1232/:854/:742/:564/:672/:279/:295-362/:1202-1205 实测 @ cc27ef2，scheduler 产品面未变）；②P2′ 的 ⑥′/⑥″ 分拆不改变 ④ 纯度检查与 ⑦ 释放的相对序；③窗 3 义务衔接在 backup 保留策略下增强（双覆盖窗）非削弱。唯一口径收紧：§5-2 劳动力界收窄至表空情形——强化非矛盾。

**禁止事项对照表**（D-Z2/D-Z3/D-Z-loom 逐条）：

| 条款 | 要求 | r5.2 兑付 | 核对面 |
|---|---|---|---|
| D-Z2 Cancel O(1) | 禁同步扫描/重建 heap | 双醒不加堆访问（backup 字段读在 Gate，d_b 读在既有 ④ 嵌套段） | §8 账 + grep 白名单闸 |
| | 禁同步遍历 worker | 双醒目标 = O(1) 字段读，无遍历 | 同上 |
| | 禁分配 | 双醒无分配；E3 提升为既有 Vec 原语 | 同上 |
| | 禁锁内 callback/析构 | callback 全锁外原样；析构面零改 | 同上 |
| D-Z2 锁序 | 仅 Gate→State；禁 State→Gate | r5.2 零新嵌套（附录 C 增行均为 G⊃S 或顺序两段） | 锁序矩阵增行 |
| D-Z2 Gate 白名单 | 禁 Clock/heap 重建/分配/析构/callback/IO | M-R52-4 锁外取样；heap 只读经既有嵌套段；无新禁区触碰 | 白名单 grep 闸 |
| D-Z2 性能非劣 | 不豁免 | prereg 增补 M-R52-4 非劣门 + 超界即优化或回退条款 | prereg 增补 §5 |
| D-Z3 槽表最小化 | 仅协议参与 live worker；一 worker 一槽 | backup = Option&lt;WorkerId&gt;（Gate 内 id，非名册）；WorkerNode 零新增字段 | §8 驻留行 + T-Z10 增补断言 backup∈{None,live} |
| | 及时摘除 | E3/D2/D3 全 CS 内清账（幽灵账 = M-ZB-d 红） | 同上 |
| | 不改 #87 spawn 失败语义 | 注入缝 :279 原样；C-9 保持 | 合同草案 §4 |
| | O(W) 驻留 churn 证明 | T-Z10 原样 + backup 探针断言；驻留不随累计 spawn/exit 增长 | T-Z10 |
| D-Z-loom | 不引入 loom | 确定性停靠钩 + 交错案例表（§R5.2.3）+ 逐项 mutation + CI 压力循环；不宣称穷举指令级交错 | §R5.2.3.1 声明 |

**UNVERIFIED 清单**（继承 U-Z1..U-Z6 + 新增；一律视为未通过项，不得因设计闭合视为已验证）：

| # | 项 | 方法 | 解锁条件 |
|---|---|---|---|
| U-ZB1 | BACKUP_ARM_CAP 默认值 | prereg M-R52-1 idle-CPU 采集（1s/10s/60s 候选档） | r5 冻结 + 维护者确认 |
| U-ZB2 | ρ_b 分布（B_duo 实测兑现） | U-Z2 同池探针扩展（backup 臂 oversleep 档） | r5 采集 |
| U-ZB3 | 停靠钩间指令级交错置信度（含 E1/E3 双停靠） | 承 U-Z5（loom 缺位，案例表为终态） | D-Z-loom 口径永久有效 |
| U-ZB4 | T-ZB 系停靠 flake 率 | 承 U-Z6（CI 压力循环 + 界断言余量） | CI 连续绿窗 |
| U-ZB5 | 双醒在 W 极大的 owner 热点增量 | 承 R-Z4（RUNNING 线程 unpark = token 置位的实测复核） | r5 CX 系臂 |
| U-ZB6 | 无限 callback 下 CAP 哨兵的长期节拍稳定性 | CI 长跑循环（T-ZB2 变体入压力面） | 压力循环绿窗 |
