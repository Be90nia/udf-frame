#![cfg(feature = "journal")]
//! G37 Journal P0 独立验收（#246 承诺 × 当前 main；issue #335 A.1）。
//!
//! #246 的 IO 故障注入矩阵落在 lib 单测（`cfg(test)` 注入点——集成测试编的是非
//! `cfg(test)` lib，钩子不可达）。本文件以公开面补集成层证据：
//! ① 正常关机（无显式 flush 的干净 drop）缓冲落 OS 可见；
//! ② 真实进程 kill（g32 子进程模式）丢且只丢未 flush 缓冲；
//! ③ 数据区无任何换行的残尾恢复（截断臂补洞：find_last_newline 落头行 `\n` 兜底）；
//! ④ 父目录丢失 fail-visible 零产物。
//! 磁盘满臂：真实盘满在 CI 不可复现（产品码 fault 模块同定位）——语义等价证据
//! = lib 单测注入 write/flush/sync 失败 poison 面（本单验收运行在案，见台账）。

use serde::{Deserialize, Serialize};
use skeleton_infra::journal::{Journal, JournalError, JsonlJournal};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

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

/// 行字节（与写侧 tagged_line 平铺序一致：`{"t":"a",...}` + 终止换行）。
fn action_line(id: u64) -> Vec<u8> {
    format!("{{\"t\":\"a\",\"id\":{id},\"label\":\"a\"}}\n").into_bytes()
}

/// 账本期望字节 = 头行 + 逐条 action 行。
fn ledger_bytes(ids: &[u64]) -> Vec<u8> {
    let mut v = b"{\"v\":1}\n".to_vec();
    for id in ids {
        v.extend_from_slice(&action_line(*id));
    }
    v
}

/// 用例独享临时目录（crate 构建目录内，禁系统 TEMP）：进程 id + 进程内序号隔离；
/// 清理归 [`CaseDir`] 的 Drop（含 panic 路径）。同 journal_recovery 惯例。
fn case_dir(name: &str) -> CaseDir {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target-iso/journal-tests")
        .join(format!("{name}-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); // 同 pid 重跑残留清理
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

/// 模拟崩溃残尾：绕过账本 API 直接向文件尾追加未终结字节。
fn append_raw(path: &Path, bytes: &[u8]) {
    let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    f.write_all(bytes).unwrap();
    f.flush().unwrap();
}

// ── 崩溃恢复矩阵①：正常关机（无显式 flush 的干净 drop） ─────────────────────

/// 模块注契约「干净 drop 会把缓冲写进 OS（重开可见）」的集成面钉死：flush 后
/// 接受两条仅缓冲记录，drop（无 flush），重开=全量精确可见且字节级无残尾形态。
#[test]
fn g37_clean_drop_without_flush_is_visible_on_reopen() {
    let dir = case_dir("normal-shutdown-noflush");
    let path = dir.join("j.jsonl");
    {
        let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
        j.append_action(&act(1)).unwrap();
        j.flush().unwrap();
        j.append_action(&act(2)).unwrap(); // 仅缓冲接受
        j.append_action(&act(3)).unwrap(); // 仅缓冲接受
        // 正常关机：drop（无显式 flush）
    }
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
    assert_eq!(
        got,
        vec![act(1), act(2), act(3)],
        "干净 drop=缓冲落盘，重开全可见"
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        ledger_bytes(&[1, 2, 3]),
        "字节级：逐行换行终止，无残尾形态"
    );
}

// ── 崩溃恢复矩阵②：kill（真实进程终止，g32 子进程模式） ────────────────────

const KILL_CHILD_ENV: &str = "UDF_G37_KILL_CHILD";
const KILL_DIR_ENV: &str = "UDF_G37_KILL_DIR";
const KILL_CHILD_TEST: &str = "g37_kill_child_flushes_prefix_buffers_tail_then_parks";
const CHILD_DEADLINE: Duration = Duration::from_secs(30);

/// 子进程现场：flush 前缀 → 缓冲第 3 条 → `mem::forget` 封死 drop 落盘路径
/// （先 forget 再发就绪信号，消除「kill 迟到 × drop 兜底」竞窗）→ 停车待 kill。
#[test]
fn g37_kill_child_flushes_prefix_buffers_tail_then_parks() {
    if std::env::var_os(KILL_CHILD_ENV).is_none() {
        return;
    }
    let dir = PathBuf::from(std::env::var_os(KILL_DIR_ENV).expect("KILL_DIR_ENV"));
    let path = dir.join("j.jsonl");
    let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
    j.append_action(&act(1)).unwrap();
    j.append_action(&act(2)).unwrap();
    j.flush().unwrap();
    j.append_action(&act(3)).unwrap(); // 仅缓冲：kill 必须丢它
    std::mem::forget(j);
    std::fs::write(dir.join("ready"), b"1").unwrap();
    loop {
        std::thread::park();
    }
}

/// kill 臂：父进程孵化子进程 → 就绪握手 → kill → 重开断言「已 flush 前缀精确
/// 可见、缓冲记录零字节出现、无残尾」。比 mem::forget 模拟强：真实进程终止下
/// 无任何 Drop 兜底路径可把缓冲送进 OS。
#[test]
fn g37_process_kill_keeps_exact_flushed_prefix_drops_buffered_tail() {
    if std::env::var_os(KILL_CHILD_ENV).is_some() {
        return;
    }
    let dir = case_dir("kill-matrix");
    let path = dir.join("j.jsonl");
    let exe = std::env::current_exe().expect("current_exe");
    let mut child = std::process::Command::new(exe)
        .args(["--exact", KILL_CHILD_TEST, "--nocapture"])
        .env(KILL_CHILD_ENV, "1")
        .env(KILL_DIR_ENV, &*dir)
        .spawn()
        .expect("spawn 子进程测试二进制");
    let ready = dir.join("ready");
    let deadline = Instant::now() + CHILD_DEADLINE;
    while !ready.exists() {
        assert!(
            Instant::now() < deadline,
            "子进程 {CHILD_DEADLINE:?} 内未就绪"
        );
        if let Some(status) = child.try_wait().expect("try_wait") {
            panic!("子进程就绪前提前退出（子进程现场崩溃）: {status:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill().expect("kill 子进程");
    let status = child.wait().expect("wait 子进程");
    assert!(
        !status.success(),
        "子进程必须是 kill 的非正常终止（premise），实际 {status:?}"
    );
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
    assert_eq!(
        got,
        vec![act(1), act(2)],
        "kill 后=精确已 flush 前缀，缓冲记录不得出现"
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        ledger_bytes(&[1, 2]),
        "缓冲记录零字节落盘（无残尾形态）"
    );
}

// ── 崩溃恢复矩阵③：截断臂补洞（数据区无任何换行） ──────────────────────────

/// 写一半断电的最深形态：数据区连一个换行都没有（首条记录没写完就断电）。
/// 残尾扫描必须落回头行自身的 `\n` 兜底——整段数据区按残尾截断，唯一完整记录
/// （无）之外零残留；恢复后续写精确落在截断点（字节级无粘连）。
#[test]
fn g37_recovery_truncates_entire_data_region_when_no_data_newline() {
    let dir = case_dir("tail-whole-data-region");
    let path = dir.join("j.jsonl");
    let flushed: Vec<u8> = {
        let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
        j.append_action(&act(1)).unwrap();
        j.flush().unwrap();
        drop(j);
        std::fs::read(&path).unwrap()
    };
    append_raw(&path, b"{\"t\":\"a\",\"id\":2,\"la");
    {
        let mut j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        let got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
        assert_eq!(got, vec![act(1)], "数据区无换行=整段残尾，精确保留完整前缀");
        j.append_action(&act(2)).unwrap();
        j.flush().unwrap();
    }
    let mut expected = flushed;
    expected.extend_from_slice(&action_line(2));
    assert_eq!(
        std::fs::read(&path).unwrap(),
        expected,
        "恢复续写无粘连（新记录落在截断点）"
    );
}

// ── 崩溃恢复矩阵④：发布面（父目录丢失） ────────────────────────────────────

/// create 进不存在目录 ⇒ Err(kind=NotFound 原样保留)、不代建父目录、目标与
/// 临时零产物；open 同路径同形态（读写两侧 fail-visible）。
#[test]
fn g37_create_into_missing_parent_dir_fails_without_artifacts() {
    let dir = case_dir("missing-parent");
    let path = dir.join("no-such-sub").join("j.jsonl");
    match JsonlJournal::<Act, St>::create(&path) {
        Err(JournalError::Io { path: p, source }) => {
            assert_eq!(p, path);
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("expected Io(NotFound), got {other:?}"),
    }
    assert!(!dir.join("no-such-sub").exists(), "create 不得代建父目录");
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 0, "零产物");
    match JsonlJournal::<Act, St>::open(&path, 1) {
        Err(JournalError::Io { source, .. }) => {
            assert_eq!(source.kind(), std::io::ErrorKind::NotFound);
        }
        other => panic!("expected Io(NotFound), got {other:?}"),
    }
}
