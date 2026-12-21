# G39-D4 阈值实验 — 生成方法说明（2026-12-20，回应审计"补齐确认 CI 的生成方法"）

## 三个采样阶段共用一条链

全部采样由三个脚本对本仓 `docs/audit/../a965dd6/` 内副本执行，机器/工具链/环境见 `metadata.json`（基线 SHA a965dd6…、rustc 1.96.0 pinned、release+thin-LTO+cgu1）：

| 阶段 | 脚本 | 产物 |
|---|---|---|
| 冻结 | `freeze.py` | `freeze.json`（30 组比值 → T*=200001 机械规则） |
| 训练 | `sample_train.py`（criterion 逐组合跑 linear/set 两臂） | `training/*.json`（摘要行）+ `training/*.log`；criterion 原件落 `bench/target/criterion/gh334/<组合>/new/` |
| 确认 | `sample_confirm.py`（14 轮 × 4 枢轴 × 双臂；仅采样不判定） | `confirm/rounds_attempt*/roundNN.json`（快照）+ 各轮覆写的 `<bench_id>.log`（与快照同目录） |
| 确认判定 | `analyze_confirm.py`（配对 + bootstrap CI + 判定） | 归档历史产物：`confirm/judgment.json`、`pairs.csv`（树根，phase=confirm3）、`bootstrap-sensitivity.md`——判读集 = `confirm/rounds/`（attempt3，14/14 有效轮）；脚本重建输出位置见下方「产物位置口径」 |
| 门禁判定 | `judge.py`（读 `gates/rounds` + `probes.json`） | 根 `judgment.json`、`gates/pairs.csv`——本归档门禁未运行（prereg §6.3/§10.2），无该产物 |
| 门禁复核 | `sample_gates.py`、`doc_probe.py`/`probe_runner.py` | `probes_doc.json`（语义三臂全等） |

## 产物位置口径（归档原件 vs 脚本重建输出）

两类位置严格区分，任何脚本运行**不得写入本目录**：

- **归档历史产物位置 = 本目录**（只读证据，随 `SHA256SUMS.staged` 冻结）：`confirm/judgment.json`、树根 `pairs.csv`（phase=confirm3）、`bootstrap-sensitivity.md` 等是原始实验产物的归档件。
- **脚本重建输出位置 = 仓外临时区**（防覆盖）：`analyze_confirm.py` 运行输出默认 `<repo>/verify/2026-12-20-final/confirm-repro/`（脚本内 `RUN.parents[4]` 拼接，`verify/` 为 gitignore 区；可用 argv[1] 覆盖为其它临时目录），重建产物为 `pairs.csv`/`judgment.json`/`report.md`/`bootstrap-sensitivity.md`——与归档原件同名但位置不同。

## criterion 原始数据的形态（重要）

criterion 对同一 bench id 使用**固定目录、每次运行覆写**（`new/` 子目录）。因此：

- **训练原件** = `criterion_raw/gh334/<组合>/new/{benchmark,estimates,sample,tukey}.json`（60 组 × 4 文件，本包新增）——训练阶段结束后的最终态，与 `training/*.json` 摘要行的 `est_path` 逐条对应。全量口径（new/ 240 + base/ 240 + change/ 9 = 489 文件）见 METADATA-SUPPLEMENT 第三轮补充。
- **确认阶段** = 共享目标目录逐轮覆写 + **逐轮快照**：`sample_confirm.py` 在每轮 criterion 运行后立即读取 `estimates.json`（含 mtime 陈旧闸，见脚本 :42-47），把读取到的点估计嵌入 `roundNN.json` 的 `results` 记录后原子落盘。因此逐轮的"读取时点证据"= `roundNN.json` 内嵌记录；不存在逐轮独立 criterion 目录（criterion 本身不支持）。最终态原件同样收录在 `criterion_raw/`（= 最后一轮写下的字节）。
- attempt1（8/14 轮被漂移哨兵作废）保留于 `rounds_attempt1/`，attempt2（11/14）保留于 `rounds_attempt2/`，均未做任何剔除；attempt3（14/14，判读采用）= `confirm/rounds/`，为 `analyze_confirm.py` 的输入。

## 复现

```
# 训练（约 60 组合 × 2 臂）
python sample_train.py            # 写 bench/ 工程并跑 criterion
# 冻结
python freeze.py
# 确认（14 轮，AB/BA 交替序由脚本内置奇偶规则决定）
python sample_confirm.py
# 确认判定（配对 + bootstrap CI + 判定；重建输出默认仓外 verify/ 区，见「产物位置口径」）
python analyze_confirm.py [输出目录]
# 门禁判定（本归档门禁未运行；仅当 gates/rounds + probes.json 存在时可用）
python judge.py
```

环境变量钉点：`GH334_T=2^63-1`（确认阶段线程闸注入，见 `sample_confirm.py:38`）。日志：`training_run.log`、`confirm_run*.log`（三次运行对应 attempt1/2 与门禁复核）。

## 完整性

`SHA256SUMS.staged` 为本目录全量权威清单（含 `criterion_raw/` **489 文件** = new/ 240 + base/ 240 + change/ 9）；归档树经 `.gitattributes -text` 字节精确存档，工作树字节 = 入库字节。（更正记录：本节早期版本误写「240 文件」，240 仅是 new/ 子目录口径，已于第三轮补充统一为 489。）
