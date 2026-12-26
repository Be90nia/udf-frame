# Wave 1 B 账本形态消融正式报告（T0/T1/T2）

**日期**：2026-12-26 · **基线**：PR #359 合并内容（`7412da8` merge；代码证据链 a77f76d 全绿 CI 含 macOS → 75092b3 仅 docs/tests → baadd88 空提交 → d929502 冲突解）
**预注册**：`PREREG.md` sha256 `fb9fbc76389fb87dc84a1f66cc680c77f203f5def2878c6cad286ff0de33b876`（采数前冻结，未改动）
**配置**：Phase 3 C0P0B1 产品形态口径（P0 单共享池、单 participant、reserve 25%、elastic 开、默认 ThreadPool）；负载 L3/L4 × W∈{16,4} 照抄 Phase 3；每格 16 干净轮（3 臂平衡轮转、cargo/rustc 重叠剔除）；机器独占窗口采数。

## 裁决：**KEEP_T0 —— T1/T2 均不替代现状**

| cell | M1(T1) makespan | M2(T2) makespan | M1 tp | M2 tp | 关键护栏 |
|---|---|---|---|---|---|
| **L3_W16（热争抢主格）** | 1.022 [0.974,1.095] NO_DIFF | **1.102 [1.054,1.181] S_SLOWER** | 0.978 NO_DIFF | **0.908 S_SLOWER** | peak/total=1.000 三臂 |
| L3_W4 | 0.996 NO_DIFF | 0.976 [0.968,0.985] NO_DIFF | 1.004 NO_DIFF | 1.025 [1.015,1.034] NO_DIFF | 三臂 1.000 |
| L4_W16 / L4_W4 | 全 NO_DIFF | 全 NO_DIFF | 全 NO_DIFF | 全 NO_DIFF | dropped 恒 0 |
| held_read_ns_per_op | 0.96–1.00 REPORT | 0.88–1.04 REPORT | — | — | 观测冷路径，无门 |

1. **T2 在热争抢主格显著回退**（L3_W16 makespan +10.2%、吞吐 −9.2%、dropped/constructed 同向恶化 1.136——复用率变差）。
2. **T1 全格 NO_DIFF**——无可重复净收益，按设计裁决规则保留 T0（「不为优化引入无收益复杂度」）。
3. **ESCALATE_GATE2 标签的来历与否定**：自动裁决因 L4_W4 的 held_read 1.044 [1.000,1.139]（CI 恰不含 1）触发升级——该指标是 PREREG 明定的 REPORT-only 冷路径观测（静息 100k 次 held() 读），4% 差异属边缘噪声；热路径主判据（L3_W16 S_SLOWER）已直接否决 T2。**实质裁决 KEEP_T0，无 Gate 2 复采必要**。
4. **机制假说（未验证，不作结论）**：T2 移除全局 `held` CAS 后，相邻未对齐的 `reserved_held` 槽位（已知伪共享，代码注释在案）承接了全部写流量；T0 的全局行弹跳可能客观上起到了串行化/节流作用。归未来 profile 票，不影响裁决。

## 与 C1 证明的关系

C1 证明（总量结构性封顶、GlobalCapFull 不可达）**完全成立**——三臂护栏 peak/total=1.000、M1/M2 每轮 `rejected_global_cap()==0` 结构性守卫全过。T2 输在性能而非正确性：**「数学上更少原子操作」≠「实测更快」**，这正是预注册消融（而非纸面推理）作为裁决权威的价值。

## 产物与保留

- 采数：`verify/2026-12-26-ledger-ablation/results-formal/`（4 格 × 48 行 rounds + 16 对 pairs + done 标记 + meta）
- 决策 JSON：同目录 `summary.json`/`tables.md`（含 ESCALATE 触发明细）
- harness 与 PREREG：同仓库归档（SHA256SUMS 入库）
- **LedgerMode API 处置**：PR #359 已合入 main 的 opt-in 面（默认 T0 零变化、测试全绿）作为诊断仪器保留；裁决=T0 为产品形态。若你拍板「无收益就撤」，可另开清理票移除公开面（默认路径本就零影响）。

## 采数环境与诚实披露

- 正式数据 100% 来自修复后二进制；此前两次启动即 panic（harness 参数键大小写 `n_L3` vs `n_l3`、L4 batch_bytes 键过度校验），**未采任何数据**，修复后 PREREG 与冻结参数零改动重跑。
- 机器独占窗口：cargo/rustc 进程 0 自检后开跑；全程 4.5 分钟。
- macOS：本次 PR #359 证据链中 a77f76d 的 CI 含 macOS 全绿（runner 实跑 27/27）——上一轮欠账在本链闭环。

## 下一步（按整改设计）

- **Wave 2（reserve 比例敏感性 0/20/50% 同比例矩阵）**：账本候选已定为 T0，按设计仅在 P0/C0 画像运行 D 矩阵；待你批准开工。
- Wave 3（padding/计数器分片/池路径）：仅当 profile 指向这些成本才逐项——本次 T2 伪共享假说若要追查，归此波。
- Wave 4：默认路径零回归终验（Default FIFO/ByteBudget/ObjectPool 与基线 NO_DIFF）。
