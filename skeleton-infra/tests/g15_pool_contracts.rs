#![cfg(feature = "pool")]
//! G15 池契约整改证据（gh-291，公共面）：事件-状态一致性（G15-D6）、缩容
//! 不夺借出与 watermark >1 合法中间态（G15-D4）、pending FIFO 溢出丢最旧与
//! 投递丢弃分账（G15-D1）、耗尽诊断读数正常态冒烟（G15-D5）。
//!
//! seq/订阅代次/resize 目标代次的 `u64::MAX` 耗尽注入是 crate 私有面，白盒
//! 测试住 `src/pool.rs` 的 `counter_exhaustion` mod（公共面无法注入 MAX）。
//! close/Drop 双路径与旧票据 inert 由 skeleton 侧与 `pool_audit_concurrent_
//! delivery.rs` 既有证据覆盖，不在此重复。

use skeleton::pool::{PoolAuditEvent, PoolAuditKind, PoolResizeError};
use skeleton_infra::pool::{AUDIT_RING_DEFAULT_CAP, PoolBase};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// deadline 等待（超时即红——禁无限等）。
fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < deadline, "wait_until 超时: {what}");
        thread::sleep(Duration::from_millis(2));
    }
}

/// G15-D6：事件只描述已提交状态——resize 审计回调内重入 `metrics()` 读到的
/// `max` 必须 = 本次已提交目标（先账本提交后发射）；拒绝事件回调读到的状态
/// 与拒绝前一致（入口拒绝零状态变更）。回调能在事件派发中取到账本锁完成
/// 重入读 = 「回调在所有内部锁之外执行」的行为级证明（持锁重入必死锁红）。
#[test]
fn resize_event_callback_observes_committed_state_only() {
    let pool = Arc::new(PoolBase::new(4, 2));
    let observed = Arc::new(Mutex::new(Vec::new()));
    let ticket = {
        let pool_cb = Arc::clone(&pool);
        let observed = Arc::clone(&observed);
        pool.subscribe_audit(AUDIT_RING_DEFAULT_CAP, move |event: &PoolAuditEvent| {
            // 重入：回调持无内部锁 ⇒ 直接读账本（持锁重入此处死锁即测试红）。
            let max = pool_cb.metrics().max;
            observed.lock().unwrap().push((event.kind, max));
        })
    };
    pool.resize(8, 4).unwrap();
    let rejected = pool.resize(0, 0);
    assert_eq!(rejected, Err(PoolResizeError::ZeroMax));
    drop(ticket);
    let observed = observed.lock().unwrap().clone();
    assert_eq!(
        observed,
        vec![
            (PoolAuditKind::Resized, 8),
            (PoolAuditKind::ResizeRejected, 8),
        ],
        "生效事件读到已提交新 max；拒绝事件读到的状态与拒绝前一致"
    );
}

/// G15-D4：缩容不夺借出——`watermark = borrowed/max` 在缩容中间态合法 >1；
/// 已借出句柄不受 resize 影响，归还时按新边界裁决（槽满丢弃 + 计数）。
#[test]
fn shrink_does_not_revoke_borrows_and_watermark_may_exceed_one() {
    let pool = PoolBase::new(4, 2);
    let ticket = pool.subscribe_audit(AUDIT_RING_DEFAULT_CAP, |_event| {});
    pool.note_borrow();
    pool.note_borrow();
    pool.note_borrow();
    pool.resize(2, 1).unwrap();
    let mid = pool.metrics();
    assert_eq!(mid.max, 2);
    assert_eq!(mid.borrowed, 3, "缩容不得夺借出");
    assert!(
        (mid.watermark - 1.5).abs() < f64::EPSILON,
        "watermark 合法 >1（3/2）"
    );
    pool.note_return();
    pool.note_return();
    pool.note_return();
    let end = pool.metrics();
    assert_eq!(end.borrowed, 0);
    assert_eq!(end.idle, 1, "按新 idle_cap=1 只留一件");
    assert_eq!(end.dropped_overflow, 2, "超边界归还丢弃 +1 计数");
    assert_eq!(end.watermark, 0.0);
    // 事件账本：Borrowed×3 → Resized → OverflowDropped/Returned/OverflowDropped。
    let events = pool.take_audit_events();
    let kinds: Vec<_> = events.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![
            PoolAuditKind::Borrowed,
            PoolAuditKind::Borrowed,
            PoolAuditKind::Borrowed,
            PoolAuditKind::Resized,
            PoolAuditKind::OverflowDropped,
            PoolAuditKind::Returned,
            PoolAuditKind::OverflowDropped,
        ]
    );
    let seqs: Vec<_> = events.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, vec![1, 2, 3, 4, 5, 6, 7], "事件 seq 严格单调连续");
    drop(ticket);
}

/// G15-D1：pending FIFO 溢出丢**最旧**并计入投递丢弃计数（与 ring 溢出
/// 分账）。确定性交错：在途派发者的回调阻塞于 gate，主线程在在途窗口内
/// emit 1499 件（全入 pending）——cap 1024 ⇒ 恰丢 475 条最旧。
#[test]
fn pending_fifo_overflow_discards_oldest_and_accounts_drops() {
    let pool = Arc::new(PoolBase::new(8, 8));
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let received = Arc::new(Mutex::new(Vec::new()));
    let entered = Arc::new(AtomicBool::new(false));
    let ticket = {
        let gate = Arc::clone(&gate);
        let received = Arc::clone(&received);
        let entered = Arc::clone(&entered);
        pool.subscribe_audit(4096, move |event: &PoolAuditEvent| {
            let (lock, cv) = &*gate;
            let mut open = lock.lock().unwrap();
            if !*open {
                entered.store(true, Ordering::Release);
                while !*open {
                    open = cv.wait(open).unwrap();
                }
            }
            received.lock().unwrap().push(event.seq);
        })
    };
    // 在途派发者：emit seq=1（Resized），回调首调用阻塞于 gate ⇒ inflight 窗开启。
    let dispatcher = {
        let pool = Arc::clone(&pool);
        thread::spawn(move || {
            pool.resize(8, 8).unwrap();
        })
    };
    wait_until("回调进入 gate 阻塞", || {
        entered.load(Ordering::Acquire)
    });
    // 在途窗口内 1499 件全进 pending FIFO（cap 1024 ⇒ 丢最旧 475 条）。
    for _ in 0..1499 {
        pool.resize(8, 8).unwrap();
    }
    assert_eq!(
        pool.audit_delivery_drops(),
        475,
        "在途窗口内的溢出丢弃即时计数（丢最旧发生在 push 溢出时）"
    );
    {
        let (lock, cv) = &*gate;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }
    dispatcher.join().unwrap();
    wait_until("补投完成", || received.lock().unwrap().len() == 1025);
    drop(ticket);
    let received = received.lock().unwrap().clone();
    assert_eq!(received.len(), 1025, "1 直投 + 1024 补投");
    assert_eq!(received[0], 1, "在途者首件直投");
    assert_eq!(received[1], 477, "FIFO 丢最旧：seq 2..=476 被丢");
    assert_eq!(*received.last().unwrap(), 1500);
    assert_eq!(pool.audit_delivery_drops(), 475, "投递丢弃分账恰 475");
}

/// G15-D5：耗尽诊断读数公共面冒烟——正常生命周期恒 0（MAX 注入在白盒
/// `src/pool.rs::counter_exhaustion`）。
#[test]
fn exhaustion_diagnostics_read_zero_in_normal_lifetime() {
    let pool = PoolBase::new(2, 1);
    let ticket = pool.subscribe_audit(4, |_event| {});
    pool.resize(2, 1).unwrap();
    pool.note_borrow();
    pool.note_return();
    drop(ticket);
    assert_eq!(pool.audit_seq_exhausted(), 0);
    assert_eq!(pool.audit_gen_exhausted(), 0);
}

/// 环容量上界：cap=1 恒保最新一件（丢最旧），`take_audit_events` 随取随清。
#[test]
fn audit_ring_cap_one_keeps_only_newest_event() {
    let pool = PoolBase::new(4, 2);
    let ticket = pool.subscribe_audit(1, |_event| {});
    pool.note_borrow();
    pool.note_borrow();
    pool.note_borrow();
    let ring = pool.take_audit_events();
    assert_eq!(ring.len(), 1, "cap=1 恒保最新");
    assert_eq!(ring[0].seq, 3);
    assert!(pool.take_audit_events().is_empty(), "环随取随清");
    drop(ticket);
}
