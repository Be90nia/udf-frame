use std::sync::Arc;
use std::time::Duration;

use crate::tiered_basin::{
    CancelToken, ClassId, ClassIdError, ClassRegistry, CloseMode, SubmitErrorOf, SubmitItem, TaskExit, TaskOutcome,
};

use super::builder::{ExperimentPolicyConfig, TopologyKind};
use super::lease_gate::GateStats;
use super::metrics::ExperimentMetrics;
use super::park_hub::TopologyConfigError;
use super::types::{ExperimentMemoryReport, ExperimentTaskHandle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExperimentJoinReport {
    pub workers_joined: usize,
    pub admitted_total: u64,
    pub completed_total: u64,
    pub cancelled_before_start_total: u64,
    pub cancelled_cooperative_total: u64,
    pub panicked_total: u64,
    pub worker_exit_total: u64,
}

impl ExperimentJoinReport {
    pub fn five_outcome_sum(&self) -> u64 {
        self.completed_total + self.cancelled_before_start_total + self.cancelled_cooperative_total
            + self.panicked_total + self.worker_exit_total
    }
}

pub(crate) struct ExperimentExecutorCore; // I-topo 在 executor.rs 内展开字段实现

pub struct ExperimentExecutor {
    pub(crate) inner: Arc<ExperimentExecutorCore>,
}

#[cfg(test)]
pub(crate) fn set_next_build_helper_gen_init(vals: Vec<u64>) { todo!() }

#[cfg(test)]
pub(crate) fn set_next_build_test_hooks(hooks: super::builder::ExperimentTestHooks) { todo!() }

impl ExperimentExecutor {
    pub fn builder(k: u32, w: u8) -> super::ExperimentBuilder { todo!() }

    pub(crate) fn from_config(
        k: u32,
        w: u8,
        topology: TopologyKind,
        policy: ExperimentPolicyConfig,
        worker_count: usize,
        metadata_budget: usize,
        max_pending_tasks: usize,
        initial_bucket_cap: usize,
        p_park: usize,
        requires_downstream: Vec<bool>,
    ) -> Result<Self, TopologyConfigError> { todo!() }

    pub fn topology(&self) -> TopologyKind { todo!() }
    pub fn policy_config(&self) -> ExperimentPolicyConfig { todo!() }
    pub fn worker_count(&self) -> usize { todo!() }
    pub fn class_registry(&self) -> &ClassRegistry { todo!() }
    pub fn class_id(&self, slot_index: u32) -> Result<ClassId, ClassIdError> { todo!() }

    pub fn submit<H, F, R>(&self, item: SubmitItem<H, F>) -> Result<ExperimentTaskHandle<R>, SubmitErrorOf<SubmitItem<H, F>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
    { todo!() }

    pub fn submit_batch<H, F, R>(&self, items: Vec<SubmitItem<H, F>>) -> Result<Vec<ExperimentTaskHandle<R>>, SubmitErrorOf<Vec<SubmitItem<H, F>>>>
    where
        H: 'static + Send + Sync,
        R: Send + 'static,
        F: FnOnce(CancelToken, H) -> TaskExit<R> + Send + 'static,
    { todo!() }

    pub fn window_gate_stats(&self) -> Option<GateStats> { todo!() }

    pub fn close(&self, mode: CloseMode) -> bool { todo!() }
    pub fn join(self) -> ExperimentJoinReport { todo!() }
    pub fn join_timeout(&mut self, dur: Duration) -> Option<ExperimentJoinReport> { todo!() }

    pub fn metrics_snapshot(&self) -> ExperimentMetrics { todo!() }
    pub fn memory_report(&self) -> ExperimentMemoryReport { todo!() }

    pub fn abi_size_report(topology: TopologyKind, n_groups: usize, n_workers: usize, w: usize, k: usize, p_park: usize) -> ExperimentMemoryReport { todo!() }

    #[cfg(test)]
    pub(crate) fn next_enqueue_seq_value(&self) -> u64 { todo!() }
    #[cfg(test)]
    pub(crate) fn set_next_enqueue_seq_for_test(&self, v: u64) { todo!() }
    #[cfg(test)]
    pub(crate) fn fatal_reason_code(&self) -> u8 { todo!() }
}
