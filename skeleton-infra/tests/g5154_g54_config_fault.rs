#![cfg(feature = "config-json")]
//! G54 A.8 缺口收口（#335 A.8：save 中途失败注入 + TOML 映射边界）。
//!
//! 已覆盖面不重建：`config.rs`（happy path/覆盖/bad json/TOML 往返/顶层
//! Datetime 拒绝）、`config_limit.rs`/`config_depth.rs`（闸面）、
//! `config_permissions.rs`（Unix 权限五项）、`g54_config_semantics.rs`（三层
//! 链五形状/并发 save/symlink 目标/Datetime 保真）。产品内 fault 面只有
//! `std-ext/src/fsx/atomic.rs` 的 cfg(test) 单测（不同 crate，集成面不可达）。
//!
//! 本文件补：
//! ① **save 中途失败注入**（配置产品级零覆盖）——rename 段失败（目标=已存在
//!    目录，两平台恒败）：typed `ConfigError::File`、临时件自清无残留、既有
//!    目标原样、旁件不误删（JSON/TOML 两个 save 入口各一）；父目录缺失不隐式
//!    mkdir；create 段失败（Unix 只读父目录，cfg(unix) 归 CI 面）。
//!    判别力：杀「rename 失败不清理临时件」「错误误分类」「隐式建目录」变异。
//! ② **TOML 映射边界**——非有限浮点（nan/±inf）typed 面往返保真（TOML 1.0
//!    合法值）而统一值面显式拒绝（`toml_value_to_json` Float 分支零测试，杀
//!    「静默降级 null」变异）；嵌套不支持值（表内/数组内）递归传播；i64 极值
//!    两面往返。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use skeleton::config::ConfigError;
use skeleton_infra::config::ConfigFile;
#[cfg(feature = "config-toml")]
use skeleton_infra::config::{load_toml, save_toml};
use std_ext::fsx::{TempDir, temp_dir_in};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct App {
    host: String,
    port: u16,
}

fn app(host: &str, port: u16) -> App {
    App {
        host: host.to_string(),
        port,
    }
}

/// 工作区内临时根（Drop 兜底，守卫禁再手动删树）。
struct Guard(TempDir);

fn guard(tag: &str) -> Guard {
    Guard(
        temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("g5154-{tag}-"))
            .expect("temp root under CARGO_TARGET_TMPDIR"),
    )
}

impl Guard {
    fn path(&self) -> &Path {
        self.0.path()
    }
}

/// 断言目录内无 `atomic-*` 临时件残留（tests/g54_config_semantics.rs 同款）。
fn assert_no_atomic_residue(dir: &Path) {
    let residue: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("atomic-"))
        })
        .collect();
    assert!(residue.is_empty(), "atomic-* 残留: {residue:?}");
}

fn expect_file_error(err: ConfigError, want_path: &Path, what: &str) {
    match err {
        ConfigError::File { path, .. } => {
            assert_eq!(path, want_path, "{what}: 错误须携带目标路径");
        }
        other => panic!("{what}: 期望 File，得 {other:?}"),
    }
}

// ── ① save 中途失败：rename 段（目标=已存在目录，两平台恒败） ───────────

#[test]
fn save_json_onto_directory_is_file_error_without_residue() {
    let g = guard("dir-json");
    let target = g.path().join("occupied");
    fs::create_dir(&target).unwrap();
    let sibling = g.path().join("sibling.json");
    fs::write(&sibling, b"keep me").unwrap();

    let err = ConfigFile::save(&app("db.internal", 1), &target).unwrap_err();
    expect_file_error(err, &target, "rename 段失败");

    // 既有目标（目录）原样；旁件不误删；临时件已自清。
    assert!(target.is_dir(), "既有目录不得被 rename 波及");
    assert_eq!(fs::read(&sibling).unwrap(), b"keep me", "旁件不得误删");
    assert_no_atomic_residue(g.path());
}

#[cfg(feature = "config-toml")]
#[test]
fn save_toml_onto_directory_is_file_error_without_residue() {
    let g = guard("dir-toml");
    let target = g.path().join("occupied");
    fs::create_dir(&target).unwrap();

    let err = save_toml(&app("db.internal", 1), &target).unwrap_err();
    expect_file_error(err, &target, "save_toml rename 段失败");

    assert!(target.is_dir(), "既有目录不得被 rename 波及");
    assert_no_atomic_residue(g.path());
}

// ── ① save 中途失败：create 段（父目录缺失） ────────────────────────────

#[test]
fn save_json_missing_parent_is_file_error_creating_nothing() {
    let g = guard("no-parent");
    let target = g.path().join("no-such-dir").join("app.json");

    let err = ConfigFile::save(&app("db.internal", 1), &target).unwrap_err();
    expect_file_error(err, &target, "父目录缺失");

    // fail-visible 不隐式 mkdir：目录与文件都不存在，无临时件散落。
    assert!(!g.path().join("no-such-dir").exists(), "不得隐式建父目录");
    assert_no_atomic_residue(g.path());
}

// ── ① save 中途失败：create 段（只读父目录；cfg(unix) 归 CI 面） ────────

#[cfg(unix)]
#[test]
fn save_json_readonly_parent_is_file_error_without_residue() {
    use std::os::unix::fs::PermissionsExt;

    let g = guard("ro-parent");
    let parent = g.path().join("ro");
    fs::create_dir(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).unwrap();

    let target = parent.join("app.json");
    let err = ConfigFile::save(&app("db.internal", 1), &target).unwrap_err();
    expect_file_error(err, &target, "只读父目录 create 段失败");

    // 目录恢复可写后仍无任何创建（临时件未建/已清），旁件面干净。
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(!target.exists(), "目标不得被部分创建");
    assert_no_atomic_residue(&parent);
}

// ── ② TOML 映射边界：非有限浮点 typed 往返 / 统一面拒绝 ────────────────

#[cfg(feature = "config-toml")]
mod toml_boundary {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Ratio {
        ratio: f64,
    }

    /// nan/±inf 是 TOML 1.0 合法浮点：typed 面（save_toml/load_toml）往返保真；
    /// 同一文件进统一值面（file_layer_toml）必须显式拒绝——禁静默降级 null。
    #[test]
    fn non_finite_float_typed_round_trips_unified_face_rejects() {
        for (tag, value) in [
            ("nan", f64::NAN),
            ("inf", f64::INFINITY),
            ("neg-inf", f64::NEG_INFINITY),
        ] {
            let g = guard(&format!("nonfinite-{tag}"));
            let file = g.path().join("ratio.toml");

            save_toml(&Ratio { ratio: value }, &file).unwrap();
            let text = fs::read_to_string(&file).unwrap();
            assert!(
                text.contains("nan") || text.contains("inf"),
                "{tag}: 非有限值须按 TOML 1.0 字面写出，实为: {text}"
            );

            let back: Ratio = load_toml(&file).unwrap();
            assert!(
                (back.ratio.is_nan() && value.is_nan()) || back.ratio == value,
                "{tag}: typed 往返须保真"
            );

            let err = ConfigFile::<Ratio>::new()
                .file_layer_toml(&file)
                .unwrap_err();
            match &err {
                ConfigError::Parse { source, .. } => {
                    assert!(
                        source.to_string().contains("non-finite"),
                        "{tag}: 统一面须报 non-finite，实为: {source}"
                    );
                }
                other => panic!("{tag}: 期望 Parse，得 {other:?}"),
            }
        }
    }

    /// 嵌套在表/数组里的不支持值：递归转换须把错误带上浮（杀「吞递归错误」变异）。
    #[test]
    fn nested_unsupported_values_propagate_through_recursion() {
        let cases: [(&str, &str, &str); 3] = [
            (
                "table-datetime",
                "[deep]\nt = 1979-05-27T07:32:00Z\n",
                "datetime",
            ),
            (
                "array-datetime",
                "stamps = [1979-05-27T07:32:00Z]\n",
                "datetime",
            ),
            ("table-nan", "[deep]\nratio = nan\n", "non-finite"),
        ];
        for (tag, toml_text, needle) in cases {
            let g = guard(&format!("nested-{tag}"));
            let file = g.path().join("nested.toml");
            fs::write(&file, toml_text).unwrap();

            let err = ConfigFile::<App>::new().file_layer_toml(&file).unwrap_err();
            match &err {
                ConfigError::Parse { source, .. } => {
                    assert!(
                        source.to_string().contains(needle),
                        "{tag}: 嵌套不支持值须带上浮含 {needle}，实为: {source}"
                    );
                }
                other => panic!("{tag}: 期望 Parse，得 {other:?}"),
            }
        }
    }

    /// i64 极值：typed 往返 + 统一面（JSON Number 同宽）两面都保真。
    #[test]
    fn integer_extremes_round_trip_both_faces() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Big {
            min: i64,
            max: i64,
        }
        let big = Big {
            min: i64::MIN,
            max: i64::MAX,
        };

        let g = guard("i64-extremes");
        let file = g.path().join("big.toml");
        save_toml(&big, &file).unwrap();

        let typed: Big = load_toml(&file).unwrap();
        assert_eq!(typed, big, "typed 面极值保真");

        let unified: Big = ConfigFile::new()
            .file_layer_toml(&file)
            .unwrap()
            .load()
            .unwrap();
        assert_eq!(unified, big, "统一面（toml→json 同宽映射）极值保真");
    }
}
