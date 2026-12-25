#![cfg(feature = "class-basin")]

//! base-fix（候选 A+B：队列几何扩容 + `TaskSlot`/`CancelToken` 锁外预构建）的公开 API
//! 契约验证：
//! 1. 拒绝原样退回——被拒 `SubmitItem` 的闭包绝不被消费，可直接重新提交；
//! 2. 预算零漂移——多轮「部分拒绝 + 部分入队 + 取消 + 正常完成」后
//!    `live_bytes_used` 精确归零、容量账不虚增（budget_charged 一扣一退）；
//! 3. 几何扩容守恒——跨多次扩容边界后 live 账全额退回、metadata 恒不超预算。
//!
//! 确定性设计：live 余量取 4KB（64 条批次的预算需求 ≥ 64×128B + 容量估算 > 4KB，
//! 4 条批次的需求 ≤ 4KB，对任意 `F` 捕获布局都成立），预算拒绝与软容量拒绝均不依赖
//! 精确 `live_charge::<F>()` 数值。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use skeleton_infra::tiered_basin::{
    CancelToken, ClosePoolPolicy, ConfigError, Executor, StickyMode, SubmitErrorKind, SubmitItem,
    SubmitOptions, TaskExit, WaitOutcome,
};

fn base_builder(w: u8, k: u32, workers: usize) -> skeleton_infra::tiered_basin::ExecutorBuilder {
    Executor::builder(k, w)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(None)
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(workers)
        .initial_queue_capacity_per_bucket(16)
}

/// 经 `ConfigError` 探针取初始容量字节（w=k=1、初始桶容量 16 的真实记账值）。
fn probe_base_bytes() -> usize {
    match base_builder(1, 1, 1)
        .metadata_budget(1)
        .build()
        .unwrap_err()
    {
        ConfigError::MetadataBudgetSmallerThanBase { base_bytes, .. } => base_bytes,
        other => panic!("expected MetadataBudgetSmallerThanBase, got {other:?}"),
    }
}

/// 有界轮询等待 `live_bytes_used` 归零：worker 写终态（wait 返回）与清 inflight
/// 最后一个 Arc 引用之间存在微小窗口，紧预算断言前必须等账面真正落定。
fn wait_live_zero(ex: &Executor) {
    let start = Instant::now();
    while ex.metrics_snapshot().live_bytes_used != 0 {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "live 账未在 5s 内归零（预算泄漏）"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// 1（契约验证）：拒绝原样退回——闭包状态未被调用、可直接重新 submit 或消费取值。
#[test]
fn bf01_reject_returns_items_closures_unconsumed_and_resubmittable() {
    let base = probe_base_bytes();
    // Minor #2（审查 2026-12-26）：慢任务与被拒闭包使用独立计数器——消除
    // 「counter==0 断言依赖 80ms sleep 未醒来」的定窗调度假红源。
    let counter = Arc::new(AtomicUsize::new(0));
    let rejected_counter = Arc::new(AtomicUsize::new(0));

    // max_pending=4：4 条慢任务恰好占满软容量，5 条批次确定性触发
    // QueueSoftCapExceeded（Phase A 纯标量检查，与 charge 数值无关）。
    let ex = base_builder(1, 1, 1)
        .max_pending_tasks(4)
        .metadata_budget(base + 4 * 1024)
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("slot 0");

    let make_item = |cnt: &Arc<AtomicUsize>, i: usize, slow: bool| {
        let counter = Arc::clone(cnt);
        SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: c0,
                cancellable: true,
            },
            handle: i,
            job: move |_tok: CancelToken, v: usize| {
                if slow {
                    // 慢任务保证第 5 条提交时 4 个槽位均未析构（软容量仍满）
                    std::thread::sleep(Duration::from_millis(80));
                }
                counter.fetch_add(1, Ordering::Relaxed);
                TaskExit::Completed(v)
            },
        }
    };

    // 预算拒绝：独立执行器（默认软容量 65536 不拦 64 条批次），live 余量 4KB
    // 下 64 条批次（容量估算 2688B + 64×charge ≥ 8KB）确定性 MetadataBudgetExhausted。
    // 两执行器的 ClassId 各自独立（registry_tag 不同），故闭包工厂各自内联。
    {
        let ex2 = base_builder(1, 1, 1)
            .metadata_budget(base + 4 * 1024)
            .build()
            .expect("build 2");
        let c0b = ex2.class_id(0).expect("slot 0");
        let big: Vec<_> = (0..64)
            .map(|i| {
                let counter = Arc::clone(&rejected_counter);
                SubmitItem {
                    options: SubmitOptions {
                        weight_tier: 0,
                        class_id: c0b,
                        cancellable: true,
                    },
                    handle: i,
                    job: move |_tok: CancelToken, v: usize| {
                        counter.fetch_add(1, Ordering::Relaxed);
                        TaskExit::Completed(v)
                    },
                }
            })
            .collect();
        let err = ex2
            .submit_batch(big)
            .expect_err("64 tasks must exceed metadata budget");
        assert!(matches!(
            err.kind(),
            SubmitErrorKind::MetadataBudgetExhausted { .. }
        ));
        assert_eq!(err.item_ref().len(), 64);
        drop(err);
        let m = ex2.metrics_snapshot();
        assert_eq!(m.live_bytes_used, 0, "拒绝路径预构建骨架 drop 不得动预算账");
        assert_eq!(m.capacity_bytes_used, base, "拒绝不得虚增容量账");
        assert_eq!(m.pending_total, 0);
        assert_eq!(
            rejected_counter.load(Ordering::Relaxed),
            0,
            "被拒闭包绝不能在拒绝路径被执行（独立计数器，无时序窗依赖）"
        );
        let _ = ex2.join();
    }

    // 4 条慢任务占满软容量（4×charge ≤ 4KB，4 ≤ max_pending）
    let batch: Vec<_> = (0..4).map(|i| make_item(&counter, i, true)).collect();
    let receipt = ex
        .submit_batch(batch)
        .expect("4 slow tasks must fit budget and cap");
    assert_eq!(receipt.len(), 4);

    // 5 条批次：max_pending=4，无论 worker 已 claim 多少（pending 0..4），
    // pending+5 > 4 恒成立 → 确定性整批拒绝（QueueSoftCapExceeded）
    let five: Vec<_> = (5..10)
        .map(|i| make_item(&rejected_counter, i, false))
        .collect();
    let err = ex.submit_batch(five).expect_err("batch of 5 exceeds cap 4");
    assert!(matches!(
        err.kind(),
        SubmitErrorKind::QueueSoftCapExceeded { cap: 4 }
    ));
    let mut returned = err.into_item();
    assert_eq!(returned.len(), 5);
    // 被拒闭包从未被调用（独立计数器仍 0，与在跑慢任务彻底解耦）——拒绝不消费 job
    assert_eq!(
        rejected_counter.load(Ordering::Relaxed),
        0,
        "被拒闭包绝不能在拒绝路径被执行"
    );

    // 4 条慢任务完成后 live 全额退回；被拒项原封可重提
    for h in receipt.handles {
        assert!(matches!(
            h.wait_timeout(Duration::from_secs(5)),
            WaitOutcome::Completed(_)
        ));
    }
    assert_eq!(counter.load(Ordering::Relaxed), 4);
    wait_live_zero(&ex);
    let m = ex.metrics_snapshot();
    assert_eq!(
        m.live_bytes_used, 0,
        "完成后 live 预算必须精确归零（无泄漏无多退）"
    );

    let item5 = returned.pop().expect("returned item must be intact");
    let expect_v = item5.handle;
    let h5 = ex
        .submit(item5)
        .expect("resubmit of rejected item must succeed");
    assert!(matches!(
        h5.wait_timeout(Duration::from_secs(5)),
        WaitOutcome::Completed(v) if v == expect_v
    ));
    assert_eq!(counter.load(Ordering::Relaxed), 4);
    assert_eq!(
        rejected_counter.load(Ordering::Relaxed),
        1,
        "重提的被拒项应恰好执行一次"
    );
    // wait_timeout 借用 &self：句柄必须先 drop 释放末个槽位 Arc，live 账才能归零
    drop(h5);
    wait_live_zero(&ex);
    assert_eq!(ex.metrics_snapshot().live_bytes_used, 0);
    let _ = ex.join();
}

/// 2（契约验证）：预算零漂移——多轮「部分拒绝 + 部分入队 + 取消 + 正常完成」后
/// `live_bytes_used` 回 0、容量账 == 初始基线（未触发扩容时）。
#[test]
fn bf02_budget_zero_drift_after_mixed_rejects_completions_and_cancels() {
    let base = probe_base_bytes();
    let counter = Arc::new(AtomicUsize::new(0));

    let ex = base_builder(1, 1, 1)
        .metadata_budget(base + 4 * 1024)
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let m0 = ex.metrics_snapshot();
    assert_eq!(m0.live_bytes_used, 0);
    assert_eq!(m0.capacity_bytes_used, base);

    let plain_job = |i: usize| {
        let counter = Arc::clone(&counter);
        SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: c0,
                cancellable: true,
            },
            handle: i,
            job: move |_tok: CancelToken, v: usize| {
                counter.fetch_add(1, Ordering::Relaxed);
                TaskExit::Completed(v)
            },
        }
    };
    let coop_job = |i: usize| {
        // 影子克隆：内层 move 闭包捕获本批局部 Arc，避免把外层环境 move 成 FnOnce
        let counter = Arc::clone(&counter);
        SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: c0,
                cancellable: true,
            },
            handle: i,
            job: move |tok: CancelToken, v: usize| {
                // 给 request_cancel 一个窗口：未开始即跳过，已开始则协作返回
                std::thread::sleep(Duration::from_millis(30));
                if tok.is_cancelled() {
                    TaskExit::Cancelled
                } else {
                    counter.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(v)
                }
            },
        }
    };

    // 轮 A：64 条批次超预算 → 整批拒绝（预构建骨架 drop 零账面副作用）
    for _ in 0..3 {
        let big: Vec<_> = (0..64).map(plain_job).collect();
        let err = ex.submit_batch(big).expect_err("64 > 4KB headroom");
        assert!(matches!(
            err.kind(),
            SubmitErrorKind::MetadataBudgetExhausted { .. }
        ));
        assert_eq!(err.item_ref().len(), 64);
        drop(err);
    }
    let m = ex.metrics_snapshot();
    assert_eq!(m.live_bytes_used, 0, "三轮拒绝后 live 账必须仍为 0");
    assert_eq!(m.capacity_bytes_used, base, "拒绝不得虚增容量账");
    assert_eq!(m.pending_total, 0);

    // 轮 B：4 条快速任务入队并完成
    let ok: Vec<_> = (0..4).map(plain_job).collect();
    let receipt = ex.submit_batch(ok).expect("4 tasks must fit");
    for h in receipt.handles {
        assert!(matches!(
            h.wait_timeout(Duration::from_secs(5)),
            WaitOutcome::Completed(_)
        ));
    }
    assert_eq!(counter.load(Ordering::Relaxed), 4);
    wait_live_zero(&ex);

    // 轮 C：4 条可取消任务 + 立即 request_cancel（BeforeStart / Coop 混合皆可，
    // 两本账增量之和必为 4——计数器跨轮累计，必须按差值断言）
    let before_c = ex.metrics_snapshot();
    let cancel_batch: Vec<_> = (0..4).map(coop_job).collect();
    let receipt = ex
        .submit_batch(cancel_batch)
        .expect("4 cancel tasks must fit");
    for h in &receipt.handles {
        h.request_cancel();
    }
    let mut settled = 0usize;
    for h in receipt.handles {
        match h.wait_timeout(Duration::from_secs(5)) {
            WaitOutcome::Cancelled(_) | WaitOutcome::Completed(_) => settled += 1,
            other => panic!("unexpected outcome: {other:?}"),
        }
    }
    assert_eq!(settled, 4);
    let m = ex.metrics_snapshot();
    assert_eq!(
        (m.completed_total - before_c.completed_total) as usize
            + (m.cancelled_before_start_total - before_c.cancelled_before_start_total) as usize
            + (m.cancelled_coop_total - before_c.cancelled_coop_total) as usize,
        4,
        "取消/完成两本账增量之和必须精确为 4"
    );
    wait_live_zero(&ex);

    // 轮 D：再来一轮整批拒绝（预构建骨架重复走 drop 路径）
    let big: Vec<_> = (0..64).map(plain_job).collect();
    let err = ex.submit_batch(big).expect_err("final reject round");
    assert_eq!(err.item_ref().len(), 64);
    drop(err);

    // 终局：live 精确归 0、容量账 == 初始基线、metadata 恒不超预算
    let m = ex.metrics_snapshot();
    assert_eq!(m.live_bytes_used, 0, "终局 live 零漂移");
    assert_eq!(m.capacity_bytes_used, base, "终局容量账 == 初始基线");
    assert_eq!(
        m.metadata_used_total, m.capacity_bytes_used,
        "metadata_used_total 只剩容量账（live 部分全额退回）"
    );
    assert!(m.metadata_used_total <= m.metadata_budget);
    assert_eq!(m.pending_total, 0);
    let _ = ex.join();
}

/// 3（契约验证）：几何扩容守恒——持续 push/pop 跨多次扩容边界后 live 全额退回、
/// metadata 恒不超预算、容量单调增长且账实相符（内部 invariant 测试在锁内核对）。
#[test]
fn bf03_growth_then_full_drift_free_drain() {
    let ex = base_builder(1, 1, 2)
        .metadata_budget(8 * 1024 * 1024)
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let m_init = ex.metrics_snapshot();
    let mut prev_cap_bytes = m_init.capacity_bytes_used;
    for round in 1..=3usize {
        let n = 128 * round;
        let items: Vec<_> = (0..n)
            .map(|i| SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: c0,
                    cancellable: true,
                },
                handle: i,
                job: |_tok: CancelToken, v: usize| TaskExit::Completed(v),
            })
            .collect();
        let receipt = ex.submit_batch(items).expect("batch must be admitted");
        assert_eq!(receipt.len(), n);
        let m_mid = ex.metrics_snapshot();
        assert!(
            m_mid.metadata_used_total <= m_mid.metadata_budget,
            "几何预留绝不冲破 metadata_budget"
        );
        for h in receipt.handles {
            assert!(matches!(
                h.wait_timeout(Duration::from_secs(10)),
                WaitOutcome::Completed(_)
            ));
        }
        wait_live_zero(&ex);
        let m = ex.metrics_snapshot();
        assert_eq!(m.live_bytes_used, 0, "排空后 live 账零漂移");
        assert_eq!(m.pending_total, 0);
        assert!(m.capacity_bytes_used >= prev_cap_bytes, "容量只增不减");
        if round == 1 {
            assert!(
                m.capacity_bytes_used > prev_cap_bytes,
                "首批 128 > 初始 16 必须触发几何扩容"
            );
        }
        prev_cap_bytes = m.capacity_bytes_used;
    }
    assert!(
        prev_cap_bytes > m_init.capacity_bytes_used,
        "跨扩容边界后容量账必须高于初始基线"
    );
    let _ = ex.join();
}

/// 4（C-1 回归，审查 2026-12-26）：多桶（k=2）零基线容量 + 紧预算扫描——两桶同时
/// 几何扩容不得互相透支同一笔剩余预算。修复前 buggy 版本在 500..1900 档把 Phase A
/// 已证明可容的 2 任务批次误拒为 `MetadataBudgetExhausted`，且拒绝后
/// `metadata_used_total > metadata_budget`（公开可观测超限）。
#[test]
fn bf04_multibucket_tight_budget_no_false_reject() {
    // 预算扫描横跨「Phase A 通过但 buggy 双桶几何放大叠加超配额」窗口：
    // Phase A 真实需求 = 2×env + 2×charge ≤ 400B（任意 feature 面）；
    // buggy 双桶满几何 = 32×env + 2×charge ≥ ~2000B。500..2100 全档在修复后必须接纳。
    for budget in (500..=2100).step_by(200) {
        let ex = base_builder(1, 2, 1)
            .initial_queue_capacity_per_bucket(0)
            .metadata_budget(budget)
            .build()
            .expect("build");
        let c0 = ex.class_id(0).expect("c0");
        let c1 = ex.class_id(1).expect("c1");
        let items: Vec<_> = [c0, c1]
            .into_iter()
            .enumerate()
            .map(|(i, cid)| SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: true,
                },
                handle: i,
                job: |_tok: CancelToken, v: usize| TaskExit::Completed(v),
            })
            .collect();
        let receipt = ex.submit_batch(items).unwrap_or_else(|e| {
            panic!(
                "budget={budget} 的多桶小批次被误拒（C-1 回归）: {:?}",
                e.kind()
            )
        });
        assert_eq!(receipt.len(), 2);
        for h in receipt.handles {
            assert!(matches!(
                h.wait_timeout(Duration::from_secs(5)),
                WaitOutcome::Completed(_)
            ));
        }
        wait_live_zero(&ex);
        let m = ex.metrics_snapshot();
        assert_eq!(m.live_bytes_used, 0, "排空后 live 账零漂移");
        assert!(
            m.metadata_used_total <= m.metadata_budget,
            "budget={budget}: 账面不得超预算"
        );
        let _ = ex.join();
    }

    // 配套：真实需求确实超预算的多桶批次必须被拒，且拒绝后零物理扩容残留、
    // 公开指标不超上限、被拒闭包（独立计数器）未执行。
    let rejected_counter = Arc::new(AtomicUsize::new(0));
    let ex = base_builder(1, 2, 1)
        .initial_queue_capacity_per_bucket(0)
        .metadata_budget(200)
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("c0");
    let c1 = ex.class_id(1).expect("c1");
    let items: Vec<_> = [c0, c1]
        .into_iter()
        .enumerate()
        .map(|(i, cid)| {
            let rejected_counter = Arc::clone(&rejected_counter);
            SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: cid,
                    cancellable: true,
                },
                handle: i,
                job: move |_tok: CancelToken, v: usize| {
                    rejected_counter.fetch_add(1, Ordering::Relaxed);
                    TaskExit::Completed(v)
                },
            }
        })
        .collect();
    let err = ex
        .submit_batch(items)
        .expect_err("200B 预算不足以容纳真实需求，必须拒绝");
    assert!(matches!(
        err.kind(),
        SubmitErrorKind::MetadataBudgetExhausted { .. }
    ));
    drop(err);
    assert_eq!(
        rejected_counter.load(Ordering::Relaxed),
        0,
        "被拒闭包绝不能在拒绝路径被执行"
    );
    let m = ex.metrics_snapshot();
    assert!(
        m.metadata_used_total <= m.metadata_budget,
        "拒绝后公开指标不得超预算（C-1 第二症状）"
    );
    assert_eq!(m.capacity_bytes_used, 0, "拒绝不得留下任何物理扩容残留");
    let _ = ex.join();
}
