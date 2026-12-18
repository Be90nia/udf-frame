#![cfg(feature = "pool")]
//! issue#326（G50）：多档并发 / 偏斜、多档同时满载的逐档隔离、共享字节预算
//! 争用与回收、metrics 全局镜像防误用。
//!
//! 等待纪律（wave2b 教训）：所有并发段只用 join 收敛——借还路径结构上永不
//! 阻塞（无等待谓词、无轮询、无 sleep），断言全部在 join 之后做；等待余量
//! 由 join 的确定性收敛保证，不存在「参数给不足」的等待面。

use std::sync::{
    Arc, Barrier,
    atomic::{AtomicUsize, Ordering},
};

use skeleton_infra::SizeClassPool;

/// 析构可计数探针。
struct Probe {
    data: Vec<u8>,
    drops: Arc<AtomicUsize>,
}

impl Probe {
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

fn fixture(
    class_bytes: &[usize],
    per_class_max: usize,
    idle_cap: usize,
) -> (SizeClassPool<Probe>, Arc<AtomicUsize>) {
    let drops = Arc::new(AtomicUsize::new(0));
    let drops_for_factory = Arc::clone(&drops);
    // `&[usize]` 按引用迭代（Item = &usize）不满足 `IntoIterator<Item = usize>`
    // ——先落 Vec 再传（测试面，分配无关紧要）。
    let pool = SizeClassPool::new(class_bytes.to_vec(), per_class_max, idle_cap, move |size| {
        Probe::allocated(size, &drops_for_factory)
    });
    (pool, drops)
}

/// 多档并发 uniform + skew：8 线程 × 200 次，前 2 线程为双热点（80% 请求落
/// 两个档）——全部请求被服务（借还永不失败），join 后逐档与聚合账本守恒。
#[test]
fn concurrent_multi_class_uniform_and_skew_keeps_ledger_bounded() {
    let (pool, _drops) = fixture(&[64, 256, 1024, 4096], 8, 4);
    let pool = Arc::new(pool);
    let barrier = Arc::new(Barrier::new(8));

    let handles: Vec<_> = (0..8u32)
        .map(|t| {
            let pool = Arc::clone(&pool);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait(); // 同步起跑（最大化并发窗口，不控制交错）。
                for i in 0..200u32 {
                    // 请求分布：t<2 = 热点线程（80% 双热点 skew），其余 uniform。
                    let need = if t < 2 {
                        if i % 10 < 8 {
                            [64usize, 256][usize::from(i % 2 == 1)]
                        } else {
                            [1024, 4096][usize::from(i % 2 == 1)]
                        }
                    } else {
                        [64, 256, 1024, 4096][((i + t) % 4) as usize]
                    };
                    let handle = pool.acquire(need);
                    assert!(handle.class_index().is_some(), "全部档内请求");
                    assert!(handle.capacity() >= need, "容量不小于请求");
                    drop(handle);
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("并发借还不得 panic");
    }

    let metrics = pool.metrics();
    assert_eq!(metrics.borrowed(), 0, "join 后零在借");
    assert!(
        metrics.idle() <= 4 * 4,
        "Σidle ≤ K × idle_cap：{}",
        metrics.idle()
    );
    for (index, stat) in metrics.classes.iter().enumerate() {
        assert!(
            stat.pool.core.idle <= 4,
            "档 {index} idle ≤ idle_cap：{}",
            stat.pool.core.idle
        );
        assert_eq!(stat.pool.core.borrowed, 0);
    }
    assert_eq!(metrics.over_max_degraded, 0, "无档外请求");
    let constructed: u64 = metrics.classes.iter().map(|c| c.pool.constructed).sum();
    assert!(constructed >= 1, "至少首轮构造过：{constructed}");
}

/// 多档同时满载：每档 universe 各自满 ⇒ 每档第 2 件走**该档**池内降级（对象
/// 轴逐档隔离——不借用他档对象）；降级件归还即释放，正常件留存。
#[test]
fn simultaneous_multi_class_saturation_degrades_per_class_independently() {
    let (pool, drops) = fixture(&[64, 256, 1024, 4096], 1, 1); // 每档只容 1 件正常借出。

    let mut held = Vec::new();
    for need in [64usize, 256, 1024, 4096] {
        held.push(pool.acquire(need)); // 正常件（占满该档 universe）。
        held.push(pool.acquire(need)); // 该档第 2 件 ⇒ 池内降级。
    }

    let metrics = pool.metrics();
    for (index, stat) in metrics.classes.iter().enumerate() {
        assert_eq!(stat.pool.degraded, 1, "档 {index} 第 2 件各自池内降级");
        assert_eq!(stat.pool.core.borrowed, 2, "borrowed 含降级借出");
        assert_eq!(stat.pool.core.idle, 0);
    }
    assert_eq!(metrics.class_degraded(), 4);
    assert_eq!(metrics.over_max_degraded, 0, "与档外降级分账");
    assert_eq!(metrics.borrowed(), 8);

    drop(held);
    let metrics = pool.metrics();
    assert_eq!(metrics.idle(), 4, "每档只有正常件留存");
    assert_eq!(metrics.borrowed(), 0);
    assert_eq!(drops.load(Ordering::SeqCst), 4, "4 个降级件归还即释放");
}

/// 共享字节预算争用与回收（确定性饱和段 + 并发争用段）：
/// 预算 128B < 全档 idle 上界 ⇒ 归还按容量因丢弃；held 全程 ≤ total；
/// idle 全额借出 ⇒ 全局 held 回零（借出即回卷）。
#[test]
fn shared_byte_budget_contention_saturates_and_reclaims() {
    let drops = Arc::new(AtomicUsize::new(0));
    let drops_for_factory = Arc::clone(&drops);
    let pool = SizeClassPool::with_byte_budget(
        [64usize, 4096],
        4,
        4,
        128,
        move |probe: &Probe| probe.capacity(),
        move |size| Probe::allocated(size, &drops_for_factory),
    );

    // 确定性饱和段：64 档两件入槽（64×2 = 128 = 预算饱和）。
    let mut small = Vec::new();
    for _ in 0..2 {
        let handle = pool.acquire(60);
        assert_eq!(handle.class_index(), Some(0));
        small.push(handle);
    }
    drop(small);
    let metrics = pool.metrics();
    assert_eq!(metrics.idle(), 2);
    assert_eq!(metrics.idle_bytes, 128, "全局 held = 两件 64B 计量合计");
    assert_eq!(metrics.byte_budget, 128);

    // 4096 档归还：预算耗尽 ⇒ 按容量因丢弃（字节轴跨档共享但硬上界不破）。
    let big = pool.acquire(4096);
    assert_eq!(big.class_index(), Some(1));
    drop(big);
    let metrics = pool.metrics();
    assert_eq!(metrics.idle_bytes, 128, "4096B 件超预算被拒，held 不变");
    assert!(
        metrics.classes[1].pool.core.dropped_overflow >= 1,
        "超预算丢弃走容量因计数"
    );
    assert_eq!(drops.load(Ordering::SeqCst), 1, "超预算件已析构");

    // 并发争用段：4 线程 × 100 次 64 档借还（热点档 + 共享预算争用）。
    let pool = Arc::new(pool);
    let barrier = Arc::new(Barrier::new(4));
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let pool = Arc::clone(&pool);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                for i in 0..100u32 {
                    let handle = pool.acquire(if i % 3 == 0 { 4096 } else { 64 });
                    assert!(handle.capacity() >= 64);
                    drop(handle);
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("共享预算并发借还不得 panic");
    }

    let metrics = pool.metrics();
    assert_eq!(metrics.borrowed(), 0);
    assert!(
        metrics.idle_bytes <= metrics.byte_budget,
        "held ≤ total 全程"
    );
    assert!(metrics.idle() <= 2 * 4, "Σidle ≤ K × idle_cap");

    // idle 全额借出 ⇒ 全局 held 回零（借出即回卷；句柄在手时断言）。
    let mut drain = Vec::new();
    for _ in 0..8 {
        drain.push(pool.acquire(64));
    }
    assert_eq!(
        pool.metrics().idle_bytes,
        0,
        "64 档 idle 全部借出 ⇒ 共享账本回零"
    );
    drop(drain);
    let metrics = pool.metrics();
    assert!(
        metrics.idle_bytes <= metrics.byte_budget,
        "归还重新认领不越界"
    );
}

/// metrics 全局镜像防误用：`with_byte_budget` 下每档 `pool.idle_bytes` 都等于
/// 全局 held（含 0 留存档）——按档求和 = 档数 × 全局 held 的重复计数（文档
/// 红线的行为面钉死）。
#[test]
fn per_class_idle_bytes_mirror_the_global_held_and_must_not_be_summed() {
    let drops = Arc::new(AtomicUsize::new(0));
    let drops_for_factory = Arc::clone(&drops);
    let pool = SizeClassPool::with_byte_budget(
        [64usize, 1024, 8192],
        4,
        4,
        1 << 20,
        move |probe: &Probe| probe.capacity(),
        move |size| Probe::allocated(size, &drops_for_factory),
    );

    // 只在 1024 档留存 2 件（全局 held = 2 × 1024 = 2048）。
    let mut holders = Vec::new();
    for _ in 0..2 {
        holders.push(pool.acquire(600));
    }
    drop(holders);

    let metrics = pool.metrics();
    assert_eq!(metrics.idle_bytes, 2048, "顶层 = 全档共享 held 汇总口");
    assert_eq!(metrics.byte_budget, 1 << 20);
    // 防误用：0 留存的档其 pool.idle_bytes 同样等于全局 held（镜像，非归因）。
    assert_eq!(
        metrics.classes[0].pool.idle_bytes, 2048,
        "0 留存档同读全局 held ⇒ 镜像"
    );
    assert_eq!(metrics.classes[1].pool.idle_bytes, 2048);
    assert_eq!(metrics.classes[2].pool.idle_bytes, 2048);
    // 求和 = 档数 × 全局 held：重复计数的直接证据（禁止用法）。
    let summed: usize = metrics.classes.iter().map(|c| c.pool.idle_bytes).sum();
    assert_eq!(
        summed,
        3 * metrics.idle_bytes,
        "每档读数 × 档数 = 重复计数（文档钉死禁止求和）"
    );
    // 聚合口径：idle()/borrowed() 不构成宇宙不变量（此处仅守恒断言）。
    assert_eq!(metrics.idle(), 2);
    assert_eq!(metrics.borrowed(), 0);
}
