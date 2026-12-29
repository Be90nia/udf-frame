use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread::JoinHandle;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WindowClass { Saturated, AppLimited, InsufficientObservation }

impl WindowClass {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Saturated => "SATURATED",
            Self::AppLimited => "APP_LIMITED",
            Self::InsufficientObservation => "INSUFFICIENT_OBSERVATION",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubCause { SkewContaminated, LowCompWin }

impl SubCause {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::SkewContaminated => "SKEW_CONTAMINATED",
            Self::LowCompWin => "LOW_COMP_WIN",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ControllerParams {
    pub t_ctrl_ms: u64,          // 50
    pub sample_interval_ms: u64, // 5
    pub min_samples: u64,        // 4
    pub gain: f64,               // 1.15
    pub w_bw: usize,             // 2
    pub w_rt: usize,             // 4
    pub deadband: f64,           // 0.10
    pub n_min: u32,              // 1
    pub tau_skew_ns: u64,        // 1_000_000
    pub skew_invalid_pct: u64,   // 10
    pub out_of_domain_pct: u64,  // 20
}

impl ControllerParams {
    pub(crate) fn formal_defaults() -> Self {
        Self {
            t_ctrl_ms: 50, sample_interval_ms: 5, min_samples: 4, gain: 1.15,
            w_bw: 2, w_rt: 4, deadband: 0.10, n_min: 1,
            tau_skew_ns: 1_000_000, skew_invalid_pct: 10, out_of_domain_pct: 20,
        }
    }
}

pub(crate) fn sample_skew_ns(t_lease_ns: u64, t_q_start_ns: u64, t_q_end_ns: u64) -> u64 {
    t_q_start_ns.abs_diff(t_lease_ns).max(t_q_end_ns.abs_diff(t_lease_ns))
}

pub(crate) fn skew_sample_valid(skew_ns: u64, tau_skew_ns: u64) -> bool { skew_ns <= tau_skew_ns }

pub(crate) fn non_starved_demand_of(free_samples: u64, starved_free_samples: u64) -> bool {
    free_samples == 0 || 2u128 * (starved_free_samples as u128) < (free_samples as u128)
}

pub(crate) fn skew_invalid_win_of(invalid_skew_samples: u64, total_obs_samples: u64) -> bool {
    total_obs_samples == 0 || 10u128 * (invalid_skew_samples as u128) > (total_obs_samples as u128)
}

pub(crate) fn classify_window(
    non_starved_demand: bool,
    comp_win: u64,
    min_samples: u64,
    skew_invalid_win: bool,
) -> (WindowClass, Option<SubCause>) { todo!() }

pub(crate) fn slew_step(n_k: u32) -> u32 { let s = (n_k + 3) / 4; if s < 1 { 1 } else { s } }

pub(crate) fn apply_deadband_slew(n_k: u32, raw_target: u64, n_min: u32, n_max: u32) -> u32 { todo!() }

#[derive(Clone, Copy, Debug)]
pub(crate) struct ControlSample {
    pub free_samples: u64,
    pub starved_free_samples: u64,
    pub invalid_skew_samples: u64,
    pub total_obs_samples: u64,
    pub comp_win: u64,
    pub win_rt_min_ns: Option<u64>,
    pub window_dt_s: f64,
    pub in_measurement_window: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ControlDecision {
    pub window_class: WindowClass,
    pub sub_cause: Option<SubCause>,
    pub n_prev: u32,
    pub n_next: u32,
    pub filter_updated: bool,
    pub out_of_domain: bool,
}

pub(crate) struct CController {
    pub params: ControllerParams,
    pub n_w: u32,
    pub n_max: u32,
    pub n_static: u32,
    pub n_k: u32,
    pub rt_static_s: f64,        // 单位秒 f64；直接由 PREREG 顶层键 RT_static（f64 秒）传入，离线来源为 min(win_rt_min_ns) / 1e9
    pub bw_hist: VecDeque<f64>,
    pub rt_hist: VecDeque<f64>,
    pub meas_closed_windows: u64,
    pub meas_insufficient_windows: u64,
    pub fallback_takeover_pending: bool,
}

impl CController {
    pub(crate) fn new(n_w: u32, n_static: u32, rt_static_s: f64, params: ControllerParams) -> Self { todo!() }
    pub(crate) fn n_k(&self) -> u32 { self.n_k }
    pub(crate) fn is_out_of_domain(&self) -> bool {
        self.meas_insufficient_windows * 100 > self.meas_closed_windows * self.params.out_of_domain_pct
    }
    pub(crate) fn on_window_close(&mut self, s: &ControlSample) -> ControlDecision { todo!() }
}

pub(crate) trait QdReader: Send + Sync {
    fn read_qd_ns(&self) -> (u64, u64, u64); // (q_d, t_q_start_ns, t_q_end_ns)，内部逐组单锁读取，调用方/返回均不持锁
}

pub(crate) struct CControllerThread {
    pub stop: Arc<AtomicBool>,
    pub handle: Option<JoinHandle<()>>,
}

pub(crate) fn spawn_c_controller(
    controller: CController,
    gate: Arc<super::lease_gate::WindowGate>,
    reader: Arc<dyn QdReader>,
    comp_and_rt_reader: Arc<dyn Fn() -> (u64, Option<u64>) + Send + Sync>,
) -> CControllerThread { todo!() }
