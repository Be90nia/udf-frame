# 预注册单：#266 缺口 P4 —— G40-6 mask_secrets on/off 热路径成本配对

- 单 ID：2026-12-20-g40p6-mask-onoff
- 日期：2026-12-20（本文件在任何采样前落定；落盘后不可变——修正 = 新修订版；
  验收「预注册先于采数」以本文件 mtime < raw/ 全部文件 mtime 为证）
- 执行：FinM2（性能岗，测量补证单，零产品码）
- 模板系：#333 同二进制状态臂配对纪律 + #335 判定序；派单口径：on/off 配对
  （inlined mask vs plain），差异>MDE 才算实成本，否则如实 NO-CHANGE。

## 冻结与隔离

- 与 P3 单共享同一冻结快照与实验 TU：产品 SHA `ee078abc4dee1c54…`；TU
  `m2-iso/skeleton-infra/benches/infra_g40_p3p4.rs` SHA256 =
  `48bfce3422967d0689639669b0d56c150b093003d6a5fae161b1df6d98759cf6`（驱动
  强制断言）；iso Cargo.toml SHA256 =
  `948a3d8a61baa6898e8bcc9d8829912b221e3e4a8e1d394f748f7aa02d57a149`。
- 工具链 `cargo +1.96.0`；独立 target；bench 临时文件落 iso 内
  `target-iso/bench-logx-g40p3p4/commit/`；主仓零污染。

## P-01…P-16（本面相关项）

- **P-01 G 组**：G40（日志落盘面·脱敏轴）；缺口 = G40-6（PM #266 收口分诊后
  余留口径：mask_secrets on/off 热路径成本配对）。
- **P-02 logical_bench_id**：g40p6-mask；artifact 落
  `verify/2026-12-20-final/p4-mask/`。
- **P-03 测量层**：infra（logx commit 路径：FileSinkWriter::flush → 内联
  mask 步 → FileSink write+flush；隔离锚 = mask_secrets 自由函数）。
- **P-04 适用维度**：规 ✓（128B 与 4096B 双档）、并 N/A（单线程）、竞 N/A、
  吞 ✓（Throughput::Bytes）、缩/生/分 N/A。
- **P-07 唯一差异变量**：掩码表非空（8 规则，事件含 sec3 命中）vs 空（原样
  透传）；事件字节两臂逐位相同、同一 sink 文件（IO 共模）。
- **P-09 环境**：同 P3 单（同机同会话；features `--features log`）。
- **P-10 workload/采样**：commit 臂每 iteration = 1 事件（write 片段 + flush
  提交，writer 跨迭代复用——「逐行 write_all + flush 合法用法」产品语义；
  稳态零构造分配；ON 臂掩码 Vec 分配属真实成本保留）；sample_size=20，
  warm_up=100ms，measurement=300ms，`--noplot`。api 臂同 canonical 臂 ⑤ 形
  （128B 命中线）。
- **P-11 主指标**：estimates.json median（标准 b.iter，house 口径；mtime 与
  样本数门同 P3）。次指标 mean/MAD/IQR/p95/p99、吞吐。
- **P-12 预期方向**：maskon ≥ maskoff（掩码扫描+替换+输出分配恒为正增量）。
  方向反转 = UNEXPECTED-ORDER 如实登记。
- **P-13 MDE**：commit 比较 15%（基座 ~1.8µs 逐行 flush IO 主导，掩码步被稀
  释——预注册即承认稀释风险）；api 比较 10%（CPU 臂，#333 CPU 档）。
- **P-14 采样与停止**：固定 12 轮 × 6 臂（每轮 6 次独立进程调用）；异常与
  互斥处置同 P3 单。
- **P-15 AB/BA 平衡**：偶轮 [on128, off128, on4k, off4k, apiOn, apiOff]，
  奇轮全反序 ⇒ 每比较 6 AB + 6 BA。
- **P-16 pair ID**：`P4-r01..r12`；产物 `raw/p<NN>_<arm>/`、日志
  `logs/p<NN>_<arm>.log`。

## 比较集合

| # | 比较 | 判读问题 |
|---|---|---|
| C1 | maskon_commit_128b ↔ maskoff_commit_128b | 128B 事件端到端内联掩码成本（现实行档；预期受 IO 稀释，如实 NO-CHANGE 可接受） |
| C2 | maskon_commit_4kib ↔ maskoff_commit_4kib | 4KiB 事件端到端（掩码成本随字节放大，可判性压力档） |
| C3 | maskon_api_128b ↔ maskoff_api_128b | 隔离步成本锚（同 TU 配对 = A1「mask 臂只接受同 TU 判定」裁决的合规形态；canonical 历史绝对值不引用） |

## 统计与判定协议

- 统计量与判定序同 P3 单（漂移哨兵 → 等价带 NO-CHANGE → sub-MDE
  INCONCLUSIVE → CHANGE-CONFIRMED；bootstrap CI 种子 20261220）。
- 判读语义（派单绑定）：|median| ≥ MDE 且 CI 不跨 0 = 掩码实成本（量化）；
  否则如实 **NO-CHANGE / INCONCLUSIVE**，禁以单侧点估计宣称成本。

## 产物清单（本目录）

- 本 prereg.md；`raw/`、`logs/`、`pairs.csv`、`results.md`、`reproduce.sh`、
  `SHA256SUMS`（最后生成）。

## 修订记录

- **v1.1（2026-12-20，采集前；同 P3 单 v1.1）**：bench 临时文件实际落点 =
  `verify/2026-12-20-final/target-iso/bench-logx-g40p3p4/commit/`（相对包根
  cwd 解析，落本单产物区，主仓零污染）；探针 run 8 臂已执行全绿（commit
  128b 对读数 ~2.01 vs ~1.73µs、4KiB 对 ~9.67 vs ~5.10µs、api 对 ~306 vs
  ~172ns——单侧探针读数不作判定依据）。TU 代码零改动 = SHA 仍为钉值。

## 非目标

- 同 P3 单；嵌套/结构化脱敏（真 formatter 面）不在本单（台账 G40-6 原口径
  已被 PM 分诊收窄为 mask_secrets on/off 配对）。
