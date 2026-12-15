# 预注册单：2026-12-14-g06-journal-flush-replay（#276 Phase B 首张示范）

> 模板：`docs/audit/performance/preregistration-template.md`（§1 P-01…P-16 / §2 统计协议 / §3 artifact 契约）。
> 状态：**待执行**（NEW SHA 占位符未回填前禁采集；采集开始后本单不可变，修正=新建修订版）。
> 执行程序：`docs/audit/performance/execution-runbook.md`。

## P-01…P-16 字段

- **P-01 G 组**：G06（持久化端口）；同域承载 G37（JSONL 账本，infra 参考实现）——两组共用同一证据面（ledger §2 G06/G37 行），本实验同时是 G37「OLD↔NEW 配对对象（升分硬门槛）」的首个配对档。
- **P-02 logical_bench_id**：主 = `journal/journal_flush_replay_recovery`；辅 = `journal/journal_append_line`（跨组参考锚，仅作无变化守护，不参与 flush 归因——flush 归因只认同组同形臂，禁跨组差分）。
- **P-03 测量层**：**infra 参考实现**（`JsonlJournal` 实现 skeleton `JournalPort`；端口层零实现，端口本体 N/A 已按 na-adjudication.md 声明——本实验证据记 infra 实现层，不记契约层）。
- **P-04 适用维度**：

| 维 | 状态 | 说明 |
|---|---|---|
| 规 | ✓ | 记录大小三档（small/medium/large）+ replay 规模三档（1k/10k/100k） |
| 并 | N/A | JournalPort 单写者顺序契约（ledger G06 行已声明），宿主/实现层并发不伪造 |
| 生 | ✓ | replay / 崩溃残尾恢复 / 冷文件创建（既有臂） |
| 竞 | N/A | 同并 |
| 分 | ＋→✓ | 本实验起 allocs/op 与 sync 屏障单独报告（C4）；既往缺报告 |
| 吞 | ✓ | 延迟与吞吐全臂报告 |
| 缩 | ＋ | replay 1k/10k/100k（C2）；append 深度不适用（顺序文件） |

- **P-05 OLD SHA**：`41b02ce4a1d1`（全量 41b02ce4a1d14453fdb8b50d8bc25dc6e37e0b1d = 当前 main HEAD）。
- **P-06 NEW SHA**：`ef0125fb7725`（全量 ef0125fb7725a15ea89eb3b67e2728066fce5b1f；2026-12-15 采集前回填）。
- **P-07 唯一目标改动**：**benches-only**——在 `journal_flush_replay_recovery` 组内新增同形臂：`append_flush_{medium,large}_hot`、`append_noflush_{small,medium,large}_hot`（small 的 flush 侧 = 既有 `append_flush_small_hot`）、`replay_10k_small_records`、`replay_100k_small_records`，及 infra_allocs 形态的 journal 计量扩展（或等效独立计量面）；**`src/` 零改动**。若实现中发现必须动 src/，本单作废重立。
- **P-08 隔离声明**：`verify/2026-12-14-g06/iso/old/` 与 `…/iso/new/` 两份独立 `git archive` 解包（禁 worktree/主仓 checkout）；`CARGO_TARGET_DIR` 分别指向 `…/iso/{old,new}/target-bench`（路径含仓库内 target-iso 同级，机械盘就地，不跨盘）。
- **P-09 环境**：
  - OS：Windows 10.0.26200；CPU：i9-9900K ×16 逻辑核（固定频率策略不可控，以配对消减）
  - Rust：cargo+rustc **1.96.0 pinned**（`cargo +1.96.0` 全程；本机 stable 通道 ICE 遗症纪律）；target x86_64-pc-windows-msvc
  - allocator：host = Windows 系统堆；bench 二进制全局 = **CountingAllocator**（infra 正典面：每分配 4 次 Relaxed RMW + 每释放 3 次；CPU 密集臂已知偏差 +6%～+38%、零分配臂 ≤±1.1%，m276 §1.3 区间表——判读纪律见模板 §2.4）
  - features：`--no-default-features --features tokio,journal,memgov,testing,pool,view,compose`（Cargo.toml `[[bench]] infra` required-features 原文，禁裸 default）；计量面（若走 infra_allocs 扩展）另按其 required-features 并集
  - profile：bench（criterion，debug_assertions=false）
- **P-10 workload 参数**（臂 × 参数全表）：

| 臂（组内名） | 存在于 | 记录 | 迭代形态 | 说明 |
|---|---|---|---|---|
| append_flush_small_hot | OLD+NEW | small（label "bench"，≈22B/行） | iter | append+flush（BufWriter flush+sync_all 真屏障） |
| append_flush_medium_hot | NEW | medium（label "m"×64，≈86B/行） | iter | 同上，同形 |
| append_flush_large_hot | NEW | large（label "x"×512，≈534B/行） | iter | 同上，同形 |
| append_noflush_small/medium/large_hot | NEW | 同上三档 | iter | 同形去屏障：只 append 不 flush |
| append_flush_batch_100 | OLD+NEW | small | iter | 100 append + 1 flush（批持久口径） |
| replay_1k_small_records | OLD+NEW | small×1000（≈22KB fixture） | iter | open+replay 全量消费 |
| replay_10k_small_records | NEW | small×10⁴（≈220KB fixture） | iter | 新增 |
| replay_100k_small_records | NEW | small×10⁵（≈2.2MB fixture） | iter | 新增；fixture 预建计时区段外，seed-if-missing + 行数校验缓存复用 |
| replay_1k_large_records | OLD+NEW | large×1000 | iter | 大记录锚 |
| recovery_tail_torn_1k | OLD+NEW | small×1000+残尾 | iter | 恢复面 |
| append_record_too_large_err | OLD+NEW | large vs limit=128 | iter | 拒绝路径 |
| cold_create_append_flush | OLD+NEW | small | **iter_batched**（cold-start 显式注册） | create+append+flush 含文件创建；p50/p95/p99 = N/A |
| journal_append_line（他组参考锚） | OLD+NEW | small | iter | 缓冲态无 flush 基线 |

  - worker/线程池：不适用（单写者同步 API，无运行时）；夹具目录 = 各自隔离 checkout 的 `target-iso/`（bench 代码既有纪律，禁系统 TEMP）。
  - replay fixture 写盘预算：全实验约 ≤5MB（seed-if-missing 后），符合机械盘低 IO 纪律。
- **P-11 主指标 / 次指标**：主 = 每 op 延迟（criterion 中位，ns/op）；次 = p50/p95/p99（iter 臂）、吞吐（ops/s 或 elements/s）、**allocs/op、bytes/op（文件增量）、peak retained bytes（C4 计量面）**；锁等待/持锁：N/A（无共享锁维）。
- **P-12 预期方向**（逐比较）：

| 比较 | 内容 | 预期 |
|---|---|---|
| C1 sync 屏障表征 | 同组同形 flush vs noflush，逐记录大小（3 对臂） | flush 侧显著更贵（fsync 屏障 ms 级 vs 缓冲亚 µs），log(flush/noflush) ≫ ln(1.10)；**barrier 成本逐档单独报告**（µs/ms，非 log 唯一呈现） |
| C2 replay scaling 表征 | replay 1k/10k/100k | 近线性 scaling（10k/1k ≈ 10、100k/10k ≈ 10，容差内偏离须归因：open 固定开销摊薄/IO 缓存/分配）；纯表征无 IMPROVED/REGRESSED 判定 |
| C3 OLD↔NEW 无变化守护 | 8 个双侧共有臂 + journal_append_line 锚 | **等价假设**：全部臂 CI ⊆ ±MDE 带（bench-only 改动不应移动任何读数）；越出 = UNEXPECTED-CHANGE ⇒ 归因复测（隔离失败嫌疑：夹具位置/feature 漂移/codegen） |
| C4 allocs/op 单独报告 + 金丝雀 | 计量面：全部 append 臂逐档 allocs/op + bytes/op；replay 臂 peak retained | 表征报告；**金丝雀**：8 个共有臂 OLD↔NEW allocs/op 应逐位相等（bench-only 改动不改变分配 profile）——不等 = 隔离失败信号，C3 一并复测 |

- **P-13 MDE**：C1/C3 = **10%**（延迟 CPU 面；依据：m276 §1.3 配对可重复性 5/5 同号在 +6% 已可达，10% 留余量）/ **15%**（IO 主导臂：append_flush 家族、replay 家族、cold——机械盘会话漂移 ±5~15% 混号实证，10% 在 IO 臂不可判）；C2 纯表征不设 MDE；C4 金丝雀不设 MDE（逐位相等判据）。
- **P-14 采样与停止规则**：
  - pair 数 = **固定 20**（journal 全域 IO 面，按竞争/长尾档取 20；无序贯方案）。
  - criterion 采样：`journal_flush_replay_recovery` 组 = 代码内设置（sample_size 20 / warm-up 300ms / measurement 1s）；`journal_append_line` = CLI 同参数覆盖。**组级设置与 CLI 冲突时以 session.json 实测为准记录**，同臂双侧参数不一致 = 该 pair 无效。
  - 全部 20 个 pair 必须同一会话完成；会话中断 = 重开（pairs.csv session_id 校验）。
  - 异常中止：臂内正确性 assert 失败 ⇒ 修装置、本单作废重立；互斥违规/rc≠0 ⇒ 该 pair 作废并**同 pair_id 立即补跑**（补跑替换不追加；被替样本留存 `raw/<pair_id>_<side>.discarded/` 并在 notes 记原因；禁因读数不满意补跑）。
- **P-15 AB/BA 平衡顺序**：奇数 pair AB（OLD 先）、偶数 pair BA（NEW 先）→ ABBA 循环；每 pair 起止各做一次互斥检查。C1 的 A/B 臂序同轮内随 SHA 序固定（flush 家族先于 noflush 家族），不另轮换（两侧同 SHA，时序漂移由 20 pair 跨轮吸收）。
- **P-16 pair ID 规则**：`C<k>-p<NN>`：C1-p01…C1-p20（逐记录大小共用 pair 序，臂名列区分）、C3-p01…C3-p20、C4-a01…a05（计量轮，5 轮 OLD/NEW 交替）；C2 复用 C1 的 NEW 侧 run（同 invocation 采集，分析时按臂拆分）。

## 落盘路径（artifact 目录契约 §3）

```
docs/audit/performance/journal/journal_flush_replay_recovery/41b02ce4a1d1_<impl-sha12>/
```

manifest.json 比较块（实现时按 §3.1 填）：

```json
"comparisons": [
  {"id": "C1", "kind": "same-sha-ab", "arms": ["append_flush_small_hot", "append_noflush_small_hot", "append_flush_medium_hot", "append_noflush_medium_hot", "append_flush_large_hot", "append_noflush_large_hot"], "primary_metric": "median_ns", "expected_direction": "flush 侧更贵", "mde": 0.10, "n_pairs": 20, "pair_id_prefix": "C1-p"},
  {"id": "C2", "kind": "scaling", "arms": ["replay_1k_small_records", "replay_10k_small_records", "replay_100k_small_records"], "primary_metric": "median_ns + throughput", "expected_direction": "近线性", "mde": null, "n_pairs": 20, "pair_id_prefix": "C1-p"},
  {"id": "C3", "kind": "cross-sha", "arms": ["journal_append_line", "append_flush_small_hot", "append_flush_batch_100", "replay_1k_small_records", "replay_1k_large_records", "recovery_tail_torn_1k", "append_record_too_large_err", "cold_create_append_flush"], "primary_metric": "log(NEW/OLD) median_ns", "expected_direction": "no-change", "mde": "逐臂按 P-13：0.10（CPU 面：journal_append_line、append_record_too_large_err）/ 0.15（IO 面：其余六臂）", "n_pairs": 20, "pair_id_prefix": "C3-p"},
  {"id": "C4", "kind": "canary", "arms": ["append_flush_small/medium/large_hot", "append_noflush_small/medium/large_hot", "replay_1k/10k/100k_small_records"], "primary_metric": "allocs_op / bytes_op / peak_retained_bytes", "expected_direction": "共有臂逐位相等 + 新臂表征", "mde": null, "n_pairs": 5, "pair_id_prefix": "C4-a"}
]
```

## 预算

- 构建：2×（~6 min/侧，隔离 target，冷构建）；采集：每 pair ≈ OLD 8 臂 + NEW 17 臂 ≈ 70s ⇒ 20 pair ≈ 24 min；计量轮 ≈ 5 min；分析 < 5 min。**总计 < 1 小时，单会话内完成**。
- 写盘：fixture ≤5MB + criterion raw 树 ≈ 数十 MB，机械盘纪律内。

## PM 裁决补记（2026-12-15，采集前落定，模板 §0.1 修订）

1. **写盘预算口径**：≤5MB 按「单夹具目录」计——实测单目录 3.3–3.66MB 达标；全局聚合 7.3MB 超出部分属 seed-if-missing 持久缓存（可再生），不构成噪声预算违约。
2. **C4 金丝雀承载面修订**：OLD（41b02ce）的 infra_allocs 无 journal 计量组——journal alloc 臂改为 NEW 侧纯表征数据（descriptive，不做 OLD 逐位相等比较）；逐位相等金丝雀由 log/config 计量臂（OLD/NEW 共有）承载。
3. **noflush 臂 IO 量知悉**：正式采集 NEW 侧累计 ~10GB 顺序写（机械盘濒危背景）——顺序写为最低应力模式，<1h 会话预算不变；执行中若 pair 时长漂移超出 IO 臂 MDE（15%）按 INCONCLUSIVE 处置并记录。
4. **台账 G06/G37 行臂数同步**（7 臂 → 14 臂）留待下一改分波次（docs/audit 属 PM，随改分批统一）。

## 采集前门（模板 §5 清单逐条打勾后开跑）

- [x] NEW SHA 回填（非占位符）；`git diff --stat OLD NEW` = docs/audit/performance 协议层三件（runbook/template/本单，协议工件非代码）+ benches/infra.rs(+90) + benches/infra_allocs.rs(+138) + benches/manifest.toml + Cargo.toml required-features 计量面扩展；src/ 零改动（2026-12-15 实测）
- [x] 双侧隔离目录 + 独立 target 就位；feature 并集与 required-features 原文一致（2026-12-15：iso/{old,new} 各自 CARGO_TARGET_DIR=target-bench；infra=七 feature 并集、infra_allocs=八 feature 并集，4 exe 构建 rc=0）
- [x] 互斥检查脚本就绪；本单 SHA256 已算出待入 manifest（互斥检查内建于 verify/2026-12-14-g06/collect.py：tasklist 全镜像按 cargo/rustc/link/ld/cc/clang/infra- 前缀判违规，pair 起止各一次）
