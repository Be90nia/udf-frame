#![cfg(feature = "memgov")]
//! #335 B.4（G43–G54 Infra tail）：G46 并发 bump 窗口饱和计数。
//!
//! 矩阵缺口（docs/audit/phase2/G43-G54-infra-tail.md G46 Test 7→8）：
//! 「8 需并发 bump 窗口饱和计数测试」。既有并发面只有
//! `g46_alloc_site_gate_semantics` 的 toggle **采样上界**（count ≤ issued）；
//! 本文件把闸钉在全程开，钉**精确**饱和与窗口语义。
//!
//! 判别力：
//! - 计数原子性变异（fetch_add 降级为 load/add/store）⇒ 竞态丢更新，
//!   count < 精确总数红；
//! - reset 语义变异（误清站点名/开关，或 reset 后窗口串味）⇒
//!   reset 后按名 find 命中/再 bump 精确红；
//! - 表间计数器共享变异 ⇒ 两张独立表并发精确计数互相污染红。
//!
//! 确定性纪律：barrier 对齐 + join happens-before（join 后读侧无论内存序都
//! 可见终值）；无 sleep。每测专用站点/表，互不触碰（libtest 并行安全）。

use std::sync::Arc;
use std::sync::Barrier;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use skeleton_infra::alloc_site::{find, global_enabled};
use skeleton_infra::alloc_sites;

alloc_sites! {
    pub static B4_MAIN = { B4_ALPHA, B4_BETA };
}

alloc_sites! {
    pub static B4_SIDE = { B4_GAMMA };
}

alloc_sites! {
    pub static B4_THIRD = { B4_DELTA };
}

const THREADS: usize = 8;
const PER_THREAD: usize = 4_000;

/// 并发饱和精确计数：闸全程开（排除采样噪声轴——闸语义归 g46 文件），
/// 8 线程 barrier 对齐各 bump 4000 次，join 后读数必须**恰好**等于
/// THREADS×PER_THREAD。丢一件 = 竞态丢更新，红。
#[test]
fn concurrent_bump_saturates_exactly() {
    assert!(global_enabled(), "两级开关默认全开（本测前提）");
    B4_ALPHA.set_enabled(true);
    B4_ALPHA.reset();
    assert_eq!(B4_ALPHA.count(), 0u64, "起点取实测基线，不依赖新实例必零");

    let barrier = Arc::new(Barrier::new(THREADS));
    thread::scope(|scope| {
        for _ in 0..THREADS {
            let barrier = Arc::clone(&barrier);
            scope.spawn(move || {
                barrier.wait();
                for _ in 0..PER_THREAD {
                    B4_ALPHA.bump();
                }
            });
        }
    });

    assert_eq!(
        B4_ALPHA.count(),
        (THREADS * PER_THREAD) as u64,
        "精确饱和：任何一次并发 bump 丢失即红（计数必须原子）"
    );
}

/// 窗口语义：持续 bump 期间窗口读数单调不减且不超过已发出上界；停止后
/// 精确收敛；reset 只清计数——站点名/开关保留，再 bump 从零精确起算。
#[test]
fn bump_window_reads_monotone_and_reset_clears_count_only() {
    B4_BETA.set_enabled(true);
    B4_BETA.reset();

    const WORKERS: usize = 4;
    const ROUNDS: usize = 20_000;

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let issued = Arc::new(AtomicUsize::new(0));
    thread::scope(|scope| {
        let mut handles = Vec::new();
        for _ in 0..WORKERS {
            let stop = Arc::clone(&stop);
            let issued = Arc::clone(&issued);
            handles.push(scope.spawn(move || {
                for _ in 0..ROUNDS {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    // 发出计数先于 bump：任意采样点 count ≤ issued 恒成立。
                    issued.fetch_add(1, Ordering::Relaxed);
                    B4_BETA.bump();
                }
            }));
        }

        // 窗口采样：至少两拍，读数单调不减且不超过已发出上界（实时 issued）。
        let mut prev = B4_BETA.count();
        for _ in 0..8 {
            let now = B4_BETA.count();
            assert!(
                now >= prev,
                "窗口读数倒退（prev={prev} now={now}）：计数被窗口外重置"
            );
            let bound = issued.load(Ordering::Relaxed) as u64;
            assert!(now <= bound, "窗口读数 {now} 超过已发出上界 {bound}");
            prev = now;
        }

        stop.store(true, Ordering::Release);
        for h in handles {
            h.join().expect("bump 线程不得 panic");
        }
    });
    assert_eq!(
        B4_BETA.count(),
        issued.load(Ordering::Relaxed) as u64,
        "读数与实际发出数精确对账：竞态丢更新即红"
    );

    // reset 只清计数：站点名与开关保留，find 按名仍命中；再 bump 从零精确起算。
    B4_BETA.reset();
    assert_eq!(B4_BETA.count(), 0u64, "reset 清计数");
    assert!(
        B4_BETA.is_enabled(),
        "reset 不得连开关一起清（reset-clears-count-only 契约）"
    );
    let by_name = find(B4_MAIN, "B4_BETA").expect("reset 后按名仍命中");
    assert_eq!(by_name.count(), 0u64);
    by_name.bump();
    assert_eq!(B4_BETA.count(), 1u64, "reset 后窗口从零精确起算");
}

/// 表间独立性（并发面）：两张独立宏表被不相交线程组**同时** bump，
/// 各自精确——共享底层计数器的变异让两表读数互相污染（偏多/偏少），红。
#[test]
fn independent_tables_stay_exact_under_concurrent_bumps() {
    B4_GAMMA.set_enabled(true);
    B4_DELTA.set_enabled(true);
    B4_GAMMA.reset();
    B4_DELTA.reset();

    let barrier = Arc::new(Barrier::new(THREADS * 2));
    thread::scope(|scope| {
        for _ in 0..THREADS {
            let barrier = Arc::clone(&barrier);
            scope.spawn(move || {
                barrier.wait();
                for _ in 0..PER_THREAD {
                    B4_GAMMA.bump();
                }
            });
        }
        for _ in 0..THREADS {
            let barrier = Arc::clone(&barrier);
            scope.spawn(move || {
                barrier.wait();
                for _ in 0..PER_THREAD {
                    B4_DELTA.bump();
                }
            });
        }
    });

    assert_eq!(
        B4_GAMMA.count(),
        (THREADS * PER_THREAD) as u64,
        "SIDE 表精确：被 THIRD 表污染即红"
    );
    assert_eq!(
        B4_DELTA.count(),
        (THREADS * PER_THREAD) as u64,
        "THIRD 表精确：被 SIDE 表污染即红"
    );
}
