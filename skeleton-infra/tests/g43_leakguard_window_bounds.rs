#![cfg(feature = "memgov")]
//! G43 LeakGuard 全进程快照边界钉测（#319：G43-D1/D3）。
//!
//! 覆盖分工（与 `tests/memgov.rs` 不重复）：那边有 Weak 形态（#259）、realloc
//! grow/shrink、零分配锚、探测面抗并发净额波动；本文件钉**窗口边界**：
//! 其一，enabled 两态纪律（挂载 CountingAllocator 的二进制内 `is_enabled()==true`
//! 加干净窗 `Ok`）；其二，窗内他线程分配**计入** delta（误报形态、无归因）；
//! 其三，窗内他线程释放**抵消**真泄漏（漏报形态——静止窗口要求的根据）。
//!
//! 确定性纪律：
//! - 外线程的分配/释放由 go/free/shutdown 三门零分配协议压进窗内（先于 arm
//!   的分配会被基线吞掉，钉不到边界）；
//! - 门创建后先**预热**（`warm`）再进窗：std `Mutex`/`Condvar` 在 Darwin
//!   （pthread 后端）把 pal 状态装在 `OnceBox`、首次 lock/notify/wait 才
//!   Box 分配（每枚 ~56B）；futex/SRWLock 后端（linux/windows）const-init
//!   零惰性分配。逐门 lock+notify 各一次把惰性 Box 折旧进基线——否则
//!   macOS 上门首用的分配落在窗内打爆精确计数断言（实证 +4 allocs/+224B）。
//! - 外线程是**常驻 worker**：测量窗内停在 shutdown 门上保持存活——线程自身
//!   退出时的 bookkeeping 释放在 join（窗外）落地，不污染 delta；
//! - 全局计数器与 libtest 并发用文件内串行闸 + settle 静止检测兜底（口径同
//!   `tests/memgov.rs` 模块文档：测试完成打印发生在持闸测试释放串行闸之时，
//!   由下一测试的 settle 吸收）。

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use skeleton_infra::memgov::{CountingAllocator, LeakGuard, LeakReport};

#[global_allocator]
static COUNTING: CountingAllocator = CountingAllocator;

/// 文件内串行闸（全局读数窗口互斥；毒化不影响串行语义，直接复用）。
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// 静止检测：轮询至全局计数器相邻两次读数一致（1ms 间隔）才认基线成立
/// （把基线读取挪出 libtest 主线程打印前序结果的分配窗口）；500 次有界
/// 上限永不挂死，超限放行最后读数、由断言定成败（fail-visible）。
fn settle() {
    let mut prev = (
        CountingAllocator::live_allocs(),
        CountingAllocator::live_bytes(),
    );
    for _ in 0..500 {
        thread::sleep(Duration::from_millis(1));
        let now = (
            CountingAllocator::live_allocs(),
            CountingAllocator::live_bytes(),
        );
        if now == prev {
            return;
        }
        prev = now;
    }
}

type Gate = Arc<(Mutex<bool>, Condvar)>;

fn gate() -> Gate {
    Arc::new((Mutex::new(false), Condvar::new()))
}

fn open(g: &Gate) {
    let mut b = g.0.lock().expect("test gate");
    *b = true;
    g.1.notify_all();
}

fn wait_gate(g: &Gate, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    let mut b = g.0.lock().expect("test gate");
    while !*b {
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        let (nb, _) = g.1.wait_timeout(b, deadline - now).expect("test gate");
        b = nb;
    }
    true
}

/// 预热门：强制物化 pal 状态的 `OnceBox` 惰性分配（机制见模块文档「确定性
/// 纪律」的预热条）——不置位门旗标，只 lock+notify。
fn warm(g: &Gate) {
    let b = g.0.lock().expect("test gate");
    g.1.notify_all();
    drop(b);
}

/// 常驻外线程 A（零分配四门协议）：等 go → 恰一次 64B 分配 → 报 held → 等
/// free → 释放 → 报 freed → 等 shutdown → 退出（退出 bookkeeping 归窗外
/// join）。全门为预分配 `Mutex<bool>+Condvar`，协议全程零分配。
fn spawn_alloc_worker(
    go: Gate,
    held: Gate,
    free: Gate,
    freed: Gate,
    shutdown: Gate,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        assert!(wait_gate(&go, Duration::from_secs(5)), "worker 等放行");
        let v = vec![0u8; 64];
        std::hint::black_box(&v);
        open(&held);
        assert!(wait_gate(&free, Duration::from_secs(5)), "worker 等释放令");
        drop(v);
        open(&freed);
        assert!(
            wait_gate(&shutdown, Duration::from_secs(5)),
            "worker 等收工"
        );
    })
}

/// 常驻外线程 B（两相协议，供「抵消」场景）：go0 → 64B 分配（**arm 前**持
/// 有 ⇒ 计入基线）→ 报 held0 → go1（arm 后）→ 释放该块（−64B **在窗内**，
/// 抵消主线程真泄漏）→ 报 freed1 → 等 shutdown → 退出。测量窗内 worker
/// 存活停在 shutdown 门，退出噪声归窗外 join。
fn spawn_hold_worker(
    go0: Gate,
    held0: Gate,
    go1: Gate,
    freed1: Gate,
    shutdown: Gate,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        assert!(wait_gate(&go0, Duration::from_secs(5)), "worker 等首次放行");
        let hold = vec![0u8; 64];
        std::hint::black_box(&hold);
        open(&held0);
        assert!(wait_gate(&go1, Duration::from_secs(5)), "worker 等二次放行");
        drop(hold);
        open(&freed1);
        assert!(
            wait_gate(&shutdown, Duration::from_secs(5)),
            "worker 等收工"
        );
    })
}

/// G43-D3：enabled 两态纪律——挂载 CountingAllocator 的二进制内 arm 必在岗
/// （`is_enabled()==true`），干净窗 `check()==Ok`；「严格断言先查 is_enabled」
/// 的规范用法即本测试开头两行的形状。降级态（未挂载 → `enabled=false` 全
/// no-op）由 lib 白盒测 `leak_guard_degrades_to_noop_without_counting_allocator`
/// 钉死（裸测试二进制不挂分配器，两态各归其位）。
#[test]
fn enabled_observer_two_state_discipline() {
    let _serial = serial();
    settle();
    let g = LeakGuard::arm();
    assert!(
        g.is_enabled(),
        "挂载 CountingAllocator 的二进制内 arm 必须在岗（诚实降级只属于未挂载面）"
    );
    // 干净窗：arm 后到 check 前本测试不持有任何堆分配（闸门/计数器全零分配）。
    assert!(g.check().is_ok());
}

/// G43-D1（误报形态）：armed 窗口内**他线程**的一次分配计入 delta——
/// 判据是全进程净额、无线程归因 ⇒ 并发噪声直接构成误报。他线程释放后
/// 窗口精确回基线（`Ok`）——净额面「即用即还」抵消。
#[test]
fn foreign_thread_alloc_inside_window_counts_as_delta_false_positive() {
    let _serial = serial();
    let (go, held, free, freed, shutdown) = (gate(), gate(), gate(), gate(), gate());
    for g in [&go, &held, &free, &freed, &shutdown] {
        warm(g);
    }
    let worker = spawn_alloc_worker(
        Arc::clone(&go),
        Arc::clone(&held),
        Arc::clone(&free),
        Arc::clone(&freed),
        Arc::clone(&shutdown),
    );
    settle();
    let g = LeakGuard::arm();
    // 窗内：外线程恰一次 64B 分配（worker 常驻存活，退出面在窗外）。
    open(&go);
    assert!(wait_gate(&held, Duration::from_secs(5)), "外线程分配应完成");
    let report = g
        .check()
        .expect_err("窗内他线程分配必须计入 delta（误报形态，G43-D1）");
    assert_eq!(
        report.allocs_delta, 1,
        "无线程归因：外线程的一次分配计入窗口净额"
    );
    assert_eq!(report.bytes_delta, 64);
    // 外线程释放后精确回基线（worker 仍存活停在 shutdown 门，无退出噪声）。
    open(&free);
    assert!(wait_gate(&freed, Duration::from_secs(5)));
    let outcome: Result<(), LeakReport> = g.check();
    assert!(
        matches!(outcome, Ok(())),
        "他线程释放后窗口回基线（净额面即用即还抵消）；delta={outcome:?}"
    );
    // 窗外：guard 先收（此刻净额 0，无兜底 stderr 噪声），再收工 + join
    // （线程退出 bookkeeping 不再进任何测量窗）。
    drop(g);
    open(&shutdown);
    worker.join().expect("外线程不 panic");
}

/// G43-D1（漏报形态）：基线取自「外线程持有一块 64B」的状态（两相协议：
/// 持有在 **arm 前**确立 ⇒ 计入基线；释放令在 **arm 后**发放 ⇒ −64B 落窗）；
/// 窗口内主线程制造**真泄漏**（+64B）——净额精确回零，`check()` 返回 `Ok`：
/// 真泄漏被并发释放**抵消**、静默漏报。这正是「窗口必须静止或外部串行化」
/// 的根据（文档钉面，行为非缺陷——`Ok` 不等于无泄漏）。
#[test]
fn foreign_dealloc_inside_window_can_mask_real_leak() {
    let _serial = serial();
    let (go0, held0, go1, freed1, shutdown) = (gate(), gate(), gate(), gate(), gate());
    for g in [&go0, &held0, &go1, &freed1, &shutdown] {
        warm(g);
    }
    let worker = spawn_hold_worker(
        Arc::clone(&go0),
        Arc::clone(&held0),
        Arc::clone(&go1),
        Arc::clone(&freed1),
        Arc::clone(&shutdown),
    );
    // 相 0（arm 前）：外线程持有 64B 进基线。
    open(&go0);
    assert!(wait_gate(&held0, Duration::from_secs(5)), "外线程应先持有");
    settle();
    let g = LeakGuard::arm(); // 基线含外线程持有的 +64B
    // 窗内：主线程真泄漏 +64B；外线程释放其基线块 −64B。
    let leaked = vec![7u8; 64]; // 真泄漏：+64B
    std::hint::black_box(&leaked);
    open(&go1);
    assert!(wait_gate(&freed1, Duration::from_secs(5)));
    // +64B（泄漏）与 −64B（外线程释放基线块）精确抵消 ⇒ 净额 0 ⇒ Ok——漏报
    // 钉死（worker 常驻存活停在 shutdown 门：此刻无退出噪声）。
    let outcome: Result<(), LeakReport> = g.check();
    assert!(
        matches!(outcome, Ok(())),
        "真泄漏被同窗他线程释放抵消（漏报形态——静止窗口要求的根据，G43-D1）；delta={outcome:?}"
    );
    // 窗外：收工 + join；guard 先收（此刻净额仍 0，无兜底 stderr 噪声），
    // 泄漏块后放（guard 已收，不再观测）。
    drop(g);
    open(&shutdown);
    worker.join().expect("外线程不 panic");
    drop(leaked);
}
