//! gh-297 G21-D3：`temp_dir_in` 前缀校验的平台无关矩阵。
//!
//! 契约（DAR 裁决选项 2：平台无关输入一致性）：盘符（`C:`/`C:relative`）、
//! 反斜杠、UNC、verbatim 前缀形式在 **Unix 与 Windows 同表显式拒绝**
//! （`TempDirError::InvalidPrefix`，拒绝不静默改写）——host `Path::components`
//! 语义分叉（Unix 下裸 `C:` 是普通文件名、Windows 下是 prefix 组件）不再影响
//! 判定。同一测试表无 cfg 门、两平台同跑；红面各半（Unix：盘符对；Windows：
//! 反斜杠/UNC/verbatim 面），拒绝路径零残留。

use std_ext::fsx::{TempDir, TempDirError, temp_dir_in};

#[test]
fn prefix_drive_unc_verbatim_rejected_on_every_platform() {
    let root: TempDir =
        temp_dir_in(env!("CARGO_TARGET_TMPDIR"), "prefix-matrix-").expect("guard root");
    for bad in [
        "C:",
        "C:relative",
        "C:\\",
        "\\\\server\\share",
        "\\\\?\\C:\\x",
    ] {
        match temp_dir_in(root.path(), bad) {
            Err(TempDirError::InvalidPrefix { prefix, reason }) => {
                assert_eq!(prefix, bad, "错误面回传原始前缀");
                assert!(!reason.is_empty(), "拒绝必须带原因: {reason}");
            }
            Err(TempDirError::Io(err)) => {
                panic!("前缀 {bad:?} 应被前缀校验拒绝而非 IO 失败: {err}")
            }
            Ok(t) => panic!("前缀 {bad:?} 必须被平台无关拒绝，实际创建出 {:?}", t.path()),
        }
    }
    // 正对照：普通单名前缀不受新检查波及（防校验过宽）
    let ok = temp_dir_in(root.path(), "ok-").expect("normal single-name prefix stays legal");
    assert!(ok.path().is_dir());
    ok.close_detailed().expect("positive control cleans up");
}
