//! bench_env：环境元数据采集器（issue#245 设计要求 4）。
//!
//! 独立 [[bench]] target（harness=false，纯 std，无 feature 门，不测任何东西）：
//! 只采集本机环境 → 写一份 JSON。默认落
//! `reports/2026-12-11-roadmap/baseline/env.json`；runner 传 `--out` 重定向。
//!
//! 分工：本采集器采「只有运行时进程才知道」的事实（CPU 型号、OS 版本、核数、
//! rustc/cargo 工具链、编译期 feature 面、target triple）；workload 参数、commit
//! SHA、criterion 版本、cargo flags 由 runner 经 CLI 传入（runner 是唯一知道
//! 完整命令行的角色），本采集器逐字合并，不二次加工。探针失败记 null 并进
//! probe_errors（禁伪造数据）。
//!
//! 跑法：`cargo +1.96.0 bench -p udf-skeleton-infra --bench bench_env -- --out <path>`
//! （可与 infra 同 feature 口径，本 target 不依赖任何 feature。）

use std::collections::BTreeMap;
use std::env;
use std::process::Command;
use std::thread::available_parallelism;
use std::time::{SystemTime, UNIX_EPOCH};

// ── 迷你 JSON（纯 std，无第三方依赖纪律）────────────────────────────────────

enum J {
    Str(String),
    /// 逐字透传（已校验合法的 JSON 片段，如 runner 组装的 workload_params）。
    Raw(String),
    Num(f64),
    Bool(bool),
    Null,
    Arr(Vec<J>),
    Obj(BTreeMap<String, J>),
}

impl J {
    fn s(v: impl Into<String>) -> J {
        J::Str(v.into())
    }
    fn raw(text: String) -> J {
        J::Raw(text)
    }
    fn obj(pairs: Vec<(&str, J)>) -> J {
        J::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    }
    fn write(&self, out: &mut String) {
        match self {
            J::Str(s) => write_escaped(s, out),
            J::Raw(t) => out.push_str(t),
            J::Num(n) => {
                if n.fract() == 0.0 && n.abs() < 9e15 {
                    out.push_str(&format!("{}", *n as i64));
                } else {
                    out.push_str(&format!("{n}"));
                }
            }
            J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            J::Null => out.push_str("null"),
            J::Arr(items) => {
                out.push('[');
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    it.write(out);
                }
                out.push(']');
            }
            J::Obj(map) => {
                out.push('{');
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_escaped(k, out);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_escaped(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

// ── 探针 ─────────────────────────────────────────────────────────────────────

/// 跑一条命令取 stdout（非零退出/不存在 = None，错误进 probe_errors）。
fn probe(cmd: &str, args: &[&str], errors: &mut Vec<String>) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))
        .ok()?;
    if !out.status.success() {
        errors.push(format!("{cmd}: exit {:?}", out.status.code()));
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

fn cpu_model(errors: &mut Vec<String>) -> J {
    // 链路：wmic（快，新 Windows 可能没有）→ powershell CIM（慢但稳）→
    // PROCESSOR_IDENTIFIER env（恒有，但只有 family/model 步进码）。
    if let Some(out) = probe("wmic", &["cpu", "get", "name", "/value"], errors) {
        for line in out.lines() {
            if let Some(name) = line.strip_prefix("Name=") {
                if !name.trim().is_empty() {
                    return J::s(name.trim());
                }
            }
        }
    }
    if let Some(out) = probe(
        "powershell",
        &[
            "-NoProfile",
            "-Command",
            "(Get-CimInstance Win32_Processor).Name",
        ],
        errors,
    ) {
        return J::s(out);
    }
    match env::var("PROCESSOR_IDENTIFIER") {
        Ok(v) => J::s(format!("{v} (PROCESSOR_IDENTIFIER 兜底，无友好型号)")),
        Err(_) => {
            errors.push("cpu model: 三条探针全失败".into());
            J::Null
        }
    }
}

fn os_version(errors: &mut Vec<String>) -> J {
    // `cmd /c ver` 输出形如 "\nMicrosoft Windows [Version 10.0.26200.7019]\n"
    probe("cmd", &["/c", "ver"], errors)
        .map(|v| {
            let a = v.find('[').map(|i| i + 1).unwrap_or(0);
            let b = v.find(']').unwrap_or(v.len());
            J::s(v[a..b].trim())
        })
        .unwrap_or(J::Null)
}

fn target_triple() -> String {
    let env = if cfg!(target_env = "msvc") {
        "msvc"
    } else if cfg!(target_env = "gnu") {
        "gnu"
    } else {
        "unknown"
    };
    format!("{}-pc-{}-{}", env::consts::ARCH, env::consts::OS, env)
}

/// rustc -vV 的 key: value 面抽值。
fn rustc_field(vv: &str, key: &str) -> Option<String> {
    vv.lines().find_map(|l| {
        l.strip_prefix(key)?
            .strip_prefix(':')
            .map(|v| v.trim().to_string())
    })
}

fn epoch_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (h, mi, s) = ((secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    let z = (secs / 86400) as i64 + 719_468; // civil_from_days（Hinnant）
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 {
        era * 400 + yoe + 1
    } else {
        era * 400 + yoe
    };
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

// ── CLI ──────────────────────────────────────────────────────────────────────

struct Args {
    out: String,
    features: Option<String>,
    cargo_flags: Option<String>,
    allocator: Option<String>,
    workload: Option<String>, // 逐字内嵌的 workload JSON
    commit: Option<String>,
    criterion_version: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let mut it = env::args().skip(1);
    let mut a = Args {
        out: String::new(),
        features: None,
        cargo_flags: None,
        allocator: None,
        workload: None,
        commit: None,
        criterion_version: None,
    };
    while let Some(k) = it.next() {
        // cargo bench 会给 harness=false 目标附加无值旗标（实测 --bench）——跳过。
        if matches!(
            k.as_str(),
            "--bench" | "--test" | "--nocapture" | "--show-output" | "--exact"
        ) {
            continue;
        }
        let v = it.next().ok_or_else(|| format!("{k} 缺值"))?;
        match k.as_str() {
            "--out" => a.out = v,
            "--features" => a.features = Some(v),
            "--cargo-flags" => a.cargo_flags = Some(v),
            "--allocator" => a.allocator = Some(v),
            "--workload" => a.workload = Some(v),
            "--commit" => a.commit = Some(v),
            "--criterion-version" => a.criterion_version = Some(v),
            other => {
                return Err(format!(
                    "未知参数 {other}（支持 --out/--features/--cargo-flags/--allocator/--workload/--commit/--criterion-version）"
                ));
            }
        }
    }
    if a.out.is_empty() {
        // 默认：仓库根 reports/...（CARGO_MANIFEST_DIR = skeleton-infra/）
        a.out = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../reports/2026-12-11-roadmap/baseline/env.json"
        )
        .to_string();
    }
    Ok(a)
}

fn main() {
    if let Err(e) = run() {
        eprintln!("bench_env: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let mut errors: Vec<String> = Vec::new();

    let rustc_vv = probe("rustc", &["-vV"], &mut errors).unwrap_or_default();
    let cargo_ver = probe("cargo", &["--version"], &mut errors).unwrap_or_default();

    let mut workload = J::Obj(BTreeMap::new());
    if let Some(raw) = &args.workload {
        if !raw.trim().is_empty() {
            // 逐字内嵌（runner 已保证是合法 JSON；这里仅校验可解析性防伪数据）
            match serde_workload_validate(raw) {
                Ok(()) => workload = J::raw(raw.clone()),
                Err(e) => return Err(format!("--workload 非合法 JSON：{e}")),
            }
        }
    }

    let cpu = cpu_model(&mut errors);
    let os_v = os_version(&mut errors);
    let cores = available_parallelism()
        .map(|n| n.get() as f64)
        .unwrap_or(0.0);
    let commit = match &args.commit {
        Some(c) => J::s(c.clone()),
        None => probe("git", &["rev-parse", "HEAD"], &mut errors)
            .map(J::s)
            .unwrap_or(J::Null),
    };

    let doc = J::obj(vec![
        ("schema", J::s("bench-env/1")),
        ("collected_at_utc", J::s(epoch_utc())),
        (
            "cpu",
            J::obj(vec![("model", cpu), ("logical_cores", J::Num(cores))]),
        ),
        (
            "os",
            J::obj(vec![
                ("system", J::s(env::consts::OS)),
                ("version", os_v),
                ("arch", J::s(env::consts::ARCH)),
                ("family", J::s(env::consts::FAMILY)),
            ]),
        ),
        ("target_triple", J::s(target_triple())),
        (
            "toolchain",
            J::obj(vec![
                (
                    "rustc",
                    J::s(rustc_field(&rustc_vv, "release").unwrap_or_default()),
                ),
                (
                    "rustc_host",
                    J::s(rustc_field(&rustc_vv, "host").unwrap_or_default()),
                ),
                ("cargo", J::s(cargo_ver)),
                (
                    "rustup_toolchain",
                    env::var("RUSTUP_TOOLCHAIN").map(J::s).unwrap_or(J::Null),
                ),
            ]),
        ),
        (
            "compile_time",
            J::obj(vec![
                (
                    "features",
                    J::s(
                        "features 见 args.features（CARGO_FEATURE_* 仅 build script 环境可见，bench 编译单元 option_env! 恒 None，2026-12-11 实测）",
                    ),
                ),
                ("debug_assertions", J::Bool(cfg!(debug_assertions))),
                ("panic_abort", J::Bool(cfg!(panic = "abort"))),
            ]),
        ),
        (
            "args",
            J::obj(vec![
                (
                    "features",
                    args.features.clone().map(J::s).unwrap_or(J::Null),
                ),
                (
                    "cargo_flags",
                    args.cargo_flags.clone().map(J::s).unwrap_or(J::Null),
                ),
                (
                    "allocator",
                    args.allocator.clone().map(J::s).unwrap_or(J::Null),
                ),
                (
                    "criterion_version",
                    args.criterion_version.clone().map(J::s).unwrap_or(J::Null),
                ),
            ]),
        ),
        ("workload_params", workload),
        ("commit_sha", commit),
        (
            "probe_errors",
            J::Arr(errors.into_iter().map(J::s).collect()),
        ),
    ]);

    let mut json = String::new();
    doc.write(&mut json);
    json.push('\n');

    // 原子落盘：tmp → replace（同目录，防跨盘 replace 失败）
    let path = std::path::Path::new(&args.out);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("replace {}: {e}", path.display()))?;
    println!("bench_env: wrote {}", path.display());
    Ok(())
}

// ── workload JSON 校验（不复述其内容，只验合法性）───────────────────────────

/// 极小 JSON 校验器：只验「括号/引号配平」级别合法性，内容逐字透传。
fn serde_workload_validate(s: &str) -> Result<(), String> {
    let mut depth = 0usize;
    let mut in_str = false;
    let mut esc = false;
    for c in s.chars() {
        if in_str {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
        } else {
            match c {
                '"' => in_str = true,
                '{' | '[' => depth += 1,
                '}' | ']' => depth = depth.checked_sub(1).ok_or("括号不平衡")?,
                _ => {}
            }
        }
    }
    if in_str {
        return Err("字符串未闭合".into());
    }
    if depth != 0 {
        return Err("括号不平衡".into());
    }
    Ok(())
}
