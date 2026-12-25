//! IT-01..IT-06。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use super::core::{self, WorkerLocal};
use super::tests::{
    DropCounter, RECV_TIMEOUT, assert_masks_zero_and_queues_empty, base_builder, charge_of, opts,
    park_gate_ex, recv3, set_hook,
};
use super::*;

#[test]
fn it01_claim_before_unlock_serializes_two_workers() {
    let (ex, gate) = park_gate_ex(base_builder(1, 2, 2));
    let c0 = ex.class_id(0).expect("slot 0");
    let _h_a = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: (),
            job: |_, _| TaskExit::Completed(1u32),
        })
        .expect("submit a");
    let _h_b = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: (),
            job: |_, _| TaskExit::Completed(2u32),
        })
        .expect("submit b");
    assert_eq!(ex.metrics_snapshot().pending_total, 2);

    let (t1_holds_lock_tx, t1_holds_lock_rx) = mpsc::channel::<()>();
    let (t1_claimed_tx, t1_claimed_rx) = mpsc::channel::<(usize, usize)>();
    let (release_t1_tx, release_t1_rx) = mpsc::channel::<()>();
    let (t2_about_lock_tx, t2_about_lock_rx) = mpsc::channel::<()>();

    let (env1, env2, after1, after2) = thread::scope(|s| {
        let core1 = Arc::clone(&ex.core);
        let t1 = s.spawn(move || {
            let mut local = WorkerLocal {
                cur_basin: None,
                consumed_in_sticky: 0,
                sticky_started_at: Instant::now(),
                pops_since_clock: 0,
            };
            let mut guard = core::lock(&core1.sched_mu);
            t1_holds_lock_tx.send(()).ok();
            let env = core::claim_locked(&core1, &mut guard, 0, &mut local).expect("t1 claim 1");
            let after1 = guard.pending_total;
            let inflight1 = guard.inflight.iter().filter(|r| r.0.is_some()).count();
            t1_claimed_tx.send((after1, inflight1)).ok();
            let _ = release_t1_rx.recv_timeout(RECV_TIMEOUT);
            drop(guard);
            env
        });
        // 先确认 t1 已实际持有 sched_mu，再启动 t2，消除 t2 抢先拿锁的测试侧调度竞态
        recv3(&t1_holds_lock_rx);
        let core2 = Arc::clone(&ex.core);
        let t2 = s.spawn(move || {
            let mut local = WorkerLocal {
                cur_basin: None,
                consumed_in_sticky: 0,
                sticky_started_at: Instant::now(),
                pops_since_clock: 0,
            };
            t2_about_lock_tx.send(()).ok();
            let mut guard = core::lock(&core2.sched_mu);
            let env = core::claim_locked(&core2, &mut guard, 1, &mut local).expect("t2 claim 2");
            let after2 = guard.pending_total;
            drop(guard);
            (env, after2)
        });

        let (after1, inflight1) = recv3(&t1_claimed_rx);
        recv3(&t2_about_lock_rx);
        assert_eq!(after1, 1);
        assert_eq!(
            inflight1, 1,
            "while t1 holds sched_mu only 1 claim is visible"
        );
        release_t1_tx.send(()).ok();

        let env1 = t1.join().expect("t1 ok");
        let (env2, after2) = t2.join().expect("t2 ok");
        (env1, env2, after1, after2)
    });

    assert_ne!(
        env1.task_id, env2.task_id,
        "two tasks popped must have distinct task_id"
    );
    assert_eq!(after1, 1);
    assert_eq!(after2, 0, "pending_total decreases by exactly 2");

    {
        let mut s = core::lock(&ex.core.sched_mu);
        let r0 = s.inflight[0].0.take();
        let r1 = s.inflight[1].0.take();
        if let Some(rec) = r0.as_ref() {
            core::note_floor_release_locked(&mut s, rec.floor_group);
        }
        if let Some(rec) = r1.as_ref() {
            core::note_floor_release_locked(&mut s, rec.floor_group);
        }
        s.running_total = s.running_total.saturating_sub(2);
        drop(s);
        drop(r0);
        drop(r1);
    }
    core::write_terminal_once(&env1.slot, TaskOutcome::Completed, None);
    core::write_terminal_once(&env2.slot, TaskOutcome::Completed, None);
    drop(env1);
    drop(env2);
    assert_eq!(ex.metrics_snapshot().running_total, 0);
    assert_masks_zero_and_queues_empty(&ex.core);

    gate.open();
    let _ = ex.join();
}

#[test]
fn it02_batch_close_cancel_atomic_orders() {
    {
        let (ex, gate) = park_gate_ex(base_builder(1, 2, 1));
        let c0 = ex.class_id(0).expect("slot 0");
        let mut sentinel = Vec::new();
        for _ in 0..3 {
            sentinel.push(
                ex.submit(SubmitItem {
                    options: opts(0, c0, false),
                    handle: (),
                    job: |_, _| TaskExit::Completed(()),
                })
                .expect("sentinel"),
            );
        }
        assert!(ex.close(CloseMode::Cancel));
        let pending_after_close = ex.metrics_snapshot().pending_total;
        assert_eq!(pending_after_close, 3);

        let job = |_: CancelToken, n: usize| TaskExit::Completed(n);
        let items: Vec<_> = (0..100)
            .map(|i| SubmitItem {
                options: opts(0, c0, true),
                handle: i,
                job,
            })
            .collect();
        let err = ex.submit_batch(items).expect_err("must reject after close");
        assert_eq!(*err.kind(), SubmitErrorKind::Closed);
        let returned = err.into_item();
        assert_eq!(returned.len(), 100);
        assert_eq!(ex.metrics_snapshot().pending_total, pending_after_close);
        drop(returned);
        assert!(!ex.close(CloseMode::Drain), "second close returns false");
        gate.open();
        for h in sentinel {
            assert_eq!(h.wait_timeout(RECV_TIMEOUT), WaitOutcome::Completed(()));
        }
        let _ = ex.join();
    }

    {
        let (ex, gate) = park_gate_ex(base_builder(1, 2, 1));
        let c0 = ex.class_id(0).expect("slot 0");
        let (stage_a_tx, stage_a_rx) = mpsc::channel::<()>();
        let (go_b1_tx, go_b1_rx) = mpsc::channel::<()>();
        let go_b1_rx = Arc::new(std::sync::Mutex::new(go_b1_rx));
        let go_b1_rx_in = Arc::clone(&go_b1_rx);
        let armed = Arc::new(AtomicBool::new(true));
        let armed_in = Arc::clone(&armed);
        set_hook(&ex, |h| {
            h.after_phase_a = Some(Arc::new(move |_| {
                if armed_in.swap(false, Ordering::SeqCst) {
                    stage_a_tx.send(()).ok();
                    if let Ok(rx) = go_b1_rx_in.lock() {
                        let _ = rx.recv_timeout(RECV_TIMEOUT);
                    }
                }
            }));
        });
        let exec = Arc::new(AtomicUsize::new(0));
        let items: Vec<_> = (0..100)
            .map(|i| {
                let e = Arc::clone(&exec);
                SubmitItem {
                    options: opts(0, c0, true),
                    handle: i,
                    job: move |_: CancelToken, _: usize| {
                        e.fetch_add(1, Ordering::Relaxed);
                        TaskExit::Completed(1usize)
                    },
                }
            })
            .collect();

        let receipt = thread::scope(|s| {
            let batcher = s.spawn(|| ex.submit_batch(items));
            recv3(&stage_a_rx);
            let closer = s.spawn(|| ex.close(CloseMode::Cancel));
            thread::sleep(Duration::from_millis(20));
            assert!(
                !batcher.is_finished(),
                "batch hook holds stage A until released"
            );
            go_b1_tx.send(()).ok();
            let r = batcher
                .join()
                .expect("batcher thread")
                .expect("whole batch accepted before close linearization");
            assert!(
                closer.join().expect("closer thread"),
                "close(Cancel) succeeds once"
            );
            r
        });

        assert_eq!(exec.load(Ordering::Relaxed), 0);
        assert_eq!(receipt.len(), 100);
        assert_eq!(ex.metrics_snapshot().pending_total, 0);
        for h in &receipt.handles {
            assert_eq!(h.outcome(), Some(TaskOutcome::CancelledBeforeStart));
        }
        {
            let s = core::lock(&ex.core.sched_mu);
            assert_eq!(s.settling_cancelled, 0);
        }
        assert_masks_zero_and_queues_empty(&ex.core);
        gate.open();
        let report = ex.join();
        assert_eq!(report.cancelled_before_start_total, 100);
    }
}

#[test]
fn it03_batch_budget_partial_rejected_atomically() {
    let job = |_: CancelToken, _: DropCounter| TaskExit::Completed(1usize);
    let one_charge = charge_of(&job);
    let bucket = VecDeque::<core::Envelope>::with_capacity(64);
    let init_cap_bytes = bucket.capacity() * std::mem::size_of::<core::Envelope>();
    let budget = init_cap_bytes + 50 * one_charge + one_charge / 2;

    let (ex, gate) = park_gate_ex(
        base_builder(1, 1, 1)
            .metadata_budget(budget)
            .initial_queue_capacity_per_bucket(64),
    );
    let m_init = ex.metrics_snapshot();
    assert_eq!(m_init.capacity_bytes_used, init_cap_bytes);
    assert_eq!(m_init.live_bytes_used, 0);

    let c0 = ex.class_id(0).expect("slot 0");
    let drops = Arc::new(AtomicUsize::new(0));
    let items: Vec<_> = (0..100)
        .map(|_| SubmitItem {
            options: opts(0, c0, true),
            handle: DropCounter {
                count: Arc::clone(&drops),
            },
            job,
        })
        .collect();
    let err = ex
        .submit_batch(items)
        .expect_err("budget must reject 100 tasks");
    assert!(matches!(
        err.kind(),
        SubmitErrorKind::MetadataBudgetExhausted { .. }
    ));
    let returned = err.into_item();
    assert_eq!(
        returned.len(),
        100,
        "err.into_item() must return all 100 items"
    );
    assert_eq!(
        drops.load(Ordering::Relaxed),
        0,
        "executor must not drop any caller handle during rejection"
    );
    drop(returned);
    assert_eq!(drops.load(Ordering::Relaxed), 100);

    let m_after = ex.metrics_snapshot();
    assert_eq!(m_after.pending_total, 0, "zero residual queued items");
    assert_eq!(m_after.capacity_bytes_used, m_init.capacity_bytes_used);
    assert_eq!(m_after.live_bytes_used, m_init.live_bytes_used);
    assert!(m_after.metadata_used_total <= m_after.metadata_budget);

    gate.open();
    let _ = ex.join();
}

#[test]
fn it04_cv_wait_wakeup_no_lost_wakeup() {
    let ex = base_builder(1, 2, 1).build().expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let (in_window_tx, in_window_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let release_rx_in = Arc::clone(&release_rx);
    let armed = Arc::new(AtomicBool::new(true));
    let armed_in = Arc::clone(&armed);
    set_hook(&ex, |h| {
        h.before_cv_wait = Some(Arc::new(move || {
            if armed_in.swap(false, Ordering::SeqCst) {
                in_window_tx.send(()).ok();
                if let Ok(rx) = release_rx_in.lock() {
                    let _ = rx.recv_timeout(RECV_TIMEOUT);
                }
            }
        }));
    });

    recv3(&in_window_rx);
    thread::scope(|s| {
        let producer = s.spawn(|| {
            ex.submit(SubmitItem {
                options: opts(0, c0, false),
                handle: (),
                job: |_, _| {
                    thread::sleep(Duration::from_millis(2));
                    TaskExit::Completed(42usize)
                },
            })
        });
        thread::sleep(Duration::from_millis(20));
        release_tx.send(()).ok();
        let h = producer
            .join()
            .expect("producer thread")
            .expect("submit succeeds");
        assert_eq!(
            h.wait_timeout(Duration::from_secs(2)),
            WaitOutcome::Completed(42)
        );
    });
    let _ = ex.join();
}

#[test]
fn it05_four_producers_close_drain() {
    let ex = base_builder(1, 2, 4)
        .max_pending_tasks(200_000)
        .metadata_budget(256 * 1024 * 1024)
        .initial_queue_capacity_per_bucket(256)
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let exec_count = Arc::new(AtomicUsize::new(0));
    let (started_tx, started_rx) = mpsc::channel::<()>();

    let ex_ref = &ex;
    let (all_ok, err_count) = thread::scope(|s| {
        let closer = s.spawn(move || {
            // 确保 4 个生产者各自至少已成功提交 200 条后再 close(Drain)，杜绝全批 Err 空跑假绿
            for _ in 0..4 {
                let _ = started_rx.recv_timeout(RECV_TIMEOUT);
            }
            ex_ref.close(CloseMode::Drain)
        });
        let mut prods = Vec::new();
        for _ in 0..4usize {
            let exec_c = Arc::clone(&exec_count);
            let started_tx = started_tx.clone();
            prods.push(s.spawn(move || {
                let mut ok = Vec::new();
                let mut err_count = 0usize;
                for i in 0..10_000usize {
                    let e_c = Arc::clone(&exec_c);
                    let item = SubmitItem {
                        options: opts(0, c0, true),
                        handle: i,
                        job: move |_: CancelToken, v: usize| {
                            e_c.fetch_add(1, Ordering::Relaxed);
                            TaskExit::Completed(v)
                        },
                    };
                    match ex_ref.submit(item) {
                        Ok(h) => {
                            ok.push(h);
                            if ok.len() == 200 {
                                started_tx.send(()).ok();
                            }
                        }
                        Err(e) => {
                            assert_eq!(*e.kind(), SubmitErrorKind::Closed);
                            let item_back = e.into_item();
                            assert_eq!(item_back.handle, i);
                            drop(item_back);
                            err_count += 1;
                        }
                    }
                }
                (ok, err_count)
            }));
        }
        let mut all_ok = Vec::new();
        let mut err_count = 0usize;
        for p in prods {
            let (ok, errs) = p.join().expect("producer");
            all_ok.extend(ok);
            err_count += errs;
        }
        let cr = closer.join().expect("closer");
        assert!(cr, "first close returns true");
        (all_ok, err_count)
    });

    assert_eq!(all_ok.len() + err_count, 40_000);
    assert!(
        all_ok.len() >= 800,
        "at least 800 tasks accepted before close, got {}",
        all_ok.len()
    );
    assert!(
        err_count > 0,
        "close(Drain) must reject trailing submissions"
    );
    let core_ref = Arc::clone(&ex.core);
    let report = ex.join();
    assert_eq!(report.workers_joined, 4);

    for h in &all_ok {
        assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
    }
    drop(all_ok);
    assert_eq!(
        exec_count.load(Ordering::Relaxed),
        report.completed_total as usize,
        "every Ok task executed exactly once and Err tasks zero times"
    );
    assert_masks_zero_and_queues_empty(&core_ref);
    {
        let s = core::lock(&core_ref.sched_mu);
        assert_eq!(s.workers_alive, 0);
        assert_eq!(
            s.crashed_workers, 0,
            "no worker crash/double-decrement allowed"
        );
    }
}

#[test]
fn it06_close_cancel_vs_claim_race() {
    {
        let ex = base_builder(1, 2, 1).build().expect("build");
        let c0 = ex.class_id(0).expect("slot 0");
        let (blocker_started_tx, blocker_started_rx) = mpsc::channel::<()>();
        let (release_blocker_tx, release_blocker_rx) = mpsc::channel::<()>();
        let _hb = ex
            .submit(SubmitItem {
                options: opts(0, c0, false),
                handle: (),
                job: move |_, _| {
                    blocker_started_tx.send(()).ok();
                    let _ = release_blocker_rx.recv_timeout(RECV_TIMEOUT);
                    TaskExit::Completed(())
                },
            })
            .expect("blocker");
        recv3(&blocker_started_rx);

        let exec_c = Arc::new(AtomicUsize::new(0));
        let mut handles = Vec::new();
        for _ in 0..300 {
            let e = Arc::clone(&exec_c);
            handles.push(
                ex.submit(SubmitItem {
                    options: opts(0, c0, true),
                    handle: (),
                    job: move |_, _| {
                        e.fetch_add(1, Ordering::Relaxed);
                        TaskExit::Completed(())
                    },
                })
                .expect("submit cancellable"),
            );
        }
        assert_eq!(ex.metrics_snapshot().pending_total, 300);

        let worker_handles = ex
            .join_handles
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or_default();
        thread::scope(|s| {
            let closer = s.spawn(|| ex.close(CloseMode::Cancel));
            let deadline = Instant::now() + RECV_TIMEOUT;
            while ex.metrics_snapshot().pending_total != 0 {
                assert!(Instant::now() < deadline, "close removal must finish in 3s");
                thread::sleep(Duration::from_millis(2));
            }
            release_blocker_tx.send(()).ok();
            for h in worker_handles {
                let _ = h.join();
            }
            // 关键：必须在 join closer 之前、仅 join 完 worker OS 线程后立刻核对终态——
            // 若 worker 退出谓词漏了 settling_cancelled，此处 closer 仍在锁外结算，断言必红。
            assert_eq!(
                exec_c.load(Ordering::Relaxed),
                0,
                "removed closures never ran"
            );
            for h in &handles {
                assert_eq!(
                    h.outcome(),
                    Some(TaskOutcome::CancelledBeforeStart),
                    "worker exit implies all close-removed tasks already settled"
                );
            }
            assert!(closer.join().expect("closer thread"));
        });
        drop(handles);
        assert_masks_zero_and_queues_empty(&ex.core);
        let _ = ex.join();
    }

    {
        let ex = base_builder(2, 3, 4).build().expect("build");
        let c0 = ex.class_id(0).expect("slot 0");
        let started = Arc::new((0..500).map(|_| AtomicBool::new(false)).collect::<Vec<_>>());
        let execs = Arc::new((0..500).map(|_| AtomicUsize::new(0)).collect::<Vec<_>>());

        let all_handles = thread::scope(|s| {
            s.spawn(|| {
                thread::sleep(Duration::from_millis(3));
                ex.close(CloseMode::Cancel)
            });
            let mut hs = Vec::new();
            for i in 0..500usize {
                let st = Arc::clone(&started);
                let ex_c = Arc::clone(&execs);
                match ex.submit(SubmitItem {
                    options: opts(0, c0, true),
                    handle: i,
                    job: move |_, idx: usize| {
                        st[idx].store(true, Ordering::Release);
                        ex_c[idx].fetch_add(1, Ordering::Relaxed);
                        TaskExit::Completed(idx)
                    },
                }) {
                    Ok(h) => hs.push((i, h)),
                    Err(e) => {
                        assert_eq!(*e.kind(), SubmitErrorKind::Closed);
                    }
                }
            }
            hs
        });
        let core_ref = Arc::clone(&ex.core);
        let _ = ex.join();
        for (i, h) in &all_handles {
            let o = h.outcome().expect("accepted task terminal after join");
            match o {
                TaskOutcome::Completed => {
                    assert!(started[*i].load(Ordering::Acquire));
                    assert_eq!(execs[*i].load(Ordering::Relaxed), 1);
                }
                TaskOutcome::CancelledBeforeStart => {
                    assert!(
                        !started[*i].load(Ordering::Acquire),
                        "never started if cancelled before start"
                    );
                    assert_eq!(execs[*i].load(Ordering::Relaxed), 0);
                }
                other => panic!("unexpected outcome for cancellable task: {other:?}"),
            }
        }
        assert_masks_zero_and_queues_empty(&core_ref);
    }
}
