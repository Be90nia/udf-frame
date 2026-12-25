#![cfg(all(feature = "class-basin", feature = "tokio"))]

//! `tiered_basin::async_bridge` 公开 API 集成测试（Tokio multi_thread 实测面）。
//!
//! 覆盖：并发 100 提交零重复、外层超时 → 协作取消联动、`close(Cancel)` 关闭联动
//! 不挂死、current_thread runtime 直接 `.await` 桥接、panic 映射、运行中显式协作
//! 取消、close 后提交拒绝且原封退回 `SubmitItem`。
//! 所有可能挂死的等待一律有界（`BOUND` / `tokio::time::timeout`）；指标断言一律
//! 有界轮询（终态可见先于计数器递增，直接断言会引入时序 flake）。

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use skeleton_infra::fx::{FxScope, Spawned};
use skeleton_infra::tiered_basin::async_bridge::{AsyncBasinClient, BasinAsyncResult, BasinTask};
use skeleton_infra::tiered_basin::{
    CancelToken, ClassId, ClosePoolPolicy, Executor, StickyMode, SubmitErrorKind, SubmitItem,
    SubmitOptions, TaskExit, TaskOutcome,
};

/// 单测内一切可能等待的硬上界；超界即 panic（判别力优先于静默等待）。
const BOUND: Duration = Duration::from_secs(5);

/// 本仓 `tokio::spawn` 直调被 clippy 闸封死：并发外层等待任务一律走
/// `FxScope::spawn_tracked` 命名口（无界档，等价旧 spawn 的生命周期托管形态）。
fn spawn_on<T: Send + 'static>(
    scope: &FxScope,
    fut: impl Future<Output = T> + Send + 'static,
) -> Spawned<T> {
    scope.spawn_tracked(fut).expect("scope open")
}

fn setup(workers: usize) -> (AsyncBasinClient, ClassId) {
    let exec = Executor::builder(2, 2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(workers)
        .build()
        .expect("executor builds");
    let cid = exec.class_id(0).expect("class slot 0");
    (AsyncBasinClient::new(exec), cid)
}

/// 有界轮询直到任务终态等于 `want`；提前落成其它终态立即 panic（保判别力）。
async fn bounded_poll_outcome<R: 'static>(task: &BasinTask<R>, want: TaskOutcome) {
    let deadline = Instant::now() + BOUND;
    loop {
        match task.outcome() {
            Some(o) if o == want => return,
            Some(o) => panic!("unexpected terminal outcome {o:?}, want {want:?}"),
            None => {}
        }
        assert!(
            Instant::now() < deadline,
            "outcome never reached {want:?} within {BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// 有界轮询直到谓词成立；超界 panic。
async fn bounded_until<F: Fn() -> bool>(what: &str, pred: F) {
    let deadline = Instant::now() + BOUND;
    while !pred() {
        assert!(
            Instant::now() < deadline,
            "{what} not reached within {BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hundred_concurrent_async_submits_deliver_unique_results() {
    let (client, cid) = setup(4);
    let scope = FxScope::new();
    let mut futs = Vec::with_capacity(100);
    for tag in 0..100u64 {
        let item = SubmitItem {
            options: SubmitOptions {
                weight_tier: (tag % 2) as u8,
                class_id: cid,
                cancellable: true,
            },
            handle: (),
            job: move |_: CancelToken, _: ()| TaskExit::Completed(tag * 10 + 7),
        };
        let client = client.clone();
        futs.push(spawn_on(&scope, async move {
            match client.run_async(item, None).await.expect("submit ok") {
                BasinAsyncResult::Completed(v) => v,
                other => panic!("expected Completed, got {other:?}"),
            }
        }));
    }
    let mut seen = HashSet::new();
    for fut in futs {
        let v = tokio::time::timeout(BOUND, fut.join())
            .await
            .expect("join bounded")
            .expect("task ok");
        assert_eq!(v % 10, 7, "result must match its own submitted tag");
        assert!(seen.insert(v), "duplicate result {v}");
    }
    assert_eq!(seen.len(), 100);
    // 终态可见先于计数递增（write_terminal_once 落账顺序），指标走有界轮询
    bounded_until("completed_total == 100", || {
        client.metrics_snapshot().completed_total == 100
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outer_timeout_triggers_cooperative_cancel_and_reports_timed_out() {
    let (client, cid) = setup(1);
    let item = SubmitItem {
        options: SubmitOptions {
            weight_tier: 0,
            class_id: cid,
            cancellable: true,
        },
        handle: (),
        job: move |tok: CancelToken, _: ()| {
            // 阻塞等待协作取消标志（迭代帽兜底，绝不死循环；内层闭包本就运行在
            // 内层 OS worker 线程上，阻塞属内层语义）
            for _ in 0..10_000 {
                if tok.is_cancelled() {
                    return TaskExit::<u64>::Cancelled;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            TaskExit::Completed(u64::MAX)
        },
    };
    let task = client.submit_async(item).expect("submit ok");
    let res = tokio::time::timeout(BOUND, task.with_timeout(Duration::from_millis(30)))
        .await
        .expect("with_timeout bounded");
    let task = match res {
        BasinAsyncResult::TimedOut { task } => task,
        other => panic!("expected TimedOut, got {other:?}"),
    };
    // 外层已 request_cancel；保留句柄可继续观察内层真实终态走向协作取消
    bounded_poll_outcome(&task, TaskOutcome::CancelledCooperative).await;
    bounded_until("cancelled_coop_total >= 1", || {
        client.metrics_snapshot().cancelled_coop_total >= 1
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_cancel_settles_waiting_future_without_hang() {
    let (client, cid) = setup(1);
    let release = Arc::new(AtomicBool::new(false));
    let holder_release = release.clone();
    let started = Arc::new(AtomicBool::new(false));
    let holder_started = started.clone();

    // 占住唯一 worker 的不可取消 holder：close(Cancel) 不得摘除它。
    // 先等 holder 确实开跑（worker 认领 µs 级，事件门消除时序竞态），再提交 victim。
    let holder = SubmitItem {
        options: SubmitOptions {
            weight_tier: 0,
            class_id: cid,
            cancellable: false,
        },
        handle: (),
        job: move |_: CancelToken, _: ()| {
            holder_started.store(true, Ordering::Release);
            while !holder_release.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(1));
            }
            TaskExit::Completed(0u64)
        },
    };
    let holder_task = client.submit_async(holder).expect("holder submitted");
    let scope = FxScope::new();
    let holder_fut = spawn_on(&scope, async move { holder_task.join_async().await });

    // victim：可取消、排在 holder 之后必然入队
    let victim = SubmitItem {
        options: SubmitOptions {
            weight_tier: 1,
            class_id: cid,
            cancellable: true,
        },
        handle: (),
        job: move |_: CancelToken, _: ()| TaskExit::Completed(9u64),
    };
    // holder 已被认领（唯一 worker 忙），victim 此刻提交必然入队且不会被认领
    bounded_until("holder claimed by worker", || {
        started.load(Ordering::Acquire)
    })
    .await;
    let victim_task = client.submit_async(victim).expect("victim submitted");
    let victim_fut = spawn_on(&scope, async move { victim_task.join_async().await });

    // victim 已入队且未开始（pending == 1）才 close
    bounded_until("victim queued (pending_total == 1)", || {
        client.metrics_snapshot().pending_total == 1
    })
    .await;

    assert!(client.close_cancel());

    // close 后新提交拒绝且原封退回 SubmitItem（闭包/句柄所有权完好）
    let rejected = client
        .submit_async(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid,
                cancellable: true,
            },
            handle: (),
            job: |_: CancelToken, _: ()| TaskExit::Completed(0u64),
        })
        .expect_err("submit must be rejected after close");
    assert!(matches!(rejected.kind(), SubmitErrorKind::Closed));
    let _item_back = rejected.into_item(); // 原封取回，证所有权完好

    // 仍在等待的外层 future 在有界时间内拿到取消结果，绝不挂死
    let settled = tokio::time::timeout(BOUND, victim_fut.join())
        .await
        .expect("victim future must settle after close(Cancel)");
    match settled.expect("task ok") {
        BasinAsyncResult::Inner(TaskOutcome::CancelledBeforeStart) => {}
        other => panic!("expected CancelledBeforeStart, got {other:?}"),
    }

    // holder 不受 close(Cancel) 影响，释放后如实完成
    release.store(true, Ordering::Release);
    let holder_res = tokio::time::timeout(BOUND, holder_fut.join())
        .await
        .expect("holder future bounded");
    assert!(matches!(
        holder_res.expect("task ok"),
        BasinAsyncResult::Completed(0)
    ));
}

#[tokio::test]
async fn await_bridge_on_current_thread_runtime_does_not_deadlock() {
    let (client, cid) = setup(2);
    for i in 0..10u64 {
        let item = SubmitItem {
            options: SubmitOptions {
                weight_tier: (i % 2) as u8,
                class_id: cid,
                cancellable: true,
            },
            handle: (),
            job: move |_: CancelToken, _: ()| TaskExit::Completed(i),
        };
        let res = tokio::time::timeout(BOUND, client.run_async(item, Some(Duration::from_secs(1))))
            .await
            .expect("run_async bounded");
        match res.expect("submit ok") {
            BasinAsyncResult::Completed(v) => assert_eq!(v, i),
            other => panic!("expected Completed({i}), got {other:?}"),
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inner_panic_maps_to_panicked_result() {
    let (client, cid) = setup(2);
    let item = SubmitItem {
        options: SubmitOptions {
            weight_tier: 0,
            class_id: cid,
            cancellable: true,
        },
        handle: (),
        job: |_: CancelToken, _: ()| -> TaskExit<u64> { panic!("boom") },
    };
    let res = tokio::time::timeout(BOUND, client.run_async(item, Some(Duration::from_secs(2))))
        .await
        .expect("run_async bounded");
    assert!(matches!(
        res.expect("submit ok"),
        BasinAsyncResult::Inner(TaskOutcome::Panicked)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_request_cancel_midrun_maps_to_cooperative_result() {
    let (client, cid) = setup(1);
    let started = Arc::new(AtomicBool::new(false));
    let job_started = started.clone();
    let item = SubmitItem {
        options: SubmitOptions {
            weight_tier: 0,
            class_id: cid,
            cancellable: true,
        },
        handle: (),
        job: move |tok: CancelToken, _: ()| {
            job_started.store(true, Ordering::Release);
            for _ in 0..10_000 {
                if tok.is_cancelled() {
                    return TaskExit::<u64>::Cancelled;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            TaskExit::Completed(u64::MAX)
        },
    };
    let task = client.submit_async(item).expect("submit ok");
    // 先确认闭包已开跑（否则 request_cancel 可能早于 worker 认领 → BeforeStart 竞态）
    bounded_until("closure started", || started.load(Ordering::Acquire)).await;
    assert!(task.request_cancel());
    let res = tokio::time::timeout(BOUND, task.join_async())
        .await
        .expect("join_async bounded");
    assert!(matches!(
        res,
        BasinAsyncResult::Inner(TaskOutcome::CancelledCooperative)
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn close_drain_lets_queued_tasks_finish_and_futures_observe() {
    let (client, cid) = setup(1);
    let started = Arc::new(AtomicBool::new(false));
    let blocker_started = started.clone();
    // 先等 blocker 确实开跑（唯一 worker 忙），queued 提交后必然在队
    let blocker = SubmitItem {
        options: SubmitOptions {
            weight_tier: 0,
            class_id: cid,
            cancellable: false,
        },
        handle: (),
        job: move |_: CancelToken, _: ()| {
            blocker_started.store(true, Ordering::Release);
            std::thread::sleep(Duration::from_millis(50));
            TaskExit::Completed(0u64)
        },
    };
    let blocker_task = client.submit_async(blocker).expect("blocker submitted");
    let scope = FxScope::new();
    let blocker_fut = spawn_on(&scope, async move { blocker_task.join_async().await });

    bounded_until("blocker claimed by worker", || {
        started.load(Ordering::Acquire)
    })
    .await;

    let queued = SubmitItem {
        options: SubmitOptions {
            weight_tier: 1,
            class_id: cid,
            cancellable: true,
        },
        handle: (),
        job: move |_: CancelToken, _: ()| TaskExit::Completed(3u64),
    };
    let queued_task = client.submit_async(queued).expect("queued submitted");
    let queued_fut = spawn_on(&scope, async move { queued_task.join_async().await });

    bounded_until("queued task pending (pending_total == 1)", || {
        client.metrics_snapshot().pending_total == 1
    })
    .await;
    assert!(client.close_drain());

    // Drain：队列照常消费完，等待 future 收到 Completed 而非取消
    let res = tokio::time::timeout(BOUND, queued_fut.join())
        .await
        .expect("queued future bounded");
    assert!(matches!(
        res.expect("task ok"),
        BasinAsyncResult::Completed(3)
    ));
    let blocker_res = tokio::time::timeout(BOUND, blocker_fut.join())
        .await
        .expect("blocker future bounded");
    assert!(matches!(
        blocker_res.expect("task ok"),
        BasinAsyncResult::Completed(0)
    ));
    // close 后新提交拒绝
    let rejected = client
        .submit_async(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid,
                cancellable: true,
            },
            handle: (),
            job: |_: CancelToken, _: ()| TaskExit::Completed(0u64),
        })
        .expect_err("submit must be rejected after close(Drain)");
    assert!(matches!(rejected.kind(), SubmitErrorKind::Closed));
    let _item_back = rejected.into_item();
    // client 在此出界析构：未 join 的执行器外壳 Drop 触发 close(Drain)，worker 自行退出，不阻塞测试
}
