# 分析报告：#334 G39-D4 declared-kind hybrid 阈值实验

日期：2026-12-19 · 基线 HEAD `a965dd6` · 全部数据在本目录（清单见文末）·
判据全部来自 `prereg.md`（采样前冻结）。

## 0. 结论（VERDICT）

**VERDICT: PASS（实验完成）——最终裁决「维持线性」。**

预注册阈值形式 `P(N,D): N×D ≥ T` 在训练数据上**形状一致性检查失败**
（freeze.py 机械裁决 `shape_ok=False` ⇒ NO_STABLE_THRESHOLD，prereg §6.3）：
同一 `N×D=65536` 上出现真实的胜负对立——`n16_d4096` set 落败 3.51×（建表成本
主导），`n256_d256` set 获胜 0.449×。对立在 14/14 有效 AB/BA 轮（4 枢轴组合 ×
14 配对）下确认：获胜点 CI 全 < 1（0.4564 [0.4393, 0.4727]），落败点 CI 全 > 1
（3.5778 [3.4275, 3.6635]）；更大 `N×D=200000`（`n50k_d4`）确认落败 1.99×，而
更小 `N×D=32000`（`n1k_d32`）确认获胜 0.943×。**乘积形式不存在稳定阈值**。

按 prereg §6.3 与票面明文：「若不存在稳定阈值，维持线性路径并将大 D 限定为
已知性能边界，不宣称已优化」。门禁阶段（G1/G2a/G2b）因无候选可验而未运行
（§6.3 预注册路径）；工作负载稳定面与 alloc/语义合规以 documentary 方式全量
采证（§4/§5），结果同样独立支持该裁决（见 §4：任何 (N,D) 二元谓词在
first/dup1 形态上 12~554× 回退）。

**D 口径声明（prereg §2 冻结）**：D = 原始声明数 `decls.len()`（重复 kind 计入），
N = binding_count；唯一 kind 数 U 只作工作负载参数，不作谓词输入（谓词须 O(1)
可得，U 需 O(D) 去重扫描，代价等同建表）。

## 1. 实验设置（细节见 prereg/metadata，此处只列关键）

- 三臂 bench 本地复刻锚语义（`read.rs:473`）：linear（逐字复制锚表达式）/
  set（#315 撤回形态）/ hybrid（路由谓词 + T 经环境变量传入，exe 字节全程不变）。
- 隔离面：membership 判定本体；seen-dedup/几何/解码为臂不变成本排除
  （prereg §1.1）。decls 用真实 `BindingDecl`（24B stride 保真 linear 扫描形态）。
- 训练矩阵 30 组合 × {linear,set}（dense）60/60 ok；判据冻结于采样前。

## 2. 交叉区与乘积形式的失败（核心证据）

### 2.1 同 N×D 胜负对立（模型自由的不可能性证明）

| N×D | 组合 | set/linear（确认后） | 判定 |
|---|---|---|---|
| 65536 | n16_d4096 | 3.5778 [3.4275, 3.6635] | LOSE |
| 65536 | n256_d256 | 0.4564 [0.4393, 0.4727] | WIN |
| 200000 | n50k_d4 | 1.9921 [1.9497, 2.0145] | LOSE |
| 32000 | n1k_d32 | 0.9432 [0.9206, 0.9667] | WIN |

同一 N×D 值同时存在 WIN 与 LOSE ⇒ 任何仅依赖 N×D 的阈值 T 必然把两者路由到
同侧 ⇒ 必错一侧。这不是噪声（CI 互不重叠、比 1.0 相距 8×）。
freeze.json：T\* = 200001（最大落败点 n50k_d4 的 N×D + 1），WIN 点
n256_d256（65536）与 n1k_d32（32000）均 < T\* ⇒ `shape_ok=False`。

### 2.2 逐 D 交叉区（训练矩阵，dense，观测性描述）

| D | N=16 | 256 | 1k | 10k | 50k | 交叉区 |
|---|---|---|---|---|---|---|
| 1 | 17.82 | 13.82 | 21.86 | 13.13 | 14.05 | 网格内不存在（set 恒败） |
| 4 | 12.61 | 6.70 | 8.08 | 2.28 | 1.80 | 网格内不存在（N→∞ 才趋 1） |
| 32 | 6.77 | 1.27 | **0.905** | **0.860** | **0.852** | N\* ∈ (256, 1000) |
| 256 | 3.76 | **0.449** | **0.239** | **0.201** | **0.199** | N\* ∈ (16, 256) |
| 1k | 5.10 | **0.325** | **0.122** | **0.065** | **0.039** | N\* ∈ (16, 256) |
| 4096 | 3.51 | **0.219** | **0.078** | **0.020** | **0.013** | N\* ∈ (16, 256) |

加粗 = set 获胜。胜区由 **D 主导**（D≥32 在 N≥1k 胜；D≥256 在 N≥256 胜），
边界是 N 的函数而非 N×D 的等值线——乘积形式结构性不适配。

### 2.3 成本结构（观测性拟合，不参与判定）

set 臂 ≈ c_ins×D + c_hash×N；linear(dense) ≈ c_cmp×N×D/2。两点估计
c_ins ≈ 12 ns/insert、c_hash ≈ 15 ns/contains（u16 + RandomState 小键 SipHash
实际成本）、c_cmp ≈ 0.5-0.9 ns/compare。推论：仅当 D 大到「逐条目线性期望
比较成本 > 逐条目 hash 成本」且 N 足以摊薄建表时 set 才胜——D≈1/4 的小词表
（含 #315 门禁臂的 D=1 常见形态）set 恒败，与 #315 配对结果（9 门禁臂
+5.5~7.7%）一致。

## 3. 阈值稳定性确认（prereg §10.1 协议，14/14 有效轮）

- 枢轴组合机械选取：同 N×D 对立两点 + 最大 N×D 落败点 + T\* 之下最小幅度获胜点。
- AB/BA 块级轮换 14 轮全有效（漂移哨兵 30% 零触发），每枢轴 14 组配对
  （≥12 达标）。逐轮配对数据 `pairs.csv`（56 行）。
- 三次尝试留档：attempt1 6/14 有效（**本单自身失误**：doc_probe 与 confirm 并行
  抢 CPU，哨兵正确作废；判读作废留档）；attempt2 11/14（机器级慢化插曲 2 轮）；
  attempt3 14/14（无并发）⇒ 判读采用 attempt3。

## 4. 工作负载稳定面（documentary，49 组合-workload × 3 臂）

doc_probe（`probes_doc.json`）：7 组合 × 7 workload × 3 臂，T=200001：

- **语义输出三臂全等**：49 组全部 FNV 决策向量 + unknown_tags_skipped +
  needs_resync 一致（无任何 mismatch）。
- **first/dup1 形态在任何 routed 点都是深回退**：
  - (10k,4096)：dense 0.016（62× 收益）但 first **14.66×**、dup1 **14.18×** 回退；
  - (50k,4096)：dense 0.017 但 first **18.68×**、dup1 **18.84×** 回退；
  - (16,4096)：first **554×**、dup1 **510×** 回退（linear 0.1µs vs set 51µs）。
  原因：重复 kind 声明 / 首位命中使 linear 逐条目 ≈1 次比较近乎免费，而 set
  仍付建表 + 逐条目 hash。**任何 (N,D) 二元谓词（不限乘积形式）都无法在该轴
  上稳定**——票面要求的重复 kind 声明覆盖直接否决 hybrid 族。
- dense/tail/miss/sparse/hostile 面上 set 无回退点（比值 0.0035~3.43，仅
  小 D 组合回退，与训练一致）。

## 5. alloc/bytes/peak（prereg §5，G4 证据面）

- linear 臂与 hybrid 未路由臂：allocs=0（membership 复刻零分配）。
- set 臂与 hybrid routed 臂：恒 **1 alloc**/scan；bytes/peak = hashbrown 表
  字节：D=1→40B，D=32→208B，D=256→1552B，D=4096→24592B（peak=表字节，批内
  reset→work→read）。set 构建/扫描分段：t_build 随 D 增长（D=4096 ≈ 48-119µs），
  t_scan 随 N 线性（含逐条目 hash）。
- 全部臂组语义输出（正确性面）逐臂全等（§4）。

## 6. 与 #315 证据的交叉核对

- 本基准 (10k,4096) dense：linear membership ≈ 11.4ms（probe）/ 训练 criterion
  同量级；#315 整扫基线 18.67ms——membership 是主导项，差值为解码等臂不变面，
  与隔离面声明一致。
- (50k,4096) dense：linear ≈ 71ms（probe）；set ≈ 1.2ms（57.8× 收益）——大 D
  收益证据再次成立，但其first/dup1 形态回退 18×（§4）且 D≤4 词表恒败（§2.2），
  「大 D = 已知性能边界」定性成立：**大词表场景的收益真实存在，但不构成可
  产品化的 hybrid 阈值**。

## 7. 票面五门映射（prereg §7）

| 票面门 | 映射 | 判定 |
|---|---|---|
| 门1 小 D 常见臂无超 MDE 回退 | G1 | 未运行（§6.3 无候选）；观测面：D≤4 set 恒败 1.8~21.9×，维持线性天然满足 |
| 门2 大 D 臂显著 ≥MDE 收益 | G2a | 未运行（无候选）；观测面：deep 胜区 50~75× 收益真实存在 |
| 门3 held-out 达标 | G3 | 未运行（无候选） |
| 门4 alloc/bytes/语义合规 | G4 | 臂面合规（1 alloc/0 alloc、语义全等），但无候选可装配 |
| 门5 任一不达 ⇒ 维持线性 | 判定规则 | **触发**：NO_STABLE_THRESHOLD（§6.3 形状检查失败）⇒ 维持线性，不升 Perf |

## 8. 残余与边界（如实申报）

- 训练矩阵单轮单臂（预注册训练协议）；判定关键点已用 ≥12 配对加固（§3）。
- c_hash/c_ins 为两点近似，未做系统拟合（判定不依赖常数，§2.1 模型自由）。
- attempt1 的 8 轮污染源于本单自身并行测量失误（哨兵拦截，留档自曝）；
  attempt2 的 2 轮慢化为同机并行代理编译插曲。
- kind=0 条目与 len=0 条目不在矩阵轴内（三臂同分支，不影响比值；prereg §1.1）。
- 产品整扫面比值会被解码成本稀释（回归与收益双稀释）；本判定方向（否定候选）
  不受稀释影响——稀释只会缩小表观差异，而对立差异已达 8×。
- 若审计方未来想测**非乘积形式**谓词（如 D 单阈值、或 dup-aware U 谓词）：
  本轮数据显示 D 单阈值同样被 first/dup1 轴否决（D≥256 的 dup1 形态回退
  14~18×）；U 谓词需 O(D) 预扫 ≈ 建表成本，预期无净收益——两者都需新预注册，
  本单不越权设计。

## 9. 产物清单

| 文件 | 内容 |
|---|---|
| `prereg.md` | 预注册（采样前冻结）+ §10 采样记录 + §10.1 确认协议补记 |
| `bench/` | 独立测量工程（Cargo.toml + src/main.rs；exe 字节全程不变，T 为数据） |
| `training/`（60 json+log）、`training_run.log` | 训练矩阵原始数据 |
| `freeze.json` | T\*=200001、逐组合比值、shape_ok=false、冻结时间戳 |
| `confirm/rounds/`（attempt3，14 轮全有效）、`rounds_attempt1/`、`rounds_attempt2/` | 确认采样原始轮（三次尝试全留档） |
| `confirm/judgment.json`、`judgment_attempt1.json` | 枢轴比值 + bootstrap CI |
| `pairs.csv` | 56 行逐轮配对（14 轮 × 4 枢轴，AB/BA） |
| `probes_doc.json`、`doc_probe.log` | 49 组合-workload × 3 臂 documentary 面 |
| `metadata.json` | 环境/commit/feature/噪声面元数据 |
| `sample_train.py`、`freeze.py`、`sample_confirm.py`、`doc_probe.py`、`sample_gates.py`、`judge.py`、`probe_runner.py` | 复现脚本（后两者为预注册门禁路径，本轮未触发） |
| `bench/target/criterion/` | 原始 Criterion artifacts（197KB，全留） |
| `SHA256SUMS` | 全部留存文件校验和 |
