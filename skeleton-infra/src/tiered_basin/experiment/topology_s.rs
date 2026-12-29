use super::lock_audit::AuditMutex;
use super::types::GroupShardData;

pub(crate) struct SQueues {
    pub shards: Vec<AuditMutex<GroupShardData>>, // 长度 P_s = N（`shard_mu[p]`）
    pub p_s: usize,
    pub k: usize,
    pub w: usize,
}

impl SQueues {
    /// S：P_s = n_workers，`shard_of(t,c) = (t*k + c) % P_s`；每桶全局恰存一份。
    pub(crate) fn new_s(n_workers: usize, w: usize, k: usize, initial_bucket_cap: usize) -> Self { todo!() }
    pub(crate) fn shard_of(t: usize, c: usize, k: usize, p_s: usize) -> usize { (t * k + c) % p_s }
}
