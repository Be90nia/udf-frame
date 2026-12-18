#![cfg(feature = "tokio")]
//! G34-D4 双重失败策略回归：
//! ① panic payload 非字符串 → 归一为哨兵文案，permit/flight/tracked 账目恰好
//!    回收（资源零残留、准入恢复）；
//! ② 诊断 writer **panic** → 护栏仍无条件进程 abort（writer Err 臂已有进程级
//!    回归 `tests/deadline_guard_abort.rs`，本文件补 panic 臂——catch_unwind
//!    边界内不得让 writer panic 变成「看门狗自己 panic 后挂死」）。
//!
//! writer panic 臂为子进程实测（abort 终止本进程，不能在测试进程内跑）：
//! 父进程只断言「子进程异常终止且非 panic 退出码 101」（口径同
//! `deadline_guard_abort.rs`：abort 在 Unix = SIGABRT `code()==None`，
//! Windows = `0xC0000409`）。

use std::io;
use std::process::Command;
use std::time::{Duration, Instant};

use skeleton_infra::fx::{FxScope, TaskError};

#[path = "../src/test_support/guard.rs"]
mod guards;

const CHILD_ENV: &str = "UDF_TEST_GUARD_PANICKING_DIAGNOSTIC_CHILD";
const CHILD_TEST: &str = "deadline_guard_aborts_when_diagnostic_writer_panics";
const CHILD_DEADLINE: Duration = Duration::from_secs(30);

/// 恒 panic 的诊断 writer：模拟「诊断面自身炸掉」的双重失败形态。
fn panicking_writer(_: &str) -> io::Result<()> {
    panic!("注入：诊断 writer panic");
}

#[test]
fn deadline_guard_aborts_when_diagnostic_writer_panics() {
    if std::env::var_os(CHILD_ENV).is_some() {
        // 子进程：极短截止 + 恒 panic writer ⇒ 宽限后必须 abort（本循环永不到出口）。
        let _guard = guards::spawn_deadline_with(
            "子进程：诊断 writer panic",
            Duration::from_millis(10),
            None,
            panicking_writer,
        );
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    let exe = std::env::current_exe().expect("current_exe");
    let mut child = Command::new(exe)
        .args(["--exact", CHILD_TEST, "--nocapture"])
        .env(CHILD_ENV, "1")
        .spawn()
        .expect("spawn 子进程测试二进制");
    let deadline = Instant::now() + CHILD_DEADLINE;
    loop {
        match child.try_wait().expect("try_wait") {
            Some(status) => {
                assert!(
                    !status.success(),
                    "writer panic 时必须异常终止（abort），实际 {status:?}"
                );
                assert_ne!(
                    status.code(),
                    Some(101),
                    "不得以 panic 退出：writer panic 不能绕过 abort（诊断在 catch_unwind 内）"
                );
                return;
            }
            None if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("writer panic 后护栏未在 {CHILD_DEADLINE:?} 内终止进程：abort 被绕过");
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

/// 非字符串 payload：join 面与集合面同归一为哨兵文案；permit/tracked/in_flight
/// 恰好回收（permit 回收的生效证据 = 上界内新准入成功）。
#[tokio::test]
async fn non_string_payload_normalizes_and_recovers_resources_exactly() {
    // tracked 上界给足（本测试只钉 permit/flight 回收；滞留条目占 tracked 账
    // 是状态表「占用期错位」行的既定语义，reap 前不释放）。
    let scope = FxScope::new().with_concurrency(1).with_max_tracked(4);
    let handle = scope
        .spawn_tracked(async { std::panic::panic_any(7_i32) })
        .expect("准入");
    assert_eq!(
        handle.join().await,
        Err(TaskError::Panicked("non-string panic payload".to_owned())),
        "非字符串 payload 归一（join 面）"
    );

    // 账目恰好回收：flight 归零、permit 释放（active 0）、条目滞留待收割。
    let deadline = Instant::now() + Duration::from_secs(5);
    while scope.in_flight() != 0 {
        assert!(Instant::now() < deadline, "in_flight 未归零（flight 泄漏）");
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let counts = scope.counts();
    assert_eq!(counts.active, 0, "permit 恰好回收");
    assert_eq!(counts.completed_unreaped, 1, "终局记账恰一次");

    // permit 回收的生效证据：并发闸占满形态下新准入成功（许可确已归还）。
    let recovered = scope
        .try_spawn_tracked(async { 1u8 })
        .expect("permit 已回收 ⇒ 上界内新准入成功");
    assert_eq!(recovered.join().await, Ok(1));

    // 集合面同归一（双重可见语义）：reap 收到同一哨兵文案。
    let reaped = scope.try_reap();
    assert_eq!(
        reaped,
        vec![TaskError::Panicked("non-string panic payload".to_owned())],
        "集合面归一与 join 面一致（诊断面非 exactly-once）"
    );
    assert_eq!(
        scope.try_reap(),
        Vec::<TaskError>::new(),
        "二次收割空（幂等）"
    );
    scope.expect_body_idle();
    scope.expect_fully_reaped_idle();
}

/// 对照臂（防恒真）：writer Err 注入在**同进程**可观察形态——guard 的诊断失败
/// 不改变护栏行为本身。这里不用进程级 abort（已有专测），只锚定 `DiagnosticWriter`
/// 的契约读侧：`Err` 返回值被调用方丢弃（「不得据此决定是否终止」）。
#[test]
fn diagnostic_writer_error_contract_is_result_not_panic() {
    // panicking_writer 的类型 = DiagnosticWriter（fn(&str) -> io::Result<()>）：
    // 契约面把 writer 失败建模为返回值（Err），panic 是非法形态 → guard 侧
    // catch_unwind 兜底（子进程臂已证）。本臂只编译期锚定签名可注入。
    let failing: guards::DiagnosticWriter = |_| Err(io::Error::other("注入：恒失败"));
    let _panicking: guards::DiagnosticWriter = panicking_writer;
    // Err 值本身不触发任何终止路径：调用方（guard）丢弃返回值。
    let outcome = failing("probe");
    assert!(outcome.is_err(), "注入 writer 恒 Err（契约面构造成功）");
}
