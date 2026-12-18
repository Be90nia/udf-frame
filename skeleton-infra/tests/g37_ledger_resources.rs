#![cfg(feature = "journal")]
//! G37-D5（issue #313）整账本资源模型验收：1/10/100 万 action 档。
//!
//! 契约（`src/journal.rs` 模块 rustdoc「整账本资源模型」节）：单行上限之外
//! **无总文件/总 action 数上限**；[`Journal::replay`] 懒读 O(单行上限)（逐条
//! 消费不物化）；端口 `restore` 物化 `Vec<A>`=O(快照后增量总量)。
//!
//! 判据纪律：本文件断言**功能与结构量**（条数、增量长度、文件大小、懒读不物化
//! 面）；墙钟只作 eprintln 记录与隔数量级防病态的宽松结构闸（阈值按最慢
//! feature 面校准、容差极宽）——精确定量吞吐归基准批次（benches 禁碰 + 预注册
//! 配对纪律），绝对锚不进测试断言。

use serde::{Deserialize, Serialize};
use skeleton::JournalPort;
use skeleton_infra::journal::{Journal, JsonlJournal};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Act {
    id: u64,
    label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct St {
    count: u64,
}

/// 用例独享临时目录（crate 构建目录内，禁系统 TEMP）：进程 id + 进程内序号隔离；
/// 清理归 [`CaseDir`] 的 Drop（含 panic 路径）。同 journal_recovery 惯例。
fn case_dir(name: &str) -> CaseDir {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("target-iso/journal-tests")
        .join(format!("{name}-{}-{seq}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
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

/// 三档共用的大账本构造+资源断言：append N 条 → flush → 中点快照 → 三读面
/// 断言（replay 全量懒读逐条计数、restore_stream 增量=N-mid、restore 端口
/// 物化 Vec len=增量）+ 宽松结构闸与吞吐 eprintln 记录。
fn assert_resource_model(dir: &Path, n: u64, name: &str) {
    let path = dir.join("ledger.jsonl");
    let t_append = Instant::now();
    {
        let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
        let a = Act {
            id: 7,
            label: "x".into(),
        };
        for i in 0..n {
            j.append_action(&a).unwrap();
            if i + 1 == n / 2 {
                j.append_snapshot(&St { count: (n / 2) * 7 }).unwrap();
            }
        }
        j.flush().unwrap();
    }
    let append_s = t_append.elapsed().as_secs_f64();

    // 无总文件上限披露：总文件大小不受单行上限（16 MiB）约束——小记录大总量
    // 的账本照常工作（10 万档即已 ~3.6MB；1 百万档 ~36MB 远超单行上限）。
    let size = std::fs::metadata(&path).unwrap().len();
    if n >= 500_000 {
        assert!(
            size > skeleton_infra::journal::DEFAULT_MAX_RECORD_BYTES as u64,
            "{name}: 总文件 {size}B 必须可越过单行上限 16 MiB（无总上限披露）"
        );
    }

    // 懒读面：replay 逐条消费（for 循环不物化 Vec），条数精确。
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let t_replay = Instant::now();
    let mut replayed = 0u64;
    for item in j.replay().unwrap() {
        let a = item.unwrap();
        debug_assert_eq!(a.id, 7);
        replayed += 1;
    }
    let replay_s = t_replay.elapsed().as_secs_f64();
    assert_eq!(replayed, n, "{name}: replay 全量条数精确");

    // 快照加速面：增量恰为快照之后半段。
    let t_restore = Instant::now();
    let (snap, replay) = j.restore_stream().unwrap().expect("{name}: 有快照行");
    assert_eq!(snap, St { count: (n / 2) * 7 }, "{name}: 快照态播种");
    let delta = replay.count();
    let restore_s = t_restore.elapsed().as_secs_f64();
    assert_eq!(delta as u64, n - n / 2, "{name}: 快照后增量长度精确");

    // 端口物化面：restore() 的 Vec 长度=增量总量（O(增量) 物化的可观察形状）。
    let port = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let restored = port.restore().unwrap();
    let expected_delta = (n - n / 2) as usize;
    let vec_len = match restored {
        skeleton::Restore::FromSnapshot(_, actions) => actions.len(),
        other => panic!("{name}: expected FromSnapshot, got {other:?}"),
    };
    assert_eq!(vec_len, expected_delta, "{name}: 端口物化 Vec=O(增量总量)");

    eprintln!(
        "{name}: n={n} size={size}B append={append_s:.3}s replay={replay_s:.3}s \
         restore_stream={restore_s:.3}s delta={delta}"
    );
    // 宽松结构闸（防 O(N²) 病态；阈值=常态成本的数十倍容差，按最慢面校准）：
    // 逐条 append+replay 应近似线性——任何档位单条均摊不得超过 200µs。
    let per_op = |s: f64| s / (n as f64);
    assert!(
        per_op(append_s) < 200e-6 && per_op(replay_s) < 200e-6,
        "{name}: 疑似超线性病态 append={}ns/op replay={}ns/op",
        (per_op(append_s) * 1e9) as u64,
        (per_op(replay_s) * 1e9) as u64,
    );
}

#[test]
fn g1_ledger_resources_10k() {
    let dir = case_dir("g37-res-10k");
    assert_resource_model(&dir, 10_000, "10k");
}

#[test]
fn g2_ledger_resources_100k() {
    let dir = case_dir("g37-res-100k");
    assert_resource_model(&dir, 100_000, "100k");
}

/// 100 万档：常态跑（实测 debug 面秒级）；同时钉「总文件越过单行上限」披露。
#[test]
fn g3_ledger_resources_1m() {
    let dir = case_dir("g37-res-1m");
    assert_resource_model(&dir, 1_000_000, "1m");
}
