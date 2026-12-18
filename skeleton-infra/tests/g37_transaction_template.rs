#![cfg(feature = "journal")]
//! G37-D3（issue #313）宿主事务模板验收：append/flush/apply 的正确顺序与失败面。
//!
//! 契约（`src/journal.rs` 模块 rustdoc「宿主事务模板」节）：append `Ok` 只是
//! 缓冲接受——唯一 apply 闸门是 flush `Ok`；append Err 不得 apply（零字节落盘、
//! writer 健康）；flush Err 不得 apply 且实例 poisoned（reopen + 幂等键判重归
//! lib 单测 `g37_flush_err_blocks_apply_until_idempotent_retry` 的 fault 注入面）。
//! 本文件钉无注入可构造的宿主面：正序模板、append Err 三判定（宿主状态未翻转、
//! 账本无记录、可换形重试）、flush 前崩溃下 applied 与账本的双无一致性、
//! 幂等键去重归宿主（Journal 不提供 exactly-once）。

use serde::{Deserialize, Serialize};
use skeleton_infra::journal::{Journal, JournalError, JsonlJournal};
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

/// 正序模板：append Ok → flush Ok → apply（宿主 applied 状态翻转），且 reopen
/// 重放与 applied 终态一致——「唯一安全序」的正向钉。
#[test]
fn g1_append_flush_apply_order_template() {
    let dir = case_dir("g37-tmpl-positive-order");
    let path = dir.join("j.jsonl");
    let mut applied: Vec<u64> = Vec::new();
    {
        let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
        for id in 1..=3u64 {
            let a = act(id);
            j.append_action(&a).unwrap(); // Ok=缓冲接受，尚不可 apply
            j.flush().unwrap(); // 持久点
            applied.push(id); // flush Ok → apply
        }
    }
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let ledger: Vec<u64> = j
        .replay()
        .unwrap()
        .map(Result::unwrap)
        .map(|a| a.id)
        .collect();
    assert_eq!(ledger, applied, "账本流与宿主 applied 终态一致");
}

/// append Err ⇒ 不得 apply：宿主状态未翻转、账本零记录、writer 健康（可换对象
/// 形状重试成功）。Err 形态=非对象载荷（`A=u64` 序列化为裸数字，tag 平铺前提
/// 不成立）。
#[test]
fn g2_append_err_must_not_apply_and_retry_with_object_shape_succeeds() {
    let dir = case_dir("g37-tmpl-append-err");
    let path = dir.join("j.jsonl");
    let mut applied: Vec<u64> = Vec::new();
    {
        let mut j = JsonlJournal::<u64, St>::create(&path).unwrap();
        match j.append_action(&42u64) {
            Err(JournalError::Serialize(_)) => {}
            other => panic!("非对象载荷必须 Err(Serialize)，实际 {other:?}"),
        }
        // 不得 apply：宿主状态未翻转。
        assert!(applied.is_empty(), "append Err ⇒ 禁 apply");
        // Err 时 writer 健康：换对象形状原样重试成功（序列化先于写=零副作用）。
        let mut obj = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
        obj.append_action(&act(1)).unwrap();
        obj.flush().unwrap();
        applied.push(1);
    }
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let ledger: Vec<u64> = j
        .replay()
        .unwrap()
        .map(Result::unwrap)
        .map(|a| a.id)
        .collect();
    assert_eq!(
        ledger,
        vec![1],
        "append Err 的载荷零字节落盘，重试成功后恰 1 条"
    );
    assert_eq!(applied, vec![1]);
}

/// flush 前崩溃（`mem::forget` 模拟进程死亡）下模板的自洽臂：append Ok 未 flush
/// ⇒ 崩溃后账本无该记录、宿主也未 apply——持久点两侧双无，重试即可推进。
/// （flush Err 臂=提交歧义，需 IO 注入，归 lib 单测 `g37_flush_err_blocks_apply_
/// until_idempotent_retry`。）
#[test]
fn g3_crash_before_flush_applied_and_ledger_agree_on_absence() {
    let dir = case_dir("g37-tmpl-crash-before-flush");
    let path = dir.join("j.jsonl");
    let mut applied: Vec<u64> = Vec::new();
    {
        let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
        j.append_action(&act(1)).unwrap();
        j.flush().unwrap();
        applied.push(1); // flush Ok → apply
        j.append_action(&act(2)).unwrap();
        // 崩溃模拟：forget 丢缓冲（不走 Drop 兜底）。
        std::mem::forget(j);
    }
    // reopen 恢复已 flush 前缀；宿主幂等键判重：2 未 apply → 重试。
    let mut j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let ledger: Vec<u64> = j
        .replay()
        .unwrap()
        .map(Result::unwrap)
        .map(|a| a.id)
        .collect();
    assert_eq!(ledger, vec![1], "未 flush 的崩溃记录不入账");
    if !ledger.contains(&2) {
        j.append_action(&act(2)).unwrap();
        j.flush().unwrap();
        applied.push(2);
    }
    let j2 = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    let final_ledger: Vec<u64> = j2
        .replay()
        .unwrap()
        .map(Result::unwrap)
        .map(|a| a.id)
        .collect();
    assert_eq!(final_ledger, applied, "重试闭环后账本与 applied 一致");
}

/// 幂等键去重归宿主：同一幂等键的 action 重复入账（模拟 flush 歧义后盲目重
/// append 的产物）时 Journal 原样回放不去重——宿主按幂等键折叠后终态正确。
/// Journal 的保证面=持久化（at-least-once），exactly-once 副作用归宿主。
#[test]
fn g4_duplicate_idempotency_keys_are_folded_by_host() {
    let dir = case_dir("g37-tmpl-dedup");
    let path = dir.join("j.jsonl");
    {
        let mut j = JsonlJournal::<Act, St>::create(&path).unwrap();
        j.append_action(&act(7)).unwrap();
        j.append_action(&act(8)).unwrap();
        j.append_action(&act(7)).unwrap(); // 幂等键 7 重复（宿主盲目重试的产物）
        j.flush().unwrap();
    }
    let j = JsonlJournal::<Act, St>::open(&path, 1).unwrap();
    // Journal 原样回放（不去重——去重不是账本职责）。
    let ledger: Vec<u64> = j
        .replay()
        .unwrap()
        .map(Result::unwrap)
        .map(|a| a.id)
        .collect();
    assert_eq!(ledger, vec![7, 8, 7]);
    // 宿主按幂等键折叠（seen 集）后终态正确。
    let mut seen = std::collections::BTreeSet::new();
    for id in ledger {
        seen.insert(id);
    }
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), vec![7, 8]);
}
