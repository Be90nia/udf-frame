# Z r5.3 修订 4/5：双醒状态矩阵与并发竞态证明（裁决 D-Z5.2-4 / 第三轮 §4 兑付）

**票**：#337 · 候选 Z r5.3 修订 · 纯设计文档 · 零产品码
**裁决锚**：comment 7941539725 D-Z5.2-4 + comment 7942364423 §4，逐字执行（「不能用『producer 都会唤醒』代替顺序证明」）。
**输入依赖**：修订稿 1/5（站点 4 = Every 重臂）、修订稿 2/5（H1–H5 握手）；r5.1 引理 D-串行（身份写点 Gate 全序）由本稿 §4.2 引用。

---

## §4.1 状态维度与相位定义（裁决四轴逐字落形）

**owner（4）**：
- `O1` owner 空缺（`timer_owner=None`；由 P6′② 表空置空或初始态）
- `O2` armed（`owner_armed=true`，owner 睡于锚 ≤ 堆顶有效 deadline；空堆 = 无限 park）
- `O3` busy（owner 执行 callback，`owner_armed=false`）
- `O4` owner 臂握手窗（⑥′ 提交已过 Gate CS、尚未 park 的 r→p 窗，或醒后重臂窗；token 封闭，r5.1 §4.1）

**backup（5）**：
- `B1` absent（`backup=None`）
- `B2` present-unarmed（E1 当选，H1/H2 进行中，arm 未提交）
- `B3` arm handshake 后段（H3 已提交、未 park）
- `B4` armed（park_timeout(d_b) 或空堆无限 park）
- `B5` exiting-or-handoff（stop 目标化 / E3 / D2 / claim 进行中）

**scheduler（3）**：`S1` open；`S2` stop 已线性化（对某 worker 的信标已落）；`S3` close 已线性化（`closed_g=true`）。

**producer 相位（4；对四站点统一，定理 P-uni）**：站点结构恒为「State 提交 → Gate CS{generation++ → unpark(owner*) → unpark(backup*)}」（* = 存在且 ≠ producer，worker 侧站点 self-exclusion）：
- `PR0` State 提交前；`PR1` State 提交后、generation 更新前；`PR2` generation 更新后、unpark 前（同一 Gate CS 内）；`PR3` unpark 后。
**四站点**：register（push :708）/ Every 重臂（push :818，r5.3 新增）/ cancel 赢家（CAS）/ reclaim>0（重建）。

**结局代码**：`A` 覆盖成立（在臂观察者已臂且臂含当前锚，无需动作）；`T` token 强制重采样（sticky token 在途/已置，睡者必醒重采）；`R` 复核弃臂重采样（H3 见 gen≠g0 / 身份变更 ⇒ 弃 d_b 回 H1）；`C` 同 CS 承接（身份变更 Gate CS 内完成重选/移交/清账）；`B′` 有界转换义务（handshake/重臂必达，park 前强制重采样）；`L` 条件句（非 owner worker 全忙的劳动力可用性披露，非协议缺口）；`X` 义务消灭（closed）；`S` stop 定向承接。

**全序图（裁决点名顺序；现码行号为形态锚）**：

```text
Cancel:   TaskCell CAS(PENDING→CANCELLED, SeqCst, 锁外; retire :428 形态)
          → cancel_epoch.fetch_add(SeqCst, 锁外, :1125 形态)
          → Gate CS { generation++ → unpark(owner*) → unpark(backup*) }          [Z 通知段]
Register: State CS { 容量裁决 → heap.push :708 形态 } 释放
          → Gate CS { generation++ → unpark(owner*) → unpark(backup*) }
Rearm:    State CS { closed/PENDING 复核 :812 → heap.push :818 形态 } 释放
          → Gate CS { generation++ → unpark(owner≠self) → unpark(backup≠self) }  [r5.3 站点 4]
Reclaim:  State CS { cancel_epoch 快照 :934 → 重建 kept⊆原堆 } 释放 → 锁外析构
          → Gate CS { generation++ → unpark(owner*) → unpark(backup*) }          (reclaimed>0 才进站)
Observer: H1 Gate{身份/g0} → H2 State{d_b=跳墓碑最近有效 deadline} → H3 Gate{复核=arm 提交}
          → H4 锁外取样 → H5 park_timeout(max(0,d_b−now)) / park()(空堆)         [修订稿 2/5]
Wake:     token → 循环顶分派(stop/closed 最优先) → P2b④ State(Gate⊃S 既有白名单方向){ready⇒清账+E3+claim; 否则⇒H1 重臂}
```

锁序：producer 全部「State 释放后才取 Gate」（顺序两段，无 State→Gate 倒挂）；观察者 claim/E3 段 = 既有 Gate⊃S 白名单方向；handshake 全程无嵌套（修订稿 2/5）。

## §4.2 组合定理 P-comp（矩阵完备性的展开规则）

**定理 P-comp**：任意 Gate 线性化点 λ 的覆盖结论 = `Base(O,B)[PR] ∧ Overlay(S)`，其中 `Base(O,B)[PR]` 由 §4.3 的 20×4 实格表给出，`Overlay(S)` 为两条逐格机械展开规则：
- **OV-S2**：S2 格 = 同 (O,B,PR) 的 S1 结论，附加——若 λ 时刻覆盖持有者 = stop 目标 ⇒ 其退出由 P6′② 继任 pop（D2 身份移交 / plain 保留规则）或 P4′③/P6′③ E3 同 CS 承接（`S`）；非目标格不变。stop 对 owner 不中断（busy 照跑，返回后退位）。
- **OV-S3**：S3 格 = `X`（观察义务整体消灭；退出保证 = r5.1 P5/P6 面不变；close 后四站点无新义务：register Err(Closed) 无 push、rearm 复核 :812 摘除、reclaim 无墓碑、cancel 无观察义务）。
240 = 20×4 实格 + 40×4 规则展开，每格结论确定。

**定理 P-uni（相位语义站点无关）**：PR2 与 PR3 对 Gate 外观察者不可区分（gen++ 与双 unpark 同一 Gate CS，CS 内无他者可入 Gate；CS 外只能观察已完成 CS）⇒ 二者结论恒同；PR1 的结论仅依赖「观察者最近一次堆视图是否已含该提交」与「token 是否已置」，与站点身份无关。**方向注记**（按站点堆效果）：cancel 只消灭 deadline（锚后移）⇒ 旧臂早醒方向天然安全，PR1 窗无漏守；register/rearm 可使锚提前/从无到有 ⇒ PR1 窗依赖「T-待达」（producer 自身程序序必达，其 Gate CS = 白名单 O(1) 工作量、无等待点）；reclaim 锚值不变（墓碑口径）⇒ PR1 窗无影响。

## §4.3 完整状态矩阵（20 实格 × 4 相位；S2/S3 按 OV 规则逐格展开）

| O\B | B1 absent | B2 present-unarmed | B3 hs（已提交未睡） | B4 armed | B5 exiting/handoff |
|---|---|---|---|---|---|
| **O1 空缺** | PR0: L（e*∧全忙）∨ B′（回归 worker 循环顶自任）；PR1: 同 PR0（无目标可醒；回归 ④ 兜住，劳动力披露）；PR2/3: 同 PR0 | 不可达（INV-BACKUP：backup=Some ⇒ owner 存在） | 同左不可达 | 同左不可达 | 同左不可达 |
| **O2 armed** | PR0: A；PR1: T-待达（锚已变，owner token 随 producer Gate CS 必达）；PR2/3: T（owner 醒 ⇒ ④ 重采） | 不可达（D1 同 CS 清账；B 线程冗余醒 ≤1/episode 披露） | 同左 | 同左 | 瞬态 → C（P4′③ 同 CS：owner armed ⇒ 只清账不重选） |
| **O3 busy** | PR0: L（全忙）∨ B′（E1 窗瞬态）；PR1: 同 PR0；PR2/3: owner=RUNNING token 置位 ⇒ owner 返回即 ④ 重采（L 解除） | PR0: B′（handshake 必达；d_b 过期 ⇒ 饱和 0 立即醒）；PR1: 未过 H3 ⇒ R / 已过 ⇒ T-待达；PR2/3: T ∨ R | PR0: B′；PR1: T-待达；PR2/3: T | **PR0: A**（主覆盖格；e* 到期 ⇒ P2b④ claim；空堆 ∞ park 依赖站点通知）；PR1: A（H2 后于提交，视图新）∨ T-待达（H2 先于提交，臂旧）；PR2/3: T | PR0: C（E3/claim 同 CS 承接）；PR1-3: C ∨ T（承接者 E3 unpark 与 producer token 并达，均收敛于重采） |
| **O4 臂握手窗** | PR0: B′-owner（r→p 窗 token 封闭，r5.1 §4.1 原样）；PR1: T-待达；PR2/3: T | 不可达（D1 已清） | 同左 | 同左 | 同左 |

不可达格的判定依据：INV-BACKUP（backup=Some ⇒ owner 存在 ∧ ¬owner_armed）+ 引理 D-串行（身份写点全在 Gate CS）+ D1 同 CS 清账——三者在任意交错前缀上成立 ⇒ 不可达格无例外窗口。

## §4.4 双醒与 O(1) 记账（裁决「每种状态最多两次定向 unpark、无遍历、无无界反馈环」兑付）

| 入口 | 定向 unpark 目标 | 额度 |
|---|---|---|
| register（含空→非空） | owner*、backup* | ≤2 |
| Every 重臂（站点 4，r5.3） | owner≠self、backup≠self | ≤2 |
| cancel 赢家 | owner*、backup* | ≤2 |
| reclaim>0 | owner≠self、backup≠self | ≤2 |
| stop | 目标 worker ×1 | 非 producer 额度（定向信标） |
| close | 广播 O(W) | **单独记账，不纳入 producer 双醒额度**（裁决原文） |

- 无 worker 遍历：目标 = Gate 内 `timer_owner`/`backup` 两字段 O(1) 读；「owner 或 backup 正处于 arm handshake」**不进入**站点判定——站点只读瞬时事实，handshake 相位由 H3 复核与 token 兜底（修订稿 2/5 §2.4），判定面零扩张。
- 无重复无意义唤醒的无界反馈环：唤醒目标集合每事件恒为 {owner, backup} 恰两名册位；醒后动作 = 重采样/claim/退出，均不再触发站点（claim→callback 为用户代码，不入额度）⇒ 无自激环。close/stop 已线性化格：站点目标随清账自然消空（B1/O1 跳过），额度不增。

## §4.5 五点名场景逐项证明

### 场景 1：backup 在 Cancel CAS 前后读取 State
- **(a) CAS 先于 H2**：CAS(SeqCst) 线性化先于 H2 的 State mutex 获取 ⇒ mutex 全序 + SeqCst load ⇒ H2 的墓碑判定必见 CANCELLED ⇒ d_b 跳过该条目（:854 形态语义）⇒ 臂视图已含取消 ⇒ `A`。
- **(b) CAS 后于 H2**：d_b 可能含将取消条目 X ⇒ 臂在 d_X：backup 于 d_X 醒 → top 非 ready（墓碑）→ P2b④ 无 ready → 回 H1 重臂 next——**早醒方向安全**（cancel 只消灭 deadline，不产生新 deadline）；且 cancel 站点 Gate CS 无论先后必触发 `R`/`T` 重采。
- 结论：两向闭合；CAS→gen++ 窗内 backup 要么读新（a）要么被 token 打断/早醒安全（b）。**#109 账本独立性**：cancel_epoch 递增仍在 CAS 后锁外（:1125 形态原样）；Gate `generation` 为独立计数器，reclaim 触发判定只用 cancel_epoch−scanned_epoch ⇒ 互不污染（变异钉 M-ZC-d）。

### 场景 2：Cancel 已 CAS、尚未更新 generation，backup 完成 H3 复核并准备 park
精确交错：CAS(t1) → H3 过(t2, gen==g0) → park(t3) → epoch++(t4) → Gate{gen++, unpark(backup)}(t5)。
t2 读得 gen==g0 ⇒ cancel 站点 Gate CS 尚未跑（t5>t2）⇒ 提交有效；t5 ∈ PR2/3 ⇒ token 必达（producer 程序序，Gate CS 无等待点）：park 若在 t5 后 ⇒ 立即返回重采；若在 t5 前（已睡）⇒ 被 unpark 唤醒 ⇒ 重采（H2 重读见墓碑跳过）。**关键不变式（M-R53-5）**：unpark 紧随 gen++ 同 CS ⇒ 「复核过 gen 而失效未处理」的存活窗 ⊆ (t2,t5) 且窗内 token 必达 ⇒ 零丢失。变异红点：M-ZC-c（窗内吞 token）、M-ZC-d（断链，账本向）。

### 场景 3：Register 与 Cancel 并发且 reclaim 次序相反（State 提交序 ≠ gen 序）
设 push(D) 先于 CAS(X) 提交，但 gen 序相反（gen_cancel 先于 gen_register 线性化）。backup 臂提交时点四情形：
1. 臂先于两 gen：两 token 依次送达 ⇒ 两次重采，末次视图含全部变更 ⇒ 闭合（T）。
2. 臂介于 gen_c 与 gen_r：H3 若在 gen_r 前 ⇒ token(gen_r) 打断 ⇒ T；若在 gen_r 后 ⇒ H3 读得 gen_r>g0 ⇒ R 弃臂 ⇒ 回 H1/H2，此时 push 已提交 ⇒ 新鲜视图 ⇒ 闭合。
3. 臂后于两 gen：H2 视图含 D 且 X 已墓碑 ⇒ 臂即新鲜 ⇒ A。
4. 堆视图单值性：d_b = 跳墓碑后的最近有效 deadline，由 State mutex 串行化 ⇒ 无论 CAS/push 交错次序，H2 快照单值无歧义。∎ 每条站点失效独立满足「fresh-or-token」二支，多站点并发 = 二支逐站点复合，序相反不破坏。

### 场景 4：backup 在双醒期间 stop / 退出 / 接管
- **stop 信标已线性化（S2）**：backup 醒（token 或 :1232 形态定向醒）→ 循环顶 stop 最优先 ⇒ EXIT；其 backup 职责由 stop 线程的 P4′③ 或自醒线程的 P6′³ 完成同 CS E3 重选——两 Gate CS 全序串行，恰一者实际清账（先到者），后到者见账已清无操作 ⇒ 无双清/双选（引理 D-串行）。
- **handshake 中被 stop**：token 置位 ⇒ 提前醒 ⇒ H1/H3 复核见 stop ⇒ EXIT（无臂提交）；已提交（H3 过）未 park ⇒ stop 定向 unpark ⇒ park 立即返回 ⇒ EXIT。臂或未生效或立即失效，零悬挂。
- **接管（P6′② 退位 pop 命中 backup）**：D2 同 CS 身份移交（backup=None ∧ timer_owner=v）：睡者被继任 unpark 唤醒走 owner 分派；handshake 中者 H3 见 backup≠Some(self) ⇒ 弃臂 ⇒ 分派见 timer_owner==self 走 owner 路径。无双重身份窗口（单 CS 移交）。
- **claim 竞争**（backup 与 owner 返回并发领取）：State 互斥串行，输者重检收敛（r5.2 竞争领取语义原样）。

### 场景 5：close 与上述路径并发
- close 线性化前的一切站点/臂：P5′ Gate CS（closed_g=true + 广播清扫含 backup 清账）串行于全部身份 CS ⇒ 清账后无幽灵；已提交臂被广播 unpark 唤醒 ⇒ 醒见 closed ⇒ EXIT；handshake 各阶段复核见 closed_g ⇒ EXIT（H2 处于 State 内者由 mutex 串行获得清前/清后一致视图）。
- close 后四站点无新义务：register Err(Closed) 无 push；rearm 复核 :812 摘除；cancel CAS 仍可赢但无观察义务；reclaim 无墓碑（close 清堆 + scanned_epoch 对齐）。义务整体消灭 `X`；退出保证（join 重抛/Drop 合同）r5.1 P5/P6 面原样。
- close 与 stop 并发：循环顶 stop/closed 同优先级，先线性化者定退出原因，义务消灭等价。∎

**披露的残余窗（诚实申报，非新增强）**：producer 的「State 提交 → Gate CS」之间线程死亡（框架 bug 级）⇒ token 不达——现码同窗存在（register push→:718 之间），非 r5.3 新增暴露面；停靠面钉「两段间零可 panic 原语」，指令级线程死亡语义归 U-ZB3（UNVERIFIED 保持）。

## §4.6 与裁决原文逐条对照

| 裁决句 | 落点 |
|---|---|
| 「owner：armed/busy/arm handshake/absent；backup：absent/present-unarmed/arm handshake/armed/exiting-or-handoff；scheduler：open/stop/close 已线性化」 | §4.1 四轴逐字 |
| 「producer：…State 提交前/提交后 generation 前/generation 后/unpark 前后」 | §4.1 PR0-PR3 + §4.2 P-uni |
| 「完整状态矩阵，每格落线性化结论或明确重采样动作」 | §4.3（20×4 实格）+ §4.2 OV-S2/OV-S3（40×4 逐格展开） |
| 「TaskCell CAS→cancel_epoch→reclaim 改堆→Gate generation→owner/backup unpark 的顺序画清楚」 | §4.1 全序图 |
| 五点名场景逐项证明 | §4.5 场景 1–5 |
| 「每次 producer 操作最多两个定向 unpark、零 worker 遍历；close 广播单独计」 | §4.4 |
| 「owner/backup 处于 arm handshake 状态列入目标状态清单」 | §4.1 O4/B3 + §4.4（站点判定不含相位，零扩张） |
