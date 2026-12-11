//! 账本崩溃恢复/发布耐久公开面契约（issue #246）。
//!
//! 覆盖**不需要 IO 注入**的公开契约：恢复幂等与续写、崩溃残尾只裁未终结后缀、
//! 换行结尾的畸形/非法 UTF-8/超限记录=硬错误（恢复不静默扩权）、回放不观察未
//! flush 的部分写入、上限算术边界、空/纯头文件、发布后零临时残留（Windows 弱
//! 保证面）。需要注入 IO 失败的矩阵（truncate/truncate-sync/create 五边界/
//! publish-link/publish-sync-dir）在 `src/journal.rs` 的 lib 单测里（`cfg(test)`
//! 注入点；集成测试编的是非 `cfg(test)` lib，无注入能力）。

#![cfg(feature = "journal")]

use serde::{Deserialize, Serialize};
use skeleton_infra::journal::{
    DEFAULT_MAX_RECORD_BYTES, Journal, JournalError, JsonlJournal, ReplayError,
};
use std::io::Write as _;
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
/// 清理归 [`CaseDir`] 的 Drop（含 panic 路径）。同 journal_hardening 惯例。
fn case_dir(name: &str) -> CaseDir {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target-iso/journal-recovery")
        .join(format!("{name}-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    CaseDir(dir)
}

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

/// 手写账本夹具：Unix 上收紧到 `0600`（`open` 拒 group/other 可读的已有文件，#181）。
fn write_private(path: &Path, body: &[u8]) {
    std::fs::write(path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;

        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

/// 模拟崩溃残尾：绕过账本 API 直接向文件尾追加未终结字节。
fn append_raw(path: &Path, bytes: &[u8]) {
    let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(bytes).unwrap();
    f.flush().unwrap();
}

/// 恢复端到端：flush 后崩溃残尾 → open 恢复出精确已持久前缀 → 续写 → 再恢复。
#[test]
fn jr246_recovery_end_to_end_exact_prefix_then_resume() {
    let dir = case_dir("recovery-e2e");
    let path = dir.join("j.jsonl");
    let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
    j.append_action(&act(1)).unwrap();
    j.append_action(&act(2)).unwrap();
    j.flush().unwrap();
    drop(j);
    // 崩溃残尾：写到一半的 action（无终止换行）。
    append_raw(&path, b"{\"t\":\"a\",\"id\":3,\"la");
    let mut j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
    assert_eq!(got, vec![act(1), act(2)], "残尾豁免=精确已持久前缀");
    // 恢复后续写落在新文件尾，重开精确可见。
    j.append_action(&act(4)).unwrap();
    j.flush().unwrap();
    drop(j);
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
    assert_eq!(got, vec![act(1), act(2), act(4)]);
}

/// 重复恢复幂等：3 轮重开读数恒等，文件字节在首轮恢复后冻结。
#[test]
fn jr246_repeated_recovery_is_idempotent() {
    let dir = case_dir("recovery-idem");
    let path = dir.join("j.jsonl");
    let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
    j.append_action(&act(1)).unwrap();
    j.flush().unwrap();
    drop(j);
    append_raw(&path, b"garbage-tail");
    let mut j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    j.append_action(&act(2)).unwrap();
    j.flush().unwrap();
    drop(j);
    let frozen = std::fs::read(&path).unwrap();
    for _ in 0..3 {
        let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        let got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
        assert_eq!(got, vec![act(1), act(2)]);
        assert_eq!(std::fs::read(&path).unwrap(), frozen, "恢复后文件冻结");
    }
}

/// 回放不观察未 flush 的部分写入：进程崩溃面用 `mem::forget` 模拟（缓冲不落盘），
/// 重开只见已 flush 前缀。
#[test]
fn jr246_replay_never_observes_unflushed_partial_writes() {
    let dir = case_dir("unflushed");
    let path = dir.join("j.jsonl");
    let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
    j.append_action(&act(1)).unwrap();
    j.flush().unwrap();
    j.append_action(&act(2)).unwrap(); // 仅缓冲接受，未 flush
    std::mem::forget(j); // 进程崩溃：缓冲随进程蒸发
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
    assert_eq!(got, vec![act(1)], "未 flush 的记录不得作为已提交出现");
}

/// 换行结尾的完整畸形记录=硬错误：open 不动文件字节，回放 fail-closed 带行号。
#[test]
fn jr246_complete_malformed_line_is_hard_error() {
    let dir = case_dir("mid-corrupt");
    let path = dir.join("j.jsonl");
    let mut body = b"{\"v\":1}\n{\"t\":\"a\",\"id\":1,\"label\":\"a\"}\n".to_vec();
    body.extend_from_slice(b"not-json\n{\"t\":\"a\",\"id\":2,\"label\":\"b\"}\n");
    write_private(&path, &body);
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    assert_eq!(
        std::fs::read(&path).unwrap(),
        body,
        "恢复不得静默截断中段损坏"
    );
    match j.replay().unwrap().find_map(Result::err) {
        Some(ReplayError::Corrupt { line: 3, .. }) => {}
        other => panic!("expected Corrupt(line 3), got {other:?}"),
    }
}

/// 换行结尾的非法 UTF-8 完整行=硬错误（Corrupt line 3），不截断不跳过。
#[test]
fn jr246_invalid_utf8_complete_line_is_hard_error() {
    let dir = case_dir("bad-utf8");
    let path = dir.join("j.jsonl");
    let mut body = b"{\"v\":1}\n{\"t\":\"a\",\"id\":1,\"label\":\"a\"}\n".to_vec();
    body.extend_from_slice(&[0xFF, 0xFE, b'\n']);
    write_private(&path, &body);
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), body, "不得静默截断");
    match j.replay().unwrap().find_map(Result::err) {
        Some(ReplayError::Corrupt { line: 3, .. }) => {}
        other => panic!("expected Corrupt(line 3), got {other:?}"),
    }
}

/// 换行结尾的超限完整行：open 不截断，回放 `RecordTooLarge` 带物理行号。
#[test]
fn jr246_oversized_complete_line_is_hard_error_not_truncated() {
    let dir = case_dir("oversize-read");
    let path = dir.join("j.jsonl");
    let mut j = JsonlJournal::<Act, St>::create_with_limit(&path, 64).unwrap();
    j.append_action(&act(1)).unwrap();
    j.flush().unwrap();
    drop(j);
    let mut body = std::fs::read(&path).unwrap();
    body.extend_from_slice(format!("\"{}\"\n", "x".repeat(80)).as_bytes());
    write_private(&path, &body);
    let size_before = std::fs::metadata(&path).unwrap().len();
    let j = JsonlJournal::<Act, St>::open_with_limit(&path, 1, 64).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().len(), size_before);
    match j.replay().unwrap().find_map(Result::err) {
        Some(ReplayError::RecordTooLarge { line: 3, limit: 64 }) => {}
        other => panic!("expected RecordTooLarge(line 3, 64), got {other:?}"),
    }
}

/// 上限算术边界：上限小于头行（8B）⇒ create 立即拒；上限恰好等于头行 ⇒ 可建。
#[test]
fn jr246_limit_arithmetic_boundaries() {
    let dir = case_dir("limit-arith");
    let path = dir.join("too-small.jsonl");
    match JsonlJournal::<Act, St>::create_with_limit(&path, 7) {
        Err(JournalError::RecordTooLarge {
            line: None,
            limit: 7,
        }) => {}
        other => panic!("expected RecordTooLarge(None, 7), got {other:?}"),
    }
    assert!(!path.exists(), "拒绝后不留文件");
    let path = dir.join("exact-header.jsonl");
    let j = JsonlJournal::<Act, St>::create_with_limit(&path, 8).unwrap();
    drop(j);
    JsonlJournal::<Act, St>::open_with_limit(&path, 1, 8).unwrap();
    let _ = DEFAULT_MAX_RECORD_BYTES;
}

/// 空文件/崩溃截断的头行 ⇒ `HeaderUnterminated`；纯头行账本 ⇒ 可挂载零记录。
#[test]
fn jr246_empty_and_header_only_files() {
    let dir = case_dir("empty-header");
    let path = dir.join("empty.jsonl");
    write_private(&path, b"");
    match JsonlJournal::<Act, St>::open(&path, 1) {
        Err(JournalError::HeaderUnterminated) => {}
        other => panic!("expected HeaderUnterminated, got {other:?}"),
    }
    let path = dir.join("header-only.jsonl");
    write_private(&path, b"{\"v\":1}\n");
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    assert_eq!(j.replay().unwrap().count(), 0);
}

/// 发布后零临时残留：create 成功 ⇒ 目录里只有账本本身（无 `.tmp` 孤儿——Windows
/// 上打开着的句柄删不掉临时名，发布协议必须句柄退场后再删）。所有平台同判。
#[test]
fn jr246_publish_leaves_no_temp_orphan() {
    let dir = case_dir("no-orphan");
    let path = dir.join("j.jsonl");
    let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
    j.append_action(&act(1)).unwrap();
    j.flush().unwrap();
    drop(j);
    let entries: Vec<String> = std::fs::read_dir(&*dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["j.jsonl"], "目录零残留：{entries:?}");
}
