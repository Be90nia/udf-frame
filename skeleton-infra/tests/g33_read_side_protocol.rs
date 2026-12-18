#![cfg(feature = "runtime")]
//! G33-D1/D6 读侧协议回归：`take_events` 的 drain-and-clear 线性化语义、ring
//! cap 边界（0 规范化 / 1 / N）、`ring_overwrites` 精确计数与「callback seq
//! gap 禁止单独归因 ring overflow」的归因分离。
//!
//! 并发切分确定性：seq 分配与入环在同一审计锁临界区内（环序 = seq 序），
//! `take_events` 是该锁内的 drain——任意两次 take 之间的事件互斥不重叠 ⇒ 全局
//! seq 域无重复无遗漏（回调补投的事件同集校验）。

use std::collections::HashSet;
use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use skeleton::{Effect, EffectRuntime, EffectWriter, Reducer, Store as _};
use skeleton_infra::audit::AuditStreamState;
use skeleton_infra::runtime::SyncStore as Store;

/// 计数 reducer（无效果 ⇒ 事件面只有 Enqueued/Reduced，每拍恒 2 事件）。
struct Counter;

impl Reducer for Counter {
    type State = u64;
    type Action = u64;
    type Op = Infallible;
    fn initial(&self) -> u64 {
        0
    }
    fn reduce(&self, s: &u64, a: u64, _out: &mut EffectWriter<u64, Infallible>) -> u64 {
        s + a
    }
}

struct NoFx;

impl EffectRuntime<u64, Infallible> for NoFx {
    fn run(&mut self, _effect: Effect<u64, Infallible>, _back: &skeleton::ActionSender<u64>) {}
}

// ── ① drain-and-clear：一次取走、二次为空、环容量保留复用 ─────────────────

#[test]
fn take_events_is_drain_and_clear_with_capacity_reuse() {
    let store = Store::new(Counter, NoFx);
    let _ticket = store.subscribe_events(16, |_| {});

    store.dispatch(1u64);
    let first = store.take_events();
    assert_eq!(first.len(), 2, "一次 dispatch 恒两事件（Enqueued+Reduced）");
    assert!(
        first.windows(2).all(|w| w[1].seq == w[0].seq + 1),
        "订阅窗内环视图 seq 连续（历史窗完整形态）：{first:?}"
    );

    // 清空语义：drain 之后再次 take = 空（消费即离环，非快照重复读）。
    assert!(
        store.take_events().is_empty(),
        "take_events = drain-and-clear（非 snapshot）：二次取走必须为空"
    );

    // 环容量保留复用：drain 后新事件照常入环（容量不因消费而缩）。
    store.dispatch(2u64);
    let second = store.take_events();
    assert_eq!(second.len(), 2, "drain 后环照常入账");
    assert!(
        second[0].seq > first[1].seq,
        "seq 跨消费窗单调递增：{} > {}",
        second[0].seq,
        first[1].seq
    );
}

// ── ② ring cap=0 规范化为 1；cap=1 边界：环恒留最新一件 + 覆盖精确计数 ────

#[test]
fn ring_cap_zero_normalizes_to_one_and_one_cap_counts_overwrites_exactly() {
    let store = Store::new(Counter, NoFx);
    let _ticket = store.subscribe_events(0, |_| {});

    let s: AuditStreamState = _ticket.stream_state().expect("订阅在");
    assert_eq!(s.ring_cap, 1, "cap=0 在订阅点规范化为 1");
    assert_eq!(s.ring_len, 0);
    assert_eq!(s.ring_overwrites, 0);

    for i in 0..3u64 {
        store.dispatch(i);
    }
    let s: AuditStreamState = _ticket.stream_state().expect("订阅在");
    assert_eq!(s.ring_len, 1, "cap=1 ⇒ 环恒留最新一件");
    assert_eq!(
        s.ring_overwrites, 5,
        "6 事件（3 拍 × 2）进 cap=1 环 ⇒ 覆盖恰 5 次（精确计数）"
    );
    assert_eq!(
        s.first_seq, s.last_seq,
        "cap=1 时历史窗只有最新事件（first == last）"
    );
    let ring = store.take_events();
    assert_eq!(ring.len(), 1, "读侧与快照一致：环内一件");
}

// ── ③ cap=N 饱和：覆盖数 = 进环事件数 − 环容量（历史窗 gap 精确归因）──────

#[test]
fn ring_saturation_gap_is_attributed_to_overwrites_counter() {
    let store = Store::new(Counter, NoFx);
    let _ticket = store.subscribe_events(4, |_| {});

    let rounds = 8u64;
    for i in 0..rounds {
        store.dispatch(i);
    }
    let s = _ticket.stream_state().expect("订阅在");
    assert_eq!(s.ring_len, 4);
    assert_eq!(
        s.ring_overwrites,
        rounds * 2 - 4,
        "16 事件进 cap=4 环 ⇒ 覆盖恰 12 次：{}",
        s.ring_overwrites
    );
    // first..=last 是覆盖后的窗口；环内 4 件连续（窗口内无 gap）。
    let ring = store.take_events();
    assert_eq!(ring.len(), 4);
    assert!(
        ring.windows(2).all(|w| w[1].seq == w[0].seq + 1),
        "历史窗内连续；窗外的丢失已由 ring_overwrites 精确计数"
    );
}

// ── ④ 并发 emit 与 take 的切分：全局 seq 域无重复无遗漏 ────────────────────

#[test]
fn concurrent_emit_and_take_partition_the_seq_domain_without_overlap() {
    let store = Arc::new(Store::new(Counter, NoFx));
    let _ticket = store.subscribe_events(2048, |_| {});

    const THREADS: usize = 4;
    const ROUNDS: u64 = 100;
    let taken_total = Arc::new(AtomicUsize::new(0));
    let mut seen_global = HashSet::new();
    let mut emitters = Vec::new();
    for _ in 0..THREADS {
        let st = Arc::clone(&store);
        emitters.push(thread::spawn(move || {
            for i in 0..ROUNDS {
                st.dispatch(i);
            }
        }));
    }
    // 消费者与 emit 并发：每次 take 收到的 seq 全局唯一（drain 离环 ⇒ 不再现）。
    let mut dup = None;
    while emitters.iter().any(|h| !h.is_finished()) {
        for e in store.take_events() {
            if !seen_global.insert(e.seq) {
                dup = Some(e.seq);
            }
        }
        let _ = taken_total.fetch_add(1, Ordering::Relaxed);
    }
    for h in emitters {
        h.join().expect("emitter");
    }
    for e in store.take_events() {
        if !seen_global.insert(e.seq) {
            dup = Some(e.seq);
        }
    }
    assert_eq!(dup, None, "take 与并发 emit 的切分无重复（drain 线性化）");
    let expected = THREADS as u64 * ROUNDS * 2;
    assert_eq!(
        seen_global.len() as u64,
        expected,
        "seq 域无遗漏：{} 条全部恰好出现一次",
        expected
    );
    // 连续性：锁内分配 ⇒ 1..=expected 无空洞（历史窗完整形态）。
    let (min, max) = seen_global
        .iter()
        .fold((u64::MAX, 0), |(lo, hi), &s| (lo.min(s), hi.max(s)));
    assert_eq!((min, max), (1, expected), "seq 从 1 起连续分配");
    assert!(taken_total.load(Ordering::Relaxed) >= 1);
}

// ── ⑤ callback seq gap ≠ ring overflow：重入抑制 gap 的归因分离 ───────────

#[test]
fn reentrant_suppression_gap_is_not_ring_overflow_nor_delivery_drop() {
    let store = Arc::new(Store::new(Counter, NoFx));
    let delivered = Arc::new(Mutex::new(Vec::new()));
    let reentered = Arc::new(AtomicUsize::new(0));
    let weak = Arc::downgrade(&store);
    let d = Arc::clone(&delivered);
    let r = Arc::clone(&reentered);
    let _ticket = store.subscribe_events(64, move |e| {
        d.lock().expect("delivered lock").push(e.seq);
        // 首件回调内重入 dispatch（sender 面，纯准入）：事件只录环不进回调。
        if r.swap(1, Ordering::SeqCst) == 0 {
            if let Some(st) = weak.upgrade() {
                assert!(st.sender().dispatch(2), "重入件已入队");
            }
        }
    });

    store.dispatch(1u64);
    drop(_ticket);

    let delivered = Arc::try_unwrap(delivered)
        .ok()
        .map(|m| m.into_inner().expect("delivered lock"))
        .expect("sole owner");
    assert!(
        delivered.len() >= 3,
        "重入件的 seq 在 callback 视图缺失（gap 形态）：{delivered:?}"
    );
    let _ = store.take_events(); // 环视图完整（重入件已录环），此处只清场
    assert_eq!(
        delivered,
        vec![1, 3, 4],
        "callback 缺 seq=2（重入抑制），环视图完整：{delivered:?}"
    );
}
