use std::time::Duration;

use crate::tiered_basin::StickyMode;
use super::executor::ExperimentExecutor;
use super::park_hub::TopologyConfigError;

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
    pub fn stage_a() -> Self {
        Self {
            sticky: true,
            tier_highest: true,
            preserve_on_floor: false,
            q_limit: 64,
            sticky_q_bounded: true,
            t_limit: Duration::from_millis(50),
            fairness_cap: Some(64),
            clock_check_interval: 16,
            c_enabled: false,
            static_window_n: 16,
        }
    }
    pub fn for_factors(a_sticky: bool, b_highest: bool, c_enabled: bool, preserve_on_floor: bool, n_static: u32) -> Self {
        Self {
            sticky: a_sticky,
            tier_highest: b_highest,
            preserve_on_floor,
            c_enabled,
            static_window_n: n_static,
            ..Self::stage_a()
        }
    }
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
    main_style_groups: bool,
    kind_class_map: Vec<(u8, u32)>,
    #[cfg(test)]
    pub(crate) test_hooks: Option<ExperimentTestHooks>,
    #[cfg(test)]
    pub(crate) test_helper_gen_init: Option<Vec<u64>>,
}

impl ExperimentBuilder {
    pub fn new(k: u32, w: u8) -> Self {
        Self {
            k,
            w,
            topology: TopologyKind::GPoc,
            policy: ExperimentPolicyConfig::stage_a(),
            worker_count: 4,
            metadata_budget: 64 * 1024 * 1024,
            max_pending_tasks: 65_536,
            initial_queue_capacity_per_bucket: 16,
            p_park: 4,
            requires_downstream: vec![false; k as usize],
            close_pool_policy_set: true,
            static_window_set: false,
            main_style_groups: true,
            kind_class_map: Vec::new(),
            #[cfg(test)]
            test_hooks: None,
            #[cfg(test)]
            test_helper_gen_init: None,
        }
    }
    pub fn topology(mut self, topology: TopologyKind) -> Self { self.topology = topology; self }
    pub fn policy(mut self, policy: ExperimentPolicyConfig) -> Self {
        self.policy = policy;
        self.static_window_set = true;
        self
    }
    pub fn sticky_mode(mut self, mode: StickyMode) -> Self {
        match mode {
            StickyMode::StickyFIFO => {
                self.policy.sticky = true;
                self.policy.q_limit = u32::MAX;
                self.policy.sticky_q_bounded = false;
                self.policy.t_limit = Duration::MAX;
            }
            StickyMode::BoundedStickyImmersion { max_batch_q, max_slice_t } => {
                self.policy.sticky = true;
                self.policy.q_limit = max_batch_q;
                self.policy.t_limit = max_slice_t;
                self.policy.sticky_q_bounded = true;
            }
        }
        self
    }
    pub fn fairness_dispatch_cap(mut self, cap: Option<u64>) -> Self { self.policy.fairness_cap = cap; self }
    pub fn worker_count(mut self, n: usize) -> Self { self.worker_count = n; self }
    pub fn metadata_budget(mut self, bytes: usize) -> Self { self.metadata_budget = bytes; self }
    pub fn max_pending_tasks(mut self, n: usize) -> Self { self.max_pending_tasks = n; self }
    pub fn initial_queue_capacity_per_bucket(mut self, n: usize) -> Self { self.initial_queue_capacity_per_bucket = n; self }
    pub fn p_park(mut self, p_park: usize) -> Self { self.p_park = p_park; self }
    pub fn requires_downstream_classes(mut self, mask: Vec<bool>) -> Self { self.requires_downstream = mask; self }
    /// S/O/H 是否启用「main 方式组内 mini-main 认领」；默认 true，设 false 切回 GCST 对照臂。
    pub fn main_style_groups(mut self, enabled: bool) -> Self { self.main_style_groups = enabled; self }
    /// 预注册 `kind` 到 `(weight_tier, class_slot)` 的映射；索引即 `kind` 值。
    pub fn kind_class_map(mut self, map: Vec<(u8, u32)>) -> Self { self.kind_class_map = map; self }

    pub fn build(self) -> Result<ExperimentExecutor, ExperimentBuildError> {
        let max_w = crate::tiered_basin::core::MAX_WORKERS;
        if self.worker_count == 0 || self.worker_count > max_w {
            return Err(ExperimentBuildError::InvalidWorkerCount { got: self.worker_count, max: max_w });
        }
        if !(1..=crate::tiered_basin::K_MAX as u32).contains(&self.k)
            || !(1..=crate::tiered_basin::W_MAX as u8).contains(&self.w)
        {
            return Err(ExperimentBuildError::InvalidBucketShape { k: self.k, w: self.w });
        }
        if self.p_park == 0 {
            return Err(ExperimentBuildError::InvalidPpark);
        }
        if self.policy.clock_check_interval != 16
            || (self.policy.sticky && self.policy.sticky_q_bounded && self.policy.q_limit == 0)
            || self.policy.fairness_cap == Some(0)
        {
            return Err(ExperimentBuildError::InvalidLimiters);
        }
        if self.requires_downstream.len() != self.k as usize {
            return Err(ExperimentBuildError::InvalidRequiresDownstreamMask {
                len: self.requires_downstream.len(),
                k: self.k as usize,
            });
        }
        if self.kind_class_map.iter().any(|&(wt, cs)| usize::from(wt) >= usize::from(self.w) || (cs as usize) >= self.k as usize) {
            return Err(ExperimentBuildError::InvalidLimiters);
        }
        let mut eff_policy = self.policy;
        if !self.static_window_set {
            eff_policy.static_window_n = self.worker_count as u32;
        }
        let has_d = self.requires_downstream.iter().any(|&d| d);
        if (has_d || eff_policy.c_enabled)
            && (eff_policy.static_window_n == 0 || eff_policy.static_window_n as usize > self.worker_count)
        {
            return Err(ExperimentBuildError::InvalidStaticWindow {
                got: eff_policy.static_window_n,
                n_w: self.worker_count,
            });
        }

        #[cfg(test)]
        {
            if let Some(h) = self.test_hooks.clone() {
                super::executor::set_next_build_test_hooks(h);
            }
            if let Some(v) = self.test_helper_gen_init.clone() {
                super::executor::set_next_build_helper_gen_init(v);
            }
        }

        if self.main_style_groups && self.kind_class_map.is_empty() {
            ExperimentExecutor::from_config(
                self.k,
                self.w,
                self.topology,
                eff_policy,
                self.worker_count,
                self.metadata_budget,
                self.max_pending_tasks,
                self.initial_queue_capacity_per_bucket,
                self.p_park,
                self.requires_downstream,
            )
        } else {
            ExperimentExecutor::from_config_ext(
                self.k,
                self.w,
                self.topology,
                eff_policy,
                self.worker_count,
                self.metadata_budget,
                self.max_pending_tasks,
                self.initial_queue_capacity_per_bucket,
                self.p_park,
                self.requires_downstream,
                self.main_style_groups,
                self.kind_class_map,
            )
        }
        .map_err(|e| match e {
            TopologyConfigError::PredicateFanoutExceeded { .. } => ExperimentBuildError::PredicateFanoutRejected,
            TopologyConfigError::InvalidGeometry => ExperimentBuildError::InvalidLimiters,
        })
    }

    #[cfg(test)]
    pub(crate) fn test_hooks(mut self, hooks: ExperimentTestHooks) -> Self { self.test_hooks = Some(hooks); self }
    #[cfg(test)]
    pub(crate) fn test_with_helper_gen_init(mut self, initial_per_stripe: Vec<u64>) -> Self {
        self.test_helper_gen_init = Some(initial_per_stripe);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t_builder_policy_defaults_and_sticky_mode_mapping() {
        let p = ExperimentPolicyConfig::stage_a();
        assert!(p.sticky && p.tier_highest && !p.preserve_on_floor && !p.c_enabled);
        assert_eq!((p.q_limit, p.static_window_n, p.clock_check_interval), (64, 16, 16));
        let pf = ExperimentPolicyConfig::for_factors(false, false, true, true, 7);
        assert!(!pf.sticky && !pf.tier_highest && pf.c_enabled && pf.preserve_on_floor);
        assert_eq!(pf.static_window_n, 7);

        let b = ExperimentBuilder::new(4, 4)
            .sticky_mode(StickyMode::StickyFIFO);
        assert_eq!(b.policy.q_limit, u32::MAX);
        assert!(!b.policy.sticky_q_bounded);
        assert_eq!(b.policy.t_limit, Duration::MAX);

        let b2 = ExperimentBuilder::new(4, 4)
            .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 8, max_slice_t: Duration::from_millis(5) });
        assert_eq!(b2.policy.q_limit, 8);
        assert!(b2.policy.sticky_q_bounded);

        assert_eq!(
            ExperimentBuilder::new(4, 4).p_park(0).build().err(),
            Some(ExperimentBuildError::InvalidPpark)
        );
        assert_eq!(
            ExperimentBuilder::new(4, 4).worker_count(0).build().err(),
            Some(ExperimentBuildError::InvalidWorkerCount { got: 0, max: crate::tiered_basin::core::MAX_WORKERS })
        );
        assert_eq!(
            ExperimentBuilder::new(4, 4).policy(ExperimentPolicyConfig { clock_check_interval: 8, ..p }).build().err(),
            Some(ExperimentBuildError::InvalidLimiters)
        );
    }
}
