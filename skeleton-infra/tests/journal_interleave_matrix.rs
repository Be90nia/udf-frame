#![cfg(feature = "journal")]
//! G37（GH #267 批次 B）JSONL 账本 append×flush×snapshot×crash×reopen 交错矩阵。
//!
//! 只补缺口不重做：恢复事务/发布耐久契约归 #246（`journal_recovery.rs`），上限/
//! 权限/形状加固归 #217 系（`journal_hardening.rs`），端口三态与跨句柄缓冲可见性
//! 归 `journal_port.rs`——本文件钉它们没钉的格子：
//!
//! ① append×BufWriter 溢出边界 × crash：缓冲越过 64 KiB 容量时**整缓冲**溢出落盘
//!    ——OS 只见完整记录，边界记录仍在缓冲（crash 丢）；重开重放=精确溢出前缀，
//!    恢复后文件冻结、可续写（单写者进程内，读侧可见性的溢出粒度面）；
//! ② 同句柄 replay×append×flush 交错：replay 每次重开文件读——可见面=已 flush
//!    前缀；干净 drop 把缓冲写进 OS（重开可见）。「append(缓冲)→replay(空)→
//!    flush→replay(见)」四步各有一格；
//! ③ snapshot×flush×crash：`append_snapshot` 前置 flush 把**缓冲中的 action**
//!    带到持久点（快照行恒落在全部已接受 action 之后），后置 flush 让快照行自身
//!    即刻可见——crash 后重开=FromSnapshot 且缓冲 action 不丢；
//! ④ 并发 append×flush 交错（单写者经 Mutex 编排的文档口径）：4 写者 × 1 flusher
//!    交错，重开读数=精确多重集 + 每写者子序列保序——交错不损记录、不损行边界。
//!
//! 确定性纪律：交错全靠构造序与句柄生命周期（mem::forget=进程崩溃模拟），并发格
//! 的等待一律有界（1ms 轮询 + 5s 墙钟上限，同 `fx.rs` 单元测试 wait_idle 先例），
//! 禁 sleep 定时猜竞态。`WRITE_BUF`（64 KiB）是 crate 私有，外部测试按值镜像——
//! 容量变更会让本文件的溢出断言变红（同 `audit_dispatch_delivery.rs` 镜像先例）。

use serde::{Deserialize, Serialize};
use skeleton::JournalPort;
use skeleton_infra::journal::{Journal, JsonlJournal};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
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

/// 用例独享临时目录（crate 构建目录内，禁系统 TEMP）：进程 id + 进程内序号隔离；
/// 清理归 [`CaseDir`] 的 Drop（含 panic 路径）。同 journal_recovery 惯例。
fn case_dir(name: &str) -> CaseDir {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target-iso/journal-interleave")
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

/// 单条 action 行的精确字节形状（serde 结构体字段序 = 声明序 id,label；tag 平铺置首）。
fn line_of(id: u64) -> String {
    format!("{{\"t\":\"a\",\"id\":{id},\"label\":\"a\"}}\n")
}

/// ① append×BufWriter 溢出边界×crash：溢出粒度=整缓冲（完整记录），边界记录留缓冲。
///
/// 逐条 append 直到首次溢出（OS 文件尺寸从纯头行增长），断言：
/// - 首次溢出发生在镜像算术预言的第 `CAP/line+1` 条 append（64 KiB 容量、严格 > 判据）；
/// - OS 前缀=精确 `CAP/line` 条**完整**记录（无残行——BufWriter 溢出先刷整缓冲）；
/// - crash（mem::forget）后重开：重放=恰这批记录；再追加若干条（只进缓冲）再 crash，
///   读数冻结——恢复只认 OS 已见前缀；
/// - 恢复后续写落新尾、flush 后重开精确可见。
#[test]
fn j1_spill_boundary_keeps_whole_records_crash_drops_buffered_tail() {
    const MIRRORED_WRITE_BUF: usize = 64 * 1024; // 镜像 crate 私有 WRITE_BUF
    let dir = case_dir("spill-crash");
    let path = dir.join("j.jsonl");
    let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();

    // 定宽 id（10⁶ 基，全程 7 位）：行长恒定是容量算术预言的前提（id 升位会让
    // 「等长行」假设失效——首个变长 id 即偏离预言）。
    const ID_BASE: u64 = 1_000_000;
    let line_len = line_of(ID_BASE).len();
    let expected_spill_at = MIRRORED_WRITE_BUF / line_len + 1;
    // 逐条 append 直到 OS 首次增长（首次溢出）；计数对齐镜像算术预言。
    let mut spilled_at = 0usize;
    for k in 0u64.. {
        let id = ID_BASE + k;
        j.append_action(&act(id)).unwrap();
        if std::fs::metadata(&path).unwrap().len() > 8 {
            spilled_at = k as usize + 1;
            break;
        }
    }
    assert_eq!(
        spilled_at, expected_spill_at,
        "首次溢出位置=容量算术预言（镜像 WRITE_BUF，容量变更时本断言红）"
    );
    // OS 前缀=完整记录前缀：尺寸=头行 + (spilled_at-1) 条整行，无残行。
    assert_eq!(
        std::fs::metadata(&path).unwrap().len() as usize,
        8 + (spilled_at - 1) * line_len,
        "溢出粒度=整缓冲：OS 只见完整记录，边界记录仍在缓冲"
    );
    // 继续追加若干条：全部进缓冲，OS 不动。
    for id in (ID_BASE + spilled_at as u64)..=(ID_BASE + spilled_at as u64 + 4) {
        j.append_action(&act(id)).unwrap();
    }
    assert_eq!(
        std::fs::metadata(&path).unwrap().len() as usize,
        8 + (spilled_at - 1) * line_len,
        "未溢出的缓冲追加不改 OS 可见面"
    );
    // crash：缓冲随进程蒸发；重开=精确 OS 前缀（溢出触发的边界记录留缓冲，不复活）。
    let expected: Vec<Act> = (0..spilled_at as u64 - 1)
        .map(|k| act(ID_BASE + k))
        .collect();
    std::mem::forget(j);
    {
        let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        let got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
        assert_eq!(got, expected, "crash 后重放=精确溢出前缀（缓冲尾不复活）");
    }
    // 恢复幂等：文件冻结，重开读数恒等。
    let frozen = std::fs::read(&path).unwrap();
    {
        let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        let got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
        assert_eq!(got, expected, "重复重开读数恒等");
        assert_eq!(std::fs::read(&path).unwrap(), frozen, "恢复后文件冻结");
        // 恢复后续写：落新文件尾，flush 后重开精确可见。
        let mut j = j;
        j.append_action(&act(2_000_001)).unwrap();
        j.flush().unwrap();
        drop(j);
    }
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let mut got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
    assert_eq!(got.pop(), Some(act(2_000_001)), "恢复后续写精确可见");
    assert_eq!(got, expected, "前缀不受续写影响");
}

/// ② 同句柄 replay×append×flush 交错：可见面=已 flush 前缀；干净 drop 落缓冲。
#[test]
fn j2_same_handle_replay_interleaves_with_append_and_flush() {
    let dir = case_dir("same-handle");
    let path = dir.join("j.jsonl");
    let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
    let read = |j: &JsonlJournal<Act, St>| -> Vec<Act> {
        j.replay().unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(read(&j), vec![], "纯头行账本：重放零记录");
    j.append_action(&act(1)).unwrap();
    assert_eq!(
        read(&j),
        vec![],
        "缓冲接受≠读侧可见（同句柄 replay 读文件）"
    );
    j.flush().unwrap();
    assert_eq!(read(&j), vec![act(1)], "flush 点=读侧可见点");
    j.append_action(&act(2)).unwrap();
    assert_eq!(read(&j), vec![act(1)], "flush 后的缓冲 append 不可见");
    j.flush().unwrap();
    assert_eq!(read(&j), vec![act(1), act(2)], "第二次 flush 扩大可见前缀");
    drop(j); // 干净 drop：缓冲空（已 flush），重开读数不变
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    assert_eq!(
        j.replay().unwrap().map(Result::unwrap).collect::<Vec<_>>(),
        vec![act(1), act(2)],
        "重开读数与句柄内读数一致"
    );
}

/// ③ snapshot×flush×crash：前置 flush 把缓冲 action 带到持久点；快照行即写即刷。
#[test]
fn j3_snapshot_flush_carries_buffered_actions_and_survives_crash() {
    let dir = case_dir("snapshot-crash");
    let path = dir.join("j.jsonl");
    let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
    // a1 仅缓冲接受（未 flush）——它的持久化只能靠 snapshot 的前置 flush。
    j.append_action(&act(1)).unwrap();
    <JsonlJournal<Act, St> as JournalPort<Act>>::persist_snapshot(&mut j, &St { count: 7 })
        .unwrap();
    // crash：此后无任何显式 flush——缓冲里没有剩余物（前置+后置 flush 已落全部）。
    std::mem::forget(j);
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    // 端口三态面：FromSnapshot(快照态) + 空 tail。
    match <JsonlJournal<Act, St> as JournalPort<Act>>::restore(&j).unwrap() {
        skeleton::Restore::FromSnapshot(state, tail) => {
            assert_eq!(state, St { count: 7 }, "快照态精确恢复");
            assert_eq!(tail, vec![], "快照后无增量（缓冲已随前置 flush 落盘）");
        }
        other => panic!("expected FromSnapshot, got {other:?}"),
    }
    // 逐条回放面：被快照前置 flush 携带过持久点的 a1 不因 crash 丢失。
    assert_eq!(
        j.replay().unwrap().map(Result::unwrap).collect::<Vec<_>>(),
        vec![act(1)],
        "快照前置 flush=缓冲 action 的持久点（crash 不丢）"
    );
}

/// ④ 并发 append×flush 交错（Mutex 单写者编排）：重开读数=精确多重集 + 每写者子序列保序。
#[test]
fn j4_concurrent_append_flush_interleave_preserves_records_and_order() {
    const WRITERS: usize = 4;
    const PER_WRITER: u64 = 40;
    let dir = case_dir("concurrent-append-flush");
    let path = dir.join("j.jsonl");
    let j = Arc::new(Mutex::new(JsonlJournal::<Act, St>::create(&path).unwrap()));
    let done = Arc::new(AtomicUsize::new(0));
    let flush_failed = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::new();
    for tid in 0..WRITERS as u64 {
        let j = Arc::clone(&j);
        let done = Arc::clone(&done);
        handles.push(std::thread::spawn(move || {
            for seq in 0..PER_WRITER {
                j.lock()
                    .unwrap()
                    .append_action(&act(tid * 1000 + seq))
                    .unwrap();
            }
            done.fetch_add(1, Ordering::SeqCst);
        }));
    }
    // flusher 与写者交错（1ms 节流防热旋；退出条件=全部写者完工）。
    let flusher = {
        let j = Arc::clone(&j);
        let done = Arc::clone(&done);
        let failed = Arc::clone(&flush_failed);
        std::thread::spawn(move || {
            while done.load(Ordering::SeqCst) < WRITERS {
                if JsonlJournal::flush(&mut j.lock().unwrap()).is_err() {
                    failed.fetch_add(1, Ordering::SeqCst);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        })
    };
    // 有界等待：5s 墙钟上限（1ms 轮询），超限即红不挂死（wait_idle 先例）。
    let started = Instant::now();
    while done.load(Ordering::SeqCst) < WRITERS {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "写者 5s 内未完工（有界等待护栏）"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    for h in handles {
        h.join().unwrap();
    }
    flusher.join().unwrap();
    assert_eq!(
        flush_failed.load(Ordering::SeqCst),
        0,
        "交错期 flush 无失败"
    );
    // 收尾持久化并重开：精确多重集 + 每写者子序列保序。
    JsonlJournal::flush(&mut j.lock().unwrap()).unwrap();
    drop(Arc::try_unwrap(j).unwrap()); // 干净 drop 落缓冲
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let got: Vec<Act> = j.replay().unwrap().map(Result::unwrap).collect();
    assert_eq!(got.len(), WRITERS * PER_WRITER as usize, "交错不损记录数");
    let mut seen: Vec<u64> = got.iter().map(|a| a.id).collect();
    seen.sort_unstable();
    let mut expected: Vec<u64> = (0..WRITERS as u64)
        .flat_map(|tid| (0..PER_WRITER).map(move |seq| tid * 1000 + seq))
        .collect();
    expected.sort_unstable();
    assert_eq!(seen, expected, "精确多重集：无丢失、无重复、无幻影");
    for tid in 0..WRITERS as u64 {
        let sub: Vec<u64> = got
            .iter()
            .map(|a| a.id)
            .filter(|id| id / 1000 == tid)
            .collect();
        let want: Vec<u64> = (0..PER_WRITER).map(|seq| tid * 1000 + seq).collect();
        assert_eq!(sub, want, "写者 {tid} 子序列保序（同写者 FIFO）");
    }
}
