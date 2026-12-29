use std::sync::atomic::AtomicBool;
use super::lock_audit::{AuditMutex, LockId};
use super::types::GroupShardData;

pub(crate) struct GQueues {
    pub sched_mu: AuditMutex<GroupShardData>,
    pub k: usize,
    pub w: usize,
}

impl GQueues {
    /// G_PoC 与 G-win 共用：单全局桶矩阵 `W*k` 桶放在 `buckets`（下标 `t*k+c`），`sched_mu` 保护。
    pub(crate) fn new_g(w: usize, k: usize, initial_bucket_cap: usize) -> Self { todo!() }
}
