//! G40（issue#316）验收矩阵「事件上限边界」的外部集成证据：MAX−1 / MAX /
//! MAX+1 精确边界、跨 `write` 片段超限、超限后下一事件恢复、writer 复位后
//! 无残留字节。既有覆盖（`log_event_framing.rs` ④/⑤）钉了默认 1 MiB 上限与
//! 覆盖面；本文件用小上限把三个边界点逐字节钉死。
//!
//! 「retained capacity 有界」由结构保证：超限判定在拷贝/扩容**之前**切
//! Oversize 态（`src/logx.rs` `FileSinkWriter::write`），缓冲字节恒 ≤ 上限，
//! 最终化后清空——本文件以「超限后下一记录完整落盘、无残留」做行为面复核；
//! 容量数值不可经公开面观测（申报：结构论证 + 行为复核，非 alloc 计数）。

#![cfg(feature = "log")]

use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;

use skeleton_infra::logx::{FileSink, FileSinkWriter};
use std_ext::fsx::{TempDir, temp_dir_in};

/// 工作区内临时根（禁系统 TEMP 红线；TempDir RAII 自清）。
fn guard(tag: &str) -> TempDir {
    temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("g40-limit-{tag}-"))
        .expect("temp root under CARGO_TARGET_TMPDIR")
}

/// 根下的文件（按日滚动文件名规则私有，集成侧只按数量/内容断言）。
fn files(root: &Path) -> Vec<std::path::PathBuf> {
    std::fs::read_dir(root)
        .expect("log root readable")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.is_file())
        .collect()
}

/// 根下唯一文件的全部字节。
fn only_file(root: &Path) -> Vec<u8> {
    let mut files = files(root);
    assert_eq!(files.len(), 1, "当日恰一个日志文件");
    std::fs::read(files.remove(0)).expect("log file readable")
}

/// MAX−1 / MAX 落盘、MAX+1 整段丢弃计一次、下一事件照常接收且无残留字节。
#[test]
fn exact_max_boundaries_and_recovery_after_oversize() {
    let scratch = guard("bounds");
    let root = scratch.path().join("logs");
    let sink = Arc::new(
        FileSink::new(&root)
            .expect("root creatable")
            .with_max_event_bytes(8),
    );
    let mut writer = FileSinkWriter::new(Arc::clone(&sink));

    // MAX−1 与 MAX：恰在限内逐字落盘。
    writer.write_all(b"1234567").expect("soft path"); // 7 = MAX−1
    writer.flush().expect("commit MAX-1");
    writer.write_all(b"12345678").expect("soft path"); // 8 = MAX
    writer.flush().expect("commit MAX");

    // MAX+1：整段丢弃（不落半条），计数恰好 +1。
    writer.write_all(b"123456789").expect("soft path"); // 9 = MAX+1
    writer.flush().expect("commit oversize drop");
    assert_eq!(sink.dropped_lines(), 1, "超限恰好计一次丢弃");
    assert_eq!(only_file(&root), b"123456712345678", "超限字节零落盘");

    // 超限后下一事件恢复：writer 复位、无残留（若 Oversize 残留字节泄漏，
    // 这里会拼出 "123456789ok" 之类）。
    writer.write_all(b"ok").expect("soft path");
    writer.flush().expect("commit next");
    assert_eq!(sink.dropped_lines(), 1, "恢复后计数停涨");
    assert_eq!(only_file(&root), b"123456712345678ok", "下一记录完整落盘");
}

/// 跨片段超限：缓冲跨 `write` 片段累计到超限点（边界在片段中间），整段丢弃
/// 恰一次、后续片段不再增长缓冲，writer 复位后下一记录照常。
#[test]
fn cross_fragment_oversize_drops_once_and_writer_recovers() {
    let scratch = guard("fragments");
    let root = scratch.path().join("logs");
    let sink = Arc::new(
        FileSink::new(&root)
            .expect("root creatable")
            .with_max_event_bytes(8),
    );
    let mut writer = FileSinkWriter::new(Arc::clone(&sink));

    // 3 + 3 = 6 ≤ 8；第 3 片段 (+3) 跨过 8 ⇒ 整段 Oversize。
    writer.write_all(b"aaa").expect("soft path");
    writer.write_all(b"bbb").expect("soft path");
    writer.write_all(b"ccc").expect("soft path");
    writer.flush().expect("commit oversize drop");
    assert_eq!(sink.dropped_lines(), 1, "跨片段超限同样恰好计一次");
    assert!(
        files(&root).is_empty(),
        "超限事件零落盘（缓冲前根本不建文件）"
    );

    // 复位后下一记录完整、无前缀残留。
    writer.write_all(b"z").expect("soft path");
    writer.flush().expect("commit next");
    assert_eq!(only_file(&root), b"z", "复位后无残留字节");
    assert_eq!(sink.dropped_lines(), 1);
}
