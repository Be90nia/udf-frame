# METADATA-SUPPLEMENT（审计方缺口补记 · 2026-12-20）

按独立验收意见（#334，2026-12-20T07:30）补齐元数据缺项：

## target triple
**x86_64-pc-windows-msvc**（host 默认 target，未显式覆盖；与 #333 同机同工具链）
推导链：metadata.json environment.os=Windows-11-10.0.26200 + rustc 1.96.0 pinned host 默认。

## feature 面
**无 feature 门控**——bench 为独立 cargo 工程，依赖 `udf-skeleton`（契约层 crate，零依赖零 feature；语义锚 `skeleton::view::BindingDecl` 为该 crate 公开类型）。prereg.md §条目存储与语义锚可核。

## 其余元数据索引
- 源码 SHA（基线 a965dd62b46ba88b780476bc8ce8bfd250ca73b4）/锚点字节核对/已知噪声（含 attempt1 作废留档）：`metadata.json`
- profile（release + lto=thin + codegen-units=1）/工具链/主机/known_noise：`metadata.json` environment 节
- 阈值冻结记录（T*=200001、shape_ok=false、NO_STABLE_THRESHOLD）：`metadata.json` frozen 节 + `prereg.md` §10.1
- 三臂成本/alloc/op/bytes/op/语义输出全等：`analysis.md` + `probes_doc.json`（若在源包则已随 staging）

## 2026-12-20 第二轮补充（回应审计复算意见）

- criterion 原始 240 文件（60 组 × benchmark/estimates/sample/tukey）已入库于 criterion_raw/gh334/；训练摘要行 est_path 与其逐条对应。
- GENERATION.md：三阶段生成方法 + 确认阶段共享目标覆写+逐轮快照模型说明 + 复现命令 + attempt1 全量留档声明。
- SHA256SUMS.staged 全树重算（含新增件），为唯一权威清单。

## 2026-12-20 第三轮补充（确认分析脚本补齐 + criterion_raw 全量清点 + 复现结论）

回应 #334（2026-12-20T13:16）「归档缺确认阶段专用分析脚本」意见。

### 脚本角色映射（权威口径，同步 GENERATION.md）

- `sample_confirm.py`：仅采样（14 轮 × 4 枢轴 × 双臂，共享目标目录逐轮覆写 + 逐轮快照），不判定。
- `analyze_confirm.py`（本轮新增，归档树根）：确认阶段配对 + CI + 判定——输入 `confirm/rounds/`（attempt3 判读集），输出 `pairs.csv`、`judgment.json`、报告摘要；默认输出 `<repo>/verify/2026-12-20-final/confirm-repro/`，不覆盖归档原件。
- `judge.py`：G1/G2/G4 门禁判定器（读 `gates/rounds` + `probes.json`，写根 `judgment.json`）——本归档门禁未运行（prereg §6.3/§10.2），无 `gates/`、无根 `judgment.json`，与 confirm 产物无关。

### 确认轮目录映射

- `confirm/rounds/` = attempt3 判读集（14/14 有效轮）；`rounds_attempt1/` = attempt1（6/14，作废留档）；`rounds_attempt2/` = attempt2（11/14，作废留档）。`<bench_id>.log` 为逐轮覆写的每臂日志，与快照同目录。

### criterion_raw/gh334/ 全量口径（修正此前「240 文件」）

实际 **489 文件** = 60 组 × {`new/` 4 文件 + `base/` 4 文件} + 9 × `change/estimates.json`：

- `new/`（240）：各 id 末次运行终态——8 个确认枢轴臂 = attempt3 第 14 轮（与 `roundNN.json` 内嵌读数逐位一致，4 枢轴抽核全等）；其余 52 组 = 训练运行。
- `base/`（240）：末次运行数据的基线副本，60/60 组 `base/` == `new/` 逐位一致。
- `change/`（9）：criterion 复跑差值统计（仅 `estimates.json`，median/mean 相对差 + 95% CI）。8 个枢轴臂 = 第 14 轮对第 13 轮（点估计与 round14/round13 比值逐项吻合至 4 位小数）；第 9 个为 `n256_d32_dense_linear`（点估计 −36.4% ≈ 2564.28/4032−1，对应训练成功调用前一次约 4.03 µs 状态的更早运行，该次调用未见于归档日志；训练读数不受影响——摘要行为调用后即时读取的 estimates）。
- 早前「criterion 原始 240 文件」（第二轮补充及 SHA256SUMS.staged 注记）仅为 `new/` 部分口径；全量以本段 489 为准。

### analyze_confirm.py 统计口径与复现结论

- 配对比值 = 逐轮 set/linear（全精度）；median_ratio 为逐轮比值中位数（≠ 两臂中位数之比）。
- bootstrap 参数（脚本常量）：`random.Random(20261219)`，10 000 次逐元素重采样（重采样单位=逐轮配对比值，同 judge.py `boot_ci_upper`），上界 = `meds[int(0.975*(N-1))]`（经验分布序统计量，无插值）；下界 = 中位数分布无关精确次序统计端点（r = max{k: P(Binom(n,0.5) ≤ k−1) ≤ 0.025}，取 `sorted(ratios)[r-1]`；n=14 → 第 3 序，n=6 → 最小值）。下界约定自归档件逐数值反推（原分析脚本未归档）。
- 复现（2026-12-20）：`python analyze_confirm.py` 从 `confirm/rounds/` 重建的 `pairs.csv`（57 行）与 `judgment.json` 与归档件 **cmp 逐字节全等**（SHA256 `2aa1b75a6f6fa18584eadd8d04e730486565423fc02c953d947a6920b317e868` / `07c5a09adfc3f9f323d87cb51adf20ee85fff2070152db0bd234441bf4c626b4`）；连跑两遍输出逐字节一致（seed 固定 ⇒ 确定性）。同一约定对 attempt1（4 枢轴 × n=6，`judgment_attempt1.json`）逐值复现——交叉验证。
- 判读：4 枢轴 CI 均不跨 1.0 ⇒ NO_STABLE_THRESHOLD 维持（prereg §10.1），与归档判定一致。
- 附带影响：本轮新增/改动 `analyze_confirm.py`、`GENERATION.md`、`METADATA-SUPPLEMENT.md` 三件，`SHA256SUMS.staged` 相应条目待下次全树重算（本轮回执不 commit）。
