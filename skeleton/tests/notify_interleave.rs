//! G13 变更通知（`skeleton/src/notify.rs`）契约级确定性交错矩阵（#267 批次 B）。
//!
//! 基线：#255 已在实现侧钉死五窗（`skeleton-infra/tests/async_notify.rs` 12 测，
//! sync_channel(0) 会合零 sleep），本文件不重做实现侧。按缺口索引 G13 的
//! Conc/Corr/Res 格补**契约层**可执行交错矩阵：fixture = notify.rs doctest
//! ToyStore 的强化形——收集窗锁内快照、锁外逐口投递、表存 Weak + 票据闭包
//! 持强引用（对齐 skeleton-infra/src/runtime/notify.rs `register()` 的
//! keep_alive 形态：强引用随票据存活，Drop = 定点摘除 + 释放强引用，恰一次），
//! 语义逐条对齐 notify.rs 的「投递序与退订窗口」与「消费侧防丢唤醒序」契约。
//!
//! 逐格映射（docs/audit/seven-dim-gap-index.md G13 节）：
//! - Conc ⑦ 并发订阅/退订×投递交错矩阵：`register_during_delivery_window_..`、
//!   `ticket_drop_while_publish_in_flight_..`、`subscribe_and_drop_both_inside_..`
//! - Corr 五窗可执行化（登记 vs 收集窗 / 取消清理窗 / 多 waiter 同水位）：同上
//!   三条 + `multi_sink_same_beat_same_version_..`
//! - Res 泄漏面/摘除闸（恰一次、无下溢、无泄漏）：`removal_gate_exactly_once_..`
//!
//! 确定性纪律：全部 mpsc 会合（在途信号 + 一次性门），零 sleep；**所有等待
//! 有界**（5s 超时分支，超时即 panic 带上下文）——任何一环失约都表现为红，
//! 不允许挂起。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use skeleton::Subscription;
use skeleton::notify::{Notify, NotifySink};

/// 全部有界等待的统一时限：超时即判红（挂起即缺陷，不允许无限等）。
const GATE: Duration = Duration::from_secs(5);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

type Ring = Arc<Mutex<Vec<(&'static str, u64)>>>;

fn ring_of(ring: &Ring) -> Vec<(&'static str, u64)> {
    lock(ring).clone()
}

/// 有界会合：`what` 信号未在 [`GATE`] 内到达即 panic（带上下文）。
fn expect_signal(rx: &Receiver<()>, what: &str) {
    if rx.recv_timeout(GATE).is_err() {
        panic!("交错会合超时（>{GATE:?}）：{what}");
    }
}

/// 探针投递口：记录本口收到的版本；可选一次性门（首拍发「在途」信号并阻塞到
/// 主线程放行），供主线程在投递在途期间做登记/退订交错。`Clone` + Arc 内核
/// = notify.rs doctest 同款共享形态。
#[derive(Clone)]
struct Probe {
    inner: Arc<Inner>,
}

struct Inner {
    name: &'static str,
    hits: Mutex<Vec<u64>>,
    ring: Ring,
    in_flight: Mutex<Option<Sender<()>>>,
    hold: Mutex<Option<Receiver<()>>>,
}

impl Probe {
    fn passive(name: &'static str, ring: &Ring) -> Self {
        Self {
            inner: Arc::new(Inner {
                name,
                hits: Mutex::new(Vec::new()),
                ring: Arc::clone(ring),
                in_flight: Mutex::new(None),
                hold: Mutex::new(None),
            }),
        }
    }

    /// 返回（探针, 在途信号收端, 放行发端）。门一次性：仅首个 publish 触发。
    fn gated(name: &'static str, ring: &Ring) -> (Self, Receiver<()>, Sender<()>) {
        let (in_tx, in_rx) = channel();
        let (hold_tx, hold_rx) = channel();
        (
            Self {
                inner: Arc::new(Inner {
                    name,
                    hits: Mutex::new(Vec::new()),
                    ring: Arc::clone(ring),
                    in_flight: Mutex::new(Some(in_tx)),
                    hold: Mutex::new(Some(hold_rx)),
                }),
            },
            in_rx,
            hold_tx,
        )
    }

    fn hits(&self) -> Vec<u64> {
        lock(&self.inner.hits).clone()
    }
}

impl NotifySink for Probe {
    fn publish(&self, version: u64) {
        let inner = &self.inner;
        lock(&inner.hits).push(version);
        lock(&inner.ring).push((inner.name, version));
        // 一次性门：发出「已在途」后阻塞到放行。等待有界：超时即 panic
        // （主线程先于放行失败/超时时，本口也判红而非挂死 scope join）。
        if let Some(tx) = lock(&inner.in_flight).take() {
            let _ = tx.send(());
        }
        if let Some(rx) = lock(&inner.hold).take() {
            if rx.recv_timeout(GATE).is_err() {
                panic!(
                    "门放行超时（>{GATE:?}）：探针「{}」版本 {} 投递无人放行",
                    inner.name, version
                );
            }
        }
    }
}

struct Slot {
    id: u64,
    sink: Weak<dyn NotifySink>,
}

/// 契约级 fixture：登记线性化点 = 收集窗（锁内快照、死槽跳过），锁外逐口
/// 投递（同拍同版本、登记序），票据闭包持强引用、Drop 定点摘除恰一次。
struct ToyBus {
    slots: Arc<Mutex<Vec<Slot>>>,
    next_id: AtomicU64,
}

impl ToyBus {
    fn new() -> Self {
        Self {
            slots: Arc::new(Mutex::new(Vec::new())),
            next_id: AtomicU64::new(0),
        }
    }

    fn slot_count(&self) -> usize {
        lock(&self.slots).len()
    }

    /// 一拍 = 收集窗（锁内）→ 锁外投递。表锁只覆盖收集窗（契约义务）。
    fn beat(&self, version: u64) {
        let snapshot: Vec<Arc<dyn NotifySink>> = lock(&self.slots)
            .iter()
            .filter_map(|s| s.sink.upgrade())
            .collect();
        for sink in snapshot {
            sink.publish(version);
        }
    }
}

impl Notify<u64> for ToyBus {
    fn subscribe_notify(&self, sink: impl NotifySink) -> Subscription<u64> {
        let sink: Arc<dyn NotifySink> = Arc::new(sink);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        lock(&self.slots).push(Slot {
            id,
            sink: Arc::downgrade(&sink),
        });
        let slots = Arc::clone(&self.slots);
        // 摘除闸（对齐 runtime/notify.rs register()）：强引用随票据闭包存活
        // （keep_alive）——表项存 Weak，票据 Drop = 定点摘除 + 释放强引用，
        // 恰一次（retain 按 id 定点，FnOnce 被 Drop 消费 ⇒ 双摘除不可表达）。
        Subscription::new(move || {
            lock(&slots).retain(|slot| slot.id != id);
            drop(sink);
        })
    }
}

#[test]
fn register_during_delivery_window_starts_at_next_beat_no_backfill() {
    let bus = ToyBus::new();
    let ring: Ring = Arc::new(Mutex::new(Vec::new()));
    let (a, in_flight, release) = Probe::gated("A", &ring);
    let b = Probe::passive("B", &ring);
    let ticket_a = bus.subscribe_notify(a.clone());

    std::thread::scope(|scope| {
        let worker = scope.spawn(|| bus.beat(1));
        // 会合：A.publish 已在途 ⇒ 本拍收集窗必已收口，beat 阻塞在门上。
        expect_signal(
            &in_flight,
            "A.publish 未进入在途（beat 未到达门：投递未发生）",
        );
        // 交错：投递在途期间完成登记 ⇒ 线性化点在本拍收集窗之后。
        let ticket_b = bus.subscribe_notify(b.clone());
        assert_eq!(a.hits(), [1], "在途口已收到本拍版本");
        assert_eq!(
            b.hits(),
            [],
            "收集窗后登记不补发本拍（登记线性化点=收集窗）"
        );
        assert_eq!(bus.slot_count(), 2);
        let _ = release.send(());
        worker.join().unwrap();
        // 下一拍起收信号：正序消费无丢唤醒，B 自版本 2 起连续。
        bus.beat(2);
        assert_eq!(a.hits(), [1, 2]);
        assert_eq!(b.hits(), [2]);
        drop(ticket_b);
    });
    assert_eq!(ring_of(&ring), [("A", 1), ("A", 2), ("B", 2)]);
    drop(ticket_a);
}

#[test]
fn ticket_drop_while_publish_in_flight_completes_after_drop_returns() {
    let bus = ToyBus::new();
    let ring: Ring = Arc::new(Mutex::new(Vec::new()));
    let (a, in_flight, release) = Probe::gated("A", &ring);
    let c = Probe::passive("C", &ring);
    let ticket_a = bus.subscribe_notify(a.clone());
    let ticket_c = bus.subscribe_notify(c.clone());

    std::thread::scope(|scope| {
        let worker = scope.spawn(|| bus.beat(7));
        expect_signal(
            &in_flight,
            "A.publish 未进入在途（beat 未到达门：投递未发生）",
        );
        // 交错：A.publish 仍阻塞在门上时退订——Drop 返回点可证调用未结束
        // （在途信号已收、放行未发），故其完成必发生在 Drop 返回之后。
        drop(ticket_a);
        assert_eq!(a.hits(), [7], "在途调用已开始（首拍版本已入列）");
        let _ = release.send(());
        worker.join().unwrap();
    });
    // 在途投递完成后不腐化注册表：A 收满本拍，同拍快照口 C 不受退订影响。
    assert_eq!(a.hits(), [7]);
    assert_eq!(c.hits(), [7]);
    assert_eq!(ring_of(&ring), [("A", 7), ("C", 7)]);
    assert_eq!(bus.slot_count(), 1, "退订定点摘除 A 槽");
    bus.beat(8);
    assert_eq!(a.hits(), [7], "摘除后不再开始新投递");
    assert_eq!(c.hits(), [7, 8]);
    drop(ticket_c);
}

#[test]
fn multi_sink_same_beat_same_version_delivered_in_registration_order() {
    let bus = ToyBus::new();
    let ring: Ring = Arc::new(Mutex::new(Vec::new()));
    let a = Probe::passive("A", &ring);
    let b = Probe::passive("B", &ring);
    let c = Probe::passive("C", &ring);
    let ticket_a = bus.subscribe_notify(a.clone());
    let ticket_b = bus.subscribe_notify(b.clone());
    let ticket_c = bus.subscribe_notify(c.clone());

    bus.beat(5);
    assert_eq!(ring_of(&ring), [("A", 5), ("B", 5), ("C", 5)], "登记序遍历");
    assert_eq!(a.hits(), [5]);
    assert_eq!(b.hits(), [5]);
    assert_eq!(c.hits(), [5]);

    drop(ticket_b);
    assert_eq!(bus.slot_count(), 2);
    bus.beat(6);
    assert_eq!(
        ring_of(&ring),
        [("A", 5), ("B", 5), ("C", 5), ("A", 6), ("C", 6)],
        "摘除口不收拍，幸存口登记序与同拍同版本不扰动"
    );
    assert_eq!(b.hits(), [5], "摘除口不再收拍");

    let d = Probe::passive("D", &ring);
    let ticket_d = bus.subscribe_notify(d.clone());
    bus.beat(7);
    assert_eq!(
        ring_of(&ring),
        [
            ("A", 5),
            ("B", 5),
            ("C", 5),
            ("A", 6),
            ("C", 6),
            ("A", 7),
            ("C", 7),
            ("D", 7)
        ],
        "重订按登记序追加在表尾"
    );
    assert_eq!(a.hits(), [5, 6, 7]);
    assert_eq!(c.hits(), [5, 6, 7]);
    assert_eq!(d.hits(), [7]);
    drop(ticket_a);
    drop(ticket_c);
    drop(ticket_d);
}

#[test]
fn removal_gate_exactly_once_no_leak_no_underflow() {
    let bus = ToyBus::new();
    let ring: Ring = Arc::new(Mutex::new(Vec::new()));
    let a = Probe::passive("A", &ring);
    let b = Probe::passive("B", &ring);
    let c = Probe::passive("C", &ring);
    let ticket_a = bus.subscribe_notify(a.clone());
    let ticket_b = bus.subscribe_notify(b.clone());
    let ticket_c = bus.subscribe_notify(c.clone());

    bus.beat(1);
    assert_eq!(a.hits(), [1]);
    assert_eq!(b.hits(), [1]);
    assert_eq!(c.hits(), [1]);

    drop(ticket_b);
    assert_eq!(bus.slot_count(), 2, "定点摘除：恰少一槽（非清表）");
    bus.beat(2);
    assert_eq!(a.hits(), [1, 2]);
    assert_eq!(c.hits(), [1, 2]);
    assert_eq!(
        b.hits(),
        [1],
        "摘除恰一次：B 槽永久失效，后续拍无下溢无再投递"
    );

    drop(ticket_a);
    drop(ticket_c);
    assert_eq!(
        bus.slot_count(),
        0,
        "全票据 Drop 后注册表回零（无订阅泄漏）"
    );
    bus.beat(3);
    assert_eq!(ring_of(&ring).len(), 5, "空表拍零投递");

    let d = Probe::passive("D", &ring);
    let ticket_d = bus.subscribe_notify(d.clone());
    assert_eq!(bus.slot_count(), 1);
    bus.beat(4);
    assert_eq!(d.hits(), [4], "全拆后重订即恢复投递");
    drop(ticket_d);
}

#[test]
fn subscribe_and_drop_both_inside_one_delivery_window() {
    let bus = ToyBus::new();
    let ring: Ring = Arc::new(Mutex::new(Vec::new()));
    let (a, in_flight, release) = Probe::gated("A", &ring);
    let c = Probe::passive("C", &ring);
    let d = Probe::passive("D", &ring);
    let ticket_a = bus.subscribe_notify(a.clone());
    let ticket_c = bus.subscribe_notify(c.clone());

    std::thread::scope(|scope| {
        let worker = scope.spawn(|| bus.beat(7));
        expect_signal(
            &in_flight,
            "A.publish 未进入在途（beat 未到达门：投递未发生）",
        );
        // 同一投递窗内双向交错：先订阅 D、再退订 A（在途口）。
        let ticket_d = bus.subscribe_notify(d.clone());
        drop(ticket_a);
        assert_eq!(bus.slot_count(), 2, "窗内增减订即时反映在注册表");
        let _ = release.send(());
        worker.join().unwrap();
        // 本拍 = 收集窗快照 [A, C]：D 不补发、A 在途完成、C 照收。
        assert_eq!(ring_of(&ring), [("A", 7), ("C", 7)]);
        assert_eq!(a.hits(), [7]);
        assert_eq!(c.hits(), [7]);
        assert_eq!(d.hits(), []);
        // D 的首信号在下一拍；表序 [C, D]（登记序，A 槽已摘）。
        bus.beat(8);
        assert_eq!(ring_of(&ring), [("A", 7), ("C", 7), ("C", 8), ("D", 8)]);
        assert_eq!(d.hits(), [8]);
        assert_eq!(a.hits(), [7]);
        drop(ticket_d);
    });
    drop(ticket_c);
}
