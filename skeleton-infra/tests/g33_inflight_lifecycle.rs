#![cfg(feature = "runtime")]
//! G33-D2/D7 在途 callback 生命周期交错表：Drop/replace **不等待**已进入用户
//! 回调的在途派发者，只阻止旧代次**后续**回调被启动；旧代次排队事件作废不泄
//! 漏进新代次；替换后新旧 callback 可短暂并发重叠（单槽 replace 语义下不保证
//! 跨代次全局串行）。
//!
//! 交错表（每行一个确定性测试，全程 channel 握手禁 sleep 竞速）：
//!
//! | 交错 | 断言 |
//! |---|---|
//! | old blocked → replace → new emit → new callback start → old release | old 恰完成在途一件、后续零命中；new 正常；重叠窗口可见 |
//! | old blocked → ticket Drop → emitter 返回 → old release | Drop 不等在途；流关闭；old 恰完成一次 |

use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use skeleton::{Effect, EffectRuntime, EffectWriter, Reducer, Store as _};
use skeleton_infra::runtime::SyncStore as Store;

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);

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

/// 交错一：old callback blocked → replace → **新代次 callback 已开始** → old
/// release → old 完成后不再被调用。
///
/// D7 裁决钉死三点：① replace 不等在途（old 可在新代次已启动后才返回）；
/// ② 新旧 callback 存在并发重叠窗口（不保证跨代次全局串行）；③ old 完成
/// 在途一件后旧代次后续调用被阻止。
#[test]
fn replace_overlaps_with_inflight_callback_and_blocks_later_old_calls() {
    let store = Arc::new(Store::new(Counter, NoFx));
    let (old_entered_tx, old_entered_rx) = mpsc::channel::<()>();
    let (old_release_tx, old_release_rx) = mpsc::channel::<()>();
    let old_seen = Arc::new(Mutex::new(Vec::new()));
    let (new_started_tx, new_started_rx) = mpsc::channel::<()>();

    let old_seen_cb = Arc::clone(&old_seen);
    let old = store.subscribe_events(64, move |e| {
        let mut seen = old_seen_cb.lock().expect("old seen lock");
        seen.push(e.seq);
        // 只在首件进入时阻塞（在途窗口）；补投件不再阻塞（直接记录）。
        let first_entry = seen.len() == 1;
        drop(seen);
        if first_entry {
            old_entered_tx.send(()).expect("old entered channel");
            old_release_rx
                .recv_timeout(HANDSHAKE_TIMEOUT)
                .expect("old callback released");
        }
    });

    // 窗口打开：old callback 已进入且阻塞。
    let st = Arc::clone(&store);
    let emitter = thread::spawn(move || st.dispatch(1u64));
    old_entered_rx
        .recv_timeout(HANDSHAKE_TIMEOUT)
        .expect("old callback entered");

    // 替换订阅（新代次装槽；旧代次 pending 作废），随后新代次事件启动新 callback。
    let new_seen = Arc::new(Mutex::new(Vec::new()));
    let new_seen_cb = Arc::clone(&new_seen);
    let started_tx = new_started_tx;
    let _new = store.subscribe_events(64, move |e| {
        new_seen_cb.lock().expect("new seen lock").push(e.seq);
        // 新代次首件 = 新 callback 已开始（重叠窗口的信号）。
        started_tx.send(()).expect("new started channel");
    });

    // 并发 emit 用 **sender 纯准入**（不等完成边界——`store.dispatch` 的完成
    // 边界会被阻塞中的 old callback 卡死）：Enqueued 事件在准入路径同步产生，
    // 回调在途窗口 ⇒ 入新代次 pending 并由本线程立即派发 ⇒ **新代次 callback
    // 在 old 仍阻塞时启动**（D7：单槽 replace 不保证跨代次全局串行——重叠
    // 窗口的确定性构造）。
    let sender = store.sender();
    assert!(sender.dispatch(2u64), "并发件已入队");
    new_started_rx
        .recv_timeout(HANDSHAKE_TIMEOUT)
        .expect("new generation callback started while old still blocked");
    assert_eq!(
        new_seen.lock().expect("new seen lock").len(),
        1,
        "新代次 callback 已启动并处理首件（此刻 old 仍在途）"
    );

    // 放行 old：在途一件完成于 replace 之后（Drop/replace 不等待在途）；旧代次
    // 后续派发权已失效——emitter(1) 恢复后凭代次对账退出、随后排空环流继续
    // 推进（Reduced 件与新准入件的投递全走新代次）。
    old_release_tx.send(()).expect("release old");
    emitter.join().expect("emitter thread");
    drop(old);

    let old_events = old_seen.lock().expect("old seen lock").clone();
    assert_eq!(
        old_events,
        vec![1],
        "old 只完成在途一件（补投窗内无新件——其 pending 已随换代作废）"
    );

    // 后续事件只进新代次：old 零新增命中（旧代次后续调用被阻止）。
    store.dispatch(3u64);
    assert_eq!(
        old_seen.lock().expect("old seen lock").len(),
        1,
        "old 完成在途一件后零新增（旧代次后续回调被阻止）"
    );
    // 新代次收齐：sender 件的 Enqueued(2) + emitter(1) 恢复后推进的 Reduced(3)
    // 与 Reduced(4) + dispatch(3) 的两件(5,6)。
    assert_eq!(
        new_seen.lock().expect("new seen lock").clone(),
        vec![2, 3, 4, 5, 6],
        "新代次收齐自己窗内的全部事件（逐 seq）：{:?}",
        new_seen.lock().expect("new seen lock")
    );
    let new_events = new_seen.lock().expect("new seen lock").clone();
    assert!(
        new_events.iter().all(|s| *s > 1),
        "新代次只收自己窗内事件（旧 pending 不泄漏）：{new_events:?}"
    );
}

/// 交错二：old blocked → ticket Drop → dispatch 返回（**Drop 不等在途**的
/// dispatch 侧证据：emitter 不被阻塞的 callback 挂死）→ release old → old 恰
/// 完成一次，流已关闭（后续 emit 零记录）。
#[test]
fn ticket_drop_does_not_wait_for_inflight_callback() {
    let store = Arc::new(Store::new(Counter, NoFx));
    let (entered_tx, entered_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_cb = Arc::clone(&calls);

    let ticket = store.subscribe_events(64, move |_e| {
        if calls_cb.fetch_add(1, Ordering::SeqCst) == 0 {
            entered_tx.send(()).expect("entered channel");
            release_rx
                .recv_timeout(HANDSHAKE_TIMEOUT)
                .expect("released");
        }
    });

    let st = Arc::clone(&store);
    let emitter = thread::spawn(move || st.dispatch(1u64));
    entered_rx
        .recv_timeout(HANDSHAKE_TIMEOUT)
        .expect("callback entered");

    // 在途窗口内 Drop 票据。**不等待在途**的证据形态：Drop 在独立线程执行，
    // 完成信号有界送达——若实现缺陷（Drop 等在途回调静止），信号超时红而非
    // 测试死锁（emit 线程 = 回调线程，同步内联派发）。
    let (dropped_tx, dropped_rx) = mpsc::channel::<()>();
    let dropper = thread::spawn(move || {
        drop(ticket);
        dropped_tx.send(()).expect("dropped channel");
    });
    dropped_rx
        .recv_timeout(HANDSHAKE_TIMEOUT)
        .expect("ticket drop returned while callback still blocked (drop does not wait)");

    // Drop 已线性化（闸落、槽清）而在途回调仍阻塞：准入一件（sender 面 =
    // 纯准入，不等完成边界——完成边界会被阻塞中的 old callback 卡死）。
    // 闸落 ⇒ 它被排空时零事件（store.dispatch 的完成边界等 emitter(1)，
    // 这里用纯准入避免与在途阻塞耦合）。
    assert!(store.sender().dispatch(2u64), "并发件已入队");
    assert!(
        store.take_events().is_empty(),
        "Drop 后流关闭（subscription-lifetime history，G33-D8）"
    );

    // 放行：在途者恰完成一次（不被 Drop 路径重复析构/重复调用）；其排空循环
    // 随后清准入件（闸落 ⇒ 零事件），dispatch(1) 完成返回。
    release_tx.send(()).expect("release");
    emitter.join().expect("emitter thread");
    dropper.join().expect("dropper thread");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "在途 callback 恰完成一次（Drop 不等它、也不重复调用它）"
    );
}
