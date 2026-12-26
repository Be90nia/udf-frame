//! 五层联合示例：外层 async 收派 × 类盆执行 × 池句柄 × 分层字节预算。
//!
//! 对应教程 `docs/tutorials/five-layer-basin.md`；每阶段只引入一层，从第 5 层
//! （内存保底池）逐级叠加到五层全链路流水线，全部指标为真实运行读数，结尾以
//! 断言钉死「任务守恒、结果唯一、池归还、预算清零」。
//!
//! 运行（仓库内）：
//!
//! ```sh
//! cargo +1.96.0 run -p udf-skeleton-infra --example five_layer_basin \
//!     --features class-basin,tokio,pool --release
//! ```

use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use skeleton_infra::fx::{FxScope, Spawned};
use skeleton_infra::objpool::ObjectPool;
use skeleton_infra::tiered_basin::async_bridge::{AsyncBasinClient, BasinAsyncResult};
use skeleton_infra::tiered_basin::{
    CancelToken, CloseMode, ClosePoolPolicy, ExecutorBuilder, PooledHandle, StickyMode, SubmitItem,
    SubmitOptions, TaskExit, TaskOutcome, WaitOutcome,
};
use skeleton_infra::tiered_budget::{TierSpec, TieredByteBudget};

/// 每个任务缓冲的目标字节数（= 归还入池时的预算认领量）。
const BUF_BYTES: usize = 1024;
/// 第 4 阶段流水线任务总数。
const PIPELINE_TASKS: u64 = 64;
/// 每波并发提交数（外层在途池缓冲 ≤ 波长，池不会降级直构）。
const WAVE: u64 = 8;

/// 重量钩子：按 `Vec` 当前真实驻留字节计量（`capacity()`，不是 `size_of`）。
fn weight(v: &Vec<u8>) -> usize {
    v.capacity()
}

/// 任务体真实工作：把缓冲写成 1KiB 图样（字节值 = `seed % 251`）并求和。
fn fill_and_sum(buf: &mut Vec<u8>, seed: u64) -> u64 {
    buf.clear();
    buf.resize(BUF_BYTES, (seed % 251) as u8);
    buf.iter().map(|&b| b as u64).sum()
}

fn main() {
    // ── 阶段 0：第 5 层——分层字节预算 + 对象池（内存保底）───────────────────
    println!("=== 阶段 0：第 5 层——分层字节预算 + 对象池（内存保底） ===");
    let budget = TieredByteBudget::new(
        16 * 1024,
        &[
            TierSpec {
                reserved_bytes: 6 * 1024,
                elastic_enabled: true,
            },
            TierSpec {
                reserved_bytes: 6 * 1024,
                elastic_enabled: true,
            },
        ],
    );
    println!(
        "建预算 total={} reserve(A)={} reserve(B)={} 共享弹性={}",
        budget.total(),
        budget.reserved_bytes(0),
        budget.reserved_bytes(1),
        budget.elastic_capacity(),
    );
    // 演示用一次性池（participant 0）：借出/归还对 `held` 的影响一目了然。
    let demo = Arc::new(ObjectPool::with_tiered_byte_quota(
        8,
        4,
        Vec::<u8>::new,
        Arc::clone(&budget),
        0,
        weight,
    ));
    let mut buf = demo.acquire_owned();
    buf.resize(BUF_BYTES, 7);
    println!(
        "借出并写入 {BUF_BYTES}B …… budget.held={}（已借出对象不占预算！）",
        budget.held()
    );
    drop(buf);
    println!(
        "归还入池 …… budget.held={}（归还 idle 驻留才认领 {BUF_BYTES}B）",
        budget.held()
    );
    let buf = demo.acquire_owned();
    println!("再次借出（复用同一件）…… budget.held={}", budget.held());
    drop(buf);
    println!("再次归还 …… budget.held={}", budget.held());
    drop(demo);
    println!(
        "演示池析构 → budget.held={}（池析构回卷全部 idle 认领）",
        budget.held()
    );

    // ── 阶段 1：第 2/3 层——任务调度 + 线程调度（同步面）────────────────────
    println!("=== 阶段 1：第 2/3 层——任务调度 + 线程调度（同步面） ===");
    println!(
        "ExecutorBuilder::with_shape(4, 3)：4 类别桶 × 3 重量档 × worker_count(4) OS 线程（w 不是线程数！）"
    );
    let exec = ExecutorBuilder::with_shape(4, 3)
        .sticky_mode(StickyMode::BoundedStickyImmersion {
            max_batch_q: 4,
            max_slice_t: Duration::from_millis(2),
        })
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(4)
        .build()
        .expect("config valid");
    let mut handles = Vec::new();
    for id in 0..4u64 {
        let cid = exec.class_id((id % 4) as u32).expect("slot < k");
        let item = SubmitItem {
            options: SubmitOptions {
                weight_tier: (id % 3) as u8,
                class_id: cid,
                cancellable: true,
            },
            handle: (),
            job: move |_: CancelToken, _: ()| TaskExit::Completed(id * 10),
        };
        handles.push(exec.submit(item).expect("executor open"));
    }
    let mut stage1 = Vec::new();
    for h in handles {
        match h.wait() {
            WaitOutcome::Completed(v) => stage1.push(v),
            other => panic!("stage 1 honest completion expected, got {other:?}"),
        }
    }
    println!("同步 submit 4 个任务并 wait：结果 = {stage1:?}");
    let m = exec.metrics_snapshot();
    println!(
        "metrics: completed={} pending={} running={} workers_alive={}",
        m.completed_total, m.pending_total, m.running_total, m.workers_alive,
    );

    // ── 阶段 2：第 4 层——池句柄（wrap_owned 绑定 close 策略）───────────────
    println!("=== 阶段 2：第 4 层——池句柄（wrap_owned 绑定 close 策略） ===");
    // 两类缓冲池共享同一份分层预算：tag 0/2 → 池 A（participant 0），tag 1/3 → 池 B（participant 1）。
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
    for id in 0..2u64 {
        let pool = if id.is_multiple_of(2) {
            &pool_a
        } else {
            &pool_b
        };
        let cid = exec.class_id(id as u32).expect("slot < k");
        let owned = pool.acquire_owned(); // 第 4 层借出：'static 句柄可跨线程
        let handle = exec.wrap_owned(owned); // 绑定执行器 close 策略
        let item = SubmitItem {
            options: SubmitOptions {
                weight_tier: (id % 3) as u8,
                class_id: cid,
                cancellable: true,
            },
            handle,
            job: move |token: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
                if token.is_cancelled() {
                    return TaskExit::Cancelled;
                }
                TaskExit::Completed(fill_and_sum(&mut buf, id))
            },
        };
        match exec.submit(item).expect("executor open").wait() {
            WaitOutcome::Completed(sum) => println!("task{id}: sum={sum}（缓冲写满并求和）"),
            other => panic!("stage 2 honest completion expected, got {other:?}"),
        }
    }
    println!(
        "budget.held={}（A/B 各 1 件缓冲 idle 驻留认领 {BUF_BYTES}B）",
        budget.held()
    );
    println!(
        "池构造数 A={} B={}（首次各造一件，宇宙配额 max=16 内）",
        pool_a.metrics().constructed,
        pool_b.metrics().constructed,
    );

    // ── 阶段 3/4：第 1 层——外层 async 桥接 + 五层全链路────────────────────
    let client = AsyncBasinClient::new(exec);
    let pool_a_async = Arc::clone(&pool_a);
    let pool_b_async = Arc::clone(&pool_b);
    let budget_async = Arc::clone(&budget);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    rt.block_on({
        let client = client.clone();
        async move {
            println!("=== 阶段 3：第 1 层——外层 async 桥接（AsyncBasinClient） ===");
            // 两个池任务并发收派（multi_thread runtime，闭包内不做同步阻塞等待）。
            let mut sums = Vec::new();
            for id in 0..2u64 {
                let pool = if id.is_multiple_of(2) { &pool_a_async } else { &pool_b_async };
                let cid = client.executor().class_id(id as u32).expect("slot < k");
                let owned = pool.acquire_owned();
                let handle = client.executor().wrap_owned(owned);
                let item = SubmitItem {
                    options: SubmitOptions {
                        weight_tier: (id % 3) as u8,
                        class_id: cid,
                        cancellable: true,
                    },
                    handle,
                    job: move |token: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
                        if token.is_cancelled() {
                            return TaskExit::Cancelled;
                        }
                        TaskExit::Completed(fill_and_sum(&mut buf, id + 4))
                    },
                };
                match client
                    .run_async(item, Some(Duration::from_secs(5)))
                    .await
                    .expect("executor open")
                {
                    BasinAsyncResult::Completed(sum) => sums.push(sum),
                    other => panic!("stage 3 honest completion expected, got {other:?}"),
                }
            }
            println!("2 个池任务经 run_async 并发收派 → sum = {sums:?}");

            // 超时演示：内层睡 ~150ms，外层 20ms 截止 → TimedOut（已请求协作取消）。
            let cid = client.executor().class_id(0).expect("slot < k");
            let item = SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: true,
                },
                handle: (),
                job: |_: CancelToken, _: ()| {
                    // 闭包不检查取消标志：外层超时不强杀，任务诚实完成。
                    for _ in 0..75 {
                        thread::sleep(Duration::from_millis(2));
                    }
                    TaskExit::Completed(())
                },
            };
            let task = match client
                .run_async(item, Some(Duration::from_millis(20)))
                .await
                .expect("executor open")
            {
                BasinAsyncResult::TimedOut { task } => task,
                other => panic!("sleeping task must hit the 20ms deadline, got {other:?}"),
            };
            println!("外层 with_timeout(20ms) → TimedOut（已 best-effort 请求协作取消）");
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                if task.outcome() == Some(TaskOutcome::Completed) {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "sleeping task never reached Completed"
                );
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            println!(
                "稍后 outcome()={:?}——外层超时不是内层强杀，任务诚实完成",
                task.outcome()
            );
            // 逃生口：into_inner 取回同步句柄，把迟到的结果如实取回。
            let inner = task.into_inner();
            match inner.wait_timeout(Duration::from_secs(2)) {
                WaitOutcome::Completed(()) => println!("into_inner().wait_timeout → 结果取回 = ()"),
                other => panic!("late result must be retrievable, got {other:?}"),
            }
            println!(
                "budget.held={}（A/B 各 1 件缓冲 idle 驻留）",
                budget_async.held()
            );

            // ── 阶段 4：五层全链路——64 任务流水线 ──────────────────────────
            println!("=== 阶段 4：五层全链路——{PIPELINE_TASKS} 任务流水线（8 波 × {WAVE}，覆盖 4 tag × 3 档） ===");
            let scope = FxScope::new();
            let mut unique = std::collections::HashSet::new();
            let mut per_tag = [0u64; 4];
            let mut peak_held = 0usize;
            for wave in 0..(PIPELINE_TASKS / WAVE) {
                // 先全部借出再提交（波内零复用）：若边借边提交，先完成任务的
                // 缓冲会被本波后提交任务的借出复用，池对象数与指标随之漂移。
                let mut prepared: Vec<(u64, PooledHandle<Vec<u8>>)> =
                    Vec::with_capacity(WAVE as usize);
                for j in 0..WAVE {
                    let i = wave * WAVE + j;
                    let tag = (i % 4) as u32;
                    let pool = if tag.is_multiple_of(2) {
                        &pool_a_async
                    } else {
                        &pool_b_async
                    };
                    let owned = pool.acquire_owned();
                    let handle = client.executor().wrap_owned(owned);
                    prepared.push((i, handle));
                }
                let mut futs: Vec<Spawned<u64>> = Vec::with_capacity(WAVE as usize);
                for (i, handle) in prepared {
                    let tag = (i % 4) as u32;
                    let tier = (i % 3) as u8;
                    let cid = client.executor().class_id(tag).expect("slot < k");
                    let item = SubmitItem {
                        options: SubmitOptions {
                            weight_tier: tier,
                            class_id: cid,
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
                    futs.push(
                        scope
                            .spawn_tracked(async move {
                                match c.run_async(item, Some(Duration::from_secs(5))).await {
                                    Ok(BasinAsyncResult::Completed(v)) => v,
                                    other => panic!("pipeline task must complete, got {other:?}"),
                                }
                            })
                            .expect("scope open"),
                    );
                }
                for fut in futs {
                    let v = fut.join().await.expect("tracked task ok");
                    let i = v >> 32;
                    assert_eq!(v & 0xffff_ffff, (i % 251) * BUF_BYTES as u64, "sum must match");
                    assert!(unique.insert(v), "duplicate result {v}");
                    per_tag[(i % 4) as usize] += 1;
                }
                peak_held = peak_held.max(budget_async.held());
                println!(
                    "wave {wave}/8 …… 完成 {}，budget.held={}",
                    unique.len(),
                    budget_async.held()
                );
            }
            let m = client.metrics_snapshot();
            println!(
                "per-tag 完成: tag0={} tag1={} tag2={} tag3={}",
                per_tag[0], per_tag[1], per_tag[2], per_tag[3],
            );
            println!(
                "执行器指标: pending={} running={} completed={} basin_switches={}（跨盆切换每次运行不同）",
                m.pending_total, m.running_total, m.completed_total, m.basin_switches,
            );
            println!("结果守恒: {}/{} 唯一且正确", unique.len(), PIPELINE_TASKS);
            println!("预算峰值(波界采样) held={peak_held}");
            scope.close();
        }
    });
    drop(rt);

    // ── 收官：优雅关闭 + 守恒断言（join 在自有线程，绝不占 async 执行器）────
    println!("=== 收官：优雅关闭 + 守恒断言 ===");
    let m_before_close = client.metrics_snapshot();
    let exec_arc = client.executor().clone();
    drop(client);
    let exec = Arc::try_unwrap(exec_arc).expect("sole executor owner");
    let report = thread::spawn(move || exec.join())
        .join()
        .expect("join thread");
    println!(
        "close_drain + join: workers_joined={} completed_total={} 其他终态=取消{}+{} panic={} worker_exit={} 超时后完成={}",
        report.workers_joined,
        report.completed_total,
        report.cancelled_before_start_total,
        report.cancelled_coop_total,
        report.panicked_total,
        report.worker_exit_total,
        report.completed_after_timeout,
    );
    println!(
        "池回收 A: 构造={} 复用={} 降级={} 借出={} idle={}",
        pool_a.metrics().constructed,
        pool_a.metrics().reused,
        pool_a.metrics().degraded,
        pool_a.metrics().core.borrowed,
        pool_a.metrics().core.idle,
    );
    println!(
        "池回收 B: 构造={} 复用={} 降级={} 借出={} idle={}",
        pool_b.metrics().constructed,
        pool_b.metrics().reused,
        pool_b.metrics().degraded,
        pool_b.metrics().core.borrowed,
        pool_b.metrics().core.idle,
    );
    println!(
        "预算终态: held={}（idle 驻留） reserve(A)={} reserve(B)={} elastic={}",
        budget.held(),
        budget.reserved_held(0),
        budget.reserved_held(1),
        budget.elastic_held(),
    );

    // 守恒断言：任务/结果/池/预算四本账全部对平。
    assert_eq!(report.workers_joined, 4, "all OS workers joined");
    assert_eq!(
        report.completed_total, 73,
        "4+2+3+64 accepted tasks all completed"
    );
    assert_eq!(report.cancelled_before_start_total, 0);
    assert_eq!(report.cancelled_coop_total, 0);
    assert_eq!(report.panicked_total, 0);
    assert_eq!(report.worker_exit_total, 0);
    assert_eq!(
        m_before_close.result_unobserved, 0,
        "every result retrieved exactly once"
    );
    for (name, pool) in [("A", &pool_a), ("B", &pool_b)] {
        let pm = pool.metrics();
        assert_eq!(pm.core.borrowed, 0, "pool {name}: all handles returned");
        assert_eq!(
            pm.degraded, 0,
            "pool {name}: no degraded direct construction"
        );
        assert_eq!(
            pm.core.dropped_overflow, 0,
            "pool {name}: no overflow drops"
        );
        assert_eq!(pm.constructed, 4, "pool {name}: bounded construction");
        assert_eq!(pm.reused, 30, "pool {name}: recycling across waves");
        assert_eq!(pm.core.idle, 4, "pool {name}: idle retained");
    }
    assert_eq!(budget.held(), 8 * BUF_BYTES, "idle retention claimed");
    drop(pool_a);
    drop(pool_b);
    assert_eq!(budget.held(), 0, "pool drop rolls back all idle claims");
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.reserved_held(1), 0);
    assert_eq!(budget.elastic_held(), 0);
    // ── 阶段 6：Min-Active 轻重保底（opt-in）× 池句柄联动───────────────────
    println!("=== 阶段 6：Min-Active 轻重保底（opt-in）× 池句柄联动 ===");
    let pool_floor = Arc::new(ObjectPool::with_tiered_byte_quota(
        32,
        32,
        Vec::<u8>::new,
        Arc::clone(&budget),
        0,
        weight,
    ));
    // k=4 类映射为 2 组：类 0/1 → 轻活组 0，类 2/3 → 重活组 1。
    let exec_floor = ExecutorBuilder::with_shape(4, 2)
        .sticky_mode(StickyMode::BoundedStickyImmersion {
            max_batch_q: 64,
            max_slice_t: Duration::from_millis(5),
        })
        .fairness_dispatch_cap(None) // 关掉最老任务抽样，观察纯 Min-Active 保底
        .min_active_floor(vec![0, 0, 1, 1])
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(4)
        .build()
        .expect("floor config valid");

    // 双 Barrier 确定性构造：先让重活组占满 4 个 worker，再排入轻活组。
    let entered_barrier = Arc::new(Barrier::new(5)); // 4 worker + 主线程
    let release_barrier = Arc::new(Barrier::new(5));
    let mut handles = Vec::new();
    for i in 0..4u64 {
        let cid = exec_floor.class_id(2 + (i % 2) as u32).expect("slot < k");
        let b_in = Arc::clone(&entered_barrier);
        let b_out = Arc::clone(&release_barrier);
        let owned = pool_floor.acquire_owned();
        let handle = exec_floor.wrap_owned(owned);
        handles.push(
            exec_floor
                .submit(SubmitItem {
                    options: SubmitOptions {
                        weight_tier: 1,
                        class_id: cid,
                        cancellable: true,
                    },
                    handle,
                    job: move |_t: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
                        b_in.wait();
                        b_out.wait();
                        TaskExit::Completed(fill_and_sum(&mut buf, 100 + i))
                    },
                })
                .expect("executor open"),
        );
    }
    entered_barrier.wait(); // 此刻确认 4 个 worker 全在跑重活组
    // 12 个轻活：峰值 4+12=16 件 × 1024B = 16384B == budget.total()，零溢出丢弃。
    for i in 0..12u64 {
        let cid = exec_floor.class_id((i % 2) as u32).expect("slot < k");
        let owned = pool_floor.acquire_owned();
        let handle = exec_floor.wrap_owned(owned);
        handles.push(
            exec_floor
                .submit(SubmitItem {
                    options: SubmitOptions {
                        weight_tier: 0,
                        class_id: cid,
                        cancellable: true,
                    },
                    handle,
                    job: move |_t: CancelToken, mut buf: PooledHandle<Vec<u8>>| {
                        TaskExit::Completed(fill_and_sum(&mut buf, 200 + i))
                    },
                })
                .expect("executor open"),
        );
    }
    release_barrier.wait(); // 放行 4 个 worker，空出的资源立即帮排队轻活组
    for h in handles {
        assert!(
            matches!(h.wait(), WaitOutcome::Completed(_)),
            "stage 6 task completed"
        );
    }
    let stats = exec_floor.min_active_floor_stats().expect("floor enabled");
    assert!(stats.floor_claims > 0, "floor branch must have fired");
    exec_floor.close(CloseMode::Drain);
    exec_floor.join();
    println!(
        "min_active_floor: 保底触发={} 收尾后各组在途={:?}",
        stats.floor_claims > 0,
        stats.active_by_group
    );
    drop(pool_floor);
    assert_eq!(budget.held(), 0, "stage 6 pool drop releases budget");

    println!("全部断言通过：任务守恒 ✔ 结果唯一 ✔ 池归还 ✔ 预算清零 ✔");
}
