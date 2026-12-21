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
- 判定复算：`cd .. && python analyze_m2.py`（种子 20261220，确定性已验证）；
  逐对值 `pairs.csv`；完整复现 `reproduce.sh`。

## 台账回写要点（归 PM，canonical 零改动）

- perf-evidence-ledger §3-G40#6（G40-6）：按 PM 收窄口径闭合；新组
  `g40_mask_commit` 与实验 TU 回植/manifest 登记归 PM 晋级流。
- G40-7/G41-5（allocs 口径）未动（非本单范围）。

## 产物清单（本目录）

prereg.md（v1.1）、results.md（本文件）、pairs.csv、analysis.json、
SHA256SUMS、reproduce.sh、logs/（72 run 双流 + rotation.csv）、
raw/（72 run criterion 原生件）。共用件：`../run_collect_m2.py`、
`../analyze_m2.py`、`../env.json`、`../m2-iso/`。
