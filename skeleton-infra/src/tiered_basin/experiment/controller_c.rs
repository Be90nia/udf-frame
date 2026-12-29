use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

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

/// F20 领域外裁决 reason 固定码（对应 C 性能假设裁决 INCONCLUSIVE，而非 PASS/FAIL）。
pub(crate) const OUT_OF_DOMAIN_REASON_CODE: &str = "OUT_OF_DOMAIN_INSUFFICIENT_OBSERVATION";
pub(crate) const OUT_OF_DOMAIN_VERDICT: &str = "INCONCLUSIVE";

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
) -> (WindowClass, Option<SubCause>) {
    // skew 污染无条件优先于 APP_LIMITED；其次非饱和饥渴 AppLimited；再判低完成样本；其余饱和。
    if skew_invalid_win || (non_starved_demand && comp_win < min_samples) {
        let cause = if skew_invalid_win { SubCause::SkewContaminated } else { SubCause::LowCompWin };
        (WindowClass::InsufficientObservation, Some(cause))
    } else if !non_starved_demand {
        (WindowClass::AppLimited, None)
    } else {
        (WindowClass::Saturated, None)
    }
}

pub(crate) fn slew_step(n_k: u32) -> u32 { let s = (n_k + 3) / 4; if s < 1 { 1 } else { s } }

pub(crate) fn apply_deadband_slew(n_k: u32, raw_target: u64, n_min: u32, n_max: u32) -> u32 {
    let n_k = n_k.clamp(n_min, n_max);
    let n_k64 = u64::from(n_k);
    // 整数死区：max(1, ceil(N_k * 0.10))，abs_diff < db 时保持 N_k。
    let db = ((n_k64 + 9) / 10).max(1);
    if raw_target.abs_diff(n_k64) < db {
        return n_k;
    }
    let step = u64::from(slew_step(n_k));
    let lo = n_k64.saturating_sub(step).max(u64::from(n_min));
    let hi = n_k64.saturating_add(step).min(u64::from(n_max));
    raw_target.clamp(lo, hi.max(lo)) as u32
}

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
    pub(crate) fn new(n_w: u32, n_static: u32, rt_static_s: f64, params: ControllerParams) -> Self {
        let n_max = n_w.max(params.n_min);
        let n_static_c = n_static.clamp(params.n_min, n_max);
        Self {
            params,
            n_w,
            n_max,
            n_static: n_static_c,
            n_k: n_static_c,
            rt_static_s,
            // 预分配固定容量环形双端队列，避免控制器稳态运行期重复堆扩容；历史长度恒定 <= W_bw/W_rt。
            bw_hist: VecDeque::with_capacity(params.w_bw.max(1)),
            rt_hist: VecDeque::with_capacity(params.w_rt.max(1)),
            meas_closed_windows: 0,
            meas_insufficient_windows: 0,
            fallback_takeover_pending: false,
        }
    }

    pub(crate) fn n_k(&self) -> u32 { self.n_k }

    pub(crate) fn is_out_of_domain(&self) -> bool {
        self.meas_insufficient_windows.saturating_mul(100)
            > self.meas_closed_windows.saturating_mul(self.params.out_of_domain_pct)
    }

    pub(crate) fn on_window_close(&mut self, s: &ControlSample) -> ControlDecision {
        let non_starved = non_starved_demand_of(s.free_samples, s.starved_free_samples);
        let skew_invalid = skew_invalid_win_of(s.invalid_skew_samples, s.total_obs_samples);
        let (window_class, sub_cause) =
            classify_window(non_starved, s.comp_win, self.params.min_samples, skew_invalid);
        let n_prev = self.n_k;

        if s.in_measurement_window {
            self.meas_closed_windows = self.meas_closed_windows.saturating_add(1);
            if window_class == WindowClass::InsufficientObservation {
                self.meas_insufficient_windows = self.meas_insufficient_windows.saturating_add(1);
            }
        }

        // TTL 回退后接管：本窗口边界先恢复 N_static，从下一窗口起再按公式控制。
        if std::mem::take(&mut self.fallback_takeover_pending) {
            self.n_k = self.n_static.clamp(self.params.n_min, self.n_max);
            return ControlDecision {
                window_class,
                sub_cause,
                n_prev,
                n_next: self.n_k,
                filter_updated: false,
                out_of_domain: self.is_out_of_domain(),
            };
        }

        let mut filter_updated = false;
        if window_class == WindowClass::Saturated {
            if s.window_dt_s.is_finite() && s.window_dt_s > 0.0 {
                self.bw_hist.push_back(s.comp_win as f64 / s.window_dt_s);
                while self.bw_hist.len() > self.params.w_bw {
                    self.bw_hist.pop_front();
                }
            }
            if let Some(v) = s.win_rt_min_ns.filter(|v| *v > 0) {
                self.rt_hist.push_back(v as f64 / 1e9);
                while self.rt_hist.len() > self.params.w_rt {
                    self.rt_hist.pop_front();
                }
            }
            filter_updated = !self.bw_hist.is_empty();
            if filter_updated {
                let bw_hat = self.bw_hist.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let rt_hat = if self.rt_hist.is_empty() {
                    self.rt_static_s
                } else {
                    self.rt_hist.iter().copied().fold(f64::INFINITY, f64::min)
                };
                let raw_f = self.params.gain * bw_hat * rt_hat;
                if raw_f.is_finite() && raw_f > 0.0 {
                    let raw_target = raw_f.ceil().min(u64::MAX as f64) as u64;
                    self.n_k = apply_deadband_slew(self.n_k, raw_target, self.params.n_min, self.n_max);
                }
            }
        }

        ControlDecision {
            window_class,
            sub_cause,
            n_prev,
            n_next: self.n_k,
            filter_updated,
            out_of_domain: self.is_out_of_domain(),
        }
    }
}

pub(crate) trait QdReader: Send + Sync {
    fn read_qd_ns(&self) -> (u64, u64, u64); // (q_d, t_q_start_ns, t_q_end_ns)，内部逐组单锁读取，调用方/返回均不持锁
}

pub(crate) struct CControllerThread {
    pub stop: Arc<AtomicBool>,
    pub handle: Option<JoinHandle<()>>,
}

impl Drop for CControllerThread {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// 分段 sleep 到目标时刻；若 stop 被置位立即返回 false，保证关闭延迟为毫秒级而非整窗口 50ms。
fn sleep_until_or_stop(target: Instant, sample_interval: Duration, stop: &AtomicBool) -> bool {
    loop {
        if stop.load(Ordering::Acquire) {
            return false;
        }
        let now = Instant::now();
        if now >= target {
            return true;
        }
        let remaining = target.saturating_duration_since(now);
        let slice = remaining.min(sample_interval).min(Duration::from_millis(2));
        std::thread::sleep(slice);
    }
}

pub(crate) fn spawn_c_controller(
    controller: CController,
    gate: Arc<super::lease_gate::WindowGate>,
    reader: Arc<dyn QdReader>,
    comp_and_rt_reader: Arc<dyn Fn() -> (u64, Option<u64>) + Send + Sync>,
) -> CControllerThread {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_t = Arc::clone(&stop);
    let handle = std::thread::Builder::new()
        .name("c-window-controller".to_string())
        .spawn(move || {
            use super::lease_gate::{mono_instant_ns, mono_now_ms};
            let t_ctrl = Duration::from_millis(controller.params.t_ctrl_ms.max(1));
            let sample_interval = Duration::from_millis(controller.params.sample_interval_ms.max(1));
            let sample_every_ms = (t_ctrl.as_millis() as u64 / sample_interval.as_millis() as u64).max(1);
            let params = controller.params;
            let mut ctrl = controller;
            let start = Instant::now();
            let mut k: u64 = 0;
            let mut last_fallback_active = gate.stats().fallback_active;

            loop {
                if stop_t.load(Ordering::Acquire) {
                    break;
                }
                let window_start = start + t_ctrl.saturating_mul(k as u32);
                let window_end = window_start + t_ctrl;
                let mut free_samples = 0u64;
                let mut starved_free_samples = 0u64;
                let mut invalid_skew_samples = 0u64;
                let mut total_obs_samples = 0u64;

                for j in 0..sample_every_ms {
                    let target = window_start + sample_interval.saturating_mul(j as u32);
                    if !sleep_until_or_stop(target, sample_interval, &stop_t) {
                        return;
                    }
                    // 采样时同步刷新控制器心跳与单调毫秒缓存，避免正常采样期误触 TTL。
                    gate.controller_heartbeat(mono_now_ms());
                    // 顺序铁律：先短锁 lease_mu 读 (active, N_k, t_lease) 并放锁，再读队列 q_d。
                    let (active_inflight, cap_n_k, t_lease_inst) = gate.snapshot_inflight_cap();
                    let t_lease_ns = mono_instant_ns(t_lease_inst);
                    let (q_d, t_q_start_ns, t_q_end_ns) = reader.read_qd_ns();
                    let skew_ns = sample_skew_ns(t_lease_ns, t_q_start_ns, t_q_end_ns);
                    total_obs_samples += 1;
                    if skew_sample_valid(skew_ns, params.tau_skew_ns) {
                        if active_inflight < cap_n_k {
                            free_samples += 1;
                            if q_d == 0 {
                                starved_free_samples += 1;
                            }
                        }
                    } else {
                        invalid_skew_samples += 1;
                    }
                }

                if !sleep_until_or_stop(window_end, sample_interval, &stop_t) {
                    break;
                }
                let (comp_win, win_rt_min_ns) = comp_and_rt_reader();
                let sample = ControlSample {
                    free_samples,
                    starved_free_samples,
                    invalid_skew_samples,
                    total_obs_samples,
                    comp_win,
                    win_rt_min_ns,
                    window_dt_s: window_end.saturating_duration_since(window_start).as_secs_f64(),
                    in_measurement_window: true,
                };
                let fb = gate.stats().fallback_active;
                if fb != last_fallback_active {
                    ctrl.fallback_takeover_pending = true;
                    last_fallback_active = fb;
                }
                let decision = ctrl.on_window_close(&sample);
                let now_ms = mono_now_ms();
                if decision.n_next != decision.n_prev {
                    gate.set_cap_internal(u64::from(decision.n_next), now_ms);
                } else {
                    gate.controller_heartbeat(now_ms);
                }
                k = k.saturating_add(1);
            }
        })
        .expect("spawn c controller thread");

    CControllerThread { stop, handle: Some(handle) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiered_basin::experiment::lease_gate::{test_park_hub, WindowGate};
    use std::sync::mpsc::channel;

    #[test]
    fn t_f20_t1_slew_exhaustive_and_no_old_quarter_text() {
        for n_max in [8u32, 16, 64] {
            for n_k in 1..=n_max {
                let step = slew_step(n_k);
                assert_eq!(step, (n_k + 3) / 4);
                assert!((1..=n_k).contains(&step), "1 <= step <= N_k at N_k={n_k}");
                if n_k % 4 == 0 {
                    assert_eq!(step, n_k / 4, "multiple of 4 gives exact 25% step");
                }
                if n_k >= 2 {
                    assert!(2 * step <= n_k, "N_k>=2 implies step/N_k <= 50%: step={step}, N_k={n_k}");
                    assert!(step <= (n_k + 1) / 2, "step <= ceil(N_k/2)");
                }
                for raw_target in 0..=(u64::from(2 * n_max) + 2) {
                    let next = apply_deadband_slew(n_k, raw_target, 1, n_max);
                    assert!((1..=n_max).contains(&next));
                    assert!(next.abs_diff(n_k) <= step, "|N_{{k+1}} - N_k| <= step: n_k={n_k}, raw={raw_target}, next={next}");
                    // 死区外目标被限速夹取，死区内保持原值。
                    let db = ((u64::from(n_k) + 9) / 10).max(1);
                    if raw_target.abs_diff(u64::from(n_k)) < db {
                        assert_eq!(next, n_k, "deadband must hold N_k");
                    } else {
                        let lo = u64::from(n_k.saturating_sub(step)).max(1);
                        let hi = (u64::from(n_k) + u64::from(step)).min(u64::from(n_max));
                        assert_eq!(u64::from(next), raw_target.clamp(lo, hi));
                    }
                }
            }
        }
        let steps_1_7: Vec<u32> = (1..=7).map(slew_step).collect();
        assert_eq!(steps_1_7, vec![1, 1, 1, 1, 2, 2, 2]);

        // 撤回旧承诺文字断言：分段构造 needle 避免测试源码自身包含字面量造成假红。
        let banned: String = ["每窗口最", "多 ±", "25", "%"].concat();
        assert!(!include_str!("controller_c.rs").contains(&banned), "old +/-25% promise withdrawn");
        // 死区独立性质：N_k=20 时 raw_target=20±1 保持不动，raw_target=18 且 diff=2 >= db(2) 才动（step=5 夹取到 18）。
        assert_eq!(apply_deadband_slew(20, 21, 1, 32), 20);
        assert_eq!(apply_deadband_slew(20, 18, 1, 32), 18);
        assert_eq!(apply_deadband_slew(20, 40, 1, 32), 25, "slew step for N_k=20 is 5");
    }

    #[test]
    fn t_f20_t2_three_state_truth_table_filter_hold_and_20pct_gate() {
        let mut counts = (0u32, 0u32, 0u32); // (insufficient, app_limited, saturated)
        for nsd in [false, true] {
            for comp_win in [0u64, 3, 4, 20] {
                for skew in [false, true] {
                    let (cls, sub) = classify_window(nsd, comp_win, 4, skew);
                    if skew {
                        assert_eq!(cls, WindowClass::InsufficientObservation);
                        assert_eq!(sub, Some(SubCause::SkewContaminated));
                    } else if !nsd {
                        assert_eq!((cls, sub), (WindowClass::AppLimited, None));
                    } else if comp_win < 4 {
                        assert_eq!(cls, WindowClass::InsufficientObservation);
                        assert_eq!(sub, Some(SubCause::LowCompWin));
                    } else {
                        assert_eq!((cls, sub), (WindowClass::Saturated, None));
                    }
                    match cls {
                        WindowClass::InsufficientObservation => counts.0 += 1,
                        WindowClass::AppLimited => counts.1 += 1,
                        WindowClass::Saturated => counts.2 += 1,
                    }
                }
            }
        }
        assert_eq!(counts, (10, 4, 2), "F20 16-combo truth table exact 10/4/2 distribution");
        assert_eq!(WindowClass::Saturated.as_str(), "SATURATED");
        assert_eq!(WindowClass::AppLimited.as_str(), "APP_LIMITED");
        assert_eq!(WindowClass::InsufficientObservation.as_str(), "INSUFFICIENT_OBSERVATION");
        assert_eq!(SubCause::SkewContaminated.as_str(), "SKEW_CONTAMINATED");
        assert_eq!(SubCause::LowCompWin.as_str(), "LOW_COMP_WIN");

        let params = ControllerParams::formal_defaults();
        let mut ctrl = CController::new(16, 8, 0.01, params);
        let sat_sample = |comp| ControlSample {
            free_samples: 0, starved_free_samples: 0, invalid_skew_samples: 0, total_obs_samples: 10,
            comp_win: comp, win_rt_min_ns: Some(10_000_000), window_dt_s: 0.05, in_measurement_window: true,
        };
        for _ in 0..3 {
            let d = ctrl.on_window_close(&sat_sample(40));
            assert_eq!(d.window_class, WindowClass::Saturated);
            assert!(d.filter_updated);
        }
        assert!(!ctrl.bw_hist.is_empty() && ctrl.bw_hist.len() <= 2);
        assert!(!ctrl.rt_hist.is_empty() && ctrl.rt_hist.len() <= 4);
        let bw_snap = ctrl.bw_hist.clone();
        let rt_snap = ctrl.rt_hist.clone();
        let n_snap = ctrl.n_k();

        // 5 个 InsufficientObservation（含 comp_win=2 LOW_COMP_WIN 与 skew SKEW_CONTAMINATED）滤波与 N_k 零变化。
        for i in 0..5 {
            let mut s = sat_sample(20);
            if i % 2 == 0 {
                s.comp_win = 2; // nsd=true (free=0), comp=2 < 4 -> LowCompWin
            } else {
                s.invalid_skew_samples = 2;
                s.comp_win = 20;
            }
            let d = ctrl.on_window_close(&s);
            assert_eq!(d.window_class, WindowClass::InsufficientObservation);
            assert_eq!(d.n_prev, d.n_next);
            assert!(!d.filter_updated);
            assert_eq!(ctrl.n_k(), n_snap);
            assert_eq!(ctrl.bw_hist, bw_snap);
            assert_eq!(ctrl.rt_hist, rt_snap);
        }
        // 5 个 AppLimited 同样保持 N_k 与滤波器不变。
        for _ in 0..5 {
            let d = ctrl.on_window_close(&ControlSample {
                free_samples: 10, starved_free_samples: 8, invalid_skew_samples: 0, total_obs_samples: 10,
                comp_win: 0, win_rt_min_ns: None, window_dt_s: 0.05, in_measurement_window: true,
            });
            assert_eq!(d.window_class, WindowClass::AppLimited);
            assert_eq!((d.sub_cause, d.filter_updated), (None, false));
            assert_eq!(d.n_next, n_snap);
            assert_eq!(ctrl.bw_hist, bw_snap);
            assert_eq!(ctrl.rt_hist, rt_snap);
        }

        // C-ISO 纯 CPU 负载纯逻辑：q_d 恒 0 且窗口许可有空闲（free=10, starved_free=10）→ 判 APP_LIMITED，
        // N_k 恒不变、滤波器不更新、非饱和识别计入 V2 口径，绝不误判 INSUFFICIENT_OBSERVATION 污染领域外比例。
        for _ in 0..20 {
            assert!(!non_starved_demand_of(10, 10));
            let d = ctrl.on_window_close(&ControlSample {
                free_samples: 10, starved_free_samples: 10, invalid_skew_samples: 0, total_obs_samples: 10,
                comp_win: 0, win_rt_min_ns: None, window_dt_s: 0.05, in_measurement_window: true,
            });
            assert_eq!((d.window_class, d.sub_cause), (WindowClass::AppLimited, None));
            assert_eq!(d.n_next, n_snap);
            assert!(!d.filter_updated);
        }
        assert_eq!(ctrl.bw_hist, bw_snap);
        assert_eq!(ctrl.rt_hist, rt_snap);

        // 20% / 21% 精确边界（分母严格为测量区间闭合窗口总数）。
        let mut c20 = CController::new(16, 8, 0.01, params);
        for i in 0..100 {
            let s = if i < 20 { sat_sample(2) } else { sat_sample(40) };
            c20.on_window_close(&s);
        }
        assert_eq!((c20.meas_closed_windows, c20.meas_insufficient_windows), (100, 20));
        assert!(!c20.is_out_of_domain(), "20/100 == 20% must NOT trigger OUT_OF_DOMAIN");
        // 最后一个窗口的 out_of_domain 字段同样为 false（再补一个非测量窗不触发测量计数）。
        c20.on_window_close(&ControlSample { in_measurement_window: false, ..sat_sample(2) });
        assert_eq!(c20.meas_closed_windows, 100);
        assert_eq!(c20.meas_insufficient_windows, 20);

        let mut c21 = CController::new(16, 8, 0.01, params);
        for i in 0..100 {
            let s = if i < 21 { sat_sample(2) } else { sat_sample(40) };
            let d = c21.on_window_close(&s);
            if i == 99 {
                assert!(d.out_of_domain);
            }
        }
        assert_eq!((c21.meas_closed_windows, c21.meas_insufficient_windows), (100, 21));
        assert!(c21.is_out_of_domain(), "21/100 == 21% > 20% must trigger OUT_OF_DOMAIN");
        assert_eq!(OUT_OF_DOMAIN_VERDICT, "INCONCLUSIVE");
        assert_eq!(OUT_OF_DOMAIN_REASON_CODE, "OUT_OF_DOMAIN_INSUFFICIENT_OBSERVATION");

        // TTL 回退接管标志：置位后下一窗口先恢复 n_static，从下一窗口起恢复公式控制。
        let mut cf = CController::new(16, 6, 0.01, params);
        cf.fallback_takeover_pending = true;
        cf.n_k = 2;
        let d = cf.on_window_close(&sat_sample(40));
        assert_eq!(d.n_next, 6, "takeover window restores N_static");
        assert!(!cf.fallback_takeover_pending);
    }

    #[test]
    fn t_f20_t3_skew_exact_boundary_and_ten_sample_pct() {
        // 恰 1ms 边界有效、>1ms 无效。
        assert_eq!(sample_skew_ns(10_000_000, 10_000_000, 11_000_000), 1_000_000);
        assert!(skew_sample_valid(sample_skew_ns(10_000_000, 10_000_000, 11_000_000), 1_000_000));
        assert_eq!(sample_skew_ns(10_000_000, 10_000_000, 11_000_001), 1_000_001);
        assert!(!skew_sample_valid(sample_skew_ns(10_000_000, 10_000_000, 11_000_001), 1_000_000));
        assert_eq!(sample_skew_ns(0, 900_000, 1_000_000), 1_000_000);
        assert_eq!(sample_skew_ns(0, 900_000, 1_000_001), 1_000_001);
        assert!(sample_skew_ns(0, 2_000_000, 0) > 1_000_000, "2ms thread pause skew invalid");

        // 10 点采样 10% 边界。
        assert!(!skew_invalid_win_of(1, 10), "1/10 = 10% is NOT > 10%");
        assert!(skew_invalid_win_of(2, 10), "2/10 = 20% > 10%");
        assert!(skew_invalid_win_of(0, 0), "zero observations -> skew_invalid/evidence insufficient");

        // 模拟 10 点采样计数累积：无效样本不计 free/starved_free，只计 invalid 与 total_obs。
        let (t_lease, t_qs, t_qe_ok, t_qe_bad) = (10_000_000u64, 10_000_000u64, 11_000_000u64, 11_000_001u64);
        let run_samples = |bad_count: u64| -> (u64, u64, u64, u64) {
            let (mut free, mut starved, mut invalid, mut total) = (0, 0, 0, 0);
            for i in 0..10 {
                let qe = if i < bad_count { t_qe_bad } else { t_qe_ok };
                let skew = sample_skew_ns(t_lease, t_qs, qe);
                total += 1;
                if skew_sample_valid(skew, 1_000_000) {
                    // active_inflight(1) < N_k(2) 为空闲采样，且 q_d == 0 断粮
                    free += 1;
                    starved += 1;
                } else {
                    invalid += 1;
                }
            }
            (free, starved, invalid, total)
        };
        let (f1, s1, i1, t1) = run_samples(1);
        assert_eq!((f1, s1, i1, t1), (9, 9, 1, 10));
        let (f2, s2, i2, t2) = run_samples(2);
        assert_eq!((f2, s2, i2, t2), (8, 8, 2, 10));
        // 10 个无效样本占比 10% 时 skew_invalid=false 且 free=9 全断粮 -> APP_LIMITED；
        // 2 个无效样本（20%）时 skew_invalid=true 无条件覆盖 APP_LIMITED 判据 -> SKEW_CONTAMINATED。
        let d1 = classify_window(non_starved_demand_of(f1, s1), 20, 4, skew_invalid_win_of(i1, t1));
        assert_eq!(d1, (WindowClass::AppLimited, None));
        let d2 = classify_window(non_starved_demand_of(f2, s2), 20, 4, skew_invalid_win_of(i2, t2));
        assert_eq!(d2, (WindowClass::InsufficientObservation, Some(SubCause::SkewContaminated)));
    }

    /// QdReader 并发测试夹具：4 个独立锁分片模拟 D 队列深度。
    struct ShardQdReader {
        shards: Vec<super::super::lock_audit::AuditMutex<u64>>,
    }

    impl QdReader for ShardQdReader {
        fn read_qd_ns(&self) -> (u64, u64, u64) {
            use super::super::lease_gate::mono_now_ns;
            let t_q_start_ns = mono_now_ns();
            let mut q_d = 0u64;
            for s in &self.shards {
                // 每次只取一把分片锁读完立即释放，绝不同时持两把队列锁。
                let g = s.lock();
                q_d = q_d.saturating_add(*g);
                drop(g);
            }
            let t_q_end_ns = mono_now_ns();
            (q_d, t_q_start_ns, t_q_end_ns)
        }
    }

    fn make_shard_reader() -> Arc<ShardQdReader> {
        use super::super::lock_audit::{AuditMutex, LockId};
        Arc::new(ShardQdReader {
            shards: (0..4).map(|i| AuditMutex::new(10 + i as u64, LockId::ShardSMu(i))).collect(),
        })
    }

    /// 离散 1ms 模型（移植自 c_model_sim.py / f20_model_check.py，外部相位用确定性 LCG 产生 20..50 窗抖动）。
    struct ModelOut {
        records: Vec<(f64, WindowClass, u32, u32, u64, u64, u64, u64, bool)>,
        tp_good: f64,
        meas_closed: u64,
        meas_insuff: u64,
    }

    fn lcg_phases(seed: u64, t_total: f64, w_low: u64, w_high: u64) -> Vec<(f64, u64)> {
        let mut st = seed;
        let mut t = 0.0f64;
        let mut cur = w_low;
        let mut phases = vec![(0.0, cur)];
        while t < t_total + 15.0 {
            st = st.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let rwin = 20 + ((st >> 32) % 31);
            t = (t + (rwin as f64) * 0.05).round_6();
            cur = if cur == w_low { w_high } else { w_low };
            phases.push((t, cur));
        }
        phases
    }

    trait Round6 { fn round_6(self) -> f64; }
    impl Round6 for f64 { fn round_6(self) -> f64 { (self * 1e6).round() / 1e6 } }

    fn w_svc_at(phases: &[(f64, u64)], t: f64) -> u64 {
        let mut w = phases[0].1;
        for &(pt, pw) in phases {
            if pt <= t + 1e-9 { w = pw } else { break }
        }
        w
    }

    fn run_discrete_model(
        n_static: u32,
        scenario: &str,
        phase_seed: u64,
        c_enabled: bool,
        h_s: f64,
        tqd: f64,
        n_max: u32,
    ) -> ModelOut {
        let n_w = 16usize;
        let n_cores = 8.0f64;
        let cpu_w = 0.005f64;
        let t_dur = 8.0f64;
        let warm = 1.0f64;
        let min_samples = 4u64;
        let t_total = warm + t_dur;
        let phases: Vec<(f64, u64)> = match scenario {
            "steady_sat" | "steady_nmax" => vec![(0.0, 4)],
            "quiet_pulses" => vec![(0.0, 8)],
            _ => lcg_phases(phase_seed, t_total, 2, u64::from(n_max)),
        };

        let mut params = ControllerParams::formal_defaults();
        params.n_min = 1;
        let mut ctrl = CController::new(n_w as u32, n_static, h_s, params);
        // 与 Python 模型一致：N_max 取模型配置值。
        ctrl.n_max = n_max;

        let cap_c = 64i64;
        let max_qd = 5000i64;
        let mut q_c = cap_c;
        let mut q_d = 32i64;
        let mut w_st = [0u8; 16]; // 0 idle, 1 cpu, 2 down
        let mut w_cpu_rem = [0.0f64; 16];
        let mut w_svcq_t = [0.0f64; 16];
        let mut svc_q: Vec<usize> = Vec::new();
        let mut active_svc: Vec<(usize, f64, f64)> = Vec::new();
        let mut good_c_meas = 0u64;
        let mut good_d_meas = 0u64;
        let mut comp_d_total = 0u64;
        let mut last_t = 0.0f64;
        let mut n_k = n_static;
        let mut prev_comp_d = 0u64;
        let mut prev_tick_t = 0.0f64;
        let mut rt_durs_win: Vec<f64> = Vec::new();
        let mut rr = 0u64;
        let mut arrival_acc = 0.0f64;
        let mut s_free = 0u64;
        let mut s_starved = 0u64;
        let meas_start = warm;
        let meas_end = warm + t_dur;
        let total_steps = (t_total / 0.001).round() as u64;
        let tick_every = (0.05f64 / 0.001f64).round() as u64; // 50
        let sample_every = (0.005f64 / 0.001f64).round() as u64; // 5
        let mut records = Vec::new();

        for s in 0..total_steps {
            let t = (s as f64 * 0.001 * 1e9).round() / 1e9;
            let dt_eff = t - last_t;
            last_t = t;
            let mod3 = t % 3.0;
            let lam = if scenario == "steady_sat" || scenario == "steady_nmax" {
                10000.0
            } else if scenario == "quiet_pulses" {
                if mod3 < 0.5 { 3000.0 } else { 20.0 }
            } else {
                3000.0
            };
            arrival_acc += lam * dt_eff;
            let n_arr = arrival_acc as i64;
            arrival_acc -= n_arr as f64;
            q_d = (q_d + n_arr).min(max_qd);
            if q_c < cap_c { q_c = cap_c; }

            let n_cpu = w_st.iter().filter(|&&x| x == 1).count();
            if n_cpu > 0 {
                let rate = (n_cores / n_cpu as f64).min(1.0);
                for i in 0..n_w {
                    if w_st[i] == 1 {
                        w_cpu_rem[i] -= rate * dt_eff;
                        if w_cpu_rem[i] <= 1e-12 {
                            w_st[i] = 0;
                            if meas_start - 1e-9 <= t && t < meas_end - 1e-9 {
                                good_c_meas += 1;
                            }
                        }
                    }
                }
            }

            // 完成纯服务（按 ft 升序处理，与 Python sorted(key=ft) 一致）。
            let mut fin_idx: Vec<usize> = (0..active_svc.len()).filter(|&i| active_svc[i].2 <= t + 1e-12).collect();
            fin_idx.sort_by(|&a, &b| active_svc[a].2.partial_cmp(&active_svc[b].2).unwrap());
            let still: Vec<(usize, f64, f64)> = active_svc.iter().filter(|a| a.2 > t + 1e-12).copied().collect();
            let mut rt_new = Vec::with_capacity(fin_idx.len());
            for &idx in &fin_idx {
                let (wid, st_svc, ft) = active_svc[idx];
                rt_new.push(ft - st_svc);
                comp_d_total += 1;
                if meas_start - 1e-9 <= t && t < meas_end - 1e-9 { good_d_meas += 1; }
                w_st[wid] = 0;
            }
            // 按原 Python 顺序把 rt_durs_win 追加（顺序不影响 min）。
            rt_durs_win.extend(rt_new);
            active_svc = still;

            while !svc_q.is_empty() && (t - w_svcq_t[svc_q[0]]) >= tqd {
                let hw = svc_q.remove(0);
                w_st[hw] = 0;
            }
            let w_svc = w_svc_at(&phases, t);
            while !svc_q.is_empty() && active_svc.len() < w_svc as usize {
                let wid = svc_q.remove(0);
                active_svc.push((wid, t, t + h_s));
            }

            for i in 0..n_w {
                if w_st[i] != 0 { continue; }
                let active_leases = w_st.iter().filter(|&&x| x == 2).count();
                let can_d = q_d > 0 && (active_leases as u32) < n_k;
                let can_c = q_c > 0;
                let prefer_c = rr % 2 == 1;
                rr += 1;
                let ch = if prefer_c && can_c { 1 } else if !prefer_c && can_d { 2 } else if can_c { 1 } else if can_d { 2 } else { 0 };
                if ch == 1 {
                    q_c -= 1; w_st[i] = 1; w_cpu_rem[i] = cpu_w;
                } else if ch == 2 {
                    q_d -= 1; w_st[i] = 2; w_svcq_t[i] = t; svc_q.push(i);
                }
            }

            if (s + 1) % sample_every == 0 {
                let active_l_now = w_st.iter().filter(|&&x| x == 2).count() as u32;
                if active_l_now < n_k {
                    s_free += 1;
                    if q_d == 0 { s_starved += 1; }
                }
            }

            if (s + 1) % tick_every == 0 {
                let t_k = ((t + 0.001) * 1e6).round() / 1e6;
                let comp_win = comp_d_total - prev_comp_d;
                let window_dt = t_k - prev_tick_t;
                let q_d_close = q_d.max(0) as u64;
                let active_close = w_st.iter().filter(|&&x| x == 2).count() as u64;
                let win_rt_min = rt_durs_win.iter().copied().fold(None, |acc: Option<f64>, v| Some(acc.map_or(v, |m| m.min(v))));
                prev_comp_d = comp_d_total;
                prev_tick_t = t_k;
                rt_durs_win.clear();
                let free_win = s_free;
                let starved_win = s_starved;
                s_free = 0;
                s_starved = 0;

                if t_k >= meas_start - 1e-9 {
                    let n_prev = n_k;
                    let win_rt_min_ns = win_rt_min.map(|v| (v * 1e9).round() as u64);
                    let decision = if c_enabled {
                        let d = ctrl.on_window_close(&ControlSample {
                            free_samples: free_win,
                            starved_free_samples: starved_win,
                            invalid_skew_samples: 0,
                            total_obs_samples: 10,
                            comp_win,
                            win_rt_min_ns,
                            window_dt_s: window_dt,
                            in_measurement_window: true,
                        });
                        n_k = d.n_next;
                        d
                    } else {
                        ControlDecision {
                            window_class: {
                                let nsd = non_starved_demand_of(free_win, starved_win);
                                classify_window(nsd, comp_win, min_samples, false).0
                            },
                            sub_cause: None,
                            n_prev: n_k,
                            n_next: n_k,
                            filter_updated: false,
                            out_of_domain: false,
                        }
                    };
                    let insuff_low = non_starved_demand_of(free_win, starved_win) && comp_win < min_samples;
                    records.push((t_k, decision.window_class, n_prev, n_k, active_close, q_d_close, comp_win, w_svc, insuff_low));
                }
            }
        }
        let meas_closed = ctrl.meas_closed_windows;
        let meas_insuff = ctrl.meas_insufficient_windows;
        ModelOut { records, tp_good: (good_c_meas + good_d_meas) as f64 / t_dur, meas_closed, meas_insuff }
    }

    #[test]
    fn t_f20_t4_concurrent_qd_model_and_v1_v4_reproduction() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();

        // ---- Part 1: 并发 q_d 变化下控制线程分片采样 >=500 次且 N_k 始终有界、q_d 守恒 ----
        let reader = make_shard_reader();
        let gate = WindowGate::new(16, test_park_hub());
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = channel();
        let mut prod_handles = Vec::new();
        for sid in 0..4 {
            let r = Arc::clone(&reader);
            let st = Arc::clone(&stop);
            let tx = tx.clone();
            prod_handles.push(std::thread::spawn(move || {
                while !st.load(Ordering::Relaxed) {
                    {
                        let mut g = r.shards[sid].lock();
                        *g = (*g + 1).min(1000);
                    }
                    std::thread::yield_now();
                }
                tx.send(()).unwrap();
            }));
        }
        drop(tx);
        let mut ctrl = CController::new(16, 8, 0.01, ControllerParams::formal_defaults());
        let mut free = 0u64;
        let mut starved = 0u64;
        let mut inv = 0u64;
        let mut tot = 0u64;
        for sample_idx in 0..1000u32 {
            let (active, cap, t_lease) = gate.snapshot_inflight_cap();
            assert!(active <= cap);
            let t_lease_ns = crate::tiered_basin::experiment::lease_gate::mono_instant_ns(t_lease);
            let (qd, qs, qe) = reader.read_qd_ns();
            tot += 1;
            if skew_sample_valid(sample_skew_ns(t_lease_ns, qs, qe), ctrl.params.tau_skew_ns) {
                if active < cap {
                    free += 1;
                    if qd == 0 { starved += 1; }
                }
            } else {
                inv += 1;
            }
            if (sample_idx + 1) % 10 == 0 {
                let d = ctrl.on_window_close(&ControlSample {
                    free_samples: free, starved_free_samples: starved, invalid_skew_samples: inv,
                    total_obs_samples: tot, comp_win: 20, win_rt_min_ns: Some(5_000_000),
                    window_dt_s: 0.05, in_measurement_window: true,
                });
                assert!((1..=16).contains(&d.n_next));
                assert!(d.n_next <= ctrl.n_max);
                assert!(gate.stats().active_inflight <= gate.stats().cap_n_k);
                free = 0; starved = 0; inv = 0; tot = 0;
            }
        }
        stop.store(true, Ordering::Relaxed);
        for _ in 0..4 {
            rx.recv_timeout(Duration::from_secs(10)).expect("producer stop watchdog");
        }
        for h in prod_handles { h.join().unwrap(); }
        assert_eq!(reader.read_qd_ns().0, {
            let mut s = 0;
            for sh in &reader.shards { s += *sh.lock(); }
            s
        }, "quiescent q_d equals exact shard sum");

        // ---- Part 2: V1 稳态防自盲（N0=8 与 N0=16 饱和率 >=95%，模型 161/161）----
        for (n0, sc) in [(8u32, "steady_sat"), (16u32, "steady_nmax")] {
            let out = run_discrete_model(n0, sc, 11, true, 0.01, 0.04, 16);
            assert_eq!(out.records.len(), 161, "model measurement windows = 161");
            let sat_cnt = out.records.iter().filter(|r| r.1 == WindowClass::Saturated).count();
            assert!(sat_cnt as f64 / out.records.len() as f64 >= 0.95, "V1 sat ratio >= 0.95, got {sat_cnt}/{}", out.records.len());
        }

        // ---- V2 真供给饥渴不乱调：安静尾段 APP_LIMITED=57/57、INSUFFICIENT=0、N_k 零变更 ----
        let v2 = run_discrete_model(12, "quiet_pulses", 12, true, 0.01, 0.04, 16);
        let quiet: Vec<_> = v2.records.iter().filter(|r| {
            let hundredths = (r.0 * 100.0).round() as u64 % 300;
            hundredths > 200 && hundredths <= 295
        }).collect();
        assert_eq!(quiet.len(), 57);
        let app = quiet.iter().filter(|r| r.1 == WindowClass::AppLimited).count();
        let insuff = quiet.iter().filter(|r| r.1 == WindowClass::InsufficientObservation).count();
        let n_changes = quiet.iter().filter(|r| r.2 != r.3).count();
        assert_eq!(app, 57, "V2 APP_LIMITED 57/57");
        assert_eq!(insuff, 0);
        assert_eq!(n_changes, 0);
        assert!((app as f64 / (app + (quiet.len() - app - insuff)).max(1) as f64) >= 0.90);

        // V2 低服务率第三态：h_s=0.12s, T_q_deadline=0.5s 下出现大量 LOW_COMP_WIN 且 >20% 触发 OUT_OF_DOMAIN。
        let low = run_discrete_model(8, "steady_sat", 21, true, 0.12, 0.5, 16);
        let low_comp: usize = low.records.iter().filter(|r| r.8).count();
        let insuff_low: usize = low.records.iter().filter(|r| r.1 == WindowClass::InsufficientObservation).count();
        assert!(low_comp >= 80, "low service produces LOW_COMP_WIN windows (expected ~94, got {low_comp})");
        assert_eq!(insuff_low, low_comp, "in low service all insufficient windows are LOW_COMP_WIN");
        assert!(low.meas_insuff * 100 > low.meas_closed * 20, "low service OUT_OF_DOMAIN triggered");

        // ---- V3 方向跟踪非锁死：W_low=2, W_high=16 相位波动，高低容量相位 N_k 均值差 >= 3.0 ----
        let v3 = run_discrete_model(8, "varcap", 13, true, 0.01, 0.04, 16);
        let hi_n: Vec<f64> = v3.records.iter().filter(|r| r.7 == 16).map(|r| f64::from(r.3)).collect();
        let lo_n: Vec<f64> = v3.records.iter().filter(|r| r.7 == 2).map(|r| f64::from(r.3)).collect();
        assert!(!hi_n.is_empty() && !lo_n.is_empty());
        let hi_mean = hi_n.iter().sum::<f64>() / hi_n.len() as f64;
        let lo_mean = lo_n.iter().sum::<f64>() / lo_n.len() as f64;
        assert!(hi_mean - lo_mean >= 3.0, "V3 mean N diff {} - {} = {} must be >= 3.0", hi_mean, lo_mean, hi_mean - lo_mean);
        for r in &v3.records {
            assert!((1..=16).contains(&r.3), "N_k bounded in [1, N_max]");
        }

        // ---- V4 执行杆因果敏感：静态窗口网格 goodput 最大/最小比 >= 1.2（C=0 静态臂）----
        let mut v4_tp = Vec::new();
        for ns in [2u32, 4, 6, 8, 10, 12, 16] {
            let tp_mean = [21u64, 22, 23].iter().map(|&sd| run_discrete_model(ns, "varcap", sd, false, 0.01, 0.04, 16).tp_good).sum::<f64>() / 3.0;
            v4_tp.push((ns, tp_mean));
        }
        let max_tp = v4_tp.iter().map(|x| x.1).fold(f64::NEG_INFINITY, f64::max);
        let min_tp = v4_tp.iter().map(|x| x.1).fold(f64::INFINITY, f64::min);
        assert!(max_tp / min_tp >= 1.2, "V4 static goodput sensitivity ratio {} must be >= 1.2", max_tp / min_tp);
    }

    #[test]
    fn t_c_controller_thread_live_sampling_and_stop() {
        struct FixedReader(AtomicU64);
        impl QdReader for FixedReader {
            fn read_qd_ns(&self) -> (u64, u64, u64) {
                let t = crate::tiered_basin::experiment::lease_gate::mono_now_ns();
                (self.0.load(Ordering::Relaxed), t, t)
            }
        }
        use std::sync::atomic::AtomicU64;
        let gate = WindowGate::new(8, test_park_hub());
        gate.set_cap_internal(12, crate::tiered_basin::experiment::lease_gate::mono_now_ms());
        let ctrl = CController::new(16, 8, 0.01, ControllerParams::formal_defaults());
        let reader = Arc::new(FixedReader(AtomicU64::new(10)));
        let thr = spawn_c_controller(ctrl, Arc::clone(&gate), reader, Arc::new(|| (20, Some(10_000_000))));
        std::thread::sleep(Duration::from_millis(180));
        // 运行期间控制器心跳持续刷新 last_ctrl_mono_ms，窗口 cap 维持在 [1, 16]。
        let cap_seen = gate.current_cap();
        assert!((1..=16).contains(&cap_seen));
        let mut thr = thr;
        thr.stop.store(true, Ordering::Relaxed);
        let h = thr.handle.take().unwrap();
        let t0 = Instant::now();
        h.join().unwrap();
        assert!(t0.elapsed() < Duration::from_millis(100), "controller thread exits promptly after stop");
    }
}
