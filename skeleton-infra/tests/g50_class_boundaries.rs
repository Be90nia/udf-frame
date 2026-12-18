#![cfg(feature = "pool")]
//! issue#326（G50）：选档边界向量与档外 factory 语义锁定。
//!
//! 覆盖：need=0 / class-1 / class / class+1 / need=max / max+1 / `usize::MAX`
//! （factory 收**原始请求字节**——测试 factory 只记录不分配，不为 OOM 做
//! 会 abort 进程的不安全分配）；`over_max_degraded` = **尝试计数**（factory
//! 调用前 +1，panic 也计入）；档外 factory panic 的传播与账本零污染；
//! 增容件回 origin 档后下位使用者观察到超额容量（等重纪律归调用方的已知
//! 行为——不是自动保持等重）。

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use skeleton_infra::SizeClassPool;

/// 析构可计数探针。
struct Probe {
    data: Vec<u8>,
    drops: Arc<AtomicUsize>,
}

impl Probe {
    fn bare(drops: &Arc<AtomicUsize>) -> Self {
        Self {
            data: Vec::new(),
            drops: Arc::clone(drops),
        }
    }

    fn allocated(capacity: usize, drops: &Arc<AtomicUsize>) -> Self {
        Self {
            data: Vec::with_capacity(capacity),
            drops: Arc::clone(drops),
        }
    }

    fn capacity(&self) -> usize {
        self.data.capacity()
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

/// 相邻字节边界 + 极值：`class-1 / class / class+1`、need=0（选第一档——已知
/// 行为，锁定）、need=max、max+1；超最大档请求（含 `usize::MAX`）按**原始请求
/// 字节**直达 factory，绝不静默回退到最大档（factory 只造空探针，不为 OOM 做
/// 会 abort 进程的按请求分配）。
#[test]
fn selection_covers_adjacent_boundaries_and_extremes() {
    let drops = Arc::new(AtomicUsize::new(0));
    let drops_for_factory = Arc::clone(&drops);
    let pool = SizeClassPool::new([64usize, 1024], 2, 2, move |_size| {
        Probe::bare(&drops_for_factory)
    });

    // (请求字节, 期望档位下标, 期望档字节)
    let cases = [
        (0usize, Some(0usize), 64usize), // need=0 → 第一档（锁定该行为）
        (63, Some(0), 64),               // class-1
        (64, Some(0), 64),               // class
        (65, Some(1), 1024),             // class+1 → 下一档
        (1024, Some(1), 1024),           // need=max（恰等于最大档）
    ];
    for (need, index, class) in cases {
        let handle = pool.acquire(need);
        assert_eq!(handle.class_index(), index, "need {need} 档位下标");
        assert_eq!(handle.class_bytes(), class, "need {need} 档字节");
        assert!(!handle.is_over_max_degraded(), "need {need} 非档外");
        drop(handle);
    }

    // max+1 与 usize::MAX：档外直构，handle 记原始请求字节。
    for need in [1025usize, 1usize << 20, usize::MAX] {
        let handle = pool.acquire(need);
        assert_eq!(handle.class_index(), None, "need {need} 应档外");
        assert_eq!(handle.class_bytes(), need, "档外按原始请求字节");
        assert!(handle.is_over_max_degraded(), "need {need} 档外标记");
        drop(handle);
    }
    assert_eq!(
        pool.metrics().over_max_degraded,
        3,
        "三次档外请求各计一次尝试"
    );
}

/// `over_max_degraded` = **尝试计数**：调用 factory 之前 +1——factory panic
/// 的尝试同样计入；成功交付同计一次。档外 panic 原样传播、档内池零触达。
#[test]
fn over_max_degraded_is_attempt_count_and_factory_panic_is_counted() {
    let drops = Arc::new(AtomicUsize::new(0));
    let panic_on_first_over_max = AtomicBool::new(true);
    let drops_for_factory = Arc::clone(&drops);
    let pool = SizeClassPool::new([64usize, 1024], 2, 2, move |size| {
        // 仅首次档外请求 panic（size > 1024 ⇒ 档外路径）。
        if size > 1024 && panic_on_first_over_max.swap(false, Ordering::SeqCst) {
            panic!("档外 factory 注入 panic");
        }
        Probe::allocated(size.min(1 << 16), &drops_for_factory)
    });

    // 首次档外请求：factory panic——尝试已计数（fetch_add 在调用 factory 之前）。
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pool.acquire(4096)));
    assert!(outcome.is_err(), "档外 factory panic 原样传播");
    assert_eq!(
        pool.metrics().over_max_degraded,
        1,
        "尝试口径：panic 的尝试也计数"
    );
    assert_eq!(drops.load(Ordering::SeqCst), 0, "对象未构造成功，无析构");
    let metrics = pool.metrics();
    assert_eq!(metrics.idle(), 0, "档内池零触达");
    assert_eq!(metrics.borrowed(), 0);
    assert_eq!(metrics.class_degraded(), 0);

    // 撤防后（旗标已翻）同请求成功：第二次尝试再计一次。
    let handle = pool.acquire(4096);
    assert!(handle.is_over_max_degraded());
    assert_eq!(pool.metrics().over_max_degraded, 2, "成功交付同计一次尝试");
    drop(handle);
    assert_eq!(drops.load(Ordering::SeqCst), 1, "档外件归还即释放");
}

/// 增容件回 origin 档（既有语义）+ 下位使用者观察到**超额容量**（已知行为：
/// 池不做等重校验，归一是调用方/reset 钩子的责任——「按原档归还」≠「自动
/// 保持等重」）。
#[test]
fn grown_object_returns_to_origin_and_next_user_observes_oversized_capacity() {
    let drops = Arc::new(AtomicUsize::new(0));
    let drops_for_factory = Arc::clone(&drops);
    let pool = SizeClassPool::new([64usize, 1024, 8192], 2, 2, move |size| {
        Probe::allocated(size, &drops_for_factory)
    });

    let mut handle = pool.acquire(600); // → 1024 档。
    handle.data.reserve(8192); // 借出期增容（越过下一档字节量）。
    assert!(handle.capacity() >= 8192);
    let origin = handle.class_index();
    drop(handle); // 回 1024 档（origin 归还，不按涨大后容量反推）。

    let metrics = pool.metrics();
    assert_eq!(metrics.classes[1].pool.core.idle, 1, "回到借出时的 1024 档");
    assert_eq!(metrics.classes[2].pool.core.idle, 0, "未飘到 8192 档");

    // 已知行为：下一位 1024 档使用者复用到的是**增容后**的件——超额容量如实
    // 交付（文档钉死：等重纪律归调用方）。
    let next = pool.acquire(600);
    assert_eq!(next.class_index(), origin, "复用件来自 origin 档");
    assert!(
        next.capacity() >= 8192,
        "复用件带超额容量（池不做等重校验）：{}",
        next.capacity()
    );
    drop(next);
    assert_eq!(drops.load(Ordering::SeqCst), 0, "正常件留池不析构");
}
