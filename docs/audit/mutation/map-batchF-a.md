# Batch F-a 变异 target map（G01–G27 长尾，前半）— #266/#267 前置登记

> 性质：**只读登记**（pre-registration），对应 seven-dim-gap-index 批次 F 行（Test 10 共因①）的 G01–G27 前半切片。
> 行号锚定 **HEAD `1d68f03a2f34`（2026-12-14）**；实施时把各 entry 逐条拷入 `mutants.json`
> （runner v1.0.0 语义：`old` 锚必须在源文件**恰命中一次**，红/绿两相）。
> 每组建义 **2–4 只代表性变异，非穷举**；本批新登记 **40 只 = 登记上限**。
> `direct` 字段 = 单变异红相复现的直接 cargo 调用（绕过 runner 包装；绿相 = 同命令去变异复跑）。
> 已核对的杀手测试均为 HEAD 既有测试（本登记零补测依赖）；全部 40 锚唯一性已逐一预检（恰命中 1 次）。
>
> 组面依据：skeleton（G01–G16）纯契约层、std-ext（G17–G27）零门常驻域（`json` 域除外，
> 需 `json` feature）。G32/G34/G37 已在 map-batchC.md 登记，本批不重复。

## 组配置（`mutants.json` `groups` 追加/扩展形状）

| 组 key | package | features | args | timeout | 状态 |
|---|---|---|---|---|---|
| `skel-ns`（G02） | udf-skeleton-infra | `compose` | `--test effect_namespace` | 900s | 新增 |
| `skel-sub`（G04） | udf-skeleton | （空） | `--test subscription_teardown` | 900s | 新增 |
| `skel-sink`（G07） | udf-skeleton | （空） | `--test sink_lease_upto` | 900s | 新增 |
| `skel-clock`（G08） | udf-skeleton | （空） | `--lib` | 900s | 新增 |
| `skel-config`（G09） | udf-skeleton | （空） | `--lib` | 900s | 新增 |
| `skel-fields`（G10） | udf-skeleton | （空） | `--test fields` | 900s | 新增 |
| `skel-lint`（G11） | udf-skeleton | （空） | `--test lint --test lint_alloc` | 900s | 新增 |
| `skel-pticket`（G15） | udf-skeleton | （空） | `--lib` | 900s | 新增 |
| `backoff`（G17） | udf-std-ext | （空） | `--lib` | 900s | 新增 |
| `cache`（G18） | udf-std-ext | （空） | 无扩展（现组 4 个 cache_* 文件 + `--lib` 恰覆盖） | 900s | 既有 |
| `timefmt`（G19） | udf-std-ext | （空） | `--lib` | 900s | 新增 |
| `encode`（G20） | udf-std-ext | （空） | `--lib` | 900s | 新增 |
| `fsx`（G21） | udf-std-ext | （空） | `--lib --test fsx` | 900s | 新增 |
| `hash`（G22） | udf-std-ext | （空） | `--lib` | 900s | 新增 |
| `id`（G23） | udf-std-ext | （空） | `--test id` | 900s | 新增 |
| `iter`（G24） | udf-std-ext | （空） | `--lib` | 900s | 新增 |
| `json`（G25） | udf-std-ext | `json` | `--test json --test json_strip_bounded` | 900s | 新增 |
| `paths`（G26） | udf-std-ext | （空） | `--lib` | 900s | 新增 |
| `ratelimit`（G27） | udf-std-ext | （空） | `--lib --test ratelimit` | 900s | 新增 |

说明：① std-ext 组 `--lib` 镜像既有 `cache` 组惯例（杀手全在 `#[cfg(test)]` 内联 mod）；
`iter` 组刻意**不含** `--test iter`（tests/iter.rs 是 `log-embed` 埋点面，与 killers 无关，
避免 feature 拖挂）。② G02 杀手在 infra `compose` 面（`effect_namespace.rs` 头部
`#![cfg(feature = "compose")]`），变异文件在 skeleton——runner 走 git-archive 隔离副本，
infra path 依赖照常看到变异后的 skeleton 源码。③ skeleton 域 package 名 `udf-skeleton`
（Cargo.toml:2），勿与 lib name `skeleton` 混写。

## 无变异面裁决（契约层组，8 组）

| 组 | 裁决 | 依据 |
|---|---|---|
| G01 核心状态契约 | **无变异面（契约层，判别力归 consumer 反例/实现侧）** | lib.rs 本组面 = Reducer/Fragment/Store/Driver 纯 trait 声明 + blanket impl，零分支逻辑体；判别力在 consumer 反例（D② E0277 分片作根拒绝已实证）与实现侧 G32 面 |
| G03 效果解释 | **无变异面（契约层，判别力归 consumer 反例/实现侧）** | EffectRuntime trait 声明 + NoFx 无操作实现，无可变异分支；NoFx 直测（nofx_direct.rs）与实现侧 G32/G34 承载 |
| G05 Store / Driver | **无变异面（契约层，判别力归 consumer 反例/实现侧）** | Store 六方法 / Driver 两方法全空体 trait；行为判别力在实现侧（G32 计分） |
| G06 持久化端口 | **无变异面（契约层，判别力归 consumer 反例/实现侧）** | JournalPort trait + Restore 三态 enum + FlushUnsupported typed 值面（Display 单行格式串，无分支）；行为判别力在实现侧 journal——G37 已登记 4 只 |
| G12 日志路径契约 | **无变异面（契约层，判别力归 consumer 反例/实现侧）** | logpath.rs 仅 LogPathResolver 透传端口（tests mod 从 :29 起，本体面不足 30 行）；解析行为与判别力在实现侧 G40 |
| G13 变更通知 | **无变异面（契约层，判别力归 consumer 反例/实现侧）** | notify.rs 仅 NotifySink/Notify 两 trait（登记面无运行时）；12 确定性测在 infra/替身消费面 |
| G14 解析端口 | **无变异面（契约层，判别力归 consumer 反例/实现侧）** | parse.rs 词表 enum（Json/MdTag/MdEvent 数据载体）+ 三端口 trait，端口零实现零分支；LIFO 配对判别在替身/实现侧 G36 面 |
| G16 视图契约 | **无变异面（契约层，判别力归 consumer 反例/实现侧）** | view.rs 布局词表 struct/trait（PayloadTag/BindingDecl/ViewMap/IntentMap），本体无分支；golden+差分证据链在 infra（G39 面计分） |

## 逐变异登记（40 只）

### G02 效果词表（2 只，skeleton/src/lib.rs 命名空间校验；杀手在 infra compose 面）

```json
{
  "id": "M-skel-ns-01",
  "group": "skel-ns",
  "file": "skeleton/src/lib.rs",
  "symbol": "validate_effect_namespaces（Overlap 相交判定）",
  "line": 378,
  "description": "区间相交判定恒不触发：重叠声明全部放行 → combine 装配期校验失效（issue#163 撞 id 失败类重新可表达）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "            if a.lo <= b.hi && b.lo <= a.hi {",
  "new": "            if false {",
  "anchor_check": "全文件恰 1 处（单行全文唯一，预检 2026-12-14 @1d68f03a2f34）",
  "expected": "killed",
  "killers": [
    "effect_namespace::overlapping_ranges_rejected",
    "effect_namespace::display_text_is_actionable"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features compose --test effect_namespace overlapping_ranges_rejected",
  "note": "杀手为 infra compose 面（effect_namespace.rs 头部 #![cfg(feature=\"compose\")]）；组 face 用 --features compose --test effect_namespace，与组配置表一致"
}
```

```json
{
  "id": "M-skel-ns-02",
  "group": "skel-ns",
  "file": "skeleton/src/lib.rs",
  "symbol": "validate_effect_namespaces（Inverted 倒置判定）",
  "line": 368,
  "description": "lo>hi 倒置声明不再拒绝：畸形区间静默入表，typed Inverted 词表失守",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "        if a.lo > a.hi {",
  "new": "        if false {",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "effect_namespace::inverted_range_rejected"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton-infra --features compose --test effect_namespace inverted_range_rejected"
}
```

### G04 回灌与订阅（2 只，skeleton/src/lib.rs 订阅票据 Drop 面）

```json
{
  "id": "M-skel-sub-01",
  "group": "skel-sub",
  "file": "skeleton/src/lib.rs",
  "symbol": "Subscription::drop（teardown panic contain）",
  "line": 1145,
  "description": "Drop 面 catch_unwind 剥除：注销回调 panic 从析构逃逸（unwind 期 = 进程 abort 面），best-effort Drop 契约失守",
  "mutation_type": "containment-elision（catch_unwind 剥除）",
  "old": "        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(unsubscribe)).is_err() {\n            record_subscription_teardown_panic();\n        }",
  "new": "        unsubscribe();",
  "anchor_check": "3 行组合恰 1 处（Drop 体；显式 unsubscribe 路径文本不同）",
  "expected": "killed",
  "killers": [
    "subscription_teardown::drop_contains_callback_panic_and_records_it_once",
    "subscription_teardown::drop_callback_panic_does_not_replace_existing_unwind"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --test subscription_teardown drop_contains_callback_panic_and_records_it_once"
}
```

```json
{
  "id": "M-skel-sub-02",
  "group": "skel-sub",
  "file": "skeleton/src/lib.rs",
  "symbol": "Subscription::unsubscribe（显式注销 panic 载荷回传）",
  "line": 1134,
  "description": "显式注销改吞载荷：catch_unwind 返回值恒 Ok——原始 panic payload 丢失，「Err(原始载荷) 原样上交」契约失守",
  "mutation_type": "payload-forgery（Err→恒 Ok）",
  "old": "        std::panic::catch_unwind(std::panic::AssertUnwindSafe(unsubscribe))",
  "new": "        Ok(())",
  "anchor_check": "恰 1 处（8 空格行首锚定显式 unsubscribe 体；Drop 体同形行有 `if …is_err()` 前后缀不命中）",
  "expected": "killed",
  "killers": [
    "subscription_teardown::explicit_unsubscribe_returns_original_panic_payload"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --test subscription_teardown explicit_unsubscribe_returns_original_panic_payload"
}
```

### G07 效果汇（2 只，skeleton/src/sink.rs 租约记账面）

```json
{
  "id": "M-skel-sink-01",
  "group": "skel-sink",
  "file": "skeleton/src/sink.rs",
  "symbol": "SinkLease::upto（宽度预算钳制，issue#250）",
  "line": 124,
  "description": "钳制剥除：子租约借走父 sink 全部剩余额度而非 min(r, cap)——D-250-1 宽度相关峰值（单分支吃光暂存预算）复现",
  "mutation_type": "clamp-drop（min 剥除）",
  "old": "            .map(|r| sink.reserve_staging(r.min(cap)))",
  "new": "            .map(|r| sink.reserve_staging(r))",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "sink_lease_upto::upto_clamps_to_parent_remaining_and_returns_on_drop",
    "sink_lease_upto::upto_takes_less_than_remaining_and_keeps_parent_headroom"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --test sink_lease_upto upto_clamps_to_parent_remaining_and_returns_on_drop"
}
```

```json
{
  "id": "M-skel-sink-02",
  "group": "skel-sink",
  "file": "skeleton/src/sink.rs",
  "symbol": "SinkLease::drop（RAII 剩余 credits 归还）",
  "line": 181,
  "description": "RAII 归还剥除：panic 展开/提前丢弃时剩余 credits 不归还——父 sink 永久缩小（宽度预算泄漏）",
  "mutation_type": "RAII-elision（归还腿剥除）",
  "old": "        if let Some(reserved) = self.reserved.take() {\n            self.sink.release_staging(reserved);\n        }",
  "new": "        self.reserved = None;",
  "anchor_check": "3 行组合恰 1 处（release_unused/release_one 的 release_staging 调用参数不同、无 take() 形）",
  "expected": "killed",
  "killers": [
    "sink_lease_upto::upto_clamps_to_parent_remaining_and_returns_on_drop",
    "sink_lease_upto::upto_on_unlimited_parent_borrows_cap_without_accounting"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --test sink_lease_upto upto_clamps_to_parent_remaining_and_returns_on_drop",
  "note": "杀手名含 returns_on_drop：断言恰钉在 Drop 归还腿上"
}
```

### G08 时间源（2 只，skeleton/src/clock.rs MockClock）

```json
{
  "id": "M-skel-clock-01",
  "group": "skel-clock",
  "file": "skeleton/src/clock.rs",
  "symbol": "MockClock::advance（虚拟时间推进）",
  "line": 155,
  "description": "推进空转：delta 记零——advance 后时间线冻结，确定性测试假设（「推进即前进」）全面失守",
  "mutation_type": "delta-freeze（加数恒零）",
  "old": "            .checked_add(delta)",
  "new": "            .checked_add(Duration::ZERO)",
  "anchor_check": "全文件恰 1 处（now_instant/now_system 的 checked_add 参数不同）",
  "expected": "killed",
  "killers": [
    "clock::tests::mock_unix_offset_tracks_cumulative_advances",
    "clock::tests::mock_advance_moves_instant_face_exactly"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --lib mock_unix_offset_tracks_cumulative_advances",
  "note": "杀手为 lib 内联测（clock.rs:204+）；MockClock doctest 同红"
}
```

```json
{
  "id": "M-skel-clock-02",
  "group": "skel-clock",
  "file": "skeleton/src/clock.rs",
  "symbol": "MockClock::now_system（挂钟面 = EPOCH+offset）",
  "line": 187,
  "description": "挂钟面锚死 EPOCH：offset 不参战——now_system 恒 UNIX_EPOCH，双口分流的面语义失真（挂钟展示面退化为常量）",
  "mutation_type": "offset-drop（读数腿剥除）",
  "old": "            .checked_add(self.lock().offset)",
  "new": "            .checked_add(Duration::ZERO)",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "clock::tests::mock_advance_moves_system_face_from_epoch"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --lib mock_advance_moves_system_face_from_epoch"
}
```

### G09 配置契约（2 只，skeleton/src/config.rs）

```json
{
  "id": "M-skel-config-01",
  "group": "skel-config",
  "file": "skeleton/src/config.rs",
  "symbol": "StdEnv::get（NotUnicode fail-visible）",
  "line": 129,
  "description": "非 Unicode 值改 lossy 放行：NotUnicode≠Missing 的 fail-visible 词表失守（静默 U+FFFD 替换损坏路径/密钥，armor 红线）",
  "mutation_type": "fail-open（拒绝改静默替换）",
  "old": "            Some(value) => value.into_string().map_err(EnvError::NotUnicode),",
  "new": "            Some(value) => Ok(value.to_string_lossy().into_owned()),",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "config::tests::stdenv_non_unicode_is_not_missing"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --lib stdenv_non_unicode_is_not_missing",
  "note": "杀手为平台双臂同名测（config.rs:370/:392 两 cfg 臂）；本机 Windows 跑 windows 臂，权威面=CI 三平台矩阵"
}
```

```json
{
  "id": "M-skel-config-02",
  "group": "skel-config",
  "file": "skeleton/src/config.rs",
  "symbol": "MockEnv::get（字节精确查找）",
  "line": 186,
  "description": "键查找改大小写折叠：字节精确语义（恒区分大小写，镜像 Unix）失守——Windows 环境大小写不归一的坑面装甲被反向破坏",
  "mutation_type": "case-fold（精确改折叠）",
  "old": "        self.vars.get(key).cloned().ok_or(EnvError::Missing)",
  "new": "        self.vars.get(&key.to_lowercase()).cloned().ok_or(EnvError::Missing)",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "config::tests::mock_env_is_byte_exact_case_sensitive"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --lib mock_env_is_byte_exact_case_sensitive"
}
```

### G10 可观测字段（2 只，skeleton/src/fields.rs）

```json
{
  "id": "M-skel-fields-01",
  "group": "skel-fields",
  "file": "skeleton/src/fields.rs",
  "symbol": "FieldBag::insert（同名覆盖命中判定）",
  "line": 230,
  "description": "命中判定反转：同名插入改写首个「不同名」槽——last-wins 覆盖语义与恒无重名不变量同时失守",
  "mutation_type": "predicate-flip（==→!=）",
  "old": "        if let Some(slot) = entries.iter_mut().find(|(existing, _)| *existing == name) {",
  "new": "        if let Some(slot) = entries.iter_mut().find(|(existing, _)| *existing != name) {",
  "anchor_check": "恰 1 处（get 的 find 为共享借用形、文本不同；iter_mut + 8 空格前缀唯一）",
  "expected": "killed",
  "killers": [
    "fields::same_name_overwrites_value_in_place",
    "fields::merge_overwrites_existing_and_appends_new_in_other_order"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --test fields same_name_overwrites_value_in_place"
}
```

```json
{
  "id": "M-skel-fields-02",
  "group": "skel-fields",
  "file": "skeleton/src/fields.rs",
  "symbol": "FieldBag::get（按名读侧命中判定）",
  "line": 255,
  "description": "读侧命中反转：get 返回首个「不同名」槽的值——观测读数张冠李戴（Obs 面失真）",
  "mutation_type": "predicate-flip（==→!=）",
  "old": "            .find(|(existing, _)| *existing == name)",
  "new": "            .find(|(existing, _)| *existing != name)",
  "anchor_check": "恰 1 处（12 空格行首 + 共享借用形；insert 的 iter_mut 行不命中）",
  "expected": "killed",
  "killers": [
    "fields::get_hits_and_misses"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --test fields get_hits_and_misses"
}
```

### G11 配置 lint 阶段表（3 只，skeleton/src/lint.rs）

```json
{
  "id": "M-skel-lint-01",
  "group": "skel-lint",
  "file": "skeleton/src/lint.rs",
  "symbol": "register_stage（注册序 = 执行序）",
  "line": 408,
  "description": "登记改头插：注册序反转——阶段表「注册序执行」契约失守（短路顺序/快照归属随之漂移）",
  "mutation_type": "order-swap（push→insert(0)）",
  "old": "    Arc::make_mut(stage_table_mut::<C>(slot)).push(stage);",
  "new": "    Arc::make_mut(stage_table_mut::<C>(slot)).insert(0, stage);",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "lint::stages_run_in_registration_order",
    "lint::first_error_short_circuits_and_keeps_prior_mutations"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --test lint stages_run_in_registration_order"
}
```

```json
{
  "id": "M-skel-lint-02",
  "group": "skel-lint",
  "file": "skeleton/src/lint.rs",
  "symbol": "post_process（首个 Err 短路）",
  "line": 564,
  "description": "短路剥除：Err 后继续跑后续阶段——「短路后 cfg 保留已发生改动、后续不跑」契约失守",
  "mutation_type": "short-circuit-elision（return 剥除）",
  "old": "        if let Err(mut err) = stage.run(cfg) {\n            err.stage.get_or_insert_with(|| stage.name());\n            return Err(err);\n        }",
  "new": "        if let Err(mut err) = stage.run(cfg) {\n            err.stage.get_or_insert_with(|| stage.name());\n        }",
  "anchor_check": "4 行组合恰 1 处（单点唯一）",
  "expected": "killed",
  "killers": [
    "lint::first_error_short_circuits_and_keeps_prior_mutations"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --test lint first_error_short_circuits_and_keeps_prior_mutations"
}
```

```json
{
  "id": "M-skel-lint-03",
  "group": "skel-lint",
  "file": "skeleton/src/lint.rs",
  "symbol": "post_process（stage 归属补填，get_or_insert 语义）",
  "line": 565,
  "description": "补填改强写：内层编排器已填好的归属被外层覆盖——「已带归属不覆盖」契约失守（外层替内层的错背锅）",
  "mutation_type": "payload-forgery（get_or_insert_with→replace）",
  "old": "            err.stage.get_or_insert_with(|| stage.name());",
  "new": "            err.stage.replace(stage.name());",
  "anchor_check": "全文件恰 1 处（单行全文唯一；与 M-skel-lint-02 锚嵌套，各自独立解压应用互不冲突）",
  "expected": "killed",
  "killers": [
    "lint::nested_error_keeps_its_own_stage_attribution"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --test lint nested_error_keeps_its_own_stage_attribution"
}
```

### G15 池契约（2 只，skeleton/src/pool.rs 审计票据）

```json
{
  "id": "M-skel-pticket-01",
  "group": "skel-pticket",
  "file": "skeleton/src/pool.rs",
  "symbol": "PoolAuditTicket::drop（关闭回调 panic contain）",
  "line": 208,
  "description": "Drop 面 catch_unwind 剥除：审计流关闭回调 panic 从析构逃逸（unwind 期 abort 面），best-effort Drop 契约失守",
  "mutation_type": "containment-elision（catch_unwind 剥除）",
  "old": "        if let Some(close) = self.close.take() {\n            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(close)).is_err() {\n                // Drop is best-effort and non-panicking, including during an existing\n                // unwind. The bounded counter is the authoritative failure signal.\n                record_pool_audit_ticket_drop_panic();\n            }\n        }",
  "new": "        if let Some(close) = self.close.take() {\n            close();\n        }",
  "anchor_check": "6 行组合恰 1 处（含 2 行注释字面量，全文唯一）",
  "expected": "killed",
  "killers": [
    "pool::pool_audit_ticket_drop_tests::drop_contains_callback_panic_and_records_it_once",
    "pool::pool_audit_ticket_drop_tests::drop_callback_panic_does_not_replace_existing_unwind"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --lib drop_contains_callback_panic_and_records_it_once",
  "note": "杀手为 lib 内联测（pool.rs:330 pool_audit_ticket_drop_tests）"
}
```

```json
{
  "id": "M-skel-pticket-02",
  "group": "skel-pticket",
  "file": "skeleton/src/pool.rs",
  "symbol": "PoolAuditTicket::drop（有界失败计数留痕）",
  "line": 209,
  "description": "失败计数冻结：contain 照常但计数器不增——「计数器是权威失败信号」读侧失明",
  "mutation_type": "counter-freeze（计数调用剥除）",
  "old": "            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(close)).is_err() {\n                // Drop is best-effort and non-panicking, including during an existing\n                // unwind. The bounded counter is the authoritative failure signal.\n                record_pool_audit_ticket_drop_panic();\n            }",
  "new": "            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(close));",
  "anchor_check": "5 行组合恰 1 处（单点唯一；与 M-skel-pticket-01 锚嵌套，各自独立解压应用互不冲突）",
  "expected": "killed",
  "killers": [
    "pool::pool_audit_ticket_drop_tests::drop_contains_callback_panic_and_records_it_once"
  ],
  "direct": "cargo +1.96.0 test -p udf-skeleton --lib drop_contains_callback_panic_and_records_it_once"
}
```

### G17 退避延迟（2 只，std-ext/src/backoff.rs）

```json
{
  "id": "M-backoff-01",
  "group": "backoff",
  "file": "std-ext/src/backoff.rs",
  "symbol": "backoff_delay（max 封顶）",
  "line": 40,
  "description": "封顶剥除：结果不再截到 max——延迟无界增长（退避上限契约失守）",
  "mutation_type": "bound-drop（min 剥除）",
  "old": "    base.saturating_mul(attempt).min(max)",
  "new": "    base.saturating_mul(attempt)",
  "anchor_check": "恰 1 处（整行唯一；M-backoff-02 的 old 为本行子串，两者独立解压应用互不冲突）",
  "expected": "killed",
  "killers": [
    "backoff::tests::delay_saturates_at_max",
    "backoff::tests::u32_max_attempt_saturates_without_panic"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib delay_saturates_at_max"
}
```

```json
{
  "id": "M-backoff-02",
  "group": "backoff",
  "file": "std-ext/src/backoff.rs",
  "symbol": "backoff_delay（饱和乘法防溢出）",
  "line": 40,
  "description": "饱和改回绕：attempt=u32::MAX 时延迟回绕取模——「饱和不 panic 不回绕」契约失守（D-251-4 翻案面）",
  "mutation_type": "arith-swap（saturating_mul→wrapping_mul）",
  "old": "base.saturating_mul(attempt)",
  "new": "base.wrapping_mul(attempt)",
  "anchor_check": "恰 1 处（子串全文唯一）",
  "expected": "killed",
  "killers": [
    "backoff::tests::u32_max_attempt_saturates_without_panic",
    "backoff::tests::delay_saturates_at_max"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib u32_max_attempt_saturates_without_panic"
}
```

### G18 缓存（2 只新增，std-ext/src/cache.rs；与既有 M-cache-01 不重叠——01 落 get 键 Hash 锁边界，本批全落插入/覆盖面）

```json
{
  "id": "M-cache-02",
  "group": "cache",
  "file": "std-ext/src/cache.rs",
  "symbol": "LruCore::insert_new（容量淘汰闸）",
  "line": 567,
  "description": "淘汰闸剥除：满插不再逐 LRU 尾——缓存无界增长（容量契约=淘汰上界失守）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "        if self.live_count() >= self.cap {",
  "new": "        if false {",
  "anchor_check": "全文件恰 1 处（单行全文唯一；TtlCache 路径用 `len() >= capacity()` 不同形）",
  "expected": "killed",
  "killers": [
    "cache::eviction_order_matches_recency_chain",
    "cache::cap_zero_panics"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test cache eviction_order_matches_recency_chain"
}
```

```json
{
  "id": "M-cache-03",
  "group": "cache",
  "file": "std-ext/src/cache.rs",
  "symbol": "LruCore::overwrite_if_present（覆盖即 touch）",
  "line": 548,
  "description": "覆盖漏升新：值替换但不 move_to_front——覆盖不刷新 recency，LRU 序漂移（peek/get touch 语义的插入面半边失守）",
  "mutation_type": "DRY-pair-drop（升新腿剥除）",
  "old": "                let old = self.slots[idx as usize].value.replace(v);\n                self.move_to_front(idx);",
  "new": "                let old = self.slots[idx as usize].value.replace(v);",
  "anchor_check": "2 行组合恰 1 处（`value.replace(v)` 全文件唯此一处）",
  "expected": "killed",
  "killers": [
    "cache::overwrite_bumps_and_updates_without_eviction",
    "cache::eviction_order_matches_recency_chain"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test cache overwrite_bumps_and_updates_without_eviction"
}
```

### G19 时间格式化（2 只，std-ext/src/clock.rs）

```json
{
  "id": "M-timefmt-01",
  "group": "timefmt",
  "file": "std-ext/src/clock.rs",
  "symbol": "format_duration（全零短路 \"0s\"）",
  "line": 44,
  "description": "全零短路剥除：ZERO 输出走分量路径（空串）——「全零输出 0s」契约失守",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "    if secs == 0 && nanos == 0 {",
  "new": "    if false {",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "clock::tests::format_zero_is_zero_s"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib format_zero_is_zero_s"
}
```

```json
{
  "id": "M-timefmt-02",
  "group": "timefmt",
  "file": "std-ext/src/clock.rs",
  "symbol": "push_unit（零分量省略）",
  "line": 73,
  "description": "零分量照发：humantime omit-zero 语义失守（\"2h 37m\" 变 \"0days 0h 2h 37m\" 形）",
  "mutation_type": "omit-elision（判定恒假）",
  "old": "    if value == 0 {",
  "new": "    if false {",
  "anchor_check": "该代码行全文件恰 1 处（push_unit 体内；`if value == 0` 无第二处）",
  "expected": "killed",
  "killers": [
    "clock::tests::format_compound_omits_zero_components",
    "clock::tests::format_subsecond_units"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib format_compound_omits_zero_components"
}
```

### G20 编码（2 只，std-ext/src/encode.rs）

```json
{
  "id": "M-encode-01",
  "group": "encode",
  "file": "std-ext/src/encode.rs",
  "symbol": "hex_encode（高低 nibble 装配）",
  "line": 149,
  "description": "nibble 装配反转：高低半字节互换——Base16 编码全错位（RFC 4648 §8 官方向量必炸）",
  "mutation_type": "payload-forgery（hi<<4|lo→lo<<4|hi）",
  "old": "        out.push(hi << 4 | lo);",
  "new": "        out.push(lo << 4 | hi);",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "encode::tests::hex_encode_rfc4648_base16_vectors",
    "encode::tests::hex_roundtrip"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib hex_encode_rfc4648_base16_vectors"
}
```

```json
{
  "id": "M-encode-02",
  "group": "encode",
  "file": "std-ext/src/encode.rs",
  "symbol": "base64_decode（非规范尾位拒绝，RFC §3.5 拍板）",
  "line": 384,
  "description": "尾位验收剥除：尾字符未用位非零也放行——「静默丢失信息位」的宽容解码坑（base64 crate 0.23 默认拒绝语义失守）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "            if c1 & 0x0F != 0 {",
  "new": "            if false {",
  "anchor_check": "恰 1 处（2 尾组臂的 0x0F 掩码唯一；3 尾组臂为 0x03 掩码不同文本）",
  "expected": "killed",
  "killers": [
    "encode::tests::base64_decode_rejects_non_canonical_tail"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib base64_decode_rejects_non_canonical_tail"
}
```

### G21 文件系统（2 只，fsx；平台中性面——unix 专属臂（0700/readonly）不列靶）

```json
{
  "id": "M-fsx-01",
  "group": "fsx",
  "file": "std-ext/src/fsx/atomic.rs",
  "symbol": "atomic_write_named（rename 发布点）",
  "line": 174,
  "description": "发布空转：临时件写完不 rename——目标文件永不出现（崩溃安全原子写的「可见性」半边失守，tmp 残留由守卫清）",
  "mutation_type": "gate-elision（发布调用剥除）",
  "old": "    fs::rename(owned.path(), path)?;",
  "new": "    let _ = owned.path();",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "fsx::atomic_write_creates_then_reads_back",
    "fsx::atomic_write_overwrites_existing_and_empty"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test fsx atomic_write_creates_then_reads_back"
}
```

```json
{
  "id": "M-fsx-02",
  "group": "fsx",
  "file": "std-ext/src/fsx.rs",
  "symbol": "TempDir::drop（RAII 树清理）",
  "line": 1049,
  "description": "RAII 清理剥除：Drop 不再 rm_all——临时目录树残留（temp RAII 契约失守；显式 close 报错路径仍在，行为可鉴别）",
  "mutation_type": "RAII-elision（清理腿剥除）",
  "old": "        if let Err(failure) = rm_all(&self.path) {\n            // Drop is strictly best-effort: no host tracing subscriber, no\n            // infallible stderr macro, and no reporter panic may escape.\n            // Explicit close() remains the error-reporting path.\n            let (path, err) = (&self.path, &failure.err);\n            contain_drop_report(|| report_tempdir_cleanup_failure(path, err));\n        }",
  "new": "        let _ = &self.path;",
  "anchor_check": "7 行组合恰 1 处（含 3 行注释字面量，全文唯一）",
  "expected": "killed",
  "killers": [
    "fsx::temp_dir_drop_removes_tree"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test fsx temp_dir_drop_removes_tree"
}
```

### G22 稳定哈希（2 只，std-ext/src/hash.rs）

```json
{
  "id": "M-hash-01",
  "group": "hash",
  "file": "std-ext/src/hash.rs",
  "symbol": "fnv1a_fold（先 XOR 后乘 = FNV-1a 变体）",
  "line": 78,
  "description": "变体漂移：改先乘后异（FNV-1）——「实现的是 RFC 9923 §2 唯一聚焦变体」失守（坑面 #2，官方向量 + FNV-1 反向断言双杀）",
  "mutation_type": "order-swap（XOR/乘 序反转）",
  "old": "        h = (h ^ u64::from(b)).wrapping_mul(FNV1A64_PRIME);",
  "new": "        h = (h.wrapping_mul(FNV1A64_PRIME)) ^ u64::from(b);",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "hash::tests::stable64_is_fnv1a_not_fnv1_variant",
    "hash::tests::stable64_rfc9923_vectors"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib stable64_is_fnv1a_not_fnv1_variant",
  "note": "主杀手即「对 FNV-1 已发布值的反向断言」专项测（hash.rs:294）——变体漂移必炸的装甲本体"
}
```

```json
{
  "id": "M-hash-02",
  "group": "hash",
  "file": "std-ext/src/hash.rs",
  "symbol": "xxh64（长度参战，spec Step 4）",
  "line": 242,
  "description": "长度不参战：acc 不加 len——XXH64 输出偏离 spec（python-xxhash 发布锚必炸；长度碰撞语义失真）",
  "mutation_type": "payload-forgery（len→0）",
  "old": "    acc = acc.wrapping_add(len as u64);",
  "new": "    acc = acc.wrapping_add(0);",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "hash::tests::xxh64_published_anchors",
    "hash::tests::xxh64_differential_ladder_covers_all_branch_paths"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib xxh64_published_anchors"
}
```

### G23 ID 生成（3 只，std-ext/src/id.rs）

```json
{
  "id": "M-id-01",
  "group": "id",
  "file": "std-ext/src/id.rs",
  "symbol": "IdGen::gen（新毫秒臂判定）",
  "line": 444,
  "description": "等值改新毫秒臂：同毫秒第二拍走「时间戳前进+counter 重置基址」——同毫秒 id 撞值，严格递增失守（回拨停走臂不受影响，主杀手为同毫秒递增测）",
  "mutation_type": "comparison-flip（>→>=）",
  "old": "        if now_ms > s.last_ms {",
  "new": "        if now_ms >= s.last_ms {",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "id::same_ms_strictly_increasing_with_counter_step",
    "id::burst_uniqueness_under_threads"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test id same_ms_strictly_increasing_with_counter_step"
}
```

```json
{
  "id": "M-id-02",
  "group": "id",
  "file": "std-ext/src/id.rs",
  "symbol": "IdGen::gen（同毫秒 counter 前进）",
  "line": 458,
  "description": "counter 冻结：同毫秒臂 counter 不再前进——同毫秒 id 恒同值（严格递增失守），且 4096 配额永不满（counter_overflow fail-closed 面永不触发）",
  "mutation_type": "counter-freeze（+= 1→+= 0）",
  "old": "            s.counter += 1;",
  "new": "            s.counter += 0;",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "id::same_ms_strictly_increasing_with_counter_step",
    "id::counter_overflow_fails_closed"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test id same_ms_strictly_increasing_with_counter_step",
  "note": "次杀手 counter_overflow_fails_closed 为 should_panic 形：counter 冻结后配额 panic 永不发生 → 双红确定性"
}
```

```json
{
  "id": "M-id-03",
  "group": "id",
  "file": "std-ext/src/id.rs",
  "symbol": "assemble（RFC 9562 var=10 位面）",
  "line": 505,
  "description": "变体位伪造：var=10 改 var=11——UUIDv7 变体位漂移（「自造变体」坑面，位面常量集中装配的装甲失守）",
  "mutation_type": "payload-forgery（0b10→0b11）",
  "old": "        | (0b10u128 << 62)",
  "new": "        | (0b11u128 << 62)",
  "anchor_check": "全文件恰 1 处（单行全文唯一；模块 doc 的 \"var=10\" 为注释文本不命中）",
  "expected": "killed",
  "killers": [
    "id::layout_matches_rfc9562",
    "id::string_form_is_rfc_hyphenated"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test id layout_matches_rfc9562"
}
```

### G24 迭代器扩展（2 只，std-ext/src/iter.rs）

```json
{
  "id": "M-iter-01",
  "group": "iter",
  "file": "std-ext/src/iter.rs",
  "symbol": "Interleave::next（轮转旗标）",
  "line": 250,
  "description": "轮转冻结：旗标恒取 a 侧——交错退化为「a 全量后接 b 全量」（itertools 交错语义失守，坑面 #1 邻面）",
  "mutation_type": "flag-freeze（取反恒 true）",
  "old": "        self.next_from_b = !self.next_from_b;",
  "new": "        self.next_from_b = true;",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "iter::tests::interleave_longer_tail_appends",
    "iter::tests::interleave_alternating_pull_order"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib interleave_longer_tail_appends",
  "note": "杀手断言 [1,10,2,20,3] 序（doctest 同断言）"
}
```

```json
{
  "id": "M-iter-02",
  "group": "iter",
  "file": "std-ext/src/iter.rs",
  "symbol": "minmax（首对 min/max 装配）",
  "line": 332,
  "description": "首对装配反转：y<x 时取 (x,y) 否则 (y,x)——min/max 互换，「单遍成对法 2 元素 3 比较」语义失守",
  "mutation_type": "order-swap（分支臂互换）",
  "old": "        (Some(x), Some(y)) => {\n            if y < x {\n                (y, x)\n            } else {\n                (x, y)\n            }\n        }",
  "new": "        (Some(x), Some(y)) => {\n            if y < x {\n                (x, y)\n            } else {\n                (y, x)\n            }\n        }",
  "anchor_check": "6 行组合恰 1 处（单点唯一）",
  "expected": "killed",
  "killers": [
    "iter::tests::minmax_regular_and_unsorted",
    "iter::tests::minmax_matches_std_two_pass"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib minmax_regular_and_unsorted",
  "note": "[2,1] 期望 MinMax(1,2)，变异后 (2,1) → 确定性红；未选 `>=`→`>` 等值翻转（全等值只比值不比身份，现有测必盲）"
}
```

### G25 JSON 双模解码（2 只，std-ext/src/json.rs；Test 缺口文本只列属性面⑥，变异登记为「全覆盖地图」补面——本组变异面随批登记，与 ⑥ 不冲突）

```json
{
  "id": "M-json-01",
  "group": "json",
  "file": "std-ext/src/json.rs",
  "symbol": "decode（64 MiB 上限闸）",
  "line": 74,
  "description": "超限闸剥除：take(MAX+1) 读到的 MAX+1 字节不再拒——「超限报错而非截断成功」契约失守（fail-visible 上限语义）",
  "mutation_type": "gate-elision（判定恒假）",
  "old": "    if buf.len() > MAX_INPUT_BYTES {",
  "new": "    if false {",
  "anchor_check": "恰 1 处（decode 体内的 buf.len 形唯一；decode_str 为 s.len 形不同文本）",
  "expected": "killed",
  "killers": [
    "json::input_over_limit_is_error_not_truncation"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --features json --test json input_over_limit_is_error_not_truncation"
}
```

```json
{
  "id": "M-json-02",
  "group": "json",
  "file": "std-ext/src/json.rs",
  "symbol": "decode_str（Strict 模式分派）",
  "line": 86,
  "description": "模式混淆：Strict 臂改走注释剥离——RFC 8259 严格模式静默容忍注释（双模契约的「显式选择」失守）",
  "mutation_type": "mode-swap（Strict 臂走 Tolerant 形）",
  "old": "        JsonMode::Strict => serde_json::from_str(s).map_err(JsonParseError::from_serde),",
  "new": "        JsonMode::Tolerant => serde_json::from_str(strip_json_comments(s)?).map_err(JsonParseError::from_serde),",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "json::strict_mode_rejects_comments"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --features json --test json strict_mode_rejects_comments",
  "note": "红相下 json 组两个测试文件均编译运行（组 args 含 json_strip_bounded）；json 域 feature 门=`json`，与 CI json 单开面对齐"
}
```

### G26 路径工具（2 只，std-ext/src/paths.rs）

```json
{
  "id": "M-paths-01",
  "group": "paths",
  "file": "std-ext/src/paths.rs",
  "symbol": "normalize_lexical（绝对根吸收 ParentDir）",
  "line": 155,
  "description": "越根形态放行：`/..` 不再被根吸收——「文本花招不产生越根形态（F21）」装甲失守（`/..` 归一产出 `/..` 而非 `/`）",
  "mutation_type": "armor-elision（吸收臂改保留）",
  "old": "                Some(Component::RootDir) => {}",
  "new": "                Some(Component::RootDir) => kept.push(Component::ParentDir),",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "paths::tests::absolute_root_absorbs_parent"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib absolute_root_absorbs_parent",
  "note": "杀手断言 `/..`→`/` 与 `/a/../..`→`/`（后者第二个 `..` 恰走本臂），确定性红"
}
```

```json
{
  "id": "M-paths-02",
  "group": "paths",
  "file": "std-ext/src/paths.rs",
  "symbol": "relative_to（path==base → \".\"）",
  "line": 301,
  "description": "等值标记伪造：相等路径返回空串形——pathdiff 的 Option/空串坑位（「显式为当前目录标记」）复现",
  "mutation_type": "payload-forgery（\".\"→空）",
  "old": "        Ok(rel) if rel.as_os_str().is_empty() => Ok(PathBuf::from(\".\")),",
  "new": "        Ok(rel) if rel.as_os_str().is_empty() => Ok(PathBuf::new()),",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "paths::tests::equal_paths_yield_dot"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --lib equal_paths_yield_dot"
}
```

### G27 限流（2 只，std-ext/src/ratelimit.rs）

```json
{
  "id": "M-ratelimit-01",
  "group": "ratelimit",
  "file": "std-ext/src/ratelimit.rs",
  "symbol": "settle_and_take（回填封顶 capacity）",
  "line": 338,
  "description": "封顶剥除：回填不 min(cap)——桶超发（突发预算上界失守，令牌库存可超容量）",
  "mutation_type": "bound-drop（min 剥除）",
  "old": "                s.tokens = (s.tokens + elapsed.as_secs_f64() * self.refill_rate).min(self.capacity);",
  "new": "                s.tokens = s.tokens + elapsed.as_secs_f64() * self.refill_rate;",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "ratelimit::huge_advance_saturates_at_capacity",
    "ratelimit::concurrent_refill_consume_conserves_tokens"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test ratelimit huge_advance_saturates_at_capacity",
  "note": "主杀手 MockClock 确定性臂（大步推进后余额断言恰=capacity）；并发守恒测为次杀手"
}
```

```json
{
  "id": "M-ratelimit-02",
  "group": "ratelimit",
  "file": "std-ext/src/ratelimit.rs",
  "symbol": "settle_and_take（时钟样本回归装甲，issue#101）",
  "line": 336,
  "description": "样本序反转：now<last 的旧样本晚提交面改用反向差值——回填永不发生（正常路径时间样本恒判 None），令牌供给冻结",
  "mutation_type": "order-swap（checked_duration_since 操作数互换）",
  "old": "        if let Some(elapsed) = now.checked_duration_since(s.last) {",
  "new": "        if let Some(elapsed) = s.last.checked_duration_since(now) {",
  "anchor_check": "全文件恰 1 处（单行全文唯一）",
  "expected": "killed",
  "killers": [
    "ratelimit::clock_sample_regression_never_rewinds_or_overissues",
    "ratelimit::fractional_refill_accumulates_exactly"
  ],
  "direct": "cargo +1.96.0 test -p udf-std-ext --test ratelimit clock_sample_regression_never_rewinds_or_overissues",
  "note": "杀手用脚本化样本钟钉「不倒退 last、不重复计区间、宁可保守少发」三断言；settle 锁外样本探针组（clock_outside_lock）不受影响"
}
```

## 覆盖说明与边界

- **与既有登记零重叠**：wave2 九变异（journal 3/fx 3/cache 1/scheduler 2）+ batchC 十九变异
  （runtime/fx/journal/pool/objpool/shutdown）全部在 skeleton-infra；本批 40 只全部在
  skeleton（G02/G04/G07/G08/G09/G10/G11/G15，17 只）与 std-ext（G17–G27，23 只）。
  G18 与 M-cache-01（cache.rs:1215 get 键 Hash 锁边界）同文件不同函数面。
- **登记数**：40 = 派单上限（G02/G04/G07/G08/G09/G10/G15/G17–G22/G24–G27 各 2 只，
  G11/G23 各 3 只）。killers 与 `--direct` 均经预检（40 锚恰命中 1 次 @1d68f03a2f34；
  杀手 fn 名在预期测试文件逐一在场）。
- **无变异面裁决 8 组**：G01/G03/G05/G06/G12/G13/G14/G16（见上表）；27 组中 19 组有登记。
- **非目标（登记备查）**：① `>=`→`>`/`<`→`<=` 类等值翻转在「只比值不比身份」的面
  （iter minmax tie、backoff max 等值点）普遍被现有值级断言盲——本批一律不登记该类，
  与 batchC 边界注记②同因；② G23 base_of 移位常量（`>> 13`）——回放双臂同指纹不红，
  需「特异基址值」断言后才可登记；③ G21 unix 专属臂（0700 权限/readonly 删除）——
  本机不可证，权威闸=CI 三平台，留待 batch F 后半或 unix 实弹批；④ G16 golden 面与
  G13/G14 替身面判别力按裁决表归 consumer 反例/实现侧。
- **实施顺序建议**：runner `--dry-run` 复核 40 锚唯一性 → skeleton 七组先跑（无 feature
  依赖、构建最轻）→ std-ext 十一组按 `--lib` 批跑 → `json` 组最后（feature 门单开面）；
  runner v1.0.0 语义红/绿两相，结果并入 `results.json`；G25 的 json feature 面若 runner
  不支持 per-group features，按 batchC「组 face 用加法式 --features」惯例建独立组跑。
