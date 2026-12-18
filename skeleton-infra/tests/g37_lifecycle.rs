#![cfg(feature = "journal")]
//! G37-D1（issue #313）单写者读写生命周期协议验收。
//!
//! 契约（`src/journal.rs` 模块 rustdoc「在线协议与资源模型」节）：活动 writer
//! 期间外部 reader（[`Journal::replay`]/[`Journal::restore_stream`] 每次调用新开
//! 只读句柄）只 **best-effort** 观察已 flush 前缀；在线一致读的标准序 =
//! 停止准入 → 排空在途 → flush 成功 → drop writer → reopen/read。
//!
//! 分工不重做：崩溃丢缓冲分界（`mem::forget`）归 `journal_recovery.rs`
//! `jr246_replay_never_observes_unflushed_partial_writes`；跨句柄缓冲可见性的
//! 端口面归 `journal_port.rs` `port_append_is_buffered_until_flush`；同句柄
//! replay×append×flush 交错归 `journal_interleave_matrix.rs` `j2`。本文件钉协议
//! 的生命周期组合面：活动 writer 下的双读面（replay 全量 / restore_stream 快照
//! 扫描）flush 前缀可见性、标准序端到端、干净 drop 落缓冲对照。

use serde::{Deserialize, Serialize};
use skeleton_infra::journal::{Journal, JsonlJournal};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Act {
    id: u64,
    label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct St {
    count: u64,
}

fn act(id: u64) -> Act {
    Act {
        id,
        label: "a".into(),
    }
}

/// 用例独享临时目录（crate 构建目录内，禁系统 TEMP）：进程 id + 进程内序号隔离；
/// 清理归 [`CaseDir`] 的 Drop（含 panic 路径）。同 journal_recovery 惯例。
fn case_dir(name: &str) -> CaseDir {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target-iso/journal-tests")
        .join(format!("{name}-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); // 同 pid 重跑残留清理
    std::fs::create_dir_all(&dir).unwrap();
    CaseDir(dir)
}

static SEQ: AtomicUsize = AtomicUsize::new(0);

struct CaseDir(PathBuf);

impl std::ops::Deref for CaseDir {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Drop for CaseDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// replay 全量收集（测试便捷面：runner 内已 flush，Corrupt 不预期）。
fn replay_all(j: &JsonlJournal<Act, St>) -> Vec<Act> {
    j.replay().unwrap().map(Result::unwrap).collect()
}

/// 活动 writer 期间外部 reader 只 best-effort 观察已 flush 前缀：双读面
/// （replay 全量 + restore_stream 快照扫描）在 flush 前后各观察一次。
#[test]
fn g1_active_writer_reader_sees_only_flushed_prefix() {
    let dir = case_dir("g37-lifecycle-active-reader");
    let path = dir.join("j.jsonl");
    let mut writer = JsonlJournal::<Act, St>::create(&path).unwrap();

    // flush 前：两条读面一致只见空前缀（版本头之后的零记录）。
    {
        let reader = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        assert!(replay_all(&reader).is_empty(), "flush 前 replay 只见空前缀");
        assert!(
            reader.restore_stream().unwrap().is_none(),
            "flush 前快照扫描不见快照行"
        );
    }

    writer.append_action(&act(1)).unwrap();
    writer.append_action(&act(2)).unwrap();
    // 仍未 flush：reader 保持空前缀（缓冲对独立句柄不可见）。
    {
        let reader = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        assert!(replay_all(&reader).is_empty());
    }

    writer.flush().unwrap();
    // flush 后：reader 见精确已 flush 前缀（writer 仍活动=best-effort 面成立）。
    {
        let reader = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        assert_eq!(replay_all(&reader), vec![act(1), act(2)]);
    }

    // writer 继续写（不 flush）：reader 冻结在已 flush 前缀——写侧缓冲不越权可见。
    writer.append_action(&act(3)).unwrap();
    {
        let reader = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        assert_eq!(replay_all(&reader), vec![act(1), act(2)]);
    }

    // 快照行即写即刷：append_snapshot 后（快照含 flush）reader 快照扫描立刻可见。
    writer.append_snapshot(&St { count: 3 }).unwrap();
    {
        let reader = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        let (snap, replay) = reader.restore_stream().unwrap().unwrap();
        assert_eq!(snap, St { count: 3 });
        let inc: Vec<Act> = replay.map(Result::unwrap).collect();
        assert!(inc.is_empty(), "快照后无增量");
    }
}

/// 标准推荐生命周期端到端：停止准入 → 排空在途 → flush 成功 → drop writer →
/// reopen/read（在线一致读唯一安全序）；随后写侧重开续写再走一遍同序。
#[test]
fn g2_recommended_lifecycle_flush_drop_reopen_read() {
    let dir = case_dir("g37-lifecycle-standard-order");
    let path = dir.join("j.jsonl");
    let expected: Vec<Act> = (0..5).map(act).collect();
    {
        // 停止准入+排空在途在单写者测试里=写循环结束后不再 append；flush 成功
        // 是一致读的持久闸门（Ok 才允许放 reader 进场）。
        let mut writer = JsonlJournal::<Act, St>::create(&path).unwrap();
        for a in &expected {
            writer.append_action(a).unwrap();
        }
        writer.flush().unwrap();
        // drop writer：协议规定的 reader 进场前置（先 drop 再 open）。
    }
    // reader 进场：全量精确一致视图。
    let reader = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    assert_eq!(replay_all(&reader), expected);
    drop(reader);

    // 写侧重开续写，再走一遍标准序；reader 二次进场见完整前缀。
    let late: Vec<Act> = (5..8).map(act).collect();
    {
        let mut writer = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        for a in &late {
            writer.append_action(a).unwrap();
        }
        writer.flush().unwrap();
    }
    let reader = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let mut all = expected.clone();
    all.extend(late);
    assert_eq!(replay_all(&reader), all);
}

/// 干净 drop 兜底对照：未 flush 的缓冲在 drop 时交给 OS（重开可见）——这是
/// 「重开可见」而非持久承诺；持久闸门只有 flush Ok（崩溃面丢缓冲归
/// journal_recovery 的 mem::forget 用例，此处不重做）。
#[test]
fn g3_clean_drop_hands_buffer_to_os_reopen_visible() {
    let dir = case_dir("g37-lifecycle-clean-drop");
    let path = dir.join("j.jsonl");
    {
        let mut writer = JsonlJournal::<Act, St>::create(&path).unwrap();
        writer.append_action(&act(1)).unwrap();
        writer.append_action(&act(2)).unwrap();
        // 刻意不 flush：干净 drop 由 BufWriter 兜底写出（OS 页缓存面）。
    }
    let reader = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    assert_eq!(
        replay_all(&reader),
        vec![act(1), act(2)],
        "干净 drop 后重开可见缓冲内容（非持久承诺的对照面）"
    );
}
