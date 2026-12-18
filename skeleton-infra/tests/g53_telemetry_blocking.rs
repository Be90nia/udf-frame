//! G53 同步 telemetry 回调阻塞证明（#329 验收第 8 条）：report 事件在报告
//! 提交 + `Done` + 唤醒之后发出（#193），但订阅器仍是**同步**回调——它若
//! 无限阻塞，首叫的 `shutdown()` 返回会被卡住（组件超时不给埋点执行时间兜
//! 底），而并发/后续叫者已可取到同一份已提交报告。
//!
//! `#![cfg(feature = "log-embed")]` 门控（feature 关时整文件为空，默认面零
//! 负担）；订阅器先于首个 shutdown 埋点挂载（callsite `Interest` 进程级缓存
//! 红线，见 `tests/log_embed.rs` 文件头）。控序全用 channel，禁长 sleep。

#![cfg(feature = "log-embed")]

use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use skeleton_infra::shutdown::{OutcomeKind, ShutdownCoordinator};
use tracing::span::{Attributes, Record};
use tracing::{Event, Id, Metadata, Subscriber};

/// 单点有界等待上限。
const BOUND: Duration = Duration::from_secs(5);

/// 报告事件订阅器：首次命中 report 事件时发「已进入」信号，随后阻塞在
/// release 通道上（模拟无限慢的同步订阅者——组件超时对其无兜底）。等待有
/// 逃生窗（回归时最终红而非永久挂死测试套；panic 会被 embed 边界 contain，
/// 由 W 线程/断言面的失败呈现）。
struct BlockingReportSubscriber {
    entered_tx: mpsc::Sender<()>,
    release_rx: Mutex<mpsc::Receiver<()>>,
}

impl Subscriber for BlockingReportSubscriber {
    fn enabled(&self, _: &Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn event(&self, event: &Event<'_>) {
        if event.metadata().target() != "skeleton::shutdown::report" {
            return;
        }
        let _ = self.entered_tx.send(());
        // 阻塞直到测试放行：首叫的 shutdown() 卡在本事件返回之前。
        if self
            .release_rx
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(30))
            .is_err()
        {
            panic!("release 未到达：report 事件先于终态提交（#193 回归）或测试编排断裂");
        }
    }
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[test]
fn blocked_report_subscriber_proves_done_committed_before_event() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let sub = Arc::new(BlockingReportSubscriber {
        entered_tx,
        release_rx: Mutex::new(release_rx),
    });

    let coord = Arc::new(ShutdownCoordinator::new());

    // 首叫跑在驱动线程：dispatcher 用 `with_default` 挂在该线程作用域内
    // （`set_default` 是线程局部，驱动线程收不到；订阅器先于**首个** shutdown
    // 埋点挂载=Interest 缓存红线）。组件收口后停在 report 事件里（订阅器阻塞）。
    let (tx, rx) = mpsc::channel();
    {
        let c = Arc::clone(&coord);
        let s = Arc::clone(&sub);
        thread::spawn(move || {
            let report = tracing::subscriber::with_default(s, || {
                c.register("only", || {}).unwrap();
                c.shutdown()
            });
            let _ = tx.send(report);
        });
    }

    // 订阅器已进入 report 事件：此刻组件已收口、报告已提交，但首叫未返回。
    entered_rx
        .recv_timeout(BOUND)
        .expect("report 事件未到达（订阅器挂载时序或埋点面回归）");
    assert!(
        rx.try_recv().is_err(),
        "订阅器阻塞期间首叫不应返回（同步回调无超时兜底）"
    );

    // 终态已提交：is_shutdown 已真；并发第二叫不等订阅器、立刻拿同一报告。
    assert!(coord.is_shutdown(), "订阅器阻塞时终态必须已提交");
    let second = {
        let c = Arc::clone(&coord);
        thread::spawn(move || c.shutdown())
    }
    .join()
    .unwrap();
    assert_eq!(second.per_component.len(), 1);
    assert_eq!(second.per_component[0].kind, OutcomeKind::Stopped);

    // 首叫仍被订阅器卡着（放行前不得返回）。
    assert!(rx.try_recv().is_err(), "放行前首叫必须仍被同步订阅器阻塞");

    // 放行订阅器：首叫正常返回，两叫拿到同一份已提交报告。
    let _ = release_tx.send(());
    let first = rx.recv_timeout(BOUND).expect("放行后首叫未返回");
    assert_eq!(first, second, "首叫与并发第二叫必须共享同一终态报告");
}
