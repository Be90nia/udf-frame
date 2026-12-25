#![cfg(all(feature = "class-basin", feature = "tokio", feature = "pool"))]
//! 跨五层联合端到端验收（外层 async 收派 × 任务/线程调度 × 池句柄 × 分层字节预算）：
//!
//! 1. 全链路组合跑通：共享分层预算 + 双类别池 + 类盆执行器 + async 桥接并发 64
//!    任务（覆盖全部 4 tag × 3 重量档），断言结果唯一正确、句柄/任务守恒、池
//!    借出全归还、构造有界（无降级直构）、预算 idle 认领精确、池析构后清零。
//! 2. 内存保底隔离在五层链路中生效：A 类灌满自身保底 + 全部弹性后，B 类归还
//!    仍拿回自身保底（`reserved_held` 读数佐证）；全部池析构后三账本清零。
//! 3. 外层超时 + 内层协作取消跨层映射：`with_timeout` 到期 → `TimedOut`，任务
//!    随后进入协作取消终态（闭包检查 `CancelToken`）。
//! 4. 优雅关闭（Drain）与强杀关闭（Cancel）都不丢终态：`JoinReport` 各计数
//!    加和等于接受总数；队列中 cancellable 任务收 `CancelledBeforeStart`；
//!    全程有界等待，绝不挂死。
//!
//! 所有可能挂死的等待一律有界（`BOUND` / 有界轮询）；指标断言一律有界轮询
//! （终态可见先于计数器递增，直接断言会引入时序 flake）。`Executor::join` 是
//! 同步面 API（join OS 线程），一律在自有线程执行、async 侧经有界 `try_recv`
//! 收报告，绝不阻塞 Tokio worker。

use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use skeleton_infra::fx::{FxScope, Spawned};
use skeleton_infra::objpool::ObjectPool;
use skeleton_infra::tiered_basin::async_bridge::{AsyncBasinClient, BasinAsyncResult, BasinTask};
use skeleton_infra::tiered_basin::{
    CancelToken, ClassId, ClosePoolPolicy, Executor, JoinReport, PooledHandle, StickyMode,
    SubmitItem, SubmitOptions, TaskExit, TaskOutcome,
};
use skeleton_infra::tiered_budget::{TierSpec, TieredByteBudget};

/// 单测内一切可能等待的硬上界；超界即 panic（判别力优先于静默等待）。
const BOUND: Duration = Duration::from_secs(5);
/// 任务缓冲驻留字节数（= 归还入池时的预算认领量）。
const BUF_BYTES: usize = 1024;

fn spec(reserve: usize) -> TierSpec {
    TierSpec {
        reserved_bytes: reserve,
        elastic_enabled: true,
    }
}

/// 重量钩子：按 `Vec` 真实驻留字节计量（`capacity()`）。
fn weight(v: &Vec<u8>) -> usize {
    v.capacity()
}

/// 任务体真实工作：缓冲写满图样并求和。
fn fill_and_sum(buf: &mut Vec<u8>, seed: u64) -> u64 {
    buf.clear();
    buf.resize(BUF_BYTES, (seed % 251) as u8);
    buf.iter().map(|&b| b as u64).sum()
}

/// 本仓 `tokio::spawn` 直调被 clippy 闸封死：并发外层等待任务一律走
/// `FxScope::spawn_tracked` 命名口（无界档，等价旧 spawn 的生命周期托管形态）。
fn spawn_on<T: Send + 'static>(
    scope: &FxScope,
    fut: impl Future<Output = T> + Send + 'static,
) -> Spawned<T> {
    scope.spawn_tracked(fut).expect("scope open")
}

/// 有界轮询直到谓词成立；超界 panic。
async fn bounded_until<F: Fn() -> bool>(what: &str, pred: F) {
    let deadline = std::time::Instant::now() + BOUND;
    while !pred() {
        assert!(
            std::time::Instant::now() < deadline,
            "{what} not reached within {BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// 有界轮询直到任务终态等于 `want`；提前落成其它终态立即 panic（保判别力）。
async fn bounded_poll_outcome<R: 'static>(task: &BasinTask<R>, want: TaskOutcome) {
    let deadline = std::time::Instant::now() + BOUND;
    loop {
        match task.outcome() {
            Some(o) if o == want => return,
            Some(o) => panic!("unexpected terminal outcome {o:?}, want {want:?}"),
            None => {}
        }
        assert!(
            std::time::Instant::now() < deadline,
            "outcome never reached {want:?} within {BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

/// 同步面 join 收口：`Executor::join` join OS 线程，绝不在 async 上下文调用——
/// 挪到自有线程，报告经 std mpsc 回传，async 侧有界 `try_recv`。
fn join_off_runtime(exec_arc: Arc<Executor>) -> std::sync::mpsc::Receiver<JoinReport> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let exec = Arc::try_unwrap(exec_arc).expect("sole executor owner");
        let _ = tx.send(exec.join());
    });
    rx
}

/// 有界等待 join 报告；超界 panic（join 挂死 = worker 未收敛，必须红）。
async fn bounded_join(rx: std::sync::mpsc::Receiver<JoinReport>, what: &str) -> JoinReport {
    let deadline = std::time::Instant::now() + BOUND;
    loop {
        if let Ok(report) = rx.try_recv() {
            return report;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{what}: join report never arrived within {BOUND:?}"
        );
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

// ── ① 五层全链路组合跑通：守恒 + 池回收 + 预算精确 ──────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn five_layer_full_pipeline_conserves_handles_results_and_budget() {
    // 第 5 层：共享分层预算（2 参与者保底 + 小弹性）。
    let budget = TieredByteBudget::new(16 * 1024, &[spec(6 * 1024), spec(6 * 1024)]);
    // 第 4/5 层：两类别缓冲池各绑一个 participant（tag 0/2 → A，tag 1/3 → B）。
    let pool_a = Arc::new(ObjectPool::with_tiered_byte_quota(
        16,
        8,
        Vec::<u8>::new,
        Arc::clone(&budget),
        0,
        weight,
    ));
    let pool_b = Arc::new(ObjectPool::with_shared_tiered_byte_quota(
        16,
        8,
        Vec::<u8>::new,
        Arc::clone(&budget),
        1,
        weight,
    ));
    // 第 2/3 层：4 tag × 3 档 × 4 OS worker，有界粘滞 + 公平兜底。
    let exec = skeleton_infra::tiered_basin::ExecutorBuilder::with_shape(4, 3)
        .sticky_mode(StickyMode::BoundedStickyImmersion {
            max_batch_q: 4,
            max_slice_t: Duration::from_millis(2),
        })
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(4)
        .build()
        .expect("executor builds");
    let cids: Vec<ClassId> = (0..4)
        .map(|slot| exec.class_id(slot).expect("slot < k"))
        .collect();
    let client = AsyncBasinClient::new(exec);
    let scope = FxScope::new();

    // 第 1 层：外层 async 并发收派 64 任务（8 波 × 8，在途池缓冲 ≤ 波长）。
    let mut unique = HashSet::new();
    let mut per_tag = [0u64; 4];
    let budget_async = Arc::clone(&budget);
    for wave in 0..8u64 {
        // 先全部借出再提交（波内零复用）：任务闭包结束后句柄才回池，若边借边
        // 提交，先完成任务的缓冲会被本波后提交任务的借出复用——池对象数是
        // 自适应的（pop_or_build 见 idle 即复用），波界 held 将随调度抖动而不定。
        let mut prepared: Vec<(u64, PooledHandle<Vec<u8>>)> = Vec::with_capacity(8);
        for j in 0..8u64 {
            let i = wave * 8 + j;
            let tag = (i % 4) as u32;
            let pool = if tag.is_multiple_of(2) {
                &pool_a
            } else {
                &pool_b
            };
            let owned = pool.acquire_owned(); // 第 4 层借出
            let handle = client.executor().wrap_owned(owned); // 绑定 close 策略
            prepared.push((i, handle));
        }
        let mut futs: Vec<Spawned<u64>> = Vec::with_capacity(8);
        for (i, handle) in prepared {
            let tag = (i % 4) as u32;
            let item = SubmitItem {
                options: SubmitOptions {
                    weight_tier: (i % 3) as u8,
                    class_id: cids[tag as usize],
                    cancellable: true,
                },
                handle,
                job: move |token: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
                    if token.is_cancelled() {
                        return TaskExit::Cancelled;
                    }
                    let sum = fill_and_sum(&mut buf, i);
                    TaskExit::Completed((i << 32) | sum)
                },
            };
            let c = client.clone();
            futs.push(spawn_on(&scope, async move {
                match c.run_async(item, Some(Duration::from_secs(5))).await {
                    Ok(BasinAsyncResult::Completed(v)) => v,
                    other => panic!("pipeline task must complete, got {other:?}"),
                }
            }));
        }
        for fut in futs {
            let v = fut.join().await.expect("tracked task ok");
            let i = v >> 32;
            assert_eq!(
                v & 0xffff_ffff,
                (i % 251) * BUF_BYTES as u64,
                "sum must match its own pattern"
            );
            assert!(unique.insert(v), "duplicate result {v}");
            per_tag[(i % 4) as usize] += 1;
        }
        // 波界 idle 驻留 = 8 缓冲 × 1024B，预算恒精确（不随波形漂移）。
        assert_eq!(budget_async.held(), 8 * BUF_BYTES, "wave {wave} idle claim");
    }
    drop(budget_async);
    assert_eq!(unique.len(), 64, "64 unique correct results");
    assert_eq!(per_tag, [16, 16, 16, 16], "all 4 tags evenly covered");
    scope.close();

    // 守恒：accepted == completed 精确相等，无取消/panic/意外退出/迟交付。
    bounded_until("completed_total == 64", || {
        client.metrics_snapshot().completed_total == 64
    })
    .await;
    let m = client.metrics_snapshot();
    assert_eq!(m.completed_total, 64);
    assert_eq!(m.cancelled_before_start_total, 0);
    assert_eq!(m.cancelled_coop_total, 0);
    assert_eq!(m.panicked_total, 0);
    assert_eq!(m.worker_exit_total, 0);
    assert_eq!(m.completed_after_timeout, 0);
    assert_eq!(
        m.result_unobserved, 0,
        "every result retrieved exactly once"
    );
    assert_eq!(m.pending_total, 0);
    assert_eq!(m.running_total, 0);

    // 池守恒：借出全归还、构造有界（4 件）、跨波复用（7×4）、零降级零溢出。
    for (name, pool) in [("A", &pool_a), ("B", &pool_b)] {
        let pm = pool.metrics();
        assert_eq!(pm.core.borrowed, 0, "pool {name}: all handles returned");
        assert_eq!(pm.constructed, 4, "pool {name}: bounded construction");
        assert_eq!(pm.reused, 28, "pool {name}: recycled across waves 1..8");
        assert_eq!(
            pm.degraded, 0,
            "pool {name}: no degraded direct construction"
        );
        assert_eq!(
            pm.core.dropped_overflow, 0,
            "pool {name}: no overflow drops"
        );
        assert_eq!(pm.core.idle, 4, "pool {name}: idle retained");
    }
    // 预算守恒：idle 驻留 = reserve 各 4096（保底内），弹性未动，全局 held 精确。
    assert_eq!(budget.reserved_held(0), 4 * BUF_BYTES);
    assert_eq!(budget.reserved_held(1), 4 * BUF_BYTES);
    assert_eq!(budget.elastic_held(), 0);
    assert_eq!(budget.held(), 8 * BUF_BYTES);

    // 同步面 join 收口（自有线程）+ 池析构回卷 → 三账本清零。
    let exec_arc = client.executor().clone();
    drop(client);
    let report = bounded_join(join_off_runtime(exec_arc), "pipeline").await;
    assert_eq!(report.workers_joined, 4);
    assert_eq!(report.completed_total, 64);
    assert_eq!(report.cancelled_before_start_total, 0);
    assert_eq!(report.cancelled_coop_total, 0);
    assert_eq!(report.panicked_total, 0);
    assert_eq!(report.worker_exit_total, 0);
    drop(pool_a);
    drop(pool_b);
    assert_eq!(budget.held(), 0, "pool drop rolls back all idle claims");
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.reserved_held(1), 0);
    assert_eq!(budget.elastic_held(), 0);
}

// ── ② 内存保底隔离在五层链路中生效 ──────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tiered_budget_floor_isolation_holds_through_five_layer_link() {
    // total=1200：A/B 各保底 400，弹性恰 400；缓冲件重 400B（保底恰容 1 件）。
    let budget = TieredByteBudget::new(1200, &[spec(400), spec(400)]);
    let pool_a = Arc::new(ObjectPool::with_tiered_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&budget),
        0,
        weight,
    ));
    let pool_b = Arc::new(ObjectPool::with_shared_tiered_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&budget),
        1,
        weight,
    ));
    let exec = skeleton_infra::tiered_basin::ExecutorBuilder::with_shape(2, 1)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(2)
        .build()
        .expect("executor builds");
    let cid_a = exec.class_id(0).expect("slot 0");
    let cid_b = exec.class_id(1).expect("slot 1");
    let client = AsyncBasinClient::new(exec);
    let scope = FxScope::new();

    // 阶段 A：A 侧 3 个任务先全部在途再归拢——各归还一件 400B，三件归还
    // （互不复用）依次落保底 → 占满弹性 → 拒收销毁（容量因 dropped_overflow），
    // 保底+弹性全被 A 占住。同款「先全借出再提交」：若边借边提交（或逐个
    // await），先归还的缓冲会被后续借出复用，灌不满弹性、拒收也观察不到。
    let mut prepared: Vec<PooledHandle<Vec<u8>>> = Vec::with_capacity(3);
    for _ in 0..3 {
        let owned = pool_a.acquire_owned();
        prepared.push(client.executor().wrap_owned(owned));
    }
    let mut a_futs = Vec::new();
    for (seed, handle) in prepared.into_iter().enumerate() {
        let item = SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid_a,
                cancellable: true,
            },
            handle,
            job: move |token: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
                if token.is_cancelled() {
                    return TaskExit::Cancelled;
                }
                buf.resize(400, (seed % 251) as u8);
                TaskExit::Completed(())
            },
        };
        let c = client.clone();
        a_futs.push(spawn_on(&scope, async move {
            match c.run_async(item, Some(Duration::from_secs(5))).await {
                Ok(BasinAsyncResult::Completed(v)) => v,
                other => panic!("A-side task must complete, got {other:?}"),
            }
        }));
    }
    for fut in a_futs {
        fut.join().await.expect("tracked task ok");
    }
    assert_eq!(budget.reserved_held(0), 400, "A floor fully claimed");
    assert_eq!(budget.elastic_held(), 400, "A grabbed all elastic");
    assert_eq!(budget.held(), 800);
    let pa = pool_a.metrics();
    assert_eq!(pa.core.idle, 2, "two accepted buffers stay idle");
    assert_eq!(
        pa.core.dropped_overflow, 1,
        "third return rejected by budget"
    );
    assert_eq!(pa.core.borrowed, 0);

    // 阶段 B：B 侧任务归还 200B —— A 灌满保底+弹性后 B 仍拿回自身保底。
    {
        let owned = pool_b.acquire_owned();
        let handle = client.executor().wrap_owned(owned);
        let item = SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid_b,
                cancellable: true,
            },
            handle,
            job: |token: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
                if token.is_cancelled() {
                    return TaskExit::Cancelled;
                }
                buf.resize(200, 9);
                TaskExit::Completed(())
            },
        };
        match client
            .run_async(item, Some(Duration::from_secs(5)))
            .await
            .expect("executor open")
        {
            BasinAsyncResult::Completed(()) => {}
            other => panic!("B-side task must complete, got {other:?}"),
        }
    }
    assert_eq!(
        budget.reserved_held(1),
        200,
        "B floor intact despite A holding reserve+elastic"
    );
    assert_eq!(budget.held(), 1000);
    assert_eq!(pool_b.metrics().core.borrowed, 0);
    scope.close();

    // 阶段 C：join 收口 + 池析构 → 三账本精确清零（无泄漏无下溢）。
    let exec_arc = client.executor().clone();
    drop(client);
    let report = bounded_join(join_off_runtime(exec_arc), "floor isolation").await;
    assert_eq!(report.completed_total, 4);
    assert_eq!(report.cancelled_before_start_total, 0);
    assert_eq!(report.cancelled_coop_total, 0);
    drop(pool_a);
    drop(pool_b);
    assert_eq!(budget.held(), 0);
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.reserved_held(1), 0);
    assert_eq!(budget.elastic_held(), 0);
}

// ── ③ 外层超时 + 内层取消映射在跨层链路中正确 ──────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn outer_timeout_maps_to_cooperative_cancel_in_cross_layer_link() {
    let exec = skeleton_infra::tiered_basin::ExecutorBuilder::with_shape(1, 1)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(1)
        .build()
        .expect("executor builds");
    let cid = exec.class_id(0).expect("slot 0");
    let client = AsyncBasinClient::new(exec);
    let item = SubmitItem {
        options: SubmitOptions {
            weight_tier: 0,
            class_id: cid,
            cancellable: true,
        },
        handle: (),
        job: |token: CancelToken, _: ()| {
            // 长阻塞批任务：最多 ~2s；每 2ms 检查一次协作取消标志。
            let mut n = 0u32;
            loop {
                if token.is_cancelled() {
                    return TaskExit::Cancelled;
                }
                if n >= 1000 {
                    return TaskExit::Completed(n);
                }
                std::thread::sleep(Duration::from_millis(2));
                n += 1;
            }
        },
    };
    let task = match client
        .run_async(item, Some(Duration::from_millis(60)))
        .await
        .expect("executor open")
    {
        BasinAsyncResult::TimedOut { task } => task,
        other => panic!("2s-honest task must hit the 60ms deadline, got {other:?}"),
    };
    // 外层到期已 best-effort 请求取消；闭包随后检查标志 → 协作取消终态。
    bounded_poll_outcome(&task, TaskOutcome::CancelledCooperative).await;
    bounded_until("cancelled_coop_total == 1", || {
        client.metrics_snapshot().cancelled_coop_total == 1
    })
    .await;
    let m = client.metrics_snapshot();
    assert_eq!(m.completed_total, 0);
    assert_eq!(m.cancelled_coop_total, 1);
    assert_eq!(m.panicked_total, 0);

    // join 收口：协作取消计入 JoinReport，worker 干净退出。
    let exec_arc = client.executor().clone();
    drop(client);
    let report = bounded_join(join_off_runtime(exec_arc), "timeout mapping").await;
    assert_eq!(report.workers_joined, 1);
    assert_eq!(report.completed_total, 0);
    assert_eq!(report.cancelled_coop_total, 1);
    assert_eq!(report.panicked_total, 0);
}

// ── ④ 优雅关闭与强杀关闭不丢终态 ────────────────────────────────────────────

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn graceful_drain_and_cancel_close_never_lose_terminal_states() {
    // 实例 1：Drain——在跑/在队时触发 close(Drain)，外层等待全部完成后 join。
    {
        let pool = Arc::new(ObjectPool::new(16, 8, Vec::<u8>::new));
        let exec = skeleton_infra::tiered_basin::ExecutorBuilder::with_shape(2, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .worker_count(2)
            .build()
            .expect("executor builds");
        let cid = exec.class_id(0).expect("slot 0");
        let client = AsyncBasinClient::new(exec);
        let scope = FxScope::new();
        // 提交必须先于 close：submit_async 直接入队（run_async 在首次 poll 才提交，
        // close 前未 poll 的 future 会撞 Closed 拒绝），部分在跑/在队时再优雅关闭。
        // 先全部借出再逐个提交（同管线波的两相序，收尾 idle 读数才确定）。
        let mut prepared: Vec<PooledHandle<Vec<u8>>> = Vec::with_capacity(8);
        for _ in 0..8 {
            let owned = pool.acquire_owned();
            prepared.push(client.executor().wrap_owned(owned));
        }
        let mut tasks = Vec::new();
        for (i, handle) in prepared.into_iter().enumerate() {
            let item = SubmitItem {
                options: SubmitOptions {
                    weight_tier: (i % 2) as u8,
                    class_id: cid,
                    cancellable: true,
                },
                handle,
                job: move |token: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
                    if token.is_cancelled() {
                        return TaskExit::Cancelled;
                    }
                    TaskExit::Completed(fill_and_sum(&mut buf, i as u64))
                },
            };
            tasks.push(client.submit_async(item).expect("executor open"));
        }
        // 部分任务在跑/在队时优雅关闭：Drain 消费完队列，在途任务跑完。
        assert!(client.close_drain(), "first close wins");
        for task in tasks {
            match task.join_async().await {
                BasinAsyncResult::Completed(_) => {}
                other => panic!("drained task must complete, got {other:?}"),
            }
        }
        bounded_until("drain: completed_total == 8", || {
            client.metrics_snapshot().completed_total == 8
        })
        .await;
        assert_eq!(pool.metrics().core.borrowed, 0, "drain: buffers returned");
        assert_eq!(
            pool.metrics().core.idle,
            8,
            "drain: idle retained via policy"
        );
        let exec_arc = client.executor().clone();
        drop(client);
        let report = bounded_join(join_off_runtime(exec_arc), "drain").await;
        // 终态守恒：各计数加和（completed_total 已含 completed_after_timeout，
        // 属子集不重复计入）== 接受总数。
        let settled = report.completed_total
            + report.cancelled_before_start_total
            + report.cancelled_coop_total
            + report.panicked_total
            + report.worker_exit_total;
        assert_eq!(
            settled, 8,
            "drain: every accepted task settled exactly once"
        );
        assert_eq!(report.completed_total, 8);
        assert_eq!(report.workers_joined, 2);
        scope.close();
    }

    // 实例 2：Cancel——队列中 cancellable 任务收 CancelledBeforeStart，绝不挂死。
    {
        let pool = Arc::new(ObjectPool::new(16, 8, Vec::<u8>::new));
        let exec = skeleton_infra::tiered_basin::ExecutorBuilder::with_shape(1, 1)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .worker_count(1)
            .build()
            .expect("executor builds");
        let cid = exec.class_id(0).expect("slot 0");
        let client = AsyncBasinClient::new(exec);
        let release = Arc::new(AtomicBool::new(false));
        // 阻塞任务先提交（独占唯一 worker），4 个快任务排在其后。
        let release_flag = Arc::clone(&release);
        let blocker_item = SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: cid,
                cancellable: true,
            },
            handle: client.executor().wrap_owned(pool.acquire_owned()),
            job: move |token: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
                let _ = &mut buf; // 缓冲随任务持有至自然返回
                let mut n = 0u32;
                while !release_flag.load(Ordering::Acquire) {
                    if token.is_cancelled() {
                        return TaskExit::Cancelled;
                    }
                    assert!(n < 2000, "blocker honest cap (4s) exceeded");
                    std::thread::sleep(Duration::from_millis(2));
                    n += 1;
                }
                TaskExit::Completed(())
            },
        };
        let blocker = client.submit_async(blocker_item).expect("executor open");
        let mut queued = Vec::new();
        for i in 0..4u64 {
            let owned = pool.acquire_owned();
            let handle = client.executor().wrap_owned(owned);
            let item = SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: true,
                },
                handle,
                job: move |token: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
                    if token.is_cancelled() {
                        return TaskExit::Cancelled;
                    }
                    TaskExit::Completed(fill_and_sum(&mut buf, i))
                },
            };
            queued.push(client.submit_async(item).expect("executor open"));
        }
        bounded_until("cancel: blocker claimed", || {
            client.metrics_snapshot().running_total == 1
        })
        .await;
        // 强杀关闭：队列中 cancellable 任务被摘除结算，绝不影响在跑任务。
        assert!(client.close_cancel(), "first close wins");
        for task in queued {
            match task.join_async().await {
                BasinAsyncResult::Inner(TaskOutcome::CancelledBeforeStart) => {}
                other => panic!("queued task must be cancelled before start, got {other:?}"),
            }
        }
        release.store(true, Ordering::Release);
        match blocker.join_async().await {
            BasinAsyncResult::Completed(()) => {}
            other => panic!("running task must finish honestly, got {other:?}"),
        }
        bounded_until("cancel: settled 1+4", || {
            let m = client.metrics_snapshot();
            m.completed_total == 1 && m.cancelled_before_start_total == 4
        })
        .await;
        assert_eq!(pool.metrics().core.borrowed, 0, "cancel: buffers returned");
        let exec_arc = client.executor().clone();
        drop(client);
        let report = bounded_join(join_off_runtime(exec_arc), "cancel").await;
        let settled = report.completed_total
            + report.cancelled_before_start_total
            + report.cancelled_coop_total
            + report.panicked_total
            + report.worker_exit_total;
        assert_eq!(
            settled, 5,
            "cancel: every accepted task settled exactly once"
        );
        assert_eq!(report.completed_total, 1);
        assert_eq!(report.cancelled_before_start_total, 4);
        assert_eq!(report.workers_joined, 1);
    }
}
