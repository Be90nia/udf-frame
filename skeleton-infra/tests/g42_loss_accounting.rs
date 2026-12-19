#![cfg(feature = "runtime")]
//! G42（issue#318）验收矩阵「三类丢失分别可诊断、分账不混算」的集成证据：
//!
//! ① **历史环溢出**（容量因）：订阅环有界 ⇒ 溢出丢最旧，无独立计数，证据 =
//!    `take_events` 的 `seq` 空洞；投递计数必须保持 0（两类丢失不混算）。
//! ② **投递 FIFO 溢出**（背压因）：回调在途窗口内并发 emit 超过待投递上限
//!    ⇒ 溢出丢最旧并计入 `audit_delivery_drops`（独立于环侧，环内证据仍完整
//!    尾窗）。阻塞回调 + 汇合点构造确定性在途窗；竞争态 dispatch = 纯准入
//!    （`Enqueued` 在准入点发射进 FIFO，`Reduced` 归在任排空者放行后直投），
//!    数值逐个钉死（worker 1100 准入 → 1100 件 FIFO / 丢 76）。
//! ③ **订阅者过滤丢弃**（宿主因）：宿主把 INFO 过滤掉时，桥与上游的环/投递
//!    计数都不动——「订阅者成功写出 ≠ 上游无丢失」的反向面：订阅者**不**写出
//!    也不构成上游丢失证据，取证只走 `take_events` + 计数器。
//!
//! ①②只用默认面 runtime API（无需 tracing feature）；③需要桥，按 feature 门控。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use skeleton::{EffectWriter, Infallible, NoFx, Reducer, Store as _};
use skeleton_infra::runtime::SyncStore;

enum Tick {
    Tick,
}

struct Step;

impl Reducer for Step {
    type State = u64;
    type Action = Tick;
    type Op = Infallible;
    fn initial(&self) -> u64 {
        0
    }
    fn reduce(&self, s: &u64, _: Tick, _o: &mut EffectWriter<Tick>) -> u64 {
        s + 1
    }
}

/// ① 环溢出：cap=4 订阅后打 5 笔（10 事件）⇒ 环只留最新 4 条（seq 7..=10），
/// seq 1..=6 成空洞；投递计数恒 0（环容量因不计投递账）。
#[test]
fn ring_overflow_leaves_seq_holes_and_delivery_counter_stays_clean() {
    let store = SyncStore::new(Step, NoFx);
    let _ticket = store.subscribe_events(4, |_| {});
    for _ in 0..5 {
        store.dispatch(Tick::Tick);
    }

    let evs = store.take_events();
    assert_eq!(evs.len(), 4, "环只留容量内最新事件");
    assert_eq!(evs[0].seq, 7, "最旧 6 条溢出丢弃：首条 seq=7");
    assert_eq!(evs[3].seq, 10, "尾窗完整（seq 连续无洞）");
    assert_eq!(
        store.audit_delivery_drops(),
        0,
        "环溢出不进投递账（分账铁律）"
    );
}

/// ② 投递 FIFO 溢出：首回调在途（阻塞于汇合点）期间，工作线程准入 1100 笔
/// ——竞争态 dispatch 是纯准入（立即返回），其 1100 条 `Enqueued` 全部进
/// 有界 FIFO（上限 1024）⇒ 丢最旧 76 条并计数；放行后在途者补投 1024 条，
/// 随后本线程（租约持有者）排空队列逐笔直投 1101 条 `Reduced`，实收
/// 2126 = 2202 − 76；环侧尾窗完整（分账各自成立）。
///
/// 线程图：主线程在首回调内阻塞 ⇒ 放行信号必须由 worker 发（否则死锁）；
/// worker 用**非等待准入** `try_dispatch`（`dispatch` wait=true 在竞争态会
/// `Ledger::wait` 等在任排空者——正是被等的主线程 = 互等死锁），故必然走到
/// 放行点。
#[test]
fn delivery_fifo_overflow_is_counted_and_ring_tail_stays_complete() {
    let store = Arc::new(SyncStore::new(Step, NoFx));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let received = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&received);
    let _ticket = store.subscribe_events(1024, move |_ev| {
        // 仅首件在途阻塞（确定性汇合点）；其余照常签收计数。
        if counter.fetch_add(1, Ordering::SeqCst) == 0 {
            ready_tx.send(()).expect("ready signal");
            release_rx.recv().expect("release signal");
        }
    });

    // worker 先行等 ready（保证主线程已持租约、在途窗已开），再准入 1100 笔，
    // 最后放行——禁 main 先于 worker spawn 阻塞（否则 spawn 永不执行）。
    let worker = {
        let store = Arc::clone(&store);
        std::thread::spawn(move || {
            ready_rx.recv().expect("go signal");
            for _ in 0..1100 {
                // 非等待准入（`dispatch` 的 wait=true 在竞争态会阻塞等在任
                // 排空者收尾 = 与被等的主线程互等死锁；try_dispatch 纯准入
                // 即返）。
                let _ = store.try_dispatch(Tick::Tick);
            }
            release_tx.send(()).expect("release the parked dispatcher");
        })
    };

    // 首事件：本线程夺得租约，在首回调内阻塞直至 worker 放行；随后补投 FIFO
    // + 排空队列，dispatch 返回即全部投递结算完毕（单线程回调流，无并发读数
    // 窗口）。
    store.dispatch(Tick::Tick);
    worker.join().expect("worker joined");

    assert_eq!(
        store.audit_delivery_drops(),
        76,
        "1100 件溢出 1024 上限：恰丢最旧 76 条（独立投递账）"
    );
    assert_eq!(
        received.load(Ordering::SeqCst),
        2126,
        "实收 = 在途首件 + FIFO 1024 + 排空直投 1101 = 全部事件 − FIFO 丢弃"
    );

    // 环侧：总 2202 事件，cap 1024 ⇒ 环丢最旧 1178 条（容量因，不进投递账）。
    let evs = store.take_events();
    assert_eq!(evs.len(), 1024, "环尾窗完整");
    assert_eq!(evs[0].seq, 1179, "环首条 = 环溢出丢弃后的第 1179 号");
    assert_eq!(evs[1023].seq, 2202, "环尾条 = 最后一号");
    assert_eq!(
        store.audit_delivery_drops(),
        76,
        "环读侧不改投递账（两账互不污染）"
    );
}

/// ③（tracing 面）订阅者过滤：INFO 全被宿主过滤 ⇒ 捕获流为空，但环完整、
/// 投递计数为 0——订阅者不出账不构成上游丢失，也不产生丢失。
#[test]
#[cfg(feature = "tracing")]
fn subscriber_filtering_is_not_upstream_loss_and_leaves_accounting_clean() {
    use std::sync::Mutex;

    use skeleton_infra::tracingx;

    #[derive(Clone)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Capture {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .expect("capture buffer lock")
                .extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl tracing_subscriber::fmt::MakeWriter<'_> for Capture {
        type Writer = Capture;
        fn make_writer(&self) -> Self::Writer {
            self.clone()
        }
    }

    let buf = Arc::new(Mutex::new(Vec::new()));
    // 宿主只收 WARN 以上：INFO 级桥事件全被订阅者侧丢弃。
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_max_level(tracing::Level::WARN)
        .with_writer(Capture(Arc::clone(&buf)))
        .finish();
    let store = SyncStore::new(Step, NoFx);
    let _ticket = tracingx::bridge_events_to_tracing(&store, 64);

    tracing::subscriber::with_default(subscriber, || {
        store.dispatch(Tick::Tick);
    });

    assert!(
        buf.lock().expect("capture buffer lock").is_empty(),
        "INFO 全被宿主过滤：捕获流为空"
    );
    assert_eq!(
        store.take_events().len(),
        2,
        "上游历史完整（取证只走环，不看订阅者嘴脸）"
    );
    assert_eq!(
        store.audit_delivery_drops(),
        0,
        "订阅者过滤不是投递丢失（三类丢失互不混算）"
    );
}
