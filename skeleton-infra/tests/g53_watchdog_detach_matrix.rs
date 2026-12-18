//! G53 长寿命 detached watchdog 资源矩阵（#329）：多个超时闭包在报告返回后
//! 仍阻塞存活，逐步验证 live/peak 账本、cap 耗尽「下一组件未启动」、释放任一
//! 闭包后许可可再次放行新组件、混合正常/迟到 panic 退役路径、任意释放顺序
//! 最终 live=0；以及 per-coordinator cap 独立（多协调器不共享许可池）。
//!
//! 观测纪律沿 `tests/shutdown_watchdog_bound.rs`：闭包阻塞用闸门（gate）握手，
//! 账本读数直接读协调器（live/peak），等待一律有界轮询（deadline 兜底超窗即
//! 红），禁「sleep 固定时长后假定状态」。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use skeleton_infra::shutdown::{
    ComponentOutcome, OutcomeKind, ShutdownCoordinator, ShutdownReport,
};

/// 单点有界等待上限（每用例 <5s 纪律）。
const BOUND: Duration = Duration::from_secs(5);

/// 有界等待：条件成立即返，超窗 panic 留痕（不挂死测试套）。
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

/// 闸门：闭包阻塞其上直到显式放行（确定性退役编排）；Clone=内部 Arc 克隆，
/// 零拷贝共享同一闸。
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

enum Release {
    Normal,
    LatePanic,
}

// ── 矩阵主体：cap 填满 → not-started → 逐个释放 → 新组件再启动 → live=0 ──

// 生命周期矩阵（#329 验收第 3 条）：cap=3 下三个超时闭包在报告返回后仍阻塞
// 存活（TimedOut=放弃等待非中断）；第 4 个带超时组件 cap 满 → **未启动**显式
// Failed；内联组件放行 blocked-1（退役即迟到 panic）→ live 3→2 → 新的带超时
// 组件拿到归还的许可正常 Stopped；再放行其余两个（先 2 后 0，非 LIFO 顺序）
// → live=0；peak 恒 3（after-release 复用许可不破峰）。
#[test]
fn multi_detached_closures_fill_cap_then_release_in_any_order() {
    let coord = Arc::new(ShutdownCoordinator::new().with_max_watchdogs(3));
    let (g0, g1, g2) = (Gate::new(), Gate::new(), Gate::new());
    let started = Arc::new(AtomicUsize::new(0));

    for (name, gate, on_release) in [
        ("blocked-0", &g0, Release::Normal),
        ("blocked-1", &g1, Release::LatePanic),
        ("blocked-2", &g2, Release::Normal),
    ] {
        let g = gate.clone();
        let s = Arc::clone(&started);
        coord
            .register_with_timeout(
                name,
                move || {
                    s.fetch_add(1, Ordering::SeqCst);
                    g.wait_open();
                    match on_release {
                        Release::Normal => {}
                        Release::LatePanic => panic!("迟到的退役爆炸"),
                    }
                },
                Duration::from_millis(30),
            )
            .unwrap();
    }
    // 第 4 个带超时组件：执行到它时 cap 必满（前三个阻塞存活）→ 未启动。
    let s = Arc::clone(&started);
    coord
        .register_with_timeout(
            "over-cap",
            move || {
                s.fetch_add(1, Ordering::SeqCst);
            },
            Duration::from_millis(30),
        )
        .unwrap();

    // 内联组件：放行 blocked-1（迟到 panic 路径），等其许可归还（live 3→2，
    // 矩阵定死 cap=3、只放行这一个 ⇒ 目标值 2）。
    {
        let g = g1.clone();
        let c = Arc::clone(&coord);
        coord
            .register("release-1", move || {
                g.release();
                wait_until("blocked-1 permit returned (live 3->2)", || {
                    c.live_watchdogs() == 2
                });
            })
            .unwrap();
    }
    // 许可已归还一个 → 带超时组件可再启动（watchdog 路径 Stopped）。
    coord
        .register_with_timeout("after-release", || {}, Duration::from_millis(500))
        .unwrap();
    // 再放行剩余两个（先 2 后 0：非 LIFO 顺序退役），等 live 归零。
    {
        let (g_a, g_b) = (g2.clone(), g0.clone());
        let c = Arc::clone(&coord);
        coord
            .register("release-rest", move || {
                g_a.release();
                g_b.release();
                wait_until("remaining permits returned (live -> 0)", || {
                    c.live_watchdogs() == 0
                });
            })
            .unwrap();
    }

    let report = coord.shutdown();

    // 报告按注册序全量如实：三阻塞=TimedOut，第 4 个=未启动 Failed，内联两
    // 个+复用许可的=Stopped。
    let rows: Vec<(String, OutcomeKind)> = report
        .per_component
        .iter()
        .map(|o| (o.name.clone(), o.kind.clone()))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("blocked-0".to_string(), OutcomeKind::TimedOut),
            ("blocked-1".to_string(), OutcomeKind::TimedOut),
            ("blocked-2".to_string(), OutcomeKind::TimedOut),
            (
                "over-cap".to_string(),
                OutcomeKind::Failed {
                    reason: "watchdog capacity exhausted; component not started".into()
                }
            ),
            ("release-1".to_string(), OutcomeKind::Stopped),
            ("after-release".to_string(), OutcomeKind::Stopped),
            ("release-rest".to_string(), OutcomeKind::Stopped),
        ]
    );
    // 被拒组件闭包从未执行；三个阻塞闭包确已启动。
    wait_until("three blocked closures started", || {
        started.load(Ordering::SeqCst) >= 3
    });
    assert_eq!(
        started.load(Ordering::SeqCst),
        3,
        "over-cap 闭包被执行了（应未启动）"
    );
    // 全部退役：live=0，peak=3（after-release 复用许可不破峰）。
    assert_eq!(coord.live_watchdogs(), 0, "最终许可未全归还");
    assert_eq!(
        coord.peak_watchdogs(),
        3,
        "峰值应恰为 cap（复用归还的许可不得推高峰值）"
    );
    // 报告已是终态：二次调用同报告（迟到退役不改写）。
    assert_eq!(coord.shutdown(), report);
}

// ── per-coordinator cap 独立：两个协调器各 cap=1，同时各持一个存活许可 ──

// 多协调器不共享许可池（#329 验收第 5 条）：两个协调器各自 with_max_watchdogs(1)，
// 各注册一个阻塞超时组件并并发停机——若 cap 是进程级共享池，后到的组件会记
// Failed(capacity)；实测两者都 TimedOut 且各自的 live 同时为 1 ⇒ cap 按协调器
// 计。闸门全程不开，报告返回后 detached 线程仍存活（live 读数稳定），收尾放
// 行清场。
#[test]
fn independent_coordinators_do_not_share_watchdog_cap() {
    let (ga, gb) = (Gate::new(), Gate::new());
    let ca = Arc::new(ShutdownCoordinator::new().with_max_watchdogs(1));
    let cb = Arc::new(ShutdownCoordinator::new().with_max_watchdogs(1));

    let ga_in = ga.clone();
    ca.register_with_timeout(
        "a-hang",
        move || ga_in.wait_open(),
        Duration::from_millis(30),
    )
    .unwrap();
    let gb_in = gb.clone();
    cb.register_with_timeout(
        "b-hang",
        move || gb_in.wait_open(),
        Duration::from_millis(30),
    )
    .unwrap();

    let (tx, rx) = mpsc::channel::<(&'static str, ShutdownReport)>();
    for (tag, c) in [("a", Arc::clone(&ca)), ("b", Arc::clone(&cb))] {
        let tx = tx.clone();
        thread::spawn(move || {
            let _ = tx.send((tag, c.shutdown()));
        });
    }
    let mut got = Vec::new();
    for _ in 0..2 {
        let (tag, report) = rx
            .recv_timeout(BOUND)
            .expect("停机未在有界窗内完成（两协调器不应互相阻塞）");
        assert_eq!(
            report.per_component,
            vec![ComponentOutcome {
                name: format!("{tag}-hang"),
                kind: OutcomeKind::TimedOut,
            }],
            "{tag} 的组件须 TimedOut（若记 Failed(capacity) 即 cap 被共享）"
        );
        got.push(tag);
    }
    got.sort_unstable();
    assert_eq!(got, vec!["a", "b"]);

    // 两协调器各自同时持有 1 个存活许可（detached 线程仍阻塞在各自闸门上）
    // ⇒ 各自 cap=1 独立生效；峰值各自为 1。
    wait_until("both detached closures alive", || {
        ca.live_watchdogs() == 1 && cb.live_watchdogs() == 1
    });
    assert_eq!(ca.peak_watchdogs(), 1);
    assert_eq!(cb.peak_watchdogs(), 1);

    // 清场：放行两个闸门，各自许可归还。
    ga.release();
    gb.release();
    wait_until("both coordinators drained", || {
        ca.live_watchdogs() == 0 && cb.live_watchdogs() == 0
    });
}
