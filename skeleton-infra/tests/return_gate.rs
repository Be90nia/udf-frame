#![cfg(all(feature = "memgov", feature = "pool", feature = "testing"))]
//! G45 validation-gap 收口（issue#259）：`ReturnGate` 的独立证据文件。
//!
//! 审计（docs/audit/phase2/G43-G54-infra-tail.md §G45④）：gate 的消费面此前只在
//! `tests/memory_pool.rs` 的 resize-race 场景内，无独立证据文件。本文件把 gate
//! 自身的状态机语义钉在独立目标：armed ⇒ 归还线程 park 在 pre-commit 窗、
//! `wait_entered` 有界等待、`release` 放行并解除布防（后续归还不 park）、re-arm
//! 清除上一轮 entered 位。
//!
//! 判别力说明：`wait_entered == true` 只可能来自「归还线程确实在 armed 窗口内
//! 置位 entered」——未布防的归还路径既不置位也不 park；闸若失效，断言以有界
//! 超时红呈现（fail-visible），不依赖 sleep 定时。

use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;

use skeleton_infra::memgov::{MemoryPool, ReturnGate};

type Pool = MemoryPool<Vec<u8>, fn() -> Vec<u8>>;

/// 闸的 RAII 兜底：断言 panic 时不留 park 住的归还线程。
struct ReleaseOnDrop<'a>(&'a ReturnGate);

impl Drop for ReleaseOnDrop<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

fn pool() -> Arc<Pool> {
    Arc::new(MemoryPool::new(2, 2, Vec::new))
}

/// 归还线程借一件再还（触发布防窗口；预热保证 acquire 走闲槽复用）。
fn return_through_gate(p: &Arc<Pool>) -> std::thread::JoinHandle<()> {
    let p = Arc::clone(p);
    std::thread::spawn(move || {
        let g = p.acquire(Duration::ZERO).expect("borrow a prewarmed slot");
        drop(g); // Drop ⇒ 归还路径：armed ⇒ park 在 pre-commit 窗
    })
}

/// 布防期间归还线程 park 在「core 已裁决、槽位未提交」窗内；release 后归还
/// 提交、账面回静止。
#[test]
fn gate_parks_return_until_release_then_settles() {
    let p = pool();
    drop(p.acquire(Duration::ZERO)); // 预热一件进闲槽

    p.return_gate().arm();
    let gate_guard = ReleaseOnDrop(p.return_gate());

    let returner = return_through_gate(&p);
    assert!(
        p.return_gate().wait_entered(Duration::from_secs(5)),
        "归还线程必须进入 armed 的 pre-commit 窗"
    );

    gate_guard.0.release();
    returner.join().expect("release 后归还线程必须能完成");

    let m = p.metrics();
    assert_eq!(m.core.borrowed, 0, "放行后归还必须已提交");
    assert!(m.core.idle >= 1, "归还件回闲槽");
}

/// release 解除布防：后续归还自由完成（若闸仍在 park 归还线程，本测以 5s 有界
/// 完成等待变红——park 住的归还线程永远不会提交）；再以 arm+负等待证明解除
/// 布防后无人再进窗口（entered 位只在 arm 时清零，release 不清——负等待前
/// 必须先 arm 清位，否则读到的是上一轮的旧痕迹）。
#[test]
fn released_gate_stays_disarmed_for_later_returns() {
    let p = pool();
    drop(p.acquire(Duration::ZERO));

    p.return_gate().arm();
    let gate_guard = ReleaseOnDrop(p.return_gate());
    let returner = return_through_gate(&p);
    assert!(p.return_gate().wait_entered(Duration::from_secs(5)));
    gate_guard.0.release();
    returner.join().expect("归还线程完成");

    // 后续归还必须自由完成：闸若未解除，park 会永久挂起归还线程 ⇒ 有界等待红。
    let (done_tx, done_rx) = mpsc::channel();
    let late_p = Arc::clone(&p);
    let late = std::thread::spawn(move || {
        let g = late_p
            .acquire(Duration::ZERO)
            .expect("borrow a prewarmed slot");
        drop(g);
        done_tx.send(()).expect("completion signal");
    });
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("解除布防后的归还必须自由完成（超时=闸仍在 park 归还线程）");
    late.join().expect("归还线程退出");

    // 负等待前先 arm 清 entered 位（release 不清位）：此后无人归还 ⇒ 必假。
    p.return_gate().arm();
    assert!(
        !p.return_gate().wait_entered(Duration::from_millis(300)),
        "解除布防后不得有归还再进入窗口"
    );
    p.return_gate().release();
}

/// re-arm 清除上一轮 entered 位：旧进入痕迹不得让新一轮 `wait_entered` 平凡为真。
#[test]
fn rearm_clears_previous_entered_bit() {
    let p = pool();
    drop(p.acquire(Duration::ZERO));

    p.return_gate().arm();
    let gate_guard = ReleaseOnDrop(p.return_gate());
    let returner = return_through_gate(&p);
    assert!(
        p.return_gate().wait_entered(Duration::from_secs(5)),
        "第一轮必须真实进入"
    );
    gate_guard.0.release();
    returner.join().expect("归还线程完成");

    p.return_gate().arm(); // 清 entered 位；本轮无归还发生
    assert!(
        !p.return_gate().wait_entered(Duration::from_millis(300)),
        "re-arm 后 entered 位必须已清（否则旧痕迹让断言平凡为真）"
    );
}
