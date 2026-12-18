#![cfg(feature = "runtime")]
//! G33-D8 订阅生命周期历史回归：AuditTicket Drop 销毁整份 AuditSink——环历史
//! 是 **subscription-lifetime volatile history**（Drop 后 `take_events` 为空、
//! `stream_state` 为 `None`），不是 store 级持久历史；重订阅开新环但 store 级
//! `seq` 继续递增（身份不重置，禁跨订阅窗复用）。

use std::convert::Infallible;
use std::sync::Arc;

use skeleton::{Effect, EffectRuntime, EffectWriter, Reducer, Store as _};
use skeleton_infra::audit::AuditStreamState;
use skeleton_infra::runtime::SyncStore as Store;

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

/// Drop 后：环空、快照 None；重订阅：seq 不重置、新环从零记、代次递增。
#[test]
fn ticket_drop_ends_ring_history_and_resubscribe_keeps_seq_monotonic() {
    let store = Store::new(Counter, NoFx);
    let ticket_a = store.subscribe_events(16, |_| {});

    store.dispatch(1u64);
    let a_state: AuditStreamState = ticket_a.stream_state().expect("订阅在");
    assert_eq!(a_state.generation, 1, "首个订阅 = 代次 1");
    let a_last = a_state.last_seq.expect("订阅窗内环非空");

    // 现役票据 Drop：整份槽退役——环历史随之消失（volatile，非 durable）。
    drop(ticket_a);
    assert!(
        store.take_events().is_empty(),
        "Drop 销毁环历史：take_events 为空（subscription-lifetime volatile history）"
    );

    // Drop 后的票据快照 = None（订阅已退役；retired ticket 不得谎报快照）。
    // 用 dropped 票据的值再读一次：slot 已被移除 ⇒ None。
    let dropped_ticket = {
        // 重新订阅再立即被顶掉，制造「代次失配的退役票据」读 None 的形态。
        let t = store.subscribe_events(16, |_| {});
        let retired = store.subscribe_events(16, |_| {}); // 顶掉 t
        drop(retired);
        t
    };
    assert_eq!(
        dropped_ticket.stream_state(),
        None,
        "代次失配（被替换）的票据 stream_state = None"
    );

    // 重订阅：seq 继续递增（store 级计数器不随订阅窗重置——禁身份复用）。
    let ticket_b = store.subscribe_events(16, |_| {});
    store.dispatch(2u64);
    // 快照先于 drain（drain-and-clear ⇒ 之后 ring_len/first/last 归零）。
    let b_state: AuditStreamState = ticket_b.stream_state().expect("新订阅在");
    let ring = store.take_events();
    assert!(!ring.is_empty(), "重订阅后新事件照常入新环");
    assert!(
        ring[0].seq > a_last,
        "重订阅 seq 不重置：{} > 旧窗终点 {}（跨订阅窗单调）",
        ring[0].seq,
        a_last
    );
    assert!(
        b_state.generation > a_state.generation,
        "重订阅换代次严格递增（单槽 replace 计数）：{} > {}",
        b_state.generation,
        a_state.generation
    );
    assert_eq!(b_state.ring_overwrites, 0, "新环从零起算（新槽新历史）");
    assert_eq!(b_state.first_seq, ring.first().map(|e| e.seq));
    assert_eq!(b_state.last_seq, ring.last().map(|e| e.seq));
}

/// 持有票据期间重复消费：drain-and-clear 不影响「历史窗仍在记录」——票据
/// 活着 ⇒ 环活着（与 D8 对照：消亡只随票据 Drop 发生）。
#[test]
fn live_ticket_keeps_recording_across_repeated_takes() {
    let store = Arc::new(Store::new(Counter, NoFx));
    let ticket = store.subscribe_events(64, |_| {});

    let st = Arc::clone(&store);
    let mut total = 0usize;
    for round in 0..4u64 {
        st.dispatch(round);
        let drained = st.take_events();
        assert_eq!(drained.len(), 2, "每拍恒两事件");
        total += drained.len();
    }
    let live: AuditStreamState = ticket.stream_state().expect("票据活着");
    assert_eq!(live.ring_len, 0, "全部已被消费（drain 离环）");
    assert_eq!(live.ring_overwrites, 0, "容量足够 ⇒ 零覆盖");
    assert_eq!(total, 8);
    drop(ticket);
    store.dispatch(9u64);
    assert!(store.take_events().is_empty(), "票据 Drop 后流关（D8）");
}
