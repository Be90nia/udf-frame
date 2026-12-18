//! G24 整改（GH #300）：五适配器「构造/next/fold 本体零分配」allocator 锚 +
//! process_results Err 终态 collect 无效预分配为零（G24-D1/D4）。
//!
//! 口径照 tests/text_alloc.rs：事件计数全局分配器 + 线程局部窗口。collect 的
//! Vec 分配属于调用方（模块 doc 契约），不进零分配臂——对照臂单列证明窗口
//! 可见性（判别力：collect 若混入零分配臂即假绿）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{Mutex, MutexGuard, PoisonError};

use std_ext::iter::{
    EitherOrBoth, MinMaxResult, dedup, dedup_by, interleave, minmax, process_results, zip_longest,
};

#[cfg(feature = "log-embed")]
#[path = "common/log_capture.rs"]
mod log_capture;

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
    let _g = serial();
    assert_eq!(
        allocs(|| {
            let v = vec![0u8; 32];
            black_box(&v);
        }),
        1
    );
}

#[test]
fn adapters_construct_zero_alloc() {
    let _g = serial();
    let data: Vec<i32> = (0..64).collect();
    let (x, y) = (data.clone(), data.clone());
    let (p, q) = (data.clone(), data.clone());
    let m = data.clone();
    assert_eq!(
        allocs(move || {
            let _ = zip_longest(x, y);
        }),
        0,
        "zip_longest 构造"
    );
    assert_eq!(
        allocs(move || {
            let _ = interleave(p, q);
        }),
        0,
        "interleave 构造"
    );
    assert_eq!(
        allocs(move || {
            let _ = dedup(m);
        }),
        0,
        "dedup 构造"
    );
    let d = data.clone();
    assert_eq!(
        allocs(move || {
            let _ = dedup_by(d, PartialEq::eq);
        }),
        0,
        "dedup_by 构造"
    );
    let d = data.clone();
    assert_eq!(
        allocs(move || {
            let _ = minmax(d);
        }),
        0,
        "minmax 本体（消费即遍历）"
    );
}

#[test]
fn adapters_next_drain_zero_alloc() {
    let _g = serial();
    let data: Vec<i32> = (0..64).collect();

    let (d1, d2) = (data.clone(), data.clone());
    assert_eq!(
        allocs(move || {
            let mut n = 0usize;
            for x in zip_longest(d1, d2) {
                if matches!(black_box(x), EitherOrBoth::Both(0, _)) {
                    n += 1;
                }
            }
            n
        }),
        0,
        "zip_longest next 本体"
    );

    let (d1, d2) = (data.clone(), data.clone());
    assert_eq!(
        allocs(move || {
            let mut n = 0usize;
            for x in interleave(d1, d2) {
                if black_box(x) == 0 {
                    n += 1;
                }
            }
            n
        }),
        0,
        "interleave next 本体"
    );

    let d = data.clone();
    assert_eq!(
        allocs(move || {
            let mut n = 0usize;
            for x in dedup(d) {
                if black_box(x) == 0 {
                    n += 1;
                }
            }
            n
        }),
        0,
        "dedup next 本体（含 held 轮转）"
    );
}

#[test]
fn adapters_fold_zero_alloc() {
    let _g = serial();
    let data: Vec<i32> = (0..64).collect();

    let (d1, d2) = (data.clone(), data.clone());
    assert_eq!(
        allocs(move || zip_longest(d1, d2).fold(0usize, |acc, _| acc + 1)),
        0,
        "zip_longest fold"
    );
    let (d1, d2) = (data.clone(), data.clone());
    assert_eq!(
        allocs(move || interleave(d1, d2).fold(0usize, |acc, _| acc + 1)),
        0,
        "interleave fold"
    );
    let d = data.clone();
    assert_eq!(
        allocs(move || dedup(d).fold(0usize, |acc, _| acc + 1)),
        0,
        "dedup fold"
    );
    let d = data.clone();
    assert_eq!(
        allocs(move || dedup_by(d, PartialEq::eq).fold(0usize, |acc, _| acc + 1)),
        0,
        "dedup_by fold"
    );
}

#[test]
fn minmax_into_option_zero_alloc() {
    let _g = serial();
    assert_eq!(
        allocs(|| {
            let _ = MinMaxResult::<i32>::NoElements.into_option();
        }),
        0
    );
    assert_eq!(
        allocs(|| {
            let _ = MinMaxResult::OneElement(1).into_option();
        }),
        0,
        "OneElement 克隆补对（i32 Copy 无堆）"
    );
    assert_eq!(
        allocs(|| {
            let _ = MinMaxResult::MinMax(1, 2).into_option();
        }),
        0
    );
}

#[test]
fn process_results_default_face_zero_alloc_and_err_collect_no_prealloc() {
    let _g = serial();

    // 全 Ok next/fold 本体零分配（默认面无事件无状态）
    let ok: Vec<Result<i32, &str>> = (0..64).map(Ok).collect();
    let d = ok.clone();
    assert_eq!(
        allocs(move || {
            let _ = process_results(d, |it| it.fold(0usize, |acc, _| acc + 1));
        }),
        0,
        "process_results fold 本体（默认面）"
    );
    let d = ok;
    assert_eq!(
        allocs(move || {
            let _ = process_results(d, |it| {
                let mut n = 0usize;
                for x in it {
                    if black_box(x) == 0 {
                        n += 1;
                    }
                }
                n
            });
        }),
        0,
        "process_results next 本体（默认面）"
    );

    // G24-D1：拉到首 Err 终态后 collect 必须零分配（不得按底源剩余 upper 预分配）
    let err_data: Vec<Result<i32, &str>> = (0..1000)
        .map(|i| if i == 3 { Err("boom") } else { Ok(i) })
        .collect();
    let d = err_data;
    assert_eq!(
        allocs(move || {
            let _ = process_results(d, |it| {
                let mut it = it;
                while it.next().is_some() {}
                it.collect::<Vec<i32>>()
            });
        }),
        0,
        "Err 终态 collect 零分配（G24-D1 无效预分配禁令）"
    );

    // 对照臂：全 Ok collect 分配可见（collect 分配属于调用方，不混入零分配臂）
    let ok: Vec<Result<i32, &str>> = (0..64).map(Ok).collect();
    let d = ok;
    assert!(
        allocs(move || {
            let _ = process_results(d, |it| it.collect::<Vec<i32>>());
        }) >= 1,
        "对照臂：collect 分配窗口必须可见"
    );
}

// ── log-embed 面：事件成本单独计（G24-D4/D6）──

#[cfg(feature = "log-embed")]
mod log_embed_face {
    use super::log_capture::Capture;
    use super::*;

    /// 全 Ok 零事件零分配；首 Err 事件路径的分配 == 同形直接 tracing 事件
    /// （迭代器面零附加分配，事件成本归 telemetry——G24-D6 收窄声明）。
    #[test]
    fn process_results_event_path_alloc_accounting() {
        let _g = serial();
        let ok: Vec<Result<i32, &str>> = (0..64).map(Ok).collect();
        let err: Vec<Result<i32, &str>> = (0..64)
            .map(|i| if i == 8 { Err("boom") } else { Ok(i) })
            .collect();
        let ok2 = ok;
        let err2 = err.clone();

        // 预热：事件路径首次调用的惰性基建不进计量窗（首窗一次性成本豁免）
        let warm = Capture::new();
        tracing::subscriber::with_default(warm.subscriber(), || {
            tracing::warn!(target: "skeleton::iter::process_results", pos = 0u64);
        });

        // 全 Ok：零事件零分配
        let cap_ok = Capture::new();
        let ok_allocs = tracing::subscriber::with_default(cap_ok.subscriber(), || {
            allocs(move || {
                let _ = process_results(ok2, |it| it.fold(0usize, |acc, _| acc + 1));
            })
        });
        assert_eq!(ok_allocs, 0, "全 Ok 零分配");
        assert!(cap_ok.events().is_empty(), "全 Ok 零事件");

        // 首 Err：分配 == 同形直接事件；事件恰 1（预热 1 + API 1）
        let cap_direct = Capture::new();
        let direct = tracing::subscriber::with_default(cap_direct.subscriber(), || {
            tracing::warn!(target: "skeleton::iter::process_results", pos = 8u64);
            allocs(|| tracing::warn!(target: "skeleton::iter::process_results", pos = 8u64))
        });
        let cap_api = Capture::new();
        let via_api = tracing::subscriber::with_default(cap_api.subscriber(), || {
            tracing::warn!(target: "skeleton::iter::process_results", pos = 8u64);
            allocs(move || {
                let _ = process_results(err2, |it| {
                    let mut it = it;
                    while it.next().is_some() {}
                    0usize
                });
            })
        });
        assert_eq!(
            via_api, direct,
            "首 Err 事件路径分配 == 同形直接事件（迭代器面零附加）"
        );
        assert_eq!(
            cap_api.events().len(),
            2,
            "首 Err 恰发一事件（预热 + API 各 1）"
        );
    }
}
