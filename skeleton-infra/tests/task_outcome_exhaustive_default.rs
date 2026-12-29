//! F9: public `TaskOutcome` stays exhaustive 5-variant and unchanged on the default face.

use std::time::{Duration, Instant};

use skeleton_infra::tiered_basin::{
    CloseMode, ClosePoolPolicy, Executor, StickyMode, SubmitItem, SubmitOptions, TaskExit,
    TaskOutcome,
};

fn exhaustive_tag(outcome: TaskOutcome) -> u8 {
    match outcome {
        TaskOutcome::Completed => 0,
        TaskOutcome::CancelledBeforeStart => 1,
        TaskOutcome::CancelledCooperative => 2,
        TaskOutcome::Panicked => 3,
        TaskOutcome::WorkerExit => 4,
    }
}

#[test]
fn f9_default_face_exhaustive_five_arm_match_and_size_of() {
    let tags = [
        exhaustive_tag(TaskOutcome::Completed),
        exhaustive_tag(TaskOutcome::CancelledBeforeStart),
        exhaustive_tag(TaskOutcome::CancelledCooperative),
        exhaustive_tag(TaskOutcome::Panicked),
        exhaustive_tag(TaskOutcome::WorkerExit),
    ];
    assert_eq!(tags, [0, 1, 2, 3, 4]);
    for i in 0..tags.len() {
        for j in i + 1..tags.len() {
            assert_ne!(tags[i], tags[j], "discriminants must be pairwise distinct");
        }
    }

    let size = std::mem::size_of::<TaskOutcome>();
    println!("SIZE_OF_TASK_OUTCOME={size}");
    assert_eq!(size, 1, "5 fieldless variants must occupy 1 byte");

    let exec = Executor::builder(4, 4)
        .worker_count(2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(None)
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .build()
        .expect("valid MainDefault-style builder config");
    let class_id = exec.class_id(0).expect("class 0 registered");
    let handle = exec
        .submit(SubmitItem {
            options: SubmitOptions {
                weight_tier: 0,
                class_id,
                cancellable: true,
            },
            handle: (),
            job: |_ct, _h| TaskExit::Completed(()),
        })
        .expect("submit accepted");

    let deadline = Instant::now() + Duration::from_secs(5);
    while handle.outcome().is_none() && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(handle.outcome(), Some(TaskOutcome::Completed));
    assert!(exec.close(CloseMode::Drain));
}
