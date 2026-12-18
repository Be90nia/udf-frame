//! G19 时间格式化 Res④ alloc 锚（GH #267 批次 G）：格式化恒 1 次分配、解析零分配。
//!
//! 契约依据（模块 doc 实测口径）：
//! - `clock.rs::format_duration`：短输出（≤8 B，String 首次定容档）恰 1 次、
//!   长输出有界（增长阶梯上界 4；「恒 1」需 OLD↔NEW 配对证明，见模块 doc
//!   实测口径）——`Duration::ZERO` 走短输出档（`"0s".to_owned()` 同为 1 次）；
//! - `clock/rfc3339.rs::format_rfc3339` / `format_rfc3339_seconds`：返回 String
//!   本体 = 定容一次分配（锚钉 1 次，膨胀即红）；
//! - `parse_rfc3339` / `parse_rfc3339_weak`：返回 `SystemTime` 值面 + typed
//!   错误（无 String 载荷）⇒ 成功/失败两路零分配。
//!
//! 口径：本文件自带**事件计数**分配器（形态照 `tests/alloc_anchors.rs`）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use std_ext::clock::{format_duration, rfc3339};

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

/// 仪器自检：窗内分配必须可见（防假绿）。
#[test]
fn alloc_counter_sees_allocations_in_window() {
    let _serial = serial();
    let events = allocs(|| Vec::<u8>::with_capacity(32));
    assert_eq!(events, 1, "窗内一次分配必须计 1 事件（仪器在位）");
}

/// format_duration 分配契约：短输出（≤8 B，String 首次定容档）恰 1 次；
/// 长输出随 String 增长阶梯递增但有硬上界 ≤ 4 次（MAX 的 "Ndays h m s ms
/// us ns" ≈ 40+ B，增长阶梯 8→16→32→64 至多 4 次）。
///
/// 判别力：`String::with_capacity` 预估定容（改后应全分支恒 1）之外的任何
/// 额外分配（中间缓冲、分段 collect）会越过 ≤4 上界；短分支回归 2 次即红。
#[test]
fn format_duration_alloc_contract_short_exact_long_bounded() {
    let _serial = serial();
    // 短输出分支：恰 1（"0s"/"1ns"/"1s 500ms"/"2h 37m" 均 ≤ 8 B）。
    for d in [
        Duration::ZERO,
        Duration::from_nanos(1),
        Duration::from_millis(1500),
        Duration::new(9420, 0),
    ] {
        assert_eq!(
            allocs(|| format_duration(d)),
            1,
            "format_duration({d:?}): 短输出恰 1 次"
        );
    }
    // 长输出分支：String::new 起步的增长阶梯（8→16→32→64）有硬上界——
    // MAX 全分量文案 ≈ 40 B ⇒ 至多 4 次增长分配；多一个中间缓冲/分段
    // collect 都会越过该界。
    for d in [Duration::from_secs(86_400 * 2 + 3661), Duration::MAX] {
        let events = allocs(|| format_duration(d));
        assert!(
            events <= 4,
            "format_duration({d:?}): 长输出分配 {events} 次越过增长阶梯上界 4"
        );
        assert!(events >= 1, "返回 String 本体至少 1 次分配");
    }
}

/// RFC 3339 格式化恒 1 次分配：完整精度与秒精度两入口。
#[test]
fn format_rfc3339_exactly_one_alloc() {
    let _serial = serial();
    let t = SystemTime::UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789);
    assert_eq!(
        allocs(|| rfc3339::format_rfc3339(t)),
        1,
        "format_rfc3339: 恰 1 次（定容 String）"
    );
    assert_eq!(
        allocs(|| rfc3339::format_rfc3339_seconds(t)),
        1,
        "format_rfc3339_seconds: 恰 1 次（定容 String）"
    );
}

/// RFC 3339 解析成功与失败两路零分配：SystemTime 值面 + typed 错误无载荷。
///
/// 判别力：失败向量覆盖非法字符/缺字段/越界日历三类——若解析改用 String/Vec
/// 缓冲或错误携带堆载荷，此处计数即红。
#[test]
fn parse_rfc3339_zero_alloc_ok_and_err() {
    let _serial = serial();
    assert_eq!(
        allocs(|| rfc3339::parse_rfc3339("2023-11-14T22:13:20Z")),
        0,
        "parse ok 路径零分配"
    );
    assert_eq!(
        allocs(|| rfc3339::parse_rfc3339_weak("2023-11-14T22:13:20+05:30")),
        0,
        "weak parse ok（带时区偏移）零分配"
    );
    for bad in ["not-a-time", "2023-11-14T22:13:20", "9999-99-99T99:99:99Z"] {
        assert!(rfc3339::parse_rfc3339(bad).is_err(), "{bad}: 必须显式 Err");
        assert_eq!(
            allocs(|| rfc3339::parse_rfc3339(bad)),
            0,
            "parse err 路径（{bad}）零分配"
        );
    }
}
