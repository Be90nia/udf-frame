use std::time::Duration;

use crate::tiered_basin::StickyMode;
use super::executor::ExperimentExecutor;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopologyKind {
    GPoc,   // "G_PoC"
    GWin,   // "G-win"
    S,      // "S"
    O,      // "O"
    H,      // "H"
}

impl TopologyKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::GPoc => "G_PoC",
            Self::GWin => "G-win",
            Self::S => "S",
            Self::O => "O",
            Self::H => "H",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExperimentPolicyConfig {
    pub sticky: bool,                 // A: true=1 Sticky，false=0 NonSticky
    pub tier_highest: bool,           // B: true=1 HighestNonEmpty，false=0 NeutralRoundRobin
    pub preserve_on_floor: bool,      // D: false=adopt_and_reset，true=preserve_local_cursor
    pub q_limit: u32,                 // 默认 64（ρ 扫描 8）
    pub sticky_q_bounded: bool,       // 默认 true（StickyFIFO 映射 false 豁免饱和 limit_hit）
    pub t_limit: Duration,            // 默认 50ms
    pub fairness_cap: Option<u64>,    // 默认 Some(64)，合同 M=64
    pub clock_check_interval: u32,    // 默认 16，build 校验恒 == 16
    pub c_enabled: bool,              // C: false=静态 N_static，true=§9 控制器
    pub static_window_n: u32,         // N_static（builder 未显式设置时取 worker_count）
}

impl ExperimentPolicyConfig {
    pub fn stage_a() -> Self { todo!() } // A=1,B=1,D=adopt,C=0,q=64,sticky_q_bounded=true,t=50ms,M=Some(64),interval=16,static_window_n=16
    pub fn for_factors(a_sticky: bool, b_highest: bool, c_enabled: bool, preserve_on_floor: bool, n_static: u32) -> Self { todo!() }
}

impl Default for ExperimentPolicyConfig {
    fn default() -> Self { Self::stage_a() }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExperimentBuildError {
    InvalidWorkerCount { got: usize, max: usize },
    InvalidBucketShape { k: u32, w: u8 },
    InvalidLimiters,
    InvalidStaticWindow { got: u32, n_w: usize },
    InvalidRequiresDownstreamMask { len: usize, k: usize },
    InvalidPpark,
    PredicateFanoutRejected, // 精确 TopologyConfigError 字段由 crate 内单测直接断言
    ClassRegistryInit,
}

#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct ExperimentTestHooks {
    pub before_park_enter: Option<std::sync::Arc<dyn Fn(usize) + Send + Sync>>, // worker_id，park_mu 外调用
    pub help_scan_pause: Option<std::sync::Arc<std::sync::Barrier>>,
    pub svc_permit_acquired_pause: Option<std::sync::Arc<std::sync::Barrier>>,
}

pub struct ExperimentBuilder {
    pub(crate) k: u32,
    pub(crate) w: u8,
    pub(crate) topology: TopologyKind,
    pub(crate) policy: ExperimentPolicyConfig,
    pub(crate) worker_count: usize,
    pub(crate) metadata_budget: usize,
    pub(crate) max_pending_tasks: usize,
    pub(crate) initial_queue_capacity_per_bucket: usize,
    pub(crate) p_park: usize,
    pub(crate) requires_downstream: Vec<bool>,
    pub(crate) close_pool_policy_set: bool,
    pub(crate) static_window_set: bool,
    #[cfg(test)]
    pub(crate) test_hooks: Option<ExperimentTestHooks>,
    #[cfg(test)]
    pub(crate) test_helper_gen_init: Option<Vec<u64>>,
}

impl ExperimentBuilder {
    pub fn new(k: u32, w: u8) -> Self { todo!() } // 默认 GPoc、worker_count=4、budget=64MiB、max_pending=65536、initial_cap=16、p_park=4、requires_downstream 全 false、policy=stage_a()、static_window_set=false
    pub fn topology(self, topology: TopologyKind) -> Self { todo!() }
    pub fn policy(self, policy: ExperimentPolicyConfig) -> Self { todo!() } // 置 static_window_set = true
    pub fn sticky_mode(self, mode: StickyMode) -> Self { todo!() }
    pub fn fairness_dispatch_cap(self, cap: Option<u64>) -> Self { todo!() }
    pub fn worker_count(self, n: usize) -> Self { todo!() }
    pub fn metadata_budget(self, bytes: usize) -> Self { todo!() }
    pub fn max_pending_tasks(self, n: usize) -> Self { todo!() }
    pub fn initial_queue_capacity_per_bucket(self, n: usize) -> Self { todo!() }
    pub fn p_park(self, p_park: usize) -> Self { todo!() } // 正式矩阵恒 4，F13/F15 测试可传非标准值
    pub fn requires_downstream_classes(self, mask: Vec<bool>) -> Self { todo!() }
    pub fn build(self) -> Result<ExperimentExecutor, ExperimentBuildError> { todo!() }

    #[cfg(test)]
    pub(crate) fn test_hooks(self, hooks: ExperimentTestHooks) -> Self { todo!() }
    #[cfg(test)]
    pub(crate) fn test_with_helper_gen_init(self, initial_per_stripe: Vec<u64>) -> Self { todo!() }
}
