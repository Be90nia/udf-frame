//! G29 并发契约钉测（#305）：多 worker FIFO 边界（G29-D1）、cancel 检查-执行窗
//! one-shot 语义（G29-D2）、close/join 分层（G29-D3）、close 后 spawn 语义（G29-D5）。
//!
//! 时间面：需要真实并发 worker 的测试走 [`SystemClock`]（驱动线程生产形态，
//! G29-D11 配对约束）；所有等待一律有界超时（禁无限等、禁裸 sleep 竞速）。
//!
//! 覆盖分工：D1 单线程 FIFO 面 = `tests/scheduler.rs::
//! same_deadline_fires_fifo_by_registration_seq`；D2 周期执行中取消 = `tests/
//! scheduler_interleave.rs::worker_periodic_cancel_mid_execution_stops_rearm`；
//! D4 句柄 Drop 面 = `tests/scheduler_handle_lifecycle.rs`——本文件不重复。

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use skeleton::clock::SystemClock;
use std_ext::scheduler::{Scheduler, WorkerHandle};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// 轮询等原子计数到位（1ms 步进，超时判负——测试骨架，非产品路径）。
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

fn wait_usize(flag: &AtomicUsize, want: usize, timeout: Duration) -> bool {
    let start = Instant::now();
    while flag.load(Ordering::SeqCst) < want {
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

fn wait_open(g: &Gate, timeout: Duration) -> bool {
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

/// 有界 join：join = close + join 本线程；5s 内必须终止（挂死即红——禁无限等）。
fn join_bounded(handle: WorkerHandle, what: &'static str) {
    let (tx, rx) = mpsc::channel::<()>();
    thread::spawn(move || {
        handle.join();
        let _ = tx.send(());
    });
    assert!(
        rx.recv_timeout(Duration::from_secs(5)).is_ok(),
        "join must return within 5s: {what}"
    );
}

/// 长回调任务体：进窗计数 → 挂门 → 完成计数（D2/D3 共用的确定性阻塞回调）。
fn blocking_task(
    g: Gate,
    entered: Arc<AtomicU64>,
    completed: Arc<AtomicU64>,
) -> impl Fn() + Send + Sync + 'static {
    move || {
        entered.fetch_add(1, Ordering::SeqCst);
        let mut b = g.0.lock().expect("test gate");
        while !*b {
            b = g.1.wait(b).expect("test gate");
        }
        completed.fetch_add(1, Ordering::SeqCst);
    }
}

/// G29-D1：2 worker 并发点火——同一 deadline 的两个任务**允许并发执行**
/// （两回调同时在途、跨两个 OS 线程）、允许完成乱序，但每任务 exactly-once。
/// FIFO 只保证 heap pop/dispatch 预约顺序（单线程面另有测试），callback 层
/// 无顺序承诺——本测试即「多 worker callback 可并发」的结构性证明。
///
/// 变异判别：若实现退化成「单 worker 串行执行」（第二回调等第一回调完成才
/// 能进窗），会师门 5s 超时 → 回调内 panic → panic_count 升 → 本条红。
#[test]
fn two_workers_fire_concurrently_exactly_once() {
    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
    let entered = Arc::new(AtomicUsize::new(0));
    let rendezvous = gate();
    let threads_seen = Arc::new(Mutex::new(HashSet::new()));

    let make_task = |hits: Arc<AtomicU64>| {
        let entered = Arc::clone(&entered);
        let rendezvous = Arc::clone(&rendezvous);
        let threads_seen = Arc::clone(&threads_seen);
        move || {
            threads_seen
                .lock()
                .expect("test set")
                .insert(thread::current().id());
            // 会师：第二个进窗的回调放行闸门——两回调必须在途并发。
            if entered.fetch_add(1, Ordering::SeqCst) + 1 == 2 {
                open(&rendezvous);
            }
            assert!(
                wait_open(&rendezvous, Duration::from_secs(5)),
                "会师超时：第二回调必须并发进入（G29-D1 多 worker 并发形态）"
            );
            hits.fetch_add(1, Ordering::SeqCst);
        }
    };
    let h1 = Arc::new(AtomicU64::new(0));
    let h2 = Arc::new(AtomicU64::new(0));
    sched
        .after(Duration::ZERO, make_task(Arc::clone(&h1)))
        .expect("开放调度器注册必成")
        .detach();
    sched
        .after(Duration::ZERO, make_task(Arc::clone(&h2)))
        .expect("开放调度器注册必成")
        .detach();

    let w1 = sched.spawn_worker();
    let w2 = sched.spawn_worker();

    assert!(
        wait_usize(&entered, 2, Duration::from_secs(5)),
        "两回调必须并发进窗"
    );
    open(&rendezvous);
    assert!(
        wait_hits(&h1, 1, Duration::from_secs(5)) && wait_hits(&h2, 1, Duration::from_secs(5)),
        "两任务各完成一次"
    );
    join_bounded(w1, "worker1");
    join_bounded(w2, "worker2");
    assert_eq!(
        entered.load(Ordering::SeqCst),
        2,
        "exactly-once：无二次执行"
    );
    assert_eq!(h1.load(Ordering::SeqCst), 1);
    assert_eq!(h2.load(Ordering::SeqCst), 1);
    assert_eq!(
        threads_seen.lock().expect("test set").len(),
        2,
        "两回调分属两个 worker 线程（真并发，非同线程串行）"
    );
    assert_eq!(sched.panic_count(), 0);
}

/// G29-D2（one-shot 面）：fire 已过 PENDING 预检、callback 已提交在途时落地
/// 的 cancel 返回 `true`（承诺=阻止未来 dispatch），已提交 callback 照跑恰好
/// 一次——cancel 不是中断。周期面（执行中取消 ⇒ 不再重臂）由 interleave
/// 测试钉死，此处不复写。
#[test]
fn cancel_in_check_execute_window_returns_true_and_commits_single_callback() {
    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
    let worker = sched.spawn_worker();
    let g = gate();
    let entered = Arc::new(AtomicU64::new(0));
    let completed = Arc::new(AtomicU64::new(0));
    let handle = sched
        .after(
            Duration::ZERO,
            blocking_task(Arc::clone(&g), Arc::clone(&entered), Arc::clone(&completed)),
        )
        .expect("开放调度器注册必成");

    assert!(
        wait_hits(&entered, 1, Duration::from_secs(5)),
        "回调应进入检查-执行窗"
    );
    assert!(
        handle.cancel(),
        "执行窗内 cancel：CAS 赢家返回 true（阻止未来 dispatch）"
    );
    assert!(!handle.cancel(), "cancel 幂等：二次取消返 false");
    open(&g);
    assert!(
        wait_hits(&completed, 1, Duration::from_secs(5)),
        "已提交 callback 照跑恰好一次"
    );
    // worker 存活锚：cancel race 不杀驱动，新任务照常点火。
    let probe = Arc::new(AtomicU64::new(0));
    let p2 = Arc::clone(&probe);
    sched
        .after(Duration::ZERO, move || {
            p2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("注册必成")
        .detach();
    assert!(wait_hits(&probe, 1, Duration::from_secs(5)));
    assert_eq!(entered.load(Ordering::SeqCst), 1, "exactly-once");
    assert_eq!(completed.load(Ordering::SeqCst), 1);
    assert_eq!(sched.panic_count(), 0);
    join_bounded(worker, "cancel-window worker");
}

/// G29-D3：close 返回即完成（不等待 in-flight）；join 只 join 自己的线程
/// ——空闲 worker 的 join 在另一 worker 回调仍在途时即返回（非 join-all）；
/// 卡回调的 worker 须逐个 join 且等其回调跑完。
#[test]
fn close_returns_immediately_and_join_is_per_worker() {
    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
    let g = gate();
    let entered = Arc::new(AtomicU64::new(0));
    let completed = Arc::new(AtomicU64::new(0));
    sched
        .after(
            Duration::ZERO,
            blocking_task(Arc::clone(&g), Arc::clone(&entered), Arc::clone(&completed)),
        )
        .expect("注册必成")
        .detach();
    // 先起 worker 钉死「卡回调」身份：任务在其首圈被 pop（entered==1 即证明）。
    let stuck = sched.spawn_worker();
    assert!(
        wait_hits(&entered, 1, Duration::from_secs(5)),
        "长回调应进入"
    );
    let idle = sched.spawn_worker(); // 堆已空 ⇒ 纯空闲 park

    // close 返回即完成：此刻回调仍挂在门上。
    sched.close();
    assert!(sched.is_closed());
    assert_eq!(entered.load(Ordering::SeqCst), 1);
    assert_eq!(
        completed.load(Ordering::SeqCst),
        0,
        "close 不等待 in-flight（G29-D3）"
    );

    // 空闲 worker 的 join 在另一 worker 回调仍在途时返回 ⇒ join ≠ join-all。
    let (tx, rx) = mpsc::channel::<()>();
    thread::spawn(move || {
        idle.join();
        let _ = tx.send(());
    });
    assert!(
        rx.recv_timeout(Duration::from_secs(5)).is_ok(),
        "空闲 worker 的 join 必须 promptly 返回"
    );
    assert_eq!(
        completed.load(Ordering::SeqCst),
        0,
        "另一 worker 仍在回调中 ⇒ join 不是 join-all"
    );

    open(&g);
    assert!(wait_hits(&completed, 1, Duration::from_secs(5)));
    join_bounded(stuck, "stuck worker（join 等自己的 in-flight 跑完）");
}

/// G29-D5（决策 A：纯 OS 线程创建）：close 后 try_spawn_worker 仍 `Ok`，
/// 产出的 worker 首轮发现关闸即退出空转（join promptly 返回）；`Ok` 不承诺
/// 「driver 已启动可处理任务」。
#[test]
fn try_spawn_worker_after_close_is_pure_thread_creation_spins_out() {
    let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
    sched.close();
    assert!(
        sched.after(Duration::ZERO, || {}).is_err(),
        "关闸后注册显式拒绝"
    );
    let handle = sched
        .try_spawn_worker()
        .expect("close 后 spawn 仍是纯线程创建语义：Ok");
    join_bounded(handle, "close-before-spawn worker spins out");
    assert!(sched.is_closed());
}

/// G29-D5（并发窗）：close 与 spawn 并发交错，两种先后都合法——Ok 产物的
/// worker 必须可 join 终止（空转即退）；Err 只允许 OS 创建失败（资源容差，
/// 不判红，但至少一轮 Ok 以钉 Ok 终止语义）。
#[test]
fn close_racing_spawn_handle_terminates_regardless_of_order() {
    let mut ok_rounds = 0;
    for round in 0..4 {
        let sched = Arc::new(Scheduler::new(Arc::new(SystemClock)));
        let s2 = Arc::clone(&sched);
        let spawner = thread::spawn(move || s2.try_spawn_worker());
        sched.close();
        match spawner.join().expect("spawn 线程不 panic") {
            Ok(handle) => {
                join_bounded(handle, "racing-spawn worker");
                ok_rounds += 1;
            }
            Err(err) => eprintln!("round {round}: OS spawn 失败（资源容差放行）: {err}"),
        }
        assert!(sched.is_closed());
    }
    assert!(ok_rounds >= 1, "至少一轮 spawn 成功以钉 Ok 终止语义");
}
