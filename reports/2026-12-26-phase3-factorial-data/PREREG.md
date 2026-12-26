# Phase 3 `C×P×B` 2³ 全因子预注册（采数前冻结）

冻结时刻: 2026-12-26（正式采数开始前）。基线: `69927f9ac3b98b75af88c19618e6d2cbb74bd6d6`（origin/main，含底座吞吐改造 + Min-Active 保底）。
权威口径: `reports/2026-12-25-issue-344-authoritative-status.md` §3.1–3.3 + #351 V4.0 §4.3 双表解释规则。
本文件 sha256 于冻结时写入 `PREREG.sha256`；冻结后禁改负载/阈值/轮数/停止规则。

## 1. 三因子与八臂

| 因子 | 关闭态（0） | 开启态（1） |
|---|---|---|
| **C** 类盆任务调度 | 产品默认 `ThreadPool`（闭包执行，主线基线成分） | `tiered_basin` Executor：`StaticWeightTier` + `BoundedStickyImmersion { max_batch_q: 32, max_slice_t: 1ms }`（与 Track R v2 冻结的 U2 臂逐字同参） |
| **P** 本类池对齐 | 1 个共享 `ObjectPool`（K 类混用） | K 个本类 `ObjectPool`（每类一个，尺寸/上限同共享池单类份额） |
| **B** 预算保底 | `ObjectPool::with_shared_byte_quota(Arc<ByteBudget>)` 先到先得 | `ObjectPool::with_tiered_byte_quota(Arc<TieredByteBudget>)` 每类 participant reserve + 共享 elastic（reserve 布局规则沿用 small-mem PoC：`floor(total*pct/size)*size`，pct=[25,15,10] 按 K=3 类映射，余量入 elastic） |

八臂 = 全组合：`C0P0B0`（老架构主线基线）、`C0P0B1`、`C0P1B0`、`C0P1B1`、`C1P0B0`、`C1P0B1`、`C1P1B0`、`C1P1B1`。
关闭态纯净度：每臂只挂其因子对应类型；C0 臂热路径无 tiered_basin 代码、P0 单池无分类分片、B0 无 Tiered 账本。B 仅作用于对象池字节账本，C 仅作用于调度器——两者天然正交。
`held<=total` 零违反、完成守恒（completed==N/类、零丢零重）为全臂硬断言，任一违反 = 该 cell 判 FAIL 并停报（产品 bug，不进统计裁决）。

## 2. 负载（5 场景 × W∈{16,4}，K=3 类，采样前冻结参数）

| id | 场景 | 关键冻结参数 |
|---|---|---|
| L1 | 常态混合 | N=36000/轮，类占比 [40,35,25]%，工作集=每任务借 1 个本类对象做真实读写（copy+checksum，无人工轻 touch），对象预算 64 MiB（>峰值需求） |
| L2 | 悬殊轻重 | 重类（大对象+重工作量）占比 5%、轻类 60%/35%，总工作重轻比 ≈5:1；预算 64 MiB |
| L3 | 紧内存争抢 | 总预算 8 MiB < 峰值需求（真实驻留压力），持续超额申领；**成立判据只打基线 B0 臂**：该 pair 内 B0 臂 `dropped_overflow>0`（§3.2）；≥12 个有效对，最多扩到 24 对，凑不满 = 该 cell `INCONCLUSIVE` 停手 |
| L4 | 紧内存非争抢 | 同 8 MiB 小预算但需求低于预算（测保底账本固定成本，预期 NO_DIFF）；`dropped_overflow` 预期全臂 0 |
| L5 | S5 无类局部性负对照 | 全类共享同一只读 256KiB 缓冲 + 统一轻 touch，消除类间工作集差异；**含 W=4 工况** |

任务内部工作量：轻 20µs、中 80µs、重 300µs 档（spin 校准），L1 混比 [50,35,15]%，L2 重类占工作量 5:1。对象尺寸沿用 small-mem 三档 [16KiB, 64KiB, 256KiB]。
每臂独立子进程运行；进程内先跑 1 轮预热（不采数）再进入采数轮。

## 3. 采样与统计（冻结）

- 每 cell（load×W）：16 采数轮，每轮 8 臂按**预生成平衡随机序**执行（轮内每臂恰一次）；臂间配对按轮下标。L3 按第 2 节停止规则最多扩 24 轮。
- 主指标：makespan → 吞吐；臂 vs `C0P0B0` 的配对 log-ratio，**2000 次 bootstrap 95% 百分位 CI**；`S_FASTER` iff CI_high<0.97，`S_SLOWER` iff CI_low>1.03，否则 `NO_DIFF`。
- 效应口径（全因子）：因子主效应 = 含该因子=1 的 4 臂几何均值 / =0 的 4 臂几何均值（按轮配对）；二阶交互 = 比值 of 比值；三阶同理。全部给 bootstrap CI。
- 护栏指标（每臂每轮全采）：每类 ready p50/p95/p99/max、最老 ready 等待、最大连续未服务 dispatch、换盆次数（C1 臂）、`cache_hit_rate`/`constructed`/`dropped_overflow`、峰值逻辑驻留 held、close/join 收敛时间。RSS 采集在 Windows 子进程模型下不做过头工程，**预注册明示省略**，以逻辑字节账本为内存护栏（`held<=total` 硬断言）。
- 机器纪律：PM 独占窗口采数；每轮前后 `tasklist` 校验 cargo/rustc==0，发现重叠轮丢弃重采并计入台账。

## 4. 裁决门（冻结）

- **表 1（P 与 B 主效应，独立裁决）**：
  - G-P（真实消费 L1/L2）：P 主效应 `S_FASTER` 且全护栏绿 → 产品推荐「启用本类池」；`NO_DIFF` 或 `S_SLOWER` → **明确写「不要启用本类池」**（§3.1 不为凑数强推）。
  - G-B（L3 争抢 + L4 固定成本）：L3 内 B 主效应改善（`dropped_overflow` 下降、`cache_hit_rate`/吞吐/p95 至少一项 `S_FASTER`）且 L4 `NO_DIFF` → 推荐「仅紧预算争抢场景启用」；L4 出现 `S_SLOWER` → 如实写固定成本超预期并限定。
- **表 2（C×P×B 交互项产品推荐——C 的 Gate 已 PASS，本表允许给出）**：
  - C 主效应在 L1/L2（P1 真实局部性配置）`S_FASTER` → 支持类盆推荐面；交互项（C×P、C×B、C×P×B）按 CI 给「叠加是否有额外收益」结论。
  - **S5 负对照（含 W=4）**：C1 vs C0 若 CI_low>1.02（显著 ≥2% 回退）→ 该配置写明「不推荐、保留默认 FIFO」（阈值冻结为 1.02，观察后不得改）。
- 分层组合建议允许（如「C 推荐、P 不推荐、B 仅 L3」），**禁止**强行输出全开默认栈；全因子数据仍完整披露。

## 5. 产物

- 原始 CSV/JSON：`verify/2026-12-26-phase3-factorial/results/`；汇总与裁决：`reports/2026-12-26-phase3-factorial.md`；
- 回写 #344（状态表 Phase 3 单元格 + 结果评论）与 bd 对账票；历史记录一律不删改。
