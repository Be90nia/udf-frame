//! G40（issue#316）验收矩阵「retention 组合边界」的外部集成证据——补既有
//! `log_retention.rs`（①默认不删 ②age ③byte ④预算不可达 ⑤删除失败）之外
//! 的组合面：
//!
//! ① **age→byte 双轴顺序**：age 先删窗口外整日，byte 轴再按最旧优先在剩余
//!    旧日中删到预算内即停（两轴单独面已各有锚，组合顺序此处钉死）；
//! ② **UTC 换日边界**：日期晚于当日的每日文件两轴都不删（不可删集恒含当日
//!    及更晚），预算 0 = 显式不可达只通告一次；
//! ③ **并发 prune**：多线程同时 `prune()`，串行闸保证删除计数恰好等于实际
//!    删除数（不因枚举重叠虚高）；
//! ④ **符号链接**（unix 面）：链接按文件名日期参与淘汰——删除只摘链接本体，
//!    链接目标原样存活。

#![cfg(feature = "log-fs")]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use skeleton_infra::logx::{FileSink, RetentionPolicy, SoftFailureReporter};
use std_ext::fsx::{TempDir, temp_dir_in};

/// 工作区内临时根（禁系统 TEMP 红线；TempDir RAII 自清）。
fn guard(tag: &str) -> TempDir {
    temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("g40-ret-{tag}-"))
        .expect("temp root under CARGO_TARGET_TMPDIR")
}

/// 记录型 reporter：断言通告可达。
#[derive(Debug, Default)]
struct RecordingReporter(Mutex<Vec<String>>);

impl RecordingReporter {
    fn messages(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl SoftFailureReporter for RecordingReporter {
    fn report(&self, message: &str) {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(message.to_string());
    }
}

/// 写一行触发当日文件落盘，再从目录反读当日文件名。
fn seed_today(sink: &mut FileSink, root: &Path) -> String {
    use std::io::Write as _;
    sink.write_all(b"today\n").expect("soft path never errs");
    let mut names: Vec<String> = std::fs::read_dir(root)
        .expect("log root readable")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    assert_eq!(names.len(), 1, "新根下应只有当日文件: {names:?}");
    names.pop().expect("today file name")
}

/// ① 组合顺序：age（100 年窗）先删窗口外的 1900 文件；byte 预算只剩「当日 +
/// 一个旧文件」的位置 ⇒ 2019 两文件按最旧优先被 byte 轴删掉 01-02、保留
/// 01-03（若顺序颠倒——byte 先行——1900 文件也会先被 byte 轴删除，集合不同）。
/// 日期锚全用固定历史日，测试不重算 UTC 日历。
#[test]
fn age_then_byte_order_is_age_first_byte_oldest_second() {
    let scratch = guard("combo");
    let root = scratch.path().join("logs");
    let reporter = Arc::new(RecordingReporter::default());
    let mut sink = FileSink::with_reporter(&root, reporter.clone()).expect("root creatable");
    let today = seed_today(&mut sink, &root);
    let today_len = std::fs::metadata(root.join(&today))
        .expect("today file")
        .len();

    let d3 = root.join("log-1900-01-01.log"); // 100 年窗外（age 删）
    let d2 = root.join("log-2019-01-02.log"); // 窗口内最旧（byte 删）
    let d1 = root.join("log-2019-01-03.log"); // 窗口内、预算内（留）
    for path in [&d3, &d2, &d1] {
        std::fs::write(path, [b'x'; 100]).expect("seed 100 byte old file");
    }
    // 预算 = 当日 + 一个旧文件 + 余量：age 删完 1900 后总量 200+T 仍超 ⇒ byte
    // 轴删最旧的 01-02 后达标即停。
    let policy = RetentionPolicy::new()
        .max_age(Duration::from_secs(36_500 * 86_400))
        .max_total_bytes(today_len + 110);
    let sink = sink.with_retention(policy);

    sink.prune();

    assert!(!d3.exists(), "age 轴先删窗口外整日");
    assert!(!d2.exists(), "byte 轴按最旧优先删超预算部分");
    assert!(d1.exists(), "删到预算内即停（较新旧日文件保留）");
    assert!(root.join(&today).exists(), "当日恒留");
    assert_eq!(sink.pruned_files(), 2);
    assert!(
        reporter.messages().is_empty(),
        "预算达成时无通告: {:?}",
        reporter.messages()
    );
}

/// ② UTC 换日边界 + 显式零预算：日期晚于当日的文件 age/byte 两轴都不删；
/// 预算 0 不可达只通告（当日与未来文件恒不可删集）。
#[test]
fn future_dated_files_survive_and_zero_budget_only_reports() {
    let scratch = guard("future");
    let root = scratch.path().join("logs");
    let reporter = Arc::new(RecordingReporter::default());
    let mut sink = FileSink::with_reporter(&root, reporter.clone()).expect("root creatable");
    let today = seed_today(&mut sink, &root);

    let future = root.join("log-2999-01-01.log");
    std::fs::write(&future, [b'x'; 30]).expect("seed future-dated file");
    let sink = sink.with_retention(
        RetentionPolicy::new()
            .max_age(Duration::ZERO)
            .max_total_bytes(0),
    );

    sink.prune();

    assert!(root.join(&today).exists(), "当日文件恒留");
    assert!(future.exists(), "日期晚于当日的文件两轴都不删");
    assert_eq!(sink.pruned_files(), 0);
    let messages = reporter.messages();
    assert_eq!(messages.len(), 1, "预算不可达通告恰一次: {messages:?}");
    assert!(
        messages[0].contains("cannot be met"),
        "通告须点名预算不可达: {messages:?}"
    );
}

/// ③ 并发 prune：4 线程各清 5 轮，串行闸下删除计数恰好 == 实际删除数
/// （无「同一名各删一次」的虚高），当日与宿主根不被误删。
#[test]
fn concurrent_prune_counts_exactly_once_per_file() {
    let scratch = guard("race");
    let root = scratch.path().join("logs");
    let mut sink = FileSink::new(&root).expect("root creatable");
    let today = seed_today(&mut sink, &root);
    let sink = sink.with_retention(RetentionPolicy::new().max_age(Duration::ZERO));

    let old: Vec<_> = (1..=3)
        .map(|d| {
            let path = root.join(format!("log-2019-01-0{d}.log"));
            std::fs::write(&path, b"old\n").expect("seed old file");
            path
        })
        .collect();

    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..5 {
                    sink.prune();
                }
            });
        }
    });

    assert_eq!(sink.pruned_files(), 3, "每文件恰好计一次（闸防重复枚举）");
    for path in &old {
        assert!(!path.exists(), "旧日文件已删: {}", path.display());
    }
    assert!(root.join(&today).exists(), "当日文件在并发清理下无恙");
}

/// ④ 符号链接（unix 面）：链接名按日期参与淘汰，`remove_file` 只摘链接，
/// 目标文件原样存活（穿透删目标 = 越权，钉死）。
#[test]
#[cfg(unix)]
fn symlink_day_file_prunes_the_link_never_the_target() {
    use std::os::unix::fs::symlink;
    let scratch = guard("symlink");
    let root = scratch.path().join("logs");
    let mut sink = FileSink::new(&root).expect("root creatable");
    let today = seed_today(&mut sink, &root);
    let sink = sink.with_retention(RetentionPolicy::new().max_age(Duration::ZERO));

    let target = scratch.path().join("link-target.log");
    std::fs::write(&target, b"target\n").expect("seed link target");
    let link = root.join("log-2019-01-01.log");
    symlink("../link-target.log", &link).expect("symlink creatable");

    sink.prune();

    assert!(!link.exists(), "链接按其文件名日期被淘汰（只摘链接）");
    assert!(target.exists(), "链接目标原样存活");
    assert_eq!(sink.pruned_files(), 1);
    assert!(root.join(&today).exists(), "当日文件恒留");
}
