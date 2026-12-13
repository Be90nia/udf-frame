//! G12 日志路径契约专项面（GH #267 批次 A）：`skeleton::logpath::LogPathResolver`
//! 的独立证据文件。
//!
//! 审计（docs/audit/seven-dim-gap-index.md §G12 Test）：契约 crate 此前直测仅
//! 2（src 内联）+doctest，消费面在 infra（`log_path_validation.rs` 等两文件）。
//! 本文件把端口自身的 **verbatim 契约**钉在 hostile 路径输入上：实现方返回
//! 什么，端口边界就是什么——无规范化、无绝对化、无存在性检查（那些是实现方
//! G40 面的职责）；同时钉 dyn 注入形的跨线程装配面（Send+Sync）。
//!
//! 判别力：若实现替身做任何形状变换（canonicalize/去尾分隔符/lossy 替换），
//! 字节级 `as_os_str` 比较必红（`Path` 的 `PartialEq` 按组件归一，钉「逐字」
//! 必须用字节比较）。红→绿证据见本票回执（替身变异：加 components 归一 → 红
//! → 还原 → 绿；src 禁碰，源级变异矩阵归共因①票）。
//!
//! 平台面：Windows 非法字符/未配对代理项/verbatim UNC 为本机实弹；unix 非
//! UTF-8 字节臂镜像 config.rs 的 cfg 对（CI 三平台验证，本机 Windows 不跑）。

use skeleton::logpath::LogPathResolver;
use std::path::PathBuf;

/// 测试替身：逐字回传构造期路径（契约演示形，同 src 内联 FixedRoot）。
struct VerbatimRoot(PathBuf);

impl LogPathResolver for VerbatimRoot {
    fn log_root(&self) -> PathBuf {
        self.0.clone()
    }
}

/// 字节级 verbatim 断言：经 `&dyn` 端口调用，`OsStr` 字节必须原样回来。
fn assert_verbatim_through_dyn(root: PathBuf) {
    let r = VerbatimRoot(root.clone());
    let dyn_r: &dyn LogPathResolver = &r;
    let got = dyn_r.log_root();
    assert_eq!(
        got.as_os_str(),
        root.as_os_str(),
        "端口边界破坏 verbatim：输入 {root:?} → 输出 {got:?}"
    );
}

/// hostile 输入全表：空路径/相对路径/curdir-parent 组件/尾分隔符/Windows
/// 非法字符/内嵌 NUL/非 ASCII/超 MAX_PATH 长路径——端口面一律透传，校验
/// 归实现方（DefaultPathResolver 构造期 Err，禁静默落 cwd）。
#[test]
fn hostile_paths_pass_through_verbatim_through_dyn_port() {
    assert_verbatim_through_dyn(PathBuf::new());
    assert_verbatim_through_dyn(PathBuf::from("relative/logs"));
    assert_verbatim_through_dyn(PathBuf::from("./x/../y"));
    assert_verbatim_through_dyn(PathBuf::from("Z:/logs/"));
    assert_verbatim_through_dyn(PathBuf::from(r#"a<b>:c"d|e?f*g"#));
    assert_verbatim_through_dyn(PathBuf::from("in\0terior"));
    assert_verbatim_through_dyn(PathBuf::from("日志/目录Ω→🦀"));
    let mut long = String::new();
    for _ in 0..30 {
        long.push_str("segment0123456789/");
    }
    assert!(long.len() > 260, "梯度须越过 MAX_PATH 界");
    assert_verbatim_through_dyn(PathBuf::from(long));
}

/// Windows 实弹：未配对代理项（非 Unicode 标量值，禁 lossy U+FFFD）与
/// verbatim UNC 前缀（`\\?\` 物理路径语义）逐字透传。
#[cfg(windows)]
#[test]
fn windows_only_faces_pass_through_verbatim() {
    use std::os::windows::ffi::OsStringExt;

    let raw = std::ffi::OsString::from_wide(&[0xD800, 0x006C, 0x006F, 0x0067]);
    assert_verbatim_through_dyn(PathBuf::from(raw));

    assert_verbatim_through_dyn(PathBuf::from(r"\\?\C:\very\long\log\root"));
}

/// unix 非 UTF-8 字节保真（CI 三平台验证面，本机 Windows 不编译不跑）。
#[cfg(unix)]
#[test]
fn unix_non_utf8_bytes_pass_through_verbatim() {
    use std::os::unix::ffi::OsStringExt;

    let raw = std::ffi::OsString::from_vec(vec![0xFF, b'l', b'o', b'g']);
    assert_verbatim_through_dyn(PathBuf::from(raw));
}

/// dyn 形跨线程装配面：`Arc<dyn LogPathResolver>`（Send+Sync）在另一线程取根，
/// 字节仍逐字（Clock/EnvSource 同构先例）。
#[test]
fn dyn_resolver_is_shareable_across_threads() {
    fn assert_send_sync<T: Send + Sync + ?Sized>() {}
    assert_send_sync::<dyn LogPathResolver>();

    let root = PathBuf::from("threaded/logs");
    let shared: std::sync::Arc<dyn LogPathResolver> =
        std::sync::Arc::new(VerbatimRoot(root.clone()));
    let handle = std::thread::spawn(move || shared.log_root());
    let got = handle.join().expect("子线程不得 panic");
    assert_eq!(got.as_os_str(), root.as_os_str());
}
