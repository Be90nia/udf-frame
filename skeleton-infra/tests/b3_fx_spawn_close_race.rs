#![cfg(feature = "tokio")]
//! B3 / G34：FxScope close 与在途 spawn 的**真并发**交错对账（#335 B.3
//! 「FxScope close/watchdog：close 与在途 dispatch 交错」）。
//!
//! 既有覆盖对照（不重建）：`fx_close_order.rs` 的 waker-seam 确定性复现把
//! 停机序钉在库代码的确定瞬间（单 spawn、顺序语义）；`fx_lifecycle.rs`
//! `close_gate_does_not_cancel_in_flight_work`；`shutdown_watchdog_bound.rs` /
//! `g53_watchdog_detach_matrix.rs` / `g53_shutdown_contracts.rs`
//! （watchdog grace 边界与终局不重写）。本文件补真实并发面：多线程 spawn
//! 洪流 × close 并发竞争——判别面是**对账不变量**（对两种线性化都成立）：
//! 每个 spawn 恰一结局（准入成功或 typed 拒绝，无第三形态）；被准入的任务
//! 全部被停机覆盖（cancelled 桶 == accepted，无逃逸）；报告有界返回。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use skeleton_infra::fx::{FxScope, ScopeClosed};

/// OS 时钟护栏：对账/停机挂死时有界失败而非无限等待。
const LIMIT: Duration = Duration::from_secs(30);

fn bounded<T: Send + 'static>(what: &'static str, f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(f());
    });
    match rx.recv_timeout(LIMIT) {
        Ok(v) => v,
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("{what} 超出 OS 时钟截止 {LIMIT:?}"),
        Err(mpsc::RecvTimeoutError::Disconnected) => panic!("{what} 线程在回报前 panic"),
    }
}

/// spawn 洪流 × close 竞争：准入/拒绝的线性化二择 + 无逃逸对账。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_spawn_flood_vs_close_admits_or_rejects_atomically() {
    let scope = Arc::new(FxScope::new());
    const PRODUCERS: usize = 4;
    const PER_PRODUCER: usize = 250;
    let accepted = Arc::new(AtomicU64::new(0));
    let rejected = Arc::new(AtomicU64::new(0));

    // 4 个 producer 在 blocking 池真并发执行：spawn_blocking 线程持有 runtime
    // 上下文（Handle::try_current 可用），spawn_tracked 的任务经 runtime handle
    // 挂入 multi_thread runtime，不依赖 blocking 线程存活。
    let mut producers = Vec::new();
    for _ in 0..PRODUCERS {
        let scope = Arc::clone(&scope);
        let accepted = Arc::clone(&accepted);
        let rejected = Arc::clone(&rejected);
        producers.push(tokio::task::spawn_blocking(move || {
            for _ in 0..PER_PRODUCER {
                match scope.spawn_tracked(std::future::pending::<()>()) {
                    Ok(_) => {
                        accepted.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(ScopeClosed) => {
                        rejected.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }));
    }

    // 保证「闸开期至少一次准入」后才 close：close 必与后续 spawn 重叠
    // （两种线性化都被覆盖——先于 close 的准入被停机收编，晚于 close 的
    // 准入被 typed 拒绝）。
    while accepted.load(Ordering::Acquire) == 0 {
        tokio::task::yield_now().await;
    }
    scope.close();

    for producer in producers {
        if let Err(join_err) = producer.await {
            panic!("producer task panic: {join_err}");
        }
    }

    let acc = accepted.load(Ordering::Relaxed);
    let rej = rejected.load(Ordering::Relaxed);
    assert_eq!(
        acc + rej,
        (PRODUCERS * PER_PRODUCER) as u64,
        "每个 spawn 恰一结局：准入成功或 typed 拒绝（无第三形态）"
    );

    // 停机：独立线程 current_thread runtime 驱动（fx_close_order 先例形态），
    // bounded 防排空挂死。
    let report = bounded("shutdown 有界返回", {
        let scope = Arc::clone(&scope);
        move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("shutdown runtime");
            rt.block_on(scope.shutdown())
        }
    });

    // 无逃逸对账：每个被准入的任务都被 abort_all 覆及。
    assert_eq!(
        report.cancelled, acc as usize,
        "cancelled 桶必须收编全部被准入任务（无逃逸）"
    );
    assert_eq!(report.completed, 0, "pending 任务无完成面");
    assert_eq!(report.timed_out, 0, "无 deadline 路径恒 0");
    assert_eq!(report.still_running, 0, "排空至空集 ⇒ 无未观测终局");
    assert_eq!(scope.in_flight(), 0, "停机后在途归零");
}
