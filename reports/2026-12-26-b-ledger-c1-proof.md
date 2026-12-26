# B 账本 C1 数学/并发不变量证明（Wave 1 设计 Gate）

**日期**：2026-12-26 · **基线**：`c5fcd68` · **对象**：`skeleton-infra/src/tiered_budget.rs`
**结论**：**全局 `held` 的第二次 CAS 不是总量硬顶成立的必要条件**；总量上限由各来源账本静态容量之和**结构性保证**。T2（no-global-RMW）在正确调用下语义等价、`GlobalCapFull` 不可达。证明通过 ⇒ 授权实现 T1/T2 候选。

---

## 1. 构造期前提（tiered_budget.rs:193-248）

```
elastic_capacity = total − Σ_p reserved_bytes[p]          （构造期 checked_add + assert，:205-217）
0 ≤ reserved_bytes[p]，Σ_p reserved_bytes[p] ≤ total       （fail-fast panic 保证）
```

## 2. 认领路径逐分支分析（try_take_inner，:493-546）

每次 `try_take_for` 成功时**恰有一个**来源账本被 `fetch_update` 增 `n`：

- **Reserve 分支**（:499-520）：`reserved_held[p] += n` 受闭包过滤 `end ≤ reserved_limit[p]`（源顶）；成功后旧实现再 CAS `held += n ≤ total`。T2 移除第二步。
- **Elastic 分支**（:523-545）：`elastic_held += n` 受 `end ≤ elastic_capacity` 过滤（源顶）。
- **失败路径**：源 CAS 失败 ⇒ 不写任何账本、返回 `SourceQuotaUnavailable`；旧实现中全局 CAS 失败 ⇒ 回滚源账（:512-518/:538-543）。T2 无全局 CAS 可失败，回滚路径整体消失。

## 3. 核心定理（总量结构性封顶）

**定理 T1**：任意可达状态下（含并发瞬态），`Σ_p reserved_held[p] + elastic_held ≤ total`。

**证明**：每个成功认领使某来源账本严格增 `n`，且增后该账本仍满足其静态硬顶（CAS 闭包过滤）：

```
∀p: reserved_held[p] ≤ reserved_bytes[p]                  （不变式 I-1，CAS 硬顶）
   elastic_held ≤ elastic_capacity                        （不变式 I-2，CAS 硬顶）
```

两式相加：

```
Σ_p reserved_held[p] + elastic_held ≤ Σ_p reserved_bytes[p] + elastic_capacity
                                     = Σ reserved_bytes[p] + (total − Σ reserved_bytes[p])
                                     = total                ∎
```

线性化点说明：每笔认领在其**源 CAS** 处线性化；`I-1/I-2` 对每个原子独立成立（各自的单 CAS 即该账本的线性化点），求和不等式对任意交织的账本快照组合均成立（各账本值域是**逐点**不变的，与其它账本取值时刻无关——这是结构性封顶与「运行期守卫」的本质区别）。

**推论 T2**：旧实现的全局 `held ≤ total` 过滤在正确调用下**永不为拒**。反证：若某次全局 CAS 拒绝，则当时 `held > total − n ≥ total − n`；而 `held` 仅由已过源顶的成功认领累加（admit 源先于 held 的承重序，ADR §3.2 双不变式①），故 `held ≤ Σ源账 ≤ total`，与 `held + n > total`（n ≥ 1）矛盾。∎

**推论 T3**：T2 下 `RejectReason::GlobalCapFull` 不可达，`rejected_global_cap()` 恒 0（正确调用下）；公开枚举/计数器/`rejected()` 恒等式全部保留，仅计数恒零。

## 4. 回卷路径（give_back_for，:313-337）

- 每次回卷精确匹配成功认领的 `(participant, ClaimSource, n)`（调用方契约，:293-306）；`n==0` 短路。
- T2 下回卷只减**一个源账本**（`checked_sub` CAS，下溢 fail-fast panic）。旧实现的「先减 held 再减源、下溢回补 held」双步舞蹈在 T2 中**整体消失**（无全局步可失配），panic 语义保留：源账下溢 = 记账 bug，fail-fast。
- 回卷与认领交织：回卷使源账严格减 `n` 且不低于 0（checked）⇒ 不破坏 I-1/I-2；回滚/回卷后同源后续认领只会更严（宁严勿松，ADR §3.2 ②）。
- **panic/unwind**：T2 认领路径无「已写 A 未写 B」窗口（单账本单 CAS 原子完成），无半修改状态；回卷路径下溢 panic 前账本未改（CAS 失败不写盘）。
- **池侧闭环**：ObjectPool 槽位记录 `(participant, source)`（1 bit + tier 索引），drop/detach 回卷精确配对（ADR §3.3；Phase 3 harness 已验证 0 违反/0 泄漏）。

## 5. 并发场景覆盖清单（逐项）

| 场景 | 论证 |
|---|---|
| 同 participant 多 worker | `reserved_held[p]` 单原子 CAS 串行化；I-1 对该原子逐点成立 |
| 多 participant | 各账本独立原子；I-1/I-2 逐点求和（§3） |
| reserve/elastic 混合认领 | 每笔成功恰增一个账本；两分支互斥（reserve 成功即返回） |
| 回卷与新认领交错 | 回卷 checked 下溢保护；认领 CAS 读当刻真值；I-1/I-2 不被破坏 |
| 全部失败路径 | 源 CAS 失败零写盘；T2 无全局失败面 |
| panic/unwind | §4；无半修改状态 |
| usize 边界 | 全部 `checked_add`（构造 :205、源 CAS 闭包、`held()` 聚合 checked_add） |
| drop/detach 闭环 | 槽位来源标记精确配对；Phase 3 实测 0 泄漏 |

## 6. T2 观测面语义（必须文档化的 API 变化）

- `held()` / `available()`：从单原子 `Relaxed` 读（:377-386）改为 `Σ_p reserved_held(p) + elastic_held` 聚合（`checked_add`，禁止 `saturating_add` 掩盖账本错误）。**并发窗口内可能高估或低估瞬时实际占用（非线性化快照）；静息态精确守恒**；值域恒 `[0, total]`（定理 T1）。
- `ApproximateBudgetSnapshot.global_total_held`：改由来源账本聚合填充；「非事务快照、禁用于准入/正确性判断」的既有文档契约不变且得到更强支撑。
- 全仓使用扫描结论（2026-12-26，`c5fcd68`）：`held()/available()` 的全部产品消费点 = `objpool.rs:1536 metrics()` → `budget_snapshot()`（:2038-2043），**纯观测 API（文档明示 O(shards) 非热路径）**；无任何 admission/释放/生命周期逻辑依赖。其余消费点均为 `#[cfg(test)]` 静息点断言与 doctest（T2 静息精确 ⇒ 兼容）。外部调用者经 rustdoc + CHANGELOG 获知语义变化。
- `MAX_PARTICIPANTS = 64` ⇒ 聚合 O(P) 仅发生在显式读数，热路径零全局 RMW。

## 7. 验证计划（实现必须附带的判别测试）

1. 静息守恒：随机认领/回卷序列后 `held() == Σ reserved_held + elastic_held == 精确值`（T2 聚合精确性）。
2. 并发压力：多线程多 participant 混合认领/回卷，结束时三账本归零、全程零 `held() > total`（含 T2 聚合读数采样线程）。
3. 源顶判别：`reserved_bytes[p]` 边界 ±1、`elastic_capacity == 0` 死区、`SourceQuotaUnavailable` 分类不变。
4. `GlobalCapFull` 不可达钉：T2 下构造 Σreserve < total 且并发满压 ⇒ `rejected_global_cap() == 0`（变异测试：若实现偷偷保留全局 CAS 则该测试仍绿但 T0/T2 差异由消融基准裁决）。
5. 回卷错配 fail-fast：错误来源回卷触发下溢 panic（catch_unwind 验证账本未被破坏）。
6. `n==0` 全分支零账本触碰。
7. 池接线闭环：`with_tiered_byte_quota` T2 模式下 idle 归还/迁移片/drop/detach 对称扣减（复用 Phase 3 harness 断言组）。

## 8. 裁决

证明成立（T1/T2/T3 + 场景表无缺口）⇒ **授权按 §C2 实现 T1/T2**：`ByteBudget`、默认 `ObjectPool`、默认 `ThreadPool` 零改动；T0/T1/T2 同 harness、独立 commit/target dir、ABBA 配对采数；若消融显示 T2 无可重复净收益则保留 T0（不为优化引入无收益复杂度）。
