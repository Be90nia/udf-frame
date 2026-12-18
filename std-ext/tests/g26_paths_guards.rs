//! G26-D3/D4/D7 专项：
//! ① symlink×`..` 词法判 inside、真实落点在外（G26-D4 反例；symlink 不可建
//!    则显式跳过——与 DAR「feature-detected skip 明确记录不支持环境」同口径）；
//! ② Windows 259/260/261 UTF-16 剥离闸边界（G26-D7：闸按剥前全路径计，
//!    含剥前/剥后长度断言与真实 open 对照；LongPathsEnabled 等 Windows 长路径
//!    环境差异的观测记录见 verify/2026-12-17-wave3/gh-302/ 探针产物）；
//! ③ UNC verbatim 保留的 canonicalize roundtrip（G26-D2；依赖宿主 admin
//!    share 可达性，feature-detected skip）。
//!
//! 临时目录守卫落 CARGO_TARGET_TMPDIR（禁系统 TEMP 红线），Drop 清树。

use std::path::{Path, PathBuf};

use std_ext::paths::{CaseStrategy, canonicalize_compat, ensure_inside};

/// 工作区内临时目录 RAII 守卫（进程 id 隔离并发；Drop 清树）。
struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> std::io::Result<Self> {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("paths-g26-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(TempDirGuard(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// G26-D4 反例：词法 containment 判 inside、真实落点（symlink 目标）在外。
/// symlink 不可创建（无特权/开发者模式）时显式跳过并记录。
#[test]
fn symlink_dotdot_lexically_inside_but_really_outside() {
    let guard = TempDirGuard::new("sym").unwrap();
    let outside = TempDirGuard::new("sym-out").unwrap();
    std::fs::create_dir_all(outside.path().join("sub")).unwrap();
    std::fs::write(outside.path().join("sub").join("secret.txt"), b"x").unwrap();
    std::fs::write(outside.path().join("secret2.txt"), b"x").unwrap();

    let link = guard.path().join("link");
    #[cfg(unix)]
    let created = std::os::unix::fs::symlink(outside.path().join("sub"), &link).is_ok();
    #[cfg(windows)]
    let created = std::os::windows::fs::symlink_dir(outside.path().join("sub"), &link).is_ok();
    #[cfg(not(any(unix, windows)))]
    let created = false;
    if !created {
        eprintln!("G26-D4: symlink 创建不可用（无特权/开发者模式）——反例仅文档声明，跳过实测");
        return;
    }

    // ① 纯 symlink：`guard/link/secret.txt` 词法上必然判 inside（link 是普通
    //    组件，词法不解析 symlink）；真实落点在 base 外
    let via_link = link.join("secret.txt");
    assert!(
        ensure_inside(guard.path(), &via_link, CaseStrategy::CaseSensitive).is_ok(),
        "词法面必须判 inside（symlink 不解析——这正是文档声明的非 sandbox 面）"
    );
    let real = std::fs::canonicalize(&via_link).unwrap();
    assert!(
        ensure_inside(
            &canonicalize_compat(guard.path()).unwrap(),
            &real,
            CaseStrategy::CaseSensitive
        )
        .is_err(),
        "真实落点（symlink 指向的 outside/sub）必须在 base 外"
    );

    // ② symlink×`..`（仅 POSIX）：内核先穿 symlink 再解 `..`，真实落点是
    //    link 目标（outside/sub）的父目录；词法把 `link/../secret2.txt` 消解
    //    回 base 内 ⇒ 假阳性。
    //
    //    Windows 实测（2026-12-17，gh-302 探针）：Win32 把 `link\..\file` 的
    //    `..` 在 symlink 解析前按字符串词法消解（canonicalize 报 NotFound，
    //    因为消解产物 guard\secret2.txt 不存在）——本域 normalize_lexical
    //    的词法 `..` 语义与 Win32 该形态的真实解析一致，Windows 的词法假
    //    阳性面是纯 symlink 前缀（①）与后续组件替换，而非 `link/..` 形态。
    #[cfg(unix)]
    {
        let dotdot = link.join("..").join("secret2.txt");
        assert!(
            ensure_inside(guard.path(), &dotdot, CaseStrategy::CaseSensitive).is_ok(),
            "词法面 link/.. 消解回 base ⇒ 判 inside"
        );
        let real_dotdot = std::fs::canonicalize(&dotdot).unwrap();
        assert_ne!(real_dotdot, dotdot, "canonicalize 必须经 symlink 重定向");
        assert!(
            ensure_inside(
                &canonicalize_compat(guard.path()).unwrap(),
                &real_dotdot,
                CaseStrategy::CaseSensitive
            )
            .is_err(),
            "真实落点（outside/secret2.txt）必须在 base 外"
        );
    }
}

#[cfg(windows)]
mod max_path_boundary {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use super::{CaseStrategy, TempDirGuard, ensure_inside};
    use std_ext::paths::{canonicalize_compat, simplify};

    fn utf16_len(p: &std::path::Path) -> usize {
        p.as_os_str().encode_wide().count()
    }

    /// G26-D7：闸 4 按剥前全路径 UTF-16 计（含 `\\?\`），阈值 260（保守侧）。
    /// 259/260 ⇒ 剥；261 ⇒ 保留 verbatim。剥后 legacy ≤257 真实 open 必须成功。
    #[test]
    fn verbatim_strip_gate_at_utf16_259_260_261() {
        let guard = TempDirGuard::new("mp").unwrap();
        let base = std::fs::canonicalize(guard.path()).unwrap(); // \\?\ verbatim
        assert!(base.as_os_str().to_string_lossy().starts_with(r"\\?\"));
        let base_len = utf16_len(&base);

        for total in [259usize, 260, 261] {
            let name_len = total - base_len - 1; // 1 = 组件前分隔符
            assert!(
                (5..=255).contains(&name_len),
                "tmpdir 基长 {base_len} 无法构造 {total} 目标"
            );
            let name = format!("{}.txt", "n".repeat(name_len - 4));
            let full = base.join(&name);
            std::fs::write(&full, b"x").unwrap(); // verbatim 全路径写入
            let verbatim = std::fs::canonicalize(&full).unwrap();
            assert_eq!(
                utf16_len(&verbatim),
                total,
                "剥前全路径 UTF-16 必须恰为 {total}"
            );

            let simplified = simplify(&verbatim).to_path_buf();
            let compat = canonicalize_compat(&full).unwrap();
            assert_eq!(
                compat, simplified,
                "canonicalize_compat ≡ canonicalize + simplify（{total}）"
            );
            std::fs::File::open(&verbatim).expect("verbatim 形态恒可 open");
            if total <= 260 {
                assert!(
                    !simplified
                        .as_os_str()
                        .to_string_lossy()
                        .starts_with(r"\\?\"),
                    "{total} 必须剥前缀"
                );
                assert_eq!(utf16_len(&simplified), total - 4, "剥后长度记录");
                std::fs::File::open(&simplified)
                    .expect("剥后 legacy ≤257 必可 open（MAX_PATH 内）");
            } else {
                assert_eq!(
                    simplified, verbatim,
                    "{total} 必须保留 verbatim（闸 4：>260 剥除后 legacy 语义未证明）"
                );
            }
        }
    }

    /// G26-D3：per-directory case-sensitive 语义可开启时，实测 ASCII 折叠的
    /// 词法假阳性（`fsutil file setCaseSensitiveInfo` 不可用则显式跳过——
    /// 与 DAR「feature-detected skip 明确记录不支持环境」同口径）。
    #[test]
    fn case_sensitive_directory_breaks_ascii_fold() {
        let guard = TempDirGuard::new("cs").unwrap();
        let cs = guard.path().join("cs");
        std::fs::create_dir(&cs).unwrap();
        let enabled = std::process::Command::new("fsutil")
            .args(["file", "setCaseSensitiveInfo"])
            .arg(&cs)
            .arg("enable")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !enabled {
            eprintln!(
                "G26-D3: setCaseSensitiveInfo 不可用（无特权/无 WSL feature）——\
                 case-sensitive containment 仅文档声明，跳过实测"
            );
            return;
        }
        // cs 开启逐目录大小写敏感后，Foo 与 foo 是两个不同目录（真实共存）
        std::fs::create_dir(cs.join("Foo")).unwrap();
        std::fs::create_dir(cs.join("foo")).unwrap();
        std::fs::write(cs.join("Foo").join("a.txt"), b"a").unwrap();
        std::fs::write(cs.join("foo").join("b.txt"), b"b").unwrap();
        assert_eq!(
            std::fs::read_to_string(cs.join("Foo").join("a.txt")).unwrap(),
            "a"
        );
        assert_eq!(
            std::fs::read_to_string(cs.join("foo").join("b.txt")).unwrap(),
            "b"
        );

        // ASCII 折叠把 foo 判进 Foo（词法假阳性——CaseInsensitive 的 containment
        // 非证明面）；CaseSensitive 策略正确区分
        let other = cs.join("foo").join("b.txt");
        assert!(
            ensure_inside(&cs.join("Foo"), &other, CaseStrategy::CaseInsensitive).is_ok(),
            "ASCII fold 假阳性必须可复现（G26-D3 文档声明的语义边界）"
        );
        assert!(
            ensure_inside(&cs.join("Foo"), &other, CaseStrategy::CaseSensitive).is_err(),
            "CaseSensitive 策略必须区分 Foo/foo"
        );
    }

    /// G26-D2：UNC verbatim 保留——canonicalize 出 VerbatimUNC 后 simplify
    /// 不剥（依赖宿主 admin share 可达性，不可达则跳过）。
    #[test]
    fn unc_verbatim_roundtrip_keeps_prefix() {
        let Ok(canon) = std::fs::canonicalize(r"\\localhost\C$\Windows") else {
            eprintln!("G26-D2: admin share \\\\localhost\\C$ 不可达——UNC roundtrip 跳过");
            return;
        };
        let s = canon.as_os_str().to_string_lossy().into_owned();
        assert!(
            s.starts_with(r"\\?\UNC\"),
            "UNC canonicalize 结果必须保持 VerbatimUNC 形态: {s}"
        );
        let simplified = simplify(&canon);
        assert_eq!(simplified, canon, "VerbatimUNC 不得被剥前缀（四道闸闸 1）");
        let compat = canonicalize_compat(Path::new(r"\\localhost\C$\Windows")).unwrap();
        assert!(
            compat
                .as_os_str()
                .to_string_lossy()
                .starts_with(r"\\?\UNC\")
        );
    }
}
