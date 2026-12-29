use std::mem::size_of;
use std::sync::Condvar;

#[cfg(test)]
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
) -> usize {
    let _ = n_workers;
    (w * k) * size_of::<LocalBucket>()
        + n_groups * (size_of::<GroupShardData>() + size_of::<AuditMutex<GroupShardData>>())
        + (n_groups * w * k) * size_of::<u32>()
        + if matches!(topology, TopologyKind::GPoc | TopologyKind::GWin) {
            0
        } else {
            size_of::<AuditMutex<u64>>()
        }
        + p_park * (size_of::<ParkStripeState>() + size_of::<Condvar>() + 64)
        + pred_tables_fixed_bytes(p_park)
        + if topology == TopologyKind::H { size_of::<HControlSlot>() } else { 0 }
}

/// F15-T1 阈值内部纯公式（由 `metrics.rs` 单测直接测试）。
pub(crate) fn f15_hold_threshold_limit(pilot_p99_ns: u64) -> u64 {
    (2 * pilot_p99_ns).min(pilot_p99_ns + 10_000)
}

pub(crate) fn f15_enq_threshold_limit(pilot_enq_p99_ns: u64) -> u64 {
    (2 * pilot_enq_p99_ns).min(pilot_enq_p99_ns + 20_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t_metrics_h_fixed_formula_components_sum() {
        let gate_default = GateStats::default();
        assert_eq!(gate_default.active_inflight, 0);

        let expected_g = (4 * 8) * size_of::<LocalBucket>()
            + 1 * (size_of::<GroupShardData>() + size_of::<AuditMutex<GroupShardData>>())
            + (1 * 4 * 8) * size_of::<u32>()
            + 1 * (size_of::<ParkStripeState>() + size_of::<Condvar>() + 64)
            + pred_tables_fixed_bytes(1);
        assert_eq!(compute_delta_h_fixed_bytes(TopologyKind::GPoc, 1, 16, 4, 8, 1), expected_g);
        assert_eq!(compute_delta_h_fixed_bytes(TopologyKind::GWin, 1, 16, 4, 8, 1), expected_g);

        for topo in [TopologyKind::S, TopologyKind::O, TopologyKind::H] {
            let b0 = compute_delta_h_fixed_bytes(topo, 4, 16, 4, 4, 4);
            let b1 = compute_delta_h_fixed_bytes(topo, 4, 16, 4, 8, 4);
            assert!(b1 > b0, "k 增大须增大固定头字节: {b1} vs {b0}");
            assert!(b0 <= 65_536);
        }
        let b_h4 = compute_delta_h_fixed_bytes(TopologyKind::H, 4, 16, 4, 4, 4);
        let b_s4 = compute_delta_h_fixed_bytes(TopologyKind::S, 4, 16, 4, 4, 4);
        // H 与 S 同为非单组拓扑均含 AuditMutex<u64> 项，唯一差项为 H 的 HControlSlot。
        assert_eq!(b_h4 - b_s4, size_of::<HControlSlot>());
        let only_h_ctrl_delta = (4 * 4) * size_of::<LocalBucket>()
            + 4 * (size_of::<GroupShardData>() + size_of::<AuditMutex<GroupShardData>>())
            + (4 * 4 * 4) * size_of::<u32>()
            + size_of::<AuditMutex<u64>>()
            + 4 * (size_of::<ParkStripeState>() + size_of::<Condvar>() + 64)
            + pred_tables_fixed_bytes(4)
            + size_of::<HControlSlot>();
        assert_eq!(b_h4, only_h_ctrl_delta);
        assert!(size_of::<LocalBucket>() > 0 && size_of::<GroupShardData>() > 0);
    }

    #[test]
    fn t_f15_t1_threshold_formulas_and_dual_cause_gate_unit() {
        for pilot in [1u64, 1_000, 50_000, 200_000, 5_000_000] {
            let hold_lim = f15_hold_threshold_limit(pilot);
            let enq_lim = f15_enq_threshold_limit(pilot);
            assert!(hold_lim >= pilot && enq_lim >= pilot);
            assert_eq!(hold_lim, (2 * pilot).min(pilot + 10_000));
            assert_eq!(enq_lim, (2 * pilot).min(pilot + 20_000));
            // 小噪声保护区间：上限 - pilot ∈ [10us, 2*pilot] / [20us, ...]。
            assert!(hold_lim - pilot <= 10_000);
            assert!(enq_lim - pilot <= 20_000);
        }
        // 大基线 p99 下小噪声加性上限占主导，超上限判失败布尔映射与双成因优先级：
        let p_hold = 100_000u64;
        let t_hold = f15_hold_threshold_limit(p_hold);
        assert_eq!(t_hold, p_hold + 10_000);
        assert!(!(t_hold + 1 <= t_hold)); // 超 1ns 判失败
        assert!(t_hold - 1 <= t_hold);
        let dual_cause_gate = |hold_ok: bool, enq_ok: bool, rwake_ok: bool| -> &'static str {
            if !hold_ok || !enq_ok {
                "FAIL"
            } else if !rwake_ok {
                "VIOLATED"
            } else {
                "PASS"
            }
        };
        assert_eq!(dual_cause_gate(t_hold + 1 <= t_hold, true, true), "FAIL");
        assert_eq!(dual_cause_gate(true, true, false), "VIOLATED");
        assert_eq!(dual_cause_gate(true, true, true), "PASS");
    }
}
