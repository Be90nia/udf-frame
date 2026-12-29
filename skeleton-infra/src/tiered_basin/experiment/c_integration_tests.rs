//! Wave 2 `I-c`：C 控制器 / 窗口闸 / 外部服务池 / F8-F20 跨模块集成测试（crate 内视角）。
//! 顶层直接 `#[test]`；多线程等待均走 `recv_timeout` 有界看门，所有测试首行持 `serial_test_guard`。

use std::any::Any;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc::channel, Arc};
use std::thread;
use std::time::{Duration, Instant};

use crate::tiered_basin::core::{write_terminal_once, TaskSlot};
use crate::tiered_basin::{
    CancelToken, CloseMode, SubmitItem, SubmitOptions, TaskExit, TaskOutcome, WaitOutcome,
};

use super::controller_c::{
    classify_window, sample_skew_ns, skew_invalid_win_of, skew_sample_valid, spawn_c_controller,
    CController, ControlDecision, ControlSample, ControllerParams, QdReader, WindowClass,
    OUT_OF_DOMAIN_REASON_CODE, OUT_OF_DOMAIN_VERDICT,
};
use super::exp_ledger::ExperimentTerminalReason;
use super::lease_gate::{mono_now_ms, mono_now_ns, test_park_hub, WindowGate};
use super::lock_audit::{
    audit_violation_count, global_violation_pairs_for_test, reset_audit_for_thread,
};
use super::svc_pool::{
    can_transition_queued_to_serving, is_deadline_expired, SvcPool, SvcPoolConfig, SimOutcome,
    SlotState, CAP_SVC_SLOTS,
};
use super::topology_g::GQueues;
use super::topology_h::HQueues;
use super::topology_o::OQueues;
use super::topology_s::SQueues;
use super::types::{make_slot_for_experiment, ExpBudgetLedger, TopologyQueues};
use super::{ExperimentExecutor, ExperimentPolicyConfig, TopologyKind};

fn saturated_sample() -> ControlSample {
    ControlSample {
        free_samples: 10,
        starved_free_samples: 0,
        invalid_skew_samples: 0,
        total_obs_samples: 10,
        comp_win: 20,
        win_rt_min_ns: Some(4_000_000),
        window_dt_s: 0.05,
        in_measurement_window: true,
    }
}

fn insufficient_sample() -> ControlSample {
    // non_starved=true, comp_win=2 < min_samples(4) -> InsufficientObservation(LowCompWin)
    ControlSample { comp_win: 2, ..saturated_sample() }
}

fn app_limited_sample() -> ControlSample {
    // starved_free_samples=8 -> 2*8 >= 10 -> non_starved_demand=false -> AppLimited
    ControlSample { free_samples: 10, starved_free_samples: 8, comp_win: 0, ..saturated_sample() }
}

/// F20 三态 20% `OUT_OF_DOMAIN` 门（纯本 crate 断言，不 import 外部 harness `three_tier_verdict`）。
#[test]
fn t_c_out_of_domain_gate_maps_to_inconclusive_in_b2_flow() {
    let _serial = super::serial_test_guard();
    assert_eq!(OUT_OF_DOMAIN_VERDICT, "INCONCLUSIVE");
    assert_eq!(OUT_OF_DOMAIN_REASON_CODE, "OUT_OF_DOMAIN_INSUFFICIENT_OBSERVATION");

    let params = ControllerParams::formal_defaults();
    let mut ctrl = CController::new(16, 8, 0.004, params);
    // 预热窗不计入测量窗分母（契约：in_measurement_window 标记窗口归属）。
    let warmup = ControlSample { in_measurement_window: false, ..saturated_sample() };
    for _ in 0..3 {
        let d = ctrl.on_window_close(&warmup);
        assert_eq!(d.window_class, WindowClass::Saturated);
    }
    assert_eq!(ctrl.meas_closed_windows, 0);
    let bw_before = ctrl.bw_hist.clone();
    let rt_before = ctrl.rt_hist.clone();
    let n_before = ctrl.n_k();

    // 先闭 80 个非不足测量窗，再闭 20 个 INSUFFICIENT_OBSERVATION 窗：累计比值单调升至恰 20% 仍不触发。
    for _ in 0..80 {
        let d = ctrl.on_window_close(&app_limited_sample());
        assert_eq!(d.window_class, WindowClass::AppLimited);
        assert_eq!(d.n_next, n_before, "APP_LIMITED must hold N_k");
        assert!(!d.out_of_domain);
    }
    assert_eq!(ctrl.bw_hist, bw_before, "non-saturated windows must not update bw filter");
    assert_eq!(ctrl.rt_hist, rt_before, "non-saturated windows must not update rt filter");

    for k in 1..=20u64 {
        let d: ControlDecision = ctrl.on_window_close(&insufficient_sample());
        assert_eq!(d.window_class, WindowClass::InsufficientObservation);
        assert_eq!(d.n_next, n_before, "INSUFFICIENT_OBSERVATION must hold N_k");
        assert!(!d.out_of_domain, "k={k} <= 20% cumulative ratio must not trigger OUT_OF_DOMAIN");
        assert_eq!(ctrl.meas_insufficient_windows, k);
    }
    assert_eq!(ctrl.meas_closed_windows, 100);
    assert_eq!(ctrl.meas_insufficient_windows, 20);
    assert!(!ctrl.is_out_of_domain());
    assert_eq!(ctrl.bw_hist, bw_before, "non-saturated windows must not update bw filter");
    assert_eq!(ctrl.rt_hist, rt_before, "non-saturated windows must not update rt filter");

    // 再闭 1 个不足窗 -> 21/101 > 20%：out_of_domain == true 且窗口类仍为 InsufficientObservation。
    let d_over = ctrl.on_window_close(&insufficient_sample());
    assert_eq!(d_over.window_class, WindowClass::InsufficientObservation);
    assert_eq!(d_over.n_next, n_before);
    assert!(d_over.out_of_domain, ">20% INSUFFICIENT_OBSERVATION must set out_of_domain=true");
    assert!(ctrl.is_out_of_domain());
    assert_eq!(OUT_OF_DOMAIN_VERDICT, "INCONCLUSIVE");
    assert_eq!(OUT_OF_DOMAIN_REASON_CODE, "OUT_OF_DOMAIN_INSUFFICIENT_OBSERVATION");

    // 非饱和窗口两类成因（低完成样本 / skew 污染）都归 InsufficientObservation。
    let (cls_low, _) = classify_window(true, 0, params.min_samples, false);
    assert_eq!(cls_low, WindowClass::InsufficientObservation);
    let (cls_skew, _) = classify_window(false, 50, params.min_samples, true);
    assert_eq!(cls_skew, WindowClass::InsufficientObservation);
    let (cls_app, _) = classify_window(false, 0, params.min_samples, false);
    assert_eq!(cls_app, WindowClass::AppLimited);
}

/// 窗口许可上限、下调不强杀只停发新许可、RAII 归还、`ExtCapPool` 与 `ExpBudgetLedger` 守恒。
#[test]
fn t_ic_window_gate_cap_and_raii_permit_invariant() {
    let _serial = super::serial_test_guard();
    reset_audit_for_thread();

    let gate = WindowGate::new(3, test_park_hub());
    let mut held = Vec::new();
    for expected in 1..=3u64 {
        let p = gate.try_acquire(mono_now_ms()).expect("within initial cap 3");
        held.push(p);
        assert_eq!(gate.stats().active_inflight, expected);
        assert_eq!(gate.lease_ok_snapshot(), expected < 3);
    }
    assert!(gate.try_acquire(mono_now_ms()).is_none(), "over-cap must return None");
    assert!(!gate.d_lease_avail.load());

    gate.set_cap_internal(2, mono_now_ms());
    assert_eq!(gate.stats().active_inflight, 3, "downscale must not revoke held permits");
    assert!(gate.try_acquire(mono_now_ms()).is_none());
    drop(held.pop());
    assert!(gate.try_acquire(mono_now_ms()).is_none(), "active == cap(2) still blocked");
    drop(held.pop());
    assert_eq!(gate.stats().active_inflight, 1);
    let mut p = gate.try_acquire(mono_now_ms()).expect("active 1 < cap 2 issues again");
    p.mark_on_time();
    let comp_before = gate.stats().comp_total_on_time;
    drop(p);
    assert_eq!(gate.stats().comp_total_on_time, comp_before + 1, "mark_on_time counts once");
    for rest in held {
        drop(rest);
    }
    assert_eq!(gate.stats().active_inflight, 0);
    assert!(gate.d_lease_avail.load());

    let ext = super::ext_cap::ExtCapPool::new(2);
    let peak_active = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = channel();
    let mut workers = Vec::new();
    for _ in 0..6 {
        let g = Arc::clone(&gate);
        let e = Arc::clone(&ext);
        let tx = tx.clone();
        let pk = Arc::clone(&peak_active);
        workers.push(thread::spawn(move || {
            let mut local_peak = 0usize;
            for _ in 0..300 {
                if let Some(p) = g.try_acquire(mono_now_ms()) {
                    let act = g.stats().active_inflight as usize;
                    local_peak = local_peak.max(act);
                    if let Some(ep) = e.acquire() {
                        drop(ep);
                    }
                    drop(p);
                } else {
                    thread::yield_now();
                }
            }
            pk.fetch_max(local_peak, Ordering::Relaxed);
            tx.send(()).unwrap();
        }));
    }
    drop(tx);
    for _ in 0..6 {
        rx.recv_timeout(Duration::from_secs(15)).expect("window/extcap worker watchdog");
    }
    for h in workers {
        h.join().expect("window worker join");
    }
    assert_eq!(gate.stats().active_inflight, 0);
    assert_eq!(ext.snapshot().in_use, 0);
    assert!(peak_active.load(Ordering::Relaxed) <= 3, "active_inflight never exceeded cap 3");

    // 并发 ExpBudgetLedger CAS 预扣：预算不超限，失败预扣不改余额，释放后归零。
    let budget = Arc::new(ExpBudgetLedger::new(1000, 10));
    let (btx, brx) = channel();
    let mut bhs = Vec::new();
    for _ in 0..8 {
        let b = Arc::clone(&budget);
        let btx = btx.clone();
        bhs.push(thread::spawn(move || {
            for _ in 0..200 {
                if b.try_reserve_batch(100, 1) {
                    assert!(b.live_bytes() <= 1000, "live bytes exceeded budget");
                    assert!(b.pending_queued.load(Ordering::Acquire) <= 10);
                    b.release_one(100);
                }
            }
            btx.send(()).unwrap();
        }));
    }
    drop(btx);
    for _ in 0..8 {
        brx.recv_timeout(Duration::from_secs(15)).expect("budget worker watchdog");
    }
    for h in bhs {
        h.join().expect("budget worker join");
    }
    assert_eq!(budget.live_bytes(), 0);
    assert_eq!(budget.pending_queued.load(Ordering::Acquire), 0);
    assert_eq!(audit_violation_count(), 0, "violations: {:?}", global_violation_pairs_for_test());
}

/// F12 先取外部 permit 再进 `Serving` 与排队驻留超时状态机（恰到期纯函数 + 真实服务池正反超时分布）。
#[test]
fn t_f12_external_permit_first_and_svc_timeout_state_machine() {
    let _serial = super::serial_test_guard();
    reset_audit_for_thread();

    let enq = Instant::now();
    let deadline = Duration::from_millis(40);
    assert!(!is_deadline_expired(enq, deadline, enq + deadline - Duration::from_nanos(1)));
    assert!(is_deadline_expired(enq, deadline, enq + deadline), "exact deadline is Expired");
    assert!(can_transition_queued_to_serving(
        SlotState::Queued, enq, deadline, enq + deadline - Duration::from_nanos(1)
    ));
    assert!(!can_transition_queued_to_serving(SlotState::Queued, enq, deadline, enq + deadline));
    assert!(!can_transition_queued_to_serving(SlotState::Expired, enq, deadline, enq));
    assert!(!can_transition_queued_to_serving(SlotState::Serving, enq, deadline, enq));

    // 外部容量 1、单次服务 20ms > 队尾排队预算，必同时产生 OnTime 与 DeadlineTimeout。
    let pool = SvcPool::new(SvcPoolConfig {
        service_threads: 8,
        initial_target_cap: 1,
        t_q_deadline_ms: 35,
        h_target_us: 20_000,
        max_d_requests: 2048,
    })
    .expect("svc pool config");
    let total = 120usize;
    let (tx, rx) = channel();
    let mut producers = Vec::new();
    for wid in 0..4u64 {
        let p = Arc::clone(&pool);
        let tx = tx.clone();
        producers.push(thread::spawn(move || {
            for j in 0..(total as u64 / 4) {
                let idx = wid * (total as u64 / 4) + j;
                let outcome = p.submit_d_and_wait_internal(idx);
                tx.send((idx, outcome == SimOutcome::OnTime)).unwrap();
            }
            tx.send((u64::MAX, true)).unwrap();
        }));
    }
    drop(tx);
    let mut rows = Vec::with_capacity(total);
    let mut done = 0;
    while done < 4 || rows.len() < total {
        let (idx, on_time) = rx.recv_timeout(Duration::from_secs(20)).expect("svc producer watchdog");
        if idx == u64::MAX {
            done += 1;
        } else {
            rows.push((idx, on_time));
        }
    }
    for h in producers {
        h.join().expect("svc producer join");
    }
    rows.sort_by_key(|r| r.0);

    pool.set_external_capacity(2);
    assert_eq!(pool.metrics_snapshot().ext_cap_target, 2);
    pool.close_and_join();
    pool.close_and_join(); // 幂等

    let m = pool.metrics_snapshot();
    assert!(m.svc_completed_total > 0, "some requests must complete OnTime");
    assert!(m.svc_expired_total > 0, "external-permit queue wait must expire some requests");
    assert_eq!(m.exp_on_time_total, m.svc_completed_total);
    assert_eq!(m.exp_deadline_timeout_total, m.svc_expired_total);
    assert_eq!(m.ext_cap_in_use, 0);

    let reasons = pool.shared.ledger.snapshot_reasons();
    assert_eq!(
        reasons.iter().filter(|r| **r == Some(ExperimentTerminalReason::OnTime)).count() as u64,
        m.exp_on_time_total
    );
    assert_eq!(
        reasons.iter().filter(|r| **r == Some(ExperimentTerminalReason::DeadlineTimeout)).count() as u64,
        m.exp_deadline_timeout_total
    );

    let triples: Vec<(u64, Option<TaskOutcome>, Option<bool>)> = rows
        .iter()
        .map(|&(idx, on_time)| (idx, Some(TaskOutcome::Completed), Some(on_time)))
        .collect();
    let audit = pool.audit_d_ledgers(&triples);
    assert!(audit.conservation_ok, "F8/F12 ledger conservation failed: {audit:?}");
    assert_eq!(audit.three_way_mismatch_count, 0);
    assert_eq!(audit.d_abnormal_public_terminal, 0);
    assert_eq!(audit.exp_on_time_total + audit.exp_deadline_timeout_total, total as u64);
    assert_eq!(audit.free_list_len, CAP_SVC_SLOTS);
    assert_eq!(audit.busy_slots, 0);
    assert_eq!(audit.svc_q_len, 0);
    assert_eq!(audit_violation_count(), 0, "violations: {:?}", global_violation_pairs_for_test());
}

struct CrossTopoQdReader {
    queues: Arc<TopologyQueues>,
    d_mask: [bool; 4],
    reads: AtomicU64,
}

impl QdReader for CrossTopoQdReader {
    fn read_qd_ns(&self) -> (u64, u64, u64) {
        let t0 = mono_now_ns();
        let mut q_d = 0u64;
        for g in 0..self.queues.group_count() {
            q_d += self.queues.with_group(g, |d| {
                d.buckets
                    .iter()
                    .filter(|b| self.d_mask.get(b.c as usize).copied().unwrap_or(false))
                    .map(|b| b.tag_len as u64)
                    .sum::<u64>()
            });
        }
        let t1 = mono_now_ns();
        self.reads.fetch_add(1, Ordering::Relaxed);
        (q_d, t0, t1)
    }
}

fn queues_for_kind(kind: TopologyKind, n: usize, w: usize, k: usize) -> TopologyQueues {
    match kind {
        TopologyKind::GPoc | TopologyKind::GWin => GQueues::new_g(w, k, 16).into_topology_queues(),
        TopologyKind::S => SQueues::new_s(n, w, k, 16).into_topology_queues(),
        TopologyKind::O => OQueues::new_o(n, w, k, 16).into_topology_queues(),
        TopologyKind::H => HQueues::new_h(w, k, 16).into_topology_queues(),
    }
}

/// F20-T3：G / G-win / S / O / H 跨拓扑 `q_d` 采样运行时锁审计各 ≥200 次 + skew 精确边界。
#[test]
fn t_f20_t3_cross_topology_qd_sampler_lock_audit_200() {
    let _serial = super::serial_test_guard();

    assert_eq!(sample_skew_ns(10_000_000, 10_000_000, 11_000_000), 1_000_000);
    assert!(skew_sample_valid(1_000_000, 1_000_000), "skew == 1ms is valid");
    assert!(!skew_sample_valid(1_000_001, 1_000_000), "skew > 1ms is invalid");
    assert!(!skew_invalid_win_of(1, 10), "1/10 == 10% is not skew-invalid");
    assert!(skew_invalid_win_of(2, 10), "2/10 == 20% > 10% is skew-invalid");
    assert!(skew_invalid_win_of(0, 0), "zero samples is invalid window");

    let kinds = [
        TopologyKind::GPoc,
        TopologyKind::GWin,
        TopologyKind::S,
        TopologyKind::O,
        TopologyKind::H,
    ];
    for kind in kinds {
        reset_audit_for_thread();
        let queues = Arc::new(queues_for_kind(kind, 4, 4, 4));
        let is_g_poc = kind == TopologyKind::GPoc;
        let gate = WindowGate::new(4, test_park_hub());
        let reader = Arc::new(CrossTopoQdReader {
            queues: Arc::clone(&queues),
            d_mask: [false, false, false, true],
            reads: AtomicU64::new(0),
        });

        let mut params = ControllerParams::formal_defaults();
        params.t_ctrl_ms = 20;
        params.sample_interval_ms = 2;
        let ctrl = CController::new(4, 4, 0.004, params);
        let comp_reads = Arc::new(AtomicU64::new(0));
        let comp_reads_c = Arc::clone(&comp_reads);
        let comp_reader = Arc::new(move || {
            comp_reads_c.fetch_add(1, Ordering::Relaxed);
            (20u64, Some(4_000_000u64))
        });
        let ctrl_thread = spawn_c_controller(
            ctrl,
            Arc::clone(&gate),
            reader.clone(),
            comp_reader,
        );

        let stop = Arc::new(AtomicBool::new(false));
        let (done_tx, done_rx) = channel();
        let mut producers = Vec::new();
        for pid in 0..3usize {
            let q = Arc::clone(&queues);
            let g = Arc::clone(&gate);
            let st = Arc::clone(&stop);
            let tx = done_tx.clone();
            producers.push(thread::spawn(move || {
                let c_d = 3usize;
                let t_local = pid % 4;
                let grp = q.group_of(t_local, c_d);
                while !st.load(Ordering::Relaxed) {
                    // G_PoC 纯 CPU 对照不持窗口许可改桶；其余拓扑持 LeasePermit 模拟 D 在途。
                    let lease = if is_g_poc { None } else { g.try_acquire(mono_now_ms()) };
                    q.with_group(grp, |d| {
                        for i in 0..d.buckets.len() {
                            if d.buckets[i].c as usize == c_d && d.buckets[i].tag_len < 64 {
                                d.buckets[i].tag_len += 1;
                                d.pending_in_group += 1;
                            }
                        }
                    });
                    thread::sleep(Duration::from_micros(300));
                    q.with_group(grp, |d| {
                        for i in 0..d.buckets.len() {
                            if d.buckets[i].c as usize == c_d && d.buckets[i].tag_len > 0 {
                                d.buckets[i].tag_len -= 1;
                                d.pending_in_group -= 1;
                            }
                        }
                    });
                    drop(lease); // lease_mu 在锁外析构，park_mu 通知也在 lease_mu 释放后
                    thread::yield_now();
                }
                tx.send(()).unwrap();
            }));
        }
        drop(done_tx);

        let deadline = Instant::now() + Duration::from_secs(15);
        while reader.reads.load(Ordering::Relaxed) < 220 {
            assert!(Instant::now() < deadline, "{kind:?}: q_d samples < 220 within 15s");
            let gs = gate.stats();
            assert!((1..=4).contains(&gs.cap_n_k), "{kind:?}: N_k={} out of [1,4]", gs.cap_n_k);
            assert!(gs.active_inflight <= 4, "{kind:?}: active_inflight exceeded N_max");
            thread::sleep(Duration::from_millis(5));
        }
        drop(ctrl_thread);
        stop.store(true, Ordering::Relaxed);
        for _ in 0..3 {
            done_rx.recv_timeout(Duration::from_secs(10)).expect("qd producer watchdog");
        }
        for h in producers {
            h.join().expect("qd producer join");
        }

        assert!(reader.reads.load(Ordering::Relaxed) >= 200, "{kind:?} must sample >= 200 times");
        assert!(comp_reads.load(Ordering::Relaxed) >= 5, "{kind:?} must close measurement windows");
        assert_eq!(gate.stats().active_inflight, 0, "{kind:?} all leases returned");
        assert_eq!(
            audit_violation_count(),
            0,
            "{kind:?} lock order violations: {:?}",
            global_violation_pairs_for_test()
        );
        assert!(global_violation_pairs_for_test().is_empty());
    }
}

fn read_slot_bool(slot: &Arc<TaskSlot>) -> bool {
    let guard = slot.mu.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .result
        .as_ref()
        .and_then(|r| r.downcast_ref::<bool>())
        .copied()
        .expect("Completed task must store bool result")
}

/// F8 整机层唯一结算与三方逐 `d_seq` 对账（真实 WindowGate + SvcPool + write_terminal_once）。
#[test]
fn t_f8_e2e_single_settlement_and_three_way_reconcile() {
    let _serial = super::serial_test_guard();
    reset_audit_for_thread();

    let total_d = 320usize;
    let gate = WindowGate::new(8, test_park_hub());
    let pool = SvcPool::new(SvcPoolConfig {
        service_threads: 8,
        initial_target_cap: 4,
        t_q_deadline_ms: 25,
        h_target_us: 2_000,
        max_d_requests: 4096,
    })
    .expect("F8 svc pool");

    let slots: Vec<Arc<TaskSlot>> = (0..total_d)
        .map(|_| make_slot_for_experiment(128, CancelToken::new()))
        .collect();
    let settled = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = channel();
    let mut workers = Vec::new();
    for wid in 0..16u64 {
        let g = Arc::clone(&gate);
        let p = Arc::clone(&pool);
        let slots_c: Vec<Arc<TaskSlot>> = slots.to_vec();
        let tx = tx.clone();
        let st = Arc::clone(&settled);
        workers.push(thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(20);
            for j in 0..(total_d as u64 / 16) {
                let idx = wid * (total_d as u64 / 16) + j;
                let mut lease = loop {
                    if let Some(lp) = g.try_acquire(mono_now_ms()) {
                        break lp;
                    }
                    assert!(Instant::now() < deadline, "lease acquire bounded wait exceeded");
                    thread::yield_now();
                };
                let on_time = p.submit_d_and_wait(idx);
                if on_time {
                    lease.mark_on_time();
                }
                // 契约铁律：mark_on_time 后先 drop LeasePermit，再 write_terminal_once。
                drop(lease);
                let slot_ref = &slots_c[idx as usize];
                let first = write_terminal_once(
                    slot_ref,
                    TaskOutcome::Completed,
                    Some(Box::new(on_time) as Box<dyn Any + Send>),
                );
                assert!(first, "first terminal write must succeed for d_idx={idx}");
                let second = write_terminal_once(slot_ref, TaskOutcome::CancelledCooperative, None);
                assert!(!second, "duplicate write_terminal_once must be rejected");
                st.fetch_add(1, Ordering::Relaxed);
                tx.send(idx).unwrap();
            }
        }));
    }
    drop(tx);
    for _ in 0..total_d {
        rx.recv_timeout(Duration::from_secs(25)).expect("F8 worker result watchdog");
    }
    for h in workers {
        h.join().expect("F8 worker join");
    }
    assert_eq!(settled.load(Ordering::Relaxed), total_d);
    assert_eq!(gate.stats().active_inflight, 0, "all LeasePermits returned once");
    assert_eq!(gate.stats().issued_total, total_d as u64);

    let mut triples: Vec<(u64, Option<TaskOutcome>, Option<bool>)> = Vec::with_capacity(total_d);
    for (i, slot) in slots.iter().enumerate() {
        assert_eq!(slot.outcome(), Some(TaskOutcome::Completed));
        triples.push((i as u64, slot.outcome(), Some(read_slot_bool(slot))));
    }

    pool.close_and_join();
    let report = pool.audit_d_ledgers(&triples);
    assert_eq!(report.three_way_mismatch_count, 0, "per-d_seq three-way mismatch");
    assert!(report.conservation_ok, "F8 conservation_ok must be true: {report:?}");
    assert_eq!(report.d_abnormal_public_terminal, 0);
    assert_eq!(report.admitted_d_from_handles, total_d);
    assert_eq!(report.exp_on_time_total + report.exp_deadline_timeout_total, total_d as u64);
    assert_eq!(report.exp_on_time_total, report.svc_completed_total);
    assert_eq!(report.exp_deadline_timeout_total, report.svc_expired_total);
    assert_eq!(report.free_list_len, CAP_SVC_SLOTS);
    assert_eq!(report.busy_slots, 0);
    assert_eq!(report.svc_q_len, 0);
    assert_eq!(
        gate.stats().comp_total_on_time,
        report.exp_on_time_total,
        "LeasePermit on_time counter equals service OnTime total"
    );
    assert_eq!(audit_violation_count(), 0, "F8 lock audit violations: {:?}", global_violation_pairs_for_test());
}

fn mixed_policy(c_enabled: bool, n_static: u32) -> ExperimentPolicyConfig {
    ExperimentPolicyConfig {
        sticky: true,
        tier_highest: true,
        preserve_on_floor: false,
        q_limit: 64,
        sticky_q_bounded: true,
        t_limit: Duration::from_millis(50),
        fairness_cap: Some(64),
        clock_check_interval: 16,
        c_enabled,
        static_window_n: n_static,
    }
}

/// C 端到端：G-win/S/O/H 跑 B2-1/B2-2 缩小区组（C=0/C=1 各两轮），窗口上限、五终态与 D 三方账守恒。
/// 依赖 `I-topo` 的 `ExperimentExecutor` 真实实现，合入后由 PM 运行。
#[test]
fn t_c_e2e_mixed_cpu_d_window_controller_b2_smoke() {
    let _serial = super::serial_test_guard();
    reset_audit_for_thread();

    let k = 4u32;
    let n_static = 4u32;
    let n_w = 8usize;
    for topo in [TopologyKind::GWin, TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        for c_enabled in [false, true] {
            for round in 0..2u32 {
                // round 0 = B2-1 缩小区组（信用混合）；round 1 = B2-2 缩小区组（脉冲 + 外部容量相位 {2,N_w}）。
                let exec = ExperimentExecutor::builder(k, 4)
                    .topology(topo)
                    .policy(mixed_policy(c_enabled, n_static))
                    .worker_count(n_w)
                    .requires_downstream_classes(vec![false, false, false, true])
                    .build()
                    .expect("build C smoke executor");

                let pool = SvcPool::new(SvcPoolConfig {
                    service_threads: 8,
                    initial_target_cap: 4,
                    t_q_deadline_ms: if round == 0 { 80 } else { 30 },
                    h_target_us: 1_500,
                    max_d_requests: 8192,
                })
                .expect("C smoke svc pool");
                pool.align_measurement_window(Instant::now(), Duration::from_millis(150));

                let d_count = if round == 0 { 64u64 } else { 96u64 };
                let cpu_count = if round == 0 { 32u64 } else { 24u64 };
                let d_class_id = exec.class_id(k - 1).expect("D class id");

                let stop_mon = AtomicBool::new(false);
                let cap_violations = AtomicUsize::new(0);
                let samples = AtomicUsize::new(0);

                let (cpu_handles, d_handles) = thread::scope(|s| {
                    let mon = s.spawn(|| {
                        while !stop_mon.load(Ordering::Relaxed) {
                            if let Some(st) = exec.window_gate_stats() {
                                samples.fetch_add(1, Ordering::Relaxed);
                                let bad = if !c_enabled {
                                    st.cap_n_k != u64::from(n_static) || st.active_inflight > u64::from(n_static)
                                } else {
                                    st.cap_n_k == 0 || st.cap_n_k > n_w as u64 || st.active_inflight > n_w as u64
                                };
                                if bad {
                                    cap_violations.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                            thread::sleep(Duration::from_millis(1));
                        }
                    });

                    let mut cpus = Vec::with_capacity(cpu_count as usize);
                    for i in 0..cpu_count {
                        let class_id = exec.class_id((i % 3) as u32).expect("CPU class id");
                        let h = exec
                            .submit(SubmitItem {
                                options: SubmitOptions { weight_tier: (i % 4) as u8, class_id, cancellable: true },
                                handle: (),
                                job: |_ct, _h: ()| {
                                    std::hint::black_box(0x9e37u64.wrapping_mul(0x85ebu64));
                                    TaskExit::Completed(())
                                },
                            })
                            .expect("CPU submit accepted");
                        cpus.push(h);
                    }

                    let mut ds = Vec::with_capacity(d_count as usize);
                    for idx in 0..d_count {
                        if round == 1 && idx % 16 == 0 {
                            // B2-2 外部容量相位表 {2, N_w} CRN 推进。
                            pool.set_external_capacity(if (idx / 16) % 2 == 0 { 2 } else { n_w as u32 });
                        }
                        let pool_c = Arc::clone(&pool);
                        let h = exec
                            .submit(SubmitItem {
                                options: SubmitOptions { weight_tier: (idx % 4) as u8, class_id: d_class_id, cancellable: true },
                                handle: (),
                                job: move |_ct, _h: ()| TaskExit::Completed(pool_c.submit_d_and_wait(idx)),
                            })
                            .expect("D submit accepted");
                        ds.push((idx, h));
                    }
                    // 确保监控线程至少采到 1 个窗口闸样本后再停标志（无 sleep 忙等超界）。
                    let sample_deadline = Instant::now() + Duration::from_secs(2);
                    while samples.load(Ordering::Relaxed) == 0 && Instant::now() < sample_deadline {
                        thread::yield_now();
                    }
                    stop_mon.store(true, Ordering::Relaxed);
                    mon.join().expect("window monitor join");
                    (cpus, ds)
                });

                assert!(samples.load(Ordering::Relaxed) >= 1, "window gate sampled");
                assert_eq!(cap_violations.load(Ordering::Relaxed), 0, "{topo:?} C={c_enabled} window cap violated");

                assert!(exec.close(CloseMode::Drain), "first close(Drain) succeeds");
                let m = exec.metrics_snapshot();
                let total_submitted = cpu_count + d_count;
                assert_eq!(m.admitted_total, total_submitted);
                let rep = exec.join();
                assert_eq!(rep.admitted_total, total_submitted);
                assert_eq!(rep.five_outcome_sum(), rep.admitted_total, "five-outcome conservation");
                assert_eq!(rep.completed_total, rep.admitted_total, "B2 smoke has 0 cancel/panic/exit");

                for h in &cpu_handles {
                    assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
                }
                let mut triples = Vec::with_capacity(d_handles.len());
                for (idx, h) in &d_handles {
                    let bval = match h.wait_timeout(Duration::from_secs(10)) {
                        WaitOutcome::Completed(b) => b,
                        other => panic!("D handle {idx} unexpected WaitOutcome: {other:?}"),
                    };
                    triples.push((*idx, h.outcome(), Some(bval)));
                }

                pool.close_and_join();
                let audit = pool.audit_d_ledgers(&triples);
                assert_eq!(audit.d_abnormal_public_terminal, 0, "B2 formal hard gate: 0 abnormal D terminal");
                assert_eq!(audit.three_way_mismatch_count, 0, "per-d_seq three-way reconcile");
                assert!(audit.conservation_ok, "D ledger conservation failed: {audit:?}");
                assert_eq!(audit.free_list_len, CAP_SVC_SLOTS);
                assert_eq!(audit.busy_slots, 0);
            }
        }
    }
    assert_eq!(audit_violation_count(), 0, "C smoke lock violations: {:?}", global_violation_pairs_for_test());
}

/// F20-T4：真实执行器跨拓扑并发读 `q_d` ≥500 次，`active_inflight` 与 `N_k ∈ [1, N_max]` 不变式。
/// C=0 静态窗逐次断言 `active_inflight <= cap_n_k`；C=1 下调存量按契约允许短暂高于新 N_k 但恒 <= N_max。
/// 依赖 `I-topo` 的 `ExperimentExecutor` 真实实现，合入后由 PM 运行。
#[test]
fn t_f20_t4_cross_topology_active_inflight_never_exceeds_cap() {
    let _serial = super::serial_test_guard();
    reset_audit_for_thread();

    let n_w = 8usize;
    let n_max = n_w as u64;
    let k = 4u32;
    for topo in [TopologyKind::GWin, TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        for c_enabled in [false, true] {
            let exec = ExperimentExecutor::builder(k, 4)
                .topology(topo)
                .policy(mixed_policy(c_enabled, 4))
                .worker_count(n_w)
                .requires_downstream_classes(vec![false, false, false, true])
                .build()
                .expect("build F20-T4 executor");
            let pool = SvcPool::new(SvcPoolConfig {
                service_threads: 8,
                initial_target_cap: 4,
                t_q_deadline_ms: 2_000,
                h_target_us: 500,
                max_d_requests: 8192,
            })
            .expect("F20-T4 svc pool");
            let d_class_id = exec.class_id(k - 1).expect("D class id");

            let target_samples = 600usize;
            let total_d = target_samples as u64;
            let mut handles = Vec::with_capacity(target_samples);
            let mut q_d_samples = Vec::with_capacity(target_samples);
            let mut active_samples = 0usize;

            for i in 0..target_samples {
                let pool_c = Arc::clone(&pool);
                let d_idx = i as u64;
                let h = exec
                    .submit(SubmitItem {
                        options: SubmitOptions { weight_tier: (i % 4) as u8, class_id: d_class_id, cancellable: true },
                        handle: (),
                        job: move |_ct, _h: ()| TaskExit::Completed(pool_c.submit_d_and_wait(d_idx)),
                    })
                    .expect("F20-T4 D submit accepted");
                handles.push((d_idx, h));

                if i % 75 == 0 {
                    pool.set_external_capacity(if (i / 75) % 2 == 0 { 2 } else { 8 });
                }
                if let Some(st) = exec.window_gate_stats() {
                    assert!((1..=n_max).contains(&st.cap_n_k), "{topo:?} N_k={} not in [1,{n_max}]", st.cap_n_k);
                    assert!(st.active_inflight <= n_max, "{topo:?} active_inflight > N_max");
                    if !c_enabled {
                        assert!(st.active_inflight <= st.cap_n_k, "C=0 active_inflight must never exceed static cap");
                    }
                    if st.active_inflight > 0 {
                        active_samples += 1;
                    }
                }
                // 并发从执行器 metrics 读 q_d（类 k-1 队深）：advisory 非负快照，允许采样间变化。
                let m = exec.metrics_snapshot();
                let q_d = m.class_queue_depth.get((k - 1) as usize).copied().unwrap_or(0);
                q_d_samples.push(q_d);
            }
            assert_eq!(q_d_samples.len(), target_samples);
            assert!(q_d_samples.iter().all(|&q| q <= total_d as usize), "q_d bounded by admitted D");

            assert!(exec.close(CloseMode::Drain));
            let rep = exec.join();
            assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
            assert_eq!(rep.admitted_total, total_d);
            assert_eq!(rep.completed_total, total_d, "F20-T4 D tasks all settle Completed");
            assert!(active_samples > 0, "{topo:?} observed concurrent in-flight permits");

            let mut triples = Vec::with_capacity(handles.len());
            for (idx, h) in &handles {
                assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
                match h.wait_timeout(Duration::from_secs(10)) {
                    WaitOutcome::Completed(b) => triples.push((*idx, Some(TaskOutcome::Completed), Some(b))),
                    other => panic!("unexpected F20-T4 D wait outcome: {other:?}"),
                }
            }
            pool.close_and_join();
            let audit = pool.audit_d_ledgers(&triples);
            assert_eq!(audit.d_abnormal_public_terminal, 0);
            assert!(audit.conservation_ok, "F20-T4 D reconcile: {audit:?}");
        }
    }
    assert_eq!(audit_violation_count(), 0, "F20-T4 lock violations: {:?}", global_violation_pairs_for_test());
}
