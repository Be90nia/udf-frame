#![cfg(feature = "class-basin")]

//! `tiered_basin` 公开 API 集成测试（链接非 `cfg(test)` 库，只用公开接口与真实 OS worker/池）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use skeleton_infra::objpool::ObjectPool;
use skeleton_infra::tiered_basin::{
    BasinClock, CancelToken, CloseMode, ClosePoolPolicy, ConfigError, Executor, JoinObservation,
    PoolConvergence, SliceError, SliceHandle, StickyMode, SubmitErrorKind, SubmitItem,
    SubmitOptions, TaskExit, WaitOutcome, observe_pool_convergence,
};
use std::sync::Weak;
use std::sync::mpsc;

struct CountingAlloc;

static LARGE_ALLOCS: AtomicUsize = AtomicUsize::new(0);
// why cfg_attr：ALLOC_SERIAL 仅被下方 #[cfg(windows)] 只读页测试使用，
// Linux 交叉编译（--all-features 全目标 clippy -D warnings）下为合法死代码。
#[cfg_attr(not(windows), allow(dead_code))]
static ALLOC_SERIAL: Mutex<()> = Mutex::new(());
const LARGE_THRESHOLD: usize = 16 * 1024;

// SAFETY: 仅透传给 System 分配器，按 layout 统计大块分配计数，不修改任何分配语义。
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.size() >= LARGE_THRESHOLD {
            LARGE_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: layout 由 GlobalAlloc 调用方保证合法，原样转交系统分配器。
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: ptr/layout 原样来自同一分配器。
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if new_size >= LARGE_THRESHOLD {
            LARGE_ALLOCS.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: ptr/layout/new_size 由 GlobalAlloc 调用方保证合法。
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL_ALLOC: CountingAlloc = CountingAlloc;

fn base_builder(k: u32, w: u8, workers: usize) -> skeleton_infra::tiered_basin::ExecutorBuilder {
    Executor::builder(k, w)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(None)
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(workers)
}

fn opts(
    weight_tier: u8,
    class_id: skeleton_infra::tiered_basin::ClassId,
    cancellable: bool,
) -> SubmitOptions {
    SubmitOptions {
        weight_tier,
        class_id,
        cancellable,
    }
}

#[test]
fn it03_public_budget_and_softcap_rejection() {
    let ex = base_builder(1, 2, 1)
        .max_pending_tasks(4)
        .initial_queue_capacity_per_bucket(4)
        .metadata_budget(1 << 20)
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let h1 = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: 1usize,
            job: |_, v| TaskExit::Completed(v + 1),
        })
        .expect("first");
    assert_eq!(
        h1.wait_timeout(Duration::from_secs(2)),
        WaitOutcome::Completed(2),
        "trivial task must complete within 2s upper bound (TimedOut is a regression signal)"
    );

    let job = |_: CancelToken, n: usize| TaskExit::Completed(n * 2);
    let items: Vec<_> = (0..10)
        .map(|i| SubmitItem {
            options: opts(0, c0, true),
            handle: i,
            job,
        })
        .collect();
    // 软容量 max_pending=4，一批 10 条超过软容量：整批拒绝并原封退回 10 条
    let err = ex
        .submit_batch(items)
        .expect_err("soft cap rejects batch of 10");
    assert_eq!(
        *err.kind(),
        SubmitErrorKind::QueueSoftCapExceeded { cap: 4 }
    );
    let returned = err.into_item();
    assert_eq!(returned.len(), 10);
    assert!(returned.iter().all(|it| it.options.weight_tier == 0));
    let m = ex.metrics_snapshot();
    assert!(m.metadata_used_total <= m.metadata_budget);
    let _ = ex.join();
}

#[test]
fn it05_public_four_producers_close_drain() {
    let ex = base_builder(2, 2, 4)
        .max_pending_tasks(20_000)
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let exec = Arc::new(AtomicUsize::new(0));

    let handles = thread::scope(|s| {
        let ex_ref = &ex;
        let exec_ref = &exec;
        let mut prods = Vec::new();
        for _ in 0..4 {
            prods.push(s.spawn(move || {
                let mut local_hs = Vec::new();
                for i in 0..120usize {
                    let e_c = Arc::clone(exec_ref);
                    let job = move |_: CancelToken, _: usize| {
                        e_c.fetch_add(1, Ordering::Relaxed);
                        TaskExit::Completed(i)
                    };
                    match ex_ref.submit(SubmitItem {
                        options: opts(0, c0, true),
                        handle: i,
                        job,
                    }) {
                        Ok(h) => local_hs.push(h),
                        Err(e) => assert_eq!(*e.kind(), SubmitErrorKind::Closed),
                    }
                }
                local_hs
            }));
        }
        s.spawn(move || {
            thread::sleep(Duration::from_millis(4));
            ex_ref.close(CloseMode::Drain);
        });
        let mut out = Vec::new();
        for p in prods {
            out.extend(p.join().expect("producer"));
        }
        out
    });
    let ok_n = handles.len();
    assert!(
        ok_n >= 1,
        "close(Drain) must not beat all producer submissions (no empty-run false green)"
    );
    let _ = ex.join();
    assert!(
        handles
            .iter()
            .all(|h| h.outcome() == Some(skeleton_infra::tiered_basin::TaskOutcome::Completed))
    );
    assert_eq!(exec.load(Ordering::Relaxed), ok_n);
}

#[test]
fn it07_public_non_cancellable_timeout_completes() {
    let ex = base_builder(1, 2, 1).build().expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let m0 = ex.metrics_snapshot();
    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, false),
            handle: (),
            job: |_, _| {
                thread::sleep(Duration::from_millis(10));
                TaskExit::Completed(321u32)
            },
        })
        .expect("submit");
    assert!(!h.request_cancel());
    assert_eq!(
        h.wait_timeout(Duration::from_millis(1)),
        WaitOutcome::TimedOut
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while h.outcome().is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        h.outcome(),
        Some(skeleton_infra::tiered_basin::TaskOutcome::Completed)
    );
    assert_eq!(
        ex.metrics_snapshot().completed_after_timeout - m0.completed_after_timeout,
        1
    );
    let _ = ex.join();
}

#[test]
fn it10_public_panic_and_pool_reuse() {
    let pool = Arc::new(ObjectPool::new(4, 4, || vec![5u8; 32]));
    let ex = base_builder(1, 2, 1).build().expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let owned = pool.acquire_owned();
    let base_panic_dropped = pool.metrics().panic_dropped;
    let h1 = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: owned,
            job: |_, o: skeleton_infra::objpool::Owned<Vec<u8>>| -> TaskExit<usize> {
                assert_eq!(o.len(), 32);
                panic!("public IT-10 panic");
            },
        })
        .expect("submit panic job");
    let h2 = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: (),
            job: |_, _| TaskExit::Completed(888u32),
        })
        .expect("submit ok job");
    assert_eq!(
        h1.wait_timeout(Duration::from_secs(2)),
        WaitOutcome::Panicked
    );
    assert_eq!(
        h2.wait_timeout(Duration::from_secs(2)),
        WaitOutcome::Completed(888)
    );
    assert_eq!(
        h1.outcome(),
        Some(skeleton_infra::tiered_basin::TaskOutcome::Panicked)
    );
    assert_eq!(pool.metrics().panic_dropped, base_panic_dropped + 1);
    assert_eq!(pool.metrics().core.borrowed, 0);
    let _ = ex.join();
}

#[test]
fn it12_public_join_timeout_and_join() {
    let mut ex = base_builder(1, 2, 2).build().expect("build");
    let c0 = ex.class_id(0).expect("slot 0");
    let (tx, rx) = mpsc::channel::<()>();
    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, false),
            handle: (),
            job: move |_, _| {
                tx.send(()).ok();
                thread::sleep(Duration::from_millis(60));
                TaskExit::Completed(())
            },
        })
        .expect("submit");
    rx.recv_timeout(Duration::from_secs(2))
        .expect("started signal");
    match ex.join_timeout(Duration::from_millis(1)) {
        JoinObservation::StillRunning { running_tasks, .. } => assert!(running_tasks >= 1),
        other => panic!("expected StillRunning, got {other:?}"),
    }
    let report = ex.join();
    assert_eq!(report.workers_joined, 2);
    assert_eq!(
        h.outcome(),
        Some(skeleton_infra::tiered_basin::TaskOutcome::Completed)
    );
}

#[test]
fn it13_it14_public_pool_convergence_and_policies() {
    // DropOnReturn 后外部持有 → ExecutorJoinedAndNoBorrowedOut → PoolDestroyed 三态闭环
    let pool = Arc::new(ObjectPool::new(4, 4, || vec![9u8; 64]));
    let weak: Weak<ObjectPool<Vec<u8>>> = Arc::downgrade(&pool);
    let ex = base_builder(1, 2, 1)
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .build()
        .expect("build");

    let owned = pool.acquire_owned();
    let shared = ex.wrap_shared(owned);
    assert_eq!(
        observe_pool_convergence(&weak, false),
        PoolConvergence::ExternalHandlesOutstanding {
            borrowed: 1,
            idle: 0
        }
    );
    let report = ex.join();
    assert_eq!(report.workers_joined, 1);
    assert_eq!(
        observe_pool_convergence(&weak, true),
        PoolConvergence::ExternalHandlesOutstanding {
            borrowed: 1,
            idle: 0
        },
        "external SharedPooled still outstanding after executor join"
    );
    drop(shared);
    let m = pool.metrics();
    assert_eq!(m.core.borrowed, 0);
    assert_eq!(
        m.core.idle, 0,
        "DropOnReturn destroyed detached object instead of idle"
    );
    assert_eq!(
        observe_pool_convergence(&weak, true),
        PoolConvergence::ExecutorJoinedAndNoBorrowedOut
    );
    drop(pool);
    assert_eq!(
        observe_pool_convergence(&weak, true),
        PoolConvergence::PoolDestroyed
    );

    // RetainIdle：close 后延迟释放仍回 idle
    let pool2 = Arc::new(ObjectPool::new(4, 4, || vec![1u8; 32]));
    let ex2 = base_builder(1, 2, 1)
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .build()
        .expect("build2");
    let o2 = pool2.acquire_owned();
    assert!(ex2.close(CloseMode::Drain));
    let s2 = ex2.wrap_shared(o2);
    let s2_clone = s2.clone();
    drop(s2);
    assert_eq!(
        pool2.metrics().core.idle,
        0,
        "clone still holds SharedPooled"
    );
    drop(s2_clone);
    assert_eq!(
        pool2.metrics().core.idle,
        1,
        "RetainIdle returns to idle after last ref drops"
    );
    let _ = ex2.join();
    drop(pool2);
}

struct ManualClock {
    now: Mutex<Instant>,
}

impl ManualClock {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(Instant::now()),
        })
    }

    fn advance(&self, d: Duration) {
        *self.now.lock().expect("clock lock") += d;
    }
}

impl BasinClock for ManualClock {
    fn now(&self) -> Instant {
        *self.now.lock().expect("clock lock")
    }
}

struct ClockArc(Arc<ManualClock>);

impl BasinClock for ClockArc {
    fn now(&self) -> Instant {
        self.0.now()
    }
}

#[test]
#[allow(deprecated)] // legacy 动态档插件观察口（gh-346，函数级最小豁免）
fn it15_public_auto_tier_with_manual_clock() {
    let clock = ManualClock::new();
    let cfg = skeleton_infra::tiered_basin::AutoTierConfig {
        initial_tier: 1,
        max_tier: 3,
        rise_threshold: 8,
        fall_threshold: 3,
        hold_window: Duration::from_millis(10),
        settle_window: Duration::from_millis(10),
        cooldown: Duration::from_millis(40),
    };
    let ex = Executor::builder(2, 4)
        .mode(skeleton_infra::tiered_basin::ExecutorMode::DynamicTierPlugin { cfg })
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(1)
        .with_clock(ClockArc(Arc::clone(&clock)))
        .build()
        .expect("dynamic build");
    let c0 = ex.class_id(0).expect("c0");

    let (tok_tx, tok_rx) = mpsc::channel::<()>();
    let tok_rx = Arc::new(Mutex::new(tok_rx));
    let mut handles = Vec::new();
    for _ in 0..11 {
        let rx = Arc::clone(&tok_rx);
        handles.push(
            ex.submit(SubmitItem {
                options: opts(0, c0, true),
                handle: (),
                job: move |_, _| {
                    if let Ok(g) = rx.lock() {
                        let _ = g.recv_timeout(Duration::from_secs(3));
                    }
                    TaskExit::Completed(())
                },
            })
            .expect("submit"),
        );
    }
    // worker_count=1：1 条在闭包里等 token，队列中恰好 10 条
    let deadline = Instant::now() + Duration::from_secs(2);
    while ex.metrics_snapshot().class_queue_depth[0] != 10 {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }

    ex.debug_evaluate_tiers_now();
    clock.advance(cfg.hold_window);
    ex.debug_evaluate_tiers_now();
    assert_eq!(ex.auto_tier_snapshot()[0], 2);

    clock.advance(Duration::from_millis(20));
    ex.debug_evaluate_tiers_now();
    assert_eq!(ex.auto_tier_snapshot()[0], 2);
    clock.advance(Duration::from_millis(10));
    ex.debug_evaluate_tiers_now();
    assert_eq!(ex.auto_tier_snapshot()[0], 2, "cooldown blocks rise");

    // 每放行 1 个 token 恰好完成 1 个闭包并 pop 下一条：逐 token 控制队列深度精确下降 1
    let step_down_to = |target: usize| {
        while ex.metrics_snapshot().class_queue_depth[0] > target {
            let before = ex.metrics_snapshot().class_queue_depth[0];
            tok_tx.send(()).ok();
            let dline = Instant::now() + Duration::from_secs(2);
            while ex.metrics_snapshot().class_queue_depth[0] >= before {
                assert!(
                    Instant::now() < dline,
                    "queue depth must drop after releasing token"
                );
                thread::sleep(Duration::from_millis(1));
            }
        }
    };

    clock.advance(Duration::from_millis(30)); // 距上次变档（10ms 处）60ms > cooldown 40ms
    step_down_to(5); // fall_threshold(3) <= 5 <= rise_threshold(8)
    assert_eq!(ex.metrics_snapshot().class_queue_depth[0], 5);
    ex.debug_evaluate_tiers_now();
    clock.advance(cfg.settle_window);
    ex.debug_evaluate_tiers_now();
    assert_eq!(ex.auto_tier_snapshot()[0], 2, "hysteresis band holds");

    step_down_to(2); // depth 2 < fall_threshold(3)
    ex.debug_evaluate_tiers_now();
    assert_eq!(
        ex.auto_tier_snapshot()[0],
        2,
        "below_since recorded, not yet elapsed"
    );
    clock.advance(cfg.settle_window);
    ex.debug_evaluate_tiers_now();
    assert_eq!(ex.auto_tier_snapshot()[0], 1, "falls from 2 to 1");

    let (rise, fall) = ex.auto_tier_counts();
    assert!(rise.iter().sum::<u64>() > 0 && fall.iter().sum::<u64>() > 0);

    ex.close(CloseMode::Cancel);
    for _ in 0..16 {
        tok_tx.send(()).ok();
    }
    let _ = ex.join();
}

#[test]
fn slice_error_and_builder_public_types() {
    assert_eq!(
        SliceHandle { start: 10, len: 2 }.validate(10),
        Err(SliceError::OutOfBounds {
            start: 10,
            len: 2,
            backing_len: 10
        })
    );
    assert_eq!(
        Executor::builder(1, 2)
            .fairness_dispatch_cap(None)
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::StickyModeRequired
    );
}

#[cfg(windows)]
mod readonly_pages {
    use super::*;
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn VirtualProtect(
            lpAddress: *mut c_void,
            dwSize: usize,
            flNewProtect: u32,
            lpflOldProtect: *mut u32,
        ) -> i32;
    }

    const PAGE_READONLY: u32 = 0x02;
    const PAGE_READWRITE: u32 = 0x04;
    const PAYLOAD_LEN: usize = 256 * 1024;

    struct PageGuard {
        ptr: *mut u8,
        layout: Layout,
    }

    // SAFETY: 页在生命周期内地址固定且以只读方式共享给闭包。
    unsafe impl Send for PageGuard {}
    // SAFETY: 只读访问安全（页已设 PAGE_READONLY）。
    unsafe impl Sync for PageGuard {}

    impl PageGuard {
        fn alloc_and_fill(fill: u8) -> Self {
            let layout = Layout::from_size_align(PAYLOAD_LEN, 4096).expect("layout");
            // SAFETY: layout 合法且对齐 4096。
            let ptr = unsafe { System.alloc(layout) };
            assert!(!ptr.is_null(), "page allocation failed");
            // SAFETY: ptr 指向有效 PAYLOAD_LEN 字节缓冲区，可写初始化。
            unsafe { std::ptr::write_bytes(ptr, fill, PAYLOAD_LEN) };
            Self { ptr, layout }
        }

        fn protect(&self, prot: u32) {
            let mut old: u32 = 0;
            // SAFETY: 地址页对齐且大小覆盖整个分配页。
            let ok = unsafe {
                VirtualProtect(
                    self.ptr as *mut c_void,
                    PAYLOAD_LEN,
                    prot,
                    &mut old as *mut u32,
                )
            };
            assert_ne!(ok, 0, "VirtualProtect failed");
        }

        fn all_zero(&self) -> bool {
            // SAFETY: 页可读（在设为 PAGE_READONLY 后调用），长度等于分配大小。
            let s = unsafe { std::slice::from_raw_parts(self.ptr, PAYLOAD_LEN) };
            s.iter().all(|&b| b == 0)
        }
    }

    impl Drop for PageGuard {
        fn drop(&mut self) {
            self.protect(PAGE_READWRITE);
            // SAFETY: ptr 来自同一 System.alloc(layout)。
            unsafe { System.dealloc(self.ptr, self.layout) };
        }
    }

    /// 只读视图封装：只暴露 `&[u8]`，不实现 `AsMut`/`DerefMut`/可写指针转换。
    struct ReadOnlyView {
        page: Arc<PageGuard>,
    }

    impl ReadOnlyView {
        fn bytes(&self) -> &[u8] {
            // SAFETY: 页生命周期由 Arc<PageGuard> 保持，且内容只读。
            unsafe { std::slice::from_raw_parts(self.page.ptr, PAYLOAD_LEN) }
        }
    }

    #[test]
    fn zero_payload_copy_readonly_pages_and_no_large_alloc() {
        let _serial = ALLOC_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        // 源页 A 与候选目标页 B 双向只读防护
        let page_a = Arc::new(PageGuard::alloc_and_fill(0x5A));
        let page_b = PageGuard::alloc_and_fill(0x00);
        let expected_addr = page_a.ptr as usize;

        let pa = Arc::clone(&page_a);
        let pool = Arc::new(ObjectPool::with_reset(
            64,
            64,
            move || ReadOnlyView {
                page: Arc::clone(&pa),
            },
            |_v| {}, // reset 也不触碰 payload（只读页上写视图缓冲会立即 AV）
            skeleton_infra::objpool::ResetPhase::OnReturn,
        ));

        let ex = base_builder(2, 2, 2)
            .initial_queue_capacity_per_bucket(4)
            .build()
            .expect("build");

        // 预热：先在主线程同时借出 12 个对象确保池宇宙已建满 12 个实体，再全部归还为 idle。
        // 窗口内并发最多只有 2 个 worker 各借 1 个（共 ≤2 个在借），任何时刻至少 10 个 idle
        // 可供跨片扫描命中，因此 `acquire` 不会触发新构造。
        let mut warm = Vec::new();
        for _ in 0..8 {
            warm.push(pool.acquire_owned());
        }
        drop(warm);
        assert!(
            pool.metrics().core.idle >= 8,
            "home shard idle_cap_share=8 holds all 8 warm objects"
        );
        page_a.protect(PAGE_READONLY);
        page_b.protect(PAGE_READONLY);
        assert!(page_b.all_zero(), "target page B initially all zero");

        let m_before = pool.metrics();
        let large_before = LARGE_ALLOCS.load(Ordering::Relaxed);

        let c0 = ex.class_id(0).expect("c0");
        let mut handles = Vec::new();
        for i in 0..32usize {
            handles.push(
                ex.submit(SubmitItem {
                    options: opts((i % 2) as u8, c0, true),
                    handle: Arc::clone(&pool),
                    job: move |_, p: Arc<ObjectPool<ReadOnlyView>>| {
                        let owned = p.acquire_owned();
                        let slice: &[u8] = owned.bytes();
                        assert_eq!(
                            slice.as_ptr() as usize, expected_addr,
                            "closure must receive the exact original source page A pointer (zero payload copy)"
                        );
                        assert_eq!(slice.len(), PAYLOAD_LEN);
                        let sum = slice.iter().take(64).map(|&b| b as usize).sum::<usize>();
                        drop(owned);
                        TaskExit::Completed(sum)
                    },
                })
                .expect("submit read-only view"),
            );
        }
        for h in handles {
            let out = h.wait_timeout(Duration::from_secs(3));
            assert_eq!(out, WaitOutcome::Completed(0x5A * 64));
        }
        assert_eq!(
            LARGE_ALLOCS.load(Ordering::Relaxed),
            large_before,
            "zero new >=16KiB allocations during payload window"
        );
        let m_after = pool.metrics();
        assert_eq!(
            m_after.constructed, m_before.constructed,
            "steady-state pool constructed unchanged"
        );
        assert_eq!(m_after.panic_dropped, m_before.panic_dropped);
        assert_eq!(m_after.core.borrowed, 0);

        let _ = ex.join();
        drop(pool);
        drop(page_a);
        drop(page_b);
    }
}

// join_timeout 预 join 少计修复：4 worker 空闲退出（join_timeout 的 Converged 分支先 join
// 全部已 finish 句柄）后再调 join()，workers_joined 必须报告全部 4 个（预 join 计数并入）。
#[test]
fn it17_join_timeout_prejoin_then_join_reports_all_workers() {
    let mut ex = base_builder(1, 2, 4).build().expect("build");
    let c0 = ex.class_id(0).expect("c0");
    let mut handles = Vec::new();
    for _ in 0..4u32 {
        handles.push(
            ex.submit(SubmitItem {
                options: SubmitOptions {
                    weight_tier: 0,
                    class_id: c0,
                    cancellable: false,
                },
                handle: (),
                job: |_, ()| TaskExit::Completed(()),
            })
            .expect("submit quick task"),
        );
    }
    for h in &handles {
        assert_eq!(
            h.wait_timeout(Duration::from_secs(3)),
            WaitOutcome::Completed(())
        );
    }
    // close 后 worker 排空退出；join_timeout 的 Converged 分支将已 finish 句柄预 join
    assert!(ex.close(CloseMode::Drain));
    match ex.join_timeout(Duration::from_secs(5)) {
        JoinObservation::Converged => {}
        other => panic!("expected Converged after close+drain, got {other:?}"),
    }
    let report = ex.join();
    assert_eq!(
        report.workers_joined, 4,
        "prejoined workers must be counted into join report workers_joined"
    );
}
