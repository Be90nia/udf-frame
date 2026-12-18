//! G53 停机契约可读性测试（#329）：①依赖命名注册序 trace——依赖方先注册、
//! 先停机（与启动就绪顺序相反），无隐式逆序/DAG；②迟到**正常完成**（非
//! panic）不改写已提交的 `TimedOut` 终态报告。

use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use skeleton_infra::shutdown::{OutcomeKind, ShutdownCoordinator, ShutdownReport};

/// 单点有界等待上限。
const BOUND: Duration = Duration::from_secs(5);

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < BOUND,
            "timeout waiting for {what} (elapsed {:?})",
            start.elapsed()
        );
        thread::sleep(Duration::from_millis(2));
    }
}

/// Clone=内部 Arc 克隆，零拷贝共享同一闸。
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

// ── 依赖命名 trace（#329 验收第 1-2 条）──

// 术语钉死：若 service 在运行时依赖 database，则**停机注册顺序必须
// service → database**（先停上层依赖方，再停底层被依赖方）——本测试名与组件
// 名即文档，锁死「注册序=停机序、无隐式逆序」：协调器不做拓扑排序，注册序
// 即执行序。启动就绪顺序通常相反（database 先就绪、service 后启动），依赖
// 正确性是调用方责任，协调器只校验重名与 phase（注册窗口）。
#[test]
fn dependency_order_service_before_database_named_trace() {
    let order: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));

    let log = Arc::clone(&order);
    let coord = ShutdownCoordinator::new();
    coord
        .register("service", move || {
            // service 停机时仍可安全使用 database（database 尚未关闭）。
            log.lock().unwrap().push("stop:service");
        })
        .unwrap();
    let log = Arc::clone(&order);
    coord
        .register("database", move || {
            log.lock().unwrap().push("stop:database");
        })
        .unwrap();

    let report = coord.shutdown();

    assert_eq!(
        *order.lock().unwrap(),
        vec!["stop:service", "stop:database"],
        "停机序必须=注册序（先停 service 再停 database），不得隐式逆序"
    );
    let kinds: Vec<(&str, &OutcomeKind)> = report
        .per_component
        .iter()
        .map(|o| (o.name.as_str(), &o.kind))
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("service", &OutcomeKind::Stopped),
            ("database", &OutcomeKind::Stopped)
        ]
    );
    assert!(report.is_clean());
}

// ── 迟到正常完成不改写已提交 TimedOut（#329 验收第 10 条后半个）──

// 已有测试钉了「迟到 panic 不回写」（component_panicking_after_timeout_report_
// leaves_no_residue）；本测试补对偶路径：超时上报后闭包**正常返回**（无
// panic），已发布的 `TimedOut` 同样不得被改写成 `Stopped`；许可仍按真实线程
// 寿命在闭包退出时归还；报告 immutable（二次调用同报告）。
#[test]
fn late_normal_completion_does_not_rewrite_committed_timed_out() {
    let gate = Gate::new();
    let coord = Arc::new(ShutdownCoordinator::new());
    let g = gate.clone();
    coord
        .register_with_timeout(
            "slow-clean",
            move || {
                g.wait_open(); // 阻塞超过 30ms 超时 → TimedOut；放行后正常返回
            },
            Duration::from_millis(30),
        )
        .unwrap();

    let (tx, rx) = mpsc::channel::<ShutdownReport>();
    {
        let c = Arc::clone(&coord);
        thread::spawn(move || {
            let _ = tx.send(c.shutdown());
        });
    }
    let report = rx.recv_timeout(BOUND).expect("shutdown 未在有界窗内完成");

    assert_eq!(report.per_component[0].kind, OutcomeKind::TimedOut);
    // 超时上报时底层闭包仍在跑 ⇒ 许可仍占用（live=1）。
    assert_eq!(coord.live_watchdogs(), 1, "TimedOut 后许可不得提前释放");

    // 闭包此刻正常退役（非 panic）：许可归还，但已提交的 TimedOut 不回写。
    gate.release();
    wait_until("permit returned after normal late completion", || {
        coord.live_watchdogs() == 0
    });
    assert_eq!(coord.peak_watchdogs(), 1);
    assert_eq!(coord.shutdown(), report, "迟到正常完成不得改写已提交报告");
    assert_eq!(
        coord.shutdown().per_component[0].kind,
        OutcomeKind::TimedOut,
        "报告 immutable：TimedOut 不因闭包正常收尾变 Stopped"
    );
}
