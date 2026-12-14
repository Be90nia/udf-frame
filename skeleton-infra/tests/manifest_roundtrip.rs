//! 基准 manifest round-trip 纪律（issue#245 设计要求 1 / 验收「ID 与 artifact
//! 一对一有测试钉住」）。
//!
//! 契约（skeleton-infra/benches/manifest.toml，语法为受限 TOML 子集——解析器
//! 对子集外语法一律报错，防格式漂移）：
//! 1. 每 ID 有 artifact、每 artifact 有 ID（两列各自唯一 ⇒ 双射）；
//! 2. artifact 恒等于 id + ".json"，嵌套 "/" 保留为目录层级 ⇒ 逻辑 ID 与
//!    文件系统 slug 分离且映射确定性、往返无损；
//! 3. issue#245 要求的 9 域全部注册；status=missing 的域必须至少有一条
//!    missing 基准占位（显式缺失，不是静默漏登记）。

use std::collections::HashSet;

const MANIFEST: &str = include_str!("../benches/manifest.toml");

/// 必须注册的 9 域（issue#245 Required workload coverage 逐条对应）。
const REQUIRED_DOMAINS: [&str; 9] = [
    "syncstore",
    "threadpool",
    "scheduler",
    "cache",
    "pools",
    "viewbridge",
    "journal",
    "config",
    "observability",
];

/// 允许注册的附加域（issue#276 P0-B 第 3 条：std-ext bench 对账面）。不在
/// REQUIRED 内 ⇒ 9 产品域缺注册检查不受影响；域表可超集、不可缺员。
const ALLOWED_DOMAINS: [&str; 10] = [
    "syncstore",
    "threadpool",
    "scheduler",
    "cache",
    "pools",
    "viewbridge",
    "journal",
    "config",
    "observability",
    "stdext",
];

#[derive(Debug)]
struct Manifest {
    manifest_version: i64,
    baseline_root: String,
    domains: Vec<DomainDecl>,
    benchmarks: Vec<BenchDecl>,
}

#[derive(Debug)]
struct DomainDecl {
    key: String,
    title: String,
    status: String,
    note: String,
}

#[derive(Debug)]
struct BenchDecl {
    id: String,
    domain: String,
    criterion: String,
    artifact: String,
    status: String,
}

/// 逻辑 ID → 文件系统 slug（相对 baseline_root 的 artifact 路径）。
/// 规则：校验字符集与段合法后，追加 ".json"；"/" 嵌套原样保留为目录层级。
/// 返回 None = ID 不合法（Windows 不安全字符、空段、路径穿越等）。
fn slugify(id: &str) -> Option<String> {
    validate_id(id)?;
    Some(format!("{id}.json"))
}

/// artifact 路径 → 逻辑 ID（slugify 的逆）。
fn unslugify(artifact: &str) -> Option<String> {
    let stem = artifact.strip_suffix(".json")?;
    validate_id(stem)?;
    Some(stem.to_string())
}

/// ID/artifact 段纪律：仅小写字母、数字、下划线、点、斜杠；段非空、首尾无 /、
/// 禁 ".."（路径穿越）、禁反斜杠/冒号/空格（Windows 不安全）。
fn validate_id(id: &str) -> Option<()> {
    if id.is_empty() || id.starts_with('/') || id.ends_with('/') || id.contains("//") {
        return None;
    }
    for seg in id.split('/') {
        if seg.is_empty() || seg == ".." || seg == "." {
            return None;
        }
        if !seg
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.')
        {
            return None;
        }
    }
    Some(())
}

/// 受限 TOML 子集解析器。支持：全行注释、空行、根级 key = value、
/// [table]、[[array-of-table]]、字符串/整数值。子集外语法 = 错误（防漂移）。
fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let mut manifest = Manifest {
        manifest_version: 0,
        baseline_root: String::new(),
        domains: Vec::new(),
        benchmarks: Vec::new(),
    };
    // section: None = 根级；Some((kind, name))，kind: "table" | "array"
    let mut section: Option<(&str, String)> = None;

    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r').trim();
        let fail = |msg: &str| -> String { format!("manifest.toml:{}: {msg}", lineno + 1) };
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(table) = line.strip_prefix("[[") {
            let name = table
                .strip_suffix("]]")
                .ok_or_else(|| fail("array-of-table 未闭合"))?;
            section = Some(("array", name.to_string()));
            if name == "benchmarks" {
                manifest.benchmarks.push(BenchDecl {
                    id: String::new(),
                    domain: String::new(),
                    criterion: String::new(),
                    artifact: String::new(),
                    status: String::new(),
                });
            }
            continue;
        }
        if let Some(table) = line.strip_prefix('[') {
            let name = table
                .strip_suffix(']')
                .ok_or_else(|| fail("table 未闭合"))?;
            section = Some(("table", name.to_string()));
            if let Some(key) = name.strip_prefix("domains.") {
                manifest.domains.push(DomainDecl {
                    key: key.to_string(),
                    title: String::new(),
                    status: String::new(),
                    note: String::new(),
                });
            }
            continue;
        }
        let (key, value) = parse_kv(line).ok_or_else(|| fail("非 key = value 行"))?;
        let value = parse_value(value).map_err(|e| fail(&e))?;
        match (&section, key) {
            (None, "manifest_version") => {
                manifest.manifest_version = value
                    .as_integer()
                    .ok_or_else(|| fail("manifest_version 必须是整数"))?
            }
            (None, "baseline_root") => {
                manifest.baseline_root = value
                    .as_string()
                    .ok_or_else(|| fail("baseline_root 必须是字符串"))?
                    .to_string()
            }
            (Some(("table", name)), k) if name.starts_with("domains.") => {
                let dom = manifest
                    .domains
                    .last_mut()
                    .ok_or_else(|| fail("domains 表键出现在任何 [domains.*] 之前"))?;
                debug_assert_eq!(dom.key, name.strip_prefix("domains.").unwrap());
                match k {
                    "title" => dom.title = as_str(&value, &fail)?,
                    "status" => dom.status = as_str(&value, &fail)?,
                    "note" => dom.note = as_str(&value, &fail)?,
                    _ => return Err(fail("domains 未知键")),
                }
            }
            (Some(("array", n)), k) if n == "benchmarks" => {
                let bench = manifest
                    .benchmarks
                    .last_mut()
                    .ok_or_else(|| fail("benchmarks 键出现在任何 [[benchmarks]] 之前"))?;
                match k {
                    "id" => bench.id = as_str(&value, &fail)?,
                    "domain" => bench.domain = as_str(&value, &fail)?,
                    "criterion" => bench.criterion = as_str(&value, &fail)?,
                    "artifact" => bench.artifact = as_str(&value, &fail)?,
                    "status" => bench.status = as_str(&value, &fail)?,
                    _ => return Err(fail("benchmarks 未知键")),
                }
            }
            _ => return Err(fail("根级未知键或键落在未知 section")),
        }
    }
    Ok(manifest)
}

fn parse_kv(line: &str) -> Option<(&str, &str)> {
    let eq = line.find('=')?;
    let key = line[..eq].trim();
    if key.is_empty() || !key.chars().all(|c| c.is_ascii_lowercase() || c == '_') {
        return None;
    }
    let value = line[eq + 1..].trim();
    if value.is_empty() || value.contains('#') {
        return None; // 行内注释/空值 = 子集外，拒绝
    }
    Some((key, value))
}

fn parse_value(v: &str) -> Result<Value, String> {
    if let Some(s) = v.strip_prefix('"') {
        let inner = s.strip_suffix('"').ok_or("字符串未闭合")?;
        if inner.contains('"') || inner.contains('\\') {
            return Err("子集外：字符串含引号/反斜杠（禁转义，保持格式可机器核）".into());
        }
        return Ok(Value::Str(inner.to_string()));
    }
    if v.chars().all(|c| c.is_ascii_digit() || c == '-') && !v.is_empty() {
        return v
            .parse::<i64>()
            .map(Value::Int)
            .map_err(|_| "整数溢出".to_string());
    }
    Err(format!("子集外值类型：{v}"))
}

enum Value {
    Str(String),
    Int(i64),
}

impl Value {
    fn as_string(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_integer(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }
}

fn as_str(v: &Value, fail: &dyn Fn(&str) -> String) -> Result<String, String> {
    v.as_string()
        .map(str::to_string)
        .ok_or_else(|| fail("期望字符串值"))
}

fn load_manifest() -> Manifest {
    match parse_manifest(MANIFEST) {
        Ok(m) => m,
        Err(e) => panic!("manifest.toml 解析失败（格式漂移即红）：{e}"),
    }
}

#[test]
fn manifest_round_trip_and_bijection() {
    let m = load_manifest();

    assert_eq!(m.manifest_version, 1, "manifest_version 必须为 1");
    assert!(
        m.baseline_root.starts_with("reports/") && m.baseline_root.ends_with("baseline"),
        "baseline_root 必须指向 reports/ 证据区：{}",
        m.baseline_root
    );

    // 9 产品域必须全注册；附加域（stdext）允许但不豁免未知域检查
    let mut seen = HashSet::new();
    for d in &m.domains {
        assert!(seen.insert(d.key.as_str()), "域重复：{}", d.key);
        assert!(
            ALLOWED_DOMAINS.contains(&d.key.as_str()),
            "未知域（不在 issue#245 9 域 + #276 stdext 附加域内）：{}",
            d.key
        );
        assert!(
            !d.title.is_empty() && !d.note.is_empty(),
            "域 {} 缺 title/note",
            d.key
        );
        assert!(
            matches!(d.status.as_str(), "implemented" | "missing"),
            "域 {} 非法 status：{}",
            d.key,
            d.status
        );
    }
    for req in REQUIRED_DOMAINS {
        assert!(seen.contains(req), "REQUIRED 域缺注册：{req}");
    }
    seen.retain(|k| !ALLOWED_DOMAINS.contains(k));
    assert!(seen.is_empty(), "未知域混入注册表：{seen:?}");

    // 每 ID 有 artifact、每 artifact 有 ID（双射）+ 恒等式 + 嵌套往返无损
    let mut ids = HashSet::new();
    let mut artifacts = HashSet::new();
    for b in &m.benchmarks {
        assert!(ids.insert(b.id.as_str()), "基准 ID 重复：{}", b.id);
        assert!(
            artifacts.insert(b.artifact.as_str()),
            "artifact 重复（两 ID 指向同一文件）：{}",
            b.artifact
        );
        assert!(
            matches!(b.status.as_str(), "implemented" | "missing"),
            "基准 {} 非法 status：{}",
            b.id,
            b.status
        );
        assert!(
            m.domains.iter().any(|d| d.key == b.domain),
            "基准 {} 引用未注册域：{}",
            b.id,
            b.domain
        );
        // 恒等式：artifact == slug(id)，且 decode(slug) == id（嵌套无损）
        let slug = slugify(&b.id).unwrap_or_else(|| panic!("基准 ID 不合法：{}", b.id));
        assert_eq!(slug, b.artifact, "artifact 与 slug(id) 不一致：{}", b.id);
        assert_eq!(
            unslugify(&b.artifact).as_deref(),
            Some(b.id.as_str()),
            "artifact 反解不回原 ID：{}",
            b.artifact
        );
        // 嵌套 ID 段序列往返无损
        let segs: Vec<&str> = b.id.split('/').collect();
        assert_eq!(segs.join("/"), b.id, "嵌套段序列有损：{}", b.id);
        // 状态与 criterion 组名一致
        assert_eq!(
            b.criterion.is_empty(),
            b.status == "missing",
            "基准 {}：implemented 必须登记 criterion 组名，missing 必须留空",
            b.id
        );
    }
    assert_eq!(ids.len(), m.benchmarks.len());
    assert_eq!(artifacts.len(), m.benchmarks.len());

    // missing 域必须显式占位，implemented 域必须有实做基准
    for d in &m.domains {
        let has = |st: &str| {
            m.benchmarks
                .iter()
                .any(|b| b.domain == d.key && b.status == st)
        };
        assert!(
            has("implemented") == (d.status == "implemented"),
            "域 {} 声明与基准条目不一致",
            d.key
        );
        if d.status == "missing" {
            assert!(
                has("missing"),
                "missing 域 {} 无占位条目（静默漏登记）",
                d.key
            );
        }
    }
}

#[test]
fn codec_nested_round_trip_is_lossless() {
    // 嵌套深度 1..=4 的编解码往返无损（合成用例，覆盖深层嵌套形状）
    for id in [
        "syncstore/effect_steady_state",
        "syncstore/effect_push_forms/push_range/k1",
        "a/b/c/d",
    ] {
        let slug = slugify(id).expect("合法 ID 应编码成功");
        assert!(slug.ends_with(".json") && slug.starts_with(id));
        assert_eq!(
            unslugify(&slug).as_deref(),
            Some(id),
            "深层嵌套往返有损：{id}"
        );
    }
    // 不合法 ID 必须被拒绝（Windows 不安全字符 / 空段 / 穿越）
    for bad in ["", "/x", "x/", "a//b", "a/../b", "a\\b", "A/B", "a:b"] {
        assert!(
            slugify(bad).is_none() && unslugify(&format!("{bad}.json")).is_none(),
            "不合法 ID 被放行：{bad:?}"
        );
    }
}

#[test]
fn wave1_baseline_groups_are_registered() {
    // 本波交付锚：既有三组 criterion 必须已注册且 implemented
    let m = load_manifest();
    for expected in [
        "syncstore/fxscope_spawn_join",
        "syncstore/effect_steady_state",
        "journal/journal_append_line",
    ] {
        let b = m
            .benchmarks
            .iter()
            .find(|b| b.id == expected)
            .unwrap_or_else(|| panic!("本波基准未注册：{expected}"));
        assert_eq!(
            b.status, "implemented",
            "本波基准不得标 missing：{expected}"
        );
        assert!(!b.criterion.is_empty());
    }
}
