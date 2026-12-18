//! G42（issue#318）验收矩阵「ticket drop / 多桥容量隔离」的桥级集成证据：
//!
//! ① 票据 Drop = 停桥：Drop 后 dispatch 不再产生任何桥输出，且事件流整体
//!    关闭（`take_events` 复位为空——gate 落闸，环不再入账）；
//! ② 多桥隔离：两个 store 各挂一座桥，各自 capacity 独立——一方的事件流与
//!    捕获流不受另一方 dispatch 影响（桥无共享可变面）。
//!
//! 注：tracing-subscriber 只开 `fmt`+`env-filter`（无 `registry` feature），
//! 同进程分层多订阅者不可装配；「多订阅容量隔离」的语义由「多桥 = 多 store
//! 各自单槽」承接（单 store 二次订阅 = 单槽覆盖，语义见 `subscribe_events`）。

#![cfg(feature = "tracing")]

use skeleton::{EffectWriter, Infallible, NoFx, Reducer, Store as _};
use skeleton_infra::runtime::SyncStore;
use skeleton_infra::tracingx;
use std::sync::{Arc, Mutex};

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

/// fmt 订阅者写捕集器（形态照 src/tracingx.rs 内联测）。
#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // 偏差申报：tracing-subscriber 生态件锁形态，测试专件，锁竞争不存在。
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

fn captured(buf: &Arc<Mutex<Vec<u8>>>) -> Vec<u8> {
    buf.lock().expect("capture buffer lock").clone()
}

/// fmt 订阅者构造器（`FmtSubscriber` 不可克隆，两次作用域各自重建）。
fn subscriber_for(buf: &Arc<Mutex<Vec<u8>>>) -> impl tracing::Subscriber {
    tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Capture(Arc::clone(buf)))
        .finish()
}

/// ① 票据 Drop 停桥：Drop 前每次 dispatch 产出桥输出；Drop 后 dispatch 的
/// 输出零增长，且事件流整体关闭（`take_events` 空）。
#[test]
fn ticket_drop_stops_bridge_output_and_closes_stream() {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let store = Arc::new(SyncStore::new(Step, NoFx));
    let ticket = tracingx::bridge_events_to_tracing(&store, 64);

    tracing::subscriber::with_default(subscriber_for(&buf), || {
        store.dispatch(Tick::Tick);
    });
    let before = captured(&buf).len();
    assert!(before > 0, "桥开启时 dispatch 必有输出");

    drop(ticket); // 停桥

    tracing::subscriber::with_default(subscriber_for(&buf), || {
        store.dispatch(Tick::Tick);
        store.dispatch(Tick::Tick);
    });
    assert_eq!(
        captured(&buf).len(),
        before,
        "Drop 后 dispatch 不得再产生桥输出"
    );
    assert!(
        store.take_events().is_empty(),
        "票据 Drop 落闸清槽：事件流整体关闭（无历史残留）"
    );
}

/// ② 多桥隔离：A/B 两 store 各挂一座桥（各自 capacity），A 的 dispatch 只进
/// A 的捕获流；随后 B 的 dispatch 只进 B 的捕获流，A 的捕获流零增长。
#[test]
fn bridges_on_distinct_stores_are_capacity_isolated() {
    let buf_a = Arc::new(Mutex::new(Vec::new()));
    let buf_b = Arc::new(Mutex::new(Vec::new()));
    let mk = |buf: &Arc<Mutex<Vec<u8>>>| {
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_writer(Capture(Arc::clone(buf)))
            .finish()
    };
    let store_a = Arc::new(SyncStore::new(Step, NoFx));
    let store_b = Arc::new(SyncStore::new(Step, NoFx));
    let ticket_a = tracingx::bridge_events_to_tracing(&store_a, 4);
    let ticket_b = tracingx::bridge_events_to_tracing(&store_b, 64);

    // A 拍：只有 A 的桥在订阅者作用域内产出。
    tracing::subscriber::with_default(mk(&buf_a), || {
        store_a.dispatch(Tick::Tick);
    });
    let a_events = captured(&buf_a);
    assert!(!a_events.is_empty(), "A 桥有输出");
    assert!(captured(&buf_b).is_empty(), "B 桥不受 A dispatch 影响");

    // B 拍：B 的桥产出恰好 B 的事件；A 的捕获流零增长（容量与事件互不可见）。
    tracing::subscriber::with_default(mk(&buf_b), || {
        store_b.dispatch(Tick::Tick);
    });
    let b_events = captured(&buf_b);
    assert!(!b_events.is_empty(), "B 桥有输出");
    assert_eq!(
        captured(&buf_a).len(),
        a_events.len(),
        "A 桥捕获流不被 B dispatch 增长"
    );

    // 事件内容各自归属：捕获流只含本 store 的 target 行（每 dispatch 2 节点）。
    let lines_of = |bytes: &[u8]| -> usize {
        std::str::from_utf8(bytes)
            .expect("fmt 输出恒 UTF-8")
            .lines()
            .count()
    };
    assert_eq!(lines_of(&a_events), 2, "A：Enqueued+Reduced 两节点");
    assert_eq!(lines_of(&b_events), 2, "B：Enqueued+Reduced 两节点");

    drop(ticket_a);
    drop(ticket_b);
}
