//! G29 panic 覆盖与无 driver 内存契约钉测（#305：G29-D6/D8/D11）。
//!
//! D6 选型 B（保留 tick-only catch + 文档如实分层）：钉两条 Clock panic 路径
//! 的可观察行为——(a) 点火驱动段（every 回调完成后的重臂取样，在 `tick()`
//! 内）panic ⇒ 兜底 catch 计数 + worker 退出，不静默带病续跑；(b) 循环其余
//! 框架步骤（park 醒来后的时钟取样，catch 之外）panic ⇒ 沿线程 unwind、
//! join 原样重抛、不计 panic_count。
//! D8：无 driver 时 cancel 只即时释放 live 额度，captures 留堆至下一次
//! 维护（tick 清扫）或 close。
//! D11：MockClock 的确定性面 = advance + tick，全程不启动 worker。
//!
//! 时间面遵循 G29-D11 配对约束：确定性断言全走 MockClock + tick；worker 面
//! 的真实 park 用 MockClock 的短真实超时（虚拟钟冻结但 park 剩余时长按
//! 注册时样本折算成真实等待，唤醒后的取样路径正是被测对象）。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use skeleton::clock::{Clock, MockClock};
use std_ext::scheduler::Scheduler;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn wait_hits(flag: &AtomicU64, want: u64, timeout: Duration) -> bool {
    let start = Instant::now();
    while flag.load(Ordering::SeqCst) < want {
        if start.elapsed() >= timeout {
            return false;
        }
        thread::sleep(ms(1));
    }
    true
}

fn wait_until(timeout: Duration, mut cond: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while !cond() {
        if start.elapsed() >= timeout {
            return false;
        }
        thread::sleep(ms(1));
    }
    true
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

/// 可注入 panic 的 Clock 包装：armed 后 `now_instant` 带因 panic（G29-D6
/// 注入面）。注册/驱动取样/点火取样共用同一实例 ⇒ arm 的时机决定命中的
/// 是点火段（catch 内）还是框架步骤（catch 外）。
#[derive(Clone)]
struct PanicClock {
    mock: Arc<MockClock>,
    armed: Arc<AtomicBool>,
}

impl PanicClock {
    fn new() -> Self {
        Self {
            mock: Arc::new(MockClock::new()),
            armed: Arc::new(AtomicBool::new(false)),
        }
    }

    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn disarm(&self) {
        self.armed.store(false, Ordering::SeqCst);
    }
}

impl Clock for PanicClock {
    fn now_instant(&self) -> Instant {
        assert!(
            !self.armed.load(Ordering::SeqCst),
            "injected clock panic (G29-D6 probe)"
        );
        self.mock.now_instant()
    }

    fn now_system(&self) -> SystemTime {
        self.mock.now_system()
    }
}

/// captures 析构计数 guard（D8 的「captures 留堆/回收」观察面）。
struct CaptureGuard(Arc<AtomicUsize>);

impl Drop for CaptureGuard {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// G29-D6(a)：点火驱动段 panic（every 回调完成后的重臂取样在 `tick()` 内）
/// ⇒ 兜底 catch 命中：panic_count +1、worker 退出（不重臂、不静默带病续跑）；
/// 确定性内核不受影响（worker 退出 ≠ 关闸，tick 照常点火新任务）。
///
/// 变异判别：若 catch 被摘除/扩大吞并回调路径，panic 沿线程 unwind ⇒
/// panic_count 停 0 且 join 重抛 ⇒ 本条红。
#[test]
fn rearm_clock_panic_is_caught_counted_and_worker_exits() {
    let clock = PanicClock::new();
    let sched = Arc::new(Scheduler::new(Arc::new(clock.clone())));
    let g = gate();
    let entered = Arc::new(AtomicU64::new(0));
    let completed = Arc::new(AtomicU64::new(0));
    let (e2, c2, g2) = (Arc::clone(&entered), Arc::clone(&completed), Arc::clone(&g));
    let handle = sched
        .every(ms(50), move || {
            e2.fetch_add(1, Ordering::SeqCst);
            let mut b = g2.0.lock().expect("test gate");
            while !*b {
                b = g2.1.wait(b).expect("test gate");
            }
            c2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("开放调度器注册必成");
    let worker = sched.spawn_worker();
    // MockClock 不随真实 park 流动（G29-D11 配对约束的活体演示）：worker 首圈
    // park 后显式 advance 到首锚，真实 park 到期醒来的取样才见到 deadline。
    assert!(
        wait_until(Duration::from_secs(5), || sched.worker_passes() >= 1),
        "worker 应进入首圈 park"
    );
    clock.mock.advance(ms(50));
    assert!(
        wait_hits(&entered, 1, Duration::from_secs(5)),
        "advance 后真实 park 到期应首火"
    );

    // 回调挂门期间 arm：完成后的重臂取样（tick 内）即中招。
    clock.arm();
    open(&g);
    assert!(wait_hits(&completed, 1, Duration::from_secs(5)));
    assert!(
        wait_until(Duration::from_secs(5), || sched.panic_count() == 1),
        "点火驱动段兜底 catch 必须计数（回调完成在计数前，需有界等待）"
    );
    assert_eq!(
        entered.load(Ordering::SeqCst),
        1,
        "panic 后不重臂（无补发、无连发，不静默带病续跑）"
    );
    assert!(!sched.is_closed(), "catch 退出 ≠ 关闸");
    // 解除注入：后续 probe 注册仍走时钟取样（主线程不再中招）。
    clock.disarm();
    // 清理走 Drop（per-worker stop，不关闸）——保住「内核照常可用」的观察面。
    drop(worker);
    drop(handle); // 出堆未退役条目：句柄 cancel/Drop 兜底释放额度（文档钉面）
    let probe = Arc::new(AtomicU64::new(0));
    let p2 = Arc::clone(&probe);
    sched
        .after(Duration::ZERO, move || {
            p2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("worker 退出后注册仍 Ok（无 worker 态显性化）")
        .detach();
    assert_eq!(sched.tick(), 1, "确定性内核不受 worker 退出影响");
    assert_eq!(probe.load(Ordering::SeqCst), 1);
    assert_eq!(sched.live_registrations(), 0, "句柄 Drop 兜底释放额度");
    sched.close();
}

/// G29-D6(b)：循环框架步骤的 panic（park 醒来后的时钟取样，catch 之外）⇒
/// 线程 unwind：join 原样重抛（catch_unwind 捕获为 Err），panic_count 不计。
///
/// 变异判别：若实现把整圈框架步骤纳入 catch（选型 A 的语义翻转），
/// panic 被吞 + 计数 ⇒ join 不重抛且 panic_count==1 ⇒ 本条红。
#[test]
fn framework_step_clock_panic_unwinds_worker_join_rethrows_not_counted() {
    let clock = PanicClock::new();
    let sched = Arc::new(Scheduler::new(Arc::new(clock.clone())));
    sched.after(ms(250), || {}).expect("注册必成").detach();
    let worker = sched.spawn_worker();
    // worker 已进首圈（取样完成 ⇒ passes ≥ 1）；此后 arm 不影响主线程。
    assert!(
        wait_until(Duration::from_secs(5), || sched.worker_passes() >= 1),
        "worker 应进入首圈"
    );
    // 虚拟钟推进到任务 deadline 之外（不动真实 park），arm 后 worker 靠
    // 真实 park 超时（~250ms）醒来 → 框架步骤取样 panic（catch 之外）。
    clock.mock.advance(ms(500));
    clock.arm();
    thread::sleep(ms(400));
    let panicked = {
        let (tx, rx) = mpsc::channel::<bool>();
        thread::spawn(move || {
            let ok = catch_unwind(AssertUnwindSafe(|| worker.join())).is_err();
            let _ = tx.send(ok);
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("join 必须终止")
    };
    assert!(
        panicked,
        "框架步骤 panic 必须经 join 原样重抛（catch 之外）"
    );
    assert_eq!(
        sched.panic_count(),
        0,
        "catch 之外的框架 panic 不计入（文档分层，G29-D6）"
    );
    assert!(sched.is_closed(), "join = close + join 自己的线程");
}

/// G29-D8：无 driver 时 cancel 只即时释放 live 额度；captures（回调捕获）
/// 留堆，直到下一次维护（tick 驱动的阈值清扫：32 取消 ≥ FLOOR 16 且比例
/// 过阈）或 close。cancel-many → heap_len 不变 → tick 清扫 → captures 析构；
/// close 路径同样析构全部（含存活 pending）。
#[test]
fn no_driver_cancel_releases_live_but_defers_capture_reclaim() {
    let clock = Arc::new(MockClock::new());
    let sched = Scheduler::new(clock);
    let drops = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::new();
    for _ in 0..32 {
        // guard 随闭包活在 TaskCell 里：堆条目被回收（captures 析构）时计数。
        let guard = CaptureGuard(Arc::clone(&drops));
        handles.push(
            sched
                .after(secs(3600), move || {
                    let _ = &guard;
                })
                .expect("注册必成"),
        );
    }
    for h in &handles {
        assert!(h.cancel(), "全部应取消成功");
    }
    // 释放句柄面（Drop 对已终态 cell 幂等）：否则 Arc<TaskCell> 仍被句柄持有，
    // 堆条目回收不落到 captures 析构。
    drop(handles);
    // 即时面 vs 延迟面（G29-D8 的核心边界）。
    assert_eq!(sched.live_registrations(), 0, "cancel 即时释放 live 额度");
    assert_eq!(
        sched.heap_len(),
        32,
        "无 driver：墓碑留堆（不承诺即时回收）"
    );
    assert_eq!(drops.load(Ordering::SeqCst), 0, "captures 未析构");
    // 维护面（tick 驱动清扫）：锁外析构全部墓碑。
    assert_eq!(sched.tick(), 0, "墓碑不点火");
    assert_eq!(sched.heap_len(), 0, "tick 清扫重建堆");
    assert_eq!(
        drops.load(Ordering::SeqCst),
        32,
        "tick 清扫回收全部 captures"
    );

    // close 面：新注册 4 条（2 取消 2 存活）→ close 清空 + 析构全部 captures。
    let mut hs = Vec::new();
    for _ in 0..4 {
        let guard = CaptureGuard(Arc::clone(&drops));
        hs.push(
            sched
                .after(secs(3600), move || {
                    let _ = &guard;
                })
                .expect("注册必成"),
        );
    }
    assert!(hs[0].cancel());
    assert!(hs[1].cancel());
    assert_eq!(sched.live_registrations(), 2);
    sched.close();
    assert_eq!(sched.heap_len(), 0, "close 清空 pending");
    assert_eq!(
        sched.live_registrations(),
        0,
        "close 退役全部（存活 pending 标 Cancelled）"
    );
    drop(hs); // close 已退役全部；句柄释放后 Arc 归零、captures 析构
    assert_eq!(
        drops.load(Ordering::SeqCst),
        36,
        "close 析构全部 captures（32+4）"
    );
    assert!(sched.is_closed());
}

/// G29-D11：MockClock 的确定性面 = advance + tick，全程不启动 worker
/// （`worker_passes` 恒 0——「虚拟钟 + Condvar worker」禁配约束的测试面表达）。
#[test]
fn mock_clock_kernel_driven_by_tick_without_any_worker() {
    let clock = Arc::new(MockClock::new());
    let sched = Scheduler::new(clock.clone());
    let hits = Arc::new(AtomicU64::new(0));
    let h2 = Arc::clone(&hits);
    sched
        .after(ms(100), move || {
            h2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("注册必成")
        .detach();
    assert_eq!(sched.worker_passes(), 0);
    clock.advance(ms(100));
    assert_eq!(sched.tick(), 1);
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        sched.worker_passes(),
        0,
        "MockClock 面不启动任何 worker（G29-D11 配对约束）"
    );
}
