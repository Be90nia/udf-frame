//! G54 ConfigFile 契约闭环测试（#330）：分层合并参考示例（三层链五形状）、
//! TOML 类型化 Datetime 保真往返、并发 save last-writer-wins、Unix symlink
//! 目标的 rename 语义（替换条目本身、不穿链接写 referent）、`max_file_bytes`
//! 只界读不界 save。
//!
//! `#![cfg(feature = "config-json")]` 门控（config-toml 隐含 config-json；
//! feature 关时整文件为空，默认面零负担）。临时目录守卫=fsx `temp_dir_in`
//! 自产自销（tests/config.rs 同款）。

#![cfg(feature = "config-json")]

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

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
        temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("g54-{tag}-"))
            .expect("temp root under CARGO_TARGET_TMPDIR"),
    )
}

impl Guard {
    fn path(&self) -> &Path {
        self.0.path()
    }
}

/// 断言目录内无 `atomic-*` 临时件残留。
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

// ── 分层合并参考示例（#330 验收：reference 示例表的可执行对应物）──

// 三层链 default（低）→ file（中）→ 程序化 layer（高），同场演示五种形状：
// 对象∩对象递归合并（高层同名键覆盖、缺键保留）、数组整体替换（不按下标
// 合并/拼接）、null 显式替换、标量替换。折叠后只做一次目标类型反序列化。
#[test]
fn three_layer_merge_reference_example() {
    let g = guard("merge-table");
    let file = g.path().join("layer.json");
    fs::write(&file, br#"{"db": {"port": 5432}, "tags": [1, 2]}"#).unwrap();

    let v: serde_json::Value = ConfigFile::new()
        .default_layer(&serde_json::json!({
            "db": {"host": "a", "port": 1},
            "tags": [0],
            "opt": "kept-until-nulled",
            "name": "base-name",
        }))
        .unwrap()
        .file_layer(&file)
        .unwrap()
        .layer(serde_json::json!({
            "tags": [9],
            "opt": null,
            "name": "override-name",
        }))
        .load()
        .unwrap();

    assert_eq!(
        v["db"],
        serde_json::json!({"host": "a", "port": 5432}),
        "对象∩对象递归合并：文件层 port 覆盖 default，host 缺键保留"
    );
    assert_eq!(
        v["tags"],
        serde_json::json!([9]),
        "数组整体替换：最高层 [9] 替换文件层 [1,2]（不按下标/拼接）"
    );
    assert_eq!(
        v["opt"],
        serde_json::Value::Null,
        "null 是显式值：替换不吞并"
    );
    assert_eq!(v["name"], "override-name", "标量替换：高层整体换掉低层子树");
}

// ── 深度闸逐层前置：深**低**层被浅高层覆盖也不放行（#330 验收）──

// 深层闸必须在 fold 之前逐层校验，不能只看折叠终值：低优先级深层即使会被
// 高优先级浅值整体替换，也必须先被拒绝（#252 的风险面=校验前的递归 merge
// 已进入深树；闸后置时本用例会假绿——终值浅、闸照过）。深 129 层在测试规模
// 不炸栈，但正确行为=可恢复 Invalid。
#[test]
fn depth_gate_rejects_deep_low_layer_even_when_covered_by_shallow_high() {
    let deep = serde_json::json!({
        "root": (0..=129usize).rev().fold(serde_json::json!(0), |acc, _| {
            serde_json::json!({ "child": acc })
        })
    });
    let err: ConfigError = ConfigFile::<serde_json::Value>::new()
        .layer(deep) // 低优先级深层（130 层 > 默认 128）
        .layer(serde_json::json!({ "root": 1 })) // 高层浅值整体覆盖
        .load()
        .unwrap_err();
    match &err {
        ConfigError::Invalid { reason, .. } => {
            assert!(reason.contains("depth"), "{reason}");
        }
        other => panic!("期望 Invalid，得 {other:?}"),
    }
}

// ── max_file_bytes 只界读，不界 save（#330 验收 API 节）──

// `save` 是关联函数（无实例承载），序列化输出不受 `max_file_bytes` 影响：
// 同一 16 字节上限实例存不下的大文件，save 照常写、默认实例照常读、只有
// 上限实例的**读入**被拒（typed TooLarge，含 limit 与 observed）。
#[test]
fn save_output_not_bounded_by_max_file_bytes_read_side_still_is() {
    let g = guard("save-unbounded");
    let file = g.path().join("big.json");
    let big = App {
        host: "x".repeat(64),
        port: 8080,
    };

    ConfigFile::<App>::save(&big, &file).unwrap();
    assert_no_atomic_residue(g.path());

    // 默认实例读回正常（save 产物合法）。
    let loaded: App = ConfigFile::new().file_layer(&file).unwrap().load().unwrap();
    assert_eq!(loaded, big);

    // 16 字节上限实例读同一文件 → typed TooLarge（路径在上、limit/observed
    // 在 source），不解析、不部分接受。
    let err = ConfigFile::<App>::new()
        .max_file_bytes(16)
        .file_layer(&file)
        .unwrap_err();
    match &err {
        ConfigError::File { path, source } => {
            assert!(path.ends_with("big.json"), "{path:?}");
            assert_eq!(source.kind(), std::io::ErrorKind::InvalidData);
            let payload = source
                .get_ref()
                .and_then(|e| e.downcast_ref::<skeleton_infra::config::ConfigFileTooLarge>())
                .expect("source 须为 ConfigFileTooLarge");
            assert_eq!(payload.limit, 16);
            assert!(payload.observed > 16, "observed={}", payload.observed);
        }
        other => panic!("期望 File(TooLarge)，得 {other:?}"),
    }
}

// ── 并发 save：两个独立完整原子替换，最后赢，无 CAS/lost-update 检测 ──

// 两线程交错保存 A/B 各 16 次：每次 save 都成功（rename 原子线性化，无半写
// 失败），最终文件必是 A 或 B 的**完整**序列化（不混合、不损坏）——读回值
// ∈ {A, B} 且零 atomic 残留。这是 last-writer-wins 的可观测面，不构成事务。
#[test]
fn concurrent_saves_are_atomic_whole_replacements_last_writer_wins() {
    let g = guard("concurrent-save");
    let file = g.path().join("raced.json");
    let a = app("writer-a", 1111);
    let b = app("writer-b", 2222);

    let path_a = file.clone();
    let t1 = thread::spawn(move || {
        for _ in 0..16 {
            ConfigFile::<App>::save(&a, &path_a).unwrap();
        }
        a
    });
    let path_b = file.clone();
    let t2 = thread::spawn(move || {
        for _ in 0..16 {
            ConfigFile::<App>::save(&b, &path_b).unwrap();
        }
        b
    });
    let (va, vb) = (t1.join().unwrap(), t2.join().unwrap());

    let loaded: App = ConfigFile::new().file_layer(&file).unwrap().load().unwrap();
    assert!(
        loaded == va || loaded == vb,
        "最终文件必须是某一写者的完整内容，不得混合/损坏: {loaded:?}"
    );
    assert_ne!(va, vb);
    assert_no_atomic_residue(g.path());
}

// ── Unix symlink 目标：rename 替换链接条目本身，不穿链接改写 referent ──

// 目标路径是符号链接时，同目录临时件 rename 到该路径替换的是**链接条目**
// （路径 entry），原 referent 文件原样保留；替换后该路径是普通文件。仅
// Unix 收口（Windows symlink 语义不在本测试声明面）。
#[cfg(unix)]
#[test]
fn save_replaces_symlink_destination_entry_not_referent() {
    let g = guard("symlink-dest");
    let referent = g.path().join("referent.json");
    fs::write(&referent, br#"{"host":"old","port":1}"#).unwrap();
    let link = g.path().join("app.json");
    std::os::unix::fs::symlink(&referent, &link).unwrap();

    ConfigFile::<App>::save(&app("new", 9090), &link).unwrap();

    assert_eq!(
        fs::read(&referent).unwrap(),
        br#"{"host":"old","port":1}"#,
        "rename 不得穿链接改写 referent"
    );
    let md = fs::symlink_metadata(&link).unwrap();
    assert!(
        md.file_type().is_file(),
        "symlink 条目应被替换为普通文件（entry 级替换）"
    );
    let loaded: App = ConfigFile::new().file_layer(&link).unwrap().load().unwrap();
    assert_eq!(loaded, app("new", 9090));
    assert_no_atomic_residue(g.path());
}

// ── TOML 类型化 Datetime 全保真往返（config-toml 面）──

#[cfg(feature = "config-toml")]
mod toml_typed {
    use super::*;
    use toml::value::Datetime;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Sched {
        at: Datetime,
        name: String,
    }

    // `load_toml`/`save_toml` 走 TOML 类型化 serde path：Datetime 原生类型
    // 保真（与 `file_layer_toml` 的显式拒绝互为对偶——统一值面无表示，类型
    // 化面全保真）。
    #[test]
    fn load_toml_save_toml_preserve_typed_datetime() {
        let g = guard("toml-dt-typed");
        let file = g.path().join("sched.toml");
        let cfg = Sched {
            at: "1979-05-27T07:32:00Z".parse().unwrap(),
            name: "launch".to_string(),
        };

        save_toml(&cfg, &file).unwrap();
        let loaded: Sched = load_toml(&file).unwrap();
        assert_eq!(loaded, cfg, "Datetime 类型化往返须全保真");
        assert_no_atomic_residue(g.path());
    }
}
