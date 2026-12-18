#![cfg(all(feature = "memgov", feature = "pool", feature = "testing"))]
//! G45 整改补证（issue#321）：ReturnGate 的 RAII 释放语义与 deadline 兑现。
//!
//! 分工：armed park / wait_entered 有界等待 / release 解除布防 / re-arm 清
//! entered 已由 `tests/return_gate.rs`（issue#259 收口）钉住——本文件只补两
//! 条缺口腿：
//! ① RAII `ReleaseOnDrop` 本身的语义：断言 panic 经栈展开触发 guard Drop ⇒
//!   release 必须真的放行 park 中的归还线程（「失败路径无悬挂线程」的判别
//!   证据；guard Drop 若为 no-op，归还线程永久 park，以有界通道记红）；
//! ② `wait_entered` 的 deadline 由 Condvar 超时兑现：零期限布防闸必须立即
//!   返回假（忽略 deadline 的回归形态 = 无界自旋，以 1s 有界通道记红而非
//!   套件级挂死）。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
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
    Arc::new(MemoryPool::new(1, 1, Vec::new))
}

/// 布防期间断言 panic：栈展开触发 `ReleaseOnDrop::drop` ⇒ release 放行
/// park 中的归还线程，线程完成提交——失败路径无悬挂线程的直接证据。
#[test]
fn release_on_drop_guard_frees_parked_returner_on_unwind() {
    let p = pool();
    drop(p.acquire(Duration::ZERO)); // 预热一件进闲槽

    p.return_gate().arm();
    // 成功路径不读它，但必须活到测试结束：本测若在归还线程 park 期间失败
    // panic（如 wait_entered 超时），栈展开经 guard Drop 放行归还线程——
    // 失败路径无悬挂线程的兜底；下划线前缀只压 unused 告警，不影响 drop 时序。
    let _gate_guard = ReleaseOnDrop(p.return_gate());

    // 归还线程：借预热件再还——布防窗口内 park 在 pre-commit 窗。
    let (done_tx, done_rx) = mpsc::channel();
    let returner = {
        let p = Arc::clone(&p);
        thread::spawn(move || {
            let g = p.acquire(Duration::ZERO).expect("borrow a prewarmed slot");
            drop(g); // armed ⇒ park
            done_tx.send(()).expect("completion signal");
        })
    };
    assert!(
        p.return_gate().wait_entered(Duration::from_secs(5)),
        "归还线程必须进入 armed 的 pre-commit 窗"
    );

    // 断言失败形态：守卫持有期间 panic——守卫必须随栈展开 release
    // （守卫的 Drop 副作用就是被测行为，成功路径不读它 ⇒ 下划线只压告警）。
    let caught = catch_unwind(AssertUnwindSafe(|| {
        let _gate_guard = ReleaseOnDrop(p.return_gate());
        panic!("assertion boom");
    }));
    let payload = caught.expect_err("catch_unwind 必须捕获断言 panic");
    assert_eq!(
        payload.downcast_ref::<&'static str>().copied(),
        Some("assertion boom"),
        "panic payload 原样"
    );

    // 守卫已随展开 release：park 中的归还线程必须被放行并完成提交
    // （guard Drop 为 no-op 的回归形态 ⇒ 归还线程永久 park ⇒ 此处 5s 红）。
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("RAII release 必须放行 park 中的归还线程（失败路径无悬挂线程）");
    returner.join().expect("归还线程退出");

    let m = p.metrics();
    assert_eq!(m.core.borrowed, 0, "放行后归还必须已提交");
    assert!(m.core.idle >= 1, "归还件回闲槽");
}

/// 零期限布防闸：`wait_entered` 必须立即返回假（deadline 由 Condvar 超时
/// 兑现，非 sleep/非自旋）。独立线程 + 有界通道：忽略 deadline 的回归形态
/// 在闸上无界自旋，本测以 1s 记红而非套件级挂死。
#[test]
fn wait_entered_honors_zero_deadline_on_armed_gate() {
    let p = pool();
    drop(p.acquire(Duration::ZERO)); // 预热（保证此后无归还路径干扰断言）

    p.return_gate().arm();
    let gate_guard = ReleaseOnDrop(p.return_gate());

    let (tx, rx) = mpsc::channel();
    let waiter = {
        let p = Arc::clone(&p);
        thread::spawn(move || {
            let entered = p.return_gate().wait_entered(Duration::ZERO);
            tx.send(entered).expect("deadline result signal");
        })
    };
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(1)),
        Ok(false),
        "零期限必须立即返回假（deadline 必须被兑现）"
    );
    waiter.join().expect("waiter 退出");
    gate_guard.0.release();
}
