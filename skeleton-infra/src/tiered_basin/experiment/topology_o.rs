use super::lock_audit::AuditMutex;
use super::types::GroupShardData;

pub(crate) struct OQueues {
    pub owners: Vec<AuditMutex<GroupShardData>>, // 长度 N（`owner_mu[w]`）；`k < N` 时仅前 `min(N,k)` 组持桶，其余空桶表
    pub n_owners: usize,
    pub k: usize,
    pub w: usize,
}

impl OQueues {
    /// O：N 个 owner 组，类 `c` 归 `owner_of(c) = c % N`；同 `(t,c)` 的所有 tier 桶存 owner `c % N` 内，全局每桶 1 份。
    pub(crate) fn new_o(n_workers: usize, w: usize, k: usize, initial_bucket_cap: usize) -> Self { todo!() }
    pub(crate) fn owner_of(c: usize, n_owners: usize) -> usize { c % n_owners }
}
