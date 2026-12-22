//! G29 定时调度器交错矩阵（GH #267 批次 B）：deadline-vs-cancel、worker 模式
//! 切换窗口、墓碑-vs-register 交错。worker 驱动面用 [`SystemClock`] 真实等待
//! 加有界轮询（5s 超时分支）；确定性内核面用 [`MockClock`] 加显式 `tick`
//! （零真实 sleep）。全部经公开 API 会合编排，禁 sleep 猜竞态。
//!
//! 五格：
//! 1. deadline-vs-cancel（worker 面）：cancel 先于 deadline 落地 ⇒ 任务到期
//!    也不点火，worker 存活继续服务（取消唤醒驱动重算锚）；
//! 2. 执行窗内 cancel 周期任务（worker 面）：本次照跑、不再重臂，worker 不死；
//! 3. 句柄 Drop 只停本 worker：调度器不关闸、既有登记不受影响，其余 worker
//!    照常点火（per-worker 停信标 vs scheduler-wide close 的模式切换窗）；
//! 4. 墓碑占堆顶 vs 新注册（worker 面）：更早 deadline 的注册即时唤醒驱动，
//!    墓碑不被当作有效 deadline，任务到期即火；
//! 5. 墓碑-vs-register 交错（确定性内核面）：取消/注册交错后 tick 只点火
//!    活性条目（FIFO 按 seq），墓碑到点弹出不点火、关闸清堆。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use skeleton::clock::{MockClock, SystemClock};
use std_ext::scheduler::Scheduler;

/// 单点有界等待上限（每用例 <5s 纪律）。
const BOUND: Duration = Duration::from_secs(5);

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// 轮询等原子计数到位（1ms 步进，超时判红）。
fn wait_hits(what: &str, flag: &AtomicU64, want: u64) {
    let start = Instant::now();
    while flag.load(Ordering::SeqCst) < want {
        assert!(
            start.elapsed() < BOUND,
            "timeout waiting for {what} (elapsed {:?}, got {} want {want})",
            start.elapsed(),
            flag.load(Ordering::SeqCst)
        );
        std::thread::sleep(ms(1));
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

/// `WorkerHandle::join` 的有界版：join 跑在辅线，超时判红（禁无界等待）。
fn join_bounded(handle: std_ext::scheduler::WorkerHandle, what: &str) {
    let (tx, rx) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        handle.join();
        let _ = tx.send(());
    });
    assert!(
        rx.recv_timeout(BOUND).is_ok(),
        "timeout waiting for {what}: worker join must be bounded"
    );
}

/// 格 1：cancel 先于 deadline 落地 ⇒ 到期不点火；worker 存活继续服务。
#[test]
fn worker_cancel_beats_deadline_task_never_fires() {
    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
    let worker = sched.spawn_worker();

    let fired = Arc::new(AtomicU64::new(0));
    let f2 = Arc::clone(&fired);
    let handle = sched
        .try_after(ms(300), move || {
            f2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("开放调度器注册必成");
    assert!(handle.cancel(), "首次取消必成（PENDING→CANCELLED 赢家）");
    assert!(!handle.cancel(), "cancel 幂等：已取消再取消返 false");

    // 有界等真实 deadline 明确越过（此刻仍未点火 = 取消赢下 deadline）。
    let registered = Instant::now();
    while registered.elapsed() < ms(500) {
        std::thread::sleep(ms(5));
    }
    assert_eq!(
        fired.load(Ordering::SeqCst),
        0,
        "已取消任务到期不得点火（取消唤醒驱动重算锚，anchor 不含墓碑）"
    );

    // worker 存活：零延迟探针任务照常点火。
    let probe = Arc::new(AtomicU64::new(0));
    let p2 = Arc::clone(&probe);
    sched
        .try_after(Duration::ZERO, move || {
            p2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("开放调度器注册必成")
        .detach();
    wait_hits("probe fires on surviving worker", &probe, 1);
    // 回调效果可见 ≠ 退役已落账：fire() 文档化顺序为「先执行回调、后 retire 落账」
    // （执行窗内 cancel 必须赢 retire，G29-D2），两观察面非原子——立即读会落窗
    // （CI 实证 run 50986244403）。退役由 #58「恰好一次」保证必然发生，改有界轮询。
    let retire_deadline = Instant::now() + ms(2000);
    while sched.live_registrations() != 0 {
        assert!(
            Instant::now() < retire_deadline,
            "探针退役应有界完成（fire 先执行后 retire 为文档化顺序）"
        );
        std::thread::sleep(ms(1));
    }

    join_bounded(worker, "cancel-beats-deadline");
    assert!(sched.is_closed());
    assert_eq!(fired.load(Ordering::SeqCst), 0);
}

/// 格 2：周期任务执行窗内 cancel ⇒ 本次照跑、不再重臂，worker 不死继续服务。
#[test]
fn worker_periodic_cancel_mid_execution_stops_rearm() {
    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
    let worker = sched.spawn_worker();

    let g = gate();
    let entered = Arc::new(AtomicU64::new(0));
    let completed = Arc::new(AtomicU64::new(0));
    let (e2, c2) = (Arc::clone(&entered), Arc::clone(&completed));
    let task_gate = Arc::clone(&g); // 任务体与放行侧各持一个 Arc
    let handle = sched
        .try_every(ms(80), move || {
            e2.fetch_add(1, Ordering::SeqCst);
            // 阻塞在门上：cancel 落在执行窗内。
            let mut b = task_gate.0.lock().expect("test gate");
            while !*b {
                b = task_gate.1.wait(b).expect("test gate");
            }
            c2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("开放调度器注册必成");

    wait_hits("periodic task entered firing window", &entered, 1);
    assert!(
        handle.cancel(),
        "执行窗内 cancel：PENDING→CANCELLED 赢家（执行中取消承诺不再重臂）"
    );
    open(&g);
    wait_hits("in-flight periodic run completes", &completed, 1);

    // 有界越过两个周期：不再重臂（不补发、不连发）。
    let released = Instant::now();
    while released.elapsed() < ms(250) {
        std::thread::sleep(ms(5));
    }
    assert_eq!(
        entered.load(Ordering::SeqCst),
        1,
        "执行中取消 ⇒ 周期任务不再重臂"
    );

    // worker 未死：新任务照常点火（模式切换窗的存活锚）。
    let probe = Arc::new(AtomicU64::new(0));
    let p2 = Arc::clone(&probe);
    sched
        .try_after(Duration::ZERO, move || {
            p2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("开放调度器注册必成")
        .detach();
    wait_hits("probe fires after periodic cancel", &probe, 1);

    join_bounded(worker, "periodic-cancel-mid-execution");
    assert_eq!(sched.panic_count(), 0);
}

/// 格 3：句柄 Drop 只停本 worker（per-worker 停信标）——调度器不关闸、
/// 既有登记不受影响，其余 worker 照常点火；join 才关闸清堆。
#[test]
fn handle_drop_stops_only_own_worker_scheduler_stays_open() {
    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
    let worker1 = sched.spawn_worker();
    let worker2 = sched.spawn_worker();

    let far_fired = Arc::new(AtomicBool::new(false));
    let f2 = Arc::clone(&far_fired);
    sched
        .try_after(Duration::from_secs(3600), move || {
            f2.store(true, Ordering::SeqCst);
        })
        .expect("开放调度器注册必成")
        .detach();

    // 丢 worker1 句柄：只停它自己，不关闸、不取消登记。
    drop(worker1);
    assert!(
        !sched.is_closed(),
        "句柄 Drop 不得关闸（关闸是 scheduler-wide 操作）"
    );
    assert_eq!(sched.live_registrations(), 1, "既有登记不受句柄 Drop 影响");
    assert_eq!(sched.heap_len(), 1, "堆内条目保留（显式状态，非泄漏）");

    // 其余 worker 照常点火：零延迟探针。
    let probe = Arc::new(AtomicU64::new(0));
    let p2 = Arc::clone(&probe);
    sched
        .try_after(Duration::ZERO, move || {
            p2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("开放调度器注册必成")
        .detach();
    wait_hits("probe fires on surviving worker", &probe, 1);
    assert!(!far_fired.load(Ordering::SeqCst), "远期任务未到期不点火");

    // join = close + 等退出：关闸清堆，worker 退出有界。
    join_bounded(worker2, "handle-drop join");
    assert!(sched.is_closed());
    assert_eq!(sched.heap_len(), 0, "close 清空 pending");
    assert_eq!(sched.live_registrations(), 0);
    assert!(
        !far_fired.load(Ordering::SeqCst),
        "close 标取消的登记不点火"
    );
}

/// 格 4：墓碑占堆顶 vs 新注册——更早 deadline 的注册即时唤醒驱动，
/// 墓碑不当作有效 deadline，近任务到期即火、远墓碑永不点火。
#[test]
fn worker_tombstone_top_register_near_wakes_and_fires() {
    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
    let worker = sched.spawn_worker();

    let far_fired = Arc::new(AtomicBool::new(false));
    let f2 = Arc::clone(&far_fired);
    let far = sched
        .try_after(Duration::from_secs(3600), move || {
            f2.store(true, Ordering::SeqCst);
        })
        .expect("开放调度器注册必成");
    assert!(far.cancel(), "远期任务取消（墓碑滞留堆内）");

    // 墓碑在堆顶时注册更近 deadline：register 即时唤醒驱动重算锚。
    let near_fired = Arc::new(AtomicU64::new(0));
    let n2 = Arc::clone(&near_fired);
    sched
        .try_after(ms(60), move || {
            n2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("开放调度器注册必成")
        .detach();
    wait_hits("near task fires past tombstone", &near_fired, 1);
    assert!(
        !far_fired.load(Ordering::SeqCst),
        "墓碑永不点火（取消承诺）"
    );

    // 现状锚：近条目已退役；远墓碑占堆顶时驱动重算 park 锚把它**弹出回收**
    // （#52「park 锚跳过/回收堆顶墓碑」的实现形态），堆随之排空。
    // near_fired 在回调内先可见，retire 落账与后续 park 锚墓碑回收均在其后异步完成。
    let settle_deadline = Instant::now() + ms(2000);
    while sched.live_registrations() != 0 || sched.heap_len() != 0 {
        assert!(
            Instant::now() < settle_deadline,
            "近任务退役与墓碑回收应有界完成"
        );
        std::thread::sleep(ms(1));
    }
    assert_eq!(sched.live_registrations(), 0);
    assert_eq!(sched.heap_len(), 0, "堆顶墓碑在驱动重算锚时被弹出回收");

    join_bounded(worker, "tombstone-top register");
    assert_eq!(sched.heap_len(), 0, "close 清堆连墓碑一并回收");
    assert!(!far_fired.load(Ordering::SeqCst));
}

/// 格 5：墓碑-vs-register 交错（确定性内核面）——取消/注册交错后 tick 只
/// 点火活性条目（FIFO 按 seq），墓碑到点弹出且不点火，关闸清堆。
#[test]
fn tick_interleaved_tombstone_register_fires_only_live_entries() {
    let clock = Arc::new(MockClock::new());
    let sched = Scheduler::new(clock.clone());
    let far = Duration::from_secs(3600);
    let near = ms(100);

    // 交错序列：注册远 ×2 → 取消 → 注册近 → 取消 → 注册近 → 注册远。
    let r1 = sched.try_after(far, || {}).expect("注册必成");
    let r2 = sched.try_after(far, || {}).expect("注册必成");
    assert!(r1.cancel());
    let n1 = sched.try_after(near, || {}).expect("注册必成");
    assert!(r2.cancel());
    let n2 = sched.try_after(near, || {}).expect("注册必成");
    let r3 = sched.try_after(far, || {}).expect("注册必成");
    assert_eq!(
        sched.heap_len(),
        5,
        "取消不摘堆：5 条物理条目（2 墓碑 + 3 活）"
    );
    assert_eq!(sched.live_registrations(), 3, "live 只计 PENDING");

    // 近 deadline 到点：只点火两条近任务（FIFO 按 seq），远条目（含墓碑）不动。
    clock.advance(near);
    let fired = sched.tick();
    assert_eq!(fired, 2, "tick 只点火到期活性条目");
    assert_eq!(sched.heap_len(), 3, "点火条目出堆；2 墓碑 + 1 远活滞留");
    assert_eq!(sched.live_registrations(), 1);
    drop(n1);
    drop(n2);
    assert_eq!(sched.live_registrations(), 1, "r3 仍活（PENDING 计数）");

    // 远 deadline 到点：墓碑到点弹出且**不点火**（fired 不含墓碑）。
    assert!(r3.cancel(), "r3 转墓碑");
    assert_eq!(sched.live_registrations(), 0);
    clock.advance(far);
    let fired = sched.tick();
    assert_eq!(fired, 0, "墓碑到点弹出且不计点火");
    assert_eq!(sched.heap_len(), 0, "全部条目出堆（墓碑回收）");
    assert_eq!(sched.live_registrations(), 0);

    sched.close();
    assert_eq!(sched.heap_len(), 0, "关闸清堆");
    assert_eq!(sched.rejected_registrations(), 0);
    assert_eq!(sched.panic_count(), 0);
}
