//! G20 编码 Res④ alloc 锚（GH #267 批次 G）：hex/base64 返回面恰 1 次、
//! 错误面按分配点分段钉死、strip_bom 零分配。
//!
//! 契约依据（encode.rs 性能锚 doc + 结构性理由）：encode 返回 String 本体、
//! decode 返回 Vec 本体 ⇒ 有效路径**恰 1 次**分配（with_capacity 定容，无
//! 增长重分配）。错误路径按「分配点在验证之前还是之后」分段：
//! - hex：`OddLength` 在 `Vec::with_capacity` **之前**判出 ⇒ 0 事件；
//!   `InvalidDigit` 在之后 ⇒ 1 事件（已定容输出被弃）。
//! - base64：长度/pad 形态联合验证（错误优先序前两级）在 `Vec::with_capacity`
//!   之前 ⇒ 0 事件；`InvalidByte`/`NonCanonicalTail` 在之后 ⇒ 1 事件。
//! - `strip_bom`：返回借用切片 ⇒ 恒 0。
//!
//! 口径：本文件自带**事件计数**分配器（形态照 `tests/alloc_anchors.rs`）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{Mutex, MutexGuard, PoisonError};

use std_ext::encode::{
    Base64Alphabet, HexCase, HexError, base64_decode, base64_encode, hex_decode, hex_encode,
    strip_bom,
};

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

/// hex 双面：encode 恰 1、decode ok 恰 1、前置校验错误 0、解码中错误 1。
#[test]
fn hex_alloc_anchors() {
    let _serial = serial();
    let payload: &[u8] = b"the quick brown fox \x00\xff jumps";
    for case in [HexCase::Lower, HexCase::Upper] {
        assert_eq!(
            allocs(|| hex_encode(payload, case)),
            1,
            "hex_encode: 恰 1 次（定容 String）"
        );
    }
    let text = hex_encode(payload, HexCase::Lower);
    assert_eq!(
        allocs(|| hex_decode(&text)),
        1,
        "hex_decode ok: 恰 1 次（定容 Vec）"
    );
    // OddLength：分配点之前判出 ⇒ 零事件。
    assert_eq!(
        allocs(|| hex_decode("abc")),
        0,
        "hex_decode OddLength: 前置校验零分配"
    );
    // InvalidDigit：分配点之后判出 ⇒ 恰 1（已弃输出）。
    assert!(matches!(
        hex_decode("6g"),
        Err(HexError::InvalidDigit { at: 1 })
    ));
    assert_eq!(
        allocs(|| hex_decode("6g")),
        1,
        "hex_decode InvalidDigit: 分配点之后恰 1"
    );
}

/// base64 双面：encode 恰 1、decode ok 恰 1、前置形态错误 0、扫描中错误 1。
#[test]
fn base64_alloc_anchors() {
    let _serial = serial();
    let payload: &[u8] = b"payload with \x00\xff\xfe bytes for base64 anchor";
    for alphabet in [Base64Alphabet::Std, Base64Alphabet::UrlSafe] {
        for padding in [true, false] {
            assert_eq!(
                allocs(|| base64_encode(payload, alphabet, padding)),
                1,
                "base64_encode: 恰 1 次（定容 String）"
            );
        }
    }
    let padded = base64_encode(payload, Base64Alphabet::Std, true);
    let unpadded = base64_encode(payload, Base64Alphabet::Std, false);
    assert_eq!(
        allocs(|| base64_decode(&padded, Base64Alphabet::Std)),
        1,
        "base64_decode ok(padded): 恰 1 次"
    );
    assert_eq!(
        allocs(|| base64_decode(&unpadded, Base64Alphabet::UrlSafe)),
        1,
        "base64_decode ok(no-pad): 恰 1 次"
    );
    // 前置形态错误（错误优先序前两级，分配点之前）：零事件。
    assert_eq!(
        allocs(|| base64_decode("Z", Base64Alphabet::Std)),
        0,
        "InvalidLength: 前置校验零分配"
    );
    assert_eq!(
        allocs(|| base64_decode("Zm9vYg===", Base64Alphabet::Std)),
        0,
        "InvalidPadding: 前置校验零分配"
    );
    // 扫描中错误（分配点之后）：恰 1。
    assert_eq!(
        allocs(|| base64_decode("Zm9v*g==", Base64Alphabet::Std)),
        1,
        "InvalidByte: 分配点之后恰 1"
    );
}

/// strip_bom 借用面：有/无 BOM 输入均零分配。
#[test]
fn strip_bom_zero_alloc() {
    let _serial = serial();
    let with_bom = "\u{FEFF}{\"a\":1}".as_bytes().to_vec();
    let without_bom = b"{\"a\":1}".to_vec();
    assert_eq!(
        allocs(|| strip_bom(&with_bom)),
        0,
        "strip_bom（剥 BOM）零分配"
    );
    assert_eq!(
        allocs(|| strip_bom(&without_bom)),
        0,
        "strip_bom（无 BOM）零分配"
    );
}
