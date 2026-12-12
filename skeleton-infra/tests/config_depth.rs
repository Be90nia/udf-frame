#![cfg(feature = "config-json")]
//! #252 D-252-1：分层嵌套深度治理——程序化/文件（JSON/TOML）三面同闸。
//!
//! 复现背景（2026-12-12 实弹）：程序化 50k 深层在闸缺位时 merge_over/
//! from_value 递归栈溢出（STATUS_STACK_OVERFLOW，进程 abort，非可恢复）；
//! 文件面解析器闸本就可恢复（JSON 129 层=Parse、TOML 200 层=Parse）。
//! 修复后：load() 折叠前逐层**迭代式**深度校验（显式栈零递归），超限报
//! 可恢复 `ConfigError::Invalid`。深度口径=最长路径容器层数（标量=0），
//! 默认 128 与 serde_json 解析层同量级且不更紧（解析层实测放行 ≤127 层、
//! 128 层报 recursion limit exceeded）⇒ 文件面无假拒绝。
//!
//! 临时目录守卫=fsx [`temp_dir_in`]（tests/config.rs 同款）。

mod config_depth {
    use std::fs;
    use std::path::{Path, PathBuf};

    use serde_json::json;
    use skeleton::config::ConfigError;
    use skeleton_infra::config::{ConfigFile, DEFAULT_MAX_LAYER_DEPTH};
    use std_ext::fsx::{TempDir, temp_dir_in};

    /// 迭代构造 `containers` 层容器嵌套的值（`{"n": {"n": … null}}` 形）。
    fn deep_json(containers: usize) -> serde_json::Value {
        let mut v = serde_json::Value::Null;
        for _ in 0..containers {
            v = json!({ "n": v });
        }
        v
    }

    struct Guard(TempDir);

    fn guard(tag: &str) -> Guard {
        Guard(
            temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("config-depth-{tag}-"))
                .expect("temp root under CARGO_TARGET_TMPDIR"),
        )
    }

    impl Guard {
        fn path(&self) -> &Path {
            self.0.path()
        }
    }

    fn json_text(containers: usize) -> String {
        "[".repeat(containers) + "1" + &"]".repeat(containers)
    }

    /// Invalid 的形状断言：reason 必须点名层序号、观测深度与上限。
    fn expect_depth_invalid(err: ConfigError) {
        match &err {
            ConfigError::Invalid { key, reason } => {
                assert_eq!(key, "(config)");
                assert!(reason.contains("nesting depth"), "{reason}");
                assert!(reason.contains("max_layer_depth"), "{reason}");
            }
            other => panic!("期望 Invalid（深度闸），得 {other:?}"),
        }
        assert!(err.to_string().contains("(config)"), "{err}");
    }

    // ── 程序化面（D-252-1 的主闸）──

    #[test]
    fn deep_programmatic_layer_at_default_limit_loads() {
        let v: serde_json::Value = ConfigFile::<serde_json::Value>::new()
            .layer(deep_json(DEFAULT_MAX_LAYER_DEPTH))
            .load()
            .expect("恰等于默认上限必须放行（与 serde_json 解析层同刻度无假拒绝）");
        assert_eq!(v, deep_json(DEFAULT_MAX_LAYER_DEPTH));
    }

    #[test]
    fn deep_programmatic_layer_one_over_is_recoverable_invalid() {
        // 修复前：此输入在 merge_over/from_value 处 STATUS_STACK_OVERFLOW
        // （#252 复现实锤，进程 abort）；修复后=可恢复 Err。50k 深的完整
        // 复现不进测试套（会拖慢/依赖栈尺寸），129 层已足以证明闸在工作。
        let err: ConfigError = ConfigFile::<serde_json::Value>::new()
            .layer(deep_json(DEFAULT_MAX_LAYER_DEPTH + 1))
            .load()
            .unwrap_err();
        expect_depth_invalid(err);
    }

    #[test]
    fn builder_override_gates_each_layer_with_index() {
        let err: ConfigError = ConfigFile::<serde_json::Value>::new()
            .max_layer_depth(4)
            .layer(deep_json(4)) // 层 0：恰等于上限，过闸
            .layer(json!({ "shallow": 1 }))
            .layer(deep_json(5)) // 层 2：超限，reason 点名层序号
            .load()
            .unwrap_err();
        match &err {
            ConfigError::Invalid { reason, .. } => {
                assert!(reason.contains("layer 2"), "层序号入 reason: {reason}");
            }
            other => panic!("期望 Invalid，得 {other:?}"),
        }
        expect_depth_invalid(err);
    }

    #[test]
    fn scalar_root_passes_even_zero_limit_and_container_does_not() {
        // 深度口径=容器层数：标量=0，limit 0 只拒容器。
        let ok: serde_json::Value = ConfigFile::<serde_json::Value>::new()
            .max_layer_depth(0)
            .layer(json!(5))
            .load()
            .expect("标量根深度 0");
        assert_eq!(ok, json!(5));

        let err: ConfigError = ConfigFile::<serde_json::Value>::new()
            .max_layer_depth(0)
            .layer(json!({ "a": 1 }))
            .load()
            .unwrap_err();
        expect_depth_invalid(err);
    }

    #[test]
    fn empty_container_counts_one_level() {
        let err: ConfigError = ConfigFile::<serde_json::Value>::new()
            .max_layer_depth(0)
            .layer(json!({}))
            .load()
            .unwrap_err();
        expect_depth_invalid(err);
    }

    // ── 文件面（JSON）：解析器闸 + 实例闸两级 ──

    #[test]
    fn file_json_face_at_parser_max_loads_without_false_reject() {
        let g = guard("json-parity");
        let file = g.path().join("deep127.json");
        // serde_json 解析层实测放行 ≤127 层容器（128 层即 recursion limit
        // exceeded）：解析器放行的最深文件值必须也在默认深度闸内放行。
        fs::write(&file, json_text(DEFAULT_MAX_LAYER_DEPTH - 1)).unwrap();
        let cfg: serde_json::Value = ConfigFile::<serde_json::Value>::new()
            .file_layer(&file)
            .unwrap()
            .load()
            .expect("解析层放行的最深文件值必须过默认闸（两面一致性无假拒绝）");
        assert_eq!(
            cfg,
            json_text(DEFAULT_MAX_LAYER_DEPTH - 1)
                .parse::<serde_json::Value>()
                .unwrap()
        );
    }

    #[test]
    fn file_json_face_beyond_parser_limit_is_recoverable_parse() {
        let g = guard("json-parser-gate");
        let file = g.path().join("deep128.json");
        fs::write(&file, json_text(DEFAULT_MAX_LAYER_DEPTH)).unwrap();
        // serde_json 解析层闸先于深度闸生效：可恢复 Parse，绝非 abort。
        let err: ConfigError = ConfigFile::<serde_json::Value>::new()
            .file_layer(&file)
            .unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }), "{err:?}");
    }

    #[test]
    fn file_json_face_instance_gate_bites_below_parser_limit() {
        let g = guard("json-instance-gate");
        let file = g.path().join("deep100.json");
        fs::write(&file, json_text(100)).unwrap();
        // 100 层过 serde_json 解析闸，但实例闸 64 更紧：load 处可恢复 Invalid。
        let err: ConfigError = ConfigFile::<serde_json::Value>::new()
            .max_layer_depth(64)
            .file_layer(&file)
            .unwrap()
            .load()
            .unwrap_err();
        expect_depth_invalid(err);
    }

    // ── 文件面（TOML，config-toml）：解析器闸（toml_edit 80）+ 实例闸 ──

    #[cfg(feature = "config-toml")]
    mod toml_face {
        use super::*;

        #[test]
        fn toml_face_beyond_parser_limit_is_recoverable_parse() {
            let g = guard("toml-parser-gate");
            let file = g.path().join("deep200.toml");
            fs::write(
                &file,
                format!("a = {}1{}", "[".repeat(200), "]".repeat(200)),
            )
            .unwrap();
            // toml_edit RecursionGuard（80 层）先于深度闸：可恢复 Parse。
            let err: ConfigError = ConfigFile::<serde_json::Value>::new()
                .file_layer_toml(&file)
                .unwrap_err();
            assert!(matches!(err, ConfigError::Parse { .. }), "{err:?}");
        }

        #[test]
        fn toml_face_instance_gate_bites_below_parser_limit() {
            let g = guard("toml-instance-gate");
            let file = g.path().join("deep60.toml");
            fs::write(&file, format!("a = {}1{}", "[".repeat(60), "]".repeat(60))).unwrap();
            let err: ConfigError = ConfigFile::<serde_json::Value>::new()
                .max_layer_depth(10)
                .file_layer_toml(&file)
                .unwrap()
                .load()
                .unwrap_err();
            expect_depth_invalid(err);
        }
    }

    // ── 折叠面：闸后有界递归的真实证据（两界内层折叠成功）──

    #[test]
    fn two_bounded_layers_still_fold_normally() {
        let v: serde_json::Value = ConfigFile::<serde_json::Value>::new()
            .layer(deep_json(8))
            .layer(json!({ "n": { "tail": true } }))
            .load()
            .unwrap();
        // 递归合并语义：高层新键插入在 over 层里它所在的层级（v.n.tail），
        // 低层深链（v.n.n…）原样保留。
        assert_eq!(v["n"]["tail"], json!(true), "高层新键按递归合并语义插入");
        let mut cursor = &v;
        for _ in 0..8 {
            cursor = cursor.get("n").expect("低层深链不被折叠截断");
        }
        assert_eq!(*cursor, json!(null), "8 层链尾=deep_json 的 Null 底");
    }

    /// 深度闸的判别力守卫（防空断言）：闸常数被调大时本用例红——
    /// `load` 必须真的在折叠前拒绝超深层，而不是放行后侥幸不炸。
    #[test]
    fn depth_gate_rejects_before_folding_even_with_deep_higher_layer() {
        // 层 0 浅、层 1 深：若闸放行深层，折叠顺序浅→深会在 merge_over
        // 递归处溢出（修复前的行为）。修复后=Invalid。
        let err: ConfigError = ConfigFile::<serde_json::Value>::new()
            .layer(json!({ "shallow": 1 }))
            .layer(deep_json(DEFAULT_MAX_LAYER_DEPTH + 1))
            .load()
            .unwrap_err();
        expect_depth_invalid(err);
    }

    /// PathBuf/TempDir 未用告警豁免（toml_face 子模块条件编译下 Guard 仍被用）。
    #[allow(dead_code)]
    fn _unused(_: &PathBuf) {}
}
