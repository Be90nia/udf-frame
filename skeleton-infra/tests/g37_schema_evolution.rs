#![cfg(feature = "journal")]
//! G37-D4（issue #313）schema 演化与压实边界验收。
//!
//! 契约（`src/journal.rs` 模块 rustdoc「schema 演化与压实」节）：同版本内
//! add-only 字段 + `#[serde(default)]` 双向兼容（旧 reader 忽略未知字段、新
//! reader 补默认值）；跨版本升级走 `open(path, expected_version)` 的
//! `VersionMismatch` 显式拒绝（迁移=离线工具，不做隐式跨版本猜测）；压实无内建
//! API，前提=新快照已持久且 `restore_stream` 核验通过。
//!
//! 分工不重做：版本头未知字段 fail-closed 归 lib 单测
//! `header_unknown_field_rejected_fail_closed`；快照 decode 失败不回退旧快照归
//! lib 单测 `restore_fails_closed_on_undeserializable_snapshot_row`；unknown tag
//! 跳过计数归 `journal_hardening.rs`。本文件钉 add-only 双向、版本闸门与压实
//! 宿主模板。

use serde::{Deserialize, Serialize};
use skeleton_infra::journal::{Journal, JournalError, JsonlJournal};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// V1 形状（无 `extra` 字段）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ActV1 {
    id: u64,
    label: String,
}

/// V2 形状（同版本 add-only：`extra` 带 default——旧账本可读）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct ActV2 {
    id: u64,
    label: String,
    #[serde(default)]
    extra: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct St {
    count: u64,
}

fn act1(id: u64) -> ActV1 {
    ActV1 {
        id,
        label: "a".into(),
    }
}

fn act2(id: u64, extra: &str) -> ActV2 {
    ActV2 {
        id,
        label: "a".into(),
        extra: extra.into(),
    }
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

/// add-only 前向兼容：V1 writer 写的账本 → V2 reader（新字段带 default）读出
/// 默认值；反向 V2 writer（字段有值）→ V1 reader 忽略未知字段——同版本双向。
#[test]
fn g1_add_only_field_is_bidirectionally_compatible() {
    let dir = case_dir("g37-schema-add-only");
    let v1_ledger = dir.join("v1.jsonl");
    let v2_ledger = dir.join("v2.jsonl");
    {
        let mut j = JsonlJournal::<ActV1, St>::create(&v1_ledger).unwrap();
        j.append_action(&act1(1)).unwrap();
        j.flush().unwrap();
    }
    {
        let mut j = JsonlJournal::<ActV2, St>::create(&v2_ledger).unwrap();
        j.append_action(&act2(1, "bonus")).unwrap();
        j.flush().unwrap();
    }
    // 新 reader 读旧账本：extra 补 default（空串）。
    let j = JsonlJournal::<ActV2, St>::open(&v1_ledger, 1).unwrap();
    let got: Vec<ActV2> = j.replay().unwrap().map(Result::unwrap).collect();
    assert_eq!(got, vec![act2(1, "")], "旧记录补 default");
    // 旧 reader 读新账本：忽略未知字段 `extra`。
    let j = JsonlJournal::<ActV1, St>::open(&v2_ledger, 1).unwrap();
    let got: Vec<ActV1> = j.replay().unwrap().map(Result::unwrap).collect();
    assert_eq!(got, vec![act1(1)], "新字段的旧 reader 忽略");
}

/// 跨版本升级闸门：expected_version 不匹配 ⇒ `VersionMismatch` 显式拒绝——
/// 升级必须走显式迁移（离线工具），不做隐式跨版本猜测。同版本内离线重写模板
/// （迁移工具的最小形状）演示：旧账本全量读 → 新账本重写 → 逐条核验一致。
#[test]
fn g2_version_gate_is_explicit_and_offline_rewrite_template_works() {
    let dir = case_dir("g37-schema-version-gate");
    let path = dir.join("v1.jsonl");
    let original: Vec<ActV1> = (0..4).map(act1).collect();
    {
        let mut j = JsonlJournal::<ActV1, St>::create(&path).unwrap();
        for a in &original {
            j.append_action(a).unwrap();
        }
        j.flush().unwrap();
    }
    // 版本闸门：期望版本不符即拒（fail-closed，不按当前版本静默播）。
    match JsonlJournal::<ActV1, St>::open(&path, 2) {
        Err(JournalError::VersionMismatch { found, expected }) => {
            assert_eq!((found, expected), (1, 2));
        }
        other => panic!("expected VersionMismatch, got {other:?}"),
    }
    // 离线迁移模板（同版本重写；跨版本=同形换版本参数）：全量读 → 新账本重写
    // → 逐条核验。旧账本在核验通过前保持原样（迁移事务的「先建新后弃旧」序）。
    let migrated = dir.join("migrated.jsonl");
    {
        let old = JsonlJournal::<ActV1, St>::open(&path, 1).unwrap();
        let all: Vec<ActV1> = old.replay().unwrap().map(Result::unwrap).collect();
        assert_eq!(all, original, "迁移前旧账本全量读出");
        let mut new = JsonlJournal::<ActV1, St>::create(&migrated).unwrap();
        for a in &all {
            new.append_action(a).unwrap();
        }
        new.flush().unwrap();
    }
    let check = JsonlJournal::<ActV1, St>::open(&migrated, 1).unwrap();
    let got: Vec<ActV1> = check.replay().unwrap().map(Result::unwrap).collect();
    assert_eq!(got, original, "迁移产物逐条核验一致");
    assert!(
        !std::fs::read(&path).unwrap().is_empty(),
        "核验通过前旧账本未被触碰"
    );
}

/// 压实宿主模板（无内建 compaction API）：压实前提=新快照已持久
/// （`append_snapshot` 即写即刷含 sync）且 `restore_stream` 核验通过
/// （快照态=终态、增量空），此后旧段治理才被允许；核验不过 ⇒ 不得动旧账本。
#[test]
fn g3_compaction_template_snapshot_persisted_then_verified() {
    let dir = case_dir("g37-schema-compaction");
    let path = dir.join("ledger.jsonl");
    let acts: Vec<ActV1> = (0..10).map(act1).collect();
    {
        let mut j = JsonlJournal::<ActV1, St>::create(&path).unwrap();
        for a in &acts {
            j.append_action(a).unwrap();
        }
        j.flush().unwrap();
    }
    let before = std::fs::read(&path).unwrap();
    // 宿主算终态（全量回放 fold；此处 St.count=Σid）。
    let old = JsonlJournal::<ActV1, St>::open(&path, 1).unwrap();
    let mut terminal = St { count: 0 };
    for a in old.replay().unwrap() {
        terminal.count += a.unwrap().id;
    }
    drop(old);
    // 压实前提①：新快照持久（append_snapshot 即写即刷含 sync_all）。
    {
        let compact = dir.join("compact.jsonl");
        let mut j = JsonlJournal::<ActV1, St>::create(&compact).unwrap();
        j.append_snapshot(&terminal).unwrap();
        // 压实前提②：restore_stream 核验通过（快照态=终态、增量空）。
        let check = JsonlJournal::<ActV1, St>::open(&compact, 1).unwrap();
        let (snap, replay) = check
            .restore_stream()
            .expect("restore_stream 调用本身不得失败")
            .expect("新快照必须可核验，核验不过不得动旧账本");
        assert_eq!(snap, terminal, "快照态必须等于宿主终态");
        assert_eq!(replay.count(), 0, "快照后无增量");
    }
    // 前提成立后旧段治理才被允许：本模板不动旧账本（治理归离线事务），钉原样。
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "压实模板不触碰旧账本（删除/重写归宿主离线事务协议）"
    );
}
