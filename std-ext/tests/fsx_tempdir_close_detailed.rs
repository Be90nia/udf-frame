//! gh-297 G21-D2：`TempDir::close` 失败路径可恢复。
//!
//! 契约：`close_detailed` 失败返回完整 [`std_ext::fsx::RmError`]（`path`=临时
//! 目录根 + 原始 `io::Error` source），残留树可定位、人工恢复（修复失败原因后
//! 对 `err.path` 重跑 `rm_all`）；句柄被消费——失败后不会由 Drop 自动二次清理。
//! 旧 `close()` 保持兼容（`io::Result`，不携带 path），调用方需**预先保存**
//! `path()` 才能定位残留——预存 path 的人工恢复面在本文件钉死。

use std::fs;
use std_ext::fsx::{TempDir, rm_all, temp_dir_in};

fn guard(tag: &str) -> TempDir {
    temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("closed-{tag}-")).expect("guard root")
}

#[test]
fn close_detailed_success_removes_tree() {
    let g = guard("ok");
    fs::create_dir(g.path().join("sub")).unwrap();
    fs::write(g.path().join("sub/f"), b"f").unwrap();
    let p = g.path().to_owned();
    g.close_detailed().expect("clean tree closes fine");
    assert!(!p.exists(), "close_detailed 成功=树已删净");
}

/// 部分清理失败（Unix：内部目录 0500 致删除 PermissionDenied）：错误携带
/// 真实 path + 原始 kind，剩余树可定位；调用方修复后对 `err.path` 人工收尾。
#[cfg(unix)]
#[test]
fn close_detailed_partial_failure_returns_path_and_remaining_tree() {
    use std::os::unix::fs::PermissionsExt;
    let g = guard("partialu");
    let inner = g.path().join("inner");
    fs::create_dir(&inner).unwrap();
    fs::write(inner.join("f"), b"f").unwrap();
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o500)).unwrap();
    let root = g.path().to_owned();

    let err = g
        .close_detailed()
        .expect_err("partial cleanup failure must surface");
    assert_eq!(err.path, root, "RmError.path 定位临时目录根（不丢 path）");
    assert_eq!(
        err.err.kind(),
        std::io::ErrorKind::PermissionDenied,
        "原始 io::Error source 透传: {err}"
    );
    assert!(inner.is_dir(), "残留树必须可定位: {:?}", inner);
    assert!(inner.join("f").exists(), "剩余树状态可查");
    // 恢复面：句柄已被 close 消费，无人自动二次清理——调用方修复原因后对
    // err.path 重跑 rm_all（本行即文档承诺的人工恢复路径）
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o700)).unwrap();
    rm_all(&err.path).expect("manual recovery via err.path");
    assert!(!root.exists());
}

/// Windows 同面：内部文件被排他句柄（share_mode=0）占住 ⇒ 删除失败显式
/// 上浮，path+残留树可定位；释放句柄后人工恢复成功。
#[cfg(windows)]
#[test]
fn close_detailed_partial_failure_returns_path_and_remaining_tree() {
    use std::os::windows::fs::OpenOptionsExt;
    let g = guard("partialw");
    let inner = g.path().join("inner");
    fs::create_dir(&inner).unwrap();
    fs::write(inner.join("held"), b"h").unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(inner.join("held"))
        .expect("exclusive handle fixture");
    let root = g.path().to_owned();

    let err = g
        .close_detailed()
        .expect_err("partial cleanup failure must surface");
    assert_eq!(err.path, root, "RmError.path 定位临时目录根（不丢 path）");
    assert!(root.exists(), "残留树保留（恢复归调用方）");
    assert!(inner.join("held").exists(), "剩余树状态可查");
    drop(held);
    rm_all(&err.path).expect("manual recovery via err.path");
    assert!(!root.exists());
}

/// 旧 close 兼容语义（Unix 权威闸）：失败映射为 io::Error（kind 保留、path
/// 丢失）——调用方必须**预存** path() 才能定位；失败后树保留（无自动二次
/// 清理）。
#[cfg(unix)]
#[test]
fn close_failure_maps_to_io_error_and_needs_presaved_path() {
    use std::os::unix::fs::PermissionsExt;
    let g = guard("legacyu");
    let inner = g.path().join("inner");
    fs::create_dir(&inner).unwrap();
    fs::write(inner.join("f"), b"f").unwrap();
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o500)).unwrap();
    let root = g.path().to_owned(); // 预存 path：close 失败后的唯一定位手段

    let err = g.close().expect_err("close 仍是错误上报口（禁吞）");
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied, "{err}");
    assert!(
        root.exists(),
        "失败后树保留：close 消费句柄，无自动二次清理"
    );
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o700)).unwrap();
    rm_all(&root).expect("manual recovery via presaved path");
}

#[cfg(windows)]
#[test]
fn close_failure_maps_to_io_error_and_needs_presaved_path() {
    use std::os::windows::fs::OpenOptionsExt;
    let g = guard("legacyw");
    let inner = g.path().join("inner");
    fs::create_dir(&inner).unwrap();
    fs::write(inner.join("held"), b"h").unwrap();
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(inner.join("held"))
        .expect("exclusive handle fixture");
    let root = g.path().to_owned(); // 预存 path：close 失败后的唯一定位手段

    assert!(g.close().is_err(), "close 仍是错误上报口（禁吞）");
    assert!(
        root.exists(),
        "失败后树保留：close 消费句柄，无自动二次清理"
    );
    drop(held);
    rm_all(&root).expect("manual recovery via presaved path");
}
