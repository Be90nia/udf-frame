# 预注册单：#266 缺口 P3 —— G40-2 flush 策略分账配对（always/auto/never）

- 单 ID：2026-12-20-g40p3-flush-strategy
- 日期：2026-12-20（本文件在任何采样前落定；落盘后不可变——修正 = 新修订版，
  禁就地改写；验收「预注册先于采数」以本文件 mtime < raw/ 全部文件 mtime 为证）
- 执行：FinM2（性能岗，测量补证单，零产品码）
- 模板系：#333 同二进制状态臂配对纪律 + #335 G40/G41 判定序（P0-A 调和注）

## 冻结与隔离

- 产品冻结 SHA：`ee078abc4dee1c5419a312f42a08169f3397de33`（HEAD，主树当时含
  兄弟单在途改动，故用 `git archive` 快照隔离）；快照 = iso 目录
  `verify/2026-12-20-final/m2-iso/`，构建输入只来自该快照。
- 实验 TU：`m2-iso/skeleton-infra/benches/infra_g40_p3p4.rs`，SHA256 =
  `48bfce3422967d0689639669b0d56c150b093003d6a5fae161b1df6d98759cf6`（驱动强制
  断言）；iso `skeleton-infra/Cargo.toml` 增补 `[[bench]] infra_g40_p3p4`
  （required-features=["log"]，hollow-gate 纪律），SHA256 =
  `948a3d8a61baa6898e8bcc9d8829912b221e3e4a8e1d394f748f7aa02d57a149`。
- 独立 `CARGO_TARGET_DIR`（iso 内 target-bench）；bench 临时文件落 iso 内
  `target-iso/bench-logx-g40p3p4/`（相对包根 cwd 解析），主仓零污染。
- 工具链 `cargo +1.96.0`（pinned，禁 stable——本机 ICE 前科）。

## P-01…P-16（本面相关项）

- **P-01 G 组**：G40（日志落盘面）；缺口 = 台账 G40-2「无批量 flush 对照臂、
  无耐久档分账臂」（g40g41-266/report.md §三）。
- **P-02 logical_bench_id**：g40p3-flush；artifact 落
  `verify/2026-12-20-final/p3-flush/`（verify 派单路径，不入晋级流；晋级/改分
  归 PM）。
- **P-03 测量层**：infra（logx 文件层；三策略中两策略为产品现役/产品 API 形态，
  第三臂为无耐久契约地板对照）。
- **P-04 适用维度**：规 ✓（128B 行 ×64/iteration=8KiB 共模）、并 N/A（单线程
  ——策略轴本身不引入并发面）、竞 N/A、吞 ✓（Bytes 8192/iter 吞吐换算）、缩
  N/A、生 N/A、分 N/A。
- **P-05/P-06 OLD↔NEW**：不适用——本单是**同 SHA 状态臂配对**（#333 形态），
  非代码 OLD↔NEW。
- **P-07 唯一差异变量**：显式 flush 次数/iteration（64 / 1 / 0），字节与写入
  内容逐位共模。
- **P-08 隔离**：见上；三臂各自独立文件/根（line/ batch/ never/ 互不相交）。
- **P-09 环境**：Windows 11 x64（10.0.26200）/ i9-9900K 8C16T / rustc+cargo
  1.96.0 / 系统分配器（纯计时口径，无 CountingAllocator）/ features
  `--no-default-features --features log` / 默认 release profile（workspace 无
  [profile] 段）/ 机械盘 ST2000LM015。File::flush 在 Windows = FlushFileBuffers
  （逐行屏障语义的产品形态即「逐行 flush 到 OS」，G40.md 明文非 sync_all）。
- **P-10 workload/采样**：三臂每 iteration 恒写 8192B（64×128B）；固定批量
  （criterion iters 被忽略，gh-333 纪律）：N_always=64 / N_batch=192 /
  N_never=384 iteration 每样本；sample_size=20，warm_up=50ms，`--noplot`。
  每 invocation 写盘预算 ≈ 10/30/60MB（+warmup），全单 ≈1.5GB 封顶。
- **P-11 主指标**：per-op µs = sample.json times[i] ÷ 固定 N（自算；criterion
  estimates.json 单位不符，弃用不判读）；每 invocation 取 20 样本 per-op 的
  median = 该 invocation 读数。次指标：mean、p95/p99（同分布）、Bytes/s 吞吐。
- **P-12 预期方向**：always ≥ auto ≥ never（per-op 单调；耐久屏障次数递减）。
  单调序反转 = UNEXPECTED-ORDER 如实登记（不挑臂不重采）。
- **P-13 MDE**：15%（log 空间 0.13976）——机械盘 IO 臂档（#335 C2 同档）。
- **P-14 采样与停止**：固定 12 轮（禁序贯）；每轮 3 臂各一次独立进程调用
  （criterion harness 单位置过滤器纪律）。异常中止（rc≠0 / 无 Benchmarking/
  Analyzing / sample.json 缺失或 mtime 早于 run 起点 / 样本数≠20 / 装置闸
  红）⇒ 同轮同臂补跑替换（旧产物 .discarded 留档）。互斥检查（tasklist 查
  cargo/rustc/clippy/infra_g40_p3p4 残留）不过 ⇒ 等待 30s 重查（上限 10min）
  ⇒ 仍占 = 该轮 DEFERRED 补跑。会话中断 ⇒ 重开全单，禁跨会话拼接。
- **P-15 AB/BA 平衡**：偶轮顺序 [always, auto, never]，奇轮反序
  [never, auto, always] ⇒ 每两两比较各得 6 AB + 6 BA。
- **P-16 pair ID**：`P3-r01..r12`；逐 run 产物 `raw/p<NN>_<arm>/`、日志
  `logs/p<NN>_<arm>.log`。

## 比较集合（判定对象）

| # | 比较 | 判读问题 |
|---|---|---|
| C1 | always ↔ auto | 产品逐行 flush 相对批量提交的溢价（耐久语义↔成本分账核心） |
| C2 | batch ↔ never | 批量提交屏障（FlushFileBuffers/8KiB）相对无耐久契约地板的成本 |
| C3 | always ↔ never | 总耐久溢价（C1+C2 的独立交叉验证，非派生计算） |

## 统计与判定协议（逐比较）

- 符号：per-op log(A/B)，>0 = 第一臂更贵；报告 paired median、IQR、MAD、
  95% bootstrap CI（percentile，10,000 次，种子 20261220，逐比较独立实例化）。
- 判定序（依次）：
  1. **IO 漂移哨兵**：每臂首 4 轮 vs 末 4 轮 invocation median 漂移取大者
     >15% ⇒ 该臂参与的全部比较 **INCONCLUSIVE(io-drift)**，禁挑轮重采。
  2. CI 完整落 ±MDE_log 带内 ⇒ **NO-CHANGE**（带内跨 0 是守护正常形态）。
  3. CI 越出带且 |median| < MDE_log ⇒ **INCONCLUSIVE(sub-MDE)**。
  4. |median| ≥ MDE_log ⇒ **CHANGE-CONFIRMED**（报告方向与倍数；与 P-12
     预期单调序冲突即 UNEXPECTED-ORDER 并列登记）。
- 判读边界：三臂在同一 TU、同机同会话内配对，相对判定有效；绝对值不与
  canonical infra_observability 任何臂跨 TU 比较（A1 裁决）。

## 产物清单（本目录）

- 本 prereg.md；`../run_collect_m2.py`（采集驱动，双面共用）；`raw/` 逐 run
  criterion 原生件（benchmark/estimates/sample json）；`logs/` 逐 run 双流
  日志 + rotation.csv；`pairs.csv`、`results.md`、`reproduce.sh`、
  `SHA256SUMS`（最后生成）。

## 修订记录

- **v1.1（2026-12-20，采集前——模板 §0.1 窗口内；探针 run 实证后更正记录，
  采样参数/臂/MDE/轮数零变更，TU 代码零改动 = SHA 仍为钉值）**：
  1. bench 临时文件实际落点 = `verify/2026-12-20-final/target-iso/
     bench-logx-g40p3p4/`（TU 的 `../../target-iso` 相对包根 cwd 解析——
     本 iso 布局比 #335 少一层 `iso/<side>/`，故落 `final/target-iso/`，
     仍在本单产物区内，主仓零污染；首版「iso 内」表述更正）。
  2. never 臂写盘预算实证修正：warmup 50ms ≈ 7k iteration ≈ 55MB，单
     invocation 实测 ≈ 115MB（非首版 60MB）；12 轮全单总量 ≈ 2.2GB（首版
     估 1.5GB）。磁盘余量 713GB；IO 态漂移由哨兵（首4 vs 末4 >15% ⇒
     INCONCLUSIVE）承担，采样参数不改。
  3. 探针 run（8 臂各 1 次）已执行：全 rc=0、装置闸全绿、单过滤命中=1、
     CRITERION_HOME env 生效；探针产物留 probe 前缀文件与 probe-crit/。

## 非目标

- 不改产品码、不回植 canonical benches、不动 manifest/ledger/scorecard、
  不 commit/push；P4（G40-6 脱敏）另单（p4-mask/prereg.md）。
