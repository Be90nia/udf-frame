//! G30 整改（GH #306）：`edit_distance_bounded` 三层剪枝语义（G30-D4）+
//! 与 exact 参考实现随机对照 property + 分配锚（双行单缓冲恰一次分配）。
//! 字节面语义与 `edit_distance` 恒等：命中时值相等，超阈返回 None。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{Mutex, MutexGuard, PoisonError};

use std_ext::text::{edit_distance, edit_distance_bounded};

// ── 事件计数分配器（形态照 tests/text_alloc.rs）──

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

// ── 固定 seed 随机源（零依赖 property harness）──

struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next_u64() % n }
    }
}

/// 随机字符串池：ASCII + CJK + emoji + NFD 组合符 + 单 RI + 全角空格
/// （字节面多样性：1/2/3/4 字节编码全走）。
fn gen_str(rng: &mut Lcg, max_chars: u64) -> String {
    const POOL: [char; 12] = [
        'a',
        'b',
        'c',
        'x',
        'y',
        '中',
        '文',
        '😀',
        'é',
        '\u{0301}',
        '\u{1F1FA}',
        '\u{3000}',
    ];
    let n = rng.below(max_chars + 1) as usize;
    (0..n)
        .map(|_| POOL[rng.below(POOL.len() as u64) as usize])
        .collect()
}

/// 仪器自检：窗内分配必须可见（防假绿）。
#[test]
fn alloc_counter_sees_allocations_in_window() {
    let _g = serial();
    assert_eq!(
        allocs(|| {
            let v = vec![0u8; 32];
            black_box(&v);
        }),
        1
    );
}

// ── 对照 property：bounded 与 exact 参考实现逐值恒等（G30-D4 判定契约）──

#[test]
fn bounded_agrees_with_exact_across_random_inputs() {
    let mut rng = Lcg::new(0x00B0_0DED);
    for _ in 0..200 {
        let a = gen_str(&mut rng, 12);
        let b = gen_str(&mut rng, 12);
        let exact = edit_distance(&a, &b);
        for k in [0usize, 1, 2, 3, 5, 8, exact, exact + 1, usize::MAX] {
            let got = edit_distance_bounded(&a, &b, k);
            assert_eq!(
                got,
                if exact <= k { Some(exact) } else { None },
                "a={a:?} b={b:?} k={k}"
            );
        }
        for k in [0usize, 1, 3, usize::MAX] {
            assert_eq!(
                edit_distance_bounded(&a, &b, k),
                edit_distance_bounded(&b, &a, k),
                "对称 a={a:?} b={b:?} k={k}"
            );
        }
    }
}

#[test]
fn bounded_known_vectors_and_prune_paths() {
    assert_eq!(edit_distance_bounded("kitten", "sitting", 3), Some(3));
    assert_eq!(edit_distance_bounded("kitten", "sitting", 2), None);
    assert_eq!(edit_distance_bounded("", "", 0), Some(0));
    assert_eq!(
        edit_distance_bounded("same", "same", 0),
        Some(0),
        "k=0 仅恒等命中"
    );
    assert_eq!(edit_distance_bounded("same", "sane", 0), None);
    assert_eq!(
        edit_distance_bounded("abc", "", 2),
        None,
        "长度差 3 > 2 剪枝"
    );
    assert_eq!(edit_distance_bounded("abc", "", 3), Some(3));
    assert_eq!(edit_distance_bounded("", "abc", 0), None);
    // 长度差剪枝即使共享长前缀也立即生效
    let long = format!("{}tail", "x".repeat(100));
    assert_eq!(edit_distance_bounded(&long, "x", 3), None, "|104-1| > 3");
    // 长短悬殊精确命中（与 exact 同值；行最小早退不得误杀带内可达路径）
    let long = format!("{}y", "x".repeat(2000));
    let short = format!("{}y", "x".repeat(500));
    assert_eq!(edit_distance_bounded(&long, &short, 1500), Some(1500));
    assert_eq!(edit_distance_bounded(&long, &short, 1499), None);
    // 多字节穿带：byte 语义经 bounded 面不变
    assert_eq!(edit_distance_bounded("中文", "中文字", 2), None);
    assert_eq!(edit_distance_bounded("中文", "中文字", 3), Some(3));
}

// ── 分配锚（G30-D4 资源面）──

#[test]
fn bounded_alloc_anchors() {
    let _g = serial();
    assert_eq!(
        allocs(|| edit_distance_bounded("kitten", "sitting", 3)),
        1,
        "非平凡调用：双行单缓冲恰 1"
    );
    assert_eq!(
        allocs(|| edit_distance_bounded("", "abc", 3)),
        0,
        "短侧空早退零分配（与 edit_distance 契约同构）"
    );
    assert_eq!(
        allocs(|| edit_distance_bounded("abc", "", 2)),
        0,
        "长度差剪枝零分配"
    );
    let long = format!("{}y", "x".repeat(2000));
    let short = format!("{}y", "x".repeat(500));
    // k=1500 恰等于长度差：越过长度差剪枝进入 DP 面（1499 会在剪枝层零分配返回）
    assert_eq!(
        allocs(|| edit_distance_bounded(&long, &short, 1500)),
        1,
        "DP 全程：仅缓冲 1 次，无每行分配"
    );
}
