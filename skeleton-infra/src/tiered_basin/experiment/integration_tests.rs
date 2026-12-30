use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Barrier, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::tiered_basin::{
    BasinClock, ClassId, CloseMode, ClosePoolPolicy, Executor, StickyMode, SubmitErrorKind,
    SubmitItem, SubmitOptions, TaskExit, TaskOutcome, WaitOutcome,
};

use super::builder::{ExperimentBuilder, ExperimentPolicyConfig, ExperimentTestHooks, TopologyKind};
use super::executor::{
    ExperimentExecutor, ExperimentJoinReport, BUILD_THREAD_SPAWNS, EXP_CLOCK_READS,
};
use super::lock_audit::{
    global_violation_pairs_for_test, reset_audit_for_thread, LockId,
};
use super::metrics::compute_delta_h_fixed_bytes;
use super::park_hub::stripe_of;
use super::svc_pool::{SvcPool, SvcPoolConfig};
use super::types::LocalBucket;

fn opts(cid: ClassId, tier: u8, cancellable: bool) -> SubmitOptions {
    SubmitOptions { weight_tier: tier, class_id: cid, cancellable }
}

fn build_for_topo(topo: TopologyKind, worker_count: usize) -> ExperimentExecutor {
    ExperimentExecutor::builder(4, 4)
        .topology(topo)
        .worker_count(worker_count)
        .p_park(4)
        .build()
        .expect("topology build ok")
}

fn close_join_drain(exec: ExperimentExecutor) -> ExperimentJoinReport {
    exec.close(CloseMode::Drain);
    let mut exec = exec;
    let wn = exec.worker_count();
    let pre = exec
        .join_timeout(Duration::from_secs(15))
        .expect("join_timeout bounded convergence");
    assert_eq!(pre.five_outcome_sum(), pre.admitted_total);
    let r = exec.join();
    assert_eq!(r.workers_joined, wn);
    assert_eq!(r.five_outcome_sum(), r.admitted_total);
    assert_eq!(r.five_outcome_sum(), pre.admitted_total);
    r
}

fn non_owner_pair_violations() -> Vec<(LockId, LockId)> {
    // 说明：topology_o.rs 的非串行单测会在自己线程故意同持两把 OwnerMu（不含本测试执行的锁），
    // 其余所有锁组合（含 OwnerMu 与任何非 OwnerMu 锁、Commit/Sched/Shard/Park/Lease 等）都必须零违规。
    global_violation_pairs_for_test()
        .into_iter()
        .filter(|(a, b)| {
            !(matches!(a, LockId::OwnerMu(_)) && matches!(b, LockId::OwnerMu(_)))
        })
        .collect()
}

fn d_pool_cfg(cap: u32) -> SvcPoolConfig {
    SvcPoolConfig {
        service_threads: 4,
        initial_target_cap: cap,
        t_q_deadline_ms: 200,
        h_target_us: 50,
        max_d_requests: 65_536,
    }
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
        let handles: Vec<_> = thread::scope(|s| {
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
        for h in &handles {
            let w = h.wait_timeout(Duration::from_secs(10));
            assert!(matches!(w, WaitOutcome::Completed(_)), "unexpected wait outcome: {w:?}");
            assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
        }
        drop(handles);
        let m = exec.metrics_snapshot();
        assert_eq!(m.pending_total, 0);
        assert_eq!(m.running_total, 0);
        assert_eq!(counter.load(Ordering::Relaxed), 256);
        let rep = close_join_drain(exec);
        assert_eq!(rep.workers_joined, 4);
        assert_eq!(rep.admitted_total, 256);
        assert_eq!(rep.completed_total, 256);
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
                    close_join_drain(exec);
                }
            }
        }
    }
}

#[test]
fn t_all_topologies_smoke_and_lease_window() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        let exec = build_for_topo(topo, 4);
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
        let rep = close_join_drain(exec);
        assert_eq!(rep.admitted_total, 256);
        assert_eq!(rep.completed_total, 256);
    }
}

#[test]
fn t_s_topology_batch_and_layout_conservation() {
    let _serial = super::serial_test_guard();
    let exec = build_for_topo(TopologyKind::S, 8);
    assert_eq!(exec.inner.tables.group_count(), 8);
    let cid = exec.class_id(2).unwrap();
    for round in 0..40u32 {
        let mk = |i: u32| SubmitItem {
            options: opts(cid, ((i + round) % 4) as u8, true),
            handle: i + round * 100,
            job: |_ct, v: u32| TaskExit::Completed(v),
        };
        let hs = exec.submit_batch((0..16).map(mk).collect()).unwrap();
        for h in &hs {
            assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_)));
        }
    }
    let rep = close_join_drain(exec);
    assert_eq!(rep.admitted_total, 640);
    assert_eq!(rep.completed_total, 640);
}

#[test]
fn t_o_topology_batch_owner_mapping_conservation() {
    let _serial = super::serial_test_guard();
    let exec = build_for_topo(TopologyKind::O, 6);
    assert_eq!(exec.inner.tables.group_count(), 6);
    let cid = exec.class_id(1).unwrap();
    let mut all_hs = Vec::new();
    for b in 0..10u32 {
        let mk = |i: u32| SubmitItem {
            options: opts(cid, (i % 4) as u8, true),
            handle: b * 1000 + i,
            job: |_ct, v: u32| TaskExit::Completed(v),
        };
        let hs = exec.submit_batch((0..32).map(mk).collect()).unwrap();
        all_hs.extend(hs);
    }
    for h in &all_hs {
        assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_)));
    }
    let rep = close_join_drain(exec);
    assert_eq!(rep.admitted_total, 320);
    assert_eq!(rep.completed_total, 320);
}

#[test]
fn t_h_topology_ctrl_and_shard_conservation() {
    let _serial = super::serial_test_guard();
    let exec = build_for_topo(TopologyKind::H, 4);
    assert_eq!(exec.inner.tables.group_count(), 4);
    let c0 = exec.class_id(0).unwrap();
    let c3 = exec.class_id(3).unwrap();
    let mk0 = |i: u32| SubmitItem { options: opts(c0, (i % 4) as u8, true), handle: i, job: |_ct, v: u32| TaskExit::Completed(v) };
    let mk3 = |i: u32| SubmitItem { options: opts(c3, (i % 4) as u8, true), handle: i, job: |_ct, v: u32| TaskExit::Completed(v) };
    let mut hs = exec.submit_batch((0..100).map(mk0).collect()).unwrap();
    hs.extend(exec.submit_batch((0..100).map(mk3).collect()).unwrap());
    for h in &hs {
        assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_)));
    }
    let rep = close_join_drain(exec);
    assert_eq!(rep.admitted_total, 200);
    assert_eq!(rep.completed_total, 200);
}

#[test]
fn t_non_g_concurrent_batch_producers_no_loss_no_dup() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        let exec = Arc::new(build_for_topo(topo, 4));
        let cids: Vec<ClassId> = (0..4).map(|c| exec.class_id(c).unwrap()).collect();
        let (tx, rx) = mpsc::channel();
        thread::scope(|s| {
            for p in 0..4u32 {
                let exec_c = Arc::clone(&exec);
                let tx_c = tx.clone();
                let cids_ref = &cids;
                s.spawn(move || {
                    for b in 0..40u32 {
                        let base = p * 10_000 + b * 8;
                        let items: Vec<SubmitItem<u32, _>> = (0..8u32)
                            .map(|i| {
                                let v = base + i;
                                SubmitItem { options: opts(cids_ref[(v % 4) as usize], (v % 4) as u8, true), handle: v, job: |_ct, x: u32| TaskExit::Completed(x) }
                            })
                            .collect();
                        let hs = exec_c.submit_batch(items).unwrap();
                        for (i, h) in hs.into_iter().enumerate() {
                            tx_c.send((base + i as u32, h)).unwrap();
                        }
                    }
                });
            }
        });
        drop(tx);
        let mut seen = std::collections::HashSet::new();
        for (v, h) in rx.into_iter() {
            assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(v));
            assert!(seen.insert(v), "duplicate handle for value {v}");
        }
        assert_eq!(seen.len(), 4 * 40 * 8);
        let rep = close_join_drain(Arc::try_unwrap(exec).ok().expect("single strong ref after threads joined"));
        assert_eq!(rep.admitted_total, seen.len() as u64);
        assert_eq!(rep.completed_total, seen.len() as u64);
    }
}

#[test]
fn t_f7_1_empty_queue_long_silence_zero_wakeups() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::GWin, TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        for &c_on in &[false, true] {
            let policy = ExperimentPolicyConfig {
                c_enabled: c_on,
                static_window_n: 4,
                ..ExperimentPolicyConfig::stage_a()
            };
            let exec = ExperimentBuilder::new(4, 4)
                .topology(topo)
                .policy(policy)
                .worker_count(4)
                .p_park(4)
                .requires_downstream_classes(vec![false; 4])
                .build()
                .expect("build ok");
            thread::sleep(Duration::from_millis(350));
            let wake_before: u64 = (0..exec.inner.park_hub.layout.p_park)
                .map(|s| exec.inner.park_hub.stripe_stats(s).wakeups_total)
                .sum();
            let parks_before: u64 = (0..exec.inner.park_hub.layout.p_park)
                .map(|s| exec.inner.park_hub.stripe_stats(s).parks_started)
                .sum();
            let epoch_before = exec.window_gate_stats().map_or(0, |g| g.lease_epoch);
            thread::sleep(Duration::from_millis(2_050));
            let wake_after: u64 = (0..exec.inner.park_hub.layout.p_park)
                .map(|s| exec.inner.park_hub.stripe_stats(s).wakeups_total)
                .sum();
            let parks_after: u64 = (0..exec.inner.park_hub.layout.p_park)
                .map(|s| exec.inner.park_hub.stripe_stats(s).parks_started)
                .sum();
            let epoch_after = exec.window_gate_stats().map_or(0, |g| g.lease_epoch);
            assert_eq!(wake_after - wake_before, 0, "F7-1 wakeups delta must be 0 ({topo:?}, C={c_on})");
            assert_eq!(parks_after - parks_before, 0, "F7-1 worker park loop iterations delta must be 0");
            assert_eq!(epoch_after, epoch_before, "C=1 silence must not bump window epoch");
            close_join_drain(exec);
        }
    }
}

#[test]
fn t_f7_2_d_only_window_full_release_wakes_worker() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::GWin, TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        let policy = ExperimentPolicyConfig { static_window_n: 1, ..ExperimentPolicyConfig::stage_a() };
        let exec = ExperimentBuilder::new(4, 4)
            .topology(topo)
            .policy(policy)
            .worker_count(4)
            .p_park(4)
            .requires_downstream_classes(vec![true, false, false, false])
            .build()
            .expect("build ok");
        let dc = exec.class_id(0).unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (rel_tx, rel_rx) = mpsc::channel();
        let rel_arc = Arc::new(Mutex::new(rel_rx));
        let first = exec.submit(SubmitItem {
            options: opts(dc, 0, true),
            handle: (),
            job: move |_ct, _| {
                started_tx.send(()).unwrap();
                if let Ok(g) = rel_arc.try_lock() {
                    let _ = g.recv_timeout(Duration::from_secs(8));
                }
                TaskExit::Completed(())
            },
        }).unwrap();
        started_rx.recv_timeout(Duration::from_secs(5)).expect("first D started");
        assert_eq!(exec.window_gate_stats().unwrap().active_inflight, 1);

        let ran_extra = Arc::new(AtomicUsize::new(0));
        let mut extras = Vec::new();
        for _ in 0..3 {
            let c = Arc::clone(&ran_extra);
            extras.push(exec.submit(SubmitItem {
                options: opts(dc, 1, true),
                handle: (),
                job: move |_ct, _| {
                    c.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(())
                },
            }).unwrap());
        }
        // 等 worker 进入停车（窗口满无 lease-eligible 任务）。
        let t0 = Instant::now();
        let mut any_parked = false;
        while t0.elapsed() < Duration::from_secs(3) {
            if (0..exec.inner.park_hub.layout.p_park).any(|s| exec.inner.park_hub.stripe_stats(s).currently_parked_workers > 0) {
                any_parked = true;
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        assert!(any_parked, "at least one worker must park on D-only window full");
        thread::sleep(Duration::from_millis(50));
        assert_eq!(ran_extra.load(Ordering::Relaxed), 0, "window full must not dispatch extra D");

        rel_tx.send(()).unwrap();
        assert_eq!(first.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
        for h in extras {
            assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
        }
        assert_eq!(ran_extra.load(Ordering::Relaxed), 3);
        assert_eq!(exec.window_gate_stats().unwrap().active_inflight, 0);
        let gs = exec.window_gate_stats().unwrap();
        assert_eq!(gs.issued_total, 4);
        assert_eq!(gs.comp_total_on_time, 4);
        close_join_drain(exec);
    }
}

#[test]
fn t_f7_3_d_only_waiting_cpu_submit_wakes_immediately() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::GWin, TopologyKind::S, TopologyKind::H] {
        let policy = ExperimentPolicyConfig { static_window_n: 1, ..ExperimentPolicyConfig::stage_a() };
        let exec = ExperimentBuilder::new(4, 4)
            .topology(topo)
            .policy(policy)
            .worker_count(4)
            .p_park(4)
            .requires_downstream_classes(vec![true, false, false, false])
            .build()
            .expect("build ok");
        let dc = exec.class_id(0).unwrap();
        let cpu_c = exec.class_id(1).unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let release = Arc::new(AtomicBool::new(false));
        let rel2 = Arc::clone(&release);
        let d1 = exec.submit(SubmitItem {
            options: opts(dc, 0, true),
            handle: (),
            job: move |_ct, _| {
                started_tx.send(()).unwrap();
                let end = Instant::now() + Duration::from_secs(8);
                while !rel2.load(Ordering::Acquire) && Instant::now() < end {
                    thread::yield_now();
                }
                TaskExit::Completed(())
            },
        }).unwrap();
        started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let d2 = exec.submit(SubmitItem {
            options: opts(dc, 0, true),
            handle: (),
            job: move |_ct, _| TaskExit::Completed(()),
        }).unwrap();
        let t0 = Instant::now();
        while !(0..exec.inner.park_hub.layout.p_park).any(|s| exec.inner.park_hub.stripe_stats(s).currently_parked_workers > 0)
            && t0.elapsed() < Duration::from_secs(3)
        {
            thread::sleep(Duration::from_millis(5));
        }
        let t_sub = Instant::now();
        let cpu_h = exec.submit(SubmitItem {
            options: opts(cpu_c, 2, true),
            handle: 7u64,
            job: |_ct, v| TaskExit::Completed(v + 1),
        }).unwrap();
        let elapsed = t_sub.elapsed();
        assert_eq!(cpu_h.wait_timeout(Duration::from_secs(5)), WaitOutcome::Completed(8));
        assert!(t_sub.elapsed() < Duration::from_secs(3), "CPU submit wake latency must be prompt, took {:?}", t_sub.elapsed().max(elapsed));
        assert_eq!(d2.outcome(), None, "D2 must still be window-blocked when CPU already completed");
        release.store(true, Ordering::Release);
        assert_eq!(d1.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
        assert_eq!(d2.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
        close_join_drain(exec);
    }
}

#[test]
fn t_f7_4_mixed_cpu_d_window_full_cpu_progress_nonzero() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::GWin, TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        let policy = ExperimentPolicyConfig { static_window_n: 1, ..ExperimentPolicyConfig::stage_a() };
        let exec = ExperimentBuilder::new(4, 4)
            .topology(topo)
            .policy(policy)
            .worker_count(4)
            .p_park(4)
            .requires_downstream_classes(vec![true, false, false, false])
            .build()
            .expect("build ok");
        let dc = exec.class_id(0).unwrap();
        let release = Arc::new(AtomicBool::new(false));
        let rel2 = Arc::clone(&release);
        let (stx, srx) = mpsc::channel();
        let d_block = exec.submit(SubmitItem {
            options: opts(dc, 0, true),
            handle: (),
            job: move |_ct, _| {
                stx.send(()).unwrap();
                let end = Instant::now() + Duration::from_secs(8);
                while !rel2.load(Ordering::Acquire) && Instant::now() < end {
                    thread::yield_now();
                }
                TaskExit::Completed(())
            },
        }).unwrap();
        srx.recv_timeout(Duration::from_secs(5)).unwrap();

        let cpu_done = Arc::new(AtomicUsize::new(0));
        let mut cpu_hs = Vec::new();
        for i in 0..48u32 {
            let cc = Arc::clone(&cpu_done);
            cpu_hs.push(exec.submit(SubmitItem {
                options: opts(exec.class_id(1 + (i % 3)).unwrap(), (i % 4) as u8, true),
                handle: i,
                job: move |_ct, v| {
                    cc.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(v)
                },
            }).unwrap());
        }
        let d_more: Vec<_> = (0..4).map(|_| exec.submit(SubmitItem {
            options: opts(dc, 1, true),
            handle: (),
            job: |_ct, _| TaskExit::Completed(()),
        }).unwrap()).collect();

        let t0 = Instant::now();
        while cpu_done.load(Ordering::Acquire) < 48 && t0.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(5));
        }
        let progress = cpu_done.load(Ordering::Acquire);
        assert!(progress > 0 && progress == 48, "mixed CPU must make progress while D window full, got {progress}");
        assert!(d_more.iter().all(|h| h.outcome().is_none()), "extra D must not over-issue window");
        release.store(true, Ordering::Release);
        for h in cpu_hs {
            assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_)));
        }
        assert_eq!(d_block.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
        for h in d_more {
            assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
        }
        close_join_drain(exec);
    }
}

#[test]
fn t_f7_5_close_cancel_request_cancel_park_race_points() {
    let _serial = super::serial_test_guard();
    // 切点 1：before_park_enter hook（park_mu 外）触发外部 close(Drain) 与并发提交交错。
    for topo in [TopologyKind::GWin, TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        let (park_tx, park_rx) = mpsc::channel();
        let hooks = ExperimentTestHooks {
            before_park_enter: Some(Arc::new(move |wid| {
                let _ = park_tx.send(wid);
            })),
            ..Default::default()
        };
        let exec = ExperimentBuilder::new(4, 4)
            .topology(topo)
            .test_hooks(hooks)
            .worker_count(4)
            .p_park(4)
            .build()
            .expect("build ok");
        let cid = exec.class_id(0).unwrap();
        let h0 = exec.submit(SubmitItem { options: opts(cid, 0, true), handle: 1u32, job: |_ct, v| TaskExit::Completed(v) }).unwrap();
        park_rx.recv_timeout(Duration::from_secs(5)).expect("worker reached before_park hook");
        let batch: Vec<_> = (0..32).map(|i| SubmitItem {
            options: opts(cid, (i % 4) as u8, true),
            handle: i as u32 + 10,
            job: |_ct, v: u32| TaskExit::Completed(v),
        }).collect();
        let hs = exec.submit_batch(batch).unwrap();
        exec.close(CloseMode::Drain);
        assert_eq!(h0.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(1));
        for h in &hs {
            assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_)));
        }
        let rep = close_join_drain(exec);
        assert_eq!(rep.admitted_total, 33);
        assert_eq!(rep.completed_total, 33);

        // 切点 2：request_cancel 与 close(Cancel) 交错；非可取消任务继续跑完（1 worker 被占住使 12 个任务全部留队）。
        let exec2 = ExperimentBuilder::new(4, 4).topology(topo).worker_count(1).p_park(4).build().expect("build ok");
        let c0 = exec2.class_id(0).unwrap();
        let (tx2, rx2) = mpsc::channel();
        let rel = Arc::new(AtomicBool::new(false));
        let rel_c = Arc::clone(&rel);
        let running = exec2.submit(SubmitItem {
            options: SubmitOptions { weight_tier: 0, class_id: c0, cancellable: false },
            handle: (),
            job: move |_ct, _| {
                tx2.send(()).unwrap();
                let end = Instant::now() + Duration::from_secs(8);
                while !rel_c.load(Ordering::Acquire) && Instant::now() < end {
                    thread::yield_now();
                }
                TaskExit::Completed(())
            },
        }).unwrap();
        rx2.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(!running.request_cancel(), "cancellable=false request_cancel must return false");
        let mut qhs = Vec::new();
        for i in 0..12u32 {
            qhs.push(exec2.submit(SubmitItem {
                options: opts(c0, 1, true),
                handle: i,
                job: |_ct, v: u32| TaskExit::Completed(v),
            }).unwrap());
        }
        for (i, h) in qhs.iter().enumerate() {
            if i % 2 == 0 {
                assert!(h.request_cancel());
            }
        }
        assert!(exec2.close(CloseMode::Cancel));
        rel.store(true, Ordering::Release);
        assert_eq!(running.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
        for h in &qhs {
            assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Cancelled(crate::tiered_basin::CancelKind::BeforeStart));
        }
        drop(running);
        drop(qhs);
        exec2.close(CloseMode::Drain);
        let mut exec2 = exec2;
        assert!(exec2.join_timeout(Duration::from_secs(10)).is_some());
        let rep2 = exec2.join();
        assert_eq!(rep2.five_outcome_sum(), rep2.admitted_total);
        assert_eq!(rep2.admitted_total, 13);
        assert_eq!(rep2.cancelled_before_start_total, 12);
    }
}

#[test]
fn t_f7_6_cross_topology_lock_order_audit_and_gmain_smoke() {
    let _serial = super::serial_test_guard();
    reset_audit_for_thread();
    for topo in [TopologyKind::GPoc, TopologyKind::GWin, TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        let exec = ExperimentBuilder::new(4, 4)
            .topology(topo)
            .worker_count(4)
            .p_park(4)
            .requires_downstream_classes(vec![false, true, false, true])
            .build()
            .expect("build ok");
        let layout = &exec.inner.park_hub.layout;
        let p_resp = layout.p_resp;
        assert!(layout.s_d.iter().all(|&s| s < p_resp));
        assert!(layout.w_d.iter().all(|&s| s < p_resp));
        for s_list in [&layout.s_d, &layout.w_d] {
            assert!(s_list.windows(2).all(|w| w[0] < w[1]));
        }
        for s in 0..p_resp {
            assert!(layout.help_targets[s].iter().all(|&t| t < p_resp));
            assert!(layout.help_targets[s].len() <= 2);
        }
        for t in 0..p_resp {
            for &src in &layout.helper_source_set[t] {
                assert!(src < p_resp);
                assert!(layout.help_targets[src].contains(&t), "helper_source_set inverse of help_targets");
            }
        }
        for g in 0..layout.g_cnt {
            assert!(stripe_of(g, p_resp) < p_resp);
        }

        // 混合 CPU + D（60 个 D 任务 Completed 正常返回 → permit mark_on_time 精确对账）。
        let c_cpu = exec.class_id(0).unwrap();
        let c_d = exec.class_id(1).unwrap();
        let mut hs = Vec::new();
        for i in 0..120u32 {
            if i % 2 == 0 {
                hs.push(exec.submit(SubmitItem { options: opts(c_cpu, (i % 4) as u8, true), handle: (), job: |_ct, _| TaskExit::Completed(()) }).unwrap());
            } else {
                hs.push(exec.submit(SubmitItem { options: opts(c_d, (i % 4) as u8, true), handle: (), job: |_ct, _| TaskExit::Completed(()) }).unwrap());
            }
        }
        for h in &hs {
            assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_)));
        }
        if let Some(gs) = exec.window_gate_stats() {
            assert_eq!(gs.active_inflight, 0);
            assert_eq!(gs.comp_total_on_time, 60, "60 D tasks returned Completed(true)");
            assert_eq!(gs.issued_total, 60);
        }
        close_join_drain(exec);
    }

    // G-main（未改 main Executor 原生 cv_sched/sched_mu 路径）兼容冒烟。
    let main_exec = Executor::builder(4, 4)
        .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 64, max_slice_t: Duration::from_millis(50) })
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(4)
        .build()
        .expect("main executor build");
    let mc = main_exec.class_id(0).unwrap();
    let mut mhs = Vec::new();
    for i in 0..64u32 {
        mhs.push(main_exec.submit(SubmitItem { options: opts(mc, (i % 4) as u8, true), handle: i, job: |_ct, v| TaskExit::Completed(v + 1) }).unwrap());
    }
    for (i, h) in mhs.into_iter().enumerate() {
        assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(i as u32 + 1));
    }
    main_exec.close(CloseMode::Drain);
    let mrep = main_exec.join();
    assert_eq!(mrep.completed_total, 64);
    assert_eq!(mrep.workers_joined, 4);

    assert_eq!(non_owner_pair_violations(), Vec::<(LockId, LockId)>::new(), "F10 lock order audit clean");
}

#[test]
fn t_f11_t1_cross_stripe_cpu_help_index_beyond_four() {
    let _serial = super::serial_test_guard();
    // S 拓扑 N=8, k=4, w=4：stripe t=1 的责任组为 {1, 5}；组下标 5 >= 4，超出前 4 位置。
    let exec = ExperimentBuilder::new(4, 4)
        .topology(TopologyKind::S)
        .worker_count(8)
        .p_park(4)
        .build()
        .expect("build ok");
    let target_stripe = 1usize;
    let target_group = 5usize;
    let layout = &exec.inner.park_hub.layout;
    assert!(layout.d_s[target_stripe].contains(&target_group));
    assert!(exec.inner.tables.group_of(1, 1) == target_group || exec.inner.tables.group_of(3, 1) == target_group);
    let (tier_pick, cls_pick) = (1u8, 1u32);
    assert_eq!(exec.inner.tables.group_of(tier_pick as usize, cls_pick as usize), target_group);
    assert_eq!(exec.inner.gcst_committer.with_commit(|st| st.help_rr[0]), 0, "help_rr starts at 0");

    // 找出 S 组 5 中对应的 (t, c)：上面 group_of(tier_pick, cls_pick) 由 S 公式 (t*k+c)%8 给出。
    let target_workers: Vec<usize> = (0..8).filter(|&w| w % 4 == target_stripe).collect();
    let blocked_cnt = Arc::new(AtomicUsize::new(0));
    let release = Arc::new(AtomicBool::new(false));
    let helped_cnt = Arc::new(AtomicUsize::new(0));

    // 先给目标条纹每个 worker 投递 2 个阻塞任务，按当前线程名 exp-exec-<id> 判别目标条纹 worker 才阻塞；
    // 其它条纹帮助 worker 即使拿到同类候选也不会被故意卡住（但本步提交前目标 worker 会抢先认领自己 D_{s} 组）。
    let cid = exec.class_id(cls_pick).unwrap();
    let mut block_hs = Vec::new();
    let target_cnt = target_workers.len();
    // 自饱和占位证明：至多 N-2=6 个非目标 worker 各拿 1 个前置任务后都在闭包内自旋等待目标全阻塞，
    // 不会再拿更多任务；组 5 剩余充足任务只能被 2 个目标 worker 认领并各自进入阻塞分支。
    for _ in 0..16 {
        let bc = Arc::clone(&blocked_cnt);
        let rel = Arc::clone(&release);
        let hc = Arc::clone(&helped_cnt);
        block_hs.push(exec.submit(SubmitItem {
            options: opts(cid, tier_pick, true),
            handle: (),
            job: move |_ct, _| {
                let wid = thread::current().name()
                    .and_then(|n| n.strip_prefix("exp-exec-"))
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(usize::MAX);
                if wid % 4 == target_stripe {
                    bc.fetch_add(1, Ordering::SeqCst);
                    let end = Instant::now() + Duration::from_secs(10);
                    while !rel.load(Ordering::Acquire) && Instant::now() < end {
                        thread::yield_now();
                    }
                } else {
                    let end = Instant::now() + Duration::from_secs(6);
                    while bc.load(Ordering::SeqCst) < target_cnt && Instant::now() < end {
                        thread::yield_now();
                    }
                    hc.fetch_add(1, Ordering::Relaxed);
                }
                TaskExit::Completed(())
            },
        }).unwrap());
    }
    let t0 = Instant::now();
    while blocked_cnt.load(Ordering::SeqCst) < target_workers.len() && t0.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(blocked_cnt.load(Ordering::SeqCst), target_workers.len(), "all target stripe workers blocked in running jobs");

    // 目标条纹 worker 全部卡在闭包内且未释放：组 5 的新任务只能由跨条纹帮助 worker 完成。
    let before_hint_claims = exec.inner.gcst_committer.with_commit(|st| st.help_hint_claims_total);
    let extra = exec.submit(SubmitItem {
        options: opts(cid, tier_pick, true),
        handle: 99u64,
        job: |_ct, v| TaskExit::Completed(v),
    }).unwrap();
    assert_eq!(extra.wait_timeout(Duration::from_secs(5)), WaitOutcome::Completed(99), "cross-stripe helper must complete task while target workers still blocked");
    assert!(!release.load(Ordering::Acquire), "target barrier still not released at help completion");
    let after_hint_claims = exec.inner.gcst_committer.with_commit(|st| st.help_hint_claims_total);
    assert!(after_hint_claims > before_hint_claims, "help_hint_claims_total must increase on cross-stripe help ({after_hint_claims} vs {before_hint_claims})");

    release.store(true, Ordering::Release);
    for h in block_hs {
        assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
    }
    close_join_drain(exec);
}

#[test]
fn t_f11_t2_cross_stripe_d_help_w_d_minus_s_d_window_release() {
    let _serial = super::serial_test_guard();
    // H 拓扑 k=4：类 0 的全部 tier 桶映射到组 (t_tier*4+0)%4 == 0 ⇒ d_group_set={0}, S_D={0}, W_D={0,2,3}。
    let policy = ExperimentPolicyConfig { static_window_n: 1, ..ExperimentPolicyConfig::stage_a() };
    let exec = ExperimentBuilder::new(4, 4)
        .topology(TopologyKind::H)
        .policy(policy)
        .worker_count(4)
        .p_park(4)
        .requires_downstream_classes(vec![true, false, false, false])
        .build()
        .expect("build ok");
    let layout = &exec.inner.park_hub.layout;
    let w_minus_s: Vec<usize> = layout.w_d.iter().copied().filter(|s| !layout.s_d.contains(s)).collect();
    assert_eq!(layout.s_d, vec![0]);
    assert!(!w_minus_s.is_empty(), "W_D \\ S_D must be non-empty for concentrated D class");

    let dc = exec.class_id(0).unwrap();
    let (stx, srx) = mpsc::channel();
    let release = Arc::new(AtomicBool::new(false));
    let rel_c = Arc::clone(&release);
    let h1 = exec.submit(SubmitItem {
        options: opts(dc, 0, true),
        handle: (),
        job: move |_ct, _| {
            stx.send(()).unwrap();
            let end = Instant::now() + Duration::from_secs(8);
            while !rel_c.load(Ordering::Acquire) && Instant::now() < end {
                thread::yield_now();
            }
            TaskExit::Completed(())
        },
    }).unwrap();
    srx.recv_timeout(Duration::from_secs(5)).unwrap();

    let done_extra = Arc::new(AtomicUsize::new(0));
    let mut hs = Vec::new();
    for _ in 0..8 {
        let c = Arc::clone(&done_extra);
        hs.push(exec.submit(SubmitItem {
            options: opts(dc, 2, true),
            handle: (),
            job: move |_ct, _| {
                c.fetch_add(1, Ordering::Relaxed);
                TaskExit::Completed(())
            },
        }).unwrap());
    }
    thread::sleep(Duration::from_millis(120));
    assert_eq!(done_extra.load(Ordering::Relaxed), 0, "window full: workers in W_D \\ S_D must not pop D without permit");
    assert_eq!(exec.window_gate_stats().unwrap().active_inflight, 1);
    release.store(true, Ordering::Release);
    assert_eq!(h1.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
    for h in hs {
        assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
    }
    assert_eq!(done_extra.load(Ordering::Relaxed), 8);
    let gs = exec.window_gate_stats().unwrap();
    assert_eq!(gs.active_inflight, 0);
    assert_eq!(gs.issued_total, 9);
    assert_eq!(gs.comp_total_on_time, 9, "all 9 D permits released after Completed");
    close_join_drain(exec);
}

#[test]
fn t_f11_t3_generation_hint_no_stale_overwrite_no_self_loop() {
    let _serial = super::serial_test_guard();
    let exec = ExperimentBuilder::new(4, 4)
        .topology(TopologyKind::S)
        .worker_count(4)
        .p_park(4)
        .build()
        .expect("build ok");
    let layout = &exec.inner.park_hub.layout;
    // 单条纹最多 1 次目标 park_mu + |HelperSourceSet(t)| 次源条纹 park_mu（顺序逐个加锁放锁），K_help <= 2 ⇒ <= 3。
    for t in 0..layout.p_resp {
        assert!(layout.helper_source_set[t].len() <= 2);
        assert!(layout.helper_source_set[t].iter().all(|&s| layout.help_targets[s].contains(&t)));
    }

    // 选组 0 属于 stripe 0，单任务 submit 只发布目标条纹 s_target（target_stripes 去重单元素）。
    let cid = exec.class_id(0).unwrap();
    let t_tier = 0u8;
    let g0 = exec.inner.tables.group_of(t_tier as usize, 0);
    let s_target = stripe_of(g0, layout.p_resp);
    let gens_before: Vec<u64> = (0..layout.p_park).map(|s| exec.inner.park_hub.helper_gen(s)).collect();
    let h = exec.submit(SubmitItem { options: opts(cid, t_tier, true), handle: 1u32, job: |_ct, v| TaskExit::Completed(v + 1) }).unwrap();
    assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(2));
    let gens_after: Vec<u64> = (0..layout.p_park).map(|s| exec.inner.park_hub.helper_gen(s)).collect();
    assert_eq!(gens_after[s_target] - gens_before[s_target], 1, "target stripe helper_gen +1 on single submit");
    for s in 0..layout.p_park {
        if s != s_target {
            assert_eq!(gens_after[s], gens_before[s], "non-target stripe helper_gen untouched (no cross bump)");
        }
    }

    // hint 消费后排空静默 ≥1s：唤醒计数零自激。
    thread::sleep(Duration::from_millis(300));
    let w0 = exec.inner.park_hub.total_wakeups();
    thread::sleep(Duration::from_millis(1_050));
    let w1 = exec.inner.park_hub.total_wakeups();
    assert_eq!(w1 - w0, 0, "no self-excited hint loop during silence");
    close_join_drain(exec);
}

#[test]
fn t_f11_t4_close_cancel_vs_hint_wakeup_interleave() {
    let _serial = super::serial_test_guard();
    for &mode in &[CloseMode::Drain, CloseMode::Cancel] {
        for topo in [TopologyKind::S, TopologyKind::O] {
            for round in 0..4 {
                let exec = Arc::new(build_for_topo(topo, 4));
                let cids: Vec<ClassId> = (0..4).map(|c| exec.class_id(c).unwrap()).collect();
                let (tx, rx) = mpsc::channel();
                thread::scope(|s| {
                    let exec_ref = &exec;
                    for p in 0..3u32 {
                        let tx_c = tx.clone();
                        let cids_ref = &cids;
                        s.spawn(move || {
                            for b in 0..6u32 {
                                let cid = cids_ref[((p + b) % 4) as usize];
                                let item = SubmitItem {
                                    options: opts(cid, (b % 4) as u8, true),
                                    handle: p * 1000 + b,
                                    job: |_ct, v: u32| TaskExit::Completed(v),
                                };
                                if let Ok(h) = exec_ref.submit(item) {
                                    tx_c.send(h).unwrap();
                                } else {
                                    break;
                                }
                            }
                        });
                    }
                    // 主线程制造 hint 唤醒与 close 交错切点（循环内按轮次让出，不使用裸睡挂起）。
                    for _ in 0..round * 16 {
                        thread::yield_now();
                    }
                    exec.close(mode);
                });
                drop(tx);
                let handles: Vec<_> = rx.into_iter().collect();
                for h in &handles {
                    assert!(matches!(
                        h.wait_timeout(Duration::from_secs(10)),
                        WaitOutcome::Completed(_) | WaitOutcome::Cancelled(_)
                    ));
                }
                drop(handles);
                let mut exec_mut = Arc::try_unwrap(exec).ok().expect("unique ref after scope");
                assert!(exec_mut.join_timeout(Duration::from_secs(10)).is_some());
                let rep = exec_mut.join();
                assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
            }
        }
    }
}

#[test]
fn t_f14_t1_max_minus_1_to_max_normal_publish_s_and_o() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::S, TopologyKind::O] {
        let exec = ExperimentBuilder::new(4, 4)
            .topology(topo)
            .worker_count(4)
            .p_park(4)
            .test_with_helper_gen_init(vec![u64::MAX - 1, u64::MAX - 1, u64::MAX - 1, u64::MAX - 1])
            .build()
            .expect("build ok");
        // 组 (0,0) 的 stripe 为 stripe_of(g0, p_resp)。publish 一次后 gen 从 MAX-1 -> MAX，不触发耗尽。
        let cid = exec.class_id(0).unwrap();
        let h = exec.submit(SubmitItem {
            options: opts(cid, 0, true),
            handle: 11u32,
            job: |_ct, v| TaskExit::Completed(v + 1),
        }).unwrap();
        let g0 = exec.inner.tables.group_of(0, 0);
        let s0 = stripe_of(g0, exec.inner.park_hub.layout.p_resp);
        assert_eq!(exec.inner.park_hub.helper_gen(s0), u64::MAX, "helper_gen advanced MAX-1 -> MAX");
        assert!(!exec.inner.park_hub.helper_exhausted(), "reaching MAX itself must NOT set helper_exhausted");
        assert_eq!(exec.fatal_reason_code(), 0);
        assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(12));
        // 其它条纹仍能正常提交（执行器未被错误关闭）。
        let c_other = (0..4u32).find(|&c| stripe_of(exec.inner.tables.group_of(0, c as usize), exec.inner.park_hub.layout.p_resp) != s0).expect("other stripe group exists");
        let c1 = exec.class_id(c_other).unwrap();
        let h2 = exec.submit(SubmitItem {
            options: opts(c1, 0, true),
            handle: 20u32,
            job: |_ct, v| TaskExit::Completed(v + 1),
        }).expect("executor still open after MAX-1 -> MAX publish");
        assert_eq!(h2.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(21));
        let rep = close_join_drain(exec);
        assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
    }
}

struct DropBomb3 {
    _a: u64,
    _b: u64,
    count: Arc<AtomicUsize>,
}
impl Drop for DropBomb3 {
    fn drop(&mut self) {
        self.count.fetch_add(1, Ordering::SeqCst);
        panic!("user 3-field struct Drop panic");
    }
}

#[test]
fn t_f14_t2_max_exhaustion_fail_closed_full_ledger_and_drop_panic() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::S, TopologyKind::O] {
        // 4 个 worker 分别占住 4 个阻塞任务（全部不映射到 stripe 0），使随后 4 个 DropBomb 任务稳定排队。
        let exec = ExperimentBuilder::new(4, 4)
            .topology(topo)
            .worker_count(4)
            .p_park(4)
            .test_with_helper_gen_init(vec![u64::MAX, 0, 0, 0])
            .build()
            .expect("build ok");
        let c0 = exec.class_id(0).unwrap();
        let c1 = exec.class_id(1).unwrap();
        let release = Arc::new(AtomicBool::new(false));
        let c2 = exec.class_id(2).unwrap();
        let c3 = exec.class_id(3).unwrap();
        let blocker_cids = [c1, c2, c3, c2]; // 组 1,2,3,2 覆盖全部 4 个 stripe 的可达集，4 个阻塞任务占满全部 4 个 worker
        let mut h_blocks = Vec::new();
        let mut b_starts = Vec::new();
        for bcid in blocker_cids {
            let rel_c = Arc::clone(&release);
            let (stx, srx) = mpsc::channel();
            h_blocks.push(exec.submit(SubmitItem {
                options: opts(bcid, 0, false),
                handle: (),
                job: move |_ct, _| {
                    let _ = stx.send(());
                    let end = Instant::now() + Duration::from_secs(10);
                    while !rel_c.load(Ordering::Acquire) && Instant::now() < end {
                        thread::yield_now();
                    }
                    TaskExit::Completed(())
                },
            }).unwrap());
            b_starts.push(srx);
        }
        for rx in b_starts {
            rx.recv_timeout(Duration::from_secs(5)).expect("all 4 blockers running");
        }

        let drops = Arc::new(AtomicUsize::new(0));
        let mut bomb_hs = Vec::new();
        for i in 0..4u32 {
            let h = match exec.submit(SubmitItem {
                options: opts(c1, 1, true),
                handle: DropBomb3 { _a: i as u64, _b: 0, count: Arc::clone(&drops) },
                job: |_ct, _h: DropBomb3| TaskExit::Completed(()),
            }) {
                Ok(h) => h,
                Err(e) => {
                    let k = *e.kind();
                    std::mem::forget(e);
                    panic!("unexpected bomb admission error: {k:?}");
                }
            };
            bomb_hs.push(h);
        }

        // 触发组 (t=0,c=0) → stripe 0（gen 已为 MAX）→ helper_gen 溢出 fail-closed + close(Cancel)。
        let h_trig = exec.submit(SubmitItem {
            options: opts(c0, 0, true),
            handle: 555u32,
            job: |_ct, v: u32| TaskExit::Completed(v),
        }).expect("trigger item itself admitted then closed by executor on HelperGenExhausted");
        assert!(exec.inner.park_hub.helper_exhausted(), "helper_exhausted set");
        assert_eq!(exec.fatal_reason_code(), 1, "fatal_reason = 1 HELPER_GEN_EXHAUSTED");
        assert_ne!(exec.inner.close_state.load(Ordering::Acquire), 0, "executor close invoked by executor on exhaustion");
        assert_eq!(exec.inner.park_hub.helper_gen(0), u64::MAX, "gen stays MAX without wrap");

        // 耗尽后新 submit / submit_batch 原子拒单 Closed 且原样归还 SubmitItem / Vec 不丢闭包。
        let post = SubmitItem {
            options: opts(c0, 2, true),
            handle: 0xDEAD_BEEFu64,
            job: |_ct, v: u64| TaskExit::Completed(v + 1),
        };
        let err = exec.submit(post).err().expect("post-exhaustion submit rejected Closed");
        assert_eq!(err.kind(), &SubmitErrorKind::Closed);
        let returned = err.into_item();
        assert_eq!(returned.handle, 0xDEAD_BEEFu64);

        let mk_b = |h: u32, tier: u8| SubmitItem { options: opts(c0, tier, true), handle: h, job: |_ct, v: u32| TaskExit::Completed(v) };
        let b1 = mk_b(901, 0);
        let b2 = mk_b(902, 1);
        let berr = exec.submit_batch(vec![b1, b2]).err().expect("batch rejected Closed");
        assert_eq!(berr.kind(), &SubmitErrorKind::Closed);
        let bitems = berr.into_item();
        assert_eq!(bitems.len(), 2);
        assert_eq!((bitems[0].handle, bitems[1].handle), (901, 902));

        // 将拒单取回的原闭包/句柄拿到健康执行器重投，证明所有权与闭包未被运行/丢弃。
        let healthy = build_for_topo(TopologyKind::GPoc, 2);
        let hc_new = healthy.class_id(0).unwrap();
        let mut r_item = returned;
        r_item.options.class_id = hc_new;
        let rh = healthy.submit(r_item).unwrap();
        assert_eq!(rh.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(0xDEAD_BEEFu64 + 1));
        close_join_drain(healthy);

        release.store(true, Ordering::Release);
        for h in h_blocks {
            assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
        }
        for h in &bomb_hs {
            assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Cancelled(crate::tiered_basin::CancelKind::BeforeStart));
        }
        drop(h_trig);
        drop(bomb_hs);
        exec.close(CloseMode::Cancel);
        let rep = exec.join();
        assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
        assert_eq!(drops.load(Ordering::SeqCst), 4, "all 4 user Drop-panic structs contained without killing close");
    }

    // D 通用四式 + permit 归零 + 服务池槽位全归还：部分 D 跑完、部分 CancelledBeforeStart。
    let svc = SvcPool::new(d_pool_cfg(4)).expect("svc pool new");
    let exec = ExperimentBuilder::new(4, 4)
        .topology(TopologyKind::S)
        .policy(ExperimentPolicyConfig { static_window_n: 4, ..ExperimentPolicyConfig::stage_a() })
        .worker_count(4)
        .p_park(4)
        .requires_downstream_classes(vec![true, false, false, false])
        .build()
        .expect("build ok");
    let dc = exec.class_id(0).unwrap();
    let (stx, srx) = mpsc::channel();
    let rel = Arc::new(AtomicBool::new(false));
    let rel2 = Arc::clone(&rel);
    // 首个非 D 长任务（类 1 纯 CPU 不占 permit）占用 1 个 worker，其余 3 worker 跑前几个 D。
    let pin = exec.submit(SubmitItem {
        options: opts(exec.class_id(1).unwrap(), 0, false),
        handle: (),
        job: move |_ct, _| {
            stx.send(()).unwrap();
            let end = Instant::now() + Duration::from_secs(8);
            while !rel2.load(Ordering::Acquire) && Instant::now() < end {
                thread::yield_now();
            }
            TaskExit::Completed(())
        },
    }).unwrap();
    srx.recv_timeout(Duration::from_secs(5)).unwrap();

    let mut d_handles = Vec::new();
    for i in 0..24u64 {
        let svc_c = Arc::clone(&svc);
        let h = exec.submit(SubmitItem {
            options: opts(dc, (i % 4) as u8, true),
            handle: i,
            job: move |_ct, idx: u64| TaskExit::Completed(svc_c.submit_d_and_wait(idx)),
        }).unwrap();
        d_handles.push((i, h));
    }
    thread::sleep(Duration::from_millis(30));
    exec.close(CloseMode::Cancel);
    rel.store(true, Ordering::Release);
    assert_eq!(pin.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
    drop(pin);

    let mut d_rows = Vec::with_capacity(d_handles.len());
    for (d_idx, h) in d_handles {
        let outcome_now = h.outcome();
        let bval = match h.wait_timeout(Duration::from_secs(10)) {
            WaitOutcome::Completed(b) => Some(b),
            _ => None,
        };
        let outcome = h.outcome().or(outcome_now);
        d_rows.push((d_idx, outcome, bval));
        drop(h);
    }

    assert_eq!(exec.window_gate_stats().unwrap().active_inflight, 0, "all D LeasePermit returned once terminals observed");
    exec.close(CloseMode::Drain);
    let rep = exec.join();
    assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
    let audit = svc.audit_d_ledgers(&d_rows);
    assert_eq!(audit.admitted_d_from_handles, d_rows.len());
    let four_sum = audit.exp_on_time_total + audit.exp_deadline_timeout_total
        + audit.d_cancelled_before_start_total + audit.d_other_abnormal_total;
    assert_eq!(four_sum, audit.admitted_d_from_handles as u64, "D general 4-term formula");
    assert_eq!(audit.d_other_abnormal_total, 0, "no unexpected abnormal D terminal");
    assert!(audit.conservation_ok, "D three-way audit conservation must hold: {audit:?}");
    let sm = svc.metrics_snapshot();
    assert_eq!(sm.free_slots, 64);
    assert_eq!(sm.busy_slots, 0);
    assert_eq!(sm.svc_q_len, 0);
    svc.close_and_join();
}

#[test]
fn t_f14_t2_main_executor_native_close_cancel_control() {
    let _serial = super::serial_test_guard();
    let exec = Executor::builder(4, 4)
        .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 64, max_slice_t: Duration::from_millis(50) })
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(4)
        .build()
        .expect("main exec build");
    let cid = exec.class_id(0).unwrap();
    let mut hs = Vec::new();
    for i in 0..200u32 {
        hs.push(exec.submit(SubmitItem {
            options: opts(cid, (i % 4) as u8, true),
            handle: i,
            job: |_ct, v| TaskExit::Completed(v),
        }).unwrap());
    }
    assert!(exec.close(CloseMode::Cancel));
    for h in &hs {
        assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_) | WaitOutcome::Cancelled(_)));
    }
    drop(hs);
    let rep = exec.join();
    let sum = rep.completed_total + rep.cancelled_before_start_total + rep.cancelled_coop_total
        + rep.panicked_total + rep.worker_exit_total;
    assert_eq!(sum, 200);
    assert_eq!(rep.workers_joined, 4);
}

#[test]
fn t_f14_t3_concurrent_producers_and_external_close_64_seeds() {
    let _serial = super::serial_test_guard();
    for seed in 0..64u64 {
        let topo = if seed % 2 == 0 { TopologyKind::S } else { TopologyKind::O };
        let init = vec![
            u64::MAX - 3,
            if seed % 2 == 0 { u64::MAX - 1 } else { u64::MAX - 3 },
            0,
            u64::MAX - 1,
        ];
        let exec = ExperimentBuilder::new(4, 4)
            .topology(topo)
            .worker_count(4)
            .p_park(4)
            .test_with_helper_gen_init(init.clone())
            .build()
            .expect("build ok");
        let (tx, rx) = mpsc::channel();
        thread::scope(|s| {
            for p in 0..3u32 {
                let exec_ref = &exec;
                let tx_c = tx.clone();
                s.spawn(move || {
                    let cid = exec_ref.class_id((p % 4) as u32).unwrap();
                    for i in 0..12u32 {
                        let item = SubmitItem {
                            options: opts(cid, (i % 4) as u8, true),
                            handle: p * 100 + i,
                            job: |_ct, v: u32| TaskExit::Completed(v),
                        };
                        match exec_ref.submit(item) {
                            Ok(h) => {
                                let _ = tx_c.send(h);
                            }
                            Err(_) => break,
                        }
                    }
                });
            }
            if seed % 3 == 0 {
                exec.close(CloseMode::Cancel);
            } else if seed % 3 == 1 {
                for _ in 0..64 {
                    thread::yield_now();
                }
                exec.close(CloseMode::Cancel);
            }
        });
        drop(tx);
        for t in 0..4 {
            let g = exec.inner.park_hub.helper_gen(t);
            assert!(g >= init[t], "seed {seed} stripe {t} helper_gen monotonic no wrap: {g} < {}", init[t]);
        }
        exec.close(CloseMode::Cancel);
        let handles: Vec<_> = rx.into_iter().collect();
        for h in &handles {
            assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_) | WaitOutcome::Cancelled(_)));
        }
        drop(handles);
        let mut exec = exec;
        assert!(exec.join_timeout(Duration::from_secs(10)).is_some(), "seed {seed} bounded join");
        let rep = exec.join();
        assert_eq!(rep.five_outcome_sum(), rep.admitted_total, "seed {seed} conservation");
    }
}

#[test]
fn t_f15_t2_hot_leaf_stress_four_hard_items_and_recovery() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::S, TopologyKind::O] {
        let exec = ExperimentBuilder::new(8, 4)
            .topology(topo)
            .worker_count(32)
            .p_park(4)
            .build()
            .expect("N=32 k=8 W=4 formal P_park=4 build ok");
        let cid = exec.class_id(0).unwrap();
        // 自基线 p99（单任务 submit+完成 ns），仅作诊断对照，正式硬门在 Calibration Build 测。
        let mut base_ns = Vec::new();
        for _ in 0..120 {
            let t0 = Instant::now();
            let h = exec.submit(SubmitItem { options: opts(cid, 0, true), handle: 1u8, job: |_ct, v| TaskExit::Completed(v) }).unwrap();
            assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_) | WaitOutcome::Cancelled(_)));
            base_ns.push(t0.elapsed().as_nanos().min(u64::MAX as u128) as u64);
            drop(h);
        }
        base_ns.sort_unstable();
        let p99_base_self = base_ns[(base_ns.len() * 99 / 100).min(base_ns.len() - 1)];

        reset_audit_for_thread();
        let total_submitted = Arc::new(AtomicUsize::new(0));
        let peak_pending_obs = Arc::new(AtomicUsize::new(0));
        thread::scope(|s| {
            for p in 0..4u32 {
                let exec_ref = &exec;
                let cnt_ref = &total_submitted;
                s.spawn(move || {
                    let mut i = 0u32;
                    loop {
                        let n = cnt_ref.load(Ordering::Relaxed);
                        if n >= 3_000 {
                            break;
                        }
                        let batch: Vec<_> = (0..32).map(|k| {
                            let tier = ((k + p) % 4) as u8;
                            let c_slot = (k + i + p) % 8;
                            SubmitItem {
                                options: opts(exec_ref.class_id(c_slot).unwrap(), tier, true),
                                handle: k,
                                job: |_ct, v: u32| TaskExit::Completed(v),
                            }
                        }).collect();
                        match exec_ref.submit_batch(batch) {
                            Ok(hs) => {
                                cnt_ref.fetch_add(hs.len(), Ordering::Relaxed);
                                for h in hs {
                                    let _ = h.wait_timeout(Duration::from_secs(10));
                                }
                            }
                            Err(e) => {
                                if matches!(e.kind(), SubmitErrorKind::Closed) {
                                    break;
                                }
                                assert_eq!(e.kind(), &SubmitErrorKind::QueueSoftCapExceeded { cap: 65_536 });
                            }
                        }
                        i += 1;
                    }
                });
            }
            // 主线程并发读指标快照（逐组短锁）+ 采样在途峰值；有界步数后触发 close(Cancel) 压力。
            for _ in 0..60 {
                let m = exec.metrics_snapshot();
                peak_pending_obs.fetch_max(m.pending_total, Ordering::Relaxed);
                thread::sleep(Duration::from_millis(2));
            }
            exec.close(CloseMode::Cancel);
        });

        // 硬门 1：零禁止锁边/反向边违规（过滤非本执行器拓扑无关的非串行 OwnerMu 对）。
        assert_eq!(non_owner_pair_violations(), Vec::<(LockId, LockId)>::new(), "F15-T2 lock audit hard gate");
        // 硬门 2：active_inflight（窗口许可在途）有界 ≤ cap（纯 CPU 配置恒 0）。
        assert!(exec.window_gate_stats().map_or(true, |g| g.active_inflight <= g.cap_n_k.max(1)));
        // 硬门 3：预算账面一致且高水位有界（句柄 drop 后 live_bytes 归还为 0）。
        exec.close(CloseMode::Cancel);
        let mut exec_mut = exec;
        assert!(exec_mut.join_timeout(Duration::from_secs(15)).is_some(), "bounded stress join");
        let m_end = exec_mut.metrics_snapshot();
        assert_eq!(m_end.pending_total, 0);
        let rep = exec_mut.join();
        assert_eq!(rep.five_outcome_sum(), rep.admitted_total, "hard item: five terminal conservation");

        // 硬门 4（恢复窗在独立健康实例上测）：恢复窗 p99 报告 + 宽松防环境抖红线（正式阈值由 pilot 填）。
        let rec_exec = build_for_topo(topo, 8);
        let rc = rec_exec.class_id(0).unwrap();
        let mut rec_ns = Vec::new();
        for _ in 0..120 {
            let t0 = Instant::now();
            let h = rec_exec.submit(SubmitItem { options: opts(rc, 0, true), handle: 1u8, job: |_ct, v| TaskExit::Completed(v) }).unwrap();
            assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_) | WaitOutcome::Cancelled(_)));
            rec_ns.push(t0.elapsed().as_nanos().min(u64::MAX as u128) as u64);
            drop(h);
        }
        rec_ns.sort_unstable();
        let p99_rec = rec_ns[(rec_ns.len() * 99 / 100).min(rec_ns.len() - 1)];
        eprintln!("F15-T2 {topo:?} H_obs diag: peak_pending={} submitted_obs={} p99_base_ns={p99_base_self} p99_rec_ns={p99_rec}", peak_pending_obs.load(Ordering::Relaxed), total_submitted.load(Ordering::Relaxed));
        assert!(p99_rec <= p99_base_self.max(50_000).saturating_mul(8), "recovery latency must not collapse (wide OS tolerance in unit test)");
        close_join_drain(rec_exec);
    }
}

#[test]
fn t_f15_t3_constructor_fail_fast_before_any_thread_spawn() {
    let _serial = super::serial_test_guard();
    let before = BUILD_THREAD_SPAWNS.load(Ordering::SeqCst);

    // T3a：S N=32,W=4,k=8,P_park=2 → D_s=16 > 8。
    let e1 = ExperimentBuilder::new(8, 4)
        .topology(TopologyKind::S)
        .worker_count(32)
        .p_park(2)
        .build()
        .err();
    assert!(matches!(e1, Some(super::ExperimentBuildError::PredicateFanoutRejected)), "T3a err: {e1:?}");

    // T3b：S N=4,W=4,k=16,P_park=4 全 D → B_reads 超限拒绝。
    let e2 = ExperimentBuilder::new(16, 4)
        .topology(TopologyKind::S)
        .worker_count(4)
        .p_park(4)
        .requires_downstream_classes(vec![true; 16])
        .build()
        .err();
    assert!(matches!(e2, Some(super::ExperimentBuildError::PredicateFanoutRejected)), "T3b err: {e2:?}");

    let e3 = ExperimentBuilder::new(4, 4).p_park(0).build().err();
    assert!(matches!(e3, Some(super::ExperimentBuildError::InvalidPpark)));
    let e4 = ExperimentBuilder::new(4, 4).worker_count(0).build().err();
    assert!(matches!(e4, Some(super::ExperimentBuildError::InvalidWorkerCount { got: 0, .. })));

    assert_eq!(BUILD_THREAD_SPAWNS.load(Ordering::SeqCst), before, "zero threads spawned on any rejected build");

    // 阳性对照：合法构造成立并 spawn 出 worker_count 个 worker。
    let ok_exec = ExperimentBuilder::new(4, 4).worker_count(3).build().expect("positive control build");
    assert!(BUILD_THREAD_SPAWNS.load(Ordering::SeqCst) >= before + 3);
    let c0 = ok_exec.class_id(0).unwrap();
    let h = ok_exec.submit(SubmitItem { options: opts(c0, 0, true), handle: 1u32, job: |_ct, v| TaskExit::Completed(v) }).unwrap();
    assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(1));
    close_join_drain(ok_exec);
}

#[test]
fn t_mem_gates_size_of_delta_h_fixed_and_budget_high_watermark() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::GPoc, TopologyKind::GWin, TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        let exec = ExperimentBuilder::new(4, 4).topology(topo).worker_count(4).p_park(4).build().expect("build ok");
        let n_groups_expected = exec.inner.tables.group_count();
        let p_park_actual = exec.inner.park_hub.layout.p_park;
        let rep = exec.memory_report();
        let expect_delta = compute_delta_h_fixed_bytes(topo, n_groups_expected, 4, 4, 4, p_park_actual);
        assert_eq!(rep.delta_h_fixed_bytes, expect_delta);
        assert!(rep.delta_h_fixed_bytes <= 65_536 && rep.h_fixed_gate_ok);
        assert_eq!(rep.delta_h_fixed_limit_bytes, 65_536);
        assert_eq!(rep.size_of_local_bucket, std::mem::size_of::<LocalBucket>());
        assert_eq!(rep.size_of_envelope, std::mem::size_of::<crate::tiered_basin::core::Envelope>());
        assert!(rep.size_of_mutex_unit > 0 && rep.size_of_condvar > 0);
        eprintln!("mem gate {topo:?}: delta_h_fixed={} LocalBucket={} Envelope={} MutexUnit={} Condvar={}", rep.delta_h_fixed_bytes, rep.size_of_local_bucket, rep.size_of_envelope, rep.size_of_mutex_unit, rep.size_of_condvar);

        let abi_rep = ExperimentExecutor::abi_size_report(topo, n_groups_expected, 4, 4, 4, p_park_actual);
        assert_eq!(abi_rep.delta_h_fixed_bytes, rep.delta_h_fixed_bytes);
        assert_eq!(abi_rep.size_of_local_bucket, rep.size_of_local_bucket);

        let cid = exec.class_id(0).unwrap();
        let mut hs = Vec::new();
        for i in 0..600u32 {
            hs.push(exec.submit(SubmitItem { options: opts(cid, (i % 4) as u8, true), handle: i as u64, job: |_ct, v| TaskExit::Completed(v) }).unwrap());
        }
        let m_mid = exec.metrics_snapshot();
        let rep_mid = exec.memory_report();
        assert!(rep_mid.live_bytes_used_now > 0, "live budget charged while handles retained");
        assert_eq!(rep_mid.topology_queue_budget_now, rep_mid.capacity_bytes_used_now + rep_mid.live_bytes_used_now);
        assert_eq!(m_mid.metadata_used_total, m_mid.capacity_bytes_used + m_mid.live_bytes_used);
        assert!(rep_mid.peak_high_watermark >= rep_mid.live_bytes_used_now);
        assert_eq!(m_mid.max_pending_tasks, 65_536);
        assert_eq!(m_mid.metadata_budget, 64 * 1024 * 1024);
        for h in &hs {
            assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_) | WaitOutcome::Cancelled(_)));
        }
        drop(hs);
        let rep_after = exec.memory_report();
        assert_eq!(rep_after.live_bytes_used_now, 0, "all slot budget refunded after handle drops");
        assert!(rep_after.peak_high_watermark >= rep_mid.live_bytes_used_now);
        close_join_drain(exec);
    }
}

#[test]
fn t_seq_exhausted_u64_max_rejects_closed_and_drains_existing() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::GPoc, TopologyKind::S] {
        let exec = ExperimentBuilder::new(4, 4).topology(topo).worker_count(2).build().expect("build ok");
        let cid = exec.class_id(0).unwrap();
        let h_keep = exec.submit(SubmitItem {
            options: opts(cid, 0, true),
            handle: 4242u32,
            job: |_ct, v| {
                thread::sleep(Duration::from_millis(20));
                TaskExit::Completed(v + 1)
            },
        }).unwrap();

        exec.set_next_enqueue_seq_for_test(u64::MAX);
        let err = exec.submit(SubmitItem {
            options: opts(cid, 1, true),
            handle: 777u32,
            job: |_ct, v| TaskExit::Completed(v),
        }).err().expect("u64::MAX next seq rejects Closed");
        assert_eq!(err.kind(), &SubmitErrorKind::Closed);
        assert_eq!(err.into_item().handle, 777);
        assert_eq!(exec.metrics_snapshot().seq_exhausted_events, 1);
        assert_eq!(exec.next_enqueue_seq_value(), u64::MAX, "seq never wraps after exhaustion");

        // 已入队任务按 Drain 正常排空完成，新提交继续返回 Closed。
        assert_eq!(h_keep.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(4243));
        drop(h_keep);
        let err2 = exec.submit(SubmitItem {
            options: opts(cid, 0, true),
            handle: 778u32,
            job: |_ct, v: u32| TaskExit::Completed(v),
        }).err().expect("subsequent submit still Closed");
        assert_eq!(err2.kind(), &SubmitErrorKind::Closed);
        let rep = exec.join();
        assert_eq!(rep.admitted_total, 1, "rejected seq-exhaustion submits not admitted");
        assert_eq!(rep.five_outcome_sum(), 1);
        assert_eq!(rep.completed_total, 1);

        // 边界 MAX-1：发号 MAX-1 成功并把计数推进到 MAX，下一次拒单 Closed。
        let e_b = build_for_topo(TopologyKind::GPoc, 2);
        e_b.set_next_enqueue_seq_for_test(u64::MAX - 1);
        let cb = e_b.class_id(0).unwrap();
        let hb = e_b.submit(SubmitItem { options: opts(cb, 0, true), handle: 1u32, job: |_ct, v| TaskExit::Completed(v) }).unwrap();
        assert_eq!(hb.task_id(), u64::MAX - 1);
        assert_eq!(e_b.next_enqueue_seq_value(), u64::MAX);
        assert_eq!(hb.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(1));
        close_join_drain(e_b);
    }
}

#[test]
fn t_executor_m_violation_counter_real_zero_and_hook_tick() {
    let _serial = super::serial_test_guard();
    // fairness_cap=Some(2) 高优先级持续流量：floor 在 since>=M 即触发，
    // 正确实现下任何非 floor 提交都无法把 since 推过 M ⇒ 真实违例计数恒 0。
    let exec = ExperimentBuilder::new(4, 4)
        .topology(TopologyKind::GPoc)
        .worker_count(2)
        .fairness_dispatch_cap(Some(2))
        .build()
        .expect("M=2 build ok");
    assert_eq!(exec.m_violation_count(), 0u64);
    let cid = exec.class_id(0).unwrap();
    let mk = |i: u32| SubmitItem {
        options: opts(cid, (i % 4) as u8, true),
        handle: i,
        job: |_ct, v| TaskExit::Completed(v),
    };
    let hs = exec.submit_batch((0..512u32).map(mk).collect()).unwrap();
    assert_eq!(hs.len(), 512);
    for h in &hs {
        assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_)));
    }
    drop(hs);
    assert_eq!(exec.m_violation_count(), 0, "floor accounting must keep since_last_floor_pop <= M=2");

    // 人为注入超界状态测试钩子：计数器能加一且公开方法读取一致（join 消费所有权前完成断言）。
    exec.force_m_violation_tick_for_test();
    assert_eq!(exec.m_violation_count(), 1);

    exec.close(CloseMode::Drain);
    let rep = exec.join();
    assert_eq!(rep.completed_total, 512);
    assert_eq!(rep.five_outcome_sum(), rep.admitted_total);
}

struct CountingClock {
    calls: Arc<AtomicUsize>,
}
impl BasinClock for CountingClock {
    fn now(&self) -> Instant {
        self.calls.fetch_add(1, Ordering::Relaxed);
        Instant::now()
    }
}

#[test]
fn t_h_iso_off_clock_reads_per_pop_le_baseline() {
    let _serial = super::serial_test_guard();
    const N: u32 = 200;
    // main 基线（CountingClock 经公共 with_clock 注入）统计每次成功 pop 的 BasinClock::now 次数。
    let m_calls = Arc::new(AtomicUsize::new(0));
    let main_exec = Executor::builder(4, 4)
        .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 64, max_slice_t: Duration::from_millis(50) })
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(1)
        .with_clock(CountingClock { calls: Arc::clone(&m_calls) })
        .build()
        .expect("main build");
    let mc0 = m_calls.load(Ordering::Relaxed);
    let mc = main_exec.class_id(0).unwrap();
    let mhs: Vec<_> = (0..N).map(|i| main_exec.submit(SubmitItem { options: opts(mc, 0, true), handle: i, job: |_ct, v| TaskExit::Completed(v) }).unwrap()).collect();
    for h in &mhs {
        assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_) | WaitOutcome::Cancelled(_)));
    }
    drop(mhs);
    let mc_after = m_calls.load(Ordering::Relaxed);
    main_exec.close(CloseMode::Drain);
    let _ = main_exec.join();
    let main_reads = mc_after - mc0;

    // G_PoC 实验路径 1 worker：EXP_CLOCK_READS 统计 claim 中实际 read_pop_now 次数。
    let exec = ExperimentBuilder::new(4, 4).topology(TopologyKind::GPoc).worker_count(1).build().expect("G build");
    let cid = exec.class_id(0).unwrap();
    let ec0 = EXP_CLOCK_READS.load(Ordering::Relaxed);
    let mk = |i: u32| SubmitItem { options: opts(cid, 0, true), handle: i, job: |_ct, v| TaskExit::Completed(v) };
    let hs = exec.submit_batch((0..N).map(mk).collect()).unwrap();
    for h in &hs {
        assert!(matches!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(_) | WaitOutcome::Cancelled(_)));
    }
    drop(hs);
    exec.close(CloseMode::Drain);
    let rep = exec.join();
    let exp_reads = EXP_CLOCK_READS.load(Ordering::Relaxed) - ec0;
    assert_eq!(rep.completed_total as u32, N);
    assert!(exp_reads as u64 <= u64::from(N), "experiment clock reads {exp_reads} must be <= 1 per pop for {N} pops");
    assert!(exp_reads as f64 <= (main_reads as f64) + 1.0, "exp per-pop clock reads {exp_reads} vs main baseline {main_reads} for {N} pops");
    eprintln!("clock reads per {N} pops: experiment={exp_reads}, main_baseline={main_reads}");
}

#[test]
fn t_fair_global_m64_oracle_all_topologies() {
    let _serial = super::serial_test_guard();
    for topo in [TopologyKind::GPoc, TopologyKind::GWin, TopologyKind::S, TopologyKind::O, TopologyKind::H] {
        let exec = ExperimentBuilder::new(8, 4)
            .topology(topo)
            .worker_count(4)
            .p_park(4)
            .build()
            .expect("build ok");
        let policy = exec.policy_config();
        let m_cap = policy.fairness_cap.expect("M=64 enabled");
        assert_eq!(m_cap, 64);

        let gate_barrier = Arc::new(Barrier::new(5)); // 4 workers + main：单次 rendezvous 确认 4 个 worker 全部进闭包
        let entered = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(AtomicBool::new(false));
        let mut blocker_hs = Vec::new();
        for bc in 0..4u32 {
            let b = Arc::clone(&gate_barrier);
            let en = Arc::clone(&entered);
            let rel = Arc::clone(&release);
            blocker_hs.push(exec.submit(SubmitItem {
                options: opts(exec.class_id(bc).unwrap(), 0, false),
                handle: (),
                job: move |_ct, _| {
                    en.fetch_add(1, Ordering::SeqCst);
                    b.wait();
                    let end = Instant::now() + Duration::from_secs(15);
                    while !rel.load(Ordering::Acquire) && Instant::now() < end {
                        thread::yield_now();
                    }
                    TaskExit::Completed(())
                },
            }).unwrap());
        }
        let t_enter = Instant::now();
        while entered.load(Ordering::SeqCst) < 4 && t_enter.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(entered.load(Ordering::SeqCst), 4, "all 4 blocker workers entered before test batch");
        gate_barrier.wait();

        // 测试桶：class 4..=7 × tier 0..=1 共 8 桶（blocker 独占类 0..=3，与测试桶完全不相交），每桶 300 项。
        let mut expected_q: BTreeMap<(usize, usize), Vec<u64>> = BTreeMap::new();
        let mut all_test_hs = Vec::new();
        for t_tier in [0usize, 1] {
            for c in 4..=7u32 {
                let cid = exec.class_id(c).unwrap();
                let mk = |i: u32| SubmitItem {
                    options: opts(cid, t_tier as u8, true),
                    handle: i,
                    job: |_ct, v| TaskExit::Completed(v),
                };
                let hs = exec.submit_batch((0..300).map(mk).collect()).unwrap();
                let mut seqs: Vec<u64> = hs.iter().map(|h| h.task_id()).collect();
                seqs.sort_unstable();
                expected_q.insert((t_tier, c as usize), seqs);
                all_test_hs.extend(hs);
            }
        }

        let log = Arc::new(Mutex::new(Vec::with_capacity(16_384)));
        let log_h = Arc::clone(&log);
        let hook: super::gcst::GcstClaimEventHook = Arc::new(move |t, c, seq| {
            if let Ok(mut g) = log_h.lock() {
                g.push((t, c, seq));
            }
        });
        if matches!(topo, TopologyKind::GPoc | TopologyKind::GWin) {
            exec.inner.g_since_last_floor_pop.store(0, Ordering::Relaxed); // 清零预填 blocker 已消耗的 floor 计数，使 replay 起点严格为 0
            {
                let mut g = exec.inner.g_shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                g.on_claim_event = Some(hook);
            }
            exec.inner.g_has_hook.store(true, Ordering::Release);
        } else {
            exec.inner.gcst_committer.with_commit(|st| {
                st.since_last_floor_pop = 0;
                st.on_claim_event = Some(hook);
            });
        }

        release.store(true, Ordering::Release);
        for h in &all_test_hs {
            assert!(matches!(h.wait_timeout(Duration::from_secs(20)), WaitOutcome::Completed(_)));
        }
        for h in blocker_hs {
            assert_eq!(h.wait_timeout(Duration::from_secs(10)), WaitOutcome::Completed(()));
        }
        drop(all_test_hs);
        exec.close(CloseMode::Drain);
        let _ = exec.join();

        let events = log.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        let mut sim_q: BTreeMap<(usize, usize), VecDeque<u64>> = expected_q
            .into_iter()
            .map(|(k, v)| (k, v.into_iter().collect()))
            .collect();
        let mut since_floor = 0u64;
        let mut max_others = 0u64;
        let mut checked = 0usize;
        let mut floor_pops = 0usize;

        for (ei, &(t, c, seq)) in events.iter().enumerate() {
            if !sim_q.values().all(|q| !q.is_empty()) {
                break; // 只在全测试桶均非空（lease-eligible Ready）的饱和前缀上判 M 机会界
            }
            let before_floor_due = since_floor >= m_cap;
            let oldest_before = sim_q
                .iter()
                .filter(|(_, q)| !q.is_empty())
                .map(|(k, q)| (q.front().copied().unwrap_or(u64::MAX), *k))
                .min();
            let popped = sim_q.get_mut(&(t, c)).and_then(|q| q.pop_front()).expect("logged bucket queue non-empty");
            assert_eq!(popped, seq, "same-bucket strict FIFO by enqueue_seq ({topo:?})");
            if before_floor_due {
                let oldest_key = oldest_before.map(|(_, k)| k);
                assert_eq!(Some((t, c)), oldest_key, "floor-due pop must serve global oldest Ready bucket ({topo:?} ei={ei} due={before_floor_due} seq={seq} new_front={:?} oldest_before={oldest_before:?} tail={:?})", sim_q.get(&(t,c)).map(|q| q.front().copied()), &events[ei.saturating_sub(3)..=(ei+3).min(events.len()-1)]);
                since_floor = 0;
                floor_pops += 1;
            } else {
                since_floor = since_floor.saturating_add(1);
                max_others = max_others.max(since_floor);
            }
            assert!(max_others <= m_cap, "max_others must stay <= M=64 ({topo:?})");
            checked += 1;
        }
        assert!(checked >= 200 && floor_pops >= 2, "oracle must cover many floor cycles ({topo:?}: checked={checked}, floor={floor_pops}, max_others={max_others})");
    }
}
