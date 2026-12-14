//! G17 退避延迟 Res④ alloc 锚（GH #267 批次 G）：`backoff_delay` 全域零分配。
//!
//! 契约依据：backoff.rs 模块 doc「零分配零资源」+ 分配恒 0 的结构性理由
//! （纯整数移位/饱和运算，返回 `Duration` 值面）。锚覆盖 attempts 全域采样
//! （含 `u32::MAX` 饱和与 base > max 截平两特异区），任何分支引入分配即红。
//!
//! 口径：本文件自带**事件计数**分配器（形态照 `tests/alloc_anchors.rs`——
//! lib 测试二进制禁挂全局分配器，集成测试自带；只计窗内本线程，const TLS
//! 免分配，libtest 并发线程免疫污染）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use std_ext::backoff::backoff_delay;

/// 文件内串行闸（读数窗按线程归属，串行保留与 alloc_anchors 同形对齐口径）。
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

struct EventCounting;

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

/// op 执行期的分配事件数（瞬时生灭也计入；只计本线程）。
fn allocs<T>(op: impl FnOnce() -> T) -> usize {
    WINDOW.with(|c| c.set((true, 0)));
    let out = op();
    black_box(&out);
    let events = WINDOW.with(|c| c.get().1);
    WINDOW.with(|c| c.set((false, 0)));
    events
}

/// 仪器自检：窗内分配必须可见——防「分配器没挂上/门没开」假绿
/// （本文件其余断言全是「0 事件」，仪器坏了照样绿）。
#[test]
fn alloc_counter_sees_allocations_in_window() {
    let _serial = serial();
    let events = allocs(|| Vec::<u8>::with_capacity(32));
    assert_eq!(events, 1, "窗内一次分配必须计 1 事件（仪器在位）");
}

/// attempts 全域采样网格 × 边界参数：每次调用零分配事件。
///
/// 判别力：覆盖常规区（1/2/3/10/1000）、u32::MAX 饱和区（移位溢出饱和路径）、
/// base > max 截平区——三个分支各具不同整数路径，任何一支引入装箱/格式化/
/// Vec/String 分配都会在此现形。
#[test]
fn backoff_delay_zero_alloc_across_attempt_and_bound_grid() {
    let _serial = serial();
    let base = Duration::from_millis(10);
    let max = Duration::from_secs(60);
    for attempt in [1u32, 2, 3, 10, 1000, u32::MAX] {
        assert_eq!(
            allocs(|| backoff_delay(attempt, base, max)),
            0,
            "attempt={attempt}: 零分配契约被破坏"
        );
    }
    // 截平区（base > max）：饱和截平走不同分支，同样零分配。
    assert_eq!(
        allocs(|| backoff_delay(8, Duration::from_secs(120), Duration::from_secs(30))),
        0,
        "base>max 截平区零分配"
    );
    // 极小时间参数（亚毫秒）：ns 级分量路径零分配。
    assert_eq!(
        allocs(|| backoff_delay(5, Duration::from_nanos(7), Duration::from_nanos(100))),
        0,
        "亚毫秒区零分配"
    );
}

/// 幂等纯度副证：同参数重复调用结果逐次相等（零分配锚的语义面——纯函数
/// 不该有状态，计数器只能看到常量行为）。
#[test]
fn backoff_delay_is_deterministic_pure() {
    let _serial = serial();
    let base = Duration::from_millis(25);
    let max = Duration::from_millis(400);
    let first = backoff_delay(7, base, max);
    for _ in 0..8 {
        assert_eq!(backoff_delay(7, base, max), first, "同参数必须逐次相同");
    }
}
