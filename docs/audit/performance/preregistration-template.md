# Phase B 预注册协议模板（#276）

> 建立：2026-12-14，PhaseBPrereg（纯文档执行单）。
> 硬约束来源：GH issue #276「Phase B：真正的 OLD↔NEW 配对实验（硬门槛）」逐条；统计口径与 P0-B 有效性事实引自 `reports/2026-12-14-m276-measurement-validity.md`（下称 m276 报告）。
> 适用范围：一切进入 `docs/audit/performance/` 的 OLD↔NEW 配对实验与同 SHA A/B 表征实验。首张实填示范：`preregistrations/2026-12-14-g06-journal-flush-replay.md`。
> 执行程序（隔离/轮换/互斥/落盘的操作步骤）：`execution-runbook.md`。

## 0. 绑定规则

1. **先固定，后采集**：下节全部字段必须在任何 NEW 侧构建或采样开始前填完落盘；采集开始后本单不可变——修正/换臂 = 新建修订版预注册单（引用旧版），禁止就地改写。
2. **单文件绑定**：预注册单是一切比对解释的唯一契约；artifact 的 `manifest.json` 必须记录预注册单路径与其 SHA256，哈希不符 = 证据作废。
3. **一个实验目录 = 一个 (OLD, NEW) SHA 对**；同 SHA A/B 与 scaling 表征复用该目录的 pair 结构，在 `comparisons[]` 里分列。
4. 本模板只定义「采什么、怎么判」；不做任何实现，不改 benches/src，不动 scorecard。

## 1. 预注册字段清单（可复制填空模板）

```markdown
# 预注册单：<日期>-<G组>-<slug>

- P-01 G 组（scorecard 组，可多选）：G__
- P-02 logical_bench_id（manifest 恒等 ID，主/辅）：____________
- P-03 测量层：contract / std-ext / infra / host reference（四选一并注明理由；
        端口零实现组引用 na-adjudication.md，禁把宿主实现性能记到契约层）
- P-04 适用维度：规/并/生/竞/分/吞/缩 七维逐一标 ✓/＋/✗/N/A（N/A 必须给契约理由）
- P-05 OLD SHA（12 hex，全量 SHA 入 manifest.json）：____________
- P-06 NEW SHA（12 hex；实现未落定时允许占位符，占位符未回填禁采集）：____________
- P-07 唯一目标改动（一句话；多改动 = 拆单。OLD↔NEW 除该改动外零差异，含 bench 差异）：
- P-08 隔离声明：OLD/NEW 独立 checkout 目录 + 独立 CARGO_TARGET_DIR（路径）；禁共享增量编译产物
- P-09 环境：OS / CPU / Rust（cargo+rustc 版本与通道纪律）/ allocator（bench 二进制全局
        分配器及其已知计时偏差，引用 m276 报告区间）/ features（--no-default-features
        显式并集，按 Cargo.toml required-features 原文）/ profile（bench）
- P-10 workload 参数：逐臂列出（记录大小、fixture 规模、迭代形态 iter/iter_batched、
        线程池/worker 建立时机——计时前建立，除非该臂显式注册 cold-start）
- P-11 主指标 / 次指标：____________
- P-12 预期方向：逐比较写（改进 / 回退 / 无变化等价 / 纯表征无判定）
- P-13 MDE：逐比较写（百分数），并写依据（既有配对可重复性证据，禁拍脑袋）
- P-14 采样与停止规则：sample_size / warm_up_time / measurement_time（以 run 后
        session.json 实测值为准记录）；pair 数（固定 N 默认：一般 10、竞争/长尾/内存 20；
        预注册功效分析可给更高数；序贯方案仅按 §4 条件预注册）；异常中止与补跑规则
- P-15 AB/BA 平衡顺序：____________（默认：奇数 pair AB=OLD 先行，偶数 pair BA=NEW 先行）
- P-16 pair ID 规则：前缀 C<k>-p<NN>（k=比较编号，NN=01 起，两位零填充）
```

字段完备性自检：P-01…P-16 与 #276 Phase B §1 逐条对映，缺任一项 = 预注册单无效，不得开跑。

## 2. 统计协议（硬规则，每个比较适用）

### 2.1 log 比值与符号约定

- 逐 pair 计算：**延迟 = log(NEW/OLD)**，**吞吐 = log(OLD/NEW)**。
- 统一读法：**log 比值 > 0 = NEW 侧劣化，< 0 = NEW 侧改进**（两个方向的分子都取「预期变差的一侧」，记错符号 = 结论反向）。
  - 例：OLD 中位 1000ns、NEW 900ns ⇒ log(900/1000) = −0.105 ⇒ 改进。
- 同 SHA A/B（比较臂 B 对基线臂 A）：log(B/A)，**> 0 = B 比 A 贵**。
- MDE 换算到 log 空间：`MDE_log = ln(1 + MDE)`（10% ⇒ 0.0953；15% ⇒ 0.1398）。

### 2.2 报告统计量（缺一即 INCONCLUSIVE 处理）

| 统计量 | 定义 |
|---|---|
| paired median | 逐 pair log 比值的中位数 |
| IQR / MAD | 同一组 pair log 比值的四分位距 / 中位绝对偏差 |
| 95% bootstrap CI | 对 pair log 比值有放回重抽样 ≥10,000 次，percentile 法；**随机种子预注册固定**（可复现） |
| p50 / p95 / p99 | 逐臂逐侧的原始单位分位（来自 criterion sample.json 的逐 op 时间 times[i]/iters[i]）；**仅适用于非 iter_batched 臂**——iter_batched 臂逐 op 分布无效，标 N/A |
| 吞吐 | ops/s（criterion throughput 元素数 ÷ 中位时间），逐臂逐侧 |
| allocs/op | 分配计量面单独采集（§2.4），**禁与计时臂混采混报** |
| bytes/op | 文件/写入路径臂 = 每 op 字节增量；内存路径臂 = 计量面 bytes 差分 |
| peak retained bytes | 计量面批内 reset_peak → work → read 模式，取批内 max（m276 §2 惯例） |
| 锁等待/持锁时间 | 仅当 P-04 注册了并/竞维：用预注册的探针方法采集；未注册不采集，字段留空并在 manifest 说明 |

### 2.3 判定规则

- 比较的 95% CI **跨 0**，或 |paired median| **< MDE_log** ⇒ **INCONCLUSIVE**；统计显著但低于 MDE 同样不得升分。
- 全部 pair log 比值整体落在改进侧、CI 不跨 0 且 |median| ≥ MDE_log ⇒ IMPROVED / REGRESSED（按方向）；分数变动仅允许由该判定驱动，逐组独立复核。
- **无变化等价假设**（隔离/守护比较）：CI 完整落在 `[−MDE_log, +MDE_log]` 内 ⇒ NO-CHANGE-CONFIRMED；越出 ⇒ UNEXPECTED-CHANGE，必须归因并复测。
- **>15% 回退规则**：任一比较的 paired median 回退幅度 >15%（log 比值 > ln(1.15) ≈ 0.1398，与 CI 无关的独立触发）⇒ 必须给出归因 + 复测；归因不出或复测不成立 ⇒ 维持 INCONCLUSIVE 或建议回滚，禁带病晋级。
- 单 pair 异常读数只在 pairs.csv notes 标注，不触发 15% 规则；触发器只认配对中位数。
- **perf.yml 滚动基线只作漂移告警，不得当作 OLD↔NEW 晋级证据**（#276 原文，无例外）。

### 2.4 计时/计量分离（m276 P0-B 既决纪律）

- 延迟结论只能出自计时面；allocs/op、bytes/op、peak retained 只能出自分配计量面（infra_allocs 形态：iter_custom 整批差分 + 批内 peak 隔离）。
- infra 正典面（含 CountingAllocator）的延迟读数带已知偏差：CPU 密集分配臂 +6%～+38% 可重复（m276 §1.3 区间表），零分配臂 ≤±1.1%。OLD/NEW 双侧同偏差时比值部分对消；**比较双方 allocs/op 不同时，必须显式讨论偏差残差**，必要时以纯计时面复测。
- 计量面读数（infra_allocs 任何 target）**禁止作为延迟结论引用**（manifest 口径 6）。

## 3. artifact 目录契约

```
docs/audit/performance/<logical_bench_id>/<old-sha12>_<new-sha12>/
├── manifest.json
├── pairs.csv
├── raw/                      # OLD/NEW 原始 criterion artifacts
│   └── <pair_id>_<side>/<criterion组>/<臂名>/{estimates.json,sample.json,tukey.json,…}
├── accounting/               # 适用的 allocation/memory/lock 数据（不适用则目录缺省并在 manifest 声明）
│   └── <臂名>.json           # allocs/op、bytes/op、peak retained、锁探针输出，逐臂一份
├── analysis.md
├── reproduce.sh
└── SHA256SUMS
```

`<logical_bench_id>` 用 manifest 逻辑 ID 原文，`/` 保留为目录层级（与 manifest artifact 恒等规则一致）；SHA 取 12 hex 短形（全量 40 hex 进 manifest.json，避免 Windows 路径过长）。

### 3.1 manifest.json 字段定义

| 字段 | 类型/取值 |
|---|---|
| schema_version | 整数，恒 1 |
| preregistration | `{path, sha256}`——预注册单路径与其哈希（绑定规则 §0.2） |
| issue / bd | 字符串（如 "276" / "udf-frame-zhbu"） |
| group / scorecard_groups | P-01 原文 |
| logical_bench_ids | P-02 全部逻辑 ID 数组 |
| measurement_layer | P-03 原文 |
| dimensions | P-04 七维对象，每维 ✓/＋/✗/N/A + 理由 |
| old_sha / new_sha | 全量 40 hex |
| sole_change | P-07 原文 |
| isolation | P-08 两个独立目录与 target 路径 |
| environment | `{os, cpu, rustc, cargo, host_allocator, bench_global_allocator, features, profile, target_triple, notes}`，P-09 原文 |
| workload | 逐臂对象：`{name, record_size, fixture, iter_kind, worker_timing, sampling{sample_size,warm_up_time,measurement_time}}` |
| metrics | `{primary:[…], secondary:[…]}` |
| comparisons | 数组，每个：`{id, kind: cross-sha/same-sha-ab/scaling/canary, arms:[…], primary_metric, expected_direction, mde, n_pairs, pair_id_prefix}` |
| rotation | P-15 原文 |
| stop_rule | P-14 原文 |
| started_at / finished_at | ISO8601（首个/末个 pair 起止） |
| verdicts | `{<comparison_id>: IMPROVED/REGRESSED/NO-CHANGE-CONFIRMED/UNEXPECTED-CHANGE/INCONCLUSIVE}`，与 analysis.md 一致 |

### 3.2 pairs.csv 列定义（宽表，一行 = 一次 run；old/new 两行合成一个 pair）

```
pair_id, comparison, arm, rotation(AB|BA), side(old|new), session_id, run_started_at,
criterion_group, criterion_bench, rc,
sample_size, median_ns, mean_ns, mad_ns, p50_ns, p95_ns, p99_ns, throughput_ops_per_s,
allocs_op, bytes_op, peak_retained_bytes, lock_wait_ns, lock_hold_ns, notes
```

- 空单元格 = 未采集，必须在 manifest 的 workload/metrics 里给出理由（如 iter_batched 臂的分位列、无锁维臂的锁列）。
- 同 `pair_id + arm` 的 old/new 行必须来自同一 session（跨会话漂移 ±20% 纪律；会话中断 = 重开实验，已在分析里的 pair 不得跨会话拼接）。

### 3.3 其余文件

- **raw/**：每次 run 的 criterion 输出目录整树拷贝（`CRITERION_HOME` 逐 run 重定向，或 run 结束立即拷贝——二选一，reproduce.sh 写明实际用的那种）。判据沿用 m276 §4：`Analyzing` 出现 + `estimates.json` 存在才算有效 run。
- **accounting/**：计量面逐臂 JSON：`{arm, batches, allocs_op, bytes_op, peak_retained_bytes, method, notes}`；锁探针数据同目录（`lock_wait_ns/lock_hold_ns` 字段或 N/A 声明）。
- **analysis.md**：逐比较一节：配对统计全表（§2.2 清单，log 空间 + 原始单位）→ 判定行（§2.3 规则逐条对映）→ 归因/复测记录（如有）→ 符号约定复述一行（防读错方向）。
- **reproduce.sh**：从零复现本目录的命令序列：环境预检 → 两份 `git archive` 隔离解包 → 独立 target 构建 → AB/BA 循环（互斥检查 + 逐 run 产物重定向/拷贝）→ 解析器断言（解析条目数 == criterion 自报数）→ 统计脚本（预注册种子）→ 重算 SHA256SUMS。
- **SHA256SUMS**：对本目录内**其余全部文件**（含 manifest.json、pairs.csv、raw 树、accounting 树）做 `sha256sum`，相对路径、LF 行尾；**最后一步生成**，自身不入表。

## 4. 序贯采样备选方案（默认禁用，预注册才可用）

- **默认 = 固定 pair 数**（P-14：一般 workload ≥10、竞争/长尾/内存保留 ≥20），跑满即分析，无任何中途停止；**预注册功效分析**（效应量先验 + 目标功效 ⇒ 更高 pair 数并写明算式）可替代默认档，只许调高不许调低。
- **备选**仅当同时满足：(a) 单轮成本高到固定 N 超出会话预算（机械盘 IO 臂典型）；(b) 先验预期效应 ≥ 3×MDE；(c) 预注册了带最小样本的中期检查点与显著性分配（如 10 pair 期中 α′=0.5%、20 pair 终期 α=5% 的近似 OBF 分配），且**判定只以预注册 schedule 上的最终全样本 CI 为准**。
- **风险（预注册单必须原文写明）**：可选停止膨胀假阳性；早轮同号可能是会话漂移假显著（±20% 跨会话纪律）；schedule 外 peeking 不可追溯，一经发现整批作废。

## 5. 采集前完整性门（逐条打勾后才能开跑）

- [ ] P-01…P-16 无空项；NEW SHA 非占位符
- [ ] 唯一目标改动可一句话复核（`git diff --stat OLD NEW` 与之相符，无夹带）
- [ ] 双侧独立 checkout + 独立 CARGO_TARGET_DIR 就位，互不共享增量产物
- [ ] feature 并集与该 bench target 的 Cargo.toml required-features 原文一致（禁裸 default）
- [ ] 互斥检查脚本就绪；机器无并发构建/基准/重 IO 任务
- [ ] 解析器已用一份真实 criterion 输出验证（条目数断言通过）
- [ ] 正确性判别 assert（臂内装置闸）在计时区段外的位置确认
- [ ] 本单 SHA256 已算出（入 artifact manifest.json 用）
