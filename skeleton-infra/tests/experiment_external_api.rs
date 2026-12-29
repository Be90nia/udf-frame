//! F9 外部 crate 视角集成测试（只使用 `skeleton_infra::` 公开导出项，禁访问 `pub(crate)`）。
//! `required-features = ["experiment-policy"]` 由 `Cargo.toml` `[[test]]` 门禁声明。

use std::mem::size_of;
use std::time::{Duration, Instant};

use skeleton_infra::tiered_basin::{
    CloseMode, StickyMode, SubmitItem, SubmitOptions, TaskExit, TaskOutcome, WaitOutcome,
};
use skeleton_infra::tiered_basin::experiment::{
    DLedgerAuditReport, ExperimentBuildError, ExperimentBuilder, ExperimentExecutor,
    ExperimentJoinReport, ExperimentMemoryReport, ExperimentMetrics, ExperimentPolicyConfig,
    ExperimentTaskHandle, GateStats, SvcPool, SvcPoolConfig, SvcPoolMetrics, TopologyKind,
};

/// 与默认 feature 面 `tests/task_outcome_exhaustive_default.rs` 冻结值一致（5 个无字段变体 = 1 字节）。
const EXPECTED_SIZE_OF_TASK_OUTCOME: usize = 1;

/// 5 臂穷尽 `match`（绝不带 `_` 通配臂）：`TaskOutcome` 若新增第 6 变体将在此直接编译失败。
fn exhaustive_task_outcome_tag(outcome: TaskOutcome) -> u8 {
    match outcome {
        TaskOutcome::Completed => 0,
        TaskOutcome::CancelledBeforeStart => 1,
        TaskOutcome::CancelledCooperative => 2,
        TaskOutcome::Panicked => 3,
        TaskOutcome::WorkerExit => 4,
    }
}

/// 对句柄终态解包后的 `TaskOutcome` 做无通配 5 臂 `match` 并返回判别 tag。
fn match_handle_outcome_five_arms(outcome: Option<TaskOutcome>) -> u8 {
    let unwrapped = match outcome {
        Some(o) => o,
        None => panic!("task handle outcome must be terminal Some(..) after drain/join"),
    };
    match unwrapped {
        TaskOutcome::Completed => 10,
        TaskOutcome::CancelledBeforeStart => 11,
        TaskOutcome::CancelledCooperative => 12,
        TaskOutcome::Panicked => 13,
        TaskOutcome::WorkerExit => 14,
    }
}

/// F9（experiment-policy 与 --all-features 面）：公共 `TaskOutcome` 5 变体穷尽 `match` + `handle.outcome()` 实测。
/// 依赖 `I-topo` 的 `ExperimentExecutor` 真实实现，合入后由 PM 在两面运行。
#[test]
fn f9_experiment_policy_face_exhaustive_five_arm_match() {
    let tags = [
        exhaustive_task_outcome_tag(TaskOutcome::Completed),
        exhaustive_task_outcome_tag(TaskOutcome::CancelledBeforeStart),
        exhaustive_task_outcome_tag(TaskOutcome::CancelledCooperative),
        exhaustive_task_outcome_tag(TaskOutcome::Panicked),
        exhaustive_task_outcome_tag(TaskOutcome::WorkerExit),
    ];
    assert_eq!(tags, [0, 1, 2, 3, 4]);
    for i in 0..tags.len() {
        for j in (i + 1)..tags.len() {
            assert_ne!(tags[i], tags[j], "TaskOutcome tags must be pairwise distinct");
        }
    }
    let size = size_of::<TaskOutcome>();
    println!("SIZE_OF_TASK_OUTCOME={size}");
    assert_eq!(size, EXPECTED_SIZE_OF_TASK_OUTCOME);

    let exec = ExperimentExecutor::builder(4, 4)
        .worker_count(2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(64))
        .max_pending_tasks(4096)
        .metadata_budget(64 * 1024 * 1024)
        .requires_downstream_classes(vec![false, false, false, false])
        .build()
        .expect("build external F9 executor");
    let class_id = exec.class_id(0).expect("class 0 registered");
    let handle: ExperimentTaskHandle<()> = exec
        .submit(SubmitItem {
            options: SubmitOptions { weight_tier: 0, class_id, cancellable: true },
            handle: (),
            job: |_ct, _h| TaskExit::Completed(()),
        })
        .expect("submit external F9 task accepted");

    let deadline = Instant::now() + Duration::from_secs(5);
    while handle.outcome().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    let tag = match_handle_outcome_five_arms(handle.outcome());
    assert_eq!(tag, 10, "normal closure returning () must settle TaskOutcome::Completed");
    assert_eq!(handle.outcome(), Some(TaskOutcome::Completed));

    assert!(exec.close(CloseMode::Drain));
    let report = exec.join();
    assert_eq!(report.five_outcome_sum(), report.admitted_total);
}

/// F9 §12.3-5：外部 builder 面两入口、全 5 `TopologyKind` 短 CPU 任务运行与全部链式旋钮编译可用。
/// 依赖 `I-topo` 的 `ExperimentExecutor` / `ExperimentBuilder` 真实实现，合入后由 PM 运行。
#[test]
fn f9_builder_surface_compile_and_basic_run() {
    let all_topologies = [TopologyKind::S, TopologyKind::O, TopologyKind::H, TopologyKind::GPoc, TopologyKind::GWin];
    let short_policy = ExperimentPolicyConfig {
        sticky: true,
        tier_highest: true,
        preserve_on_floor: false,
        q_limit: 64,
        sticky_q_bounded: true,
        t_limit: Duration::from_millis(50),
        fairness_cap: Some(64),
        clock_check_interval: 16,
        c_enabled: false,
        static_window_n: 2,
    };

    // 额外链式配置变体编译检查：BoundedStickyImmersion + fairness None + p_park / initial_queue_capacity。
    let extra_chain: ExperimentBuilder = ExperimentBuilder::new(4, 4)
        .worker_count(4)
        .metadata_budget(32 * 1024 * 1024)
        .max_pending_tasks(8192)
        .initial_queue_capacity_per_bucket(32)
        .p_park(4)
        .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 16, max_slice_t: Duration::from_millis(5) })
        .fairness_dispatch_cap(None)
        .requires_downstream_classes(vec![false, true, false, true]);
    let extra_exec = extra_chain.topology(TopologyKind::GPoc).policy(short_policy).build();
    assert!(extra_exec.is_ok(), "extra chained builder surface must build: {:?}", extra_exec.err());
    if let Ok(e) = extra_exec {
        assert!(e.close(CloseMode::Drain));
        let r = e.join();
        assert_eq!(r.five_outcome_sum(), r.admitted_total);
    }

    // 两入口：ExperimentBuilder::new 与 ExperimentExecutor::builder 各自覆盖全部 5 个拓扑。
    for use_executor_entry in [false, true] {
        for topo in all_topologies {
            let builder: ExperimentBuilder = if use_executor_entry {
                ExperimentExecutor::builder(4, 4)
            } else {
                ExperimentBuilder::new(4, 4)
            };
            let policy = ExperimentPolicyConfig { static_window_n: 4, ..short_policy };
            let exec = builder
                .topology(topo)
                .policy(policy)
                .worker_count(4)
                .metadata_budget(64 * 1024 * 1024)
                .max_pending_tasks(4096)
                .sticky_mode(StickyMode::StickyFIFO)
                .fairness_dispatch_cap(Some(64))
                .requires_downstream_classes(vec![false, false, false, false])
                .build()
                .expect("valid builder config for all TopologyKind variants");
            assert_eq!(exec.topology(), topo, "executor topology accessor roundtrip");
            assert_eq!(topo.as_str().len() > 0, true);

            let class_id = exec.class_id(0).expect("class 0 id");
            let mut handles = Vec::with_capacity(10);
            for i in 0..10u64 {
                let h = exec
                    .submit(SubmitItem {
                        options: SubmitOptions { weight_tier: (i % 4) as u8, class_id, cancellable: true },
                        handle: i,
                        job: |_ct, seed: u64| {
                            std::hint::black_box(seed.wrapping_mul(0x517cc1b727220a95));
                            TaskExit::Completed(seed + 1)
                        },
                    })
                    .expect("10-task smoke submit accepted");
                handles.push(h);
            }
            for h in &handles {
                let out = h.wait_timeout(Duration::from_secs(5));
                assert!(matches!(out, WaitOutcome::Completed(_)), "short CPU task must complete, got {out:?}");
            }
            assert!(exec.close(CloseMode::Drain), "close(Drain) linearizes once");
            let report: ExperimentJoinReport = exec.join();
            assert_eq!(report.admitted_total, 10);
            assert_eq!(report.completed_total, 10);
            assert_eq!(report.five_outcome_sum(), report.admitted_total, "five_outcome_sum == admitted_total");
        }
    }
}

/// F9：公共 `TaskOutcome` `size_of` 与默认面常量一致；公开类型集合不含私有符号（负编译由 Python 门覆盖）。
#[test]
fn f9_public_task_outcome_size_and_no_public_sim_types() {
    let size = size_of::<TaskOutcome>();
    println!("SIZE_OF_TASK_OUTCOME={size}");
    assert_eq!(size, EXPECTED_SIZE_OF_TASK_OUTCOME, "TaskOutcome layout must match default face");
    assert_eq!(size, 1, "5 fieldless variants occupy exactly 1 byte");
    assert!(size_of::<Option<TaskOutcome>>() <= 2);

    let tags = [
        exhaustive_task_outcome_tag(TaskOutcome::Completed),
        exhaustive_task_outcome_tag(TaskOutcome::CancelledBeforeStart),
        exhaustive_task_outcome_tag(TaskOutcome::CancelledCooperative),
        exhaustive_task_outcome_tag(TaskOutcome::Panicked),
        exhaustive_task_outcome_tag(TaskOutcome::WorkerExit),
    ];
    assert_eq!(tags, [0, 1, 2, 3, 4]);

    // 公开导出类型在 experiment-policy 外部视角全部可命名、可求大小（不触发执行器构造）。
    assert!(size_of::<ExperimentBuilder>() > 0);
    assert!(size_of::<ExperimentExecutor>() > 0);
    assert!(size_of::<ExperimentTaskHandle<()>>() > 0);
    assert!(size_of::<ExperimentMetrics>() > 0);
    assert!(size_of::<ExperimentMemoryReport>() > 0);
    assert!(size_of::<SvcPool>() > 0);
    assert!(size_of::<SvcPoolConfig>() > 0);
    assert!(size_of::<SvcPoolMetrics>() > 0);
    assert!(size_of::<DLedgerAuditReport>() > 0);
}

/// 非执行器纯公开类型面（本地可跑）：`TopologyKind::as_str()`、`ExperimentPolicyConfig`、`ExperimentJoinReport`。
#[test]
fn f9_public_types_and_topology_names_pure() {
    assert_eq!(TopologyKind::GPoc.as_str(), "G_PoC");
    assert_eq!(TopologyKind::GWin.as_str(), "G-win");
    assert_eq!(TopologyKind::S.as_str(), "S");
    assert_eq!(TopologyKind::O.as_str(), "O");
    assert_eq!(TopologyKind::H.as_str(), "H");
    let names = [
        TopologyKind::GPoc.as_str(),
        TopologyKind::GWin.as_str(),
        TopologyKind::S.as_str(),
        TopologyKind::O.as_str(),
        TopologyKind::H.as_str(),
    ];
    for i in 0..names.len() {
        for j in (i + 1)..names.len() {
            assert_ne!(names[i], names[j]);
        }
    }

    let policy = ExperimentPolicyConfig {
        sticky: true,
        tier_highest: false,
        preserve_on_floor: true,
        q_limit: 32,
        sticky_q_bounded: false,
        t_limit: Duration::from_millis(25),
        fairness_cap: None,
        clock_check_interval: 16,
        c_enabled: true,
        static_window_n: 6,
    };
    assert_eq!(policy.q_limit, 32);
    assert!(policy.c_enabled);
    assert_eq!(policy.clock_check_interval, 16);

    let report = ExperimentJoinReport {
        workers_joined: 4,
        admitted_total: 100,
        completed_total: 90,
        cancelled_before_start_total: 4,
        cancelled_cooperative_total: 3,
        panicked_total: 2,
        worker_exit_total: 1,
    };
    assert_eq!(report.five_outcome_sum(), 100);
    assert_eq!(report.five_outcome_sum(), report.admitted_total);

    let err = ExperimentBuildError::InvalidWorkerCount { got: 0, max: 64 };
    assert_eq!(err, ExperimentBuildError::InvalidWorkerCount { got: 0, max: 64 });
    assert!(!format!("{err:?}").is_empty());
    assert_eq!(GateStats::default().active_inflight, 0);
    assert_eq!(SvcPoolMetrics::default().busy_slots, 0);
}
