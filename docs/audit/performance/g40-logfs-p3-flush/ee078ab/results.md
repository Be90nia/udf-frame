# 结果报告：#266 缺口 P3 —— G40-2 flush 策略分账（always/auto/never 配对）

- 单 ID：2026-12-20-g40p3-flush-strategy（prereg v1.1，采集前冻结）
- 会话：S-20261220T092831；冻结 SHA `ee078abc4dee1c54…`；实验 TU SHA256
  `48bfce34…`（驱动强制断言）；工具链 cargo +1.96.0；features
  `--no-default-features --features log`；Windows 11 x64 / i9-9900K / 机械盘
  ST2000LM015（env.json 全量）。

## 判定表（主指标 = per-op median，P3 为 sample.json ÷ 固定 N 自算口径）

| 比较 | A 臂 | B 臂 | A median | B median | med log(A/B) | 95% CI | 判定 |
|---|---|---|---|---|---|---|---|
| C1 | flushalways（逐行，产品现役） | flushauto（批量提交，产品 API） | 109 127 ns/8KiB | 4 932 ns/8KiB | 3.0972（+2 113.6%，22.1×） | [3.0803, 3.1156] | **CHANGE-CONFIRMED** |
| C2 | flushauto（批量提交） | flushnever（无显式 flush 地板） | 4 932 ns/8KiB | 4 850 ns/8KiB | 0.0157（+1.58%） | [0.0129, 0.0252] | **NO-CHANGE**（CI 全落 ±15% 带内） |
| C3 | flushalways | flushnever | 109 127 ns/8KiB | 4 850 ns/8KiB | 3.1157（+2 154.8%，22.5×） | [3.1007, 3.1287] | **CHANGE-CONFIRMED** |

- 方向与预注册预期单调序 always ≥ auto ≥ never 一致；C3 与 C1+C2 交叉一致。
- 漂移哨兵：首4 vs 末4 轮 drift = always 0.02% / batch 5.8% / never 4.2%（阈值
  15%，全过）。

## 结论（G40-2 台账行闭合素材）

1. **耐久语义与性能成本分开（#266 P0 原文）——本单量化**：产品「逐行 flush 到
   OS」策略相对批量提交（FileSinkWriter 8KiB 一次 commit）溢价 **22.1×**
   （每 8KiB 109.1µs vs 4.9µs；折每行 1 705ns vs 77ns）。逐行策略的全部成本
   几乎都在「每行一次屏障」上：批量提交与完全无显式 flush 的地板同带
   （+1.58%，NO-CHANGE）——批量粒度下 FlushFileBuffers 边际成本在本机
   Windows write-back 路径不可测。
2. G40-2 两缺口（「无批量 flush 对照臂、无耐久档分账臂」）皆闭合；批量对照
   臂 = 产品 FileSinkWriter 现有 API 形态（零产品码，台账 P3 建议形态兑现）。
3. 边界如实：flush = FlushFileBuffers 到 OS 写缓存深度（非 sync_all，G40.md
   既定）；读数为机械盘 + Windows 形态，平台/盘型间不可移植；绝对值不与
   canonical infra_observability 任何臂跨 TU 比较（A1 裁决）。

## 协议执行（如实）

- 12 轮 × 3 臂 = 36 run 全 OK 零 DEFERRED；每比较 12/12 有效配对（6 AB + 6 BA，
  验收线 ≥8）。
- **采集事故与处置**：首跑会话（09:20）驱动解析器层级切片差一层（criterion
  布局 `<group>/<arm>/{base,new}/`），全部 run 被误判 no criterion data——
  数据产出本身无恙但零有效采集；取消该会话，修驱动后重开会话
  （S-20261220T092831）全量重采。本报告全部读数来自第二会话；首会话零数据
  入分析（rotation.csv 只含第二会话）。
- 固定批量（64/192/384 iteration 每样本）执行如预注册；写盘总量 ≈2.2GB
  （v1.1 修正预算内）。

## 复算指引

- 原始件：`raw/<pair>_<arm>/<group>/<arm>/{base,new}/{estimates,sample}.json`
  （criterion 原生）；逐 run 双流日志 `logs/<pair>_<arm>.log`；轮换表
  `logs/rotation.csv`。
- 判定复算：`python tools/analyze_m2.py`（重建件落 `repro/`，与归档判定件
  cmp 应逐字节一致；bootstrap 种子 20261220）；配对逐行值在 `pairs.csv`。
- 完整复现：`reproduce.sh`（快照→构建→采集→统计全序列）。

## 台账回写要点（归 PM，canonical 零改动）

- perf-evidence-ledger §3-G40#2（G40-2）：建议登记本单 artifact 路径与
  C1/C2/C3 判定；scorecard 改分与 manifest.toml 新组（`g40_flush_strategy`）
  登记归 PM 晋级流。
- 实验 TU 与 [[bench]] 声明节快照存本包 `tools/`（gh-335 审计复核入库；
  canonical benches/ 仍不含）；是否回植 canonical 归 PM 裁决（本单禁越界）。

## 产物清单（本目录）

prereg.md（v1.1）、results.md（本文件）、pairs.csv、analysis.json、
SHA256SUMS、reproduce.sh、logs/（36 run 双流 + rotation.csv）、
raw/（36 run criterion 原生件）。复现链套件：`tools/`（run_collect_m2.py、
analyze_m2.py、env.json、infra_g40_p3p4.rs、cargo-bench-decl.toml，
2026-12-21 追加）；冻结快照经 reproduce.sh 路径 B 重建（git archive ee078ab +
TU/声明节回植）。
