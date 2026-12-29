use std::sync::atomic::{AtomicU32, AtomicU64};

use super::lock_audit::{AuditMutex, LockId};
use super::types::GroupShardData;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PolicySnapshot {
    pub epoch: u64,
    pub expires_at_ms: u64,
    pub policy_mirror: u32,
    pub flags: u32,
}

impl PolicySnapshot {
    pub(crate) fn size_assert_ok() -> bool { std::mem::size_of::<Self>() <= 32 }
}

/// H 控制面 seqlock 快照槽：4 个载荷字段全部原子整数（读写零数据竞争 UB），写端写锁串行，读端零锁零 RMW。
pub(crate) struct HControlSlot {
    pub write_mu: AuditMutex<()>,
    pub seq: AtomicU64,
    pub epoch: AtomicU64,
    pub expires_at_ms: AtomicU64,
    pub policy_mirror: AtomicU32,
    pub flags: AtomicU32,
}

impl HControlSlot {
    pub(crate) fn new() -> Self { todo!() }
    /// 写端（仅 H 心跳线程调用）：锁 `write_mu` → `let odd = seq.load(Relaxed) | 1; seq.store(odd, Relaxed)` → 4 字段 `store(Relaxed)` → `seq.store(odd + 1, Release)` → 放锁。
    pub(crate) fn publish(&self, snap: PolicySnapshot) { todo!() }
    /// 读端：`s1 = seq.load(Acquire)`；若奇返回 false（调用方沿用栈上旧副本 `dst` 不改）；否则读 4 字段 Relaxed，`s2 = seq.load(Acquire)`，若 `s2 == s1` 且偶则写 `*dst` 返回 true。
    pub(crate) fn read_into(&self, dst: &mut PolicySnapshot) -> bool { todo!() }
}

pub(crate) struct HQueues {
    pub shards_h: Vec<AuditMutex<GroupShardData>>, // 固定 4 把 `shard_mu_H[p]`，`shard_H(t,c) = (t*k+c) % 4`
    pub ctrl_slot: HControlSlot,
    pub k: usize,
    pub w: usize,
}

impl HQueues {
    pub(crate) fn new_h(w: usize, k: usize, initial_bucket_cap: usize) -> Self { todo!() }
    pub(crate) fn shard_h(t: usize, c: usize, k: usize) -> usize { (t * k + c) % 4 }
}
