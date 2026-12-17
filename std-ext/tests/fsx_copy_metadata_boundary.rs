//! gh-297 G21-D4：`copy_tree` 元数据边界与部分失败残留前缀。
//!
//! 契约（DAR 裁决的元数据矩阵行为钉面）：文件=内容 + `fs::copy` 权限语义；
//! **目录只创建**（不复制源 mode——与同父裸 `create_dir` 对照目录同面）；
//! owner/ACL/timestamps/xattrs/hardlink identity 一律不保留；部分失败保留
//! 已处理前缀、不自动回滚，调用方负责 `rm_all(dst)` 收尾。

use std::fs;
use std::path::Path;
use std_ext::fsx::{CopyError, SymlinkPolicy, TempDir, copy_tree, rm_all, temp_dir_in};

fn guard(tag: &str) -> TempDir {
    temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("cpmeta-{tag}-")).expect("guard root")
}

fn write_file(path: impl AsRef<Path>, contents: &[u8]) {
    fs::write(path, contents).unwrap();
}

/// 目录只创建：dst 目录 mode 与「同父裸 create_dir 对照目录」一致（不随源
/// mode）。对照比较（而非绝对值断言）以对 umask 稳健。
#[cfg(unix)]
#[test]
fn copy_dir_mode_is_bare_create_not_source_mode() {
    use std::os::unix::fs::PermissionsExt;
    let g = guard("dirmode");
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    // 源目录取非 umask 默认位（0700）；若 umask 恰好也是 0700，对照断言仍
    // 成立（「与裸 create 同面」是契约本体，绝对差值不是）
    fs::set_permissions(&src, fs::Permissions::from_mode(0o700)).unwrap();
    write_file(src.join("f"), b"f");
    let dst = g.path().join("dst");
    copy_tree(&src, &dst, SymlinkPolicy::Preserve).unwrap();
    let control = g.path().join("control");
    fs::create_dir(&control).unwrap();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
    assert_eq!(
        mode(&dst),
        mode(&control),
        "目录 mode=裸 create_dir（umask 面），不复制源目录 mode"
    );
}

/// 部分失败（Unix 权威闸）：已处理前缀保留在 dst（不自动回滚），失败条目
/// 不在；调用方 `rm_all(dst)` 收尾即文档承诺面。
#[cfg(unix)]
#[test]
fn copy_partial_failure_keeps_processed_prefix_in_dst() {
    use std::os::unix::fs::PermissionsExt;
    let g = guard("prefixu");
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    write_file(src.join("a-ok.txt"), b"good");
    write_file(src.join("b-noperm.txt"), b"secret");
    fs::set_permissions(src.join("b-noperm.txt"), fs::Permissions::from_mode(0o000)).unwrap();
    let dst = g.path().join("dst");
    let err = copy_tree(&src, &dst, SymlinkPolicy::Preserve).unwrap_err();
    assert!(matches!(err, CopyError::Partial { .. }));
    assert_eq!(
        fs::read(dst.join("a-ok.txt")).unwrap(),
        b"good",
        "已处理前缀保留（无自动回滚）"
    );
    assert!(!dst.join("b-noperm.txt").exists(), "失败条目未产出");
    fs::set_permissions(src.join("b-noperm.txt"), fs::Permissions::from_mode(0o644)).unwrap();
    rm_all(&dst).expect("caller-side cleanup of partial tree");
}

/// Windows 同面：排他句柄（share_mode=0）致 sharing violation → Partial，
/// 前缀保留 + 调用方收尾。
#[cfg(windows)]
#[test]
fn copy_partial_failure_keeps_processed_prefix_in_dst() {
    use std::os::windows::fs::OpenOptionsExt;
    let g = guard("prefixw");
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    write_file(src.join("a-ok.txt"), b"good");
    write_file(src.join("b-locked.txt"), b"locked");
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(src.join("b-locked.txt"))
        .expect("exclusive handle fixture");
    let dst = g.path().join("dst");
    let err = copy_tree(&src, &dst, SymlinkPolicy::Preserve).unwrap_err();
    assert!(matches!(err, CopyError::Partial { .. }));
    assert_eq!(
        fs::read(dst.join("a-ok.txt")).unwrap(),
        b"good",
        "已处理前缀保留（无自动回滚）"
    );
    assert!(!dst.join("b-locked.txt").exists(), "失败条目未产出");
    drop(held);
    rm_all(&dst).expect("caller-side cleanup of partial tree");
}
