//! 依赖树快照门（issue#253 / D-253-2）：三 crate 默认依赖树零三方证明。
//!
//! README 承诺（根 README.md crate 表）：skeleton 零依赖；std-ext 默认树仅
//! skeleton；skeleton-infra 默认树仅 skeleton+std-ext——全部 workspace 路径
//! 依赖。本文件把承诺固化为门：`cargo tree -e normal` 逐节点白名单断言，
//! 任何三方 crate 进默认树即红（fail-closed：tree 失败也红）。
//!
//! 鉴别力守卫（反向控制）：开 optional feature（infra `tokio` / std-ext
//! `json`）后三方子树必须进树且被**同一探测器**抓到——否则上面的绿就是
//! 恒绿假闸。
//!
//! 形态说明：cargo tree 只做解析不编译（毫秒级），子进程自持显式
//! `-p`/`--features` 参数，与外层测试运行的 feature 面无关 ⇒ 在 CI 全部
//! feature 矩阵面上结果一致；仅读工作区，不写 target。

use std::path::Path;
use std::process::Command;

/// 默认树允许出现的唯一节点集合 = 三个 workspace 成员。
const WORKSPACE_CRATES: [&str; 3] = ["udf-skeleton", "udf-std-ext", "udf-skeleton-infra"];

fn cargo() -> Command {
    let mut cmd = Command::new(env!("CARGO"));
    cmd.current_dir(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .expect("workspace root"),
    );
    cmd
}

/// 运行 `cargo tree`，返回全部节点名（顺序保留）。
fn tree_package_names(package: &str, extra: &[&str]) -> Vec<String> {
    let output = cargo()
        // --color never：CI（CARGO_TERM_COLOR=always 等）会给树形线加 ANSI
        // 码，按行解析会拿到装饰字符而非包名（run 48945611173 实录）。
        .args(["tree", "-p", package, "-e", "normal", "--color", "never"])
        .env("CARGO_TERM_COLOR", "never")
        .args(extra)
        .output()
        .expect("spawn cargo tree");
    assert!(
        output.status.success(),
        "cargo tree -p {package} {extra:?} 失败（fail-closed）:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            // 剥树形前缀（├── └── │ 与空白），取「名 版本」首 token
            let stripped = line.trim_matches(|c: char| c.is_whitespace() || "├└─│".contains(c));
            let name = stripped.split_whitespace().next()?;
            (!name.is_empty()).then(|| name.to_string())
        })
        .collect()
}

/// 同一探测器：返回违反白名单的三方节点名（空 = 零三方）。
fn third_party(names: &[String]) -> Vec<&str> {
    names
        .iter()
        .map(String::as_str)
        .filter(|name| !WORKSPACE_CRATES.contains(name))
        .collect()
}

#[test]
fn default_dependency_trees_are_third_party_free() {
    for package in WORKSPACE_CRATES {
        let names = tree_package_names(package, &[]);
        let offenders = third_party(&names);
        assert!(
            offenders.is_empty(),
            "{package} 默认依赖树出现三方 crate {offenders:?}——README「默认树零三方」承诺被打破；\
             若为有意新增依赖，须走依赖评审并同步更新本白名单与 README 承诺行"
        );
    }
}

#[test]
fn reverse_control_infra_tokio_feature_pulls_third_party_detected() {
    let names = tree_package_names("udf-skeleton-infra", &["--features", "tokio"]);
    let offenders = third_party(&names);
    assert!(
        !offenders.is_empty(),
        "反向控制失败：--features tokio 的树里探测器没抓到任何三方节点 ⇒ 白名单断言恒绿不鉴别"
    );
    assert!(
        offenders.iter().any(|name| name.starts_with("tokio")),
        "--features tokio 树中应出现 tokio 本体，实得 {offenders:?}"
    );
}

#[test]
fn reverse_control_std_ext_json_feature_pulls_third_party_detected() {
    let names = tree_package_names("udf-std-ext", &["--features", "json"]);
    let offenders = third_party(&names);
    assert!(
        !offenders.is_empty(),
        "反向控制失败：--features json 的树里探测器没抓到任何三方节点 ⇒ 白名单断言恒绿不鉴别"
    );
    assert!(
        offenders.contains(&"serde_json"),
        "--features json 树中应出现 serde_json，实得 {offenders:?}"
    );
}
