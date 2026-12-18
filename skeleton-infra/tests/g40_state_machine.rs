//! G40（issue#316）验收矩阵「同实例多线程整记录不交错」的外部集成证据：
//! 单一 `FileSink` 实例、多线程各自持有 `FileSinkWriter` 壳并发提交整事件——
//! 文件必须恰好收到全部记录、逐条完整（无片间混合、无丢失、无重复），
//! `dropped_lines` 恒 0（正常路径零丢弃）。
//!
//! 确定性互锁的双线程版本在 `log_event_framing.rs` ③；本文件用 8 线程 × 50
//! 事件的规模面复核同一不变量（调度窗口更宽，靠记录内容可逆而非时序假设）。
//! 写/刷/半写故障的降级阶梯（Main→Recovery→Stopped、半行不续写）需要私有
//! writer 注入点，钉在 `src/logx.rs` 单元测试（`partial_write_failure_*` /
//! `flush_failure_*` / `recovery_failure_fail_stops_*` /
//! `day_rollover_resets_poisoned_target_*`）；公开面不可注入，外部不复制。

#![cfg(feature = "log")]

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;

use skeleton_infra::logx::FileSink;
use std_ext::fsx::{TempDir, temp_dir_in};

/// 工作区内临时根（禁系统 TEMP 红线；TempDir RAII 自清）。
fn guard(tag: &str) -> TempDir {
    temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("g40-state-{tag}-"))
        .expect("temp root under CARGO_TARGET_TMPDIR")
}

/// 根下唯一文件的全部字节（按日滚动：并发同日恰一个文件）。
fn only_file(root: &Path) -> Vec<u8> {
    let mut files: Vec<_> = std::fs::read_dir(root)
        .expect("log root readable")
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.is_file())
        .collect();
    assert_eq!(files.len(), 1, "同实例并发写同日：恰一个当日文件");
    std::fs::read(files.remove(0)).expect("log file readable")
}

/// 8 线程 × 50 事件：每线程每事件经 `write_all`（整段缓冲）+ `flush`（显式
/// 提交一条记录）——记录边界 = 提交边界，文件逐条可逆。
#[test]
fn same_instance_concurrent_writers_never_interleave_records() {
    const THREADS: usize = 8;
    const EVENTS: usize = 50;
    let scratch = guard("concurrent");
    let root = scratch.path().join("logs");
    let sink = Arc::new(FileSink::new(&root).expect("root creatable"));

    std::thread::scope(|scope| {
        for t in 0..THREADS {
            let sink = Arc::clone(&sink);
            scope.spawn(move || {
                let mut writer = skeleton_infra::logx::FileSinkWriter::new(Arc::clone(&sink));
                for e in 0..EVENTS {
                    // 定宽记录：字节序还原即无混合（长度恒定 ⇒ 任何片间插写都会
                    // 破坏行形，直接判红）。
                    let line = format!("t{t:02}-e{e:03}\n");
                    writer.write_all(line.as_bytes()).expect("soft path");
                    writer.flush().expect("explicit commit per record");
                }
            });
        }
    });

    assert_eq!(sink.dropped_lines(), 0, "正常路径零丢弃");
    let raw = only_file(&root);
    let mut seen = BTreeSet::new();
    let mut count = 0;
    for line in raw.split(|b| *b == b'\n') {
        if line.is_empty() {
            continue; // 末行换行尾巴
        }
        count += 1;
        let text = std::str::from_utf8(line).expect("records are ASCII");
        // 记录形 `t{XX}-e{YYY}`（8 字符，换行已由 split 剥除）。
        assert!(
            text.len() == 8
                && text.starts_with('t')
                && text.as_bytes()[1..3].iter().all(|b| b.is_ascii_digit())
                && text.as_bytes()[3] == b'-'
                && text.as_bytes()[4] == b'e'
                && text.as_bytes()[5..8].iter().all(|b| b.is_ascii_digit()),
            "记录被混写/截断：{text:?}"
        );
        assert!(seen.insert(text.to_string()), "重复记录：{text:?}");
    }
    assert_eq!(count, THREADS * EVENTS, "恰好全部记录落盘");
    for t in 0..THREADS {
        for e in 0..EVENTS {
            let line = format!("t{t:02}-e{e:03}");
            assert!(seen.contains(&line), "记录丢失：{line}");
        }
    }
}
