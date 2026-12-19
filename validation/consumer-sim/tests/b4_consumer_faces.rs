//! #335 B.4（G43–G54 Infra tail）：外部采用方消费面补齐（validation 交付夹具）。
//!
//! 既有覆盖：G46 alloc_site / G48 ObjectPool（src/main.rs）。本文件补七组公开面
//! 的外部可达性 + 最小行为形状：G43 memgov / G44 MemoryPool / G47 ThreadPool /
//! G49 PooledThreadPool / G50 SizeClassPool / G52 compose_mut / G53 ShutdownCoordinator。
//!
//! 归台账不补（夹具 feature 受限，改 Cargo.toml 越界）：
//! - G45 ReturnGate：`testing` feature 未启用，且 doc(hidden) 非公开承诺面
//!   （生产构建无此类型——外部采用方本就不消费）。
//! - G54 ConfigFile：`config-json`/`config-toml` 未启用（verify/ 副本有面，
//!   validation 交付面缺——归 B.4 台账缺口清单）。
//!
//! 纪律：每面只钉「外部 crate 写得出、读得到」+ 一条最小行为形状；
//! 语义判别面归仓库内测试（skeleton-infra/tests/）。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use skeleton::{Effect, EffectBuf, EffectId, EffectWriter, Reducer};
use skeleton_infra::SizeClassPool;
use skeleton_infra::compose::TreeRoot;
use skeleton_infra::compose_mut::{BufferedMut, combine_mut, transactional_reduce};
use skeleton_infra::memgov::{
    BoundedRegistry, CountingAllocator, Eviction, LeakGuard, MemoryPool, PoolAcquireTimeout,
    expect_empty,
};
use skeleton_infra::objpool::ObjectPool;
use skeleton_infra::pool::{ThreadPool, ThreadPoolTuning};
use skeleton_infra::pooled_thread_pool::PooledThreadPool;
use skeleton_infra::shutdown::{OutcomeKind, RegisterError, ShutdownCoordinator};

/// G43 CountingAllocator：进程级观测底座（采用方挂全局分配器 = 正典用法）。
#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator;

// ── G43：memgov 三件（有界注册表 / 泄漏闸 / 空场断言）──────────────────────

#[test]
fn g43_bounded_registry_and_leak_guard_faces() {
    // 上限+策略必填的构造签名（类型强制：无默认无界构造）。
    let mut reg: BoundedRegistry<u32, &'static str> = BoundedRegistry::new(2, Eviction::Reject);
    reg.insert(1, "a").expect("cap 内必收");
    assert_eq!(reg.get(&1), Some(&"a"));
    reg.insert(2, "b").expect("cap 内必收");

    // 满 + Reject ⇒ fail-closed：Err(BoundError) 且原内容不动。
    let rejected = reg.insert(3, "c");
    assert!(rejected.is_err(), "Reject 策略满必拒");
    assert!(reg.get(&3).is_none(), "被拒件不得入表");

    // EvictOldest ⇒ 淘最旧再插。
    let mut ev: BoundedRegistry<u32, u32> = BoundedRegistry::new(2, Eviction::EvictOldest);
    ev.insert(1, 10).expect("首件");
    ev.insert(2, 20).expect("次件");
    ev.insert(3, 30).expect("EvictOldest 满：淘最旧后收纳新件");
    assert_eq!(ev.get(&1), None, "最旧被淘");
    assert_eq!(ev.get(&3), Some(&30));

    // remove + expect_empty（RAII 清场断言，外部 crate 可达）。
    assert_eq!(reg.remove(&1), Some("a"));
    reg.remove(&2);
    expect_empty(&reg);

    // LeakGuard 泄漏面：泄漏必须显形（delta ≥ 持有量；≥ 断言对并发测试进程
    // 内其它测试的分配免疫——精确 delta 判别面归仓库内 memgov.rs）。
    let guard = LeakGuard::arm();
    assert!(
        guard.is_enabled(),
        "挂 CountingAllocator 后观测面在岗（is_enabled 诚实降级闸可达）"
    );
    let leaked = Vec::<u8>::with_capacity(256);
    std::mem::forget(leaked);
    let report = guard.check().expect_err("泄漏必须显形");
    assert!(report.allocs_delta >= 1, "至少一次未释放分配");
    assert!(report.bytes_delta >= 256, "至少 256B 未释放字节");
}

// ── G44：MemoryPool 借还/超时/metrics ──────────────────────────────────────

#[test]
fn g44_memory_pool_borrow_timeout_metrics_faces() {
    let pool = MemoryPool::new(2, 2, Vec::<u8>::new);

    // 借出（逐调用必填超时）→ 用 → RAII 归还。
    let mut guard = pool.acquire(Duration::from_secs(5)).expect("配额在");
    guard.push(7);
    drop(guard);
    assert_eq!(pool.metrics().core.idle, 1, "归还件留存闲槽");
    assert_eq!(pool.metrics().core.borrowed, 0);

    // 满额借两件后：零超时 = 非阻塞 try-acquire（Duration::ZERO 语义），
    // typed PoolAcquireTimeout 显形。
    let h1 = pool.acquire(Duration::from_secs(5)).expect("第二件");
    let h2 = pool.acquire(Duration::from_secs(5)).expect("第三件");
    // 满额 + 零超时 = 非阻塞 try-acquire：typed PoolAcquireTimeout 显形。
    let err: PoolAcquireTimeout = match pool.acquire(Duration::ZERO) {
        Ok(_) => panic!("配额满必拒"),
        Err(err) => err,
    };
    drop((h1, h2));
    let _text = format!("{err}"); // PoolAcquireTimeout: Display（错误面）
}

// ── G47：ThreadPool 生命周期面 ─────────────────────────────────────────────

#[test]
fn g47_thread_pool_lifecycle_face() {
    let pool = ThreadPool::new(ThreadPoolTuning::new(1, 2, 8));
    let n = Arc::new(AtomicUsize::new(0));
    for _ in 0..4 {
        let n = Arc::clone(&n);
        pool.execute(move || {
            n.fetch_add(1, Ordering::Relaxed);
        })
        .expect("队列容量内必收");
    }
    pool.shutdown();
    // 有界 join（join 是阻塞 API；外部采用方同款写法——先等 worker 归零）。
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while pool.metrics().workers > 0 {
        assert!(
            std::time::Instant::now() < deadline,
            "worker 未在期限内退净"
        );
        std::thread::yield_now();
    }
    pool.join();
    assert_eq!(n.load(Ordering::Relaxed), 4);
    assert_eq!(pool.metrics().completed, 4);

    // 停机后提交 = typed 拒绝（execute_after_shutdown 契约的外部可达性）。
    assert!(pool.execute(|| {}).is_err(), "停机后 execute 必拒");
}

// ── G49：PooledThreadPool 组合件面 ─────────────────────────────────────────

#[test]
fn g49_pooled_thread_pool_borrow_return_face() {
    let buffers = Arc::new(ObjectPool::new(2, 2, Vec::<u8>::new));
    let ptp = PooledThreadPool::new(buffers, ThreadPool::new(ThreadPoolTuning::new(1, 1, 8)));

    // 任务闭包内借出缓冲 → 跑 → RAII 归还（组合件的核心时序）。
    ptp.submit(|buf: &mut Vec<u8>| buf.push(9))
        .expect("队列未满");
    let (tx, rx) = std::sync::mpsc::channel();
    ptp.submit(move |_: &mut Vec<u8>| tx.send(()).expect("sentinel"))
        .expect("队列未满");
    rx.recv_timeout(Duration::from_secs(5))
        .expect("任务必须在期限内执行");

    ptp.threads().shutdown();
    ptp.threads().join();
    let m = ptp.buffer_pool().metrics();
    assert_eq!(m.core.borrowed, 0, "任务结束缓冲必已归还（零在借）");
}

// ── G50：SizeClassPool 选档面 ──────────────────────────────────────────────

#[test]
fn g50_size_class_pool_class_selection_face() {
    let pool: SizeClassPool<Vec<u8>> =
        SizeClassPool::new([64usize, 1024, 8192], 2, 2, Vec::with_capacity);

    // 向上取整选档：65B 请求 ⇒ 1024 档；档外（>8192）降级直构。
    let mid = pool.acquire(65);
    assert_eq!(mid.class_index(), Some(1), "65 ⇒ 1024 档");
    assert_eq!(mid.class_bytes(), 1024);
    assert!(mid.capacity() >= 65);
    drop(mid);

    let over = pool.acquire(9_000);
    assert!(over.is_over_max_degraded(), "超最大档 = 降级直构");
    assert_eq!(over.class_bytes(), 9_000, "档外按请求字节");
}

// ── G52：compose_mut 事务面（BufferedMut 桥接 + 直调 transactional_reduce）──

/// 旧 Reducer 形叶片（桥接进 mut 世界）。
struct AddTen;

impl Reducer for AddTen {
    type State = u32;
    type Action = u32;
    type Op = u64;

    fn initial(&self) -> u32 {
        0
    }

    fn reduce(&self, s: &u32, a: u32, out: &mut EffectWriter<u32, u64>) -> u32 {
        out.push(Effect::Run {
            id: EffectId::new(1),
            op: a as u64,
        });
        s + a
    }
}

#[test]
fn g52_transactional_reduce_bridge_face() {
    // combine_mut + TreeRoot 包 BufferedMut（compose_mut.rs 同形，外部 crate 写得出）。
    let frag = combine_mut(
        |s: &mut u32| s,
        std::convert::identity,
        |a: &u32| Some(*a),
        TreeRoot::new(BufferedMut::new(AddTen)),
        std::iter::once,
    );

    // 命中拍：状态推进 + 效果入缓冲；提交点 = 整体返回。
    let mut out: EffectBuf<u32, u64> = EffectBuf::new();
    let next = transactional_reduce(&frag, &7u32, 10, &mut out);
    assert_eq!(next, 17);
    assert_eq!(out.len(), 1, "命中拍恰 1 条效果");

    // miss 拍（本件无路由分歧：用类型面钉可达性即可——miss 判别归仓库内测试）。
    let _ = transactional_reduce(&frag, &next, 0, &mut EffectBuf::new());
}

// ── G53：ShutdownCoordinator 编场面 ────────────────────────────────────────

#[test]
fn g53_shutdown_coordinator_orchestration_face() {
    let c = ShutdownCoordinator::new();
    let order = Arc::new(std::sync::Mutex::new(Vec::new()));
    let l = Arc::clone(&order);
    c.register("first", move || l.lock().expect("锁").push("first"))
        .expect("注册可用");
    let l = Arc::clone(&order);
    c.register("second", move || l.lock().expect("锁").push("second"))
        .expect("注册可用");

    // 重名 = typed Duplicate。
    let dup = c.register("first", || {});
    assert!(
        matches!(&dup, Err(RegisterError::Duplicate { .. })),
        "重名注册必须显式拒绝"
    );

    // 注册序串行编排 + 三态报告（Stopped）+ is_clean。
    let report = c.shutdown();
    assert_eq!(
        *order.lock().expect("锁"),
        vec!["first", "second"],
        "停机序 = 注册序"
    );
    assert_eq!(report.per_component.len(), 2);
    assert!(
        report
            .per_component
            .iter()
            .all(|o| matches!(o.kind, OutcomeKind::Stopped))
    );
    assert!(report.is_clean());
}
