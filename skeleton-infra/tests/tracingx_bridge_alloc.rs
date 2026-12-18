//! G42-2（issue#257）：EffectInterrupted 的 Debug 字段（`?effect_kind` /
//! `?effect_id`）格式化分配面计量——桥开/关两态 allocs/op 对比落测试输出。
//!
//! 事件字段在**订阅者兴趣确认后**才求值。三臂对照分离各层成本（实测结论
//! 2026-12-13，tracing-subscriber 0.3.23）：
//!
//! 1. **桥关**（票据未装，audit gate false）：零审计分配；残余 = 解释器 panic
//!    机制本身（三臂同额，另配无 panic 对照臂归因）；
//! 2. **桥开、无 tracing 订阅者**：interest=never ⇒ `event!` 字段不求值 ⇒
//!    本库桥面（闸 + 环录账，容量预订于订阅时装）稳态零分配——**臂 ② 与臂 ①
//!    相等**是本库自己的硬契约（emit 路径任何一次每事件堆分配都会拉红）；
//! 3. **桥开 + fmt 订阅者在位**：字段求值 + fmt 层直写 MakeWriter（0.3.x 的
//!    Full 格式无中间堆缓冲）⇒ Debug 值 `write_str` 零堆分配——实测 0 额外
//!    allocs/事件。「禁格式化」埋点纪律在 Debug 分支的边界就此量化：**本库侧
//!    贡献 0，分配面（若有）在宿主写器**。fmt 层是三方实现细节，只断言有界
//!    （不钉恒等，防三方版本演进误红）；数值照实落测试输出。
//!
//! 仪器 = 本线程事件计数分配器（形态照 `tests/run_id_diagnostics.rs` /
//! `tests/audit_no_subscriber_alloc.rs` 同款——同一二进制只能有一个
//! `global_allocator`，故分配计量独立成文件）。

#![cfg(feature = "tracing")]

use skeleton::{ActionSender, Effect, EffectRuntime, EffectWriter, Reducer, Store as _};
use skeleton_infra::runtime::SyncStore;
use skeleton_infra::tracingx;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{Arc, Mutex};

// ── 夹具：单 Run 效果 + 可换解释器（panic / 良性）────────────────────────────

enum Interrupt {
    Interrupt,
}

struct PushRun;

impl Reducer for PushRun {
    type State = u32;
    type Action = Interrupt;
    type Op = Interrupt;
    fn initial(&self) -> u32 {
        0
    }
    fn reduce(&self, s: &u32, _: Interrupt, out: &mut EffectWriter<Interrupt, Interrupt>) -> u32 {
        out.push(Effect::Run {
            id: skeleton::EffectId::new(1),
            op: Interrupt::Interrupt,
        });
        s + 1
    }
}

/// 解释器 panic 配方：Run 一到即 panic（传播面不由观测面改变）。
struct BoomFx;

impl EffectRuntime<Interrupt, Interrupt> for BoomFx {
    fn run(&mut self, _: Effect<Interrupt, Interrupt>, _: &ActionSender<Interrupt>) {
        panic!("interpreter drill");
    }
}

/// 良性解释器：Run 一到即归还（无 panic 对照臂用）。
struct QuietFx;

impl EffectRuntime<Interrupt, Interrupt> for QuietFx {
    fn run(&mut self, _: Effect<Interrupt, Interrupt>, _: &ActionSender<Interrupt>) {}
}

/// 一次「dispatch → 中断事件」完整 op（panic 照常传播，三臂同形）。
fn interrupt_op(store: &SyncStore<u32, Interrupt, Interrupt>) {
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        store.dispatch(Interrupt::Interrupt);
    }))
    .is_err();
    assert!(ran, "解释器 panic 必须照常传播（观测面禁改变被观测者）");
}

// ── 本线程事件计数分配器（形态照 tests/run_id_diagnostics.rs）───────────────

struct EventCounting;

// 计数窗门：仅窗内本线程的分配计入事件。const 初始化 TLS 无惰性分配、
// 无析构注册，在分配器内读取不会递归进分配。窗口与计数同住一格 ⇒
// 天然按线程隔离，同二进制并行测试的分配不进本窗。
thread_local! {
    static WINDOW: Cell<(bool, usize)> = const { Cell::new((false, 0)) };
}

fn note_event() {
    let _ = WINDOW.try_with(|c| {
        let (open, n) = c.get();
        if open {
            c.set((true, n + 1));
        }
    });
}

// SAFETY: 纯转发 System，仅在窗内转发前累加事件计数；null 原样透传（alloc 契约）。
unsafe impl GlobalAlloc for EventCounting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note_event();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note_event();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note_event();
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: EventCounting = EventCounting;

/// op 执行期的分配事件数（瞬时生灭也计入；只计本线程窗内）。
fn allocs<T>(op: impl FnOnce() -> T) -> usize {
    WINDOW.with(|c| c.set((true, 0)));
    let out = op();
    black_box(&out);
    let events = WINDOW.with(|c| c.get().1);
    WINDOW.with(|c| c.set((false, 0)));
    events
}

// ── fmt 订阅者写捕集器（形态照 src/tracingx.rs 内联测）──────────────────────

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

/// 仪器自检：窗内分配必须可见——防「分配器没挂上/门没开」的假绿。
#[test]
fn alloc_counter_sees_allocations_in_window() {
    assert_eq!(
        allocs(|| {
            let v = Vec::<u8>::with_capacity(64);
            black_box(&v);
        }),
        1,
        "窗内一次 Vec::with_capacity 必须计 1（分配器可见性）"
    );
}

/// G42-2 主计量：同一「dispatch → 中断事件」op 在三态下的 allocs/op。
/// 单测试函数内顺序测臂（callsite interest 缓存进程级——臂序固定：先测无订阅
/// 者臂再装订阅者，杜绝缓存污染读数）。
#[test]
fn bridge_interrupt_debug_field_alloc_accounting() {
    // 归因对照：同一 reducer + 良性解释器（无 panic、桥关）——分离 panic 机制
    // 残余与 dispatch/桥本体的分配。
    let quiet = SyncStore::new(PushRun, QuietFx);
    quiet.dispatch(Interrupt::Interrupt); // warmup
    let no_panic_baseline = allocs(|| quiet.dispatch(Interrupt::Interrupt));
    assert_eq!(
        no_panic_baseline, 0,
        "无 panic 稳态 dispatch 必须零分配（既有热路径契约复认）"
    );

    // 臂 ①：桥关（票据未装）。
    let store_off = SyncStore::new(PushRun, BoomFx);
    interrupt_op(&store_off); // warmup（惰性表/panic 机制/队列首次增长）
    let bridge_off = allocs(|| interrupt_op(&store_off));

    // 臂 ②：桥开、无 tracing 订阅者（interest=never，字段不求值）。
    let store = SyncStore::new(PushRun, BoomFx);
    let _ticket = tracingx::bridge_events_to_tracing(&store, 64);
    interrupt_op(&store); // warmup（含审计环稳态）
    let bridge_on_no_interest = allocs(|| interrupt_op(&store));

    // 臂 ③：桥开 + fmt 订阅者在位（订阅者兴趣确认 ⇒ ? 字段求值 + fmt 直写）。
    let buf = Arc::new(Mutex::new(Vec::new()));
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(Capture(Arc::clone(&buf)))
        .finish();
    let bridge_on_fmt = tracing::subscriber::with_default(subscriber, || {
        interrupt_op(&store); // warmup（含 callsite 兴趣缓存与 fmt 层惰性路径）
        allocs(|| interrupt_op(&store))
    });
    let out = String::from_utf8(buf.lock().expect("capture buffer lock").clone())
        .expect("fmt 输出恒 UTF-8");
    assert!(
        out.contains("kind=\"effect_interrupted\""),
        "臂 ③ 必须真的发出中断事件（正向控制）：{out}"
    );
    // Debug 字段确经格式化（而非事件被静默跳过）——? 求值真实发生的证据。
    assert!(
        out.contains("effect_kind=Run"),
        "effect_kind Debug 字段必须入格式化产物：{out}"
    );
    assert!(
        out.contains("effect_id=Some(1)"),
        "effect_id Debug 字段必须入格式化产物：{out}"
    );

    // 对比落测试输出（--nocapture / CI 日志可查）。三臂含同额 panic 机制残余。
    println!(
        "allocs/op — no-panic baseline: {no_panic_baseline}; bridge off: {bridge_off}; \
         bridge on (no tracing interest): {bridge_on_no_interest}; \
         bridge on + fmt subscriber: {bridge_on_fmt}; \
         panic 机制残余 = {bridge_off}−{no_panic_baseline} = {}（三臂同额）；\
         订阅在位格式化分配面 = {bridge_on_fmt}−{bridge_off} = {} allocs/中断事件",
        bridge_off - no_panic_baseline,
        bridge_on_fmt - bridge_off
    );

    // 本库硬契约：桥开（无订阅者）不得比桥关多一次分配——闸判 + 环录账（容量
    // 预订于订阅时装）稳态零分配；emit 路径引入任何每事件堆分配即红。
    assert_eq!(
        bridge_on_no_interest, bridge_off,
        "桥开不得引入分配（{bridge_on_no_interest} == {bridge_off}）"
    );
    // fmt 层为三方实现细节（0.3.x 实测零额外分配）：只断言有界，防三方演进误红；
    // 数值已照实打印，演进若有增量会在对比输出中显形。
    assert!(
        bridge_on_fmt <= bridge_off + 8,
        "订阅在位格式化分配面必须有界（{bridge_on_fmt} ≤ {}）：fmt 层若开始每事件堆分配即显形",
        bridge_off + 8
    );
}
