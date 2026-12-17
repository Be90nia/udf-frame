//! gh-297 G21-D1：`copy_tree` Preserve = **保 raw link text**，非 resolved
//! target 恒等。
//!
//! 契约（DAR G21-D1 裁决）：`Preserve` 的承诺面是 `read_link` 原文在目标树同
//! 相对位置重建；树内相对链接在拓扑对应时自然解析到目标树自己的对应件；外部
//! 相对/绝对链接按目标落点重新解析，**可能指向不同对象**（不虚构 resolved
//! identity）。矩阵：内部相对/外部相对/绝对/悬空/dir/file，Unix/Windows
//! 分别申报——
//!
//! - **Unix（CI 权威闸，原生建链零特权）**：全矩阵通过（`..`-相对含内）。
//! - **Windows（需开发者模式/管理员，无特权打印 SKIP 证据跳过）**：绝对/
//!   同目录相对/悬空显式失败各面照常；**含 `..` 的相对 raw text 例外申报**：
//!   Win32 拒绝解析该形态的链接目标（`ERROR_INVALID_NAME` ⇒ `InvalidFilename`），
//!   目标类型不可解析 ⇒ 与悬空同面的显式 `CopyError::Partial`（实证：
//!   创建/read_link 均成功、仅穿透解析恒败——Preserve 不改写目标，如实报错）。

use std::fs;
use std::path::Path;
#[cfg(windows)]
use std_ext::fsx::CopyError;
use std_ext::fsx::{SymlinkPolicy, TempDir, copy_tree, temp_dir_in};

fn guard(tag: &str) -> TempDir {
    temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("preserve-{tag}-")).expect("guard root")
}

fn write_file(path: impl AsRef<Path>, contents: &[u8]) {
    fs::write(path, contents).unwrap();
}

/// 建文件符号链接，返回是否成功（Windows 无特权环境打印证据后跳过）。
fn try_file_link(link: impl AsRef<Path>, target: impl AsRef<Path>) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target.as_ref(), link.as_ref()).is_ok()
    }
    #[cfg(windows)]
    {
        let ok = std::os::windows::fs::symlink_file(target.as_ref(), link.as_ref()).is_ok();
        if !ok {
            eprintln!("SKIP（无 symlink 特权）: file link {:?}", link.as_ref());
        }
        ok
    }
}

/// 建目录符号链接（同上）。
fn try_dir_link(link: impl AsRef<Path>, target: impl AsRef<Path>) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target.as_ref(), link.as_ref()).is_ok()
    }
    #[cfg(windows)]
    {
        let ok = std::os::windows::fs::symlink_dir(target.as_ref(), link.as_ref()).is_ok();
        if !ok {
            eprintln!("SKIP（无 symlink 特权）: dir link {:?}", link.as_ref());
        }
        ok
    }
}

/// 内部相对链接（file，含 `..`）：raw text 恒等；解析落在目标树自己的对应件
/// 上（拓扑对应 ⇒ resolved 语义自然保持）。Unix 权威闸；Windows 面见下方
/// `..`-相对显式失败申报臂。
#[cfg(unix)]
#[test]
fn preserve_internal_relative_link_keeps_raw_text_and_resolves_inside_dst() {
    let g = guard("intrel");
    let src = g.path().join("src");
    fs::create_dir_all(src.join("sub")).unwrap();
    write_file(src.join("a.txt"), b"top");
    std::os::unix::fs::symlink("../a.txt", src.join("sub").join("link")).unwrap();
    let dst = g.path().join("dst");
    let report = copy_tree(&src, &dst, SymlinkPolicy::Preserve).unwrap();
    assert_eq!(report.symlinks, 1);
    // 承诺面：raw link text 重建
    assert_eq!(
        fs::read_link(dst.join("sub").join("link")).unwrap(),
        fs::read_link(src.join("sub").join("link")).unwrap(),
        "raw link text 必须逐字节保留"
    );
    // 解析面：目标树自己的 a.txt（不是源树那份）
    assert_eq!(fs::read(dst.join("sub").join("link")).unwrap(), b"top");
    assert_eq!(fs::read(dst.join("a.txt")).unwrap(), b"top");
    assert_eq!(fs::read(src.join("sub").join("link")).unwrap(), b"top");
}

/// 外部相对链接：raw text 保留；**resolved target 不承诺恒等**——同一 raw
/// text 在目标落点解析到不同对象（文档语义的反证面：Preserve 不重写目标）。
/// Unix 权威闸（Windows 的 `..`-相对面=显式失败申报，见下）。
#[cfg(unix)]
#[test]
fn preserve_external_relative_link_keeps_raw_text_not_resolved_identity() {
    let g = guard("extrel");
    // src 外部对象：src/../outside.txt（link 的 `../outside.txt` 在源侧解析到这里）
    write_file(g.path().join("outside.txt"), b"SOURCE-SIDE");
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    std::os::unix::fs::symlink("../outside.txt", src.join("link")).unwrap();
    // 落到更深一层：dst/nested/link 的 `../outside.txt` 解析到 dst/outside.txt
    // ——同一 raw text，不同对象（这正是「不保证 resolved identity」的语义）
    let dst = g.path().join("dst");
    fs::create_dir(&dst).unwrap();
    let report = copy_tree(&src, dst.join("nested"), SymlinkPolicy::Preserve).unwrap();
    assert_eq!(report.symlinks, 1);
    assert_eq!(
        fs::read_link(dst.join("nested").join("link")).unwrap(),
        fs::read_link(src.join("link")).unwrap(),
        "raw link text 保留"
    );
    write_file(dst.join("outside.txt"), b"DST-SIDE");
    assert_eq!(
        fs::read(dst.join("nested").join("link")).unwrap(),
        b"DST-SIDE",
        "目标侧解析到 dst 自己的外部对象（非源侧那份）"
    );
    assert_eq!(
        fs::read(g.path().join("outside.txt")).unwrap(),
        b"SOURCE-SIDE",
        "源侧对象不被触碰"
    );
}

/// Windows `..`-相对 raw text（内部/外部相对共有面）：Win32 不解析含 `..`
/// 的链接目标（`ERROR_INVALID_NAME` ⇒ `InvalidFilename`），copy_link 解析
/// 目标类型失败 ⇒ 与悬空同面的显式 `Partial`（零中间态申报，不静默改写、
/// 不伪造复制）。
#[cfg(windows)]
#[test]
fn preserve_dots_relative_link_is_explicit_error_on_windows() {
    let g = guard("dots");
    let src = g.path().join("src");
    fs::create_dir_all(src.join("sub")).unwrap();
    write_file(src.join("a.txt"), b"top");
    if !try_file_link(src.join("sub").join("link"), "../a.txt") {
        return;
    }
    let dst = g.path().join("dst");
    match copy_tree(&src, &dst, SymlinkPolicy::Preserve) {
        Err(CopyError::Partial { report, path, err }) => {
            assert_eq!(report.symlinks, 0, "链接未复制（Windows 类型解析面失败）");
            assert!(path.ends_with("link"), "定位到链接条目: {path:?}");
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidFilename, "{err}");
        }
        other => panic!("expected Partial, got {other:?}"),
    }
}

/// 绝对链接：raw text（绝对路径）保留；绝对目标不受落点迁移影响，解析对象
/// 恒一——与外部相对对照：解析差异由「相对解析」引入，Preserve 不修复也不
/// 破坏它。
#[test]
fn preserve_absolute_link_keeps_raw_text_and_resolves_same_object() {
    let g = guard("abslink");
    let outside = g.path().join("outside-abs.txt");
    write_file(&outside, b"ABS");
    let abs = fs::canonicalize(&outside).unwrap();
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    if !try_file_link(src.join("link"), &abs) {
        return;
    }
    let dst = g.path().join("dst-deeper");
    fs::create_dir(&dst).unwrap();
    let report = copy_tree(&src, dst.join("nested"), SymlinkPolicy::Preserve).unwrap();
    assert_eq!(report.symlinks, 1);
    assert_eq!(
        fs::read_link(dst.join("nested").join("link")).unwrap(),
        fs::read_link(src.join("link")).unwrap(),
        "raw（绝对）target 保留"
    );
    assert_eq!(fs::read(dst.join("nested").join("link")).unwrap(), b"ABS");
}

/// dir 链接（内部相对）：raw 保留 + 目标树侧仍是目录链接（可穿透列目录）。
#[test]
fn preserve_dir_link_keeps_raw_text_and_still_a_dir_link() {
    let g = guard("dirlink");
    let src = g.path().join("src");
    fs::create_dir_all(src.join("real")).unwrap();
    write_file(src.join("real/inside.txt"), b"in");
    if !try_dir_link(src.join("link"), "real") {
        return;
    }
    let dst = g.path().join("dst");
    let report = copy_tree(&src, &dst, SymlinkPolicy::Preserve).unwrap();
    assert_eq!(report.symlinks, 1);
    assert_eq!(
        fs::read_link(dst.join("link")).unwrap(),
        fs::read_link(src.join("link")).unwrap(),
        "raw（dir）target 保留"
    );
    assert!(dst.join("link").is_dir(), "目标树侧仍是目录链接");
    assert_eq!(
        fs::read(dst.join("link").join("inside.txt")).unwrap(),
        b"in"
    );
}

/// file 链接（同目录相对，最常见形态）：raw 保留，内容经链接可读（两平台
/// 同表——同目录相对不含 `..`，Windows 解析面不受影响）。
#[test]
fn preserve_file_link_keeps_raw_text_and_content_readable() {
    let g = guard("filelink");
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    write_file(src.join("a.txt"), b"data");
    if !try_file_link(src.join("link"), "a.txt") {
        return;
    }
    let dst = g.path().join("dst");
    let report = copy_tree(&src, &dst, SymlinkPolicy::Preserve).unwrap();
    assert_eq!(report.symlinks, 1);
    assert_eq!(
        fs::read_link(dst.join("link")).unwrap(),
        fs::read_link(src.join("link")).unwrap(),
        "raw（file）target 保留"
    );
    assert_eq!(fs::read(dst.join("link")).unwrap(), b"data");
}

/// 悬空链接（Unix 权威闸）：raw text 原样保留（Unix 无目标类型面）。
#[cfg(unix)]
#[test]
fn preserve_dangling_link_keeps_raw_text_on_unix() {
    let g = guard("dang");
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    std::os::unix::fs::symlink("no-such-target", src.join("dang")).unwrap();
    let dst = g.path().join("dst");
    let report = copy_tree(&src, &dst, SymlinkPolicy::Preserve).unwrap();
    assert_eq!(report.symlinks, 1);
    assert_eq!(
        fs::read_link(dst.join("dang")).unwrap(),
        Path::new("no-such-target"),
        "悬空 raw text 原样保留"
    );
    assert!(
        fs::symlink_metadata(dst.join("dang"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// Windows 悬空面（需 symlink 特权建夹具：先建后删目标）：解析不出目标类型
/// ⇒ 显式 `Partial`（平台差异申报面；不静默跳过、不伪造空复制）。
#[cfg(windows)]
#[test]
fn preserve_dangling_link_is_explicit_error_on_windows() {
    let g = guard("dangw");
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    write_file(src.join("gone.txt"), b"x");
    if !try_file_link(src.join("dang"), "gone.txt") {
        return;
    }
    fs::remove_file(src.join("gone.txt")).expect("manufacture dangling link");
    match copy_tree(&src, g.path().join("dst"), SymlinkPolicy::Preserve) {
        Err(CopyError::Partial { report, path, err }) => {
            assert_eq!(report.symlinks, 0, "链接未复制（Windows 解析目标类型失败）");
            assert!(path.ends_with("dang"), "定位到链接条目: {path:?}");
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound, "{err}");
        }
        other => panic!("expected Partial, got {other:?}"),
    }
}
