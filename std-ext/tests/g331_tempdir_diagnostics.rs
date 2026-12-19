//! gh-331：TempDir 实例级 Drop 诊断 opt-out（DropCleanupDiagnostics）。
//!
//! 契约（审计方 #331 设计正典）：
//! - 新增实例级 Drop 诊断策略 `DropCleanupDiagnostics::{Stderr, Silent}`
//!   （builder 方法 [`std_ext::fsx::TempDir::with_drop_diagnostics`]）；默认
//!   `Stderr` = 现行为不变（非 NotFound 失败 stderr 诊断；NotFound 幂等静默，
//!   gh-332）。
//! - `Silent` 只抑制该实例的 Drop 诊断：清理动作照跑、失败不转成功、不影响
//!   其它实例；同进程 Silent/默认两实例交错 Drop 不串扰。
//! - 显式清理通道永远严格：Silent 下 `close()`/`close_detailed()` 仍返回
//!   Err（path + 原始错误不丢）。
//! - 零新增依赖、无 env/进程级可变状态；Windows/Unix 双面同语义。
//!
//! 观测手法：Drop 诊断直写进程 stderr（不经 libtest capture，设计取舍见
//! docs/reference.md）⇒ stderr 有无用「子进程重跑本测试 exe + 捕获 stderr」
//! 观测（gh-332 同款）；清理结果/严格语义进程内直接断言。测试名都含
//! `tempdir` 子串：`cargo test -p udf-std-ext tempdir` 可整文件命中。

use std::fs;
use std::io;
use std::path::Path;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::Command;

use std_ext::fsx::{DropCleanupDiagnostics, TempDir, temp_dir_in};

/// 子进程模式守卫：设置后本进程按 child 剧本真跑 Drop，父进程捕获其 stderr。
const CHILD_ENV: &str = "G331_TEMPDIR_DIAGNOSTICS_CHILD";

/// 工作区内临时根（dogfood `temp_dir_in`；夹具收尾走显式 `close` 严格通道，
/// 落点 `CARGO_TARGET_TMPDIR`——cargo 注入的编译期绝对路径，子进程同样可用）。
fn fresh_root(tag: &str) -> TempDir {
    temp_dir_in(
        Path::new(env!("CARGO_TARGET_TMPDIR")),
        &format!("g331-root-{tag}-"),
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

/// rm_all 失败源守卫：持有的条目使对所属 TempDir 的 `rm_all` 必败（非
/// NotFound）；Drop 时解除失败源（释放句柄/还原权限），panic 路径也覆盖，
/// 夹具 root 才能收尾。
struct DropFailureGuard {
    /// Windows：内部文件的排他句柄（share_mode 无 DELETE 共享位）。
    #[cfg(windows)]
    handle: fs::File,
    /// Unix：待还原权限的 0500 子目录。
    #[cfg(unix)]
    readonly_sub: PathBuf,
}

impl Drop for DropFailureGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            // Windows：句柄随字段 Drop 释放即解除失败源。
            let _ = &self.handle;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.readonly_sub, fs::Permissions::from_mode(0o700));
        }
    }
}

/// 给 `tmp` 安装 `rm_all` 必败条目（非 NotFound）：Windows=排他句柄占文件
/// （share_mode=READ，无 DELETE 共享位 ⇒ remove_file 必撞 sharing violation，
/// 占用不属只读位，`rm_all` 的只读装甲救不了）；Unix=0500 子目录+内层文件
/// （EACCES 属 OS 语义如实上浮，不自动 chmod）。
#[cfg(windows)]
fn install_drop_failure(tmp: &TempDir, tag: &str) -> DropFailureGuard {
    use std::os::windows::fs::OpenOptionsExt;
    let victim = tmp.path().join(format!("locked-{tag}.bin"));
    fs::write(&victim, b"x").expect("seed victim file");
    DropFailureGuard {
        handle: fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&victim)
            .expect("open victim with exclusive share mode"),
    }
}

#[cfg(unix)]
fn install_drop_failure(tmp: &TempDir, tag: &str) -> DropFailureGuard {
    let sub = tmp.path().join(format!("locked-{tag}.d"));
    fs::create_dir(&sub).expect("seed readonly sub dir");
    fs::write(sub.join("inner"), b"x").expect("seed inner file");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o500)).expect("lock sub dir to 0500");
    DropFailureGuard { readonly_sub: sub }
}

/// gh-331 验收①（实例静音 + 清理结果不变）：Silent 实例 Drop 真失败（非
/// NotFound）必须零诊断输出；静音不把失败转成功——失败残留仍在。
#[test]
fn tempdir_silent_drop_failure_emits_no_stderr() {
    if std::env::var_os(CHILD_ENV).is_some() {
        let root = fresh_root("silent");
        let tmp = temp_dir_in(root.path(), "g331s-")
            .expect("create temp dir")
            .with_drop_diagnostics(DropCleanupDiagnostics::Silent);
        let victim_root = tmp.path().to_path_buf();
        let guard = install_drop_failure(&tmp, "s");
        drop(tmp); // rm_all 必败（非 NotFound）；Silent ⇒ 禁诊断、禁 panic
        assert!(victim_root.exists(), "静音不改变清理结果：失败残留仍在");
        drop(guard); // 解除失败源
        root.close()
            .expect("fixture root closes once failure source released");
        return;
    }
    let stderr = stderr_of_child("tempdir_silent_drop_failure_emits_no_stderr");
    assert!(
        !stderr.contains("TempDir cleanup failed"),
        "Silent 实例的 Drop 失败必须静音，got:\n{stderr}"
    );
}

/// gh-331 验收②（默认不回退）：默认策略实例同场景仍走诊断通道（fail-visible
/// 不回退，gh-332 基线保持），且诊断携带失败实例的路径。
#[test]
fn tempdir_default_drop_failure_still_reports() {
    if std::env::var_os(CHILD_ENV).is_some() {
        let root = fresh_root("default");
        let tmp = temp_dir_in(root.path(), "g331d-").expect("create temp dir");
        let victim_root = tmp.path().to_path_buf();
        let guard = install_drop_failure(&tmp, "d");
        drop(tmp); // 默认策略 ⇒ 诊断照报；兜底禁 panic
        assert!(victim_root.exists(), "失败残留仍在（诊断不改变清理结果）");
        drop(guard);
        root.close()
            .expect("fixture root closes once failure source released");
        return;
    }
    let stderr = stderr_of_child("tempdir_default_drop_failure_still_reports");
    assert!(
        stderr.contains("TempDir cleanup failed"),
        "默认实例非 NotFound Drop 失败必须仍输出诊断，got:\n{stderr}"
    );
    assert!(
        stderr.contains("g331d"),
        "诊断须携带失败实例的路径，got:\n{stderr}"
    );
}

/// gh-331 验收③（同进程两实例对照 + 交错 Drop 不串扰）：Silent 与默认实例
/// 同进程各持独立失败源，交错 Drop 后仅默认实例出诊断；Silent 实例的路径
/// 不得出现在任何诊断里。
#[test]
fn tempdir_interleaved_drops_do_not_crosstalk() {
    if std::env::var_os(CHILD_ENV).is_some() {
        let root = fresh_root("mixed");
        let silent = temp_dir_in(root.path(), "g331mixs-")
            .expect("create silent temp dir")
            .with_drop_diagnostics(DropCleanupDiagnostics::Silent);
        let loud = temp_dir_in(root.path(), "g331mixl-").expect("create default temp dir");
        let guards = (
            install_drop_failure(&silent, "s"),
            install_drop_failure(&loud, "l"),
        );
        drop(silent); // 静默败
        drop(loud); // 照报
        drop(guards);
        root.close()
            .expect("fixture root closes once failure sources released");
        return;
    }
    let stderr = stderr_of_child("tempdir_interleaved_drops_do_not_crosstalk");
    assert!(
        stderr.contains("TempDir cleanup failed"),
        "默认实例必须仍输出，got:\n{stderr}"
    );
    assert!(
        stderr.contains("g331mixl"),
        "诊断须指向默认策略实例，got:\n{stderr}"
    );
    assert!(
        !stderr.contains("g331mixs"),
        "Silent 实例不得出现在任何诊断里（串扰即违约），got:\n{stderr}"
    );
}

/// gh-331 验收④（显式通道严格性不受策略影响）：Silent 下 `close_detailed`
/// 仍返回完整 `RmError`（错误码非 NotFound + path 定位在本实例树内 + 残留
/// 树保留）；`close()` 仍经 `Result` 报错。
#[test]
fn tempdir_close_stays_strict_under_silent_policy() {
    let root = fresh_root("strict");
    let tmp = temp_dir_in(root.path(), "g331cd-")
        .expect("create temp dir")
        .with_drop_diagnostics(DropCleanupDiagnostics::Silent);
    let tmp_path = tmp.path().to_path_buf();
    let guard = install_drop_failure(&tmp, "cd");
    let err = tmp
        .close_detailed()
        .expect_err("Silent 不得影响显式清理的严格语义");
    assert!(
        err.err.kind() != io::ErrorKind::NotFound,
        "真失败错误码必须原样上浮，got {:?}",
        err.err
    );
    assert!(
        err.path.starts_with(&tmp_path),
        "RmError.path 必须定位到本实例树内，got {}",
        err.path.display()
    );
    assert!(tmp_path.exists(), "close_detailed 失败=残留树保留");
    drop(guard);

    let tmp2 = temp_dir_in(root.path(), "g331c-")
        .expect("create temp dir")
        .with_drop_diagnostics(DropCleanupDiagnostics::Silent);
    let guard2 = install_drop_failure(&tmp2, "c");
    assert!(
        tmp2.close().is_err(),
        "close() 在 Silent 下仍必须经 Result 报错"
    );
    drop(guard2);
    root.close()
        .expect("fixture root closes once failure sources released");
}
