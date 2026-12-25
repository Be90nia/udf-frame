//! ADP-A shadow 外部集成测试（契约 V4.0 §5.7 / §6 T-41～T-43、T-45～T-46，Wave 3）。
//!
//! 仅使用公开 API；事件断言一律用有界 `yield_now` 轮询（零固定长 sleep 同步）。
#![cfg(feature = "adaptive-policy")]

use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use skeleton_infra::tiered_basin::{
    AdaptiveModeState, BasinClock, CloseMode, ClosePoolPolicy, DecisionReason, Executor,
    ExecutorBuilder, JoinObservation, StickyMode, SubmitItem, SubmitOptions, SuggestedAction,
    TaskExit, TaskOutcome, TieredBasinAdaptivePolicy, WaitOutcome, WindowStatus,
};

#[derive(Clone)]
struct TestClock {
    now: Arc<Mutex<Instant>>,
}

impl TestClock {
    fn new() -> Self {
        Self {
            now: Arc::new(Mutex::new(Instant::now())),
        }
    }

    fn advance(&self, d: Duration) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) += d;
    }
}

impl BasinClock for TestClock {
    fn now(&self) -> Instant {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn policy(q_base: u32, window_ns: u64) -> TieredBasinAdaptivePolicy {
    TieredBasinAdaptivePolicy {
        q_ladder: vec![q_base, q_base * 2],
        window_ns,
        min_samples: 4,
        rise_backlog_permille: 600,
        down_backlog_permille: 200,
        min_idle_ratio_permille: 800,
        rise_streak: 1,
        down_streak: 1,
        cooldown_windows: 0,
        switch_budget_per_epoch: 16,
        epoch_windows: 64,
        ring_cap: 64,
    }
}

fn base_builder(workers: usize, q_base: u32, max_pending: usize) -> ExecutorBuilder {
    Executor::builder(2, 3)
        .sticky_mode(StickyMode::BoundedStickyImmersion {
            max_batch_q: q_base,
            max_slice_t: Duration::from_secs(60),
        })
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(workers)
        .max_pending_tasks(max_pending)
}

fn poll_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !cond() {
        assert!(Instant::now() < deadline, "bounded poll timed out: {what}");
        std::thread::yield_now();
    }
}

fn item(
    class_id: skeleton_infra::tiered_basin::ClassId,
    tier: u8,
    val: u64,
    job: impl FnOnce(skeleton_infra::tiered_basin::CancelToken, u64) -> TaskExit<u64> + 'static,
) -> SubmitItem<u64, impl FnOnce(skeleton_infra::tiered_basin::CancelToken, u64) -> TaskExit<u64>> {
    SubmitItem {
        options: SubmitOptions {
            weight_tier: tier,
            class_id,
            cancellable: true,
        },
        handle: val,
        job,
    }
}

// T-41
#[test]
fn shadow_w4_task_outcome_conservation_and_scheduler_untouched() {
    const N: usize = 400;
    let p = policy(4, 5_000_000);
    let ex = base_builder(4, 4, 512)
        .adaptive_policy(p.clone())
        .build()
        .expect("shadow build");
    let static_ex = base_builder(4, 4, 512).build().expect("static build");
    let c0 = ex.class_id(0).expect("class 0");
    let c1 = ex.class_id(1).expect("class 1");
    let sc0 = static_ex.class_id(0).expect("static class 0");
    let sc1 = static_ex.class_id(1).expect("static class 1");

    let mut handles = Vec::with_capacity(N);
    let mut static_handles = Vec::with_capacity(N);
    // 混合单提交与原子批提交，跨多类多重量档
    for batch in 0..10usize {
        let base = batch * 40;
        let mut b_items = Vec::new();
        let mut s_items = Vec::new();
        for k in 0..40usize {
            let i = base + k;
            let cid = if (i * 3).is_multiple_of(2) { c0 } else { c1 };
            let scid = if (i * 3).is_multiple_of(2) { sc0 } else { sc1 };
            let tier = (i % 3) as u8;
            let val = (i as u64) * 100 + 7;
            b_items.push(item(cid, tier, val, |_, v| TaskExit::Completed(v)));
            s_items.push(item(scid, tier, val, |_, v| TaskExit::Completed(v)));
        }
        let rb = ex.submit_batch(b_items).expect("shadow batch");
        let rs = static_ex.submit_batch(s_items).expect("static batch");
        handles.extend(rb.handles);
        static_handles.extend(rs.handles);
        let m = ex.metrics_snapshot();
        assert_eq!(m.max_pending_tasks, 512, "排队软上限不被 shadow 改写");
        assert!(m.since_last_floor_pop <= 16, "公平兜底间隔上界不被放宽");
    }

    // 单次提交补充同 trace（共 N + 40，两种执行器一致）
    for k in 0..40usize {
        let i = N + k;
        let cid = if i.is_multiple_of(2) { c0 } else { c1 };
        let scid = if i.is_multiple_of(2) { sc0 } else { sc1 };
        let tier = (i % 3) as u8;
        let val = (i as u64) * 100 + 7;
        handles.push(
            ex.submit(item(cid, tier, val, |_, v| TaskExit::Completed(v)))
                .expect("extra submit"),
        );
        static_handles.push(
            static_ex
                .submit(item(scid, tier, val, |_, v| TaskExit::Completed(v)))
                .expect("static extra submit"),
        );
    }
    let total = N + 40;
    assert_eq!(handles.len(), total);

    let run_one = |e: &Executor, hs: &[skeleton_infra::tiered_basin::TaskHandle<u64>]| {
        poll_until("executor drains", Duration::from_secs(10), || {
            let m = e.metrics_snapshot();
            m.pending_total == 0 && m.running_total == 0 && m.inflight_count == 0
        });
        let m = e.metrics_snapshot();
        assert_eq!(m.pending_total, 0);
        assert_eq!(m.running_total, 0);
        assert_eq!(m.inflight_count, 0);
        assert_eq!(m.workers_alive, 4);
        assert!(m.class_queue_depth.iter().all(|&d| d == 0));
        assert!(m.since_last_floor_pop <= 16);

        let mut ids = BTreeSet::new();
        for (idx, h) in hs.iter().enumerate() {
            assert!(ids.insert(h.task_id()), "task_id 不重复");
            let expected = (idx as u64) * 100 + 7;
            assert_eq!(
                h.wait_timeout(Duration::from_secs(5)),
                WaitOutcome::Completed(expected),
                "结果值与提交序号一一对应（零丢零重零错配）"
            );
            assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
        }
        (
            m.completed_total,
            m.panicked_total,
            m.cancelled_before_start_total,
        )
    };

    let shadow_counts = run_one(&ex, &handles);
    let static_counts = run_one(&static_ex, &static_handles);
    assert_eq!(shadow_counts, static_counts, "与 Static 完成/取消账本一致");
    assert_eq!(shadow_counts, (total as u64, 0, 0));

    let snap = ex.adaptive_policy_snapshot();
    assert_eq!(snap.mode_state, AdaptiveModeState::Observing);
    assert!(!snap.util_invalid);
    assert!(
        p.q_ladder.contains(&snap.q_suggested),
        "cur_idx/q_suggested 仅在阶梯内变化"
    );

    let rep_shadow = ex.join();
    let rep_static = static_ex.join();
    assert_eq!(rep_shadow.completed_total, rep_static.completed_total);
    assert_eq!(rep_shadow.workers_joined, 4);
}

// T-42
#[test]
fn shadow_park_wait_timeout_closes_sparse_idle_windows_and_downs() {
    // window_ns = 250ms：Stale 超窗容差 500ms，对 macOS/CI runner 常规 OS oversleep 有充足余量。
    let mut p = policy(4, 250_000_000);
    p.min_samples = 4;
    p.rise_backlog_permille = 200;
    // down_backlog_permille=2 在 queue_ref=512 下要求积压 <= 1 个；down_streak=2 保证第 2 个达标窗
    // 至多残留 1 次 pop（闭包仅 2ms），整窗仍属 Sparse（win_pops < min_samples=4）与低利用率。
    p.down_backlog_permille = 2;
    p.min_idle_ratio_permille = 700;
    p.rise_streak = 1;
    p.down_streak = 2;
    p.cooldown_windows = 0;
    let ex = base_builder(4, 4, 512)
        .adaptive_policy(p)
        .build()
        .expect("shadow build");
    let c0 = ex.class_id(0).expect("class 0");

    // 阶段 1：持续有界喂入轻任务直到观察到 Raise（不强求「一次性提交恰好落在同一窗口内完成且 Growing」——
    // 该假设在慢调度下会让到达留在窗口 1、完成漂到窗口 2 而永远无法 Growing）。
    let mut handles = Vec::new();
    let mut next_val = 0u64;
    let mut saw_raise = false;
    poll_until(
        "first Raise via sustained arrivals",
        Duration::from_secs(8),
        || {
            for r in ex.adaptive_policy_decisions(64) {
                if r.action == SuggestedAction::Raise {
                    assert_eq!(r.q_suggested, 8, "Raise 建议从 4 升到 8");
                    saw_raise = true;
                }
            }
            if saw_raise {
                return true;
            }
            for _ in 0..8 {
                let v = next_val;
                next_val += 1;
                if let Ok(h) = ex.submit(item(c0, 0, v, |_, val| {
                    std::thread::sleep(Duration::from_millis(2));
                    TaskExit::Completed(val)
                })) {
                    handles.push(h);
                }
            }
            false
        },
    );
    assert!(saw_raise, "sustained arrivals must trigger Raise");

    // 阶段 2：停止一切 submit/pop 注入，纯靠 worker 自己的 cv_sched timed-wait 到期闭合 Sparse 空窗触发 Lower。
    let mut found_sparse_lower = false;
    poll_until(
        "Sparse idle window lowers suggestion after Raise via timed-wait",
        Duration::from_secs(8),
        || {
            for r in ex.adaptive_policy_decisions(64) {
                if r.action == SuggestedAction::Lower && r.status == WindowStatus::Sparse {
                    assert!(
                        r.win_pops < 4,
                        "Sparse Lower window pops must be < min_samples"
                    );
                    assert_eq!(r.cur_idx, 0);
                    assert_eq!(r.q_suggested, 4, "Sparse 空窗 Lower 建议回到初始档 4");
                    found_sparse_lower = true;
                }
            }
            found_sparse_lower
        },
    );
    assert!(
        found_sparse_lower,
        "Sparse idle window must trigger Lower via timed-wait"
    );

    poll_until(
        "snapshot settles back to initial tier",
        Duration::from_secs(3),
        || ex.adaptive_policy_snapshot().cur_idx == 0,
    );
    let snap = ex.adaptive_policy_snapshot();
    assert_eq!(snap.cur_idx, 0);
    assert_eq!(
        snap.q_suggested, 4,
        "shadow 建议降回 4，实际 sticky 参数从未改变"
    );

    for h in &handles {
        assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
    }
    let expected_total = handles.len() as u64;
    let report = ex.join();
    assert_eq!(
        report.completed_total, expected_total,
        "全部已提交任务正常完成且不丢不重"
    );
}

// T-43
#[test]
fn shadow_worker_normal_exit_and_panic_exit_both_settle_ledger() {
    let clock = TestClock::new();
    let mut p = policy(4, 1_000_000_000);
    p.min_samples = 1;
    p.q_ladder = vec![4]; // 单档阶梯：控制器恒 Hold，纯观察积分利用率
    let ex = base_builder(3, 4, 64)
        .with_clock(clock.clone())
        .adaptive_policy(p)
        .build()
        .expect("shadow build");
    let c0 = ex.class_id(0).expect("class 0");

    poll_until("3 workers alive", Duration::from_secs(3), || {
        ex.metrics_snapshot().workers_alive == 3
    });

    // 3 个 worker 各持 1 个阻塞任务（从手动时钟 t0 到 t0+0.5s 全部忙碌）
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let (started_tx, started_rx) = mpsc::channel::<usize>();
    let mut handles = Vec::new();
    for i in 0..3usize {
        let gate_job = Arc::clone(&gate);
        let tx = started_tx.clone();
        handles.push(
            ex.submit(item(c0, 0, i as u64, move |_, v| {
                tx.send(v as usize).ok();
                let (m, cv) = &*gate_job;
                let mut g = m.lock().unwrap_or_else(PoisonError::into_inner);
                while !*g {
                    let (g2, _) = cv
                        .wait_timeout(g, Duration::from_millis(50))
                        .unwrap_or_else(PoisonError::into_inner);
                    g = g2;
                }
                TaskExit::Completed(v)
            }))
            .expect("blocker submit"),
        );
    }
    for _ in 0..3 {
        started_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("all 3 workers holding inflight");
    }

    clock.advance(Duration::from_millis(500));
    {
        let mut g = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
        *g = true;
        gate.1.notify_all();
    }
    poll_until(
        "blockers finished and settled",
        Duration::from_secs(3),
        || {
            let m = ex.metrics_snapshot();
            m.pending_total == 0 && m.running_total == 0 && m.inflight_count == 0
        },
    );

    // 再推进 500ms 到整 1.0s：前 0.5s 全忙、后 0.5s 全闲 ⇒ 本窗利用率恰为 500‰
    clock.advance(Duration::from_millis(500));
    let _wake = ex
        .submit(item(c0, 0, 99, |_, v| TaskExit::Completed(v)))
        .expect("wake submit");
    poll_until("first window closed", Duration::from_secs(3), || {
        ex.adaptive_policy_decisions(16)
            .iter()
            .any(|r| r.win_index == 1 && !r.close_flush)
    });
    let first = ex
        .adaptive_policy_decisions(16)
        .into_iter()
        .find(|r| r.win_index == 1 && !r.close_flush)
        .expect("window 1 record");
    assert_eq!(first.status, WindowStatus::Valid);
    assert!(first.util_known, "利用率已知");
    assert_eq!(first.util_permille, 500, "0.5s 忙 / 1.0s 窗 ⇒ 恰 500‰");
    assert!(!ex.adaptive_policy_snapshot().util_invalid);

    // 任务闭包 panic：executor 捕获落 Panicked 终态，worker 不崩溃（crashed_workers 不增）
    let ph = ex
        .submit(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id: c0,
                cancellable: false,
            },
            handle: (),
            job: |_, ()| -> TaskExit<u64> { panic!("t43 task closure panic") },
        })
        .expect("panic task submit");
    poll_until("panicked task terminal", Duration::from_secs(3), || {
        ph.outcome() == Some(TaskOutcome::Panicked)
    });
    assert_eq!(ph.outcome(), Some(TaskOutcome::Panicked));
    let m_after_panic = ex.metrics_snapshot();
    assert_eq!(
        m_after_panic.workers_alive, 3,
        "任务 panic 被捕获，worker 仍存活"
    );
    assert_eq!(m_after_panic.crashed_workers, 0);

    // 正常 Drain 关闭：全部 worker 经 should_worker_exit 走 WorkerExitGuard 正常退出结算
    clock.advance(Duration::from_secs(2));
    assert!(ex.close(CloseMode::Drain));
    poll_until(
        "all workers exited via WorkerExitGuard",
        Duration::from_secs(5),
        || ex.metrics_snapshot().workers_alive == 0,
    );
    // 退出结算若晚于 workers_alive/inflight 扣减，会出现 busy > live 锁存 util_invalid
    assert!(
        !ex.adaptive_policy_snapshot().util_invalid,
        "正常/任务 panic 后退出全程账本积分有效、无 busy>live 虚增"
    );
    let snap_after_exit = ex.adaptive_policy_snapshot();
    assert_eq!(snap_after_exit.mode_state, AdaptiveModeState::Observing);

    let mut ex_join = ex;
    assert_eq!(
        ex_join.join_timeout(Duration::from_secs(2)),
        JoinObservation::Converged
    );
    let report = ex_join.join();
    assert_eq!(report.workers_joined, 3);
    assert_eq!(report.panicked_total, 1);
    assert_eq!(report.worker_exit_total, 0, "inflight 无孤儿记录遗留");
    for h in handles {
        assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
    }
}

// T-45
#[test]
fn shadow_public_snapshot_and_log_reads_lock_bounded_no_alloc_inside() {
    // 未配置策略但开启 feature 的 Executor：接口可读且返回零态
    let plain = base_builder(1, 4, 64).build().expect("plain build");
    assert_eq!(plain.adaptive_policy_snapshot().q_suggested, 0);
    assert!(plain.adaptive_policy_decisions(10).is_empty());
    assert_eq!(plain.adaptive_policy_log_stats(), (0, 0));
    plain.join();

    let clock = TestClock::new();
    let mut p = policy(4, 1_000_000_000);
    p.ring_cap = 4;
    p.q_ladder = vec![4];
    let ex = base_builder(1, 4, 64)
        .with_clock(clock.clone())
        .adaptive_policy(p)
        .build()
        .expect("shadow build");
    let c0 = ex.class_id(0).expect("class 0");

    // 精确推进 10 个手动时钟窗口（每次恰 1s，单 worker 顺序闭合不连跳）
    for k in 1..=10u64 {
        clock.advance(Duration::from_secs(1));
        let _h = ex
            .submit(item(c0, 0, k, |_, v| TaskExit::Completed(v)))
            .expect("wake submit");
        poll_until("window record written", Duration::from_secs(3), || {
            ex.adaptive_policy_log_stats().0 >= k
        });
    }

    assert_eq!(
        ex.adaptive_policy_log_stats(),
        (10, 6),
        "环容量 4：写 10 覆盖丢弃 6"
    );
    let snap = ex.adaptive_policy_snapshot();
    let snap_copy = snap; // Copy 语义编译期证明
    assert_eq!(snap, snap_copy);

    let all_live = ex.adaptive_policy_decisions(usize::MAX);
    assert_eq!(all_live.len(), 4);
    assert_eq!(
        all_live.iter().map(|r| r.seq).collect::<Vec<_>>(),
        vec![7, 8, 9, 10],
        "环满后按 seq 从老到新保留最新 4 条"
    );
    assert_eq!(
        all_live.iter().map(|r| r.win_index).collect::<Vec<_>>(),
        vec![7, 8, 9, 10]
    );
    assert_eq!(
        ex.adaptive_policy_decisions(2)
            .iter()
            .map(|r| r.seq)
            .collect::<Vec<_>>(),
        vec![9, 10]
    );
    assert!(ex.adaptive_policy_decisions(0).is_empty());
    assert_eq!(ex.adaptive_policy_decisions(4), all_live, "重复读结果不变");

    // 只读接口不改动任何计数或控制状态
    assert_eq!(ex.adaptive_policy_log_stats(), (10, 6));
    assert_eq!(ex.adaptive_policy_snapshot(), snap);
    assert_eq!(ex.adaptive_policy_snapshot().cur_idx, 0);

    ex.join();
}

// T-46
#[test]
fn shadow_close_flush_records_without_mutating_control_state() {
    for mode in [CloseMode::Drain, CloseMode::Cancel] {
        let clock = TestClock::new();
        let mut p = policy(4, 1_000_000_000);
        p.min_samples = 1;
        p.rise_backlog_permille = 500;
        p.ring_cap = 16;
        let ex = base_builder(1, 4, 40)
            .with_clock(clock.clone())
            .adaptive_policy(p)
            .build()
            .expect("shadow build");
        let c0 = ex.class_id(0).expect("class 0");

        // 先导任务在 t0..t0+0.6s 持 inflight；0.6s 放行后再立即把时钟推到 1.0s，
        // worker 在 t0+1.0s 闭合首窗（利用率 1000‰、净增 Growing、水位高）⇒ 必 Raise 到 cur_idx=1。
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (tx, rx) = mpsc::channel::<()>();
        let gate_job = Arc::clone(&gate);
        let h1 = ex
            .submit(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: c0,
                    cancellable: true,
                },
                handle: 1u64,
                job: move |_, v| {
                    tx.send(()).ok();
                    let (m, cv) = &*gate_job;
                    let mut g = m.lock().unwrap_or_else(PoisonError::into_inner);
                    while !*g {
                        let (g2, _) = cv
                            .wait_timeout(g, Duration::from_millis(50))
                            .unwrap_or_else(PoisonError::into_inner);
                        g = g2;
                    }
                    TaskExit::Completed(v)
                },
            })
            .expect("blocker submit");
        rx.recv_timeout(Duration::from_secs(3))
            .expect("blocker started");

        let mut rest = Vec::new();
        for i in 2..=30u64 {
            rest.push(
                ex.submit(item(c0, 0, i, |_, v| {
                    std::thread::sleep(Duration::from_millis(30));
                    TaskExit::Completed(v)
                }))
                .expect("queued task"),
            );
        }
        clock.advance(Duration::from_millis(600));
        {
            let mut g = gate.0.lock().unwrap_or_else(PoisonError::into_inner);
            *g = true;
            gate.1.notify_all();
        }
        clock.advance(Duration::from_millis(400));
        let _wake = ex
            .submit(item(c0, 0, 31, |_, v| {
                std::thread::sleep(Duration::from_millis(30));
                TaskExit::Completed(v)
            }))
            .expect("wake submit");

        poll_until(
            "shadow suggestion raised before close",
            Duration::from_secs(3),
            || ex.adaptive_policy_snapshot().cur_idx > 0,
        );
        let before = ex.adaptive_policy_snapshot();
        assert_eq!(before.cur_idx, 1);
        assert_eq!(before.q_suggested, 8);
        assert!(before.up_streak == 0 && before.down_streak == 0);
        let total_before_close = ex.adaptive_policy_log_stats().0;

        // close 同步在 sched_mu 内落唯一一条 close_flush 记录
        assert!(ex.close(mode));
        let after = ex.adaptive_policy_snapshot();
        assert_eq!(
            after, before,
            "close_flush 不得改变 cur_idx/q_suggested/streak/cooldown/epoch/mode"
        );
        let recs = ex.adaptive_policy_decisions(16);
        let last = recs.last().expect("close_flush record present");
        assert!(last.close_flush, "收尾窗 close_flush == true");
        assert_eq!(last.action, SuggestedAction::Hold);
        assert_eq!(last.reason, DecisionReason::CloseFlush);
        assert_eq!(usize::from(last.cur_idx), before.cur_idx);
        assert_eq!(last.q_suggested, before.q_suggested);
        let stats_after_close = ex.adaptive_policy_log_stats();
        assert_eq!(stats_after_close.0, total_before_close + 1);

        // 收尾后 worker 退出期间不再新建任何窗口（即使 Drain 还要跑完在队任务）
        let mut ex_join = ex;
        assert_eq!(
            ex_join.join_timeout(Duration::from_secs(5)),
            JoinObservation::Converged
        );
        assert_eq!(
            ex_join.adaptive_policy_log_stats(),
            stats_after_close,
            "关闭后 worker 不再新建窗口、日志统计不变"
        );
        let report = ex_join.join();
        assert_eq!(report.workers_joined, 1);
        drop((h1, rest));
    }
}
