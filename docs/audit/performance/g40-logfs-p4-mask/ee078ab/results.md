# 结果报告：#266 缺口 P4 —— G40-6 mask_secrets on/off 热路径成本配对

- 单 ID：2026-12-20-g40p6-mask-onoff（prereg v1.1，采集前冻结）
- 会话：S-20261220T092831（与 P3 同会话串行）；冻结 SHA `ee078abc4dee1c54…`；
  实验 TU SHA256 `48bfce34…`；cargo +1.96.0；features `--features log`；
  环境/环境门同 P3 单（env.json）。

## 判定表（主指标 = estimates.json median，标准 b.iter）

| 比较 | ON 臂 | OFF 臂 | ON median | OFF median | med log(ON/OFF) | 95% CI | 判定 |
|---|---|---|---|---|---|---|---|
| C1 | maskon_commit_128b | maskoff_commit_128b | 2 012.2 ns | 1 744.7 ns | 0.14025（**+15.06%**，Δ≈267 ns） | [0.13295, 0.15677] | **CHANGE-CONFIRMED（压线 MDE）** |
| C2 | maskon_commit_4kib | maskoff_commit_4kib | 10 076.1 ns | 5 311.1 ns | 0.64035（+89.71%，Δ≈4 765 ns） | [0.61316, 0.68574] | **CHANGE-CONFIRMED** |
| C3 | maskon_api_128b | maskoff_api_128b | 305.0 ns | 172.0 ns | 0.56999（+76.82%，Δ≈133 ns） | [0.56606, 0.57934] | **CHANGE-CONFIRMED** |

- 方向全部与预注册一致（ON ≥ OFF）；漂移哨兵全过（最大 5.8%，阈值 15%）。
- 12 轮 × 6 臂 = 72 run，每比较 12/12 有效配对（6 AB + 6 BA，验收线 ≥8）。

## C2 极端 outlier 说明（r08/r09：存在、未剔除、median 稳健）

- **现象**：r08 ON 臂 median 39 782.3 ns（该臂其余 11 轮中位 9 961.2 ns 的
  ≈4.0×，log_ratio +2.09989）；r09 OFF 臂 median 45 429.0 ns（该臂其余 11 轮
  中位 5 257.9 ns 的 ≈8.6×，log_ratio −1.52273）。两轮进程级均无异常记录
  （rc=0、样本数 20，stderr 仅 criterion 常规进度行），异常仅体现为整轮读数
  抬升；成因未取证归因，如实存疑不宣称。
- **处置：未剔除，保留全部 12 轮**（每比较 12/12 有效配对，与判定表一致）。
  两条极端 log-ratio 恰居 12 个样本排序的两端，中位数由中间两位（r01
  0.63897 / r02 0.64174）决定，对两端极端值不敏感：实测剔除 r08/r09 后
  med_log 0.64035（+89.71%）不变，95% bootstrap CI 仅由 [0.61316, 0.68574]
  微收窄至 [0.61350, 0.68428]，判定（CHANGE-CONFIRMED，CI 远离 MDE_log
  0.13976）不变。臂级轮次中位数同理（ON 10 076.1→9 961.2 ns、OFF
  5 311.1→5 257.9 ns，量级不变）。漂移哨兵取窗内 median，单轮极端值不传导
  （maskoff 4kib 末4窗含 r09，窗 median 5 156 ns 仍与首4窗 5 456 ns 同带，
  drift 5.8% 全过）。
- **事后删轮禁止声明**：本单未剔除、未重定义任何有效样本，判定按 prereg
  判定序以全部 12 有效配对机械落定；事后按结果删轮/缩样 = 违反预注册纪律，
  禁止。

## 结论（G40-6 台账行闭合素材，派单口径：差异>MDE 才算实成本）

1. **掩码步是实成本**（同 TU 配对——A1「mask 臂只接受同 TU 判定」裁决的合规
   形态）：8 规则命中路径下，隔离步 ≈ +133 ns/事件（+76.8%）；端到端 128B 行
   提交稀释后 ≈ +267 ns（+15.06%）；4KiB 事件 ≈ +4 765 ns（+89.7%）。
2. **C1 压线申报（诚实边界）**：med_log 0.14025 对 MDE_log 0.13976——按
   prereg 判定序机械落 CHANGE-CONFIRMED，但幅度距门限 +0.0005 log（≈0.06 个
   百分点），且 CI 下界（0.1330）低于 MDE——如实登记为「压线判定」，
   禁以单侧点估计放大宣称。
3. 实操含义与产品既有文档一致：高频日志路径宜上游过滤先行再掩码；掩码成本
   随事件字节近线性放大（128B→4KiB：267 ns→4 765 ns ≈ 17.8×，32× 字节）。
4. 边界如实：嵌套/结构化脱敏面（台账 G40-6 原口径）不在本单——PM #266 收口
   分诊已将本缺口收窄为 mask_secrets on/off 配对；canonical mask 两臂历史
   绝对值不引用（A1 跨 TU 无效裁决）。

## 协议执行（如实）

- 1 次 INVALID：P4-r11 maskoff_commit_128b attempt0 rc=101（criterion 数据
  齐全后进程 panic——装置闸位：共享 commit 文件下一次性瞬时 IO 丢弃或尾部
  标记闸污染，stderr 随重试日志覆盖不可追溯）。按 prereg 处置：同 pair 同臂
  补跑替换，旧产物 `../../m2-iso/crit-home/g40_mask_commit/
  maskoff_commit_128b.discarded/` 留档，重试全绿。
- **采集事故与处置**：首跑会话（09:20）驱动解析器层级切片差一层，全部 run
  误判无效（详见 p3-flush/results.md 同节）；修驱动后重开会话
  S-20261220T092831 全量重采，本报告读数全部来自第二会话。

## 复算指引

- 原始件：`raw/<pair>_<arm>/g40_mask_commit/<arm>/{base,new}/`；逐 run 日志
  `logs/`；轮换表 `logs/rotation.csv`。
- raw-to-result 全链：`python tools/raw_parser.py`（raw Criterion 原生件独立
  重建，见下节；2026-12-22 gh-335 审计 B 节追加）。
- 判定复算：`python tools/analyze_m2.py`（重建件落 `repro/`，与归档判定件
  cmp 应逐字节一致；种子 20261220）；逐对值 `pairs.csv`；完整复现
  `reproduce.sh`（路径 A0 raw 全链 + 负向测试 → 路径 A 判定复算 → 路径 B
  快照→构建→采集→统计全序列）。

## raw-to-result 完整重建链（2026-12-22 gh-335 审计 B 节追加）

审计指出 analyze_m2.py 只读汇总后的 rotation.csv，只能证明
rotation→pairs→analysis。现补 `tools/raw_parser.py`：从 raw/ 的 Criterion
原生件（estimates.json / sample.json）独立重建全链 raw → rotation.csv（派生
输出）→ pairs.csv → analysis.json，rotation.csv 不再是分析器可用输入。

- **口径（严格按 prereg v1.1，代码注释钉死）**：P4 主指标 = estimates.json
  median.point_estimate（P-11 标准 b.iter；criterion 0.5.1 Linear 采样下该值
  = 纯 median(times[i]/iters[i])，无单位换算、无缩放），round(·,3) 与采集器
  逐位同口径——归档 72 行 rotation 读数重建零偏差（P3 包 36 行同，其口径为
  sample.json ÷ 固定 N 自算）。
- **比对结果**：pairs.csv / analysis.json 与归档件逐字节一致（BIT-FOR-BIT
  IDENTICAL）；rotation.csv 派生七列（face,pair,arm,round,order,median_ns,
  valid，含行序）与归档一致。**派生边界（如实声明）**：rotation 的 ts/wall_s
  两列是采集墙钟元数据，raw 数据不可推导——重建件置空、比对排除，禁把
  rotation 派生列一致表述为 rotation 逐字节一致。
- **完整性闸（代码级，硬失败点名 comparison/round/arm，不静默跳过不自动补
  齐）**：未知 arm/未知 raw 条目/轮次越界/错误 face/缺 arm 缺轮/重复轮次/轮
  次方向不平衡（逐条奇偶 + 每比较 AB=BA=6）/样本数≠20/无效数值（非正、非
  有限、类型错）/单位不一致——单位闸 = estimates.median 与 median(times/
  iters) 相对偏差 ≤1e-9（criterion 0.5.1 两者精确相等，两包 108 run 实证偏
  差 0.0），任何 64×/192×/384×/1000× 级单位错位或跨 run 拼接在此硬失败。
- **全部轮次与 outlier 结构性保留**：解析器无任何删轮/过滤/重采样代码路径，
  12 轮 × 每 arm 强制在场方可通过（缺失即硬失败）——上文 C2 r08/r09 极端
  样本在 raw 链下结构性保留，与「未剔除」处置声明一致。
- **负向测试**：`tools/test_raw_parser.py` 11 场景（缺 arm / 缺 raw estimates
  / 损坏 JSON / 缺 raw sample / 未知 arm / 错误 face / 样本数≠20 / 无效数值
  / 单位不匹配 / 重复轮次 / AB-BA 方向破坏），全部断言非零退出 + 错误信息
  点名具体 comparison/round/arm；夹具 `repro-test/` RAII 自清，归档件零触碰。

## 台账回写要点（归 PM，canonical 零改动）

- perf-evidence-ledger §3-G40#6（G40-6）：按 PM 收窄口径闭合；新组
  `g40_mask_commit` 与实验 TU 回植/manifest 登记归 PM 晋级流。
- G40-7/G41-5（allocs 口径）未动（非本单范围）。

## 产物清单（本目录）

prereg.md（v1.1）、results.md（本文件）、pairs.csv、analysis.json、
SHA256SUMS、reproduce.sh、logs/（72 run 双流 + rotation.csv）、
raw/（72 run criterion 原生件）。复现链套件：`tools/`（run_collect_m2.py、
analyze_m2.py、env.json、infra_g40_p3p4.rs、cargo-bench-decl.toml，
2026-12-21 追加；raw_parser.py、test_raw_parser.py，2026-12-22 追加）；
冻结快照经 reproduce.sh 路径 B 重建（git archive ee078ab + TU/声明节回植）。
