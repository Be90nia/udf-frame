//! ADP-B 主动粘滞调节外部集成测试（仅公开 API；有界条件轮询，不赌固定 sleep 时长）。
//!
//! 契约要求不改 `Cargo.toml`（不加 `[[test]] required-features`），而 `tiered_basin`
//! 模块由 `class-basin` 门控、`adaptive-policy` 单开不附带 `class-basin`，故本文件用
//! 双 feature 内联门控：单开 `adaptive-policy` 时干净编译 0 测，开齐两者时全量执行。
#![cfg(all(feature = "adaptive-policy", feature = "class-basin"))]

use std::time::{Duration, Instant};

use skeleton_infra::tiered_basin::{
    AdaptiveQControlConfig, AdaptiveQControlStats, ClosePoolPolicy, ConfigError, Executor,
    ExecutorBuilder, ExecutorMode, StickyMode, SubmitItem, SubmitOptions, TaskExit, TaskOutcome,
    TieredBasinAdaptivePolicy, WaitOutcome,
};

const Q_BASE: u32 = 4;

fn ladder() -> Vec<u32> {
    vec![Q_BASE, Q_BASE * 2, Q_BASE * 4, Q_BASE * 8]
}

fn base_builder(workers: usize) -> ExecutorBuilder {
    Executor::builder(4, 2)
        .sticky_mode(StickyMode::BoundedStickyImmersion {
            max_batch_q: Q_BASE,
            max_slice_t: Duration::from_millis(50),
        })
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(workers)
        .max_pending_tasks(8192)
}

fn shadow_policy() -> TieredBasinAdaptivePolicy {
    TieredBasinAdaptivePolicy {
        q_ladder: ladder(),
        window_ns: 20_000_000,
        min_samples: 4,
        rise_backlog_permille: 600,
        down_backlog_permille: 200,
        min_idle_ratio_permille: 800,
        rise_streak: 2,
        down_streak: 2,
        cooldown_windows: 1,
        switch_budget_per_epoch: 4,
        epoch_windows: 64,
        ring_cap: 64,
    }
}

fn poll_until(what: &str, timeout: Duration, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while !cond() {
        assert!(Instant::now() < deadline, "bounded poll timed out: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn item(
    class_id: skeleton_infra::tiered_basin::ClassId,
    tier: u8,
    spin: u32,
) -> SubmitItem<
    (),
    impl FnOnce(skeleton_infra::tiered_basin::CancelToken, ()) -> TaskExit<u64> + 'static,
> {
    SubmitItem {
        options: SubmitOptions {
            weight_tier: tier,
            class_id,
            cancellable: true,
        },
        handle: (),
        job: move |_, ()| {
            let mut acc = 0u64;
            for i in 0..spin {
                acc = acc.wrapping_add(u64::from(i) ^ 0x9E37);
            }
            TaskExit::Completed(acc)
        },
    }
}

fn assert_zero_adpb_except_q(stats: AdaptiveQControlStats, q: u32) {
    assert_eq!(stats.q_limit, q);
    assert_eq!(stats.cur_idx, 0);
    assert_eq!(stats.windows_total, 0);
    assert_eq!(stats.probe_started, 0);
    assert_eq!(stats.probe_committed, 0);
    assert_eq!(stats.probe_rolled_back, 0);
    assert_eq!(stats.pressure_downs, 0);
    assert_eq!(stats.redline_drops, 0);
    assert_eq!(stats.fallbacks, 0);
}

#[test]
fn adpb_validation_matrix_and_default_off_stats() {
    let plain = base_builder(2).build().expect("plain build");
    assert_zero_adpb_except_q(plain.adaptive_q_control_stats(), Q_BASE);
    plain.join();

    let only_a = base_builder(2)
        .adaptive_policy(shadow_policy())
        .build()
        .expect("ADP-A only build");
    assert_zero_adpb_except_q(only_a.adaptive_q_control_stats(), Q_BASE);
    only_a.join();

    let cfg = || AdaptiveQControlConfig::new(ladder());

    // StickyFIFO → RequiresBoundedSticky → InvalidStickyBatch
    let err = base_builder(2)
        .sticky_mode(StickyMode::StickyFIFO)
        .adaptive_q_control(cfg())
        .build()
        .err();
    assert_eq!(err, Some(ConfigError::InvalidStickyBatch));

    // fairness_dispatch_cap(None) → RequiresFairnessCap → InvalidFairnessCap
    let err = base_builder(2)
        .fairness_dispatch_cap(None)
        .adaptive_q_control(cfg())
        .build()
        .err();
    assert_eq!(err, Some(ConfigError::InvalidFairnessCap));

    // 非递增 ladder → InvalidStickyBatch
    for bad_ladder in [vec![4, 12, 8], vec![4, 8, 8]] {
        let err = base_builder(2)
            .adaptive_q_control(AdaptiveQControlConfig::new(bad_ladder))
            .build()
            .err();
        assert_eq!(err, Some(ConfigError::InvalidStickyBatch));
    }

    // q_ladder[0] != max_batch_q → InvalidStickyBatch
    let err = base_builder(2)
        .adaptive_q_control(AdaptiveQControlConfig::new(vec![2, 8, 16]))
        .build()
        .err();
    assert_eq!(err, Some(ConfigError::InvalidStickyBatch));

    // q 超 max_batch_q*64 → InvalidStickyBatch
    let err = base_builder(2)
        .adaptive_q_control(AdaptiveQControlConfig::new(vec![Q_BASE, Q_BASE * 64 + 1]))
        .build()
        .err();
    assert_eq!(err, Some(ConfigError::InvalidStickyBatch));

    // ladder 长度 < 2 → InvalidStickyBatch
    let err = base_builder(2)
        .adaptive_q_control(AdaptiveQControlConfig::new(vec![Q_BASE]))
        .build()
        .err();
    assert_eq!(err, Some(ConfigError::InvalidStickyBatch));

    // 非阶梯类数值域错误 → InvalidAutoTierConfig（与 ADP-A 完全同一映射）
    let mut budget_bad = cfg();
    budget_bad.switch_budget_per_epoch = 1;
    let err = base_builder(2).adaptive_q_control(budget_bad).build().err();
    assert_eq!(err, Some(ConfigError::InvalidAutoTierConfig));

    // legacy DynamicTierPlugin → ConflictWithLegacy → InvalidAutoTierConfig
    #[allow(deprecated)]
    let legacy = Executor::builder(4, 4)
        .mode(ExecutorMode::DynamicTierPlugin {
            cfg: skeleton_infra::tiered_basin::AutoTierConfig::default(),
        })
        .sticky_mode(StickyMode::BoundedStickyImmersion {
            max_batch_q: Q_BASE,
            max_slice_t: Duration::from_millis(50),
        })
        .fairness_dispatch_cap(Some(16))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .adaptive_q_control(cfg())
        .build()
        .err();
    assert_eq!(legacy, Some(ConfigError::InvalidAutoTierConfig));
}

#[test]
fn adpb_off_and_adp_a_only_keep_static_q_and_adp_b_only_leaves_shadow_zero() {
    // A. 不配 ADP-B（静态 / 只配 ADP-A）跑负载：q_limit 恒等于静态 max_batch_q，ADP-B 计数全 0。
    for with_adp_a in [false, true] {
        let builder = base_builder(4);
        let ex = if with_adp_a {
            builder.adaptive_policy(shadow_policy())
        } else {
            builder
        }
        .build()
        .expect("build without ADP-B");

        let mut handles = Vec::with_capacity(800);
        for i in 0..800usize {
            let c = ex.class_id((i % 4) as u32).expect("class");
            handles.push(ex.submit(item(c, (i % 2) as u8, 300)).expect("submit"));
        }
        for h in &handles {
            assert!(matches!(
                h.wait_timeout(Duration::from_secs(10)),
                WaitOutcome::Completed(_)
            ));
            assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
        }
        assert_eq!(ex.metrics_snapshot().completed_total, 800);
        assert_zero_adpb_except_q(ex.adaptive_q_control_stats(), Q_BASE);
        ex.join();
    }

    // B. 只配 ADP-B：窗口正常推进，但 ADP-A shadow 快照 / 日志保持全零默认。
    let ladder_cfg = ladder();
    let mut q_cfg = AdaptiveQControlConfig::new(ladder_cfg.clone());
    q_cfg.window_ns = 20_000_000;
    let ex = base_builder(4)
        .adaptive_q_control(q_cfg)
        .build()
        .expect("ADP-B only build");

    let mut handles = Vec::new();
    for i in 0..2_000usize {
        let c = ex.class_id((i % 4) as u32).expect("class");
        handles.push(ex.submit(item(c, 0, 2_000)).expect("submit"));
    }
    poll_until("ADP-B windows close", Duration::from_secs(15), || {
        ex.adaptive_q_control_stats().windows_total >= 3
    });
    let s = ex.adaptive_q_control_stats();
    assert!(s.windows_total >= 3);
    assert_eq!(
        ladder_cfg[s.cur_idx], s.q_limit,
        "q_limit must be the current ladder entry"
    );
    assert_eq!(ex.adaptive_policy_snapshot().q_suggested, 0);
    assert_eq!(ex.adaptive_policy_log_stats(), (0, 0));
    assert!(ex.adaptive_policy_decisions(64).is_empty());

    for h in &handles {
        assert!(matches!(
            h.wait_timeout(Duration::from_secs(10)),
            WaitOutcome::Completed(_)
        ));
        assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
    }
    assert_eq!(ex.metrics_snapshot().completed_total, 2_000);
    ex.join();
}

#[test]
fn adpb_idle_windows_and_mechanism_exercise_with_task_conservation() {
    // W=4 workers, K=4 classes；fairness_cap=1 拉高跨类最老 Ready 抽样的切盆频率，
    // 使多类活跃下换盆率跨过 250‰ q 绑定门且各类吞吐均衡（不触发误判压力），稳定启动试次。
    let mut q_cfg = AdaptiveQControlConfig::new(ladder());
    q_cfg.window_ns = 20_000_000;
    q_cfg.min_samples = 4;
    q_cfg.cooldown_valid_windows = 1;
    q_cfg.min_dwell_valid_windows = 1;
    q_cfg.probe_gap_base_windows = 2;
    q_cfg.probe_gap_jitter_windows = 2;

    let ex = base_builder(4)
        .fairness_dispatch_cap(Some(1))
        .adaptive_q_control(q_cfg)
        .build()
        .expect("ADP-B mechanism build");

    // 1. 零新提交下 worker timed-wait 也能闭合空闲窗，且 ADP-B 求值器被调用（windows_total 只在求值器内累加）。
    let idle_w0 = ex.adaptive_q_control_stats().windows_total;
    poll_until(
        "worker timed-wait closes idle ADP-B windows with no submissions",
        Duration::from_secs(5),
        || ex.adaptive_q_control_stats().windows_total >= idle_w0 + 2,
    );

    // 2. 多类波次负载驱动真实调节动作，q_limit 必须真实离开初始 max_batch_q，全部任务守恒 Completed。
    let mut handles = Vec::new();
    let mut submitted = 0u64;
    let mut saw_non_base_q = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let mut wave = Vec::with_capacity(600);
        for i in 0..600usize {
            let c = ex.class_id((i % 4) as u32).expect("class");
            wave.push(
                ex.submit(item(c, (i % 2) as u8, 4_000))
                    .expect("submit wave"),
            );
        }
        submitted += wave.len() as u64;
        handles.extend(wave);

        let round_deadline = (Instant::now() + Duration::from_millis(500)).min(deadline);
        while Instant::now() < round_deadline {
            let s = ex.adaptive_q_control_stats();
            if s.q_limit != Q_BASE {
                saw_non_base_q = true;
            }
            if saw_non_base_q && s.probe_started + s.pressure_downs + s.redline_drops > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let s = ex.adaptive_q_control_stats();
        if s.q_limit != Q_BASE {
            saw_non_base_q = true;
        }
        if saw_non_base_q && s.probe_started + s.pressure_downs + s.redline_drops > 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no ADP-B action/q_limit departure within 15s: {s:?}"
        );
    }

    let stats = ex.adaptive_q_control_stats();
    assert!(stats.windows_total > 0, "windows_total must advance");
    assert!(
        stats.pressure_downs + stats.redline_drops + stats.probe_started > 0,
        "at least one control action must fire: {stats:?}"
    );
    assert!(
        saw_non_base_q,
        "q_limit must actually leave initial max_batch_q under load (not just stay on ladder)"
    );
    assert!(ladder().contains(&stats.q_limit));

    // 计数守恒 + 每个任务真实终态 Completed（有界轮询，上限 15s）
    poll_until(
        "all submitted tasks complete",
        Duration::from_secs(15),
        || ex.metrics_snapshot().completed_total == submitted,
    );
    let m = ex.metrics_snapshot();
    assert_eq!(m.completed_total, submitted);
    assert_eq!(m.pending_total, 0);
    assert_eq!(m.running_total, 0);
    for h in &handles {
        assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
        assert!(matches!(
            h.wait_timeout(Duration::from_secs(2)),
            WaitOutcome::Completed(_)
        ));
    }
    assert_eq!(ex.adaptive_policy_snapshot().q_suggested, 0);
    assert_eq!(ex.adaptive_policy_log_stats(), (0, 0));

    ex.join();
}

#[test]
fn adpb_only_cancel_storm_never_trips_backlog_debug_assert() {
    // ADP-B-only 不维护 win_arrivals / ledger：3ms 高频闭窗 + 大量提交/取消/批提交交错，
    // debug_assertions 下若误跑 ADP-A 的 backlog_now == start + arrivals - pops 断言必 panic。
    let mut q_cfg = AdaptiveQControlConfig::new(ladder());
    q_cfg.window_ns = 3_000_000;
    q_cfg.min_samples = 2;
    let ex = base_builder(4)
        .adaptive_q_control(q_cfg)
        .build()
        .expect("ADP-B-only cancel storm build");

    let mut all_handles = Vec::new();
    let mut submitted = 0u64;
    let mut wave_idx = 0u64;

    while submitted < 3_000u64 {
        wave_idx += 1;
        for k in 0..80usize {
            let c = ex
                .class_id(((submitted as usize + k) % 4) as u32)
                .expect("class");
            let spin = if k % 7 == 0 { 40_000 } else { 400 };
            let h = ex.submit(item(c, 0, spin)).expect("submit single");
            if !k.is_multiple_of(3) {
                h.request_cancel();
            }
            all_handles.push(h);
            submitted += 1;
        }
        let c_batch = ex.class_id((wave_idx % 4) as u32).expect("batch class");
        let batch_items = (0..32usize)
            .map(|k| item(c_batch, 0, 800 + k as u32))
            .collect();
        let receipt = ex.submit_batch(batch_items).expect("submit batch");
        for h in receipt.handles {
            if wave_idx.is_multiple_of(2) {
                h.request_cancel();
            }
            all_handles.push(h);
            submitted += 1;
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    for h in &all_handles {
        let w = h.wait_timeout(Duration::from_secs(15));
        assert!(
            !matches!(w, WaitOutcome::TimedOut),
            "every task must reach a real terminal outcome"
        );
        assert!(h.outcome().is_some(), "TaskOutcome must be written");
    }

    let m = ex.metrics_snapshot();
    assert_eq!(m.pending_total, 0);
    assert_eq!(m.running_total, 0);
    assert_eq!(m.inflight_count, 0);
    assert_eq!(m.panicked_total, 0, "no task panic allowed");
    assert_eq!(m.worker_exit_total, 0, "no unexpected worker exit");
    assert_eq!(
        m.completed_total + m.cancelled_before_start_total + m.cancelled_coop_total,
        submitted,
        "terminal outcome conservation"
    );
    assert_eq!(
        m.completed_total + m.cancelled_coop_total + m.cancelled_before_start_total,
        all_handles.len() as u64
    );

    let s = ex.adaptive_q_control_stats();
    assert!(
        s.windows_total >= 5,
        "storm must have closed multiple ADP-B windows: {s:?}"
    );

    ex.join();
}
