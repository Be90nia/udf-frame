//! G21 文件系统 Corr⑧ 故障注入扩展（GH #267 批次 G）：`atomic_write` 的
//! 真实 OS 边界故障（无代码 seam，纯外部条件注入）。
//!
//! 缺口（seven-dim-gap-index G21 Corr/Test ⑧）：磁盘满/权限突变中途态注入。
//! 本文件用**确定性真实故障**补三个中途态面（与 src 内联 seam 注入测试
//! 互补——那里注入的是 `fault::check` 假错误，这里注入真实 OS 拒绝）：
//!
//! 1. **父目录被文件占据**（跨平台）：临时件创建阶段失败 → 零产物、目标
//!    不得出现、既有父文件字节面完好（fail-visible + 零触碰）；
//! 2. **rename 阶段目标被独占句柄锁定**（Windows）：temp 已写入+sync 之后
//!    rename 被拒（sharing violation——生产现场「文件被另一进程占用」的
//!    经典形态）→ 旧目标字节面完好 + 零 atomic-* 残留 + 释放句柄后重试
//!    成功（恢复面）；
//! 3. **权限突变中途态**（unix 臂，CI 权威闸）：父目录 chmod 0555 → 临时件
//!    创建 PermissionDenied → 零产物（失败先于任何字节落盘）。
//!
//! 全部断言「中间态契约」：失败路径零触碰目标、自有临时件自清、错误显式
//! 上浮（原子写 armor 的三大承诺在真实故障下的兑现）。

use std::fs;
use std::path::Path;

use std_ext::fsx::{AtomicWritePolicy, TempDir, atomic_write_with, temp_dir_in};

/// 工作区内临时根（dogfood temp_dir_in；TempDir RAII 自清，守卫不再手动删）。
fn guard(tag: &str) -> TempDir {
    temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("fsxfault-{tag}-"))
        .expect("temp root under CARGO_TARGET_TMPDIR")
}

/// 断言目录里零 atomic-* 残留（自有临时件自清契约的可观测面）。
fn assert_no_atomic_residue(dir: &Path) {
    let residue: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("atomic-"))
        .collect();
    assert!(residue.is_empty(), "atomic-* 临时件必须自清: {residue:?}");
}

/// 故障①：父目录路径被普通文件占据 → 临时件创建失败，零产物零触碰。
#[test]
fn atomic_write_parent_occupied_by_file_fails_without_artifacts() {
    let g = guard("parent-file");
    let parent = g.path().join("not-a-dir");
    fs::write(&parent, b"i-am-a-file-not-a-dir").unwrap();
    let target = parent.join("app.json");

    let err = atomic_write_with(&target, b"payload", AtomicWritePolicy::Inherit)
        .expect_err("父目录是文件必须显式失败");
    assert!(!err.to_string().is_empty(), "{err}");
    assert!(!target.exists(), "目标不得被发布");
    assert_eq!(
        fs::read(&parent).unwrap(),
        b"i-am-a-file-not-a-dir",
        "既有父文件字节面零触碰"
    );
    assert_no_atomic_residue(g.path());
}

/// 故障②（Windows）：rename 阶段目标带只读属性（权限突变中途态——生产
/// 现场「文件被置只读」的经典形态）。
///
/// 编排：先正常写 v1（目标存在）→ 目标置 FILE_ATTRIBUTE_READONLY →
/// atomic_write v2：临时件创建/写入/sync 全部成功，rename 被真实 OS 拒绝
/// （REPLACE_EXISTING 不清只读属性 ⇒ ACCESS_DENIED）→ 旧目标完好 + 零
/// 残留 + 显式 Err；清除只读后重试 → v2 发布（恢复面）。
///
/// 实测注：独占句柄（share_mode=0）锁目标在本机 Win10+ 上拦不住 rename
/// （std rename 走 POSIX 语义替换）——只读属性才是 rename 阶段的确定性
/// 真实故障源。
#[cfg(windows)]
#[test]
fn atomic_write_rename_blocked_by_readonly_target_recovers_after_clear() {
    let g = guard("win-readonly");
    let target = g.path().join("app.json");
    atomic_write_with(&target, b"v1-payload", AtomicWritePolicy::Inherit).unwrap();

    // 权限突变：目标置只读（inherent set_readonly，std::fs::Permissions 原生）。
    let mut perms = fs::metadata(&target).unwrap().permissions();
    perms.set_readonly(true);
    fs::set_permissions(&target, perms).unwrap();
    assert!(
        fs::metadata(&target).unwrap().permissions().readonly(),
        "前置自检: 目标必须已置只读"
    );

    let err = atomic_write_with(&target, b"v2-payload", AtomicWritePolicy::Inherit)
        .expect_err("rename 被只读目标拒绝必须显式失败");
    assert!(!err.to_string().is_empty(), "{err}");
    assert_eq!(
        fs::read(&target).unwrap(),
        b"v1-payload",
        "rename 失败路径: 旧目标字节面完好"
    );
    assert_no_atomic_residue(g.path());

    // 清除只读（权限恢复）→ 重试成功（恢复面）。恢复的是本测试自己置上的
    // 属性位（非 ACL 语义面），lint 的 ACL 顾虑在此不适用。
    #[allow(clippy::permissions_set_readonly_false)]
    {
        let mut perms = fs::metadata(&target).unwrap().permissions();
        perms.set_readonly(false);
        fs::set_permissions(&target, perms).unwrap();
    }
    atomic_write_with(&target, b"v2-payload", AtomicWritePolicy::Inherit)
        .expect("权限恢复后重试必成（恢复面）");
    assert_eq!(fs::read(&target).unwrap(), b"v2-payload");
    assert_no_atomic_residue(g.path());
}

/// 故障③（unix 臂，CI 权威闸）：父目录权限突变（0555）→ 临时件创建
/// PermissionDenied，零产物（失败先于任何字节落盘）。
#[cfg(unix)]
#[test]
fn atomic_write_readonly_parent_denied_without_artifacts() {
    use std::os::unix::fs::PermissionsExt;

    let g = guard("unix-perm");
    let parent = g.path().join("ro-parent");
    fs::create_dir(&parent).unwrap();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).unwrap();
    let target = parent.join("app.json");

    let err = atomic_write_with(&target, b"payload", AtomicWritePolicy::Inherit)
        .expect_err("只读父目录必须 PermissionDenied");
    assert_eq!(
        err.kind(),
        std::io::ErrorKind::PermissionDenied,
        "权限突变中途态必须 typed 上浮: {err}"
    );
    assert!(!target.exists(), "目标不得被发布");
    assert_no_atomic_residue(&parent);
    assert_no_atomic_residue(g.path());

    // 清理前恢复权限（空目录删除只需父目录写权，仍恢复以守 RAII 红线）。
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
}
