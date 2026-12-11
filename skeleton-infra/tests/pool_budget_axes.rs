#![cfg(feature = "pool")]
//! issue#248 池域预算轴与故障注入契约：五轴分离（alive / idle 槽 / idle 字节 /
//! in-flight 预留 / 快照一致性）、全档共享字节预算（C）、weight 钩子 panic 的
//! 字节账零泄漏（①故障注入）、池析构释账、last-hit 提示路径的正确性面、
//! per-shard 配额可观测。
//!
//! 分工：factory panic / reset panic / unwind 归还已在 `tests/object_pool.rs`
//! 与 `tests/memory_pool.rs` 覆盖——本文件只补 #248 新增面（weight 钩子 panic、
//! 池 Drop 释账、SizeClass 全局字节轴、MemoryPool in-flight 与 resize×在途工厂）。

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

use skeleton_infra::SizeClassPool;
use skeleton_infra::memgov::{CountingAllocator, MemoryPool, MemoryTuning};
use skeleton_infra::objpool::{ByteBudget, ObjectPool};

// ── 本线程存活分配净额（仪器同 tests/memory_pool.rs）────────────────────────
thread_local! {
    static OWN_LIVE: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

struct TlLive;

// SAFETY: 转发 CountingAllocator，外加本线程归属净额；null 原样透传（alloc 契约）。
// const 初始化 TLS 无惰性分配、无析构注册，分配器内读写不递归进分配。
unsafe impl std::alloc::GlobalAlloc for TlLive {
    unsafe fn alloc(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = unsafe { CountingAllocator.alloc(layout) };
        if !ptr.is_null() {
            // try_with:线程 TLS 析构期访问会 panic(分配器内 panic=abort)，取不到就不计
            OWN_LIVE.try_with(|c| c.set(c.get() + 1)).ok();
        }
        ptr
    }
    unsafe fn alloc_zeroed(&self, layout: std::alloc::Layout) -> *mut u8 {
        let ptr = unsafe { CountingAllocator.alloc_zeroed(layout) };
        if !ptr.is_null() {
            OWN_LIVE.try_with(|c| c.set(c.get() + 1)).ok();
        }
        ptr
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: std::alloc::Layout) {
        OWN_LIVE.try_with(|c| c.set(c.get() - 1)).ok();
        unsafe { CountingAllocator.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: std::alloc::Layout, new_size: usize) -> *mut u8 {
        unsafe { CountingAllocator.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: TlLive = TlLive;

fn own_live() -> isize {
    OWN_LIVE.with(std::cell::Cell::get)
}

// ── ①故障注入：weight 钩子 panic（归还 / 插入）——字节账零泄漏 ─────────────

/// 归还路径 weight 钩子 panic：borrowed/alive 回卷、字节从未认领（零泄漏）、
/// 对象不入池、池继续可用。Drop 期 panic 经 catch_unwind 捕获（非 unwind 中
/// 析构，不构成 abort 面——`drop_handle` 的处置即 `resume_unwind`）。
#[test]
fn weight_hook_panic_on_return_rolls_back_and_leaks_no_bytes() {
    // 共享预算形态：外部 Arc 即池的真实账本（断言才有效力）。
    let budget = Arc::new(ByteBudget::new(4096));
    let calls = Arc::new(AtomicUsize::new(0));
    let flag = Arc::clone(&calls);
    let pool = ObjectPool::with_shared_byte_quota(
        8,
        4,
        || Vec::<u8>::with_capacity(256),
        Arc::clone(&budget),
        move |v: &Vec<u8>| {
            if flag.fetch_add(1, Ordering::Relaxed) == 0 {
                panic!("weight hook boom");
            }
            v.capacity()
        },
    );

    let handle = pool.acquire();
    let outcome = catch_unwind(AssertUnwindSafe(|| drop(handle)));
    assert!(
        outcome.is_err(),
        "weight 钩子 panic 必须原样传播，不是静默吞掉"
    );

    let m = pool.metrics();
    assert_eq!(
        m.core.borrowed, 0,
        "borrowed 已回卷（release 在传播前完成）"
    );
    assert_eq!(m.core.idle, 0, "对象未入池——无字节认领发生");
    assert_eq!(m.idle_bytes, 0, "idle 字节读数零");
    assert_eq!(budget.available(), 4096, "字节账零泄漏：从未 try_take");
    assert_eq!(m.core.dropped_overflow, 0, "不是容量因丢弃");
    assert_eq!(
        m.panic_dropped, 0,
        "非 unwind 归还路径，不进 panic_dropped 账"
    );

    // 池继续可用：第二次归还钩子正常 → 留存认领 256B；池析构回卷。
    drop(pool.acquire());
    assert_eq!(budget.held(), 256, "正常归还按现值认领");
    assert_eq!(budget.available(), 4096 - 256);
    drop(pool);
    assert_eq!(budget.available(), 4096, "池析构回卷 idle 字节额度");
}

/// 插入路径 weight 钩子 panic：payload 原样传播、字节从未认领（`push_inserted`
/// 的计量在片锁外、`try_take` 之前）、账面零变更、池的借出路径不受影响。
#[test]
fn weight_hook_panic_on_insert_propagates_without_claiming_bytes() {
    let budget = Arc::new(ByteBudget::new(4096));
    let pool = ObjectPool::with_shared_byte_quota(
        8,
        4,
        || Vec::<u8>::with_capacity(256),
        Arc::clone(&budget),
        |_v: &Vec<u8>| panic!("weight hook boom on insert"),
    );

    let obj = Vec::<u8>::with_capacity(256);
    let outcome = catch_unwind(AssertUnwindSafe(|| pool.insert(obj)));
    assert!(outcome.is_err(), "插入路径钩子 panic 原样传播");
    assert_eq!(budget.available(), 4096, "字节从未认领");
    assert_eq!(pool.metrics().core.idle, 0, "片锁未取、账面零变更");
    assert_eq!(pool.metrics().core.dropped_overflow, 0);

    // 借出路径不受影响（构造路径不调 weight 钩子）；归还路径钩子恒 panic
    // ⇒ 句柄析构的 panic 由 catch_unwind 收口（Drop 期 panic 不外逃）。
    let handle = pool.acquire();
    assert_eq!(pool.metrics().core.borrowed, 1);
    let outcome = catch_unwind(AssertUnwindSafe(|| drop(handle)));
    assert!(outcome.is_err(), "归还路径钩子 panic 原样传播");
    assert_eq!(pool.metrics().core.borrowed, 0, "借出账目已回卷");
    assert_eq!(budget.available(), 4096, "归还未入池、无字节认领");
}

// ── ①池析构释账：idle 字节额度随池回卷（含共享预算、另一池存活）────────────

#[test]
fn pool_drop_releases_idle_byte_claims_shared_budget() {
    let budget = Arc::new(ByteBudget::new(4096));
    let a = ObjectPool::with_shared_byte_quota(
        8,
        4,
        || Vec::<u8>::with_capacity(256),
        Arc::clone(&budget),
        |v: &Vec<u8>| v.capacity(),
    );
    let b = ObjectPool::with_shared_byte_quota(
        8,
        4,
        || Vec::<u8>::with_capacity(512),
        Arc::clone(&budget),
        |v: &Vec<u8>| v.capacity(),
    );
    drop(a.acquire()); // A idle 1 件（256B）
    drop(b.acquire()); // B idle 1 件（512B）
    assert_eq!(budget.held(), 256 + 512);
    drop(a);
    assert_eq!(budget.held(), 512, "A 析构回卷自身 idle 认领，B 不受影响");
    assert_eq!(b.metrics().idle_bytes, 512);
    drop(b);
    assert_eq!(budget.available(), 4096, "全池析构后预算全额归还");
}

// ── ③SizeClassPool：全局字节轴（opt-in / opt-out 零成本面 / 档间共享语义）──

/// 全档共享字节预算：字节轴跨档共享（冷档额度可供热档），对象轴逐档隔离；
/// 字节轴满 ⇒ 容量因丢弃，释放后额度可再认领（无 permit 泄漏）。
#[test]
fn size_class_global_byte_budget_saturates_across_classes_and_releases() {
    let pool = SizeClassPool::with_byte_budget(
        [64usize, 1024],
        4,
        4,
        2048,
        |b: &Vec<u8>| b.capacity(),
        Vec::<u8>::with_capacity,
    );

    let a = pool.acquire(1024);
    let b = pool.acquire(1024);
    drop(a);
    drop(b);
    let m = pool.metrics();
    assert_eq!(m.byte_budget, 2048);
    assert_eq!(m.idle_bytes, 2048, "两档 1KiB 件留存认领恰好打满全局预算");

    // 64B 档归还：对象轴（per_class_max=4 / idle_cap=4）有余量，但全局字节轴
    // 已满 ⇒ 容量因丢弃——「某档满而他档闲」时对象不跨档、字节额度跨档。
    let c = pool.acquire(64);
    drop(c);
    let m = pool.metrics();
    assert_eq!(
        m.classes[0].pool.core.dropped_overflow, 1,
        "字节轴满 ⇒ 留存被拒"
    );
    assert_eq!(m.idle_bytes, 2048, "预算无泄漏");

    // 借走一件 1KiB（借出即回卷 1024B）→ 64B 额度可用于留存（跨档共享）。
    let reclaimed = pool.acquire(1024);
    assert_eq!(pool.metrics().idle_bytes, 1024);
    let small = pool.acquire(64);
    drop(small);
    assert_eq!(
        pool.metrics().idle_bytes,
        1024 + 64,
        "冷档未用额度被热档认领"
    );
    drop(reclaimed); // 1KiB 归还：1024 + 1088 = 2112 > 2048 ⇒ 容量因丢弃
    let m = pool.metrics();
    assert_eq!(
        m.classes[1].pool.core.dropped_overflow, 1,
        "超预算归还按容量因丢弃"
    );
    assert_eq!(m.idle_bytes, 1024 + 64, "拒绝路径无认领（无 permit 泄漏）");
    drop(pool);
}

/// opt-out 面（`new`）：字节轴全程零认领——`idle_bytes` / `byte_budget` 恒 0，
/// 借还路径不触碰任何字节账（零额外成本的证明面之一，配对数字在基准）。
#[test]
fn size_class_without_byte_budget_has_zero_byte_axis() {
    let pool = SizeClassPool::new([64usize, 1024], 2, 2, Vec::<u8>::with_capacity);
    let m = pool.metrics();
    assert_eq!(m.byte_budget, 0);
    assert_eq!(m.idle_bytes, 0);
    drop(pool.acquire(64));
    drop(pool.acquire(1024));
    let m = pool.metrics();
    assert_eq!(m.byte_budget, 0);
    assert_eq!(m.idle_bytes, 0, "opt-out 构造不产生任何字节账活动");
}

/// 对象轴逐档隔离：64B 档宇宙满走档内降级，4096 档完全空闲也不借出对象轴
/// （跨档移对象破坏「池化对象等重」红线）——行为显式化（issue#248 C）。
#[test]
fn size_class_object_axis_isolated_when_class_full_other_idle() {
    let pool = SizeClassPool::new([64usize, 4096], 2, 2, Vec::<u8>::with_capacity);
    let a = pool.acquire(64);
    let b = pool.acquire(64);
    let c = pool.acquire(64); // 64B 档宇宙满（per_class_max=2）→ 档内降级
    let m = pool.metrics();
    assert!(m.classes[0].pool.degraded >= 1, "档内宇宙满 ⇒ 档内降级直构");
    assert_eq!(m.classes[1].pool.core.idle, 0, "他档空闲也不共享对象轴");
    assert_eq!(m.over_max_degraded, 0, "不是档外降级——分账不混");
    drop((a, b, c));
}

// ── ④MemoryPool：in-flight 轴显式化 + resize × 在途工厂竞态 ─────────────────

#[test]
fn memory_pool_in_flight_tracks_factory_reservation() {
    let (enter_tx, enter_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    // Receiver 非 Sync ⇒ 包一层 Mutex 使工厂闭包 Sync（&MemoryPool 才能进 scoped spawn）。
    let gate_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let gate_rx2 = Arc::clone(&gate_rx);
    let pool: MemoryPool<Vec<u8>, _> = MemoryPool::new(4, 2, move || {
        enter_tx.send(()).expect("factory signal");
        gate_rx2
            .lock()
            .expect("factory gate")
            .recv()
            .expect("factory gate");
        Vec::new()
    });

    thread::scope(|s| {
        let jh = s.spawn(|| pool.acquire(Duration::from_secs(5)));
        enter_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("factory entered");
        // 工厂已起跑 ⇒ 席位已先占（预留先于工厂，issue#100）⇒ in_flight 恒 1。
        let m = pool.metrics();
        assert_eq!(m.in_flight, 1, "工厂在途窗口 in-flight 预留显式可观测");
        assert_eq!(m.core.borrowed, 0, "已交付借出读数不含预留");

        release_tx.send(()).expect("release gate");
        let guard = jh.join().expect("acquire thread").expect("delivered");
        let m = pool.metrics();
        assert_eq!(m.in_flight, 0, "交付后预留清零（无 permit 泄漏）");
        assert_eq!(m.core.borrowed, 1);
        drop(guard);
        assert_eq!(pool.metrics().in_flight, 0);
    });
}

/// resize 与在途工厂竞态（issue#248 D）：缩容不撤销已取得的席位——在途预留
/// 允许跑完并交付；归还按新边界裁决，终态收敛到新 `max`，无泄漏无死锁。
#[test]
fn memory_pool_resize_racing_in_flight_factory_seat_survives_and_converges() {
    let (enter_tx, enter_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let gate_rx = Arc::new(std::sync::Mutex::new(release_rx));
    let gate_rx2 = Arc::clone(&gate_rx);
    let calls2 = Arc::new(AtomicUsize::new(0));
    let pool: MemoryPool<Vec<u8>, _> = MemoryPool::new(4, 2, move || {
        // 闸只挂第三次创建（在途预留）；前两次创建直通。
        if calls2.fetch_add(1, Ordering::Relaxed) == 2 {
            enter_tx.send(()).expect("factory signal");
            gate_rx2
                .lock()
                .expect("factory gate")
                .recv()
                .expect("factory gate");
        }
        Vec::new()
    });

    let first = pool.acquire(Duration::from_secs(5)).expect("seat 1");
    let second = pool.acquire(Duration::from_secs(5)).expect("seat 2");

    thread::scope(|s| {
        let jh = s.spawn(|| pool.acquire(Duration::from_secs(5)));
        enter_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("factory entered");
        assert_eq!(pool.metrics().in_flight, 1);

        // 缩容到 max=2：不撤销在途席位（合法中间态：created 短时 > 新 max）。
        pool.resize(MemoryTuning {
            max: 2,
            idle_cap: 2,
        })
        .expect("legal shrink");
        let m = pool.metrics();
        assert_eq!(m.core.max, 2, "新边界即时生效");
        assert_eq!(m.in_flight, 1, "缩容不夺在途预留");
        assert_eq!(m.core.borrowed, 2, "缩容不夺借出");

        release_tx.send(()).expect("release gate");
        let third = jh
            .join()
            .expect("acquire thread")
            .expect("在途预留跑完并交付");
        assert_eq!(
            pool.metrics().core.borrowed,
            3,
            "合法中间态：borrowed 短时 > 新 max"
        );

        // 归还按新边界裁决：前两件留存（idle_cap=2），第三件丢弃 + 配额回吐。
        drop(first);
        drop(second);
        drop(third);
        let m = pool.metrics();
        assert_eq!(m.core.borrowed, 0);
        assert_eq!(m.core.idle, 2, "终态收敛到新 idle_cap");
        // 席位恒等式（created = idle + borrowed + in_flight）：席位随件回吐、无配额泄漏
        // ——经公开读数（in_flight）核算，单 feature 组合（无 testing）同样可断言。
        assert_eq!(m.core.idle + m.core.borrowed + m.in_flight, 2, "席位账守恒");
        assert_eq!(m.in_flight, 0);
    });
}

// ── ②per-shard 配额可观测 + last-hit 提示路径正确性面 ───────────────────────

/// `shard_quotas` 诊断面：片数、逐片份额与真值、与聚合 metrics 对账一致；
/// 并发 churn 后逐片 `idle ≤ share`、总和 ≤ idle_cap、`borrowed` 归零。
#[test]
fn shard_quotas_observable_and_bounded_under_churn() {
    let pool = Arc::new(ObjectPool::new(16, 8, || Vec::<u8>::with_capacity(64)));
    thread::scope(|s| {
        for _ in 0..4 {
            let pool = Arc::clone(&pool);
            s.spawn(move || {
                for _ in 0..10_000 {
                    let a = pool.acquire();
                    let b = pool.acquire();
                    drop(a);
                    drop(b);
                }
            });
        }
    });
    let quotas = pool.shard_quotas();
    assert_eq!(quotas.len(), 8, "idle_cap=8 ⇒ 8 片（构造期自适应）");
    let idle_cap = 8usize;
    let max = 16usize;
    let mut total_idle = 0;
    let mut total_alive = 0;
    let mut total_borrowed = 0;
    for (idx, q) in quotas.iter().enumerate() {
        let share = |total: usize| total / 8 + usize::from(idx < total % 8);
        assert!(q.idle <= q.idle_cap_share, "片留存不超自身份额");
        assert!(q.alive <= q.max_share, "片宇宙不超自身份额");
        assert_eq!(q.idle_cap_share, share(idle_cap));
        assert_eq!(q.max_share, share(max));
        assert_eq!(
            q.alive,
            q.idle + q.borrowed,
            "宇宙 = idle + 借出（片内恒等式）"
        );
        total_idle += q.idle;
        total_alive += q.alive;
        total_borrowed += q.borrowed;
    }
    assert!(total_idle <= idle_cap, "Σ idle ≤ idle_cap（硬上界）");
    assert!(total_alive <= max, "Σ alive ≤ max");
    assert_eq!(total_borrowed, 0, "全部归还后无在途借出");
    let m = pool.metrics();
    assert_eq!(m.core.idle, total_idle, "聚合读数 == 逐片求和（对账一致）");
    assert_eq!(m.core.borrowed, total_borrowed);
    assert_eq!(
        total_alive, total_idle,
        "无降级漏账（degraded=0 时 alive==idle）"
    );
}

/// last-hit 提示路径的正确性面：跨片认领 + 留存迁移后的再借还，全部复用、
/// 零新建、零降级（提示是性能语义，正确性由既有全片环扫保证——本测试钉住
/// 提示不改变「扫得到」的性质）。
#[test]
fn hint_scan_start_reuses_retained_objects_without_construction() {
    let pool = ObjectPool::new(8, 2, || Vec::<u8>::with_capacity(16));
    // idle_cap=2 ⇒ 2 片：片 idle 份额 1、宇宙份额 4。借 6 件 → shard0 认领 4、
    // shard1 认领 2（跨片认领——D-248-1 lead 在 growth 面不成立的端到端证据）。
    let handles: Vec<_> = (0..6).map(|_| pool.acquire()).collect();
    let m = pool.metrics();
    assert_eq!(m.degraded, 0, "宇宙未满不得降级");
    let quotas = pool.shard_quotas();
    let alive: Vec<usize> = quotas.iter().map(|q| q.alive).collect();
    assert_eq!(
        alive,
        vec![4, 2],
        "宇宙按片份额认领：home 片先满（4）再外溢（2）"
    );
    assert_eq!(alive.iter().sum::<usize>(), 6);

    drop(handles);
    let m = pool.metrics();
    assert_eq!(m.core.idle, 2, "留存 = idle_cap（跨片迁移用满两片份额）");
    assert_eq!(m.core.dropped_overflow, 4, "cap 外按容量因丢弃");
    let quotas = pool.shard_quotas();
    let idle: Vec<usize> = quotas.iter().map(|q| q.idle).collect();
    assert_eq!(idle, vec![1, 1], "留存迁移铺满两片（份额 1+1）");

    // 再借 2 件：从提示片起扫全部复用，零新建、复用计数 +2。
    let before_constructed = pool.metrics().constructed;
    let before_reused = pool.metrics().reused;
    let again: Vec<_> = (0..2).map(|_| pool.acquire()).collect();
    let m = pool.metrics();
    assert_eq!(m.constructed, before_constructed, "零新建");
    assert_eq!(m.reused, before_reused + 2, "全部命中留存件");
    assert_eq!(m.degraded, 0);
    drop(again);
}

// ── 稳态零分配锚（提示路径与字节轴不分配）────────────────────────────────────

#[test]
fn object_pool_steady_state_round_trip_is_zero_alloc() {
    let pool = ObjectPool::new(4, 2, || Vec::<u8>::with_capacity(64));
    drop(pool.acquire()); // 预热（构造分配在窗外）

    let before = own_live();
    let mut sink = 0usize;
    for _ in 0..1_000 {
        let buf = pool.acquire();
        sink |= buf.len();
        drop(buf);
    }
    assert_eq!(
        own_live() - before,
        0,
        "无预算稳态借还零分配（TLS 提示路径零分配）"
    );

    let budget = Arc::new(ByteBudget::new(4096));
    let quota_pool = ObjectPool::with_shared_byte_quota(
        4,
        2,
        || Vec::<u8>::with_capacity(64),
        Arc::clone(&budget),
        |v: &Vec<u8>| v.capacity(),
    );
    drop(quota_pool.acquire()); // 预热 + 留存认领
    let before = own_live();
    for _ in 0..1_000 {
        let buf = quota_pool.acquire();
        sink |= buf.len();
        drop(buf);
    }
    assert_eq!(
        own_live() - before,
        0,
        "字节轴稳态借还零分配（try_take/give_back 零分配）"
    );
    std::hint::black_box(sink);

    // 仪器自检（鉴别力守卫）：同线程窗内一次分配必须被计数到。
    let before = own_live();
    let probe = vec![0u8; 128];
    assert_eq!(own_live() - before, 1, "分配器未挂/门未开 = 仪器失效");
    drop(probe);
}
