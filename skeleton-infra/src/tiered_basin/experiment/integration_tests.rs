use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::tiered_basin::{
    CloseMode, SubmitItem, SubmitOptions, TaskExit, TaskOutcome, WaitOutcome,
};

use super::builder::{ExperimentBuilder, ExperimentPolicyConfig, TopologyKind};
use super::executor::ExperimentExecutor;

fn opts(cid: crate::tiered_basin::ClassId, tier: u8, cancellable: bool) -> SubmitOptions {
    SubmitOptions { weight_tier: tier, class_id: cid, cancellable }
}

#[test]
fn t_g_executor_concurrent_submit_conservation() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::GPoc, TopologyKind::GWin] {
        let exec = ExperimentExecutor::builder(4, 4)
            .topology(topo)
            .worker_count(4)
            .build()
            .expect("G build ok");
        let cids: Vec<_> = (0..4).map(|c| exec.class_id(c).unwrap()).collect();
        let counter = Arc::new(AtomicUsize::new(0));
        let handles: Vec<_> = std::thread::scope(|s| {
            let mut prods = Vec::new();
            for p in 0..4u32 {
                let cids_ref = &cids;
                let exec_ref = &exec;
                let counter_c = Arc::clone(&counter);
                prods.push(s.spawn(move || {
                    let mut local_hs = Vec::new();
                    for i in 0..64u32 {
                        let t = ((p + i) % 4) as u8;
                        let c = (i % 4) as usize;
                        let counter_i = Arc::clone(&counter_c);
                        local_hs.push(exec_ref.submit(SubmitItem {
                            options: opts(cids_ref[c], t, true),
                            handle: i,
                            job: move |_ct, v| {
                                counter_i.fetch_add(1, Ordering::Relaxed);
                                TaskExit::Completed(v + 1)
                            },
                        }).unwrap());
                    }
                    local_hs
                }));
            }
            prods.into_iter().flat_map(|j| j.join().expect("producer no panic")).collect()
        });
        for h in handles {
            let w = h.wait_timeout(Duration::from_secs(10));
            assert!(matches!(w, WaitOutcome::Completed(_)), "unexpected wait outcome: {w:?}");
            assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
        }
        let m = exec.metrics_snapshot();
        assert_eq!(m.pending_total, 0);
        assert_eq!(m.running_total, 0);
        assert_eq!(counter.load(Ordering::Relaxed), 256);
        exec.close(CloseMode::Drain);
        let rep = exec.join();
        assert_eq!(rep.workers_joined, 4);
        assert_eq!(rep.admitted_total, 256);
        assert_eq!(rep.completed_total, 256);
        assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
    }
}

#[test]
fn t_g_executor_abd_knob_matrix_builds_and_runs() {
    let _serial = super::serial_test_guard();
    for &a in &[false, true] {
        for &b in &[false, true] {
            for &d in &[false, true] {
                for &c_on in &[false, true] {
                    let policy = ExperimentPolicyConfig::for_factors(a, b, c_on, d, 4);
                    let exec = ExperimentBuilder::new(4, 4)
                        .policy(policy)
                        .worker_count(4)
                        .build()
                        .expect("policy knob build ok");
                    assert_eq!(exec.policy_config(), policy);
                    let cid = exec.class_id(1).unwrap();
                    let hs = vec![
                        exec.submit(SubmitItem { options: opts(cid, 0, true), handle: 1u64, job: |_ct, v| TaskExit::Completed(v * 2) }).unwrap(),
                        exec.submit(SubmitItem { options: opts(cid, 3, true), handle: 2u64, job: |_ct, v| TaskExit::Completed(v * 2) }).unwrap(),
                    ];
                    for (i, h) in hs.into_iter().enumerate() {
                        assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed((i as u64 + 1) * 2));
                    }
                    exec.close(CloseMode::Drain);
                    let rep = exec.join();
                    assert_eq!(rep.five_outcome_sum(), 2);
                }
            }
        }
    }
}

#[test]
fn t_all_topologies_smoke_and_lease_window() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        let exec = ExperimentExecutor::builder(4, 4)
            .topology(topo)
            .worker_count(4)
            .p_park(4)
            .build()
            .expect("non-G build ok");
        let cids: Vec<_> = (0..4).map(|c| exec.class_id(c).unwrap()).collect();
        let mut hs = Vec::new();
        for i in 0..256u32 {
            hs.push(exec.submit(SubmitItem {
                options: opts(cids[(i as usize) % 4], (i % 4) as u8, true),
                handle: i,
                job: |_ct, v| TaskExit::Completed(v),
            }).unwrap());
        }
        for (i, h) in hs.into_iter().enumerate() {
            assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(i as u32));
        }
        exec.close(CloseMode::Drain);
        let rep = exec.join();
        assert_eq!(rep.admitted_total, 256);
        assert_eq!(rep.completed_total, 256);
        assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
    }
}
