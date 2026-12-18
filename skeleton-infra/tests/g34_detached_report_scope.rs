#![cfg(feature = "tokio")]
//! G34-D3 detached 报告范围回归：`ShutdownReport` 只覆盖 tracked 生命周期集；
//! 脱管任务在报告之外（shutdown 不 abort、不等待、不入任何桶）。锚定「
//! `still_running == 0` 不代表 executor 全局静止」的边界——detached 任务在
//! shutdown 报告返回后仍运行至完成，由调用方持有的 `JoinHandle` 独立 teardown。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use skeleton_infra::fx::{FxScope, ShutdownReport};

/// tracked 面空集 + detached 在途：shutdown 报告全零桶（detached 不入账），
/// detached 继续运行，调用方 join = 独立 teardown。
#[tokio::test]
async fn shutdown_report_excludes_detached_tasks() {
    let started = Arc::new(AtomicBool::new(false));
    let release = Arc::new(tokio::sync::Notify::new());
    let finished = Arc::new(AtomicBool::new(false));

    let scope = FxScope::new();
    let (started_t, finished_t, release_t) = (
        Arc::clone(&started),
        Arc::clone(&finished),
        Arc::clone(&release),
    );
    let handle = scope
        .spawn_detached(async move {
            started_t.store(true, Ordering::Release);
            release_t.notified().await;
            finished_t.store(true, Ordering::Release);
        })
        .expect("detached 准入");
    while !started.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }

    // 报告范围断言：tracked 面空 ⇒ 全桶零（含 still_running）——detached 在途
    // 不改变任何读数（若被纳入，still_running/timed_out 必非零）。
    //（ShutdownReport #[non_exhaustive] ⇒ 跨 crate 禁 struct literal，逐字段断言。）
    let report: ShutdownReport = scope.shutdown().await;
    assert_eq!(report.completed, 0, "detached 不入报告：completed 零");
    assert_eq!(report.cancelled, 0, "detached 不入报告：cancelled 零");
    assert!(report.panicked.is_empty(), "detached 不入报告：panicked 空");
    assert_eq!(report.failed, 0, "detached 不入报告：failed 零");
    assert_eq!(report.timed_out, 0, "detached 不入报告：timed_out 零");
    assert_eq!(report.still_running, 0, "still_running 不含 detached");
    assert!(!report.drain_interrupted);
    assert!(!handle.is_finished(), "shutdown 不等待 detached");

    // detached 继续运行至完成（报告返回 ≠ executor 静止）；调用方 join 收尾。
    assert!(
        !finished.load(Ordering::Acquire),
        "shutdown 后 detached 仍在途"
    );
    release.notify_one();
    handle.await.expect("detached 任务由调用方独立 teardown");
    assert!(finished.load(Ordering::Acquire));
}

/// detached 不影响 tracked 面的账目对照：同一 scope 内 tracked 任务 panic 入
/// 报告桶，detached 任务 panic **不**入桶（双重归属分离）。
#[tokio::test]
async fn detached_panics_stay_out_of_the_report() {
    let started = Arc::new(AtomicBool::new(false));
    let scope = FxScope::new();
    let started_t = Arc::clone(&started);
    let _detached = scope
        .spawn_detached(async move {
            started_t.store(true, Ordering::Release);
            std::future::pending::<()>().await; // 永挂：若被纳入报告必现 still_running
        })
        .expect("detached 准入");
    while !started.load(Ordering::Acquire) {
        tokio::task::yield_now().await;
    }

    let tracked = scope
        .spawn_tracked(async { panic!("boom-tracked") })
        .unwrap();
    drop(tracked); // 句柄丢：panic 只能从集合/报告面收
    // 有界等 panic 任务体终局（未 poll 的任务被 abort = 免运行即撤，panic 不会
    // 发生 ⇒ 必须先等终局再 shutdown，否则报告收不到 panicked 桶）。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while scope.in_flight() != 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "panic 任务未终局（in_flight 未归零）"
        );
        tokio::task::yield_now().await;
    }
    let report = scope.shutdown().await;
    assert_eq!(
        report.panicked,
        vec!["boom-tracked".to_owned()],
        "tracked panic 入报告桶"
    );
    assert_eq!(
        report.still_running, 0,
        "永挂的 detached 不计入 still_running（报告范围外）"
    );
    assert_eq!(scope.in_flight(), 0, "in_flight 不含 detached");
    // _detached 句柄随测试结束 drop（tokio abort 该 detached）；scope Drop
    // 不等它——teardown 责任在调用方（此处即测试本体）。
}

/// 停机三段（close→cancel→abort→drain）与 detached 无关的对照：close 后
/// detached 拒新（闸关覆盖一切 spawn 口），但在途 detached 不被 drain 等待。
#[tokio::test]
async fn closed_gate_rejects_detached_but_inflight_detached_is_not_drained() {
    let scope = FxScope::new();
    let handle = scope
        .spawn_detached(async {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        })
        .expect("detached 准入");
    scope.close();
    assert!(
        scope.spawn_detached(async {}).is_err(),
        "闸关后 detached 口同样拒新（accepting 闸覆盖一切 spawn 口）"
    );
    // 空 tracked 面 ⇒ shutdown 即刻返回（不等在途 detached）。
    let report = scope.shutdown().await;
    assert_eq!(report.completed + report.cancelled, 0);
    assert!(!handle.is_finished(), "在途 detached 不被 drain 等待/中止");
    handle.abort(); // 调用方独立 teardown
    // 裸 JoinHandle 的取消终局 = tokio JoinError::is_cancelled（非 TaskError 面）。
    let outcome = handle.await.expect_err("已 abort ⇒ Err(JoinError)");
    assert!(outcome.is_cancelled(), "abort 后 detached 以取消终局");
}
