//! `skeleton::fields` COW payload 字节成本锚（G10-D2，#286）。
//!
//! 口径（与 `tests/fields_alloc.rs` 同一测量纪律）：本文件自带**事件+字节双计数**
//! 分配器（lib 测试二进制禁挂全局分配器，集成测试自带）。事件=alloc/alloc_zeroed/
//! realloc 各 1 次；字节=窗内申请字节数（realloc 记新请求字节数，增量口径，不含
//! 释放）；两者都是本线程 TLS（const 初始化免分配、无析构注册），他线程互不污染。
//!
//! 被测口径（armor COW 条）：clone = 零事件（O(1) 原子自增，与字段数/payload
//! 无关）；独占 bag 覆盖 = 零事件零字节（payload 不复制）；**共享 bag 首次写** =
//! 一次性分离——事件 ≥ 1(Vec) + 全部 String 载荷克隆数，字节随 payload 线性
//! 放大；分离后的独占写不再重复付分离成本。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;

use skeleton::fields::{FieldBag, FieldValue};

/// 转发 `System` 并统计窗内分配事件与申请字节的分配器。
struct EventByteCounting;

thread_local! {
    static IN_WINDOW: Cell<bool> = const { Cell::new(false) };
    static EVENTS: Cell<usize> = const { Cell::new(0) };
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

/// 窗内记账：事件 +1、字节累加（try_with：线程 TLS 析构期取不到就不计这一次）。
fn record(layout_size: usize) {
    let _ = EVENTS.try_with(|count| count.set(count.get() + 1));
    let _ = BYTES.try_with(|bytes| bytes.set(bytes.get() + layout_size));
}

fn in_window() -> bool {
    IN_WINDOW.try_with(Cell::get).unwrap_or(false)
}

// SAFETY: 纯转发 System，仅在窗内转发前累加本线程计数；null 原样透传（alloc 契约）。
unsafe impl GlobalAlloc for EventByteCounting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if in_window() {
            record(layout.size());
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if in_window() {
            record(layout.size());
        }
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if in_window() {
            record(new_size);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: EventByteCounting = EventByteCounting;

/// op 执行期的（分配事件数，申请字节数）：瞬时生灭也计入；结果活到函数尾，
/// drop 不进窗；只计本线程。
fn measure<T>(op: impl FnOnce() -> T) -> (usize, usize) {
    let (before_events, before_bytes) = (EVENTS.with(Cell::get), BYTES.with(Cell::get));
    IN_WINDOW.with(|w| w.set(true));
    let out = op();
    black_box(&out);
    IN_WINDOW.with(|w| w.set(false));
    (
        EVENTS.with(Cell::get) - before_events,
        BYTES.with(Cell::get) - before_bytes,
    )
}

/// 仪器自检：窗内分配事件与字节必须可见——防「分配器没挂上 / 门没开」假绿。
#[test]
fn counters_see_allocations_and_bytes_in_window() {
    let (events, bytes) = measure(|| Vec::<u8>::with_capacity(64));
    assert_eq!(events, 1, "窗内一次分配必须计 1 事件（仪器在位）");
    assert_eq!(bytes, 64, "窗内申请字节必须计入（字节口径在位）");
}

const NAMES: [&str; 8] = ["f0", "f1", "f2", "f3", "f4", "f5", "f6", "f7"];
const PAYLOAD: usize = 1024;

/// 预建 FIELDS 个 `payload` 字节 Str 字段的 bag（名字取常量表，`&'static str`）。
fn stringed_with(payload: usize) -> FieldBag {
    let mut bag = FieldBag::new();
    for name in NAMES.iter().take(NAMES.len()) {
        bag.insert(name, FieldValue::Str("x".repeat(payload)));
    }
    bag
}

/// 独占 bag 覆盖长字符串字段：零事件零字节——payload 不随覆盖复制（armor COW 条）。
#[test]
fn exclusive_overwrite_is_zero_alloc_even_with_long_payloads() {
    let mut bag = stringed_with(PAYLOAD);
    let fresh = FieldValue::Str("y".repeat(PAYLOAD));
    let (events, bytes) = measure(move || {
        bag.insert("f3", fresh);
        bag
    });
    assert_eq!(events, 0, "独占覆盖零事件（payload 不复制），得 {events}");
    assert_eq!(bytes, 0, "独占覆盖零字节，得 {bytes}");
}

/// 共享 bag 首次写：一次性分离 = Vec 分配 + 全部 String 载荷克隆（事件与字节
/// 双锚）；窗内的 clone 本身仍是零事件。
#[test]
fn cow_shared_first_write_separates_vec_and_all_payloads() {
    let shared = stringed_with(PAYLOAD);
    let fresh = FieldValue::Str("y".repeat(PAYLOAD));

    let (clone_events, clone_bytes) = measure(|| shared.clone());
    assert_eq!(clone_events, 0, "clone 零事件（与字段数/payload 无关）");
    assert_eq!(clone_bytes, 0, "clone 零字节（零复制）");

    let (events, bytes) = measure(move || {
        let mut writer = shared.clone();
        writer.insert("f0", fresh);
        writer
    });
    assert!(
        events > NAMES.len(),
        "分离 = Vec(1) + 全部 String 载荷克隆({})，得 {events} 事件",
        NAMES.len()
    );
    assert!(
        bytes >= NAMES.len() * PAYLOAD,
        "分离字节含全部 payload：≥ {}×{PAYLOAD}，得 {bytes} 字节",
        NAMES.len()
    );
}

/// 分离后的独占写不再重复付分离成本（零事件零字节；armor「后续写不再 COW」）。
#[test]
fn cow_separation_is_paid_once() {
    let shared = stringed_with(PAYLOAD);
    let fresh = FieldValue::Str("y".repeat(PAYLOAD));
    let mut writer = shared.clone();
    writer.insert("f0", fresh);

    let fresh = FieldValue::Str("z".repeat(PAYLOAD));
    let (events, bytes) = measure(move || {
        writer.insert("f1", fresh);
        writer
    });
    assert_eq!(events, 0, "分离后独占写零事件（无重复分离），得 {events}");
    assert_eq!(bytes, 0, "分离后独占写零字节，得 {bytes}");
}

/// 分离字节随 payload 长度线性放大（×8 payload → ≥7×PAYLOAD 增量）：口径上
/// 「O(n) 条目数」不等于全部克隆成本（G10-D2 字节成本口径的证据锚）。
#[test]
fn cow_separation_bytes_scale_with_payload_length() {
    let small = stringed_with(PAYLOAD);
    let big = stringed_with(8 * PAYLOAD);
    let rep = FieldValue::Str(String::new());

    let (_, small_bytes) = measure(move || {
        let mut writer = small.clone();
        writer.insert("f0", rep);
        writer
    });
    let rep = FieldValue::Str(String::new());
    let (_, big_bytes) = measure(move || {
        let mut writer = big.clone();
        writer.insert("f0", rep);
        writer
    });
    assert!(
        big_bytes >= small_bytes + (NAMES.len() - 1) * 7 * PAYLOAD,
        "payload ×8 → 分离字节线性放大：small={small_bytes} big={big_bytes}"
    );
}
