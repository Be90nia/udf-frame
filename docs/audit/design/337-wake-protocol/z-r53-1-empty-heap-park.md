# Z r5.3 修订 1/5：空堆臂规则重定与发布路径穷举（裁决 D-Z5.2-1 / 第三轮 §1 兑付）

**票**：#337 · 候选 Z r5.3 修订 · 纯设计文档 · 零产品码 / 零采数 / 零 benchmark / #52 与 #109 冻结正文不动
**裁决锚**：comment 7941539725（D-Z5.2-1）+ comment 7942364423 §1，逐字执行
**编号纪律**：r5.1/r5.2 已验收章节历史编号原样保留；本稿为独立修订稿，未列章节 = r5.2 原文延续；被修订处以「r5.3 修订：」标记。
**现码锚**：std-ext/src/scheduler.rs @ 881645e（产品面自 aedab60 起零变更，行号实测）。

---

## §1.1 新臂规则（裁决三条逐字兑付）

```text
d_b = next_pending_deadline()            // State 锁下读取，跳墓碑（:854 形态；tombstone 判定 SeqCst load :858-861）
timeout_b = match d_b {
    Some(d)  => d.saturating_sub(now_s), // max(0, deadline − now)：有界 park_timeout；饱和 0 = 已过期 ⇒ 立即醒重检
    None     => ∞,                       // 空堆：无限 park()，正确性依赖 sticky unpark 与 R3 通知完备性
}
```

- **R1（有 deadline）**：有最近有效 deadline ⇒ backup 按 max(0, deadline − now) 有界 park_timeout（裁决原文「park_timeout」句）。
- **R2（空堆）**：`next_pending_deadline() == None` ⇒ backup `park()`（无限期）。空堆没有待观察 deadline，无须周期醒检；唯一合法醒源 = sticky token（任何站点 unpark 先于 park ⇒ park 立即返回）。
- **R3（空堆→非空通知义务）**：任何能使有效 deadline 从无到有的**成功发布路径**，必须经 producer 通知协议（Gate CS：generation++ → unpark(owner) → unpark(backup)）唤醒当前 owner 与存在的 backup。
- **R4（漏通知处置）**：若存在「空堆但存在未被 producer 通知覆盖的未来有效 deadline」的真实路径 ⇒ 修复该发布路径（纳入通知站点），**禁止恢复周期轮询**（裁决原文）。

r5.3 修订：r5.2 §R5.2.0.2 的 `d_b=None` 有界哨兵分支、其常量规格与候选档位整体废除（删除清单 §1.4）；空堆行为由「周期醒检」改为「无限 park + 通知完备」。

## §1.2 发布路径穷举表（R3 完备性审计；裁决「Register 线性化点→通知点逐条对表」兑付）

堆条目唯一创建原语 = `heap.push`。全库检索实测：产品面 push 站点恰两处 = **:708（register）**、**:818（Every 周期重臂）**；reclaim 重建为本地 `kept.push` 后整体替换 `s.heap = BinaryHeap::from(kept)`（条目集 ⊆ 原堆，非堆上新增）；cfg(test) 直推不在产品合同面。

| # | 路径 | 堆效果 | 线性化点 | 现码通知点 | 空堆→非空？ | r5.3 判定 |
|---|---|---|---|---|---|---|
| P-A | register 成功（try_after :564 → register :672 → push :708） | 新增 PENDING 条目 | push :708（State CS 内） | unlock 后 notify_all :718 ⇒ Z P1′ 站点 1 | **是** | ✔ 已覆盖 |
| P-A-err | register 失败（AdmissionError::Full :700-704 / Err(Closed)） | 无堆变更 | — | — | 否 | 无义务 |
| P-B | **Every 重臂**（fire → 回调后复核 :812 → push :818） | 回调窗内堆可空（本条目已 pop，他条目可已 cancel 尽）⇒ push 使堆空→非空 | push :818（State CS 内） | **无通知**（现码 :822-823 注释「不 notify：重臂只会把 deadline 推后」） | **是（条件性）** | ✘ **漏通知路径 ⇒ §1.3 修复（Z 站点 4）** |
| P-C | reclaim>0（:930-976） | 仅删墓碑（kept ⊆ 原堆，且全为 PENDING 才保留） | 重建（State CS） | :976（reclaimed>0 才通知） | 否（墓碑在 next_pending_deadline 口径本不计入 ⇒ 有效性集不变） | ✔ 非空堆→非空；Z 站点 3 保留为锚传播冗余（保守），非 R3 依赖 |
| P-D | cancel 赢家（:1107 → retire CAS（:428 形态，锁外）→ epoch++ :1125） | 有效性删除（PENDING→CANCELLED） | CAS（锁外） | :1127 | 否（只消灭 deadline） | 无 R3 义务；锚变化传播义务归裁决 4（修订稿 4/5） |
| P-E | TaskHandle::drop :1157 → cancel_inner(false) | 同 P-D（静默取消；notify 在 emit 判断外 :1127 照发） | CAS | :1127 | 否 | 同 P-D |
| P-F | stop / WorkerHandle::drop（信标 :1215-1232） | 无堆变更 | 信标置位（State CS） | :1232 定向 | 否 | 无义务；Z P4′ 定向醒目标 |
| P-G | close :887 | 清空堆 + closed=true | closed 置位（State CS） | 广播 :910 | 义务消灭 | 无义务（close 后 register Err(Closed) 无 push；重臂复核 :812 摘除；INV-DUAL 义务消灭条款） |

**完备性论证**：有效 deadline 从无到有 ⇔ 出现 PENDING push 且 push 时 `next_pending_deadline()` 原为 None。push 站点穷尽 = {:708, :818}（grep 实测）；条目复活不存在（任务状态机单向 PENDING→CANCELLED/DONE，#58/#109）。∴ 候选仅 P-A（已通知）、P-B（漏通知）——恰一条漏通知路径，无第二例。

## §1.3 P-B 漏通知的成立条件与修复（R4 兑付）

**现码「不 notify」注释为何现架构成立、Z 集中观察下失效**：现码每个空闲 worker 自主计算 park 锚（去中心观测），重臂线程回循环即重采样——它自己就是观察者，他人无须醒。Z 集中观察（owner + backup 恰两观察者）下，重臂线程完成回调后按分派可能只是 plain waiter（owner Busy ∧ backup 已在 ⇒ E1 不触发）；若 backup 恰在**堆空窗**内武装（R2 ⇒ 无限 park），它睡到无限期，重臂产生的新 deadline 无人观察，直到 owner callback 返回才被 ④ 重检兜住——观测窗退化为「owner 剩余 callback 时长」且随 callback 无界（原周期哨兵曾掩盖此窗，废除后暴露）。

**确定性构造**（T-ZB2b 判别场景，修订稿 5/5）：owner A 执行长 Once 回调持住；backup B 领取已到期 Every 任务 T（P2b④：清账 + E3 提升 C + claim，堆转空）；C 经 handshake 于 H2 读得 None ⇒ 无限 park；B 回调返回 ⇒ 重臂 push :818（空→非空）；无站点 4 ⇒ C 不醒、A 不返 ⇒ T@next 滞留至 A 返回（无界窗）。修复后：重臂进站 ⇒ C token 醒 ⇒ H1-H5 重臂至 next ⇒ 窗闭合。

**修复条款（文档层，非产品码）**：P1′ 通知站点三 → 四：register :718 / **Every 重臂 :818** / cancel 赢家 :1127 / reclaim>0 :976。四站点同构（Gate CS 内 generation++ + ≤2 定向 unpark），唯 worker 侧站点（reclaim / 重臂——producer 即 worker 线程）加 **self-exclusion**：producer 自身 ∈ 目标时跳过该路 unpark（RUNNING 线程 unpark = token 置位无害但纯冗余；外部 producer 恒非 worker，不受此条）。额度：每站点 ≤2 定向 unpark 不变（修订稿 4/5 §4.4）；close 广播单独记账不变。

**成本披露**：重臂站点增量 = 每次 Every fire +1 Gate CS + ≤2 unpark（回调成本主导路径，非热路径）；#52 Cancel 合同零触碰；prereg M-R52-2 / M-R52-4 面扩重臂站点（修订稿 5/5 §5.3），尾延迟增量未测 ⇒ U-ZC-1（UNVERIFIED，如实保留）。

## §1.4 删除清单（概念整体废除；以章节号指认，本稿对被删概念零文本引用）

| 落点（r5.2 产物） | 删除内容 | r5.3 替代 |
|---|---|---|
| z-r52-design.md §R5.2.0.2 臂规则 | `d_b=None` 有界哨兵分支、常量规格段、被拒绝备选栏第③条 | §1.1 R1/R2/R3 |
| z-r52-design.md §R5.2.0.3 P2b「空堆节拍」段 | 周期节拍与 1/常量 记账 | R2 无限 park + 站点 4 |
| z-r52-design.md §R5.2.3.2 T-ZB2 断言(iii) | 哨兵节拍 wake 计数断言 | T-ZB2a / T-ZB2b（修订稿 5/5 §5.2） |
| z-r52-design.md §R5.2.5 U-ZB1 / U-ZB6 | 常量默认值采集项 / 哨兵节拍长跑项 | U-ZB1 删除；U-ZB6 改写（修订稿 5/5 §6） |
| z-r52-prereg-supplement.md M-R52-1 三档采集 / FP-R52-1 / §7 预算三档面积 / §7 未验证对应句 | 候选档位与冻结项 | M-R52-1 改写（判据 = 零周期醒密度）、FP-R52-1 删除（修订稿 5/5 §5.3） |
| z-r52-contract-amendment.md 修订 1-3 条目④⑤ | 堆空哨兵节拍条款、非锚兜底条款 | 两句式合同（修订稿 3/5 §3.2） |
| z-r52-for-issue.md 臂规则 / 测试表 / #52 条目 / rustdoc 各对应行 | 同上各处 | for-issue r5.3 版对应节 |

## §1.5 与裁决原文逐条对照

| 裁决句 | r5.3 落点 |
|---|---|
| 「有有效 deadline：按该 deadline 计算 park_timeout」 | §1.1 R1 |
| 「空堆：无限 park」 | §1.1 R2 |
| 「空堆变为非空的每条成功发布路径，必须通过 producer 通知协议唤醒当前 owner 和存在的 backup」 | §1.1 R3 + §1.2 穷举表 |
| 「若发现漏通知路径，修复发布路径，不得恢复周期轮询」 | §1.3（发现 P-B 恰一条；站点修复） |
| 「T-ZB2 改为验证空堆长期静止时没有周期醒来，以及空堆转非空时 producer 通知能唤醒并触发重采样」 | 修订稿 5/5 T-ZB2a / T-ZB2b |
| 「删除所有残留引用」（两轮裁决同旨） | §1.4 删除清单；本稿全文对被删概念零引用（验收 grep 证据见交付回执） |
