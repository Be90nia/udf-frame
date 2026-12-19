//! G21 判别性验证（#335 A.2）：TOCTOU / symlink / 权限撤销 / 平台差异场景
//! 的 mutation-killing 测试。补的是「判别力」缺口——每个场景断言的形态
//! 都能杀死一类「只查不防」或「假成功」的错误实现，测试注释标注目标。
//!
//! 诚实威胁模型口径：检查与打开之间的固有时序窗口（TOCTOU）由
//! `docs/reference.md` 声明为 fsx 的能力上限；本文件验证**窗口终态语义**
//! （竞态 settle 后的输入形态必须被正确处理）与**竞态不变式**（遍历期间
//! 树被并发改写的行为边界）。fsx 的路径检查是纵深防御而非 OS 沙箱，本
//! 文件任何断言都不扩展这一承诺。
//!
//! unix 专属臂（权限撤销 / 大小写平台自适应反臂）在本机 Windows 跑出
//! 0 tests——真验证面=CI；Windows symlink 需开发者模式特权，探测失败即
//! 跳过并打印 skip 证据（计数随测试 stderr 申报）。

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;

use std_ext::fsx::{CopyError, Sort, SymlinkPolicy, TempDir, copy_tree, temp_dir_in, walk};

// ── 守卫与助手（对齐 fsx.rs 既有模式）──

/// 工作区内临时根（dogfood temp_dir_in；Drop 兜底清理）。
struct Guard(TempDir);

fn guard(tag: &str) -> Guard {
    Guard(
        temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("g21-{tag}-"))
            .expect("temp root under CARGO_TARGET_TMPDIR"),
    )
}

impl Guard {
    fn path(&self) -> &Path {
        self.0.path()
    }
}

fn write_file(path: impl AsRef<Path>, contents: &[u8]) {
    fs::write(path, contents).unwrap();
}

/// 建目录符号链接，返回是否成功（无特权环境调用方跳过；skip 证据由本
/// helper 打印到 stderr，计数在测试输出申报）。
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

// ── 场景 A：symlink 身份检测的判别面（环 vs 菱形重访）──

/// 菱形重访：两个兄弟链接指向同一目录。身份环检测是**祖先栈**语义——
/// 同一目录先后两次下钻（前次已出栈）合法。杀死「全局 visited 集合做环
/// 检测」的错误实现（会把菱形误报 Loop）；同时钉住 follow 模式确实穿透
/// 两个链接各产出一份内容。
#[test]
fn walk_follow_diamond_revisits_dir_without_false_loop() {
    let g = guard("diamond");
    let real = g.path().join("real");
    fs::create_dir(&real).unwrap();
    write_file(real.join("f.txt"), b"R");
    if !try_dir_link(g.path().join("a1"), &real) {
        return;
    }
    if !try_dir_link(g.path().join("a2"), &real) {
        return;
    }
    let got: Vec<PathBuf> = walk(g.path())
        .follow_links(true)
        .sort(Sort::ByName)
        .map(|e| e.expect("菱形重访不得误报环").path().to_path_buf())
        .collect();
    let f_txt = got
        .iter()
        .filter(|p| p.file_name() == Some(std::ffi::OsStr::new("f.txt")))
        .count();
    assert_eq!(f_txt, 3, "real/a1/a2 各产出一份 f.txt: {got:?}");
}

/// copy 侧同族判别：Follow 模式菱形把 real 内容拷进 dst/real、dst/a1、
/// dst/a2 三处，报 Ok 与完整计数。杀死「copy 遍历用全局去重把菱形误报
/// Cycle」与「漏拷第二份」两种实现。
#[test]
fn copy_follow_diamond_copies_both_entries_without_cycle() {
    let g = guard("cdiamond");
    let src = g.path().join("src");
    let real = src.join("real");
    fs::create_dir_all(&real).unwrap();
    write_file(real.join("f.txt"), b"R");
    if !try_dir_link(src.join("a1"), &real) {
        return;
    }
    if !try_dir_link(src.join("a2"), &real) {
        return;
    }
    let dst = g.path().join("dst");
    let report = copy_tree(&src, &dst, SymlinkPolicy::Follow).expect("菱形重访不得报 Cycle");
    assert_eq!(report.files, 3, "real/a1/a2 三份都要拷到");
    assert_eq!(fs::read(dst.join("real").join("f.txt")).unwrap(), b"R");
    assert_eq!(fs::read(dst.join("a1").join("f.txt")).unwrap(), b"R");
    assert_eq!(fs::read(dst.join("a2").join("f.txt")).unwrap(), b"R");
}

// ── 场景 B：权限撤销（读取中途 chmod 的 settle 终态）──

/// 子目录权限被撤销后（TOCTOU 窗口的 settle 终态），walk 必须显式上浮
/// Io 错误——杀死「readdir 失败静默跳过」（假绿漏子树）；同时钉住「一错
/// 不断流」：错误恰报一次，后续兄弟条目继续产出。
#[cfg(unix)]
#[test]
fn walk_unreadable_subdir_surfaces_io_error_then_continues() {
    use std::os::unix::fs::PermissionsExt;
    use std_ext::fsx::WalkError;
    let g = guard("wperm");
    let locked = g.path().join("locked");
    fs::create_dir(&locked).unwrap();
    write_file(g.path().join("a_first"), b"1");
    write_file(locked.join("f2"), b"2");
    write_file(g.path().join("z_last"), b"3");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    // 前提观测：0o000 在本环境真不可读（root 环境失真时显式红，不假绿）
    assert!(fs::read_dir(&locked).is_err(), "环境失真：0o000 目录仍可读");
    let items: Vec<Result<String, WalkError>> = walk(g.path())
        .sort(Sort::ByName)
        .map(|r| {
            r.map(|e| {
                e.path()
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
        })
        .collect();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    let err_pos = items
        .iter()
        .position(|r| r.is_err())
        .expect("readdir 权限失败必须显式上浮，禁静默跳过");
    match &items[err_pos] {
        Err(WalkError::Io { path, err }) => {
            assert!(path.ends_with("locked"), "错误定位到被撤权目录: {path:?}");
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        }
        other => panic!("expected Io(locked), got {other:?}"),
    }
    let rest = &items[err_pos + 1..];
    assert_eq!(
        rest.len(),
        1,
        "错误后恰再产出 z_last 且无二次错误: {rest:?}"
    );
    let last = rest[0]
        .as_ref()
        .expect("错误后仅剩 z_last 且必为 Ok（无二次错误已由 rest.len 断言）");
    assert_eq!(last.as_str(), "z_last");
}

/// copy 同族判别：权限撤销子目录使 copy_tree 返回 Partial（带已处理前缀
/// report + 定位 + 权限错误），绝不静默 Ok。sorted ByName 让前缀计数确定
/// 可断言。杀死「中途 IO 失败被吞成假成功」与「report 丢失不可定位」。
#[cfg(unix)]
#[test]
fn copy_unreadable_subdir_errors_with_prefix_report_not_silent_ok() {
    use std::os::unix::fs::PermissionsExt;
    let g = guard("cperm");
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    let locked = src.join("locked");
    fs::create_dir(&locked).unwrap();
    fs::create_dir(src.join("a_first")).unwrap();
    fs::create_dir(src.join("z_last")).unwrap();
    write_file(src.join("a_first").join("f1"), b"1");
    write_file(locked.join("f2"), b"2");
    write_file(src.join("z_last").join("f3"), b"3");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    assert!(fs::read_dir(&locked).is_err(), "环境失真：0o000 目录仍可读");
    let dst = g.path().join("dst");
    let err = copy_tree(&src, &dst, SymlinkPolicy::Preserve).unwrap_err();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    match err {
        CopyError::Partial { report, path, err } => {
            // sorted ByName 确定性：locked 之前恰处理完目标根 + a_first
            assert_eq!(report.dirs, 2, "report 必须申报已处理前缀");
            assert_eq!(report.files, 1);
            assert!(path.ends_with("locked"), "错误定位: {path:?}");
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        }
        other => panic!("expected Partial with report, got {other:?}"),
    }
}

// ── 场景 C：平台行为差异（大小写折叠）的判别面 ──

/// Windows 大小写折叠：词面上 `SRC\inside` 在源树外，canonicalize 归一后
/// 命中源树内 → 必须 Prepare 拒绝且零落盘。杀死「词面大小写敏感前缀比
/// 较」（Windows 上漏拒「树复制进自己」——#108 检查被大小写骗过）。
#[cfg(windows)]
#[test]
fn copy_dst_inside_src_case_folded_variant_is_rejected() {
    let g = guard("casefold");
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    write_file(src.join("f.txt"), b"x");
    let dst = g.path().join("SRC").join("inside");
    match copy_tree(&src, &dst, SymlinkPolicy::Preserve).unwrap_err() {
        CopyError::Prepare { path, err } => {
            assert_eq!(path, dst);
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        }
        other => panic!("expected Prepare, got {other:?}"),
    }
    assert!(!dst.exists(), "拒绝面不得创建目标");
}

/// Unix 反臂（平台自适应）：大小写敏感 fs（典型 Linux ext4）上 `SRC` 与
/// `src` 是不同目录 → 落点合法，内容拷到 `SRC/inside`；大小写不敏感 fs
/// （典型 macOS APFS）上 canonicalize 把 `SRC` 归一回 `src` → 落点检查
/// 正确拒绝且零落盘。两个分支都是合法平台语义，按实测结果分叉断言；
/// 与 cfg(windows) 折叠拒绝臂成对（Windows 恒走拒绝分支）。
#[cfg(unix)]
#[test]
fn copy_dst_case_variant_platform_adaptive_on_unix() {
    let g = guard("casefold");
    let src = g.path().join("src");
    fs::create_dir(&src).unwrap();
    write_file(src.join("f.txt"), b"x");
    let variant = g.path().join("SRC");
    let dst = variant.join("inside");
    // 父目录必须预建（copy_tree 不隐式 mkdir 父，Linux NotFound 面）；
    // 用 create_dir_all：不敏感 fs 上 `SRC` 归一即已存在的 `src`，
    // create_dir 会 AlreadyExists，create_dir_all 对已存在目录返回 Ok。
    fs::create_dir_all(&variant).expect("预建大小写变体父目录");
    match copy_tree(&src, &dst, SymlinkPolicy::Preserve) {
        Ok(report) => {
            assert_eq!(report.files, 1, "敏感 fs 分支恰拷一份");
            assert_eq!(fs::read(dst.join("f.txt")).unwrap(), b"x");
        }
        Err(CopyError::Prepare { path, err }) => {
            assert_eq!(path, dst);
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
            assert!(
                err.to_string().contains("inside source tree"),
                "拒绝原因须为落点包含: {err}"
            );
            assert!(!dst.exists(), "拒绝面不得创建目标");
        }
        other => panic!("unexpected copy result: {other:?}"),
    }
}

// ── 场景 D：替换竞态的真实并发不变式（遍历期间树被改写）──

/// 遍历期间源树被并发增删：walk 的逐目录 readdir 快照语义下不得 panic、
/// root 恰产出一次、产出路径无重复；并发删除导致的 ENOENT 是 walk 显式
/// 上浮的合法产出（不是崩溃也不是静默）。杀死「假设树静态」的实现
/// （unwrap 条目 / 重复产出 / 二次 stat 依赖已消失路径）。
#[test]
fn walk_survives_concurrent_tree_mutation_without_panic_or_dup_root() {
    let g = guard("race");
    let root = g.path().to_path_buf();
    for i in 0..16 {
        let d = root.join(format!("w{i:02}"));
        fs::create_dir(&d).unwrap();
        for j in 0..8 {
            write_file(d.join(format!("f{j:02}")), b"x");
        }
    }
    let race_root = root.clone();
    let walker = thread::spawn(move || {
        let mut seen_root = 0usize;
        let mut entries = Vec::new();
        let mut errs = 0usize;
        for item in walk(&race_root) {
            match item {
                Ok(e) => {
                    if e.depth() == 0 {
                        seen_root += 1;
                    }
                    entries.push(e.path().to_path_buf());
                }
                Err(_) => errs += 1,
            }
        }
        (seen_root, entries, errs)
    });
    // 并发改写：临时探针文件增删 200 次（ENOENT/新条目都是合法竞态面）
    for i in 0..200 {
        let d = root.join(format!("w{:02}", i % 16));
        let probe = d.join(format!("probe{i:03}"));
        let _ = fs::write(&probe, b"t");
        let _ = fs::remove_file(&probe);
    }
    let (seen_root, entries, errs) = walker.join().expect("walker 线程不得 panic");
    assert_eq!(seen_root, 1, "root 恰产出一次");
    let uniq: HashSet<_> = entries.iter().collect();
    assert_eq!(
        uniq.len(),
        entries.len(),
        "竞态下产出路径重复: 同一条目重扫"
    );
    assert!(
        entries.len() > errs * 4,
        "产出 {} 错误 {}: 大面积错误说明遍历没真正读到树",
        entries.len(),
        errs
    );
}
