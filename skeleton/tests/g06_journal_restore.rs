//! G06 有界恢复批协议契约回归（issue#282 D06-1/D06-3）。
//!
//! 契约层 conformance：内存账本兑现 [`BoundedRestore`]/[`RestoreCursor`]
//! 协议——头部三态、批次顺序有界、耗尽幂等、错误即失效、零批编程错误、
//! Vec API 零破坏共存；快照头部绑定串行前缀（批次恰为前缀后继）。

use core::convert::Infallible;
use skeleton::journal_restore::{BoundedRestore, RestoreCursor, RestoreHead, RestoreOpen};
use skeleton::{JournalPort, Restore};

/// 内存账本：快照绑定动作前缀（串行前缀不变量的最小可兑现形状）。
struct MemJournal {
    actions: Vec<String>,
    snapshot: Option<(u64, usize)>, // (快照态, 绑定前缀长度)
}

impl MemJournal {
    fn new() -> Self {
        Self {
            actions: Vec::new(),
            snapshot: None,
        }
    }
    fn append_n(&mut self, n: usize) {
        for k in self.actions.len()..self.actions.len() + n {
            self.actions.push(k.to_string());
        }
    }
}

impl JournalPort<String> for MemJournal {
    type State = u64;
    type Err = Infallible;
    fn append(&mut self, action: &String) -> Result<(), Infallible> {
        self.actions.push(action.clone());
        Ok(())
    }
    fn flush(&mut self) -> Result<(), Infallible> {
        Ok(())
    }
    fn persist_snapshot(&mut self, state: &u64) -> Result<(), Infallible> {
        self.snapshot = Some((*state, self.actions.len()));
        Ok(())
    }
    fn restore(&self) -> Result<Restore<String, u64>, Infallible> {
        match &self.snapshot {
            Some((s, n)) => Ok(Restore::FromSnapshot(*s, self.actions[*n..].to_vec())),
            None if self.actions.is_empty() => Ok(Restore::Empty),
            None => Ok(Restore::FromInitial(self.actions.clone())),
        }
    }
}

/// 头部与批次共享同一切片口径（快照前缀之后的尾部）。
struct MemCursor<'j> {
    tail: &'j [String],
    pos: usize,
}

impl RestoreCursor<String> for MemCursor<'_> {
    type Err = Infallible;
    fn next_batch(&mut self, max_actions: usize) -> Result<Option<Vec<String>>, Infallible> {
        assert!(max_actions >= 1, "max_actions == 0 is a caller bug");
        if self.pos >= self.tail.len() {
            return Ok(None);
        }
        let end = (self.pos + max_actions).min(self.tail.len());
        let batch = self.tail[self.pos..end].to_vec();
        self.pos = end;
        Ok(Some(batch))
    }
}

impl BoundedRestore<String> for MemJournal {
    type Cursor<'c>
        = MemCursor<'c>
    where
        Self: 'c;
    fn restore_cursor(&self) -> Result<RestoreOpen<'_, String, Self>, Infallible> {
        let head = match &self.snapshot {
            Some((s, _)) => RestoreHead::Snapshot(*s),
            None if self.actions.is_empty() => RestoreHead::Empty,
            None => RestoreHead::Initial,
        };
        let head_len = self.snapshot.as_ref().map_or(0, |(_, n)| *n);
        Ok(RestoreOpen {
            head,
            cursor: MemCursor {
                tail: &self.actions[head_len..],
                pos: 0,
            },
        })
    }
}

#[test]
fn empty_ledger_opens_cursor_with_zero_batches() {
    let j = MemJournal::new();
    let RestoreOpen { head, mut cursor } = j.restore_cursor().unwrap();
    assert_eq!(head, RestoreHead::Empty);
    assert_eq!(cursor.next_batch(4).unwrap(), None);
}

#[test]
fn head_initial_without_snapshot_yields_full_stream() {
    let mut j = MemJournal::new();
    j.append_n(5);
    assert_eq!(
        j.restore().unwrap(),
        Restore::FromInitial((0..5).map(|k| k.to_string()).collect())
    );
    let RestoreOpen { head, mut cursor } = j.restore_cursor().unwrap();
    assert_eq!(head, RestoreHead::Initial);
    let mut replayed = Vec::new();
    while let Some(batch) = cursor.next_batch(2).unwrap() {
        replayed.extend(batch);
    }
    assert_eq!(replayed.len(), 5, "无快照头部 = 全量流");
}

#[test]
fn snapshot_head_binds_serial_prefix_and_batches_are_its_successor() {
    let mut j = MemJournal::new();
    j.append_n(2);
    // 快照打在前缀 2（串行序：append×2 → flush → persist_snapshot）。
    j.persist_snapshot(&42).unwrap();
    j.append_n(3); // 快照前缀的后继增量
    let RestoreOpen { head, mut cursor } = j.restore_cursor().unwrap();
    assert_eq!(head, RestoreHead::Snapshot(42), "头部携带快照态并绑定前缀");
    let mut replayed = Vec::new();
    while let Some(batch) = cursor.next_batch(2).unwrap() {
        replayed.extend(batch);
    }
    assert_eq!(
        replayed,
        (2..5).map(|k| k.to_string()).collect::<Vec<_>>(),
        "Snapshot 头之后的批次必须恰为快照前缀的后继（无重复、无缺漏）"
    );
    assert_eq!(
        j.restore().unwrap(),
        Restore::FromSnapshot(42, (2..5).map(|k| k.to_string()).collect::<Vec<_>>()),
        "Vec API 与批协议同口径"
    );
    // Vec API 同口径（头部 + 增量可拼出同一真相）。
    match j.restore().unwrap() {
        Restore::FromSnapshot(state, delta) => {
            assert_eq!(state, 42);
            assert_eq!(delta, replayed);
        }
        other => panic!("期望 FromSnapshot，得到 {other:?}"),
    }
}

#[test]
fn batches_are_bounded_sequential_and_exhaustion_is_idempotent() {
    let mut j = MemJournal::new();
    j.append_n(5);
    let RestoreOpen {
        head: _,
        mut cursor,
    } = j.restore_cursor().unwrap();
    assert_eq!(cursor.next_batch(2).unwrap().unwrap().len(), 2);
    assert_eq!(cursor.next_batch(2).unwrap().unwrap().len(), 2);
    assert_eq!(
        cursor.next_batch(2).unwrap().unwrap().len(),
        1,
        "末尾短批合法"
    );
    assert_eq!(cursor.next_batch(2).unwrap(), None);
    assert_eq!(
        cursor.next_batch(2).unwrap(),
        None,
        "耗尽后再调用恒 None（契约③）"
    );
    assert_eq!(cursor.next_batch(1).unwrap(), None);
}

#[test]
#[should_panic(expected = "max_actions")]
fn zero_batch_bound_is_programmer_error() {
    let j = MemJournal::new();
    let RestoreOpen {
        head: _,
        mut cursor,
    } = j.restore_cursor().unwrap();
    let _ = cursor.next_batch(0);
}

/// 错误注入游标：第 `fail_on` 次取批起恒 `Err`（错误即失效契约的最小形状）。
struct FlakyJournal {
    total: usize,
    fail_on: usize,
}

struct FlakyCursor {
    remaining: usize,
    served: usize,
    fail_on: usize,
}

#[derive(Debug, PartialEq, Eq)]
struct DecodeFailed;

impl RestoreCursor<String> for FlakyCursor {
    type Err = DecodeFailed;
    fn next_batch(&mut self, max_actions: usize) -> Result<Option<Vec<String>>, DecodeFailed> {
        assert!(max_actions >= 1, "max_actions == 0 is a caller bug");
        if self.served + 1 >= self.fail_on {
            return Err(DecodeFailed);
        }
        if self.remaining == 0 {
            return Ok(None);
        }
        let take = max_actions.min(self.remaining);
        self.remaining -= take;
        self.served += 1;
        Ok(Some((0..take).map(|_| "a".into()).collect()))
    }
}

impl JournalPort<String> for FlakyJournal {
    type State = u64;
    type Err = DecodeFailed;
    fn append(&mut self, _: &String) -> Result<(), DecodeFailed> {
        Ok(())
    }
    fn flush(&mut self) -> Result<(), DecodeFailed> {
        Ok(())
    }
    fn persist_snapshot(&mut self, _: &u64) -> Result<(), DecodeFailed> {
        Ok(())
    }
    fn restore(&self) -> Result<Restore<String, u64>, DecodeFailed> {
        Ok(Restore::FromInitial(
            (0..self.total).map(|_| "a".into()).collect(),
        ))
    }
}

impl BoundedRestore<String> for FlakyJournal {
    type Cursor<'c>
        = FlakyCursor
    where
        Self: 'c;
    fn restore_cursor(&self) -> Result<RestoreOpen<'_, String, Self>, DecodeFailed> {
        Ok(RestoreOpen {
            head: RestoreHead::Initial,
            cursor: FlakyCursor {
                remaining: self.total,
                served: 0,
                fail_on: self.fail_on,
            },
        })
    }
}

#[test]
fn cursor_error_invalidates_and_reopen_replays_from_head() {
    let j = FlakyJournal {
        total: 6,
        fail_on: 3,
    };
    let RestoreOpen {
        head: _,
        mut cursor,
    } = j.restore_cursor().unwrap();
    assert_eq!(cursor.next_batch(2).unwrap().unwrap().len(), 2);
    assert_eq!(cursor.next_batch(2).unwrap().unwrap().len(), 2);
    assert_eq!(cursor.next_batch(2), Err(DecodeFailed), "错误 fail-visible");
    // 契约④：无跨错误续读——续读必须重开；重开游标从头部重新计数。
    let RestoreOpen {
        head: _,
        cursor: mut reopened,
    } = j.restore_cursor().unwrap();
    assert_eq!(
        reopened.next_batch(2).unwrap().unwrap().len(),
        2,
        "重开自头部重来"
    );
    // 完整重放演示用无故障账本（fail_on 只在旧游标的计数上生效）。
    let healthy = FlakyJournal {
        total: 6,
        fail_on: usize::MAX,
    };
    let RestoreOpen {
        head: _,
        cursor: mut full,
    } = healthy.restore_cursor().unwrap();
    let mut replayed = 0;
    while let Some(batch) = full.next_batch(2).unwrap() {
        replayed += batch.len();
    }
    assert_eq!(replayed, 6);
}

#[test]
fn bounded_cursor_is_object_safe_for_dyn_usage() {
    // 冻结点：游标面 dyn-compatible（opener 非 dyn-safe 是记录在案的取舍）。
    let j = FlakyJournal {
        total: 4,
        fail_on: usize::MAX,
    };
    let RestoreOpen {
        head: _,
        mut cursor,
    } = j.restore_cursor().unwrap();
    let dyn_cursor: &mut dyn RestoreCursor<String, Err = DecodeFailed> = &mut cursor;
    assert_eq!(dyn_cursor.next_batch(3).unwrap().unwrap().len(), 3);
    assert_eq!(dyn_cursor.next_batch(3).unwrap().unwrap().len(), 1);
    assert_eq!(dyn_cursor.next_batch(3).unwrap(), None);
}
