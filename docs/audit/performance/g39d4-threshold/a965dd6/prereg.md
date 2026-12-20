# 预注册实验：#334 G39-D4 declared-kind hybrid 阈值（审计方重裁设计）

- 日期：2026-12-19；本文档在**任何配对采样开始前**定稿；采样开始后判据不得修改。
- 性质：纯测量任务，**零产品码**。三臂全部为 bench 本地实现（独立 cargo 工程，
  verify/2026-12-19-gaps/gh-334/bench/，自带空 `[workspace]`），禁 commit/push。
- 语义锚（只读参照）：`skeleton-infra/src/view/read.rs:473`
  `if kind != 0 && !decls.iter().any(|d| d.kind.0 == kind)`——miss ⇒
  `unknown_tags_skipped += 1` + `needs_resync = true` + 跳过该条目。锚文件在基线
  HEAD `a965dd62b46ba88b780476bc8ce8bfd250ca73b4` 处字节干净。

## 1. 三臂定义（bench 本地，语义复制锚）

- **linear（基线）**：逐条目 `decls.iter().any(|d| d.kind.0 == kind)`，`kind != 0`
  旁路分支照抄。分配 0。
- **set（无条件对照臂）**：扫描前一次性 `HashSet<u16>::with_capacity(decls.len())`
  + D 次 `insert`，逐条目 `contains`——即 #315 撤回的 NEW 形态复刻。其既有证据
  （wave3 gh-315-set 配对：9 门禁臂 +5.5~7.7% FAIL；(10k,4096) 18.67ms→309µs）
  以引用方式并入报告；本轮训练矩阵另采 set 臂数据。
- **hybrid（候选）**：路由谓词 `P(N,D): N×D ≥ T` 为真时走 set 路径，否则走
  linear 路径。T 为**标量整数**，由 §6 冻结规则从训练数据机械导出，经环境变量
  `GH334_T` 传入——**训练与门禁两阶段用同一 exe 字节**（T 是数据不是代码）。

### 1.1 隔离面声明（有效性前提，预注册如实声明）

本基准隔离 **membership 判定**（争议成本本体）：被计时体 = 逐条目 kind 提取 +
`kind != 0` 旁路 + membership 判定 + miss 计数/置位/决策记录。产品 `scan()` 的
seen-dedup、几何校验、段解码为**臂不变成本**，全部排除在三臂之外（同删同免）。
推论：本基准的比值是 membership 面的比值；产品整扫面比值被解码成本**稀释**
（稀释方向：回归被低估为更小百分比、收益同样被稀释）。#315 整扫数据作交叉锚：
本基准 (10k,4096) dense-linear 的 membership 耗时应与 18.67ms 整扫同数量级。

- 条目存储 `Vec<u16>`（kind 平铺）；decls 用真实 `skeleton::view::BindingDecl`
  （含 `path: &'static str` 胖指针，stride 24B 与产品一致——linear 扫 decls 的
  cache 形态保真）。`path` 内容不参与 membership（锚表达式从不解引用 path），
  置 `""`。
- 工作负载条目全部 `len != 0`、`kind != 0`（旁路分支存在于代码中但矩阵不含
  kind-0 条目——三臂同分支，不影响比值）。

## 2. D 口径（冻结）

**D = 原始声明数（decls.len()，重复 kind 计入）**；N = binding_count（条目数）。
理由：路由谓词必须 O(1) 可得——`decls.len()` 是切片长度免费可读；唯一 kind 数
U 需要 O(D) 去重扫描，代价等同建表本身，不可作谓词输入。U 只作为工作负载参数
（§4 dup1 臂覆盖 U=1 形态），不进谓词。

## 3. 矩阵与分层（70 组合全覆盖，禁小时级全跑）

- N ∈ {1, 16, 256, 1k, 10k, 50k, 65536}；D ∈ {1, 2, 4, 8, 16, 32, 64, 256, 1k, 4096}。
- **训练集（30）**：N ∈ {16,256,1k,10k,50k} × D ∈ {1,4,32,256,1k,4096}，workload
  = dense，臂 = {linear, set}，单轮单臂采样（训练用于定位交叉区，非门禁判读）。
- **held-out 集（40，不参与阈值选择）**：N ∈ {1,65536} × 全部 10 个 D（20 组）
  ∪ N ∈ {16,256,1k,10k,50k} × D ∈ {2,8,16,64}（20 组）。训练+held-out = 70 全覆盖，
  两集零交。
- **工作负载稳定面（G5）**：见 §7。

## 4. workload 定义（冻结；LCG=splitmix64，种子 = 0x9E3779B97F4A7C15 ^ (N*1000003 + D*1000037 + workload_index*7919)）

decls 基形：U = D，`decl_kinds[j] = j+1`（1..=D）。dup1 例外见下。

| workload | entries 构成 | 覆盖轴 |
|---|---|---|
| dense | 100% 已知，decl 下标 = lcg()%D（命中位置均匀，均值 D/2） | 交叉区定位正典 |
| first | 100% 已知，kind = decl_kinds[0] | 命中位置=首（linear 最优面） |
| tail | 100% 已知，kind = decl_kinds[D-1] | 命中位置=尾 |
| miss | 100% 未知（10000 + lcg()%5000，与 1..=4096 声明域不相交） | 全未命中 |
| sparse | 90% 未知 + 10% 已知（下标均匀） | 已知/未知比例 |
| hostile | 50% 未知 + 50% 已知（尾位置） | 敌意分布 |
| dup1 | 全部 D 条声明 kind=1；entries 全 kind=1 | 重复 kind 声明（U=1，产品 view_decls 真实形态） |

## 5. 指标

- **计时**：criterion median（ns/整次 membership 扫描）；ns/entry = median/N
  （分析期换算）。训练配置 sample_size=20 / measurement 1s / warm_up 300ms；
  门禁配置 sample_size=15 / measurement 800ms / warm_up 300ms；全部 --noplot，
  直接调用 exe（禁 cargo 触发重建），estimates.json 按 mtime ≥ 本调用起点取鲜
  （拒陈旧顶替），每调用条目数先验 = 1。
- **分配/内存**（probe 模式，非 criterion；全局计数分配器，批内 reset→work→read，
  峰值 fetch_max）：allocs、deallocs、bytes、in-flight peak、t_build（建表段）、
  t_scan（扫描段）、9 reps 取中位数、首 rep 弃。构建/扫描分段成本单独报告
  （票面要求「分别报告 Set 构建成本与扫描成本」）。
- **正确性**：每 (combo, workload) 三臂各跑一次，比对 unknown_tags_skipped、
  needs_resync、决策向量 FNV1a64 哈希——全等才算有效臂组；probe JSON 落盘。

## 6. 阈值冻结规则（采样前定死，机械执行禁调参）

1. 训练集采完后，对每组 (N,D) 算 `ratio = median(set)/median(linear)`。
2. `T* = 1 + max{ N×D : ratio ≥ 1 }`（set 落败或打平的组合中 N×D 的最大值 +1）。
3. **形状一致性检查**：若存在 set 获胜组合（ratio < 1）且 N×D < T*，则胜负区
   交错 ⇒ 判 **NO_STABLE_THRESHOLD** ⇒ 结论「维持线性」，门禁不跑（无候选可验）。
4. 若训练集无任何落败组合（T* 无定义）⇒ 策略退化为恒路由 set（T=0，等价无条件
   Set），照跑门禁——G1（小 D 非劣）预期按 #315 先例拦截。
5. 冻结 T 后写入 freeze.json（含时间戳与逐训练组合比值表）；此后禁改。

## 7. 门禁（票面五门映射；采样前定死）

臂选择公式（按冻结 T 机械执行，禁人工挑选）：

- **G1（票面门1：小 D 常见臂非劣）**：held-out dense 中 D ≤ 8 的组合：
  {n65536×d1, n65536×d2, n65536×d4, n65536×d8, n1×d1} ∪ 按 |N×D−T*| 最近边界取
  8 个 D≤8 组合（去重）。判据：每臂 hybrid/linear 逐轮比值中位数 ≤ 1.05。
- **G2a（票面门2：大 D 显著收益）**：routed-set 的 held-out dense 组合中 N×D
  最大的 4 个。判据：中位比值 ≤ 0.95 **且** 比值的 bootstrap 95% CI（1 万次
  重采样）上界 < 1.0；CI 跨 1.0 或中位 > 0.95 ⇒ 该臂不达标。
- **G2b（边界非劣）**：routed-set 的 held-out dense 组合中 |N×D−T*| 最近的
  4 个。判据：中位比值 ≤ 1.05（边界臂按定义收益趋零，只要求非劣；逐臂比值照报）。
- **G3（票面门3：held-out 达标）** = G1 ∧ G2a ∧ G2b（门禁臂本就全取自 held-out）。
- **G4（票面门4：alloc/bytes/语义合规）**：probe 判据——routed-linear 时 hybrid
  allocs == linear allocs（预期 0）；routed-set 时 hybrid allocs ∈ {1,2} 且 bytes
  与 set 臂差 ≤ 25%；全部 probe 组合三臂语义输出（unknown/skipped/resync/决策
  FNV）逐臂全等。
- **G5（阈值稳定性扩展判据，采样前声明）**：工作负载稳定面——组合 (a) =
  routed-set held-out 中 |N×D−T*| 最近 1 个 × 全部 7 workload；组合 (b) = 训练
  网格中 |N×D−T*| 最近 1 个 × {dense, first, dup1}。判据：每个 (combo, workload)
  臂 hybrid/linear 中位比值 ≤ 1.05。**G5 任一臂超 ⇒ 判 NO_STABLE_THRESHOLD ⇒
  维持线性**（阈值只在 dense 形态成立、在声明覆盖的分布形态翻车 = 不存在稳定
  阈值，票面明文此类结局维持线性）。
- **配对协议**：AB/BA 块级轮换（奇数轮先 hybrid 块后 linear 块，偶数轮反序），
  尝试 14 轮，**有效轮 ≥ 12** 方可判读；漂移哨兵：每臂跨轮中位数，单轮单臂偏离
  >30% ⇒ 该轮整轮无效；有效 < 12 ⇒ 相应门 INCONCLUSIVE。
- **票面门5**：G1∧G2a∧G2b∧G4∧G5 全过 ⇒ 「hybrid 达标候选（T=T*）——产品化归
  审计批准」（达标也只报候选）；任一不达或 INCONCLUSIVE ⇒ 「维持线性」，不升
  Perf，不宣称 D4 已完全优化；大 D 证据定性为已知性能边界。

## 8. 环境与元数据

Windows 10.0.26200 / i9-9900K / 32GB；toolchain pinned cargo +1.96.0（本机 stable
通道 ICE 前科，一律 pinned）；criterion 0.5.1（与 workspace 同版同 checksum）；
基线 HEAD a965dd6；锚文件与 bench 依赖 crate（skeleton）在基线处干净。已知噪声
面：同机存在并行代理（std-ext/fsx.rs 在途改动，不进本单测量面）——漂移哨兵 +
AB/BA 同会话交替吸收；逐轮 2s 间隔。criterion 产物根 = bench 工程 cwd 下
target/criterion（进程 cwd 解析纪律）。

## 9. 产物清单（全部留存本目录）

prereg.md（本文）、bench/（工程源码）、training/*.json+log、freeze.json、
gates/rounds/*.json+log、gates/pairs.csv、probes.json、judgment.json、
analysis.md、metadata.json、复现脚本（sample_train.py/freeze.py/sample_gates.py/
judge.py/probe_runner.py）、SHA256SUMS。

## 10. 采样记录

| 阶段 | 起止 | 结果 |
|---|---|---|
| 训练矩阵（sample_train.py，30 组合 × {linear,set}，dense，单轮单臂） | 2026-12-19 | 60/60 调用全 ok（training/*.json） |
| 阈值冻结（freeze.py，§6 规则机械执行） | 2026-12-19 | T*=200001，shape_ok=**False** ⇒ NO_STABLE_THRESHOLD（freeze.json） |

### 10.1 确认协议（冻结裁决后、确认采样前补记——本节不改变 §6 冻结规则与裁决）

NO_STABLE_THRESHOLD 的判定证据（同 N×D 胜负对立）目前为单轮 criterion 读数。为
将该判定加固到 ≥12 组 AB/BA 有效配对强度，跑**确认采样**（非门禁——无候选可验，
prereg §6.3 门禁不跑的裁决不变）：

- 枢轴组合（机械选取，禁人工替换）：n16_d4096（同 N×D 对立落败点 3.5141）、
  n256_d256（同 N×D 对立获胜点 0.4493）、n50k_d4（最大 N×D 落败点 1.7971）、
  n1k_d32（T* 之下最小幅度获胜点 0.9053）；workload=dense，臂={linear,set}。
- 协议：14 尝试轮，有效 ≥12（漂移哨兵 30%，整轮作废），AB/BA 块级轮换，
  配置同门禁档（sample 15 / 800ms / 300ms warm）。
- 判读：确认后逐点比值中位数 ±bootstrap 95% CI。若任一枢轴点比值跨 1.0
  （落败↔获胜翻转），以确认后比值机械替换该点重跑 freeze.py 形状规则再裁决；
  否则 NO_STABLE_THRESHOLD 维持。

### 10.2 确认采样执行记录（attempt3 判读，14/14 有效轮）

| 尝试 | 有效轮 | 处置 |
|---|---|---|
| attempt1 | 6/14 | 作废留档（本单自身失误：doc_probe 与 confirm 并行抢 CPU；哨兵正确拦截） |
| attempt2 | 11/14 | 作废留档（同机并行代理编译致 2 轮机器级慢化） |
| attempt3 | **14/14** | **判读采用**（无并发） |

attempt3 枢轴比值（median [bootstrap 95% CI]，n=14 配对/点）：

| 枢轴 | N×D | 比值 | CI | 判定 |
|---|---|---|---|---|
| n16_d4096 | 65536 | 3.5778 | [3.4275, 3.6635] | LOSE（CI 全 >1） |
| n256_d256 | 65536 | 0.4564 | [0.4393, 0.4727] | WIN（CI 全 <1） |
| n50k_d4 | 200000 | 1.9921 | [1.9497, 2.0145] | LOSE |
| n1k_d32 | 32000 | 0.9432 | [0.9206, 0.9667] | WIN |

对立在配对强度下成立，无枢轴点跨 1.0 ⇒ **NO_STABLE_THRESHOLD 维持**（§6.3）。
逐轮配对：pairs.csv（56 行）。门禁阶段未运行（无候选可验，§6.3 预注册路径）。
