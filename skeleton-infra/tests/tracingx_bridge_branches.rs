//! G42-1/G42-3（issue#257）：tracing 桥九分支的桥级端到端覆盖 + 并发 seq 单调性。
//!
//! 原覆盖 3/9（enqueued/reduced/effect_interrupted，见 `src/tracingx.rs` 内联测）；
//! 本文件补齐其余六分支：`effect_forwarded` / `reducer_interrupted` / `notified`
//! / `rejected` / `feedback_budget_exceeded` / `segment_effect_overflow`。每条
//! 测试断言 **转译产物**（target `skeleton::audit` + `kind` 节点名 + `seq` 字段
//! 词表），而非仅「不 panic」。六分支全部经公开 API 真实触发对应运行时节点，
//! 实现零改动、零 `cfg(test)` 注入。
//!
//! G42-3 复核证据（并发面）：多线程 dispatch 下，桥输出的 `seq` 提取序列必须
//! **严格单调且完整无缺**（上游串行派发：`seq` 于环锁临界区内分配 ⇒ 环序=seq
//! 序；单在途派发者 + 待投递 FIFO 按 seq 序补投 ⇒ 回调串行调用，单事件的 fmt
//! write 序不会被并发交错——本测试即桥侧独立证据，复核结论落 defects.md）。

#![cfg(feature = "tracing")]

use skeleton::{
    ActionSender, Effect, EffectRuntime, EffectWriter, Infallible, NoFx, Reducer, Store as _,
};
use skeleton_infra::runtime::{AdmissionOutcome, SyncStore};
use skeleton_infra::tracingx;
use std::sync::{Arc, Mutex};

enum Tick {
    Tick,
}

enum Sweep {
    Sweep,
}

// ── 夹具：每个分支一个真实触发配方 ──────────────────────────────────────────

/// `effect_forwarded`：正常 reduce 推一条 Run，交由良性解释器收下。
struct Forwarder;

impl Reducer for Forwarder {
    type State = u32;
    type Action = Tick;
    type Op = Sweep;
    fn initial(&self) -> u32 {
        0
    }
    fn reduce(&self, s: &u32, _: Tick, out: &mut EffectWriter<Tick, Sweep>) -> u32 {
        out.push(Effect::Run {
            id: skeleton::EffectId::new(1),
            op: Sweep::Sweep,
        });
        s + 1
    }
}

/// 良性解释器：Run 一到即静默归还（对照 `BoomFx` 的 panic 配方）。
struct QuietFx;

impl EffectRuntime<Tick, Sweep> for QuietFx {
    fn run(&mut self, _: Effect<Tick, Sweep>, _: &ActionSender<Tick>) {}
}

/// `reducer_interrupted`：reduce 一到即 panic（桥零吞，panic 照常传播）。
struct Crasher;

impl Reducer for Crasher {
    type State = u32;
    type Action = Tick;
    type Op = Infallible;
    fn initial(&self) -> u32 {
        0
    }
    fn reduce(&self, _: &u32, _: Tick, _o: &mut EffectWriter<Tick>) -> u32 {
        panic!("reducer drill");
    }
}

/// 朴素步进器（`notified` / `rejected` / 并发 seq 复核共用）。
struct Step;

impl Reducer for Step {
    type State = u32;
    type Action = u32;
    type Op = Infallible;
    fn initial(&self) -> u32 {
        0
    }
    fn reduce(&self, s: &u32, a: u32, _o: &mut EffectWriter<u32>) -> u32 {
        s + a
    }
}

/// `feedback_budget_exceeded`：每笔 action 自回灌一笔 Emit——链深撞
/// `FEEDBACK_DEPTH_BUDGET = 64` 即止步 + 事件（非 panic 非静默）。
struct SelfFeed;

impl Reducer for SelfFeed {
    type State = u32;
    type Action = u32;
    type Op = Infallible;
    fn initial(&self) -> u32 {
        0
    }
    fn reduce(&self, s: &u32, a: u32, out: &mut EffectWriter<u32>) -> u32 {
        out.push(Effect::Emit(a));
        s + 1
    }
}

/// `segment_effect_overflow`：单次 reduce 推 3 条效果，撞 `cap = 2` ⇒
/// 整次转换被拒（全有或全无，零转发）。
struct Burst;

impl Reducer for Burst {
    type State = u32;
    type Action = u32;
    type Op = Infallible;
    fn initial(&self) -> u32 {
        0
    }
    fn reduce(&self, s: &u32, _: u32, out: &mut EffectWriter<u32>) -> u32 {
        for _ in 0..3 {
            out.push(Effect::Emit(1));
        }
        s + 1
    }
}

// ── fmt 订阅者写捕集器（形态照 src/tracingx.rs 内联测）──────────────────────

#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        // 偏差申报：tracing-subscriber 生态件锁形态，本 crate 零新依赖纪律下
        // 不可换无锁写；测试专件，锁竞争不存在（并发复核的写入由上游审计回调
        // 串行化——同一 store 同一时刻至多一个在途派发者）。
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

type CaptureBuf = Arc<Mutex<Vec<u8>>>;

fn captured_output(buf: &CaptureBuf) -> String {
    String::from_utf8(buf.lock().expect("capture buffer lock").clone()).expect("fmt 输出恒 UTF-8")
}

// ── 六分支桥级端到端测试 ────────────────────────────────────────────────────

/// `effect_forwarded`：Run 效果交到良性解释器 ⇒ 转译产物含节点名与序号。
#[test]
fn bridge_emits_effect_forwarded_branch() {
    let buf: CaptureBuf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Capture(Arc::clone(&buf)))
        .finish();
    let store = SyncStore::new(Forwarder, QuietFx);
    let _ticket = tracingx::bridge_events_to_tracing(&store, 64);
    tracing::subscriber::with_default(subscriber, || {
        store.dispatch(Tick::Tick);
    });
    drop(_ticket);
    let out = captured_output(&buf);
    assert!(out.contains("skeleton::audit"), "target 可过滤：{out}");
    assert!(
        out.contains("kind=\"effect_forwarded\""),
        "转发节点必须入桥：{out}"
    );
    assert!(out.contains("seq="), "单调序号入字段：{out}");
}

/// `reducer_interrupted`：reducer panic 留痕入桥，panic 本身照常传播。
#[test]
fn bridge_emits_reducer_interrupted_branch() {
    let buf: CaptureBuf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Capture(Arc::clone(&buf)))
        .finish();
    let store = SyncStore::new(Crasher, NoFx);
    let _ticket = tracingx::bridge_events_to_tracing(&store, 64);
    let panicked = tracing::subscriber::with_default(subscriber, || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| store.dispatch(Tick::Tick)))
    })
    .is_err();
    assert!(panicked, "reducer panic 必须照常传播（桥零吞）");
    let out = captured_output(&buf);
    assert!(
        out.contains("kind=\"reducer_interrupted\""),
        "reducer 中断节点必须入桥：{out}"
    );
}

/// `notified`：本地订阅者同拍真被调用 ⇒ 通知节点入桥（回调计数 = 正向控制，
/// 防「闸开着但没人被调」的假绿）。
#[test]
fn bridge_emits_notified_branch() {
    let buf: CaptureBuf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Capture(Arc::clone(&buf)))
        .finish();
    let store = SyncStore::new(Step, NoFx);
    let _ticket = tracingx::bridge_events_to_tracing(&store, 64);
    let notified_hits = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let hits = Arc::clone(&notified_hits);
    let _local = store.subscribe_local(move |_| {
        hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    tracing::subscriber::with_default(subscriber, || {
        store.dispatch(1);
    });
    assert!(
        notified_hits.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "本地订阅者必须真被调用（正向控制）"
    );
    let out = captured_output(&buf);
    assert!(
        out.contains("kind=\"notified\""),
        "通知节点必须入桥（当拍真有订阅回调被调用）：{out}"
    );
}

/// `rejected`：闭门后 `try_dispatch` ⇒ 显式 typed 拒绝 + 拒绝节点入桥。
#[test]
fn bridge_emits_rejected_branch() {
    let buf: CaptureBuf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Capture(Arc::clone(&buf)))
        .finish();
    let store = SyncStore::new(Step, NoFx);
    let _ticket = tracingx::bridge_events_to_tracing(&store, 64);
    store.close();
    let outcome = tracing::subscriber::with_default(subscriber, || store.try_dispatch(1));
    assert!(
        matches!(outcome, AdmissionOutcome::Closed),
        "闭门后必须 typed 拒绝：{outcome:?}"
    );
    let out = captured_output(&buf);
    assert!(out.contains("kind=\"rejected\""), "拒绝节点必须入桥：{out}");
}

/// `feedback_budget_exceeded`：Emit 自回灌链撞深度预算 ⇒ 止步事件入桥。
#[test]
fn bridge_emits_feedback_budget_exceeded_branch() {
    let buf: CaptureBuf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Capture(Arc::clone(&buf)))
        .finish();
    let store = SyncStore::new(SelfFeed, NoFx);
    let _ticket = tracingx::bridge_events_to_tracing(&store, 256);
    tracing::subscriber::with_default(subscriber, || {
        store.dispatch(1); // 必须自行返回（预算止步，非 panic 非静默）
    });
    assert!(
        store.feedback_budget_exceeded() >= 1,
        "预算止步计数必须推进（正向控制）"
    );
    let out = captured_output(&buf);
    assert!(
        out.contains("kind=\"feedback_budget_exceeded\""),
        "预算止步节点必须入桥：{out}"
    );
}

/// `segment_effect_overflow`：单次 reduce 超 per-reducer 分段预算 ⇒ 整次转换
/// 被拒 + 溢出节点入桥。
#[test]
fn bridge_emits_segment_effect_overflow_branch() {
    let buf: CaptureBuf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Capture(Arc::clone(&buf)))
        .finish();
    let store = SyncStore::new(Burst, NoFx);
    store.set_segment_effect_budget(2); // 夹具单次推 3 条 ⇒ 必溢出
    let _ticket = tracingx::bridge_events_to_tracing(&store, 64);
    tracing::subscriber::with_default(subscriber, || {
        store.dispatch(1); // legacy dispatch 在溢出上不 panic
    });
    assert!(
        store.segment_effect_overflow_count() >= 1,
        "分段溢出计数必须推进（正向控制）"
    );
    let out = captured_output(&buf);
    assert!(
        out.contains("kind=\"segment_effect_overflow\""),
        "分段溢出节点必须入桥：{out}"
    );
}

// ── G42-3 复核证据：并发 dispatch 下桥输出 seq 严格单调且无缺失 ─────────────

/// 4 线程 × 25 笔 dispatch，全部经同一桥转译。提取捕获流中的 `seq=` 序列：
/// 必须**严格单调递增**（无重复、无倒序）且**完整**（Enqueued+Reduced 各一笔
/// = 2/笔，1..=200 无洞）。上游串行派发保证回调串行调用 ⇒ 单事件的 fmt write
/// 序不会被并发交错（同一 store 同一时刻至多一个在途派发者），故流内提取安全。
#[test]
fn bridge_output_seq_monotone_and_lossless_under_concurrent_dispatch() {
    let buf: CaptureBuf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Capture(Arc::clone(&buf)))
        .finish();
    let store = Arc::new(SyncStore::new(Step, NoFx));
    let _ticket = tracingx::bridge_events_to_tracing(&store, 4096);
    // 全局默认订阅覆盖全部工作线程（set_default 是线程级、不派生——必须
    // set_global_default；其余测试各带 thread-local with_default 不受影响）。
    tracing::subscriber::set_global_default(subscriber).expect("全局默认订阅只装一次");
    const THREADS: usize = 4;
    const PER_THREAD: usize = 25;
    let expected_events = (THREADS * PER_THREAD * 2) as u64;
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                for i in 0..PER_THREAD as u32 {
                    store.dispatch(i);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("dispatch 线程正常退出");
    }
    assert_eq!(
        store.audit_delivery_drops(),
        0,
        "快回调 + 足额容量 ⇒ 待投递 FIFO 不得溢出（溢出即断言前提失效）"
    );
    let out = captured_output(&buf);
    // 提取 seq 序列（fmt 输出 `seq=N` 字段）。
    let mut seqs: Vec<u64> = Vec::new();
    let mut rest = out.as_str();
    while let Some(idx) = rest.find("seq=") {
        let tail = &rest[idx + 4..];
        let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            seqs.push(digits.parse().expect("seq 恒为数值"));
        }
        rest = &tail[digits.len()..];
    }
    assert_eq!(
        seqs.len() as u64,
        expected_events,
        "每笔 dispatch 恰 Enqueued+Reduced 两事件，捕获不得丢失"
    );
    let complete: Vec<u64> = (1..=expected_events).collect();
    assert_eq!(seqs, complete, "桥输出 seq 必须严格单调且完整无缺");
}
