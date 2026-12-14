//! G53 停机编排交错矩阵（GH #267 批次 B）：watchdog-vs-正常停机、多源并发
//! 停机——组件闭包阻塞在测试门上做确定性编排，全部等待有界（5s 超时分支）。
//!
//! 三格：
//! 1. 超时组件（watchdog 放弃等待、线程照跑）与正常停机组件交错：报告三态
//!    按注册序如实、detached 闭包占许可至其自然退出（watchdog-vs-正常面）；
//! 2. 多组件同时超时：串行编排下逐个超时，报告按注册序全量如实；
//! 3. 多源并发 shutdown：并发叫等首叫拿同一报告，终态后迟到叫即时同报告。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use skeleton_infra::shutdown::{OutcomeKind, ShutdownCoordinator, ShutdownReport};

/// 单点有界等待上限（每用例 <5s 纪律）。
const BOUND: Duration = Duration::from_secs(5);

/// 有界等待 + 现场诊断。
fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < BOUND,
            "timeout waiting for {what} (elapsed {:?})",
            start.elapsed()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// 门闩：组件闭包阻塞到放行为止（确定性编排停机顺序）。
#[derive(Clone)]
struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    fn new() -> Self {
        Self(Arc::new((Mutex::new(false), Condvar::new())))
    }

    fn release(&self) {
        let (m, c) = &*self.0;
        *m.lock().unwrap() = true;
        c.notify_all();
    }

    fn wait_open(&self) {
        let (m, c) = &*self.0;
        let mut open = m.lock().unwrap();
        while !*open {
            open = c.wait(open).unwrap();
        }
    }
}

/// 组件闭包负载：进入置位 `entered`、阻塞在 `gate`、放行后置位 `done`。
fn component_body(
    entered: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
    gate: Gate,
) -> impl FnOnce() + Send + 'static {
    move || {
        entered.fetch_add(1, Ordering::SeqCst);
        gate.wait_open();
        done.store(true, Ordering::SeqCst);
    }
}

/// 报告行的 (名, 结论) 扁平视图。
fn flat(report: &ShutdownReport) -> Vec<(&str, &OutcomeKind)> {
    report
        .per_component
        .iter()
        .map(|o| (o.name.as_str(), &o.kind))
        .collect()
}

/// 格 1：超时组件与正常停机组件交错——报告三态按注册序如实；watchdog 超时
/// 放弃等待后 detached 闭包仍占许可（线程照跑、非中断），自然退出后归还。
#[test]
fn watchdog_timeout_interleaves_with_normal_components() {
    let coord = Arc::new(ShutdownCoordinator::new());
    let (ga, gb, gc) = (Gate::new(), Gate::new(), Gate::new());
    let (entered_a, done_a) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (entered_b, done_b) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (entered_c, done_c) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );

    coord
        .register(
            "a-normal",
            component_body(entered_a.clone(), done_a.clone(), ga.clone()),
        )
        .unwrap();
    coord
        .register_with_timeout(
            "b-hang",
            component_body(entered_b.clone(), done_b.clone(), gb.clone()),
            Duration::from_millis(120),
        )
        .unwrap();
    coord
        .register(
            "c-normal",
            component_body(entered_c.clone(), done_c.clone(), gc.clone()),
        )
        .unwrap();

    // 编排跑在驱动线程；主线程按确定性顺序放行各组件。
    let (tx, rx) = mpsc::channel::<ShutdownReport>();
    let driver = {
        let coord = Arc::clone(&coord);
        std::thread::spawn(move || {
            let report = coord.shutdown();
            let _ = tx.send(report);
        })
    };

    wait_until("a entered", || entered_a.load(Ordering::SeqCst) == 1);
    ga.release();
    wait_until("b entered (watchdog window)", || {
        entered_b.load(Ordering::SeqCst) == 1
    });
    // 不放行 b：watchdog 120ms 超时后编排推进到 c（超时=放弃等待，线程照跑）。
    wait_until("c entered after b timed out", || {
        entered_c.load(Ordering::SeqCst) == 1
    });
    gc.release();

    let report = rx
        .recv_timeout(BOUND)
        .expect("shutdown must finish bounded");
    driver.join().expect("driver must not panic");
    assert_eq!(
        flat(&report),
        vec![
            ("a-normal", &OutcomeKind::Stopped),
            ("b-hang", &OutcomeKind::TimedOut),
            ("c-normal", &OutcomeKind::Stopped),
        ],
        "三态按注册序如实：正常停机与超时交错不互相掩盖"
    );
    assert!(coord.is_shutdown());

    // b 的 detached 闭包仍堵在门上：许可仍被占（运营读数区分 TimedOut 与
    // 仍在跑的 detached 工作）。
    assert_eq!(
        coord.live_watchdogs(),
        1,
        "超时放弃等待后 detached 闭包仍占许可（线程照跑）"
    );
    assert!(coord.peak_watchdogs() >= 1, "峰值读数记录曾堆积");

    // detached 闭包自然退出后许可归还（持有者消亡即归还，不靠手写分支）。
    gb.release();
    wait_until("detached b finishes", || done_b.load(Ordering::SeqCst));
    wait_until("permit returned on watchdog thread exit", || {
        coord.live_watchdogs() == 0
    });
    assert!(done_a.load(Ordering::SeqCst) && done_c.load(Ordering::SeqCst));
}

/// 格 2：多组件同时超时——串行编排下逐个吃满各自超时窗，报告按注册序
/// 全量如实（确定性：两闭包均阻塞在门上，超时由 watchdog 判定）。
#[test]
fn multiple_components_time_out_reported_in_registration_order() {
    let coord = Arc::new(ShutdownCoordinator::new());
    let (ga, gb1, gb2) = (Gate::new(), Gate::new(), Gate::new());
    let (entered_a, done_a) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (entered_b1, done_b1) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (entered_b2, done_b2) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );

    coord
        .register(
            "first-normal",
            component_body(entered_a.clone(), done_a.clone(), ga.clone()),
        )
        .unwrap();
    coord
        .register_with_timeout(
            "hang-1",
            component_body(entered_b1.clone(), done_b1.clone(), gb1.clone()),
            Duration::from_millis(80),
        )
        .unwrap();
    coord
        .register_with_timeout(
            "hang-2",
            component_body(entered_b2.clone(), done_b2.clone(), gb2.clone()),
            Duration::from_millis(80),
        )
        .unwrap();

    let start = Instant::now();
    let (tx, rx) = mpsc::channel::<ShutdownReport>();
    let driver = {
        let coord = Arc::clone(&coord);
        std::thread::spawn(move || {
            let report = coord.shutdown();
            let _ = tx.send(report);
        })
    };

    wait_until("a entered", || entered_a.load(Ordering::SeqCst) == 1);
    ga.release();
    wait_until("hang-1 entered", || entered_b1.load(Ordering::SeqCst) == 1);
    // hang-1 80ms 超时后 hang-2 进入自己的超时窗。
    wait_until("hang-2 entered", || entered_b2.load(Ordering::SeqCst) == 1);

    let report = rx
        .recv_timeout(BOUND)
        .expect("shutdown must finish bounded");
    driver.join().expect("driver must not panic");
    assert!(
        start.elapsed() < BOUND,
        "两个超时串行吃满仍须远小于用例上限（实际 {:?}）",
        start.elapsed()
    );
    assert_eq!(
        flat(&report),
        vec![
            ("first-normal", &OutcomeKind::Stopped),
            ("hang-1", &OutcomeKind::TimedOut),
            ("hang-2", &OutcomeKind::TimedOut),
        ],
        "多组件同时超时：逐个 TimedOut，注册序全量如实"
    );

    // 两个 detached 闭包放行后自然退出、许可全归还。
    gb1.release();
    gb2.release();
    wait_until("both detached closures finish and permits return", || {
        coord.live_watchdogs() == 0
            && done_b1.load(Ordering::SeqCst)
            && done_b2.load(Ordering::SeqCst)
    });
}

/// 格 3：多源并发停机——并发叫不与首叫竞争执行，等首叫完成拿**同一份**
/// 报告；终态后的迟到叫即时取同一报告（幂等）。
#[test]
fn concurrent_multi_source_shutdown_shares_single_report() {
    let coord = Arc::new(ShutdownCoordinator::new());
    let (ga, gz) = (Gate::new(), Gate::new());
    let (entered_a, done_a) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (entered_z, done_z) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    coord
        .register(
            "slow-a",
            component_body(entered_a.clone(), done_a.clone(), ga.clone()),
        )
        .unwrap();
    coord
        .register(
            "z-last",
            component_body(entered_z.clone(), done_z.clone(), gz.clone()),
        )
        .unwrap();

    // 三个并发源先起跑：抢到驱动权的那个在 slow-a 门上阻塞，
    // 其余两个进入并发等待分支（等同一份终态报告）。
    let (tx, rx) = mpsc::channel::<(usize, ShutdownReport)>();
    let callers: Vec<_> = (0..3)
        .map(|i| {
            let coord = Arc::clone(&coord);
            let tx = tx.clone();
            std::thread::spawn(move || {
                let report = coord.shutdown();
                let _ = tx.send((i, report));
            })
        })
        .collect();
    drop(tx);

    // 首叫已进入 slow-a（停机进行中）：其余源此刻必然已停在等待分支。
    wait_until("driver entered slow-a", || {
        entered_a.load(Ordering::SeqCst) == 1
    });
    ga.release();
    wait_until("z-last entered", || entered_z.load(Ordering::SeqCst) == 1);
    gz.release();

    let mut reports = Vec::new();
    for _ in 0..3 {
        reports.push(
            rx.recv_timeout(BOUND)
                .expect("concurrent caller must get the shared report bounded"),
        );
    }
    for caller in callers {
        caller.join().expect("caller must not panic");
    }
    let mut ids: Vec<usize> = reports.iter().map(|(i, _)| *i).collect();
    ids.sort_unstable();
    assert_eq!(ids, vec![0, 1, 2], "三个源各拿一份报告");
    assert_eq!(
        reports[0].1, reports[1].1,
        "并发叫与首叫共享同一份报告（全等：值语义）"
    );
    assert_eq!(reports[1].1, reports[2].1);
    assert_eq!(
        flat(&reports[0].1),
        vec![
            ("slow-a", &OutcomeKind::Stopped),
            ("z-last", &OutcomeKind::Stopped)
        ],
    );

    // 终态后的迟到叫：幂等，即时取同一报告。
    let late = coord.shutdown();
    assert_eq!(late, reports[0].1, "Done 后再叫返回已提交报告");
    assert!(coord.is_shutdown());
    assert!(done_a.load(Ordering::SeqCst) && done_z.load(Ordering::SeqCst));
}
