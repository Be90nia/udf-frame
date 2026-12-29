use std::sync::Arc;
use std::time::Duration;

use crate::tiered_basin::core::WorkerLocal;

use super::cursor::PolicySpec;
use super::lease_gate::WindowGate;
use super::lock_audit::AuditMutex;
use super::park_hub::{ParkHub, WorkerParkState};
use super::types::{ClaimedTask, TopologyQueues};

pub(crate) struct GcstState {
    pub since_last_floor_pop: u64,
    pub basin_switches: u64,
    pub committed_total: u64,
    pub help_rr: Vec<usize>,
    pub help_hint_claims_total: u64,
}

pub(crate) struct GcstCommitter {
    pub commit_mu: AuditMutex<GcstState>,
}

impl GcstCommitter {
    pub(crate) fn new(p_park: usize) -> Self { todo!() }
    pub(crate) fn with_commit<R>(&self, f: impl FnOnce(&mut GcstState) -> R) -> R { todo!() }
}

/// GCST 普通 claim + 跨条纹有界帮助扫描（非 G 拓扑调用；返回时 commit_mu/分组锁/lease_mu 全释放）。
pub(crate) fn gcst_claim<P: PolicySpec>(
    committer: &GcstCommitter,
    park_hub: &ParkHub,
    tables: &TopologyQueues,
    gate: Option<&Arc<WindowGate>>,
    worker_id: usize,
    local: &mut WorkerLocal,
    worker_park: &mut WorkerParkState,
    q_limit: u32,
    t_limit: Duration,
    clock_check_interval: u32,
    fairness_cap: Option<u64>,
    cached_mono_ms: u64,
) -> Option<ClaimedTask> { todo!() }
