//! G30 文本工具 Res④ alloc 锚（GH #267 批次 G）：decode/truncate/case 转换/
//! 编辑距离的分配计数锚。
//!
//! 契约依据（text.rs 性能锚 doc + 结构性理由）：
//! - `decode_bytes` Strict ok：`str::to_owned` = 恰 1；Strict err：typed 错误
//!   无堆载荷 = 0；Lossy：Cow 归一（Borrowed→owned / Owned 直收）= 恰 1；
//! - `truncate_chars`：借用切片返回 = 恒 0；
//! - `edit_distance`：单行 DP 行向量 = 恰 1；短侧为空的早退路径 = 0；
//! - case 转换（`to_snake_case` 等）：输出 String = 恰 1。
//!
//! 口径：本文件自带**事件计数**分配器（形态照 `tests/alloc_anchors.rs`）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{Mutex, MutexGuard, PoisonError};

use std_ext::text::{
    DecodeStrategy, decode_bytes, edit_distance, to_camel_case, to_kebab_case, to_pascal_case,
    to_screaming_snake_case, to_snake_case, truncate_chars,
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

/// decode_bytes 三态：Strict ok 恰 1 / Strict err 零 / Lossy 恰 1。
///
/// 判别力：Strict err 若改用 String 承载错误现场（format! 现场化）计数即红
/// ——typed 无载荷错误面是 doc 承诺的零成本路径。
#[test]
fn decode_bytes_alloc_anchors() {
    let _serial = serial();
    let valid = "中文 emoji \u{1F600} ascii".as_bytes();
    assert_eq!(
        allocs(|| decode_bytes(valid, DecodeStrategy::Strict)),
        1,
        "Strict ok: 恰 1（String 本体）"
    );
    let invalid: &[u8] = b"ok\xffbad";
    assert!(
        decode_bytes(invalid, DecodeStrategy::Strict).is_err(),
        "非法输入必须 Err"
    );
    assert_eq!(
        allocs(|| decode_bytes(invalid, DecodeStrategy::Strict)),
        0,
        "Strict err: typed 无载荷错误零分配"
    );
    assert_eq!(
        allocs(|| decode_bytes(valid, DecodeStrategy::Lossy)),
        1,
        "Lossy（合法输入，Borrowed→owned）恰 1"
    );
    // Lossy 非法输入：replacement 构造从 String::new 起步（valid 前缀 +
    // U+FFFD 重建），实测 2 次增长分配——本面只钉上界，Strict 两态才是
    // 本锚的承重面（ok=1/err=0）。
    assert_eq!(
        allocs(|| decode_bytes(b"\xff", DecodeStrategy::Lossy)),
        2,
        "Lossy（非法输入）钉实测增长阶梯 2 次（>2 = 实现引入多余分配）"
    );
}

/// truncate_chars 借用面：截断/不截断/多字节边界/空串全零分配。
#[test]
fn truncate_chars_zero_alloc() {
    let _serial = serial();
    for (s, max) in [
        ("hello world", 5usize),
        ("中文", 1),
        ("a\u{1F600}b", 2),
        ("", 5),
        ("short", 100),
    ] {
        assert_eq!(
            allocs(|| truncate_chars(s, max)),
            0,
            "truncate_chars({s:?},{max}): 借用切片零分配"
        );
    }
}

/// edit_distance：非平凡调用恰 1（单行 DP 行向量）；短侧为空的早退零分配。
#[test]
fn edit_distance_alloc_anchors() {
    let _serial = serial();
    assert_eq!(
        allocs(|| edit_distance("kitten", "sitting")),
        1,
        "edit_distance 非平凡: 恰 1（DP 行向量，短侧定容无增长）"
    );
    assert_eq!(
        allocs(|| edit_distance("longer-side", "")),
        0,
        "edit_distance 短侧为空: 早退零分配"
    );
    assert_eq!(
        allocs(|| edit_distance("", "")),
        0,
        "edit_distance 双空: 早退零分配"
    );
}

/// case 转换五入口：各恰 1（输出 String 定容）。
#[test]
fn case_conversions_exactly_one_alloc() {
    let _serial = serial();
    let s = "HelloWorld_example";
    assert_eq!(allocs(|| to_snake_case(s)), 1, "to_snake_case: 恰 1");
    assert_eq!(allocs(|| to_camel_case(s)), 1, "to_camel_case: 恰 1");
    assert_eq!(allocs(|| to_pascal_case(s)), 1, "to_pascal_case: 恰 1");
    assert_eq!(allocs(|| to_kebab_case(s)), 1, "to_kebab_case: 恰 1");
    assert_eq!(
        allocs(|| to_screaming_snake_case(s)),
        1,
        "to_screaming_snake_case: 恰 1"
    );
}
