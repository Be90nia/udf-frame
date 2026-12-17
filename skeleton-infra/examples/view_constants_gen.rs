//! M3 命名工件生成器（ADR 0006 / 规格 §3.6 末段；零三方纯 std）：
//! 读 `docs/view-bridge-constants/manifest.toml`（手维护真源）→ 写 TS/Python/C
//! 三件常量文件（生成物入库同目录，UI 侧引用常量而非手写字符串——Tauri 式
//! 命名漂移在生成期暴露而非运行期）。
//!
//! - 默认：写生成物；
//! - `--check`：只比对不写（diff 非空 = 退出码 1——清单改了未重生成即红）。
//! - `--manifest <path>`：改读指定清单（fixture 验收面；默认 = 仓内真源）。
//!
//! CI 一致性断言：`cargo run -p udf-skeleton-infra --example view_constants_gen -- --check`
use std::fs;
use std::path::Path;

const MANIFEST: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../docs/view-bridge-constants/manifest.toml"
);

/// 最小行式清单解析（真源格式自持，不引 TOML 依赖）：`key = value` 顶层 +
/// `[[binding]]` 段；值支持数字、字符串、字符串数组。
#[derive(Default)]
struct Manifest {
    protocol_version: u8,
    /// `[header]` 段：区域头/索引/TLV 布局常量（键序即生成序）。
    header: Vec<(String, u64)>,
    bindings: Vec<Binding>,
}

#[derive(Default)]
struct Binding {
    path: String,
    kind: u16,
    fields: Vec<String>,
}

/// PayloadTag 命名空间装配闸（gh-292 P1 / DAR G16-D1）：清单（跨语言常量
/// 唯一真源）里采用方声明只允许 `0`（自描述）与 `0x0001..=0x7FFF`（采用方
/// 扩展）；`0x8000..=0xFFFF` 为框架保留段，仅 allowlist 内的号可出现。
/// 分段真源 = `skeleton::view::PayloadTag` 文档（protobuf reserved 纪律）；
/// 框架新增保留 tag 时登记进 allowlist，与协议规范同步演进。
const FRAMEWORK_RESERVED_TAGS: &[u16] = &[];

fn validate_payload_kind(kind: u16) -> Result<(), String> {
    match kind {
        // 0 = 自描述段（合法，读侧按 JSON 自描述处理）；0x0001..=0x7FFF = 采用方扩展段。
        0..=0x7fff => Ok(()),
        // 框架保留段：仅 allowlist（框架注册表）内号合法。
        _ if FRAMEWORK_RESERVED_TAGS.contains(&kind) => Ok(()),
        _ => Err(
            "enters framework-reserved namespace 0x8000..=0xFFFF without framework allowlist \
             (adopter kinds must be 0 or 0x0001..=0x7FFF)"
                .to_string(),
        ),
    }
}
fn parse_unquote(v: &str) -> String {
    let t = v.trim();
    t.trim_matches('"').to_string()
}

fn parse_manifest(text: &str) -> Result<Manifest, String> {
    let mut m = Manifest::default();
    let mut in_binding = false;
    let mut in_header = false;
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line == "[header]" {
            in_header = true;
            in_binding = false;
            continue;
        }
        if line == "[[binding]]" {
            m.bindings.push(Binding::default());
            in_binding = true;
            in_header = false;
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            return Err(format!(
                "manifest line {}: expect `key = value`, got {raw:?}",
                n + 1
            ));
        };
        let (k, v) = (k.trim(), v.trim());
        match (in_header, in_binding, k) {
            (true, _, k) if !k.is_empty() => {
                let v: u64 = v
                    .parse()
                    .map_err(|_| format!("manifest line {}: bad {k}", n + 1))?;
                m.header.push((k.to_string(), v));
            }
            (false, false, "protocol_version") => {
                m.protocol_version = v
                    .parse()
                    .map_err(|_| format!("manifest line {}: bad protocol_version", n + 1))?
            }
            (false, true, "path") => {
                m.bindings.last_mut().expect("binding opened").path = parse_unquote(v)
            }
            (false, true, "kind") => {
                let kind: u16 = v
                    .parse()
                    .map_err(|_| format!("manifest line {}: bad kind", n + 1))?;
                validate_payload_kind(kind)
                    .map_err(|e| format!("manifest line {}: kind {kind:#06x} {e}", n + 1))?;
                m.bindings.last_mut().expect("binding opened").kind = kind
            }
            (false, true, "fields") => {
                let inner = v.trim_start_matches('[').trim_end_matches(']');
                let fields = inner
                    .split(',')
                    .map(parse_unquote)
                    .filter(|f| !f.is_empty())
                    .collect();
                m.bindings.last_mut().expect("binding opened").fields = fields;
            }
            _ => return Err(format!("manifest line {}: unexpected key `{k}`", n + 1)),
        }
    }
    Ok(m)
}

/// 路径 → UPPER_SNAKE 常量尾段："/derived/remaining" → DERIVED_REMAINING。
fn const_tail(path: &str) -> String {
    path.split('/')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_uppercase())
        .collect::<Vec<_>>()
        .join("_")
}

fn field_consts(m: &Manifest) -> Vec<(String, String)> {
    let mut seen = Vec::new();
    for b in &m.bindings {
        for f in &b.fields {
            if !seen.iter().any(|(n, _): &(String, String)| n == f) {
                seen.push((f.clone(), f.to_uppercase()));
            }
        }
    }
    seen
}

fn render(m: &Manifest) -> (String, String, String) {
    let head = "// 由 view_constants_gen 自 manifest.toml 生成（ADR 0006 M3）——禁手改；清单为唯一真源。\n// CI 断言：cargo run -p udf-skeleton-infra --example view_constants_gen -- --check\n".to_string();
    let mut ts = format!(
        "{head}export const PROTOCOL_VERSION = {} as const;\n",
        m.protocol_version
    );
    let mut py = format!(
        "# 由 view_constants_gen 自 manifest.toml 生成（ADR 0006 M3）——禁手改；清单为唯一真源。\nPROTOCOL_VERSION = {}\n",
        m.protocol_version
    );
    let mut c = format!(
        "/* 由 view_constants_gen 自 manifest.toml 生成（ADR 0006 M3）——禁手改；清单为唯一真源。 */\n#define UVBR_PROTOCOL_VERSION {}\n",
        m.protocol_version
    );
    // 区域头布局：跨语言读器只引生成物（禁手写偏移字面量）。
    for (key, value) in &m.header {
        let upper = key.to_uppercase();
        ts.push_str(&format!("export const {upper} = {value} as const;\n"));
        py.push_str(&format!("{upper} = {value}\n"));
        c.push_str(&format!("#define UVBR_{upper} {value}\n"));
    }
    for b in &m.bindings {
        let tail = const_tail(&b.path);
        ts.push_str(&format!(
            "export const PATH_{tail} = {:?} as const;\nexport const KIND_{tail} = {} as const;\n",
            b.path, b.kind
        ));
        py.push_str(&format!(
            "PATH_{tail} = {:?}\nKIND_{tail} = {}\n",
            b.path, b.kind
        ));
        c.push_str(&format!(
            "#define UVBR_PATH_{tail} \"{}\"\n#define UVBR_KIND_{tail} {}\n",
            b.path, b.kind
        ));
    }
    for (name, upper) in field_consts(m) {
        ts.push_str(&format!(
            "export const FIELD_{upper} = {name:?} as const;\n"
        ));
        py.push_str(&format!("FIELD_{upper} = {name:?}\n"));
        c.push_str(&format!("#define UVBR_FIELD_{upper} \"{}\"\n", name));
    }
    (ts, py, c)
}

fn main() {
    let mut check = false;
    let mut manifest = MANIFEST.to_string();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => check = true,
            // fixture 面校验入口（gh-292 验收：注入坏 kind 的临时清单必须红）。
            "--manifest" => {
                manifest = args
                    .next()
                    .unwrap_or_else(|| panic!("--manifest needs a path"));
            }
            other => panic!("unknown arg {other:?} (usage: [--check] [--manifest <path>])"),
        }
    }
    let text = fs::read_to_string(&manifest).unwrap_or_else(|e| panic!("read {manifest}: {e}"));
    let m = parse_manifest(&text).unwrap_or_else(|e| panic!("{e}"));
    let (ts, py, c) = render(&m);
    let dir = Path::new(&manifest).parent().expect("manifest has parent");
    let mut dirty = false;
    for (name, body) in [
        ("view_bridge_constants.ts", ts),
        ("view_bridge_constants.py", py),
        ("view_bridge_constants.h", c),
    ] {
        let path = dir.join(name);
        match fs::read_to_string(&path) {
            Ok(existing) if existing == body => {}
            Ok(_) if check => {
                println!("--check: {name} differs from manifest (rerun generator to sync)");
                dirty = true;
            }
            _ => {
                if check {
                    println!("--check: {name} missing (rerun generator to sync)");
                    dirty = true;
                } else {
                    fs::write(&path, body).unwrap_or_else(|e| panic!("write {name}: {e}"));
                    println!("wrote {}", path.display());
                }
            }
        }
    }
    if dirty {
        std::process::exit(1);
    }
    if check {
        println!("--check ok: generated files match manifest");
    }
}
