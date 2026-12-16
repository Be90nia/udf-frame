//! gh-332：TempDir Drop 兜底的 NotFound 幂等回归。
//!
//! 契约（gh-332 方案 a）：仅 Drop 兜底路径把「根目录已缺失」视为已清理
//! （NotFound 静默，不写诊断——采用方自清 / Windows AV 竞态删空不再产出
//! "cleanup failed" 噪音）；其余错误码原样走既有诊断通道；显式
//! [`std_ext::fsx::TempDir::close`] 保持严格（NotFound 照报）；`rm_all`
//! 公共语义不动。
//!
//! 观测手法：Drop 诊断直写进程 stderr，进程内不可捕获 ⇒ stderr 有无用
//! 「子进程重跑本测试 exe + 捕获 stderr」观测（child 守卫 env 分支，std
//! 仓库同款手法）；close 语义进程内直接断言。三个测试名都含 `tempdir`
//! 子串：`cargo test -p udf-std-ext tempdir` 可整文件命中。

use std::fs;
use std::io;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::Command;

use std_ext::fsx::{TempDir, rm_all, temp_dir_in};

/// 子进程模式守卫：设置后本进程按 child 剧本真跑 Drop，父进程捕获其 stderr。
const CHILD_ENV: &str = "FSX_TEMPDIR_DROP_NOTFOUND_CHILD";

/// 工作区内临时根（dogfood `temp_dir_in`；清理=TempDir 自带 Drop 兜底，
/// 落点 `CARGO_TARGET_TMPDIR`——cargo 注入的编译期绝对路径，子进程同样可用）。
fn fresh_root(tag: &str) -> TempDir {
    temp_dir_in(
        Path::new(env!("CARGO_TARGET_TMPDIR")),
        &format!("gh332-{tag}-"),
    )
    .expect("temp root under CARGO_TARGET_TMPDIR")
}

/// 重跑本测试 exe 的指定测试（子串过滤），返回其 stderr。
fn stderr_of_child(name: &str) -> String {
    let exe = std::env::current_exe().expect("current test executable");
    let output = Command::new(exe)
        .arg(name)
        .env(CHILD_ENV, "1")
        .output()
        .expect("spawn child test run");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "child run of {name} failed:\n{stderr}"
    );
    stderr
}

/// gh-332 验收①：采用方自清根目录后 Drop 兜底必须静默收场（NotFound 幂等），
/// 不产出 "cleanup failed" 诊断。
#[test]
fn tempdir_drop_missing_root_is_silent() {
    if std::env::var_os(CHILD_ENV).is_some() {
        let root = fresh_root("missing");
        let tmp = temp_dir_in(root.path(), "victim-").expect("create temp dir");
        let path = tmp.path().to_path_buf();
        // 采用方自清形态：先手动删掉根目录，再让兜底收尾。
        fs::remove_dir(&path).expect("pre-delete temp root");
        drop(tmp); // NotFound ⇒ 已清理，禁报、禁 panic
        assert!(!path.exists(), "root stays gone after drop");
        return;
    }
    let stderr = stderr_of_child("tempdir_drop_missing_root_is_silent");
    assert!(
        !stderr.contains("TempDir cleanup failed"),
        "drop after adopter pre-clean must stay silent, got:\n{stderr}"
    );
}

/// Unix 失败源守卫：Drop 还原子目录权限（panic 路径也覆盖），夹具 rm_all
/// 才能收尾。
#[cfg(unix)]
struct ReadonlyGuard(PathBuf);

#[cfg(unix)]
impl Drop for ReadonlyGuard {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
    }
}

/// gh-332 验收②：非 NotFound 真失败仍走既有诊断通道（fail-visible 不回退）。
#[test]
fn tempdir_drop_real_failure_still_reports() {
    if std::env::var_os(CHILD_ENV).is_some() {
        let root = fresh_root("real-failure");
        let tmp = temp_dir_in(root.path(), "victim-").expect("create temp dir");
        let victim_dir = tmp.path().to_path_buf();
        #[cfg(windows)]
        let guard = {
            use std::os::windows::fs::OpenOptionsExt;
            let victim = tmp.path().join("locked.bin");
            fs::write(&victim, b"x").expect("seed victim file");
            // share_mode=READ（无 DELETE 共享位）⇒ remove_file 必撞 sharing
            // violation；占用不属只读位，rm_all 的只读装甲救不了 ⇒ 失败非
            // NotFound 原样上浮
            fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&victim)
                .expect("open victim with exclusive share mode")
        };
        #[cfg(unix)]
        let guard = {
            let sub = tmp.path().join("readonly-sub");
            fs::create_dir(&sub).expect("seed readonly sub dir");
            fs::write(sub.join("inner"), b"x").expect("seed inner file");
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&sub, fs::Permissions::from_mode(0o500))
                .expect("lock sub dir to 0500");
            ReadonlyGuard(sub)
        };
        drop(tmp); // 删除必败（非 NotFound）⇒ 诊断照报；兜底禁 panic
        drop(guard); // 解除失败源（释放句柄/还原权限）
        let _ = rm_all(&victim_dir); // 失败残留 best-effort 夹具收尾（guard 已解除）
        return;
    }
    let stderr = stderr_of_child("tempdir_drop_real_failure_still_reports");
    assert!(
        stderr.contains("TempDir cleanup failed"),
        "non-NotFound failure must keep the diagnostic channel, stderr was:\n{stderr}"
    );
}

/// gh-332 验收③：显式 `close()` 保持严格——根目录已被删时 NotFound 照报
/// （显式路径=错误上报通道，语义与 Drop 兜底分立）。
#[test]
fn tempdir_close_missing_root_is_strict() {
    let root = fresh_root("close");
    let tmp = temp_dir_in(root.path(), "victim-").expect("create temp dir");
    let path = tmp.path().to_path_buf();
    fs::remove_dir(&path).expect("pre-delete temp root");
    let err = tmp
        .close()
        .expect_err("close() stays strict: NotFound is reported, not treated as cleaned");
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    // close 已消费 tmp（disarmed，无二次兜底）；root 守卫 Drop 收尾。
}
