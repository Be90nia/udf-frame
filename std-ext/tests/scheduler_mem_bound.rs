//! G29 定时调度器 Res④ 内存水位锚（GH #267 批次 G）。
//!
//! 缺口（seven-dim-gap-index G29 Res ④）：墓碑**条数**上界已有
//! `scheduler_tombstone_bound.rs`（堆条目面）；缺**字节级**内存水位锚与
//! 句柄 alloc 量化。本文件用 live/peak 计数分配器（形态照
//! `cache_retained_bound.rs`，另加事件计数）钉三面：
//!
//! **① 注册期字节水位**：N 条远期注册的峰值 live 字节 ≤ 256 B/条 + 常数
//! slack。结构推导（64 位 target）：堆条目 `Reverse<Entry>`（Instant 16
//! 加 seq 8 加 Arc 指针 8 = 32 B，Vec 几何扩容瞬时 ≤2× ⇒ 64 B）加
//! `Arc<TaskCell>`（Arc 头 16 加 state/kind；unix pthread Mutex ≈ 40+8
//! ⇒ 全件 ≈ 72 B）加 `TaskHandle` 句柄件（≈ 24-40 B）⇒ 合计 < 176 B；
//! 256 B/条留平台余量，实现膨胀越界必红（回归锚），实现收紧仍绿
//! （上界锚）。
//!
//! **② 注册期事件预算**：每条注册至多 2 个分配事件（TaskCell Arc 加句柄）
//! 加堆 Vec 几何扩容 ≤ 2·log₂(N)+2 次 ⇒ `≤ 2N + 64`。每条冒出第三次
//! 分配（如 String 化诊断、临时装箱）即红。
//!
//! **③ 取消路径零分配**：cancel 是 O(1) 代数递增（#52 契约）⇒ N 次取消
//! 窗内零分配事件。取消路径引入任何簿记分配即红。
//!
//! 口径：窗内只计本线程（const TLS 免分配，libtest 并发线程免疫污染）；
//! worker 线程的分配天然不进窗（线程域隔离，测量口径与被测路径一致）。
//! MockClock + 远期 deadline ⇒ 窗口内 worker 静默（无点火/清扫干扰）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use skeleton::clock::{Clock, MockClock};
use std_ext::scheduler::Scheduler;

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

struct LivePeakEvents;

thread_local! {
    // (窗开, live, peak, events)：const 初始化 TLS 无惰性分配、无析构注册。
    static WINDOW: Cell<(bool, usize, usize, usize)> = const { Cell::new((false, 0, 0, 0)) };
}

fn note(grow: usize, shrink: usize) {
    WINDOW.with(|w| {
        let (on, live, peak, events) = w.get();
        if on {
            // saturating：断言失败 unwind 期间窗口仍开，accounting 不为
            // 次生 panic 递归添乱。
            let live = (live + grow).saturating_sub(shrink);
            w.set((true, live, peak.max(live), events));
        }
    })
}

/// 分配事件记账（仅分配路径调用；dealloc 不产事件，与 alloc_anchors 同口径）。
fn note_alloc(grow: usize) {
    WINDOW.with(|w| {
        let (on, live, peak, events) = w.get();
        if on {
            let live = live + grow;
            w.set((true, live, peak.max(live), events + 1));
        }
    })
}

// SAFETY: 纯转发 System；窗内本线程记账 live/peak/events，窗外零状态。
unsafe impl GlobalAlloc for LivePeakEvents {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            note_alloc(l.size());
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note(0, l.size());
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = System.realloc(p, l, n);
        if !q.is_null() {
            note_alloc(n);
            note(0, l.size());
        }
        q
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = System.alloc_zeroed(l);
        if !p.is_null() {
            note_alloc(l.size());
        }
        p
    }
}

#[global_allocator]
static LIVE_PEAK: LivePeakEvents = LivePeakEvents;

fn window_reset() {
    WINDOW.with(|w| w.set((true, 0, 0, 0)));
}

fn window_close() -> (usize, usize) {
    WINDOW.with(|w| {
        let (_, live, peak, events) = w.get();
        w.set((false, live, peak, events));
        (peak, events)
    })
}

/// 仪器自检：窗必须看见 alloc 增量与 dealloc 回落（防「分配器没挂上/门没开」
/// 假绿——其余断言全是上界/零值，仪器坏即盲）。
#[test]
fn allocator_window_tracks_live_peak_and_events() {
    let _serial = serial();
    window_reset();
    let v = vec![7u8; 1000];
    let (peak1, events1) = window_close();
    assert!(peak1 >= 1000, "alloc 增量必须可见");
    assert_eq!(events1, 1, "一次分配必须计 1 事件");
    drop(v);
    window_reset();
    let (peak2, _) = window_close();
    assert_eq!(peak2, 0, "dealloc 回落必须可见（live 归零）");
}

/// 注册期字节水位 + 事件预算：8192 条远期注册 ≤ 256 B/条 + 64 KiB slack，
/// 事件 ≤ 2N + 64。
///
/// 判别力：per-entry 引入堆装载（String 化 target 名、HashMap 簿记）或每条
/// 第三次分配都会越过两条上界。
#[test]
fn registration_watermark_and_event_budget() {
    let _serial = serial();
    let clock: Arc<dyn Clock> = Arc::new(MockClock::new());
    let sched = Scheduler::new(clock);

    const N: usize = 8192;
    let far = Duration::from_secs(3600);

    window_reset();
    let mut handles = Vec::with_capacity(N);
    for _ in 0..N {
        handles.push(sched.try_after(far, || {}).expect("未关闸注册必成"));
    }
    let (peak, events) = window_close();
    black_box(&handles);

    assert_eq!(sched.live_registrations(), N, "全部注册在册");
    assert_eq!(
        sched.heap_len(),
        N,
        "注册即入堆（条数面，条数锚归既有测试）"
    );
    assert!(
        peak <= N * 256 + 64 * 1024,
        "字节水位越界: peak={peak} B，上界={} B（256 B/条 + 64 KiB）",
        N * 256 + 64 * 1024
    );
    assert!(
        events <= 2 * N + 64,
        "分配事件越界: events={events}，上界={}（2N + 堆扩容 slack）",
        2 * N + 64
    );
}

/// 取消路径零分配：N 次 cancel 窗内零分配事件（O(1) 代数递增契约的字节面）。
#[test]
fn cancel_path_is_zero_alloc() {
    let _serial = serial();
    let clock: Arc<dyn Clock> = Arc::new(MockClock::new());
    let sched = Scheduler::new(clock);

    const N: usize = 4096;
    let far = Duration::from_secs(3600);
    let handles: Vec<_> = (0..N)
        .map(|_| sched.try_after(far, || {}).expect("未关闸注册必成"))
        .collect();

    window_reset();
    for h in &handles {
        assert!(h.cancel(), "首次取消必成");
    }
    let (peak, events) = window_close();
    assert_eq!(events, 0, "取消路径零分配契约（O(1) 代数递增）");
    assert_eq!(peak, 0, "取消路径零分配 ⇒ live 不得有净增长");
    drop(handles);
}
