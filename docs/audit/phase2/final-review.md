# #254 Phase 3 独立终审（FinalAudit）

> 审计日：2026-12-13。审计员：独立终审（非实现者、非 PM；干净上下文，未读任何代理回执/transcript）。
> 基线：main == origin/main == `ef0b21b`（工作树净）。Phase 2 四段审计入库于 `493069f`（基线 112d916），
> 其后 `9545902`（PM scorecard 六行修正）、`bdcbac8`（#257）、`a23d5a5`+`b98a741`（#258/#259）、
> `b9d12c9`（D-MUT-1）、`ef0b21b`（resize 测试 CI 单点红修复）均已在本审基线内。
> 方法：只读 + 本文件为唯一可写产物。所有「已绿」均以本机实跑复核，不采信任何人的转述。

## 0. 实测门禁（验收命令，本机实跑）

```
cargo +1.96.0 test -p udf-skeleton-infra --all-features --no-fail-fast
→ rc=0；110 targets；1060 passed；0 failed；1 ignored（doctest）
  （phase2 审计期的 fx_telemetry_isolation / run_id_diagnostics AV 拦截例外本轮未复现，
    两 target 正常执行——「环境时序竞争、非代码缺陷」判定再次佐证）
cargo +1.96.0 test -p udf-skeleton --all-features
→ rc=0；149 passed；0 failed（含 #258 新增 nofx_direct 2 测 + sink_lease_upto 3 测）
cargo +1.96.0 test -p udf-std-ext --all-features
→ rc=0；566 passed；0 failed
node --test docs/view-region-reader.test.ts（D-247-3 TS 差分）
→ 15/15 pass, 0 fail
gh run list --branch main（CI）
→ 49065329969 @ ef0b21b（HEAD）= success；前两笔（b9d12c9/b98a741）failure
  由 ef0b21b 修复——与本仓「收尾债两轮 CI 红」历史模式一致，HEAD 为权威绿
```

日志存档：`verify/2026-12-13-finalaudit/{infra-test,skeleton-test,stdext-test}.log`（gitignored）。

---

## 1. 逐层复核一：phase2 四段 54 组抽查（每组 ≥1 关键断言对源码/测试实锤）

抽样覆盖 **54/54 组全命中**（每抽锚点均为「审计文件声称的测试名/文档锚在当前 main 存在且内容相符」；
行号相对审计基线 112d916 有 ±20 行内漂移，均如实记录）。confirmed/disputed/分界分优先抽：

| 切片 | 抽查命中（代表性锚点，全部 ✓） |
|---|---|
| A（G01–G16） | G01 `#[diagnostic::on_unimplemented]`（lib.rs:111）+ blanket :171；G02 compile_fail EffectId :214-219、`effect_buf_refuses_pushes_past_the_effect_cap` :1577、`remaining_limit` 三态 :1657、StagingLease 预算测 :1785、空区间禁令 :327；G03 `NoFx` 只收 Infallible :910-912、at-most-once :880；G04 compile_fail ×2 :993/:1280、`ActionSender::new` Send+Sync :959；G05 闭门对照表 :1214-1220、「本地留存、未入库」注记 :1270（#258 已落）；G06 append doc「参考实现的约束，不是本端口对实现方的契约」:1422（#258 已落）+ Restore compile_fail :1458；G07 `SinkLease::upto` :121 + `sink_lease_upto.rs` 3 测（#258）；G08 `advance_overflow_fails_closed` :256 + 毒锁 `into_inner` :167；G09 NotUnicode OsString 保真 :52/:129；G10 `float_nan_is_never_equal_to_itself` :354 + fields_alloc 在案；G11 `get_or_insert_with` 归属补齐 :565 + 真毒化测试 :602-603；G12「显式 Err，禁静默落 cwd」:25；G13 版本号水位/宿主义务/允许合并 doc :13-42；G14 `nth==0` 显式 Err :115 + LIFO 配对 + `json_object_preserves_order_and_duplicates` :297；G15 resize 事前校验 :227/:311；G16 `PROTOCOL_VERSION` :30 + `docs/view-golden/` 10 `.bin` + TS 15/15 实跑 |
| B（G17–G29） | G17 `u32_max_attempt_saturates_without_panic` :79；G18 锁外 `hash_with_seed` :256 + 锁内探针机制（`WouldBlock` 判据+非空断言 :1699-1768）+ `cache_hash_reentrant.rs` 2 测——**fixed-partial 裁决与代码逐字一致**；G19 `format_duration_max_no_overflow` :137；G20 孤立代理项三类 :997 + Display 契约 :1059；G21「威胁模型（#252 显式化）」:43；G22 `hash_version_pins_algorithm_set` :273；G23 `layout_matches_rfc9562_v4` :440（RandomId 6 测在案）；G24 size_hint 公式化 :171/:264；G25 `MAX_INPUT_BYTES` 读满即停 :64/:71-74；G26 verbatim 剥离/透传 :140/:175 + paths_alloc 在案；G27 `concurrent_refill_consume_conserves_tokens` :104 + `clock_sample_regression_never_rewinds_or_overissues` :149；G28 `no_attempt_after_budget_deadline` 同步 :249 / 异步 :550；G29 墓碑两测 :34/:75 + `heap_len()` :626 + `worker_restart_resumes_pending_registrations` :32 |
| C（G30–G42） | G30 字节面编辑距离/多字节截断 :456-461；G31 `catch_unwind` 边界 :98 + TLS 测试窗口 :109；G32 毒锁 fail-fast 文案 :53 + 取号=插入序 :250-261；G33 三病理终点 :37-39 + seq 单调 :44；G34 `NoRuntime` 锁外预检 :100 + `fx_close_order` waker-seam 确定性构造 :35-82；G35 `Script` 四步 Emit/Panic/Never/Run :30-36；G36 零实现纪律+毒锁 :16；G37 恢复事务 sync 屏障 :40-43 + 发布协议 :425-433 + `jr246_*` 9 测；G38 `WriterInProgress{sequence}` :263 + `duplicate_binding_id_rejected_first_middle_last` :435；G39 `RetryExhausted` :10 + seqlock 读侧字段；G40 `mask_secrets` :315 + 递归屏障 `warned` AtomicBool :757/:106；G41 同屏障 + `logx_sink_recursion` 2 测；G42 `bridge_events_to_tracing` :55 + 六分支桥级测试 + seq 单调并发测 + 三臂分配计量（#257 全落，见 §5） |
| D（G43–G54） | G43 `max==0` 构造期 panic :64-68 + `LIVE_ALLOCS` 累计面 :179 + `arm()` 探针 :314 + Weak/Arc 两态新测 :724/:769（#259）；G44 `in_flight` 读数与快照口径 :460/:856-870（D-248-2）；G45 `ReturnGate` cfg(testing)+doc(hidden) :481-495 + 独立证据 `return_gate.rs` 3 测（#259）；G46 `alloc_sites!` 静态表 + alloc_site 10 测；G47 `SelfJoinError` :1108 + ReservationGuard 毒锁恢复 :1160-1199 + `resize_shrink_while_queue_full_keeps_rejecting_without_loss` :1308（#259）；G48 last-hit 提示 :152/:579/:1353 + `shard_quotas()` :1535 + object_pool 51 测；G49 `deep_saturation_resize_caller_runs_combo` :562（#259）；G50 `per_class_max` 聚合宇宙消歧 :112-115/:156-157；G51 `route_misses` 读侧 :501/:518/:684；G52 `transactional_reduce` :53 + 嵌套链 panic 两测 :498/:541（#259）；G53 装甲表 11 行 :44-49 + 并发共享报告测试 :223 在案（PM 已翻正）；G54 `DEFAULT_MAX_LAYER_DEPTH=128` :61 + `read_bounded` :117-123 + `save_failure_leaves_existing_target_untouched` :221（#259） |

**结论**：四段审计的断言面与当前 main **无一处失实**；「confirmed-bug = 0」在抽样范围内成立。
审计文件自我声明的浅审覆盖（G29 内核逐行、G53 埋点序两行锚）如实标注，本审不重复展开。

---

## 2. 逐层复核二：scorecard 全表（含终审改分与 Perf 补录）

- **完整性**：基线表 G01–G54 × 八维分数齐全（本审逐行读过）。
- **「无 10/10」**：grep `\| 10 \|` 全表 **0 命中**；Perf 最高 8（G38）、Test 最高 9。符合 issue 验收原则「不得预设满分」。
- **「无配对数据不得升 10 / 无配对 ≤5」纪律**：
  - 有配对数据的升分仅三组：G38 Perf 4→8（0.070×，9/9 臂 10 轮 OLD↔NEW 交替）、G39 Perf 3→7（alloc 峰值 33×→≈1× 配对）、G48 Perf 5→6（0.97x 8/8 轮）——均有配对协议背书。**纪律未被违反**。
  - #256 补录（G09/G44/G50/G54 3→5 / 4→5）全部 ≤5，且 `9545902` 的 commit 与 diff 逐行核对一致（六行+补录行更正：单轮→三轮、G54/G09 面拆分标注）。
  - 其余「无基准 → Perf ≤4」口径执行一致（唯一口径张力：G10/G11 Perf 5 靠 fields_alloc/lint_alloc 分配级测试证据而非 criterion 臂——证据存在且可复现，判「有据」；G31 同款差异已被 AuditC2 如实登记，不改分合理）。
- **终审改分 19 组**（G06/G18/G21/G27/G28/G29/G34/G37/G38/G39/G40/G41/G44/G48/G50/G51/G52/G53/G54）逐组抽验证据锚在当前 main 成立（G37 jr246×9、G54 config_depth 12 测含判别力守卫 :238、G29 墓碑/重启、G34 fx_close_order waker-seam、G41 递归屏障、G50 per_class_max、G52 嵌套 panic 等，见 §1/§4）。**未发现虚高行**。
- **发现的过期/失准处（非虚高，是滞后）**：见 §7 Findings #1–#3。

---

## 3. 逐层复核三：trait-contract-audit（32×8）抽 3+ trait × 3+ 项

| trait | 抽查项 | 实锤结果 |
|---|---|---|
| T05 `Store` | ①非 dyn-safe 声明 ②Cancellation=闭门对照表 ③Blocking=阻塞至完成边界 | ①`Box<dyn Store>` 需装箱说明 lib.rs:1176 + `subscribe` 泛型参 ✓；②对照表 lib.rs:1214-1220（dispatch no-op / sender false / subscribe 静默登记）✓；③七条契约+死锁边界 :1246 附近 ✓ |
| T18 `NotifySink` | ①Send+Sync+'static 超trait ②宿主义务（O(1) 非阻塞、允许合并）③版本水位语义 | ①notify.rs:68 ✓；②:39-42「实现契约（宿主义务）」+ 允许合并条款 ✓；③:13-21 版本冻结/闭门登记 ✓ |
| T23 `AsyncSleeper` | ①RPITIT 方法 ②future: Send 签名钉死 ③零三方 | ①②retry.rs:458 `fn sleep(&self, d) -> impl Future<Output=()> + Send` ✓；③签名无 tokio 类型 ✓ |
| T25 `Journal`（加抽） | ①`DynJournal` dyn-safe 别名 ②Emit 回灌不入账语义 | ①journal.rs:341 ✓；②:293-295 ✓ |
| T09 `Clock`（加抽） | ①Send+Sync 超trait ②MockClock 溢出 fail-closed | ①clock.rs:55 ✓；②:256 测 ✓ |

计数复核：三 crate `pub trait` 枚举 = skeleton 21 / std-ext 2 / infra 9 = **32** ✓；排除项
（`SnapshotSource`/`LocalNotify`/`TlvSink` 私有、`TreeState` 私有模块内）与源码一致 ✓。

---

## 4. 逐层复核四：defects.md 翻正行实证（抽 9 条，超出要求的 5 条）

| 条目 | 当前 main 实证 | 判定 |
|---|---|---|
| D-246-1 confirmed-fixed | journal.rs 恢复事务 sync 屏障（模块注 :40-43）+ `tests/journal_recovery.rs` `jr246_*` 恰 9 测全绿 | ✓ 翻正成立 |
| D-246-2 confirmed-fixed | 发布协议 temp sync→hard_link→unix 父目录 sync（:425-433）+ `jr246_publish_leaves_no_temp_orphan` | ✓（unix 真平台臂归 CI，本机为弱保证直通路径——台账已如实声明） |
| D-247-1 confirmed-fixed | `duplicate_binding_id_rejected_first_middle_last` 在案；50k 0.070× 配对数据随 receipt 存档（本审未复跑 criterion，见未覆盖面） | ✓ |
| D-248-1 lead-partially-disproven & addressed | `shard_quotas()` :1535 + last-hit 提示（快路径零 TLS 写）+ 11 测；偏斜判定如实挂 perf.yml 指针 | ✓ 口径一致 |
| D-251-2 confirmed-fixed | 墓碑摊还两测 + `heap_len()` 诊断 :626 | ✓ |
| D-252-1 confirmed-fixed | `DEFAULT_MAX_LAYER_DEPTH=128` :61 + `config_depth.rs` 12 测 + **判别力守卫** :238（闸常数调大即红） | ✓ |
| D-253-1 confirmed-fixed | `ci.yml` api-compat job :435-448，`cargo-semver-checks-action@v2` + `baseline-rev: origin/main` | ✓ |
| D-253-3 disproven-stale | consumer-sim job :362-411（三夹具 build/test/run + tokio 树反向控制 :387）真实存在 | ✓ 证伪成立 |
| D-253-4 resolved | `trait-contract-audit.md` 在 main（§3 已抽验）+ D-257-1（G42-3）已落 defects.md | ✓ |

---

## 5. 逐层复核五：#257/#258/#259 交付 vs 各自验收

### #257（G42 桥）
| 验收项 | 仓库证据 | 判定 |
|---|---|---|
| 六分支桥级端到端测试（红→绿证据） | `tests/tracingx_bridge_branches.rs`：`bridge_emits_{effect_forwarded,reducer_interrupted,notified,rejected,feedback_budget_exceeded,segment_effect_overflow}_branch` 六测 + 断言转译产物 target+kind+seq（非仅不 panic）；本 run 全绿。「红→绿」以测试判别力结构佐证（断言具体产物），红态运行记录未归档 issue（见 Findings #6） | ✓（附注） |
| 分配计量（计数分配器桥开/关两态） | `tests/tracingx_bridge_alloc.rs` 三臂（桥关 / 桥开无订阅者 / 桥开+fmt 订阅者），本 run 绿 | ✓ |
| G42-3 复核结论落 defects.md | D-257-1 行在案（结构链+上游测试+桥级并发证据三段），裁决 resolved | ✓ |
| 性能铁门 >15% 归因 | 实现零改动（`bdcbac8` stat 证实 tracingx.rs 未动）⇒ 无偏移归因义务；alloc 面三臂已归因（订阅格式化 0-1 allocs、3 allocs 残余归因 panic 机制） | ✓（按其设计提案口径） |
| scorecard G42 Test 6→8 / Perf 证据更新（独立复核后） | **未做——该项明文等待本独立复核**。本审裁定：Test 6→8 **有据**（六分支+并发+计量三面新证据，全绿）；Perf 3→5 **符合 #256 同款口径**（observability_tracing 两臂首轮基线在案，无配对 ≤5）；证据列应更新（现仍写「消费面 doctest」） | ◐ 本审给出建议分（§7 #1） |

### #258（skeleton 四项）
1. NoFx 直测：`tests/nofx_direct.rs` 2 测（形态断言 + Cancel 空转不 panic）✓；2. rustdoc gitignored 路径注记：lib.rs:1270「该路径**本地留存、（未入库）**」✓；3. append doc 措辞：lib.rs:1422 逐字落位 ✓；4. `SinkLease::upto` 直测：`tests/sink_lease_upto.rs` 3 测（夹取/留差额/空转记账）✓。
零 API/行为变更：`a23d5a5` 中 lib.rs 仅 ±11 行 doc 注释 ✓。skeleton 全量 149 绿 ✓。**验收全覆盖**。

### #259（尾段批量）
- 修复 6：G43 Weak 两测、G45 return_gate 3 测、G47 resize×拒绝（缩容×队满×不丢失 + 扩容解拒）、G49 组合注入、G52 嵌套 panic 两测、G54 save 失败（fixed-partial 如实）——全部在案且本 run 全绿 ✓。
- 登记 5（design-tradeoff）+ 指针 1（G48 梯度→perf.yml）+ 归 PM 1（scorecard 四点 → `9545902` 已落）——处置表 D-259-* 行齐备 ✓。
- G48 判定未越权（只挂指针）✓；零产品码改动（commit stat 全为 tests/docs）✓；门禁：本审三套件 + CI HEAD 全绿 ✓。**验收全覆盖**（两处「红→绿证据未归档 issue 评论」同 Findings #6）。

---

## 6. 五层复核总判定

**54 组八维现分全部有据**；四段审计断言面 0 失实；confirmed-bug = 0 与 trait 面 gap = 0 相互印证成立；
「无配对不升 10」与「无配对 ≤5」两条纪律**均未被违反**；「全表无 10/10」成立。

## 7. Findings（分级）

| # | 级别 | 位置 | 问题 | 修法方向 |
|---|---|---|---|---|
| 1 | 建议改分 | scorecard G42 行 | Test 6 滞后于 #257 新证据（六分支桥级+并发 seq+分配计量全绿）。独立复核裁定：**Test 6→8**；Perf 3→5（#256 两臂首轮基线在案，无配对 ≤5 口径，与 G09/G44/G50/G54 同款）；证据列更新为 `tests/tracingx_bridge_branches.rs`、`tests/tracingx_bridge_alloc.rs` + criterion/observability_tracing/；扣分理由行更新（热路径失真证据已由三臂计量部分收口，余「无配对」） | PM 按本裁定改分（本审禁碰 scorecard） |
| 2 | 建议修注 | scorecard G08 行 | 「无 clock 专项测试文件」注记过期：clock.rs 现有 11 内联测 + doctest（本审实锤 `advance_overflow_fails_closed` :256 等，套件绿）。AuditA2 已提请、`9545902` 未含此行。Test 6 可升 7-8（装甲逐条对表证据在案） | PM 修注+改分 |
| 3 | 建议修注 | scorecard G16 行 | 「跨语言 golden vectors 缺失见 D-247-3」引用过期：D-247-3 已 confirmed-fixed（夹具+差分本审复跑 15/15） | PM 修注 |
| 4 | 建议修注 | scorecard「终审后分布」行 | 汇总下界与表格不符：实际 Conc 7-8 / Perf 3-8 / Test 6-9（写为 6-8 / 5-8 / 7-9）。属汇总句失准，非评分失准 | PM 修一句 |
| 5 | 吹毛 | #254 历史评论计数 | 「终审 21 组改分」vs 表 19 行；「8 处修正」vs `9545902` 7 行变更。历史评论计数漂移，以当前文件为准 | 无需动作 |
| 6 | validation-gap（流程） | #257/#258/#259 三票 | 三票仍 OPEN、验收框未勾、红→绿运行记录未归档为 issue 评论（交付本体已入库且本审复验绿）。#254 收口流程要求子票先关 | 子票补证据评论（引用本文件 §5 + commit 链）后关闭 |
| 7 | validation-gap（已登记，维持） | D-259-G48-gradient / D-259-G54-save / D-MUT-1 | 梯度差 INCONCLUSIVE 归 perf.yml、save 中途注入需 seam、变异三盲区（GH#260）——均为**如实登记的悬置项**，不构成 #254 关票障碍（符合「无法证明就保留真实分数」原则） | 归 perf.yml / 后续票，不动 |

无 confirmed-bug 级 finding。

## 8. #254 关票裁决：**有条件可关**

条件清单（全部为收尾动作，无产品码改动）：
1. PM 按 §7 #1–#4 落 scorecard 四处（G42 改分+证据列、G08/G16 修注、汇总句下界）；
2. #257/#258/#259 补交付评论（可引用本文件 §5）并关闭；
3. （可选）#254 关票评论引用本文件为 Phase 3 独立终审证据。

三项落定后 #254 可关。**不可关的障碍不存在**：无 confirmed-bug、无虚高分、无未申报的破坏面；
悬置项（G48 梯度判定、save 中途注入、变异盲区）均已按台账纪律如实挂指针，符合 issue 验收原则
「不得预设满分；无法证明就保留真实分数」——当前全表无 10/10 即为该原则的执行结果。

## 9. 本审未覆盖面（如实声明）

- criterion 历史配对数值（G38 0.070×、G48 0.97x、cache 0.98-1.00）未本机复跑——采信库内存档
  （`verify/2026-12-13-wave2/` criterion 目录 + bench256-receipt + headline jsons 在盘），测试面与
  源码锚已实锤；
- unix/mac 门控测试（fsx symlink/权限、config_permissions、journal 目录 sync 真平台臂）本机
  Windows 不可执行——以 CI 三平台 HEAD 绿 run（49065329969）为权威闸；
- G29 内核 SettleGate/Shared 状态机逐行推演、G53 埋点序两行专项锚——沿 AuditB2/AuditD2 的浅审
  声明未重复展开；
- perf.yml 的 G48 梯度统计仲裁、GH#260 变异盲区收口——悬置项本体，不在本审范围。

## 10. 产物清单

- 本文件：`docs/audit/phase2/final-review.md`（唯一可写产物）
- 测试日志（gitignored）：`verify/2026-12-13-finalaudit/infra-test.log`、`skeleton-test.log`、`stdext-test.log`
