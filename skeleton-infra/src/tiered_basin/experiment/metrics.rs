use std::sync::Condvar;

use super::lease_gate::GateStats;
use super::park_hub::{pred_tables_fixed_bytes, ParkStripeState};
use super::types::{GroupShardData, LocalBucket};
use super::lock_audit::AuditMutex;
use super::topology_h::HControlSlot;
use super::TopologyKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExperimentMetrics {
    pub pending_total: usize,
    pub running_total: usize,
    pub inflight_count: usize,
    pub workers_alive: usize,
    pub since_last_floor_pop: u64,
    pub basin_switches: u64,
    pub committed_total: u64,
    pub admitted_total: u64,
    pub completed_total: u64,
    pub cancelled_before_start_total: u64,
    pub cancelled_coop_total: u64,
    pub panicked_total: u64,
    pub worker_exit_total: u64,
    pub result_unobserved: u64,
    pub submit_rejected_total: u64,
    pub seq_exhausted_events: u64,
    pub capacity_bytes_used: usize,
    pub live_bytes_used: usize,
    pub metadata_used_total: usize,
    pub metadata_budget: usize,
    pub max_pending_tasks: usize,
    pub peak_high_watermark: usize,
    pub class_queue_depth: Vec<usize>,
    pub helper_exhausted: bool,
}

/// §7.3.1 / §12.3-4 固定拓扑控制头实测 `size_of` 字节求和（精确清单注释见下）。
pub fn compute_delta_h_fixed_bytes(
    topology: TopologyKind,
    n_groups: usize,
    n_workers: usize,
    w: usize,
    k: usize,
    p_park: usize,
) -> usize { todo!() }

/// F15-T1 阈值内部纯公式（由 `metrics.rs` 单测直接测试）。
pub(crate) fn f15_hold_threshold_limit(pilot_p99_ns: u64) -> u64 {
    (2 * pilot_p99_ns).min(pilot_p99_ns + 10_000)
}

pub(crate) fn f15_enq_threshold_limit(pilot_enq_p99_ns: u64) -> u64 {
    (2 * pilot_enq_p99_ns).min(pilot_enq_p99_ns + 20_000)
}
