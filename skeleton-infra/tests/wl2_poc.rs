#![cfg(feature = "wl2-poc")]

//! WLocal-2 消融观测层功能测试（纯正确性，无性能计时断言）。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use skeleton_infra::tiered_basin::{
    CloseMode, ClosePoolPolicy, Executor, ExecutorBuilder, JoinObservation, StickyMode, SubmitItem,
    SubmitOptions, TaskExit, WaitOutcome,
};

const NORMAL_EXIT: u64 = 1;
const ABNORMAL_EXIT: u64 = 1 << 1;

fn base_builder(workers: usize, mode: u8, batch_b: u64) -> ExecutorBuilder {
    Executor::builder(4, 1)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(None)
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(workers)
        .with_wl2_poc(mode, batch_b)
}

fn submit_counting(
    ex: &Executor,
    n: usize,
    completed: &Arc<AtomicU64>,
) -> Vec<skeleton_infra::tiered_basin::TaskHandle<()>> {
    let mut handles = Vec::with_capacity(n);
    for i in 0..n {
        let c = ex.class_id((i % 4) as u32).expect("class id");
        let done = Arc::clone(completed);
        let h = ex
            .submit(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: c,
                    cancellable: false,
                },
                handle: (),
                job: move |_, _| {
                    done.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(())
                },
            })
            .expect("submit task");
        handles.push(h);
    }
    handles
}

fn wait_workers_exited(ex: &mut Executor) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if matches!(
            ex.join_timeout(Duration::from_millis(50)),
            JoinObservation::Converged
        ) && ex.metrics_snapshot().workers_alive == 0
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "workers did not exit before deadline"
        );
    }
}

#[test]
fn d_mode_normal_close_flush_is_exact() {
    for batch_b in [1u64, 64] {
        let workers = 4usize;
        let n_tasks = 10_003usize;
        let mut ex = base_builder(workers, 2, batch_b)
            .build()
            .expect("build executor");
        assert_eq!(ex.wl2_read_published(), vec![0; workers]);
        let completed = Arc::new(AtomicU64::new(0));
        let handles = submit_counting(&ex, n_tasks, &completed);

        let (running_vals, backlog) = ex.wl2_snapshot_with_backlog();
        assert_eq!(running_vals.len(), workers);
        assert!(running_vals.iter().sum::<u64>() <= n_tasks as u64);
        assert!(backlog <= n_tasks as u64);

        for h in handles {
            assert_eq!(
                h.wait_timeout(Duration::from_secs(10)),
                WaitOutcome::Completed(())
            );
        }
        assert_eq!(completed.load(Ordering::Relaxed), n_tasks as u64);

        ex.close(CloseMode::Drain);
        wait_workers_exited(&mut ex);

        let published = ex.wl2_read_published();
        assert_eq!(
            published.iter().sum::<u64>(),
            n_tasks as u64,
            "normal exit flush must not lose remainder (B={batch_b})"
        );
        for flags in ex.wl2_worker_flags() {
            assert_ne!(flags & NORMAL_EXIT, 0, "expected NORMAL_EXIT flag");
            assert_eq!(
                flags & ABNORMAL_EXIT,
                0,
                "normal exit must not set ABNORMAL_EXIT"
            );
        }
        let (after_vals, after_backlog) = ex.wl2_snapshot_with_backlog();
        assert_eq!(after_vals, published);
        assert_eq!(after_backlog, 0);

        let report = ex.join();
        assert_eq!(report.workers_joined, workers);
        assert_eq!(report.completed_total, n_tasks as u64);
    }
}

#[test]
fn task_panic_is_caught_and_preserves_conservation_and_flags() {
    let workers = 4usize;
    let n_tasks = 1_003usize;
    let expected_panics = (0..n_tasks).filter(|i| i % 7 == 3).count() as u64;
    let ex = base_builder(workers, 2, 16)
        .build()
        .expect("build executor");

    let mut handles = Vec::with_capacity(n_tasks);
    for i in 0..n_tasks {
        let c = ex.class_id((i % 4) as u32).expect("class id");
        let h = ex
            .submit(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: c,
                    cancellable: false,
                },
                handle: i,
                job: |_, i: usize| {
                    if i % 7 == 3 {
                        panic!("intentional job panic {i}");
                    }
                    TaskExit::Completed(i)
                },
            })
            .expect("submit task");
        handles.push(h);
    }

    let mut observed_panics = 0u64;
    let mut observed_completed = 0u64;
    for h in handles {
        match h.wait_timeout(Duration::from_secs(10)) {
            WaitOutcome::Panicked => observed_panics += 1,
            WaitOutcome::Completed(_) => observed_completed += 1,
            other => panic!("unexpected task outcome: {other:?}"),
        }
    }
    assert_eq!(observed_panics, expected_panics);
    assert_eq!(observed_completed, n_tasks as u64 - expected_panics);

    let mut ex = ex;
    ex.close(CloseMode::Drain);
    wait_workers_exited(&mut ex);

    assert_eq!(
        ex.wl2_read_published().iter().sum::<u64>(),
        n_tasks as u64,
        "panicked tasks were claimed and counted; worker survived to flush"
    );
    for flags in ex.wl2_worker_flags() {
        assert_ne!(flags & NORMAL_EXIT, 0);
        assert_eq!(
            flags & ABNORMAL_EXIT,
            0,
            "job panic must not set abnormal bit"
        );
    }
    let report = ex.join();
    assert_eq!(report.panicked_total, expected_panics);
    assert_eq!(report.worker_exit_total, 0);
}

struct PanicOnDrop;

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        panic!("wl2 test drop panic outside catch_unwind");
    }
}

#[test]
fn worker_unwind_outside_catch_unwind_marks_abnormal_without_flushing() {
    let ex = base_builder(1, 2, 16).build().expect("build executor");
    let c0 = ex.class_id(0).expect("class id");
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    let h1 = ex
        .submit(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: c0,
                cancellable: false,
            },
            handle: (),
            job: move |_, _| {
                started_tx.send(()).expect("signal blocker started");
                release_rx.recv().expect("wait for blocker release");
                TaskExit::Completed(())
            },
        })
        .expect("submit blocker task");
    started_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("blocker task running");

    let h2 = ex
        .submit(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: c0,
                cancellable: true,
            },
            handle: PanicOnDrop,
            job: |_, _payload: PanicOnDrop| TaskExit::Completed(()),
        })
        .expect("submit drop-panic task");
    assert!(h2.request_cancel());
    release_tx.send(()).expect("release blocker");
    assert_eq!(
        h1.wait_timeout(Duration::from_secs(5)),
        WaitOutcome::Completed(())
    );
    // run_claimed_outside_lock 对「开始前已取消」分支直接 drop(run)，不在 catch_unwind 内：
    // PanicOnDrop 触发 worker 线程 unwind，WorkerExitGuard 标记 abnormal 并兜底写 h2 终态。
    assert!(!matches!(
        h2.wait_timeout(Duration::from_secs(5)),
        WaitOutcome::TimedOut
    ));

    let mut ex = ex;
    wait_workers_exited(&mut ex);
    let flags = ex.wl2_worker_flags();
    assert_eq!(flags.len(), 1);
    assert_ne!(
        flags[0] & ABNORMAL_EXIT,
        0,
        "worker unwind must set ABNORMAL_EXIT"
    );
    assert_eq!(
        flags[0] & NORMAL_EXIT,
        0,
        "unwind exit must not set NORMAL_EXIT"
    );
    assert_eq!(
        ex.wl2_read_published(),
        vec![0],
        "abnormal exit must not flush unpublished remainder (< B)"
    );

    let report = ex.join();
    assert_eq!(
        report.panicked_total, 0,
        "panic escaped catch_unwind, not a task panic"
    );
    assert_eq!(report.worker_exit_total, 1);
}

#[test]
fn mode_zero_and_c_mode_do_not_publish() {
    for explicit_off in [false, true] {
        let mut b = Executor::builder(4, 1)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(None)
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .worker_count(3);
        if explicit_off {
            b = b.with_wl2_poc(0, 32);
        }
        let mut ex = b.build().expect("build off executor");
        let completed = Arc::new(AtomicU64::new(0));
        let handles = submit_counting(&ex, 200, &completed);
        for h in handles {
            assert_eq!(
                h.wait_timeout(Duration::from_secs(5)),
                WaitOutcome::Completed(())
            );
        }
        assert!(ex.wl2_read_published().is_empty());
        assert!(ex.wl2_worker_flags().is_empty());
        let (vals, backlog) = ex.wl2_snapshot_with_backlog();
        assert!(vals.is_empty());
        assert_eq!(backlog, ex.metrics_snapshot().pending_total as u64);
        ex.close(CloseMode::Drain);
        wait_workers_exited(&mut ex);
        assert!(ex.wl2_read_published().is_empty());
        ex.join();
    }

    let workers = 4usize;
    let mut ex = base_builder(workers, 1, 4)
        .build()
        .expect("build C executor");
    let completed = Arc::new(AtomicU64::new(0));
    let handles = submit_counting(&ex, 503, &completed);
    assert_eq!(ex.wl2_read_published().len(), workers);
    for h in handles {
        assert_eq!(
            h.wait_timeout(Duration::from_secs(5)),
            WaitOutcome::Completed(())
        );
    }
    assert_eq!(
        ex.wl2_read_published(),
        vec![0; workers],
        "C mode never publishes during execution"
    );
    ex.close(CloseMode::Drain);
    wait_workers_exited(&mut ex);
    assert_eq!(
        ex.wl2_read_published(),
        vec![0; workers],
        "C mode never publishes on normal exit flush"
    );
    assert_eq!(ex.wl2_worker_flags(), vec![0; workers]);
    ex.join();
}
