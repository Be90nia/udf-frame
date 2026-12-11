#![cfg(feature = "tokio")]
//! #249 / D-249-1：FxScope 关闭序窗口——「取消/排空可观测 ⇒ accepting 闸必已关」
//! 的确定性复现与钉死。
//!
//! 缺陷（修复前）：`begin_drain` 先发布 `Draining`、再取消内部源，**最后**才在
//! `close_and_take` 里关 accepting 闸 ⇒ 存在「取消通知已发布、闸仍开」的窗口：
//! 闸开窗口内的 spawn 仍被准入，可观测停机序与文档序（close → cancel → abort）
//! 相悖。评审路径内未使任务逃过最终 abort（准入与 `abort_all` 经 `set` 锁串行），
//! 但顺序语义不符。
//!
//! 确定性构造（无 sleep、无时序运气，纯通道 happens-before）：tokio watch 的
//! **同步唤醒路径在发送者线程上内联调用 waker**——自定义 waker 阻塞在 cancel 的
//! 通知点内部，把「取消已发布」钉在库代码的确定瞬间；测试线程经 mpsc 握手在该
//! 瞬间检查闸与准入状态。断言写在修复后恒真的文档序上：
//!
//! - 取消通知可观测 ⇒ `is_closed()` 已为 true（闸关先于取消可观测）；
//! - 取消通知可观测 ⇒ 两端口 spawn 均被拒（close 线性化点后无新准入）；
//! - 闸开期准入的任务仍被 `abort_all` 覆及（无逃逸，cancelled 桶）。
//!
//! 配套矩阵：闸开/闸关两侧的准入二线性化（都合法）与闸关后两端口拒绝。

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use skeleton_infra::fx::{AdmissionError, FxScope, ScopeClosed};

#[path = "../src/test_support/guard.rs"]
mod guards;

use guards::bounded;

/// 在取消通知内部暂停的 waker（seam）：首次 wake 即发「已进入窗口」信号并阻塞，
/// 直到测试放行。tokio watch 的 send 路径同步内联调用本 waker ⇒ 阻塞点就是
/// 库内部 `cancel_owned_source()` 的执行瞬间。重复 wake（幂等取消等）不再阻塞。
struct WindowWaker {
    fired: AtomicBool,
    entered_tx: Mutex<std::sync::mpsc::Sender<()>>,
    release_rx: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl std::task::Wake for WindowWaker {
    fn wake(self: Arc<Self>) {
        if !self.fired.swap(true, Ordering::SeqCst) {
            let _ = self.entered_tx.lock().unwrap().send(());
            // 阻塞在库内部（cancel 的同步唤醒路径）：测试此刻正在窗口内观察。
            let _ = self.release_rx.lock().unwrap().recv();
        }
    }
}

/// 主验收：取消通知可观测 ⇒ 闸必已关、准入必已拒；闸开期准入的任务无逃逸。
#[tokio::test]
async fn cancellation_notification_implies_gate_closed() {
    let scope = Arc::new(FxScope::new());
    let token = scope.token();

    // 闸开期准入的长期任务：无论线性化在停机序哪一点，都必被 abort_all 覆及。
    scope
        .spawn_tracked(std::future::pending::<()>())
        .expect("闸开期准入");

    // seam：登记 waker（cancelled() 首次 poll 后挂在源的等待者列表上）。
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let waker_state = Arc::new(WindowWaker {
        fired: AtomicBool::new(false),
        entered_tx: Mutex::new(entered_tx),
        release_rx: Mutex::new(release_rx),
    });
    let waker = Waker::from(Arc::clone(&waker_state));
    let mut cancelled = std::pin::pin!(token.cancelled());
    let poll = cancelled.as_mut().poll(&mut Context::from_waker(&waker));
    assert!(
        matches!(poll, Poll::Pending),
        "取消前 cancelled() 必 Pending（waker 已登记到源的等待者列表）"
    );

    // 停机驱动线程：独立 runtime 轮询 shutdown。首个 poll 的同步段（修复序 =
    // 闸关 → Draining 发布 → 取消）会在 cancel 的同步唤醒路径上撞进 waker seam。
    let (report_tx, report_rx) = std::sync::mpsc::channel();
    let scope_for_driver = Arc::clone(&scope);
    let driver = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("driver runtime");
        let report = rt.block_on(scope_for_driver.shutdown());
        let _ = report_tx.send(report);
    });

    // 握手：waker 已在库内部运行——「取消正在发布」此刻为事实（非时序猜测）。
    entered_rx
        .recv()
        .expect("取消通知未在库内部触发 waker seam（watch 同步唤醒路径前提破损）");

    // 文档序断言（修复后恒真；修复前在此窗口内为假 ⇒ 红）：
    // 取消通知已发布 ⇒ accepting 闸必已关（D-249-1 的顺序违例检查点）。
    assert!(
        scope.is_closed(),
        "取消通知已发布但 accepting 闸仍开——停机序违例（D-249-1）"
    );
    // close 线性化点后无新准入（两端口，typed 拒绝）。
    assert!(
        matches!(
            scope.spawn_tracked(std::future::pending::<()>()),
            Err(ScopeClosed)
        ),
        "取消通知已发布但仍准入 tracked 任务——close 线性化点失效"
    );
    assert!(
        matches!(scope.spawn_detached(async {}), Err(AdmissionError::Closed)),
        "取消通知已发布但仍准入 detached 任务——close 线性化点失效"
    );

    // 放行 seam：取消完成 → abort_all → 排空 → 发布报告。
    release_tx.send(()).expect("seam 放行");
    let report = bounded(
        "shutdown 有界返回",
        tokio::task::spawn_blocking(move || {
            report_rx
                .recv_timeout(Duration::from_secs(10))
                .expect("shutdown 未在时限内返回报告（排空挂死）")
        }),
    )
    .await
    .expect("报告收面有界完成");
    driver.join().expect("停机驱动线程退出");

    // 无逃逸：窗口期/窗前准入的任务恰落 cancelled 桶（abort_all 全覆及）。
    assert_eq!(report.cancelled, 1, "闸开期准入的任务必被 abort");
    assert_eq!(report.completed, 0);
    assert_eq!(report.timed_out, 0, "无 deadline 路径恒 0");
    assert_eq!(report.still_running, 0, "排空至空集 ⇒ 无未观测终局");
    assert_eq!(scope.in_flight(), 0, "abort 生效即在途归零");
}

/// 准入 × close 的两条线性化都合法（与 subscribe_close_linearization 同判据）：
/// 线性化在 close 之前 ⇒ 准入成功且被停机覆盖；线性化在 close 之后 ⇒ typed 拒绝。
#[tokio::test]
async fn admission_linearizes_either_before_close_or_rejected_after() {
    // 线性化在 close 之前：准入成功，停机把它收进 cancelled 桶。
    let scope = FxScope::new();
    scope
        .spawn_tracked(std::future::pending::<()>())
        .expect("close 前准入必成功");
    let report = bounded("shutdown 有界返回", scope.shutdown()).await;
    assert_eq!(report.cancelled, 1, "close 前准入的任务被 abort 覆及");
    assert_eq!(report.completed, 0);

    // 线性化在 close 之后：两端口 typed 拒绝，宿主 future 不入集。
    let scope = FxScope::new();
    scope.close();
    assert!(scope.is_closed());
    assert!(
        matches!(
            scope.spawn_tracked(std::future::pending::<()>()),
            Err(ScopeClosed)
        ),
        "close 后 tracked 准入必拒"
    );
    assert!(
        matches!(scope.spawn_detached(async {}), Err(AdmissionError::Closed)),
        "close 后 detached 准入必拒"
    );
    // 已结算的重复停机：同一报告面（空集 ⇒ 全零报告），不复活准入窗。
    let report = bounded("已结算 shutdown 有界返回", scope.shutdown()).await;
    assert_eq!(report.cancelled, 0);
    assert_eq!(report.completed, 0);
    assert!(
        matches!(
            scope.spawn_tracked(std::future::pending::<()>()),
            Err(ScopeClosed)
        ),
        "停机结算后准入仍拒"
    );
}
