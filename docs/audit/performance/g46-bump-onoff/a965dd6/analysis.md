# G46 (#333) analysis — AllocSite::bump on/off 配对测量

- 冻结 SHA: a965dd62b46ba88b780476bc8ce8bfd250ca73b4
- 采样：每 run 50 样本 × 固定批量（t1=4e6/t4=1e6/t16=4e5 bumps），per-sample ns/bump = times/FIXED_N
- 配对：12 轮 AB/BA（奇轮 On 先行，偶轮 On 收尾），mean log-ratio ± t(0.975,11)=2.201·SD/√12
- 分位数定义：p50 = 样本中位数；p95/p99 = nearest-rank 第⌈q·n⌉个次序统计量，sorted(ns)[min(int(math.ceil(q*n)), n)-1]（n=50 → p95=第48、p99=第50个）。prereg 未钉死分位数公式（仅列为次指标）；2026-12-21 按 nearest-rank 修正，原实现 int(q*n)-1 偏低一阶；修正仅影响下方各臂表 p95/p99 两列，主判读与 pairs.csv 不变。

## 主判读：On 相对 off 臂的增量（paired log-ratio，95% CI）

判定口径：INCONCLUSIVE ⇔ CI 跨 0（禁写零成本）。分辨率 = exp(log 半宽)−1，即本设计能以 95% 置信
检出的最小效应；预注册 MDE=5% 对照此列（效应本身全部 ≥56% ≫ 各自分辨率，判定不受分辨率影响）。

| config | 比对 | n | 增量点估计 | 95% CI | 判定 | 分辨率 vs MDE5% |
|---|---|---|---|---|---|---|
| t1 shared | On−S-off | 12 | +206.8% | [+189.0%, +225.6%] | OK | 未达(分辨率6.1%) |
| t1 shared | On−G-off | 12 | +229.6% | [+222.6%, +236.7%] | OK | 达 |
| t1 iso | On−S-off | 12 | +353.9% | [+304.3%, +409.5%] | OK | 未达(分辨率12.3%) |
| t1 iso | On−G-off | 12 | +386.2% | [+351.1%, +424.0%] | OK | 未达(分辨率7.8%) |
| t4 shared | On−S-off | 12 | +3711.2% | [+3051.6%, +4508.8%] | OK | 未达(分辨率20.9%) |
| t4 shared | On−G-off | 12 | +3727.4% | [+3137.1%, +4425.3%] | OK | 未达(分辨率18.2%) |
| t4 iso | On−S-off | 12 | +278.3% | [+251.9%, +306.6%] | OK | 未达(分辨率7.5%) |
| t4 iso | On−G-off | 12 | +332.0% | [+313.5%, +351.3%] | OK | 达 |
| t16 shared | On−S-off | 12 | +2421.9% | [+2231.6%, +2627.7%] | OK | 未达(分辨率8.2%) |
| t16 shared | On−G-off | 12 | +2376.4% | [+2164.5%, +2608.1%] | OK | 未达(分辨率9.4%) |
| t16 iso | On−S-off | 12 | +56.2% | [+51.8%, +60.7%] | OK | 达 |
| t16 iso | On−G-off | 12 | +56.9% | [+49.8%, +64.3%] | OK | 达 |

## 各臂 ns/bump（12 轮中位数几何平均）与吞吐

| config | arm | ns/bump | Mops/s | p50 | p95 | p99 (ns/bump, 轮中位中位) |
|---|---|---|---|---|---|---|
| t1 shared | on | 5.558 | 179.9 | 5.546 | 6.261 | 13.193 |
| t1 shared | soff | 1.812 | 552.0 | 1.755 | 2.020 | 2.136 |
| t1 shared | goff | 1.686 | 593.0 | 1.674 | 2.008 | 3.090 |
| t1 shared | rmw | 4.042 | 247.4 | 4.031 | 4.400 | 9.281 |
| t1 iso | on | 5.544 | 180.4 | 5.539 | 5.861 | 17.019 |
| t1 iso | soff | 1.221 | 818.7 | 1.161 | 1.284 | 1.855 |
| t1 iso | goff | 1.140 | 877.1 | 1.105 | 1.237 | 1.302 |
| t1 iso | rmw | 4.152 | 240.8 | 4.004 | 4.299 | 9.678 |
| t4 shared | on | 21.943 | 45.6 | 23.865 | 24.849 | 29.365 |
| t4 shared | soff | 0.576 | 1736.9 | 0.568 | 0.900 | 1.026 |
| t4 shared | goff | 0.573 | 1744.2 | 0.553 | 0.744 | 0.910 |
| t4 shared | rmw | 15.961 | 62.7 | 18.429 | 18.935 | 19.754 |
| t4 iso | on | 2.573 | 388.6 | 2.540 | 2.745 | 2.881 |
| t4 iso | soff | 0.680 | 1469.9 | 0.659 | 0.812 | 1.108 |
| t4 iso | goff | 0.596 | 1678.7 | 0.589 | 0.816 | 0.938 |
| t4 iso | rmw | 2.324 | 430.3 | 2.316 | 3.422 | 3.892 |
| t16 shared | on | 25.428 | 39.3 | 25.874 | 27.204 | 28.914 |
| t16 shared | soff | 1.008 | 991.8 | 0.980 | 1.168 | 1.238 |
| t16 shared | goff | 1.027 | 973.9 | 0.985 | 1.170 | 1.298 |
| t16 shared | rmw | 18.311 | 54.6 | 18.890 | 19.910 | 20.648 |
| t16 iso | on | 1.536 | 651.0 | 1.536 | 1.722 | 1.852 |
| t16 iso | soff | 0.983 | 1017.0 | 0.984 | 1.149 | 1.262 |
| t16 iso | goff | 0.979 | 1021.3 | 0.978 | 1.114 | 1.176 |
| t16 iso | rmw | 1.883 | 531.0 | 1.900 | 2.778 | 3.331 |

## 并发扩展（同臂同 mode，相对 t1 的 ns/bump 比值）

| arm | mode | t4/t1 | t16/t1 |
|---|---|---|---|
| on | shared | 3.95x | 4.58x |
| on | iso | 0.46x | 0.28x |
| soff | shared | 0.32x | 0.56x |
| soff | iso | 0.56x | 0.81x |
| goff | shared | 0.34x | 0.61x |
| goff | iso | 0.52x | 0.86x |
| rmw | shared | 3.95x | 4.53x |
| rmw | iso | 0.56x | 0.45x |

## 判读（按 #333 正典三则）

**① t1 稳定正增量（真实 consumer call shape，未内联部署面）**：
- t1 shared：On−S-off = +3.75 ns/bump (+206.8%, CI 远离 0)；On−G-off = +3.87 ns/bump (+229.6%)。
- t1 iso：On−S-off = +4.32 ns/bump (+353.9%)；On−G-off = +4.40 ns/bump (+386.2%)。
- 两级闸 load/branch 本身（S-off−G-off 差）在 t1 仅 ~0.06-0.09 ns/bump 量级；On 增量主体 = 
  `lock incq` RMW（对照 t1 RMW 臂 4.04-4.15 ns/op）+ 调用面恒定开销（配对中相消）。

**② 共享站点放大 = cache-line 争用（非算法）**：
- On shared 随线程放大：t1 5.56 → t4 21.94 (3.95x) → t16 25.43 (4.58x)；
- RMW 诊断臂同型放大：t1 4.04 → t4 15.96 (3.95x) → t16 18.31 (4.53x) —— scaling 与 On 共享臂几乎一致；
- off 臂共享读无争用（t4/t16 shared S-off 0.58-1.03 ns/bump，反而低于 t1 的串行链延迟）⇒ 
  放大主体是共享行上的 RMW 争用，不是两级 load/branch；算法本体增量（分离行）不随线程放大。

**③ 正典禁令遵守**：本票只测量；不写零成本（增量全部显著为正）；不直接建议 padding/sharding。

## 诚实备注（执行面偏差与限制）

- 固定批量偏离 criterion 原生自适应 iters（正典「每臂同迭代数」要求优先）；criterion 自报 mean/median 
  未采用，全部统计自 sample.json 原始 times 换算。
- 亲和为进程创建后毫秒级赋值（PS 5.1/7 均无 -ProcessorAffinity 形参），恒在 criterion warmup 前，
  计时区间全程钉住；t4 掩码 0xF 含 SMT 兄弟线程（2 物理核），粒度限制如实记录。
- RMW 诊断臂与 On 臂环内形态不同（RMW 同 crate 内联且 LLVM 8× 展开；On 为不透明 call/迭代）——
  RMW 只用于共享放大的形态对照（scaling 一致性），不用于绝对成本比较。
- 每样本含闸放行（Condvar notify_all）与 join 收尾的常数开销（~10-20μs/样本，摊到 bump 可忽略）；
  各臂同形，配对差分中相消。

## RMW 诊断臂（独立 Relaxed fetch_add，不作判定）

| config | ns/op |
|---|---|
| t1 shared | 4.042 |
| t1 iso | 4.152 |
| t4 shared | 15.961 |
| t4 iso | 2.324 |
| t16 shared | 18.311 |
| t16 iso | 1.883 |

## 反汇编/内联结论

- 调用侧（artifacts/asm/g46bench_loops.s）：三处 bump 循环每迭代恰一条 `callq AllocSite::bump`；bump 体（两级 load/branch + lock incq）未出现在 consumer crate ⇒ 跨 crate 未内联（无 LTO，= 仓内部署面）。
- 被调侧（artifacts/asm/alloc_site_bump_body.s）：`movzbl GLOBAL_ENABLED → je → movzbl 24(%rcx) → je → lock incq 16(%rcx) → ret`，与源码逐条吻合；状态分支逐 call 重判，LICM 提升/空环不成立。
- RMW 诊断臂同 crate 内联为 `lock incq`（LLVM 8× 展开），仅作原子参考。

## alloc/op

- artifacts/alloc_check.log：4 臂环内 allocs=0（deallocs=2/臂为线程收尾，随 t 非随 bump 数）。预期 0 成立。

## 判读说明

- INCONCLUSIVE(CI跨0) = 无法排除零增量（禁写零成本）；分辨率 >5% 仅意味着更小的假想差异不可分辨，
  不影响本实验各 ≥56% 效应的判定。
- 0.214 ns/bump 仅为本实验前 RMW 独占下界背景，不作本实验读数。
