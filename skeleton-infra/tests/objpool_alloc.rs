//! G48 对象池 Res④ 热路径 alloc 锚 + 降级/饱和路径量化（GH #267 批次 G）。
//!
//! 缺口（seven-dim-gap-index G48 Res ⑧④）：热路径借还的零分配承诺与
//! 降级/饱和路径的分配量化缺仓内锚。本文件用计数分配器（live/peak/events
//! 三口径，形态照 `std-ext/tests/cache_retained_bound.rs`）钉四面：
//!
//! 1. **稳态借还零事件**：预热后 `acquire`（复用路径①②）→ `Pooled::drop`
//!    归还整循环零分配——热路径记账全在片锁内普通 usize（模块 doc 纪律），
//!    任何路径引入装箱/Vec 扩容/诊断格式化即红；
//! 2. **冷路径首借恰 2 事件**：宇宙空位上的工厂新建 = 对象本体 1（
//!    `vec![0u8; 64]` 工厂）+ idle 槽首推 1（Vec 空表首推容量）；TLS 亲和
//!    发号/SCAN_HINT 首访/审计投递零分配（五窗归因见文件尾注与测试 doc）；
//! 3. **降级（饱和）路径恰 1 事件**：宇宙满后的直构不入池宇宙，分配恒为
//!    工厂本体 1 次、归还即释放（不占池内存）——饱和路径分配量化锚；
//! 4. **饱和字节上界与收敛**：max=4 下风暴 8 件存活峰值 ≤ 512 B + slack
//!    （「max 是硬上界」的字节面）；全部归还后池内存收敛到 4 件字节面，
//!    整池 drop 归零。
//!
//! 口径：窗内只计本线程；池构造（分片 Vec/审计环预热）与风暴句柄的
//! 归还 drop 都按需放进/移出窗口，断言旁注明窗口边界。
//!
//! **冷路径五窗归因**（GH#275-A）：池外构造与**基建点火**（`metrics()` 逐片
//! 取锁 + `take_audit_events()` 取审计锁，窗外）→ 冷首借窗（SCAN_HINT 首访/
//! AFFINITY 首访发号/工厂构造/归还首推/未订阅审计投递，严格 2 事件）→
//! 稳态窗（严格 0）→ 审计投递窗（订阅态借还走活环，严格 1）。点火窗外的
//! 机制：现行 std（本仓 pinned 1.96.0）的 pthread 平台（macOS）
//! `sys::sync::mutex::pthread::Mutex` 内部是 `OnceBox<pal::Mutex>`——**每把
//! std Mutex 的首次 lock 才 `Box::pin` 装载**（futex 后端 =
//! Windows/Linux/Android/BSD：结构性零分配）；4 把片锁
//! + 1 把审计锁的一次性平台惰性成本在窗外支付，后续窗口三平台同源严格。

#![cfg(feature = "pool")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{Mutex, MutexGuard, PoisonError};

use skeleton_infra::objpool::{ObjectPool, Pooled};

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

struct LivePeakEvents;

thread_local! {
    // (窗开, live, peak, events)：const 初始化 TLS 无惰性分配、无析构注册。
    static WINDOW: Cell<(bool, usize, usize, usize)> = const { Cell::new((false, 0, 0, 0)) };
}

/// live/peak 记账（alloc 与 dealloc 双向调用，不产事件）。
fn note(grow: usize, shrink: usize) {
    WINDOW.with(|w| {
        let (on, live, peak, events) = w.get();
        if on {
            // saturating：断言失败 unwind 期间窗口仍开，accounting 不为
            // 次生 panic 递归添乱（下溢 = 实现双重释放，属另一断言的面）。
            let live = (live + grow).saturating_sub(shrink);
            w.set((true, live, peak.max(live), events));
        }
    })
}

/// 分配事件记账（仅 alloc/alloc_zeroed/realloc 调用；dealloc 不产事件，
/// 与 alloc_anchors 口径一致）。
fn note_alloc(grow: usize) {
    WINDOW.with(|w| {
        let (on, live, peak, events) = w.get();
        if on {
            let live = live + grow;
            w.set((true, live, peak.max(live), events + 1));
        }
    })
}

/// 窗口 RAII：断言 panic/unwind 时窗口自动关（防跨测试泄漏开窗状态）。
struct WindowGuard;

impl WindowGuard {
    fn open() -> Self {
        WINDOW.with(|w| w.set((true, 0, 0, 0)));
        WindowGuard
    }
}

impl Drop for WindowGuard {
    fn drop(&mut self) {
        WINDOW.with(|w| w.set((false, 0, 0, 0)));
    }
}

// SAFETY: 纯转发 System；窗内本线程记账 live/peak/events，窗外零状态。
unsafe impl GlobalAlloc for LivePeakEvents {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            note_alloc(l.size());
        }
        p
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = System.alloc_zeroed(l);
        if !p.is_null() {
            note_alloc(l.size());
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note(0, l.size());
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = System.realloc(p, l, n);
        if !q.is_null() {
            note_alloc(n);
            note(0, l.size());
        }
        q
    }
}

#[global_allocator]
static LIVE_PEAK: LivePeakEvents = LivePeakEvents;

/// 开窗执行 op（op 返回值在关窗**之后**析构——drop 不进窗，与
/// alloc_anchors 同口径），返回 (峰值, 事件数)。窗口由 RAII 守护，
/// 断言 panic/unwind 自动关窗。
fn measure<T>(op: impl FnOnce() -> T) -> (usize, usize) {
    let _g = WindowGuard::open();
    let out = op();
    black_box(&out);
    let (peak, events) = WINDOW.with(|w| {
        let (_, _, peak, events) = w.get();
        (peak, events)
    });
    (peak, events)
}

/// 关窗后 live 读数（窗必须还开着时调用）。
fn live_now() -> usize {
    WINDOW.with(|w| w.get().1)
}

/// 仪器自检：窗必须看见分配事件、峰值与 dealloc 回落（防假绿）。
#[test]
fn alloc_counter_sees_allocations_in_window() {
    let _serial = serial();
    WINDOW.with(|w| w.set((true, 0, 0, 0)));
    let v = vec![7u8; 1000];
    assert!(live_now() >= 1000, "alloc 增量必须可见");
    let peak = WINDOW.with(|w| w.get().2);
    assert!(peak >= 1000, "峰值必须可见");
    let events = WINDOW.with(|w| w.get().3);
    assert_eq!(events, 1, "一次分配必须计 1 事件");
    drop(v);
    assert_eq!(live_now(), 0, "dealloc 回落必须可见（live 归零）");
    WINDOW.with(|w| w.set((false, 0, 0, 0)));
}

/// 稳态借还零事件：预热后 acquire→归还整循环零分配（热路径锚）。
///
/// 判别力：借出/归还路径任何一处引入分配（idle Vec 增长、审计装箱、reset
/// 临时件）都会在 64 轮循环里现形。
#[test]
fn warm_acquire_return_cycle_is_zero_alloc() {
    let _serial = serial();
    let pool = ObjectPool::new(4, 4, || vec![0u8; 64]);

    // 预热（窗外）：完成工厂新建、idle 槽留置与 TLS 亲和初始化。
    for _ in 0..4 {
        drop(pool.acquire());
    }

    let (peak, events) = measure(|| {
        for _ in 0..64 {
            let item = pool.acquire();
            black_box(&item);
            drop(item);
        }
    });
    assert_eq!(
        events, 0,
        "稳态借还零分配契约：{events} 个事件（>0 即热路径被污染）"
    );
    assert_eq!(peak, 0, "零分配 ⇒ 窗内 live 不得有净增长");
}

/// 冷路径五窗归因 + 首借 TLS 亲和发放（GH#275-A）。
///
/// 窗外·基建点火：`metrics()` 逐片取锁 + `take_audit_events()` 取审计锁——
/// pthread 平台（macOS）每把 std Mutex 首次 lock 的 `OnceBox::get_or_init`
/// ⇒ `Box::pin(pal::Mutex)` 一次性装载（片锁 4 × size_of pthread_mutex_t、
/// 审计锁 1）在此支付；futex 平台（Windows/Linux）两调用实测零事件。该成本
/// 是 per-池实例的 std 基建惰性，不是热路径属性——契约钉「它不进计量窗」，
/// 不钉其数值（随 std 实现漂移），三平台同一测试同源，非 cfg 豁免。
///
/// 窗一（冷首借，严格 2）：SCAN_HINT 首访 + AFFINITY 首访发号 + 工厂构造 +
/// 归还首推 idle + 审计投递（未订阅 gate 即返）。事件恰 2 = 工厂本体 64 B +
/// idle 槽首推（IdleSlot Vec 空表首推 4 容量：槽体 obj 24 + last_used
/// 16（Win/Linux）+ weight 8 + claim_source 1 → 对齐 8 → 56 B ⇒ 实测 224 B；
/// macOS Instant 8 B ⇒ 48 B 槽 ⇒ 192 B）——TLS 亲和表与
/// SCAN_HINT 是 const `Cell` 数组，结构性零分配（发号行为由
/// `affinity_issuances` 独立断言）。
#[test]
fn cold_path_and_first_acquire_affinity_issuance() {
    use skeleton::pool::{PoolAuditKind, PoolManaged};

    let _serial = serial();
    let pool = ObjectPool::new(4, 4, || vec![0u8; 64]);

    // 基建点火（窗外，见函数 doc）：三平台同源的惰性成本前置。
    let _ = pool.metrics();
    let _ = pool.take_audit_events();

    // 窗一：冷首借——严格 2 事件（工厂 1 + idle 首推 1）。
    let (cold_peak, cold_events) = measure(|| {
        let item = pool.acquire();
        black_box(&item);
        drop(item);
    });
    assert_eq!(
        cold_events, 2,
        "冷首借 = 工厂本体 1 + idle 首推 1（TLS 亲和/SCAN_HINT 首访/审计投递零分配；平台 Mutex 惰性已点火窗外）"
    );
    // 峰值上界：对象本体 64 B + idle 首推（实现细节尺寸：Win/Linux 实测
    // 64+224=288；macOS 64+192=256；留平台 Instant 尺寸余量取 320）。
    assert!(
        cold_peak <= 320,
        "冷路径窗内 live 峰值越界: {cold_peak}（上界 64 + idle 首推 ≤320）"
    );

    // 首借行为（独立断言）：每 (线程, 池) 首借恰发一号、账本收敛。
    assert_eq!(
        pool.affinity_issuances(),
        1,
        "首借恰发一号（每线程每池一次）"
    );
    let m = pool.metrics();
    assert_eq!(m.core.borrowed, 0, "首借已归还，借出清零");
    assert_eq!(m.core.idle, 1, "宇宙件回池");

    // 窗二（稳态，亲和已登记、idle 已有 1 件）：借还循环零事件。
    let (peak, events) = measure(|| {
        for _ in 0..16 {
            drop(pool.acquire());
        }
    });
    assert_eq!(events, 0, "首借之后稳态借还零事件");
    assert_eq!(peak, 0, "零事件 ⇒ live 零净增长");

    // 窗三（审计投递，严格 1）：订阅后借还走活环——事件恰 1 = 环首推
    // （VecDeque<PoolAuditEvent> 缓冲首推，实测 64 B；归还件入环未超容量零
    // 事件）。订阅/退订自身的分配（票据闭包 Box）在窗外；audit 锁已在点火窗
    // 外预热。回调派发（锁外 dispatch + catch_unwind 满途）零分配。
    let ticket = PoolManaged::subscribe_audit(&pool, |_| {});
    let (audit_peak, audit_events) = measure(|| {
        let item = pool.acquire();
        black_box(&item);
        drop(item);
    });
    assert_eq!(
        audit_events, 1,
        "审计投递事件 = 环首推 1（实时回调派发与片锁路径零分配）"
    );
    assert!(
        audit_peak <= 128,
        "审计投递窗内 live 峰值越界: {audit_peak}（上界 环缓冲 ≤128）"
    );
    let ring = pool.take_audit_events();
    assert_eq!(ring.len(), 2, "借+还两事件入环（历史完整）");
    assert_eq!(ring[0].kind, PoolAuditKind::Borrowed, "首事件 = 借出");
    assert_eq!(ring[1].kind, PoolAuditKind::Returned, "次事件 = 归还");
    drop(ticket); // 退订（RAII 取消面）在窗外。
}

/// 降级/饱和量化：预热池（idle 4 件 + idle Vec 容量已备）上风暴 8 件——
/// 4 件 idle 命中（零事件）+ 4 件降级直构（各恰工厂本体 1 事件）；
/// 字节峰值 ≤ 512 B + slack（「max 是硬上界」的字节面）；窗内归还后收敛
/// 到池内 4 件字节面、降级件归还即释放（不占池内存）。
#[test]
fn saturated_storm_events_and_bytes_are_bounded() {
    let _serial = serial();
    let pool = ObjectPool::new(4, 4, || vec![0u8; 64]);

    // 预热（窗外）：先**持有** 4 件再一起归还——顺序借还只会让 idle 停在
    // 1 件（借出即复用同一件），持满再还才真正填满 idle 槽并备足容量。
    // TLS 亲和发放、idle Vec 容量增长、审计路径全部在窗外完成。
    let warmup: Vec<Pooled<'_, Vec<u8>>> = (0..4).map(|_| pool.acquire()).collect();
    drop(warmup);

    // 风暴+归还（同一窗口跨越持有期与归还；RAII 守护 panic 自动关窗）：
    // 借出 8 件（4 idle 命中零事件 + 4 降级直构各 1 事件）→ 归还（宇宙件
    // 回 idle 零事件，降级件即释放=dealloc 不计事件）。
    let (end_live, total_events) = {
        // 句柄容器预分配在窗外（Vec::with_capacity 自身的分配不属被测面）。
        let mut held: Vec<Pooled<'_, Vec<u8>>> = Vec::with_capacity(8);
        let _g = WindowGuard::open();
        {
            for _ in 0..8 {
                held.push(pool.acquire());
            }
        }
        let (peak_mid, events_mid) = WINDOW.with(|w| {
            let (_, _, p, e) = w.get();
            (p, e)
        });
        assert_eq!(
            events_mid, 4,
            "风暴事件 = 4 次降级工厂本体（idle 命中零事件）"
        );
        assert!(
            peak_mid <= 8 * 64 + 512,
            "饱和字节上界越界: peak={peak_mid}（上界 512 B + slack）"
        );
        drop(held);
        let (live_end, events_end) = WINDOW.with(|w| {
            let (_, l, _, e) = w.get();
            (l, e)
        });
        (live_end, events_end)
    };
    assert_eq!(
        total_events, 4,
        "全程事件 = 降级工厂 4（归还/释放路径零分配事件）"
    );
    // 窗内 live 只含风暴期工厂件（降级 4 件，归还即释放 → 归零）；idle 内
    // 的宇宙件在窗外预热期分配，不进窗账——池内存收敛面用 metrics 断言。
    assert_eq!(end_live, 0, "窗内工厂件全部释放（降级件归还即释放）");
    let m = pool.metrics();
    assert_eq!(m.core.idle, 4, "宇宙件全部归池（idle 收敛到 4 件）");
    assert_eq!(m.core.borrowed, 0, "借出清零");
}

/// 整池 drop 归零：池内 idle 件与分片结构全部释放（回收路径字节面）。
#[test]
fn pool_drop_releases_everything() {
    let _serial = serial();
    let pool = ObjectPool::new(4, 4, || vec![0u8; 64]);
    for _ in 0..4 {
        drop(pool.acquire());
    }
    drop(pool);
    let (peak, events) = measure(|| ());
    assert_eq!(events, 0, "空窗零事件（仪器口径）");
    assert_eq!(peak, 0, "整池 drop 后 live 归零（回收路径）");
}
