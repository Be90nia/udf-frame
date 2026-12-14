# Batch F-b 变异 target map（G28–G54 剩余 20 组）— #266/#267 批次 F 前置（后半）

> 性质：**只读登记**（pre-registration），对应 seven-dim-gap-index 批次 F 行（P5 长尾 A「全组 Test 变异 map 剩余」G28–G54 半）。
> 行号锚定 **HEAD `8588a198`（2026-12-14）**；实施时把各 entry 逐条拷入 `mutants.json`
> （runner v1.0.0 语义：`old` 锚必须在源文件**恰命中一次**，红/绿两相）。
> 每组建义 **2 只代表性变异（非穷举）**；总数 **40（=本半上限）**。
> `direct` 字段 = 单变异红相复现的直接 cargo 调用（绕过 runner 包装；绿相 = 同命令去变异复跑）。
> 全部杀手测试均为 **HEAD 既有测试**（本登记零补测依赖）；锚唯一性已逐条机械预检（40/40 恰命中一次）。

## 范围裁决（登记边界）

- **批次 C 已登记面不重复**：G32（runtime）/G34（fx）/G37（journal）/G47（pool）/G48（objpool）/G53（shutdown）
  六组已在 `map-batchC.md` 登记 19 只且 runner 全 killed——本文件不涉。
- **G29 定时调度器：已登记裁决，不新增**。M-scheduler-01/02（wave2，墓碑回收触发下界 + 占比阈值等值点）
  已在 `mutants.json` 登记；#263–#265 合并后 HEAD 复验全 killed（batch C 冷构建复验记录）。G29 的
  mutation map 覆盖已成立，剩余缺口是并发交错确定性（⑦，批次 B/G 范围）非变异面；本批不重复登记同义靶点。
- **G35 仍登记**（其 Test 行虽未引①，但 testing.rs 有 HEAD 内联测试可作确定性杀手——simrt 组 2 只成立）。

## 组配置（`mutants.json` `groups` 追加形状）

| 组 key | G# | package | features | args | timeout |
|---|---|---|---|---|---|
| `retry` | G28 | udf-std-ext | （无 feature，常驻） | `--test retry` | 900s |
| `text` | G30 | udf-std-ext | （无 feature，常驻） | `--lib` | 900s |
| `embed` | G31 | udf-std-ext | log-embed | `--lib` | 900s |
| `audit` | G33 | udf-skeleton-infra | runtime | `--lib --test audit_dispatch_delivery --test audit_gate_generation --test audit_callback_reentrancy` | 900s |
| `simrt` | G35 | udf-skeleton-infra | testing | `--lib` | 900s |
| `pmock` | G36 | udf-skeleton-infra | testing | `--test parse_mock_contracts` | 900s |
| `viewb` | G38 | udf-skeleton-infra | view,runtime | `--test view_bridge_test --test view_region_wire --test view_cells_two_phase` | 900s |
| `rread` | G39 | udf-skeleton-infra | view,runtime | `--test view_region_wire --test view_region_scan` | 900s |
| `logfs` | G40 | udf-skeleton-infra | log（⇒log-fs） | `--test log_event_framing --test logx_soft_failure --test log_retention` | 900s |
| `logfac` | G41 | udf-skeleton-infra | log | `--test logx_channels` | 900s |
| `tbridge` | G42 | udf-skeleton-infra | tracing | `--lib --test tracingx_bridge_branches --test tracingx_bridge_alloc` | 900s |
| `memgov` | G43 | udf-skeleton-infra | memgov | `--lib --test memgov` | 900s |
| `mempool` | G44 | udf-skeleton-infra | pool（⇒memgov） | `--test memory_pool` | 900s |
| `rgate` | G45 | udf-skeleton-infra | pool,testing | `--test return_gate --test memory_pool` | 900s |
| `asite` | G46 | udf-skeleton-infra | runtime,pool | `--test alloc_site` | 900s |
| `ptp` | G49 | udf-skeleton-infra | pool（⇒memgov） | `--test pooled_thread_pool` | 900s |
| `sclass` | G50 | udf-skeleton-infra | pool | `--test size_class_pool` | 900s |
| `compose` | G51 | udf-skeleton-infra | compose,log,memgov（compose⇒runtime） | `--test compose_branch_budget --test counter_concurrency` | 900s |
| `cmut` | G52 | udf-skeleton-infra | compose | `--test compose_mut --test compose_matrix_mut_equivalence` | 900s |
| `config` | G54 | udf-skeleton-infra | config-json | `--test config_limit --test config_depth --test config` | 900s |

face 依据：`lib.rs` 门控 + 各测试文件 `#![cfg(...)]` 头（逐一核对）；runner 惯例为**加法式** `--features`。
`compose` 组 face = compose+log+memgov：M-comp-01 杀手 `counter_concurrency`（cfg=runtime+compose+log）、
M-comp-02 杀手 `compose_branch_budget`（cfg=compose+runtime+memgov）两文件在该 face 下均编译且可跑。
`logfs` 组 face = log（叠 log-fs）：M-logfs-01/02 主杀手文件 `log_event_framing` cfg=log；`logx_soft_failure`（log-fs face）作次杀手。

## 逐变异登记

### G28 重试（std-ext）（2 只，retry.rs）

```json
{
  "id": "M-retry-01",
  "group": "retry",
  "file": "std-ext/src/retry.rs",
  "symbol": "retry_if（裁决序·次数闸）",
  "line": 395,
  "description": "次数闸等值翻转：第 max_attempts 次失败不再停，多试 1 轮才停（无限重试 armor 在等值点失守，Exhausted.attempts 记 4 非 3）",
  "mutation_type": "comparison-flip（>=→>）",
  "old": "                // 裁决序：次数 → 可重试 → 预算；睡前裁决，不为不会发生的重试等待。\n                // 每条停判都先把 typed 错误成形，再发事件：诊断失败不得顶替返回值。\n                if attempts >= policy.max_attempts {",
  "new": "                // 裁决序：次数 → 可重试 → 预算；睡前裁决，不为不会发生的重试等待。\n                // 每条停判都先把 typed 错误成形，再发事件：诊断失败不得顶替返回值。\n                if attempts > policy.max_attempts {",
  "expected": "killed",
  "killers": [
    "retry::exhaustion_reports_attempts_and_last_without_trailing_sleep",
    "retry::deadline_and_attempts_both_bound_retries"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test retry exhaustion_reports_attempts_and_last_without_trailing_sleep",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-retry-02",
  "group": "retry",
  "file": "std-ext/src/retry.rs",
  "symbol": "retry_if（裁决序·可重试闸）",
  "line": 395,
  "description": "判定器拒绝闸剥除：不可重试错误照常重试至次数耗尽（快路径零睡眠 armor 失守，attempts 记满 5 非 1、时间线不再停在 0）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "                // 裁决序：次数 → 可重试 → 预算；睡前裁决，不为不会发生的重试等待。\n                // 每条停判都先把 typed 错误成形，再发事件：诊断失败不得顶替返回值。\n                if attempts >= policy.max_attempts {\n                    let err = RetryError::Exhausted { attempts, last: e };\n                    embed_event!(info, target: \"skeleton::retry::verdict\", attempt = attempts, decision = \"stop_max_attempts\");\n                    return Err(err);\n                }\n                if !retryable(&e) {",
  "new": "                // 裁决序：次数 → 可重试 → 预算；睡前裁决，不为不会发生的重试等待。\n                // 每条停判都先把 typed 错误成形，再发事件：诊断失败不得顶替返回值。\n                if attempts >= policy.max_attempts {\n                    let err = RetryError::Exhausted { attempts, last: e };\n                    embed_event!(info, target: \"skeleton::retry::verdict\", attempt = attempts, decision = \"stop_max_attempts\");\n                    return Err(err);\n                }\n                if false {",
  "expected": "killed",
  "killers": [
    "retry::non_retryable_error_stops_immediately"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test retry non_retryable_error_stops_immediately",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G30 文本工具（std-ext）（2 只，text.rs）

```json
{
  "id": "M-text-01",
  "group": "text",
  "file": "std-ext/src/text.rs",
  "symbol": "truncate_chars（截断点）",
  "line": 96,
  "description": "截断点 +1：最多 max_chars 语义越界一个字符（中文 1 → 全串；max=0 → 首 1 字符；截断边界 armor 失守）",
  "mutation_type": "boundary-shift（截断索引 +1）",
  "old": "    match s.char_indices().nth(max_chars) {",
  "new": "    match s.char_indices().nth(max_chars.saturating_add(1)) {",
  "expected": "killed",
  "killers": [
    "text::tests::truncate_respects_char_boundaries"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib truncate_respects_char_boundaries",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-text-02",
  "group": "text",
  "file": "std-ext/src/text.rs",
  "symbol": "edit_distance（替换代价项）",
  "line": 379,
  "description": "替换代价恒 0：Levenshtein 退化为纯插入/删除距离（kitten/sitting=2 非 3；字节面中文对=0 非 3；经典向量全红）",
  "mutation_type": "cost-freeze（substitution 1→0）",
  "old": "                .min(diag + usize::from(sc != tc));",
  "new": "                .min(diag + usize::from(false));",
  "expected": "killed",
  "killers": [
    "text::tests::edit_distance_classic_vectors",
    "text::tests::edit_distance_is_byte_level"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib edit_distance_classic_vectors",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G31 埋点观测计数（std-ext）（2 只，lib.rs）

```json
{
  "id": "M-embed-01",
  "group": "embed",
  "file": "std-ext/src/lib.rs",
  "symbol": "emit_embedded_event（panic 边界）",
  "line": 98,
  "description": "埋点 panic 边界剥除：订阅者 panic 不再被 catch_unwind 吞掉并计数，直接穿透调用方（「遥测不改变被观测操作」契约失守）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(emit)).is_err() {",
  "new": "    if false {",
  "expected": "killed",
  "killers": [
    "embedded_event_panic_tests::embedded_event_contains_subscriber_panic_and_counts_it"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --features log-embed --lib embedded_event_contains_subscriber_panic_and_counts_it",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-embed-02",
  "group": "embed",
  "file": "std-ext/src/lib.rs",
  "symbol": "emit_embedded_event（panic 计数腿）",
  "line": 102,
  "description": "进程级 panic 计数冻结：saturating_add(1)→恒等，embedded_event_panic_count 恒 0（诊断读数失明，窗口断言红）",
  "mutation_type": "counter-freeze（saturating_add 1→0）",
  "old": "            |count| Some(count.saturating_add(1)),",
  "new": "            |count| Some(count),",
  "expected": "killed",
  "killers": [
    "embedded_event_panic_tests::embedded_event_contains_subscriber_panic_and_counts_it",
    "embedded_event_panic_tests::panics_on_neighbor_threads_stay_out_of_the_armed_window"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --features log-embed --lib embedded_event_contains_subscriber_panic_and_counts_it",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G33 审计事件流（infra）（2 只，audit_emit.rs）

```json
{
  "id": "M-audit-01",
  "group": "audit",
  "file": "skeleton-infra/src/runtime/audit_emit.rs",
  "symbol": "audit_emit_prepared（待投递 FIFO 溢出分账腿）",
  "line": 196,
  "description": "投递丢弃计数冻结：FIFO 溢出照丢最旧但不计数（与环溢出的两套丢失证据分账失守，audit_delivery_drops 恒 0）",
  "mutation_type": "counter-freeze（fetch_add 1→0）",
  "old": "                inner.audit_delivery_drops.fetch_add(1, Ordering::Relaxed);",
  "new": "                inner.audit_delivery_drops.fetch_add(0, Ordering::Relaxed);",
  "expected": "killed",
  "killers": [
    "audit_dispatch_delivery::pending_overflow_counts_delivery_drops_separately_from_ring_overflow",
    "audit_dispatch_delivery::callback_panic_discards_pending_events_and_isolates_generation"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features runtime --test audit_dispatch_delivery pending_overflow_counts_delivery_drops_separately_from_ring_overflow",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-audit-02",
  "group": "audit",
  "file": "skeleton-infra/src/runtime/audit_emit.rs",
  "symbol": "record_into（环溢出丢最旧闸）",
  "line": 226,
  "description": "环容量闸剥除：ring 超 cap 不丢最旧、无界增长（take_events 环容量独立断言红 + seq 空洞对账键消失=禁静默重写历史契约失守）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "    if sink.ring.len() >= sink.cap {\n        sink.ring.pop_front();\n    }",
  "new": "    if false {\n        sink.ring.pop_front();\n    }",
  "expected": "killed",
  "killers": [
    "audit_dispatch_delivery::pending_overflow_counts_delivery_drops_separately_from_ring_overflow"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features runtime --test audit_dispatch_delivery pending_overflow_counts_delivery_drops_separately_from_ring_overflow",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G35 脚本化测试替身（infra）（2 只，testing.rs）

```json
{
  "id": "M-simrt-01",
  "group": "simrt",
  "file": "skeleton-infra/src/testing.rs",
  "symbol": "ScriptedRuntime::run（Script::Panic 臂）",
  "line": 158,
  "description": "panic 载荷顶替：TaskError::Panicked 文本变常量串（采用方按消息归因的断言面失守——「panic 消息原样在手」契约破坏）",
  "mutation_type": "payload-forgery（panic 文案常量化）",
  "old": "                    Script::Panic(msg) => panic!(\"{}\", msg),",
  "new": "                    Script::Panic(_msg) => panic!(\"mutant: scripted panic payload replaced\"),",
  "expected": "killed",
  "killers": [
    "testing::tests::panic_script_yields_panicked"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features testing --lib panic_script_yields_panicked",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-simrt-02",
  "group": "simrt",
  "file": "skeleton-infra/src/testing.rs",
  "symbol": "ScriptedRuntime::run（Script::Emit 回灌腿）",
  "line": 155,
  "description": "Emit 回灌腿剥除：脚本 Emit 不再回灌 action（store 状态停在初值；闭门拒绝断言一并消失——fail-closed 链测试照红）",
  "mutation_type": "effect-elision（回灌腿剥除）",
  "old": "                        assert!(back.dispatch(a), \"scripted Emit rejected: store closed\");",
  "new": "                        let _ = a;",
  "expected": "killed",
  "killers": [
    "testing::tests::emit_script_feeds_action_back"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features testing --lib emit_script_feeds_action_back",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G36 解析测试替身（infra）（2 只，parse_mock.rs）

```json
{
  "id": "M-pmock-01",
  "group": "pmock",
  "file": "skeleton-infra/src/parse_mock.rs",
  "symbol": "MockJson::decode（调用记录腿）",
  "line": 163,
  "description": "decode 输入记录腿剥除：decoded_inputs 恒空（「先记录后出队，耗尽 panic 前输入已留痕」的调用记录契约失守）",
  "mutation_type": "record-drop（留痕腿剥除）",
  "old": "    fn decode(&self, text: &str) -> Result<Json, Self::Err> {\n        let mut st = lock(&self.st);\n        st.decoded_inputs.push(text.to_string());\n        script_pop(&mut st.decode_q, \"decode\")\n    }",
  "new": "    fn decode(&self, text: &str) -> Result<Json, Self::Err> {\n        let mut st = lock(&self.st);\n        script_pop(&mut st.decode_q, \"decode\")\n    }",
  "expected": "killed",
  "killers": [
    "parse_mock_contracts::doubles_inject_through_dyn_port_objects",
    "parse_mock_contracts::record_face_is_owning_snapshot_and_queues_stay_independent"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features testing --test parse_mock_contracts doubles_inject_through_dyn_port_objects",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-pmock-02",
  "group": "pmock",
  "file": "skeleton-infra/src/parse_mock.rs",
  "symbol": "MockParseError::Display（错误文案载荷）",
  "line": 84,
  "description": "罐装错误消息顶替为占位串：Display 契约「msg 原样在手」失守（消费方按错误文本分流的断言红）",
  "mutation_type": "payload-forgery（Display 文案常量化）",
  "old": "        write!(f, \"mock parse error: {}\", self.msg)",
  "new": "        write!(f, \"mock parse error: <payload elided>\")",
  "expected": "killed",
  "killers": [
    "parse_mock_contracts::doubles_inject_through_generic_consumers"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features testing --test parse_mock_contracts doubles_inject_through_generic_consumers",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G38 视图桥（infra）（2 只，view.rs）

```json
{
  "id": "M-viewb-01",
  "group": "viewb",
  "file": "skeleton-infra/src/view.rs",
  "symbol": "publish_plan（publishing 互斥闸）",
  "line": 1826,
  "description": "发布互斥闸反转：空闲路径报 PublishBusy、忙路径放行双写（区域事务「同一时刻至多一个发布者」串行化失守，区域版本永不推进）",
  "mutation_type": "comparison-flip（busy→!busy）",
  "old": "        if busy {\n            return self.fail_region(RegionFailure::PublishBusy, false);\n        }",
  "new": "        if !busy {\n            return self.fail_region(RegionFailure::PublishBusy, false);\n        }",
  "expected": "killed",
  "killers": [
    "view_region_wire::seqlock_interleavings_never_accept_mixed_snapshots",
    "view_region_wire::arena_exhaustion_rolls_over_region_id_and_keeps_watermark"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features view,runtime --test view_region_wire seqlock_interleavings_never_accept_mixed_snapshots",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-viewb-02",
  "group": "viewb",
  "file": "skeleton-infra/src/view.rs",
  "symbol": "on_notify（投影计数留痕）",
  "line": 1944,
  "description": "投影计数冻结：通知路径 projection_runs 恒 0（「静默陈旧可检出」签名①失守——哨兵漏报检测依赖该读数）",
  "mutation_type": "counter-freeze（fetch_add 1→0）",
  "old": "            self.projection_runs.fetch_add(1, Ordering::Relaxed);",
  "new": "            self.projection_runs.fetch_add(0, Ordering::Relaxed);",
  "expected": "killed",
  "killers": [
    "view_bridge_test::narrow_input_leaks_stale_and_is_detectable"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features view,runtime --test view_bridge_test narrow_input_leaks_stale_and_is_detectable",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G39 区域读器（infra）（2 只，read.rs）

```json
{
  "id": "M-rread-01",
  "group": "rread",
  "file": "skeleton-infra/src/view/read.rs",
  "symbol": "scan（快照形态 odd 序列闸）",
  "line": 389,
  "description": "odd=publish-seq 闸剥除：不可变快照形态接受写事务进行中的区域（WriterInProgress 显形契约失守，可读到撕裂半态）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "    if sequence % 2 != 0 {\n        return Err(RegionError::WriterInProgress { sequence });\n    }",
  "new": "    if false {\n        return Err(RegionError::WriterInProgress { sequence });\n    }",
  "expected": "killed",
  "killers": [
    "view_region_wire::snapshot_reader_rejects_odd_and_flags",
    "view_region_wire::lock_free_reader_takes_sequence_from_atomic_not_header_bytes"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features view,runtime --test view_region_wire snapshot_reader_rejects_odd_and_flags",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-rread-02",
  "group": "rread",
  "file": "skeleton-infra/src/view/read.rs",
  "symbol": "read_lock_free（lock-free 形态 odd 序列闸）",
  "line": 289,
  "description": "lock-free 入口 odd 拒收闸剥除：原子序列 odd（写者真在途）时照读照收（seqlock 只接受 even 的核心判据失守）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "            if before % 2 != 0 {\n                continue; // odd = 写事务进行中：本次不得接受\n            }",
  "new": "            if false {\n                continue; // odd = 写事务进行中：本次不得接受\n            }",
  "expected": "killed",
  "killers": [
    "view_region_wire::lock_free_reader_reports_writer_in_progress_from_odd_atomic"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features view,runtime --test view_region_wire lock_free_reader_reports_writer_in_progress_from_odd_atomic",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G40 日志落盘面（infra）（2 只，logx.rs）

```json
{
  "id": "M-logfs-01",
  "group": "logfs",
  "file": "skeleton-infra/src/logx.rs",
  "symbol": "write_line_soft（单事件上限闸）",
  "line": 1199,
  "description": "事件上限等值翻转：恰好等于 max 的事件被整段丢弃（「恰等于上限必须整段落盘」契约失守，丢弃计数同步虚增）",
  "mutation_type": "comparison-flip（>→>=）",
  "old": "        if buf.len() > self.max_event_bytes {",
  "new": "        if buf.len() >= self.max_event_bytes {",
  "expected": "killed",
  "killers": [
    "log_event_framing::oversize_event_is_dropped_once_without_partial_output"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features log --test log_event_framing oversize_event_is_dropped_once_without_partial_output",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-logfs-02",
  "group": "logfs",
  "file": "skeleton-infra/src/logx.rs",
  "symbol": "record_dropped（丢弃计数腿）",
  "line": 1051,
  "description": "丢弃计数冻结：软失败与超限丢弃照常发生但 dropped_lines 恒 0（软失败可观测性失守，application keeps running 的唯一留痕消失）",
  "mutation_type": "counter-freeze（fetch_add 1→0）",
  "old": "        let dropped = self\n            .dropped\n            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)\n            + 1;",
  "new": "        let dropped = self\n            .dropped\n            .fetch_add(0, std::sync::atomic::Ordering::Relaxed)\n            + 1;",
  "expected": "killed",
  "killers": [
    "log_event_framing::oversize_event_is_dropped_once_without_partial_output",
    "logx_soft_failure::soft_failure_survives_broken_stderr_and_recovers_after_reopen"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features log --test log_event_framing oversize_event_is_dropped_once_without_partial_output",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G41 日志门面绑定（infra）（2 只，logx.rs）

```json
{
  "id": "M-logfac-01",
  "group": "logfac",
  "file": "skeleton-infra/src/logx.rs",
  "symbol": "ChannelRegistry::emit（级别闸）",
  "line": 1752,
  "description": "级别闸等值翻转：恰好等于门槛的级别被丢弃（filter 语义 off-by-one，Info@Info/Debug@Debug 等值向量全红）",
  "mutation_type": "comparison-flip（>→>=）",
  "old": "                    if level_rank(level) > gate {",
  "new": "                    if level_rank(level) >= gate {",
  "expected": "killed",
  "killers": [
    "logx_channels::per_channel_level_filters_independently_without_counting_drops",
    "logx_channels::dynamic_level_change_takes_effect"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features log --test logx_channels per_channel_level_filters_independently_without_counting_drops",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-logfac-02",
  "group": "logfac",
  "file": "skeleton-infra/src/logx.rs",
  "symbol": "ChannelRegistry::emit（掩码唯一布点闸）",
  "line": 1766,
  "description": "掩码布点反转：有密钥时明文直写、无密钥时空转掩码（「set_secrets 后所有通道写前统一过 mask」红线失守=明文落盘）",
  "mutation_type": "comparison-flip（is_empty→!is_empty）",
  "old": "        if mask.is_empty() {",
  "new": "        if !mask.is_empty() {",
  "expected": "killed",
  "killers": [
    "logx_channels::secrets_masked_at_single_choke_point_for_every_channel"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features log --test logx_channels secrets_masked_at_single_choke_point_for_every_channel",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G42 tracing 桥（infra）（2 只，tracingx.rs）

```json
{
  "id": "M-tbridge-01",
  "group": "tbridge",
  "file": "skeleton-infra/src/tracingx.rs",
  "symbol": "emit（Reduced 节点名臂）",
  "line": 76,
  "description": "节点名载荷顶替：Reduced 事件以 kind=\"notified\" 入桥（九节点稳定键词表失守，按 kind 过滤/聚合的订阅方错账）",
  "mutation_type": "payload-forgery（kind 字符串顶替）",
  "old": "            let kind = \"reduced\";",
  "new": "            let kind = \"notified\";",
  "expected": "killed",
  "killers": [
    "tracingx::tests::bridge_emits_lifecycle_events_to_tracing"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features tracing --lib bridge_emits_lifecycle_events_to_tracing",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-tbridge-02",
  "group": "tbridge",
  "file": "skeleton-infra/src/tracingx.rs",
  "symbol": "emit（Enqueued depth 字段腿）",
  "line": 71,
  "description": "depth 字段剥除：Enqueued 事件不再携带回灌深度（「外部 0/回灌 1」深度诊断面失守，回灌环取证断链）",
  "mutation_type": "field-drop（字段剥除）",
  "old": "            let kind = \"enqueued\";\n            let depth = feedback_depth;\n            tracing::event!(target: \"skeleton::audit\", tracing::Level::INFO, seq, kind, depth);",
  "new": "            let kind = \"enqueued\";\n            let depth = feedback_depth;\n            tracing::event!(target: \"skeleton::audit\", tracing::Level::INFO, seq, kind);",
  "expected": "killed",
  "killers": [
    "tracingx::tests::bridge_emits_lifecycle_events_to_tracing"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features tracing --lib bridge_emits_lifecycle_events_to_tracing",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G43 内存治理（infra）（2 只，memgov.rs）

```json
{
  "id": "M-memgov-01",
  "group": "memgov",
  "file": "skeleton-infra/src/memgov.rs",
  "symbol": "BoundedRegistry::insert（容量闸）",
  "line": 85,
  "description": "容量闸等值翻转：len==max 时不再拒绝/淘汰，多收 1 条（有界 fail-closed 契约在等值点失守，registry 超界生长）",
  "mutation_type": "comparison-flip（>=→>）",
  "old": "        if self.map.len() >= self.max {",
  "new": "        if self.map.len() > self.max {",
  "expected": "killed",
  "killers": [
    "memgov::tests::reject_at_capacity_leaves_registry_untouched",
    "memgov::tests::evict_oldest_pops_min_key_then_inserts"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features memgov --lib reject_at_capacity_leaves_registry_untouched",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-memgov-02",
  "group": "memgov",
  "file": "skeleton-infra/src/memgov.rs",
  "symbol": "BoundedRegistry::new（max==0 fail-closed）",
  "line": 66,
  "description": "零容量构造期闸失效：max=0 放行成 always-full registry（构造期 fail-fast armor 失守，缺陷推迟到插入期）",
  "mutation_type": "armor-weaken（>→>= 恒真）",
  "old": "        assert!(\n            max > 0,\n            \"BoundedRegistry::new: max == 0 is a bug (always-full registry)\"\n        );",
  "new": "        assert!(\n            max >= 0,\n            \"BoundedRegistry::new: max == 0 is a bug (always-full registry)\"\n        );",
  "expected": "killed",
  "killers": [
    "memgov::tests::bounded_zero_capacity_panics_fail_fast"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features memgov --lib bounded_zero_capacity_panics_fail_fast",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G44 内存池（infra）（2 只，memgov.rs）

```json
{
  "id": "M-mempool-01",
  "group": "mempool",
  "file": "skeleton-infra/src/memgov.rs",
  "symbol": "memory_pool::acquire（宇宙硬上界闸）",
  "line": 721,
  "description": "宇宙上界等值翻转：created==max 时仍新建（「idle+借出 ≤ max」硬上界失守，池宇宙越界 1 件）",
  "mutation_type": "comparison-flip（<→<=）",
  "old": "                if inner.created < inner.max {",
  "new": "                if inner.created <= inner.max {",
  "expected": "killed",
  "killers": [
    "memory_pool::max_capacity_is_hard_bound_under_contention",
    "memory_pool::acquire_times_out_when_exhausted"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test memory_pool max_capacity_is_hard_bound_under_contention",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-mempool-02",
  "group": "mempool",
  "file": "skeleton-infra/src/memgov.rs",
  "symbol": "memory_pool::acquire（工厂 panic 配额回滚腿）",
  "line": 727,
  "description": "panic 回滚腿剥除：工厂 panic 后 created 配额不回吐（永久少一格，池容量暗漏；「panic 恢复后池可用」契约失守）",
  "mutation_type": "rollback-drop（配额回滚腿剥除）",
  "old": "                            // 配额回滚 + 唤醒（等待者可重试），panic 原样传播\n                            lock(&self.inner).created -= 1;",
  "new": "                            // mutant：配额回滚腿剥除（等待者唤醒与 panic 传播照旧）",
  "expected": "killed",
  "killers": [
    "memory_pool::factory_panic_restores_capacity_and_pool_stays_usable"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test memory_pool factory_panic_restores_capacity_and_pool_stays_usable",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G45 归还闸（infra）（2 只，memgov.rs）

```json
{
  "id": "M-rgate-01",
  "group": "rgate",
  "file": "skeleton-infra/src/memgov.rs",
  "symbol": "ReturnGate::arm（entered 清位腿）",
  "line": 533,
  "description": "re-arm 清位腿剥除：rearm 不清 entered 旧痕迹，新一轮 wait_entered 平凡为真（「旧进入痕迹不得让新窗口假命中」契约失守）",
  "mutation_type": "reset-drop（清位腿剥除）",
  "old": "            state.armed = true;\n            state.entered = false;",
  "new": "            state.armed = true;",
  "expected": "killed",
  "killers": [
    "return_gate::rearm_clears_previous_entered_bit"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool,testing --test return_gate rearm_clears_previous_entered_bit",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-rgate-02",
  "group": "rgate",
  "file": "skeleton-infra/src/memgov.rs",
  "symbol": "ReturnGate::park（armed 布防闸）",
  "line": 517,
  "description": "布防闸反转：armed 时归还直通不进窗口、未布防时反而置位 entered（park 语义整体失守，armed 窗口永无人进入=有界等待红）",
  "mutation_type": "comparison-flip（!armed→armed）",
  "old": "            if !state.armed {",
  "new": "            if state.armed {",
  "expected": "killed",
  "killers": [
    "return_gate::gate_parks_return_until_release_then_settles",
    "return_gate::released_gate_stays_disarmed_for_later_returns"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool,testing --test return_gate gate_parks_return_until_release_then_settles",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G46 分配位点（infra）（2 只，alloc_site.rs）

```json
{
  "id": "M-asite-01",
  "group": "asite",
  "file": "skeleton-infra/src/alloc_site.rs",
  "symbol": "AllocSite::bump（两级开关闸）",
  "line": 116,
  "description": "开关闸剥除：全局/站点任一关仍写计数（「关 ⇒ 零写入旁路」armor 3 失守，关闸期历史计数被污染）",
  "mutation_type": "gate-elision（判定恒真）",
  "old": "        if global_enabled() && self.enabled.load(Ordering::Relaxed) {",
  "new": "        if true {",
  "expected": "killed",
  "killers": [
    "alloc_site::global_off_stops_counting_and_reenable_recovers",
    "alloc_site::site_off_stops_counting_while_global_on"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features runtime,pool --test alloc_site global_off_stops_counting_and_reenable_recovers",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-asite-02",
  "group": "asite",
  "file": "skeleton-infra/src/alloc_site.rs",
  "symbol": "AllocSite::bump（计数腿）",
  "line": 117,
  "description": "站点计数冻结：bump 照走但 count 恒 0（按站点归集计数这一机制本体失明）",
  "mutation_type": "counter-freeze（fetch_add 1→0）",
  "old": "            self.count.fetch_add(1, Ordering::Relaxed);",
  "new": "            self.count.fetch_add(0, Ordering::Relaxed);",
  "expected": "killed",
  "killers": [
    "alloc_site::bump_increments_count",
    "alloc_site::find_returns_first_duplicate"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features runtime,pool --test alloc_site bump_increments_count",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G49 池化线程池组合件（infra）（2 只，pooled_thread_pool.rs）

```json
{
  "id": "M-ptp-01",
  "group": "ptp",
  "file": "skeleton-infra/src/pooled_thread_pool.rs",
  "symbol": "PooledThreadPool::submit（任务体腿）",
  "line": 118,
  "description": "任务体静默不执行：借还时序照走、f 不跑（组合件核心承诺「提交的任务必被执行」失守，静默丢工作）",
  "mutation_type": "effect-elision（任务体剥除）",
  "old": "        self.threads.execute(move || {\n            let mut buf = buffers.acquire();\n            f(&mut buf);\n        })",
  "new": "        self.threads.execute(move || {\n            let mut buf = buffers.acquire();\n            let _ = &mut buf;\n        })",
  "expected": "killed",
  "killers": [
    "pooled_thread_pool::submit_borrows_runs_and_returns_buffer",
    "pooled_thread_pool::borrow_exhaustion_degrades_and_task_runs"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test pooled_thread_pool submit_borrows_runs_and_returns_buffer",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-ptp-02",
  "group": "ptp",
  "file": "skeleton-infra/src/pooled_thread_pool.rs",
  "symbol": "PooledThreadPool::with_caller_runs（策略装配点）",
  "line": 106,
  "description": "策略装配点顶替：CallerRuns 档静默降级为默认 Abort（「饱和代跑不丢工作」档位语义失守，饱和即退还任务）",
  "mutation_type": "policy-swap（CallerRuns→默认）",
  "old": "            ThreadPool::with_policy(tuning, Arc::new(CallerRunsPolicy)),",
  "new": "            ThreadPool::new(tuning),",
  "expected": "killed",
  "killers": [
    "pooled_thread_pool::caller_runs_policy_runs_task_on_submitting_thread"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test pooled_thread_pool caller_runs_policy_runs_task_on_submitting_thread",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G50 尺寸分类池（infra）（2 只，size_class_pool.rs）

```json
{
  "id": "M-sclass-01",
  "group": "sclass",
  "file": "skeleton-infra/src/size_class_pool.rs",
  "symbol": "class_index（向上取整选档）",
  "line": 269,
  "description": "选档等值翻转：need 恰等于档字节时跳过本档取上一档（「第一个 >= need」向上取整契约失守，64B 请求错拿 1024 档）",
  "mutation_type": "comparison-flip（<→<=）",
  "old": "        let index = self.class_bytes.partition_point(|&size| size < need);",
  "new": "        let index = self.class_bytes.partition_point(|&size| size <= need);",
  "expected": "killed",
  "killers": [
    "size_class_pool::acquire_rounds_up_to_the_smallest_satisfying_class",
    "size_class_pool::return_goes_back_to_the_class_it_was_lent_from"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test size_class_pool acquire_rounds_up_to_the_smallest_satisfying_class",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-sclass-02",
  "group": "sclass",
  "file": "skeleton-infra/src/size_class_pool.rs",
  "symbol": "validate_classes（严格递增闸）",
  "line": 318,
  "description": "严格递增闸松绑为非递减：重复档值放行（「同一档两次出现=沉默的双池」fail-fast 失守，选档结果不确定）",
  "mutation_type": "comparison-flip（<→<=）",
  "old": "            pair[0] < pair[1],",
  "new": "            pair[0] <= pair[1],",
  "expected": "killed",
  "killers": [
    "size_class_pool::invalid_class_tables_fail_fast_at_construction"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features pool --test size_class_pool invalid_class_tables_fail_fast_at_construction",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G51 静态组合器（infra）（2 只，compose.rs）

```json
{
  "id": "M-comp-01",
  "group": "compose",
  "file": "skeleton-infra/src/compose.rs",
  "symbol": "Combine::reduce（miss 留痕腿）",
  "line": 555,
  "description": "miss 留痕冻结：unrouted action 照常克隆返回但 route_misses 恒 0（「父层送错地方必须显式留痕」可观测契约失守）",
  "mutation_type": "counter-freeze（fetch_add 1→0）",
  "old": "            // miss 留痕（读侧 route_misses）：语义不变——状态克隆原样返回、零效果\n            self.route_miss.fetch_add(1, Ordering::Relaxed);",
  "new": "            // miss 留痕（读侧 route_misses）：语义不变——状态克隆原样返回、零效果\n            self.route_miss.fetch_add(0, Ordering::Relaxed);",
  "expected": "killed",
  "killers": [
    "counter_concurrency::route_misses_concurrent_misses_are_exact"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features compose,log,memgov --test counter_concurrency route_misses_concurrent_misses_are_exact",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-comp-02",
  "group": "compose",
  "file": "skeleton-infra/src/compose.rs",
  "symbol": "Combine::reduce（宽度预算租借点）",
  "line": 589,
  "description": "宽度预算上界解除：Some(cap) 档租借改为 usize::MAX（「子缓冲至多暂存 cap 条」拒绝语义失守，超界照收不拒）",
  "mutation_type": "bound-loosen（cap→usize::MAX）",
  "old": "                let mut lease = SinkLease::upto(out, cap);",
  "new": "                let mut lease = SinkLease::upto(out, usize::MAX);",
  "expected": "killed",
  "killers": [
    "compose_branch_budget::branch_budget_rejects_over_accepts_at_and_below",
    "compose_branch_budget::nested_branch_budget_overflow_propagates_to_root"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features compose,log,memgov --test compose_branch_budget branch_budget_rejects_over_accepts_at_and_below",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G52 原地组合器（infra）（2 只，compose_mut.rs）

```json
{
  "id": "M-cmut-01",
  "group": "cmut",
  "file": "skeleton-infra/src/compose_mut.rs",
  "symbol": "CombineMut::reduce_mut（miss 留痕腿）",
  "line": 207,
  "description": "miss 留痕冻结（原地路径）：unrouted action 照常直通但 route_misses 恒 0（与 Combine 路径同款可观测契约失守）",
  "mutation_type": "counter-freeze（fetch_add 1→0）",
  "old": "            self.route_miss.fetch_add(1, Ordering::Relaxed);",
  "new": "            self.route_miss.fetch_add(0, Ordering::Relaxed);",
  "expected": "killed",
  "killers": [
    "compose_mut::working_copy_isolates_siblings_and_parent_fields",
    "compose_mut::nested_chain_direct_call_miss_then_panic_keeps_committed_intact"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features compose --test compose_mut working_copy_isolates_siblings_and_parent_fields",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-cmut-02",
  "group": "cmut",
  "file": "skeleton-infra/src/compose_mut.rs",
  "symbol": "BufferedMut::reduce_mut（提交腿）",
  "line": 128,
  "description": "提交腿剥除：子 reduce 的新状态不写回工作副本（原地路径静默吞转换结果——状态恒不变，等价矩阵全红）",
  "mutation_type": "commit-elision（写回腿剥除）",
  "old": "        *state = next;",
  "new": "        let _ = next;",
  "expected": "killed",
  "killers": [
    "compose_mut::working_copy_isolates_siblings_and_parent_fields",
    "compose_mut::panic_leaves_committed_state_intact_and_store_alive"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features compose --test compose_mut working_copy_isolates_siblings_and_parent_fields",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
### G54 配置文件读写（infra）（2 只，config.rs）

```json
{
  "id": "M-cfg-01",
  "group": "config",
  "file": "skeleton-infra/src/config.rs",
  "symbol": "read_file_bounded（metadata 尺寸闸）",
  "line": 108,
  "description": "文件尺寸闸等值翻转：恰好等于 limit 的文件被拒（「恰等于上限必须放行」读入契约失守，合法配置不可加载）",
  "mutation_type": "comparison-flip（>→>=）",
  "old": "        if meta.len() > limit as u64 {",
  "new": "        if meta.len() >= limit as u64 {",
  "expected": "killed",
  "killers": [
    "config_limit::file_layer_accepts_exactly_limit_via_builder_override",
    "config_limit::file_layer_toml_accepts_exactly_limit_and_rejects_over"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features config-json --test config_limit file_layer_accepts_exactly_limit_via_builder_override",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```
```json
{
  "id": "M-cfg-02",
  "group": "config",
  "file": "skeleton-infra/src/config.rs",
  "symbol": "ConfigFile::load（逐层深度闸）",
  "line": 283,
  "description": "深度闸等值翻转：depth==max_layer_depth 的合法层被拒（#252 闸「恰界必须放行」半面失守，边界配置不可用）",
  "mutation_type": "comparison-flip（>→>=）",
  "old": "            if depth > self.max_layer_depth {",
  "new": "            if depth >= self.max_layer_depth {",
  "expected": "killed",
  "killers": [
    "config_depth::deep_programmatic_layer_at_default_limit_loads",
    "config_depth::builder_override_gates_each_layer_with_index"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features config-json --test config_depth deep_programmatic_layer_at_default_limit_loads",
  "anchor_check": "预检：`old` 全文件恰命中 1 处（HEAD 8588a198，机械计数）"
}
```

## 覆盖说明与边界

- **登记规模**：40 只 / 20 组（G28=2 / G30=2 / G31=2 / G33=2 / G35=2 / G36=2 / G38=2 / G39=2 / G40=2 / G41=2 / G42=2 / G43=2 / G44=2 / G45=2 / G46=2 / G49=2 / G50=2 / G51=2 / G52=2 / G54=2），**合计 40 = 本半上限**；每组 2 只，非穷举。
- **锚唯一性**：40/40 机械预检恰命中一次（`str.count(old)==1`）；M-retry-01/02 锚为嵌套关系
  （01 的 3 行锚是 02 的 9 行锚前缀）——runner 单变异两相互不干扰，均各自恰命中一次。
- **杀手 = HEAD 既有**：全部 38 个杀手名逐一在对应源/测试文件核对 `fn <name>(` 存在（无补测依赖）。
- **变异类型分布**：comparison-flip ×14 / counter-freeze ×7 / gate-elision ×7 / payload-forgery ×3 /
  腿剥除（record/rollback/reset/commit/effect/task）×6 / policy-swap ×1 / bound-loosen ×1 / boundary-shift ×1。
- **非目标（登记备查）**：
  1. M-viewb-02 备选锚 `notify.projection_runs.fetch_add`（seal/repair 两处，文本相同需更长上下文）——本批取
     `self.` 形态单锚；seal 侧计数冻结留待批次内 runner 复核后再登记。
  2. G31 `embed_event!` 宏本身（宏展开变异对 rustc 语义面不可靠）——只登记 `emit_embedded_event` 两腿。
  3. retry 异步面同构镜像（sync/async 逐字同）：同义重复不登记，两相验证以 sync face 为准。
  4. G44 `MemoryPool` 字节轴/快照面（#248 文档化语义，**不得误改**的快照语义不做变异）。
  5. G33 abandon() 批量作废腿（`fetch_add(n)`）：与 M-audit-01 同计数器不同腿，留待 runner 复核批次。
- **实施顺序建议**：runner `--dry-run` 复核 40 锚唯一性 → 逐组 `--group` 跑红/绿 → 结果并入
  `results.json`/报告；红相若出现 survivor，按批次 C 惯例登记 `survived` + kill-patch 决策，不静默改判据。
