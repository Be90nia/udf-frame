//! scheduler 域集成测试：**worker 停机后重启续跑既有登记**（GitHub issue#251，
//! defects D-251-3「shutdown/restart 语义」）。
//!
//! 契约（#72 + 模块头注「无 worker 态」）：丢弃 [`std_ext::scheduler::WorkerHandle`]
//! 只停该 worker（per-worker 停信标），**不关闸、不取消既有登记**；全部句柄
//! 丢弃而调度器仍开放时，注册继续入堆但不再点火，直到再
//! [`std_ext::scheduler::Scheduler::spawn_worker`] 或显式 close。本文件钉住
//! 重启面：停 worker → pending 任务滞留不点火 → 重新 spawn → 任务按期点火 →
//! join 优雅停机。
//!
//! 驱动线程是真实时钟面（MockClock 时间不自动流动）⇒ 本文件用 SystemClock +
//! 毫秒级 delay + 轮询等待（`wait_until`，1ms 步进、2s 上限——OS 时钟有界
//! 等待，非 sleep 控交错）。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use skeleton::clock::SystemClock;
use std_ext::scheduler::Scheduler;

/// 轮询等条件（1ms 步进、2s 上限；超时 panic 带现场计数）。
fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while !ready() {
        assert!(Instant::now() < deadline, "{what}：等超时（2s）");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn worker_restart_resumes_pending_registrations() {
    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
    let fired = Arc::new(AtomicU64::new(0));
    let f2 = fired.clone();
    let handle = sched
        .after(Duration::from_millis(80), move || {
            f2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("未关闸注册必成");
    assert_eq!(sched.live_registrations(), 1);

    // ① 停第一个 worker（丢弃句柄 = 只停本 worker，不关闸、不取消登记）。
    let worker = sched.spawn_worker();
    drop(worker);
    wait_until("worker 已停（圈数静止后注册不点火）", || {
        sched.worker_passes() >= 1
    });

    // ② 无 worker 态：注册滞留堆中，任务不点火。
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(
        fired.load(Ordering::SeqCst),
        0,
        "无 worker 态下 pending 任务不得点火（防静默语义的反面：无人驱动 = 不点火）"
    );
    assert_eq!(sched.live_registrations(), 1, "停 worker 不取消登记");
    assert!(!sched.is_closed(), "丢弃句柄不关闸（#72）");

    // ③ 重启：新 worker 接手既有登记，任务按期点火。
    let worker = sched.spawn_worker();
    wait_until("重启后 pending 任务被点火", || {
        fired.load(Ordering::SeqCst) == 1
    });
    assert_eq!(
        sched.live_registrations(),
        0,
        "点火即退役（无虚构运行状态）"
    );

    // ④ join = close + 等线程退出（优雅停机）。
    worker.join();
    assert!(sched.is_closed());
    handle.detach();
}
