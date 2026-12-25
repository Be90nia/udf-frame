//! IT-07..IT-13。

use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;
use std::thread;

use crate::objpool::{ObjectPool, Owned, ResetPhase};

use super::core;
use super::tests::{
    DropCounter, RECV_TIMEOUT, assert_masks_zero_and_queues_empty, base_builder, opts,
    poll_outcome, recv3, set_hook,
};
use super::*;

#[test]
fn it07_non_cancellable_timeout_then_completes() {
    let ex = base_builder(1, 2, 1).build().expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let m_before = ex.metrics_snapshot();

    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, false),
            handle: (),
            job: |_, _| {
                thread::sleep(Duration::from_millis(5));
                TaskExit::Completed(99usize)
            },
        })
        .expect("submit non-cancellable");
    assert!(
        !h.request_cancel(),
        "cancellable=false request_cancel must return false"
    );
    assert_eq!(
        h.wait_timeout(Duration::from_nanos(1)),
        WaitOutcome::TimedOut
    );
    assert_eq!(
        h.outcome(),
        None,
        "timeout alone must not write a terminal outcome"
    );

    let final_o = poll_outcome(|| h.outcome(), RECV_TIMEOUT).expect("task must eventually finish");
    assert_eq!(
        final_o,
        TaskOutcome::Completed,
        "late real outcome must be Completed"
    );
    let m_after = ex.metrics_snapshot();
    assert_eq!(
        m_after.completed_after_timeout - m_before.completed_after_timeout,
        1,
        "completed_after_timeout +1"
    );
    assert_eq!(
        m_after.cancelled_before_start_total - m_before.cancelled_before_start_total,
        0
    );
    assert_eq!(
        m_after.cancelled_coop_total - m_before.cancelled_coop_total,
        0
    );
    let _ = ex.join();
}

#[test]
fn it08_request_cancel_before_pop_skips_job() {
    let pool = Arc::new(ObjectPool::new(4, 4, || vec![7u8; 32]));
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

    let exec = Arc::new(AtomicUsize::new(0));
    let exec_in = Arc::clone(&exec);
    let drops = Arc::new(AtomicUsize::new(0));
    let owned = pool.acquire_owned();
    assert_eq!(pool.metrics().core.borrowed, 1);
    let wrapped = ex.wrap_owned(owned);

    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: (
                DropCounter {
                    count: Arc::clone(&drops),
                },
                wrapped,
            ),
            job: move |_, _h: (DropCounter, PooledHandle<Vec<u8>>)| {
                exec_in.fetch_add(1, Ordering::Relaxed);
                TaskExit::Completed(())
            },
        })
        .expect("submit cancellable");
    assert!(
        h.request_cancel(),
        "cancellable=true request_cancel succeeds"
    );
    release_blocker_tx.send(()).ok();

    assert_eq!(
        h.wait_timeout(RECV_TIMEOUT),
        WaitOutcome::Cancelled(CancelKind::BeforeStart)
    );
    assert_eq!(h.outcome(), Some(TaskOutcome::CancelledBeforeStart));
    assert_eq!(exec.load(Ordering::Relaxed), 0, "job closure never called");
    assert_eq!(
        drops.load(Ordering::Relaxed),
        1,
        "captured DropCounter dropped exactly once"
    );
    assert_eq!(pool.metrics().core.borrowed, 0, "pool handle released once");
    assert_eq!(
        pool.metrics().core.idle,
        1,
        "normal non-unwind drop returns object to idle"
    );
    assert_eq!(pool.metrics().panic_dropped, 0);
    let _ = ex.join();
}

#[test]
fn it09_cooperative_cancel_and_completed_override() {
    let ex = base_builder(1, 2, 2).build().expect("build");
    let c0 = ex.class_id(0).expect("slot 0");

    let (started_a_tx, started_a_rx) = mpsc::channel::<()>();
    let h_a = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: (),
            job: move |tok: CancelToken, _| {
                started_a_tx.send(()).ok();
                let deadline = Instant::now() + RECV_TIMEOUT;
                while !tok.is_cancelled() {
                    assert!(Instant::now() < deadline, "cancel token must be set");
                    thread::sleep(Duration::from_millis(1));
                }
                TaskExit::<usize>::Cancelled
            },
        })
        .expect("submit A");
    recv3(&started_a_rx);
    assert!(h_a.request_cancel());
    assert_eq!(
        h_a.wait_timeout(RECV_TIMEOUT),
        WaitOutcome::Cancelled(CancelKind::Cooperative)
    );
    assert_eq!(h_a.outcome(), Some(TaskOutcome::CancelledCooperative));

    let (started_b_tx, started_b_rx) = mpsc::channel::<()>();
    let h_b = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: (),
            job: move |tok: CancelToken, _| {
                started_b_tx.send(()).ok();
                let deadline = Instant::now() + RECV_TIMEOUT;
                while !tok.is_cancelled() {
                    assert!(Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(1));
                }
                TaskExit::Completed(123usize)
            },
        })
        .expect("submit B");
    recv3(&started_b_rx);
    assert!(h_b.request_cancel());
    assert_eq!(h_b.wait_timeout(RECV_TIMEOUT), WaitOutcome::Completed(123));
    assert_eq!(h_b.outcome(), Some(TaskOutcome::Completed));
    let _ = ex.join();
}

#[test]
fn it10_panic_isolated_and_pool_panic_dropped() {
    let ex = base_builder(1, 2, 1).build().expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let pool = Arc::new(ObjectPool::new(4, 4, || vec![1u8; 16]));
    let owned: Owned<Vec<u8>> = pool.acquire_owned();
    let m0 = pool.metrics();
    assert_eq!(pool.metrics().core.borrowed, 1);
    let h1 = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: owned,
            job: |_, o: Owned<Vec<u8>>| -> TaskExit<usize> {
                assert_eq!(o.len(), 16);
                panic!("intentional closure panic for IT-10");
            },
        })
        .expect("submit panicking job");
    let h2 = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: 7usize,
            job: |_, v| TaskExit::Completed(v * 6),
        })
        .expect("submit follow-up job on same worker");

    assert_eq!(h2.wait_timeout(RECV_TIMEOUT), WaitOutcome::Completed(42));
    assert_eq!(h1.wait_timeout(RECV_TIMEOUT), WaitOutcome::Panicked);
    assert_eq!(
        h1.outcome(),
        Some(TaskOutcome::Panicked),
        "slot terminal is Panicked"
    );

    let m1 = pool.metrics();
    assert_eq!(
        m1.panic_dropped - m0.panic_dropped,
        1,
        "Owned dropped during unwind goes through objpool panic_dropped branch"
    );
    assert_eq!(
        m1.core.borrowed, 0,
        "universe borrowed quota released without leak"
    );
    assert_eq!(
        m1.core.idle - m0.core.idle,
        0,
        "panicked object not returned to idle"
    );
    assert_eq!(m1.constructed - m0.constructed, 0);

    // 吸收态单元核验：再写 WorkerExit 不得覆盖已有 Panicked（MUT-15 剥闸点）
    assert!(!core::write_terminal_once(
        &h1.slot,
        TaskOutcome::WorkerExit,
        None
    ));
    assert_eq!(h1.outcome(), Some(TaskOutcome::Panicked));
    assert_masks_zero_and_queues_empty(&ex.core);
    let _ = ex.join();
}

#[test]
fn it11_worker_exit_guard_claimed_not_started() {
    let ex = base_builder(1, 2, 1).build().expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let job_ran = Arc::new(AtomicUsize::new(0));
    let job_ran_in = Arc::clone(&job_ran);

    set_hook(&ex, |h| {
        h.after_claim_before_job = Some(Arc::new(|task_id: u64| {
            if task_id == 1 {
                panic!("simulated non-recoverable worker exit before job");
            }
        }));
    });

    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: (),
            job: move |_, _| {
                job_ran_in.fetch_add(1, Ordering::Relaxed);
                TaskExit::Completed(())
            },
        })
        .expect("submit task 1");
    assert_eq!(h.task_id(), 1);

    let o = poll_outcome(|| h.outcome(), RECV_TIMEOUT).expect("WorkerExitGuard must settle slot");
    assert_eq!(o, TaskOutcome::WorkerExit);
    assert_eq!(
        job_ran.load(Ordering::Relaxed),
        0,
        "job closure never executed"
    );

    let core_ref = Arc::clone(&ex.core);
    let report = ex.join();
    assert_eq!(report.workers_joined, 1);
    assert!(report.worker_exit_total >= 1);
    let m = ex_metrics_from_core(&core_ref);
    assert_eq!(m.inflight_count, 0, "inflight[w] cleaned");
    assert_eq!(m.running_total, 0, "running_total decremented");
    assert_eq!(m.workers_alive, 0);
    assert_masks_zero_and_queues_empty(&core_ref);
}

fn ex_metrics_from_core(core_ref: &Arc<core::SharedCore>) -> ExecutorMetrics {
    let s = core::lock(&core_ref.sched_mu);
    core::metrics_snapshot_locked(core_ref, &s)
}

#[test]
fn it12_join_timeout_still_running_then_join() {
    let mut ex = base_builder(1, 2, 2).build().expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, false),
            handle: (),
            job: move |_, _| {
                started_tx.send(()).ok();
                thread::sleep(Duration::from_millis(50));
                TaskExit::Completed(())
            },
        })
        .expect("submit 50ms task");
    recv3(&started_rx);

    let obs = ex.join_timeout(Duration::from_millis(1));
    match obs {
        JoinObservation::StillRunning {
            running_tasks,
            active_workers,
            ..
        } => {
            assert!(
                running_tasks >= 1,
                "long task still running, got {running_tasks}"
            );
            assert!(active_workers >= 1);
        }
        other => panic!("expected StillRunning, got {other:?}"),
    }
    assert_eq!(h.outcome(), None, "still running before join");
    let core_ref = Arc::clone(&ex.core);
    let report = ex.join();
    assert_eq!(report.workers_joined, 2);
    assert_eq!(
        h.outcome(),
        Some(TaskOutcome::Completed),
        "all task outcomes settled"
    );
    assert!(report.completed_total >= 1);
    assert_masks_zero_and_queues_empty(&core_ref);
}

#[test]
fn it13_shared_pooled_refcount_and_isolation() {
    let pool = Arc::new(ObjectPool::with_reset(
        4,
        4,
        || vec![0xAAu8; 64],
        |v: &mut Vec<u8>| v.fill(0xFF),
        ResetPhase::OnReturn,
    ));
    let ex = base_builder(1, 2, 1)
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("slot 0");

    let owned = pool.acquire_owned();
    let shared = ex.wrap_shared(owned);
    let s1 = shared.clone();
    let s2 = shared.clone();
    let s3 = shared.clone();
    drop(shared);

    let (in_task_tx, in_task_rx) = mpsc::channel::<()>();
    let (release_task_tx, release_task_rx) = mpsc::channel::<()>();
    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: s3,
            job: move |_, s: SharedPooled<Vec<u8>>| {
                in_task_tx.send(()).ok();
                let _ = release_task_rx.recv_timeout(RECV_TIMEOUT);
                assert!(
                    s.iter().all(|&b| b == 0xAA),
                    "while last Arc remains held, object content must never be reset/overwritten"
                );
                TaskExit::Completed(s.len())
            },
        })
        .expect("submit shared holder");
    recv3(&in_task_rx);
    let idle_before = pool.metrics().core.idle;

    drop(s1);
    drop(s2);
    {
        let m = pool.metrics();
        assert_eq!(
            m.core.idle, idle_before,
            "dropping 2 of 3 refs must not return object to idle"
        );
        assert_eq!(
            m.core.borrowed, 1,
            "object still borrowed out while 1 Arc remains"
        );
        assert_eq!(m.panic_dropped, 0);
    }
    release_task_tx.send(()).ok();
    assert_eq!(h.wait_timeout(RECV_TIMEOUT), WaitOutcome::Completed(64));

    let deadline = Instant::now() + RECV_TIMEOUT;
    while pool.metrics().core.idle == idle_before {
        assert!(
            Instant::now() < deadline,
            "last Arc drop must return object to idle"
        );
        thread::sleep(Duration::from_millis(1));
    }
    let m1 = pool.metrics();
    assert_eq!(
        m1.core.idle,
        idle_before + 1,
        "PooledHandleCore::drop ran once on last Arc"
    );
    assert_eq!(m1.core.borrowed, 0);
    assert_eq!(m1.panic_dropped, 0, "normal non-unwind return");

    // 确认池内对象在归还时执行了 reset（0xFF）
    let again = pool.acquire_owned();
    assert!(again.iter().all(|&b| b == 0xFF));
    drop(again);
    let _ = ex.join();
}
