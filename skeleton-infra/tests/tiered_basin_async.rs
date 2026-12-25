#![cfg(all(feature = "class-basin", feature = "tokio"))]

//! `tiered_basin::async_bridge` 公开 API 集成测试（Tokio multi_thread 实测面）。
//!
//! 覆盖：并发 100 提交零重复、外层超时 → 协作取消联动、`close(Cancel)` 关闭联动
//! 不挂死、current_thread runtime 直接 `.await` 桥接、panic 映射、运行中显式协作
//! 取消、close 后提交拒绝且原封退回 `SubmitItem`。
//! 所有可能挂死的等待一律有界（`BOUND` / `tokio::time::timeout`）；指标断言一律
//! 有界轮询（终态可见先于计数器递增，直接断言会引入时序 flake）。

use std::collections::HashSet;
use std::future::{Future, ready};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, PoisonError, mpsc};
use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
use std::time::{Duration, Instant};

use skeleton_infra::fx::{FxScope, Spawned};
use skeleton_infra::tiered_basin::async_bridge::{
    AsyncBasinClient, BasinAsyncResult, BasinTask, BridgeConfigError, CompletionMode,
};
use skeleton_infra::tiered_basin::{
    CancelToken, ClassId, ClosePoolPolicy, Executor, StickyMode, SubmitErrorKind, SubmitItem,
    SubmitOptions, TaskExit, TaskOutcome, WaitOutcome,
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

// ======================================================================
// Wave 2A（PR-B）：V4.0 §6 T-10～T-18、T-21～T-23、T-25（TA 面）
// 计数探针区分 by-value `wake`（终态 `wake_registered` 消费所有权回调）与
// `wake_by_ref`（轮询快查 / timer wheel），使公开黑盒测试可精确分辨事件唤醒与轮询。
// ======================================================================

struct TaProbe {
    drops: AtomicUsize,
    wake_value: AtomicUsize,
    wake_ref: AtomicUsize,
}

impl TaProbe {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            drops: AtomicUsize::new(0),
            wake_value: AtomicUsize::new(0),
            wake_ref: AtomicUsize::new(0),
        })
    }

    fn value_wakes(&self) -> usize {
        self.wake_value.load(Ordering::SeqCst)
    }

    fn ref_wakes(&self) -> usize {
        self.wake_ref.load(Ordering::SeqCst)
    }

    fn drop_calls(&self) -> usize {
        self.drops.load(Ordering::SeqCst)
    }
}

unsafe fn ta_clone(data: *const ()) -> RawWaker {
    let state = unsafe { Arc::from_raw(data as *const TaProbe) };
    std::mem::forget(Arc::clone(&state));
    RawWaker::new(Arc::into_raw(state) as *const (), &TA_VTABLE)
}

unsafe fn ta_wake(data: *const ()) {
    let state = unsafe { Arc::from_raw(data as *const TaProbe) };
    state.wake_value.fetch_add(1, Ordering::SeqCst);
}

unsafe fn ta_wake_by_ref(data: *const ()) {
    let state = unsafe { Arc::from_raw(data as *const TaProbe) };
    state.wake_ref.fetch_add(1, Ordering::SeqCst);
    std::mem::forget(state);
}

unsafe fn ta_drop(data: *const ()) {
    let state = unsafe { Arc::from_raw(data as *const TaProbe) };
    state.drops.fetch_add(1, Ordering::SeqCst);
}

static TA_VTABLE: RawWakerVTable = RawWakerVTable::new(ta_clone, ta_wake, ta_wake_by_ref, ta_drop);

fn ta_waker() -> (Waker, Arc<TaProbe>) {
    let state = TaProbe::new();
    let raw = RawWaker::new(Arc::into_raw(Arc::clone(&state)) as *const (), &TA_VTABLE);
    // SAFETY：TA_VTABLE 各回调满足 RawWaker 契约（clone 增引用计数，drop/wake 减引用计数）
    (unsafe { Waker::from_raw(raw) }, state)
}

/// 纯同步等待 OS worker 线程置位标志（不 `.await`、不触发 paused Tokio 自动快进虚拟时钟）。
fn wait_flag_sync(flag: &AtomicBool, what: &str) {
    let start = Instant::now();
    while !flag.load(Ordering::Acquire) {
        assert!(start.elapsed() < BOUND, "{what} not set within {BOUND:?}");
        std::thread::yield_now();
    }
}

fn expect_poll_ready<T>(p: Poll<T>, msg: &str) -> T {
    match p {
        Poll::Ready(v) => v,
        Poll::Pending => panic!("expected Poll::Ready: {msg}"),
    }
}

fn submit_gated(
    client: &AsyncBasinClient,
    cid: ClassId,
    release: Arc<AtomicBool>,
    started: Arc<AtomicBool>,
    val: u64,
) -> BasinTask<u64> {
    client
        .submit_async(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid,
                cancellable: true,
            },
            handle: (),
            job: move |_: CancelToken, _: ()| {
                started.store(true, Ordering::Release);
                for _ in 0..20_000 {
                    if release.load(Ordering::Acquire) {
                        return TaskExit::Completed(val);
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                TaskExit::Completed(u64::MAX)
            },
        })
        .expect("submit ok")
}

/// T-10：EventDriven 与 PollingFallback 下 `Some` deadline 到期均返回 `TimedOut`
/// 且触发协作 `request_cancel`。
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn pr_b_timeout_normal_some_deadline_event_and_polling() {
    for event_driven in [false, true] {
        let (client, cid) = setup(1);
        if event_driven {
            client.enable_event_driven(8).expect("enable ed");
        }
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
                for _ in 0..20_000 {
                    if tok.is_cancelled() {
                        return TaskExit::<u64>::Cancelled;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                TaskExit::Completed(u64::MAX)
            },
        };
        let task = client.submit_async(item).expect("submit ok");
        let (w, _p) = ta_waker();
        let mut cx = Context::from_waker(&w);
        let mut fut = Box::pin(task.with_timeout(Duration::from_millis(500)));
        assert!(
            fut.as_mut().poll(&mut cx).is_pending(),
            "timer 未到期不得完成"
        );

        wait_flag_sync(&started, "inner job started");
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        tokio::time::advance(Duration::from_millis(500)).await;
        let res = expect_poll_ready(fut.as_mut().poll(&mut cx), "deadline reached must resolve");
        let retained = match res {
            BasinAsyncResult::TimedOut { task } => task,
            other => panic!("event_driven={event_driven}: expected TimedOut, got {other:?}"),
        };
        bounded_poll_outcome(&retained, TaskOutcome::CancelledCooperative).await;
    }
}

/// T-11：`Duration::MAX`（`checked_add` 溢出 None）在 paused runtime `advance(3600s)`
/// 后仍不超时，任务完成后正常交付 `Completed`。
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn pr_b_timeout_duration_max_overflow_never_times_out() {
    for event_driven in [false, true] {
        let (client, cid) = setup(1);
        if event_driven {
            client.enable_event_driven(8).expect("enable ed");
        }
        let release = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicBool::new(false));
        let task = submit_gated(&client, cid, release.clone(), started, 42);
        let (w, _p) = ta_waker();
        let mut cx = Context::from_waker(&w);
        let mut fut = Box::pin(task.with_timeout(Duration::MAX));
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        tokio::time::advance(Duration::from_secs(3600)).await;
        assert!(
            fut.as_mut().poll(&mut cx).is_pending(),
            "None deadline 必须永不超时"
        );

        release.store(true, Ordering::Release);
        let start = Instant::now();
        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(BasinAsyncResult::Completed(v)) => {
                    assert_eq!(v, 42);
                    break;
                }
                Poll::Ready(other) => panic!("expected Completed(42), got {other:?}"),
                Poll::Pending => {
                    assert!(start.elapsed() < Duration::from_secs(5), "never completed");
                    tokio::task::yield_now().await;
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }
}

/// T-12：同一 poll 内 completion 与 timer 同时 ready ⇒ `biased` 保证 completion
/// 优先返回 `Completed`（多轮可重放）。
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn pr_b_timeout_simultaneous_completion_and_timer_biased() {
    for event_driven in [false, true] {
        let (client, cid) = setup(2);
        if event_driven {
            client.enable_event_driven(8).expect("enable ed");
        }
        for _ in 0..5 {
            let base_completed = client.metrics_snapshot().completed_total;
            let release = Arc::new(AtomicBool::new(false));
            let started = Arc::new(AtomicBool::new(false));
            let task = submit_gated(&client, cid, release.clone(), started.clone(), 7);
            let (w, _p) = ta_waker();
            let mut cx = Context::from_waker(&w);
            let mut fut = Box::pin(task.with_timeout(Duration::from_millis(50)));
            // 第 1 次 poll 注册 timer（与完成分支 backoff/waker）
            assert!(fut.as_mut().poll(&mut cx).is_pending());

            // 先确认闭包已开跑再放行，并等本轮终态计数落账（phase 已在 slot.mu 内先落账）
            bounded_until("job started before release", || {
                started.load(Ordering::Acquire)
            })
            .await;
            release.store(true, Ordering::Release);
            bounded_until("task completed before timer poll", || {
                client.metrics_snapshot().completed_total > base_completed
            })
            .await;
            // 把时钟推进越过 50ms 截止线：此刻 completion 与 timer 同时 ready
            tokio::time::advance(Duration::from_millis(50)).await;
            let out = fut.as_mut().poll(&mut cx);
            match out {
                Poll::Ready(BasinAsyncResult::Completed(7)) => {}
                other => panic!("biased completion must win simultaneous ready, got {other:?}"),
            }
        }
    }
}

/// T-13：外层 `tokio::select!` 另一分支立即完成 drop 掉 `with_timeout` ⇒ 注册的
/// waker 被摘除且 `request_cancel` 未被调用。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pr_b_timeout_outer_select_drop_cleans_waker_without_cancel() {
    let (client, cid) = setup(1);
    client.enable_event_driven(8).expect("enable ed");
    let release = Arc::new(AtomicBool::new(false));
    let started = Arc::new(AtomicBool::new(false));
    let job_release = release.clone();
    let job_started = started.clone();
    let saw_cancel = Arc::new(AtomicBool::new(false));
    let job_saw_cancel = saw_cancel.clone();

    let task = client
        .submit_async(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid,
                cancellable: true,
            },
            handle: (),
            job: move |tok: CancelToken, _: ()| {
                job_started.store(true, Ordering::Release);
                while !job_release.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                let cancelled = tok.is_cancelled();
                job_saw_cancel.store(cancelled, Ordering::Release);
                TaskExit::Completed(if cancelled { 0u64 } else { 1u64 })
            },
        })
        .expect("submit ok");

    let (w, probe) = ta_waker();
    {
        let mut cx = Context::from_waker(&w);
        let mut outer = Box::pin(async move {
            tokio::select! {
                biased;
                _ = task.with_timeout(Duration::from_secs(60)) => 1u32,
                _ = ready(()) => 2u32,
            }
        });
        // 外层 select! 的 biased 先 poll with_timeout 注册 waker，再由 ready 分支完成
        assert_eq!(outer.as_mut().poll(&mut cx), Poll::Ready(2u32));
        drop(outer); // 确保所有局部 future 已同步析构
    }

    // reg 字段 Drop 已同步把槽位内注册的 waker 摘除并锁外 drop
    let drops_after_drop = probe.drop_calls();
    assert!(drops_after_drop >= 1, "waker 注册应在 drop 时立即释放");
    bounded_until("job started before release", || {
        started.load(Ordering::Acquire)
    })
    .await;
    release.store(true, Ordering::Release);
    bounded_until("job finished", || {
        client.metrics_snapshot().completed_total >= 1
    })
    .await;
    // 给 worker 锁外 wake_registered 留足执行时间；若 waker 未摘除必回调 +1
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(
        probe.value_wakes(),
        0,
        "waker 已摘除，终态侧 wake_registered 不得再唤醒它"
    );
    assert!(
        !saw_cancel.load(Ordering::Acquire),
        "外层 drop 不得 request_cancel"
    );
    assert_eq!(client.metrics_snapshot().cancelled_coop_total, 0);
    assert!(!saw_cancel.load(Ordering::Acquire));
}

/// T-14：退避用 `Sleep::reset` 挂起不 `wake_by_ref` 自旋；`TimedOut` 返回的
/// `task.into_inner()` 仍能 `wait` 取到 `R`。
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn pr_b_polling_fallback_never_busy_spins_and_preserves_handle() {
    let (client, cid) = setup(1);
    let release = Arc::new(AtomicBool::new(false));
    let started = Arc::new(AtomicBool::new(false));
    let task = submit_gated(&client, cid, release.clone(), started.clone(), 777);

    let (w, probe) = ta_waker();
    let mut cx = Context::from_waker(&w);
    let mut fut = Box::pin(task.with_timeout(Duration::from_millis(100)));

    // FAST_POLLS = 3 次快查各调用一次 wake_by_ref
    for i in 0..3 {
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        assert_eq!(probe.ref_wakes(), i + 1, "fast poll {i} wake_by_ref 次数");
    }
    // 第 4 次进入退避：注册 Sleep，不 wake_by_ref
    assert!(fut.as_mut().poll(&mut cx).is_pending());
    assert_eq!(probe.ref_wakes(), 3);
    // 先确认闭包已被 worker 认领开跑（否则超时 request_cancel 落在认领前会按契约落
    // CancelledBeforeStart），之后才推进虚拟时钟触发超时
    wait_flag_sync(&started, "inner job started before timeout");
    assert!(fut.as_mut().poll(&mut cx).is_pending());
    assert_eq!(
        probe.ref_wakes(),
        3,
        "等待开跑后的补 poll 不得触发额外 wake_by_ref"
    );
    // 同一虚拟时刻连续重 poll 20 次（不 advance 时钟）：退避分支不得自旋 wake_by_ref
    for _ in 0..20 {
        assert!(fut.as_mut().poll(&mut cx).is_pending());
    }
    assert_eq!(
        probe.ref_wakes(),
        3,
        "退避 Sleep 挂起期间不得靠 wake_by_ref 自旋重入"
    );

    tokio::time::advance(Duration::from_millis(100)).await;
    let out = expect_poll_ready(fut.as_mut().poll(&mut cx), "timeout timer expired");
    let retained = match out {
        BasinAsyncResult::TimedOut { task } => task,
        other => panic!("expected TimedOut, got {other:?}"),
    };
    // 超时路径不消费 R、不破坏句柄：释放闭包后同步 wait() 仍能取到 R
    release.store(true, Ordering::Release);
    let handle = retained.into_inner();
    assert!(matches!(handle.wait(), WaitOutcome::Completed(777)));
}

/// T-15：用同步 gate 控制两种交错线性化点：① timeout 先移除 ⇒ `wake_calls` 增 0；
/// ② 终态先 `take` ⇒ 已提交的 1 次 `wake` 被允许，且 `try_extract` 结果决定返回 `Completed`。
#[tokio::test(flavor = "current_thread", start_paused = true)]
async fn pr_b_timeout_vs_terminal_linearization_two_controlled_interleavings() {
    // 交错 ①：timeout 清理先移除 waker
    {
        let (client, cid) = setup(1);
        client.enable_event_driven(8).expect("enable ed");
        let release = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicBool::new(false));
        let task = submit_gated(&client, cid, release.clone(), started.clone(), 42);
        let (w, probe) = ta_waker();
        let mut cx = Context::from_waker(&w);
        let mut fut = Box::pin(task.with_timeout(Duration::from_millis(50)));
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        wait_flag_sync(&started, "job 1 started");
        tokio::time::advance(Duration::from_millis(50)).await;
        let res = expect_poll_ready(fut.as_mut().poll(&mut cx), "timeout branch ready");
        let task = match res {
            BasinAsyncResult::TimedOut { task } => task,
            other => panic!("interleaving 1 expected TimedOut, got {other:?}"),
        };
        // timeout 清理已同步摘除 waker；以 timeout 返回时刻为基线（扣除 advance 时
        // timer wheel 自身的唤醒回调），放行任务终态后两路 wake_calls 增量均须为 0
        let base_value_wakes = probe.value_wakes();
        let base_ref_wakes = probe.ref_wakes();
        release.store(true, Ordering::Release);
        bounded_poll_outcome(&task, TaskOutcome::Completed).await;
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            probe.value_wakes(),
            base_value_wakes,
            "timeout 先移除 ⇒ 终态 wake_registered 的 wake_calls 增 0"
        );
        assert_eq!(
            probe.ref_wakes(),
            base_ref_wakes,
            "timeout 清理后不得再产生 wake_by_ref"
        );
        drop(task);
    }

    // 交错 ②（M-2 补强）：终态线程已锁内 take 走 waker，锁外 wake 回调被 Condvar 闸门
    // 卡住未返回；随后 timeout/等待 future 完成清理并返回，最后放行 wake 回调执行完毕。
    {
        let (client, cid) = setup(1);
        client.enable_event_driven(8).expect("enable ed");
        let release = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicBool::new(false));
        let task = submit_gated(&client, cid, release.clone(), started.clone(), 42);
        let (w, probe, entered_rx) = blocking_wake_waker();
        let mut cx = Context::from_waker(&w);
        let mut fut = Box::pin(task.with_timeout(Duration::from_millis(50)));
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        wait_flag_sync(&started, "job 2 started");

        release.store(true, Ordering::Release);
        // 返回时：终态已写入，wake_registered 已在锁内 take 走 waker（账面 waker 为 None），
        // 且 committed wake 回调正在锁外被闸门卡住未返回
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("committed wake callback entered");
        assert_eq!(probe.wake_calls.load(Ordering::SeqCst), 1);
        assert_eq!(probe.first_wake_done.load(Ordering::SeqCst), 0);

        // 不放开 wake 闸门：推进 timer 后驱动 with_timeout，必须同步完成并交付 Completed
        tokio::time::advance(Duration::from_millis(50)).await;
        let out = fut.as_mut().poll(&mut cx);
        assert!(
            matches!(out, Poll::Ready(BasinAsyncResult::Completed(42))),
            "已落终态由 try_extract 结果决定交付 Completed，got {out:?}"
        );
        assert_eq!(
            probe.first_wake_done.load(Ordering::SeqCst),
            0,
            "committed wake 回调实际晚于 with_timeout future 返回"
        );
        drop(fut); // 完成后再次析构 future/task：reg 已清，不二次摘除或释放 waker

        // 放行 wake 回调执行完毕：正常返回且全部 waker Arc 强引用恰好释放（仅剩测试持有）
        {
            let mut g = probe.gate_mu.lock().unwrap_or_else(PoisonError::into_inner);
            *g = true;
            probe.gate_cv.notify_all();
        }
        drop(w);
        let start = Instant::now();
        while probe.first_wake_done.load(Ordering::SeqCst) != 1 || Arc::strong_count(&probe) != 1 {
            assert!(
                start.elapsed() < BOUND,
                "committed wake never settled cleanly"
            );
            std::thread::yield_now();
        }
    }
}

/// 阻塞型 by-value wake 探针：第 1 次 `wake` 回调先通知主线程再卡在 Condvar 闸门上
/// （带 5s 超时兜底防 CI 死锁，且超时不在用户回调内 panic）；后续 wake（如 timer wheel）
/// 不阻塞直接返回；`wake_by_ref` 不阻塞也不改引用计数。
struct BlockingWakeProbe {
    entered_tx: mpsc::Sender<()>,
    wake_calls: AtomicUsize,
    first_wake_done: AtomicUsize,
    gate_mu: Mutex<bool>,
    gate_cv: std::sync::Condvar,
}

unsafe fn bwp_clone(data: *const ()) -> RawWaker {
    let state = unsafe { Arc::from_raw(data as *const BlockingWakeProbe) };
    std::mem::forget(Arc::clone(&state));
    RawWaker::new(Arc::into_raw(state) as *const (), &BWP_VTABLE)
}

unsafe fn bwp_wake(data: *const ()) {
    let state = unsafe { Arc::from_raw(data as *const BlockingWakeProbe) };
    if state.wake_calls.fetch_add(1, Ordering::SeqCst) == 0 {
        let _ = state.entered_tx.send(());
        let mut released = state.gate_mu.lock().unwrap_or_else(PoisonError::into_inner);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !*released {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (g, _) = state
                .gate_cv
                .wait_timeout(released, deadline - now)
                .unwrap_or_else(PoisonError::into_inner);
            released = g;
        }
        drop(released);
        state.first_wake_done.fetch_add(1, Ordering::SeqCst);
    }
}

unsafe fn bwp_wake_by_ref(data: *const ()) {
    let state = unsafe { Arc::from_raw(data as *const BlockingWakeProbe) };
    std::mem::forget(state);
}

unsafe fn bwp_drop(data: *const ()) {
    let _state = unsafe { Arc::from_raw(data as *const BlockingWakeProbe) };
}

static BWP_VTABLE: RawWakerVTable =
    RawWakerVTable::new(bwp_clone, bwp_wake, bwp_wake_by_ref, bwp_drop);

fn blocking_wake_waker() -> (Waker, Arc<BlockingWakeProbe>, mpsc::Receiver<()>) {
    let (tx, rx) = mpsc::channel();
    let state = Arc::new(BlockingWakeProbe {
        entered_tx: tx,
        wake_calls: AtomicUsize::new(0),
        first_wake_done: AtomicUsize::new(0),
        gate_mu: Mutex::new(false),
        gate_cv: std::sync::Condvar::new(),
    });
    let raw = RawWaker::new(Arc::into_raw(Arc::clone(&state)) as *const (), &BWP_VTABLE);
    // SAFETY：BWP_VTABLE 满足 RawWaker 引用计数契约（clone +1，drop/wake 各 -1，wake_by_ref 不变）
    (unsafe { Waker::from_raw(raw) }, state, rx)
}

/// T-16：EventDriven 完成（含 Completed / Cooperative / BeforeStart / Panicked 各
/// 终态）经 `try_extract` 映射立即 `Ready`，结果正确不丢。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pr_b_event_driven_wake_latency_and_completion_results() {
    // Completed + 直接 Future::poll Ready
    {
        let (client, cid) = setup(2);
        client.enable_event_driven(16).expect("enable ed");
        let mut task = client
            .submit_async(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: true,
                },
                handle: (),
                job: |_: CancelToken, _: ()| TaskExit::Completed(123u64),
            })
            .expect("submit");
        bounded_until("completed outcome visible", || {
            task.outcome() == Some(TaskOutcome::Completed)
        })
        .await;
        let (w, _p) = ta_waker();
        let mut cx = Context::from_waker(&w);
        assert!(matches!(
            Pin::new(&mut task).poll(&mut cx),
            Poll::Ready(BasinAsyncResult::Completed(123))
        ));
    }

    // Cooperative cancel
    {
        let (client, cid) = setup(1);
        client.enable_event_driven(16).expect("enable ed");
        let started = Arc::new(AtomicBool::new(false));
        let s2 = started.clone();
        let task = client
            .submit_async(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: true,
                },
                handle: (),
                job: move |tok: CancelToken, _: ()| {
                    s2.store(true, Ordering::Release);
                    for _ in 0..20_000 {
                        if tok.is_cancelled() {
                            return TaskExit::<u64>::Cancelled;
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    TaskExit::Completed(0)
                },
            })
            .expect("submit");
        bounded_until("coop job started", || started.load(Ordering::Acquire)).await;
        assert!(task.request_cancel());
        let res = tokio::time::timeout(BOUND, task.with_timeout(BOUND))
            .await
            .expect("bounded");
        assert!(matches!(
            res,
            BasinAsyncResult::Inner(TaskOutcome::CancelledCooperative)
        ));
    }

    // CancelledBeforeStart（单 worker 被 holder 占住 + close_cancel）
    {
        let (client, cid) = setup(1);
        client.enable_event_driven(16).expect("enable ed");
        let release = Arc::new(AtomicBool::new(false));
        let started = Arc::new(AtomicBool::new(false));
        let r2 = release.clone();
        let s2 = started.clone();
        let holder = client
            .submit_async(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: false,
                },
                handle: (),
                job: move |_: CancelToken, _: ()| {
                    s2.store(true, Ordering::Release);
                    while !r2.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    TaskExit::Completed(1u64)
                },
            })
            .expect("holder");
        bounded_until("holder started", || started.load(Ordering::Acquire)).await;
        let victim = client
            .submit_async(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: true,
                },
                handle: (),
                job: |_: CancelToken, _: ()| TaskExit::Completed(2u64),
            })
            .expect("victim");
        bounded_until("victim queued", || {
            client.metrics_snapshot().pending_total == 1
        })
        .await;
        assert!(client.close_cancel());
        let res = tokio::time::timeout(BOUND, victim.with_timeout(BOUND))
            .await
            .expect("victim bounded");
        assert!(matches!(
            res,
            BasinAsyncResult::Inner(TaskOutcome::CancelledBeforeStart)
        ));
        release.store(true, Ordering::Release);
        let _ = tokio::time::timeout(BOUND, holder.join_async()).await;
    }

    // Panicked
    {
        let (client, cid) = setup(1);
        client.enable_event_driven(16).expect("enable ed");
        let res = tokio::time::timeout(
            BOUND,
            client.run_async(
                SubmitItem {
                    options: SubmitOptions {
                        weight_tier: 0,
                        class_id: cid,
                        cancellable: true,
                    },
                    handle: (),
                    job: |_: CancelToken, _: ()| -> TaskExit<u64> { panic!("ed boom") },
                },
                Some(BOUND),
            ),
        )
        .await
        .expect("panicked bounded")
        .expect("submit ok");
        assert!(matches!(
            res,
            BasinAsyncResult::Inner(TaskOutcome::Panicked)
        ));
    }
}

/// T-21：多 clone 并发 `enable_event_driven`：同 cap 幂等全 Ok；异 cap 恰一方先赢
/// 其余 `CapConflict` 且原 `mode`/`budget` 不变；`cap=0` 报 `ZeroBudgetCap`。
#[test]
fn pr_b_client_clone_shares_single_budget_and_cap_conflict_atomic() {
    // Default 模式与错误 Display / Error trait
    assert_eq!(CompletionMode::default(), CompletionMode::PollingFallback);
    for e in [
        BridgeConfigError::ZeroBudgetCap,
        BridgeConfigError::CapConflict {
            existing: 4,
            requested: 8,
        },
    ] {
        let err: &dyn std::error::Error = &e;
        assert!(!err.to_string().is_empty());
    }

    let (client, cid) = setup(2);
    assert_eq!(
        client.enable_event_driven(0),
        Err(BridgeConfigError::ZeroBudgetCap)
    );

    // I-1 真关联构造器：cap=0 报 ZeroBudgetCap；新 client 独立预算账本且不影响原 client
    let build_exec = || {
        Executor::builder(2, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::DropOnReturn)
            .worker_count(2)
            .build()
            .expect("exec builds")
    };
    assert_eq!(
        AsyncBasinClient::with_event_driven(build_exec(), 0).expect_err("cap=0"),
        BridgeConfigError::ZeroBudgetCap
    );
    let ed_client = AsyncBasinClient::with_event_driven(build_exec(), 64).expect("cap 64 valid");
    assert!(ed_client.enable_event_driven(64).is_ok());
    assert!(matches!(
        ed_client.enable_event_driven(16),
        Err(BridgeConfigError::CapConflict {
            existing: 64,
            requested: 16
        })
    ));

    // 原 client 未被关联构造器或独立预算账本改动：后续 submit 仍是默认 PollingFallback
    let rel_d = Arc::new(AtomicBool::new(false));
    let st_d = Arc::new(AtomicBool::new(false));
    let mut default_task = submit_gated(&client, cid, rel_d.clone(), st_d, 88);
    {
        let (w, p) = ta_waker();
        let mut cx = Context::from_waker(&w);
        assert!(Pin::new(&mut default_task).poll(&mut cx).is_pending());
        assert_eq!(
            p.ref_wakes(),
            1,
            "原 client 后续 submit 仍按 PollingFallback 快照执行"
        );
    }
    rel_d.store(true, Ordering::Release);
    assert!(matches!(
        default_task.into_inner().wait(),
        WaitOutcome::Completed(88)
    ));

    // 同 cap 并发幂等
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let c = client.clone();
            let b = barrier.clone();
            std::thread::spawn(move || {
                b.wait();
                c.enable_event_driven(16)
            })
        })
        .collect();
    for h in handles {
        assert!(h.join().expect("thread ok").is_ok(), "同 cap 并发全 Ok");
    }
    // 冲突不改原配置
    assert_eq!(
        client.enable_event_driven(32),
        Err(BridgeConfigError::CapConflict {
            existing: 16,
            requested: 32,
        })
    );
    assert_eq!(
        client.enable_event_driven(0),
        Err(BridgeConfigError::ZeroBudgetCap)
    );
    // 切轮询后同 cap 幂等恢复 EventDriven，随后仍 CapConflict 证明 budget 未销毁
    client.set_polling_fallback();
    assert!(client.enable_event_driven(16).is_ok());
    assert!(matches!(
        client.enable_event_driven(31),
        Err(BridgeConfigError::CapConflict {
            existing: 16,
            requested: 31
        })
    ));
    // ed_client 与 client 账本独立：client 现为 cap=16，ed_client 仍为 cap=64
    assert!(matches!(
        ed_client.enable_event_driven(16),
        Err(BridgeConfigError::CapConflict {
            existing: 64,
            requested: 16
        })
    ));
    assert!(ed_client.enable_event_driven(64).is_ok());

    // 异 cap 多线程 Barrier 起跑：恰一个 cap 先赢
    let (client2, _cid2) = setup(2);
    let barrier2 = Arc::new(Barrier::new(8));
    let caps = [101usize, 102, 103, 104, 101, 102, 103, 104];
    let handles2: Vec<_> = caps
        .into_iter()
        .map(|cap| {
            let c = client2.clone();
            let b = barrier2.clone();
            std::thread::spawn(move || {
                b.wait();
                let r = c.enable_event_driven(cap);
                (cap, r)
            })
        })
        .collect();
    let results: Vec<(usize, Result<(), BridgeConfigError>)> = handles2
        .into_iter()
        .map(|h| h.join().expect("thread ok"))
        .collect();
    let ok_caps: HashSet<usize> = results
        .iter()
        .filter_map(|(cap, r)| r.is_ok().then_some(*cap))
        .collect();
    assert_eq!(ok_caps.len(), 1, "恰一方 cap 先赢: {results:?}");
    let winner = *ok_caps.iter().next().expect("one winner");
    for (req, r) in &results {
        if *req == winner {
            assert!(r.is_ok());
        } else {
            assert_eq!(
                r.as_ref().unwrap_err(),
                &BridgeConfigError::CapConflict {
                    existing: winner,
                    requested: *req,
                }
            );
        }
    }
    // 原 budget/mode 保持：赢家 cap 仍 Ok，其它 cap 仍报同一 existing
    assert!(client2.enable_event_driven(winner).is_ok());
    assert!(matches!(
        client2.enable_event_driven(999),
        Err(BridgeConfigError::CapConflict {
            existing,
            requested: 999
        }) if existing == winner
    ));
}

/// T-22：模式切换在 submit 快照线性化：切换前提交任务按原快照模式执行与清理，
/// 切换后按新模式；切换不影响已注册 waker 清理与预算归还。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pr_b_mode_switch_linearizes_at_submit_snapshot() {
    let (client, cid) = setup(4);

    // 默认轮询快照：首次手动 poll 走 wake_by_ref 快查（ref_wakes +1）
    let rel_a = Arc::new(AtomicBool::new(false));
    let st_a = Arc::new(AtomicBool::new(false));
    let mut task_a = submit_gated(&client, cid, rel_a.clone(), st_a, 1);

    // 切到 EventDriven 后提交：首次手动 poll 直接注册事件 waker（不 wake_by_ref）
    client.enable_event_driven(8).expect("enable ed");
    let rel_b = Arc::new(AtomicBool::new(false));
    let st_b = Arc::new(AtomicBool::new(false));
    let mut task_b = submit_gated(&client, cid, rel_b.clone(), st_b, 2);

    // 再切回 PollingFallback 后提交：又是轮询快照
    client.set_polling_fallback();
    let rel_c = Arc::new(AtomicBool::new(false));
    let st_c = Arc::new(AtomicBool::new(false));
    let mut task_c = submit_gated(&client, cid, rel_c.clone(), st_c, 3);

    let (wa, pa) = ta_waker();
    let (wb, pb) = ta_waker();
    let (wc, pc) = ta_waker();
    let mut cxa = Context::from_waker(&wa);
    let mut cxb = Context::from_waker(&wb);
    let mut cxc = Context::from_waker(&wc);
    assert!(Pin::new(&mut task_a).poll(&mut cxa).is_pending());
    assert!(Pin::new(&mut task_b).poll(&mut cxb).is_pending());
    assert!(Pin::new(&mut task_c).poll(&mut cxc).is_pending());
    assert_eq!(
        pa.ref_wakes(),
        1,
        "task_a 固定沿用 submit 时 PollingFallback 快照"
    );
    assert_eq!(
        pb.ref_wakes(),
        0,
        "task_b 固定沿用 submit 时 EventDriven 快照"
    );
    assert_eq!(
        pc.ref_wakes(),
        1,
        "task_c 固定沿用 submit 时 PollingFallback 快照"
    );

    // 任务在途时再切模式：task_b 仍按 EventDriven 复用注册（不进入轮询快查）
    client.set_polling_fallback();
    client.enable_event_driven(8).expect("re-enable ed");
    assert!(Pin::new(&mut task_b).poll(&mut cxb).is_pending());
    assert_eq!(pb.ref_wakes(), 0, "在途 task_b 不受模式切换影响");

    // 并发 submit 与模式切换混合压测：全部任务正常完成且结果一一对应
    let stop = Arc::new(AtomicBool::new(false));
    let sw = client.clone();
    let stop_flag = stop.clone();
    let switcher = std::thread::spawn(move || {
        while !stop_flag.load(Ordering::Acquire) {
            let _ = sw.enable_event_driven(8);
            sw.set_polling_fallback();
        }
    });
    for i in 0..20u64 {
        let item = SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid,
                cancellable: true,
            },
            handle: (),
            job: move |_: CancelToken, _: ()| TaskExit::Completed(100 + i),
        };
        let res = tokio::time::timeout(BOUND, client.run_async(item, None))
            .await
            .expect("concurrent run bounded")
            .expect("submit ok");
        assert!(matches!(res, BasinAsyncResult::Completed(v) if v == 100 + i));
    }
    stop.store(true, Ordering::Release);
    switcher.join().expect("switcher joined");

    rel_a.store(true, Ordering::Release);
    rel_b.store(true, Ordering::Release);
    rel_c.store(true, Ordering::Release);
    for (task, expected) in [(task_a, 1u64), (task_b, 2u64), (task_c, 3u64)] {
        let h = task.into_inner();
        assert!(matches!(h.wait(), WaitOutcome::Completed(v) if v == expected));
    }
}

/// T-23：名额归属随槽位强引用存活而非任务完成释放：任务完成只释放 waker；
/// 槽位强引用 drop 前名额持续占用、超 cap 任务降级轮询且执行不受阻；drop 完槽位
/// 强引用后名额归还，新任务恢复事件驱动唤醒。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pr_b_budget_cap_counts_live_blocks_until_slot_drop_not_task_done() {
    let (client, cid) = setup(4);
    client.enable_event_driven(1).expect("enable cap=1");

    // task1 完成但保留 `BasinTask`（内含 TaskHandle → Arc<TaskSlot>）
    let rel1 = Arc::new(AtomicBool::new(false));
    let st1 = Arc::new(AtomicBool::new(false));
    let mut task1 = submit_gated(&client, cid, rel1.clone(), st1, 10);
    let (w1, _p1) = ta_waker();
    let mut cx1 = Context::from_waker(&w1);
    assert!(Pin::new(&mut task1).poll(&mut cx1).is_pending());
    rel1.store(true, Ordering::Release);
    // task1 完成并交付（若 poll 的 try_extract 先于 wake_registered 跑到，reg Drop
    // 摘除未触发的 waker 属正常省唤醒优化，故不硬断 wake_value 计数）
    let start = Instant::now();
    loop {
        match Pin::new(&mut task1).poll(&mut cx1) {
            Poll::Ready(BasinAsyncResult::Completed(10)) => break,
            Poll::Ready(other) => panic!("task1 unexpected {other:?}"),
            Poll::Pending => {
                assert!(start.elapsed() < BOUND, "task1 never ready");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
    }

    // task1 已完成但槽位仍被 task1 持有 ⇒ 名额仍满：task2 无法占名额走轮询且照常完成
    let rel2 = Arc::new(AtomicBool::new(false));
    let st2 = Arc::new(AtomicBool::new(false));
    let mut task2 = submit_gated(&client, cid, rel2.clone(), st2, 20);
    let (w2, p2) = ta_waker();
    let mut cx2 = Context::from_waker(&w2);
    assert!(Pin::new(&mut task2).poll(&mut cx2).is_pending());
    assert_eq!(
        p2.ref_wakes(),
        1,
        "task2 名额满降级轮询，走 wake_by_ref 快查"
    );
    assert_eq!(p2.value_wakes(), 0, "task2 不得注册槽位 waker");
    rel2.store(true, Ordering::Release);
    bounded_poll_outcome(&task2, TaskOutcome::Completed).await;
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(
        p2.value_wakes(),
        0,
        "task2 槽位未分配通知块，完成时不得触发事件唤醒"
    );

    // 再验 task1 完成后名额依旧占用：再提交 task3 同样降级
    let rel3 = Arc::new(AtomicBool::new(false));
    let st3 = Arc::new(AtomicBool::new(false));
    let mut task3 = submit_gated(&client, cid, rel3.clone(), st3, 30);
    let (w3, p3) = ta_waker();
    let mut cx3 = Context::from_waker(&w3);
    assert!(Pin::new(&mut task3).poll(&mut cx3).is_pending());
    assert_eq!(p3.ref_wakes(), 1, "task1 槽位未释放前名额仍占用");
    rel3.store(true, Ordering::Release);
    bounded_poll_outcome(&task3, TaskOutcome::Completed).await;

    // 全部放开并 drop 用户侧槽位强引用 ⇒ 等 worker 内部 inflight 引用也释放后名额归零
    drop(task1);
    drop(task2);
    drop(task3);
    bounded_until("all task slots dropped (live_bytes_used == 0)", || {
        client.metrics_snapshot().live_bytes_used == 0
    })
    .await;

    // 名额已归还：新任务 task4 首次 poll 走事件驱动注册（ref_wakes 增量 == 0）。
    // w4/cx4 声明在 loop 外避免自引用移动；容忍 TaskSlot::drop 退账到 OnceLock
    // 字段析构间的极短窗口，未占上块则放行丢弃重试。
    let (w4, p4) = ta_waker();
    let mut cx4 = Context::from_waker(&w4);
    let start = Instant::now();
    let (rel4, mut task4) = loop {
        let ref_before = p4.ref_wakes();
        let rel = Arc::new(AtomicBool::new(false));
        let st = Arc::new(AtomicBool::new(false));
        let mut t = submit_gated(&client, cid, rel.clone(), st, 40);
        assert!(Pin::new(&mut t).poll(&mut cx4).is_pending());
        if p4.ref_wakes() == ref_before {
            break (rel, t);
        }
        rel.store(true, Ordering::Release);
        drop(t);
        assert!(start.elapsed() < BOUND, "budget never returned to pool");
        tokio::time::sleep(Duration::from_millis(2)).await;
    };
    rel4.store(true, Ordering::Release);
    let start = Instant::now();
    loop {
        match Pin::new(&mut task4).poll(&mut cx4) {
            Poll::Ready(BasinAsyncResult::Completed(40)) => break,
            Poll::Ready(other) => panic!("task4 unexpected {other:?}"),
            Poll::Pending => {
                assert!(start.elapsed() < BOUND, "task4 never ready");
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
    }
}

/// T-25：future `Ready` 后再次手动 poll 返回 `Poll::Pending` 不 panic；`TimedOut`
/// 路径 `finished` 保持 false（返回的 `task` 之后仍能被驱动交付真实 `R`）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pr_b_after_completion_poll_returns_pending_no_panic() {
    for event_driven in [false, true] {
        let (client, cid) = setup(2);
        if event_driven {
            client.enable_event_driven(8).expect("enable ed");
        }

        // 终态交付后重复手动 poll 恒 Pending
        let mut task = client
            .submit_async(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: true,
                },
                handle: (),
                job: |_: CancelToken, _: ()| TaskExit::Completed(5u64),
            })
            .expect("submit");
        bounded_until("ready outcome", || task.outcome().is_some()).await;
        let (w, _p) = ta_waker();
        let mut cx = Context::from_waker(&w);
        assert!(matches!(
            Pin::new(&mut task).poll(&mut cx),
            Poll::Ready(BasinAsyncResult::Completed(5))
        ));
        for _ in 0..3 {
            assert!(
                Pin::new(&mut task).poll(&mut cx).is_pending(),
                "Ready 后再次 poll 必须返回 Pending 不 panic"
            );
        }
        drop(task);

        // TimedOut 返回的 task.finished 为 false：放行后手动 poll 仍能拿到 R
        let rel = Arc::new(AtomicBool::new(false));
        let st = Arc::new(AtomicBool::new(false));
        let gated = submit_gated(&client, cid, rel.clone(), st.clone(), 55);
        let res = tokio::time::timeout(BOUND, gated.with_timeout(Duration::from_millis(40)))
            .await
            .expect("with_timeout bounded");
        let mut retained = match res {
            BasinAsyncResult::TimedOut { task } => task,
            other => panic!("expected TimedOut, got {other:?}"),
        };
        rel.store(true, Ordering::Release);
        bounded_until("late outcome landed", || retained.outcome().is_some()).await;
        match Pin::new(&mut retained).poll(&mut cx) {
            Poll::Ready(BasinAsyncResult::Completed(55)) => {}
            other => {
                panic!("TimedOut 返回 task 的 finished 必须为 false（可再驱动取 R），got {other:?}")
            }
        }
    }
}
