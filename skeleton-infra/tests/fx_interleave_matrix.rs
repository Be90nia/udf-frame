#![cfg(feature = "tokio")]
//! G34（GH #267 批次 B）确定性交错矩阵：spawn/join/cancel 与 drop 交错、
//! panic 传播、超时取消后资源归还。
//!
//! 只补缺口不重做：close×cancel×准入线性化序归 #249（`fx_close_order.rs`），
//! 停机 owner/等待者共享归 `fx_cancel_and_shutdown_owner.rs`，六条终态路径的
//! 槽归还一次归 `fx_resource_axes.rs`——本文件钉它们没钉的格子：
//!
//! ① scope `Drop` × 内部源取消 × 全组 abort 的先后可观测面（issue#119）；
//! ② scope `Drop` × 外接源：取消权归外部 owner，Drop 不改写（issue#119）；
//! ③ scope `Drop` × tracked（全组 abort）vs detached（自生自灭）两套语义对照；
//! ④ join × 协作取消：取消通知被任务体观察后正常返回 ⇒ join 收 `Ok` 不是
//!    `Cancelled`；
//! ⑤ cancel × 纯挂起任务体：取消通知**只是通知**——不完成、不中止 join；
//! ⑥ panic 传播矩阵：payload 形状（String 精确 / 非 string 哨兵）× 双重可见
//!    （句柄先丢 ⇒ 生命周期集收割面仍交出载荷）；
//! ⑦ 超时取消后资源归还：并发轴（abort 生效即归还，闸门从未放行）；
//! ⑧ 超时取消后资源归还：tracked 轴（超时**不**释放——真终局+收割后才归还）。
//!
//! 确定性纪律：交错全靠构造序与让渡点（oneshot 握手 / 有界让渡轮询），禁
//! sleep 定时猜；等待一律走 `guards::{wait_until, bounded}`（OS 时钟护栏）。
//! `#[tokio::test]` = current_thread：spawn 与 drop(scope) 之间无 await ⇒
//! 「abort 先于任何任务体 poll」是构造事实，不是竞速假设。

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use skeleton_infra::fx::{AdmissionError, FxScope, TaskError, cancel_pair};
use tokio::sync::oneshot;

#[path = "../src/test_support/guard.rs"]
mod guards;

use guards::{bounded, wait_until};

/// 把 future 轮询**一次**（biased：先 poll 目标、再落让渡分支）。
///
/// `None` = 目标被 poll 过一次后仍挂起——把「取消通知不完成 join」变成构造事实。
async fn poll_once<F: Future + Unpin>(fut: &mut F) -> Option<F::Output> {
    tokio::select! {
        biased;
        out = &mut *fut => Some(out),
        _ = tokio::task::yield_now() => None,
    }
}

/// 等某条已 abort 任务体真正终局可见（在途归零 + 终局记账已落）。
///
/// 两个条件都看：`in_flight` 由 FlightGuard 的 Drop 递减、`terminal` 由
/// SlotGuard 代记，两者先后在语言层无保证（同 `fx_join_timeout_semantics`）。
async fn wait_terminated(scope: &FxScope, expected_unreaped: usize) {
    wait_until(
        "abort 生效（在途归零 + 终局记账可见）",
        || scope.in_flight() == 0 && scope.counts().completed_unreaped == expected_unreaped,
    )
    .await;
    scope.expect_body_idle();
}

/// ①scope Drop = 本域终点：**先**触发内部源粘性取消（克隆出去的 token 随之
/// 观察到 true），随后字段 drop 让 JoinSet 全组 abort。同步 drop ⇒ 断言无竞窗。
#[tokio::test]
async fn scope_drop_cancels_owned_token_before_aborting_set() {
    let scope = FxScope::new();
    let token = scope.token();
    assert!(!token.is_cancelled());
    // 托管一条从未被 poll 的任务体（spawn 与 drop 之间无 await）：它由
    // scope drop 的 JoinSet abort 兜住，不走任何停机排空。
    scope
        .spawn_tracked(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        })
        .expect("admitted");
    drop(scope);
    assert!(
        token.is_cancelled(),
        "scope Drop 先触发内部源粘性取消，克隆出去的 token 必须观察到 true（issue#119）"
    );
}

/// ②scope Drop × 外接源：取消权在外部 owner——scope 消失**不**改写源的取消态
/// （scope 自身的 token 与源同 channel，同样保持 false）。
#[tokio::test]
async fn scope_drop_never_touches_external_source() {
    let (source, pair_token) = cancel_pair();
    let scope = FxScope::new().with_source(source.clone());
    let scope_token = scope.token();
    drop(scope);
    assert!(
        !scope_token.is_cancelled(),
        "外部源下 scope Drop 不得取消 scope 自身 token（issue#119）"
    );
    assert!(
        !source.is_cancelled(),
        "外部源下 scope Drop 不得改写外部源的取消态（取消权归 owner）"
    );
    let _ = pair_token; // 同 channel 观察面，留名即可
}

/// ③scope Drop 两套语义对照表（`spawn_tracked` vs `spawn_detached`）：tracked
/// 条目随 JoinSet drop 全组 abort（任务体从未被 poll ⇒ 探针恒 0 是构造事实）；
/// detached 完全脱离 scope——scope 消失后照常跑完（探针 1）。
#[tokio::test]
async fn scope_drop_aborts_tracked_but_detached_survives() {
    let tracked_probe = Arc::new(AtomicUsize::new(0));
    let detached_probe = Arc::new(AtomicUsize::new(0));
    let scope = FxScope::new();
    {
        let probe = Arc::clone(&tracked_probe);
        scope
            .spawn_tracked(async move {
                for _ in 0..4 {
                    tokio::task::yield_now().await;
                }
                probe.fetch_add(1, Ordering::SeqCst);
            })
            .expect("admitted");
    }
    {
        let probe = Arc::clone(&detached_probe);
        scope
            .spawn_detached(async move {
                for _ in 0..4 {
                    tokio::task::yield_now().await;
                }
                probe.fetch_add(1, Ordering::SeqCst);
            })
            .expect("admitted");
    }
    drop(scope);
    wait_until("detached 任务体在 scope 消失后跑完", || {
        detached_probe.load(Ordering::SeqCst) == 1
    })
    .await;
    assert_eq!(
        tracked_probe.load(Ordering::SeqCst),
        0,
        "tracked 任务体被 scope Drop abort（先于任何 poll），探针恒 0"
    );
}

/// ④join × 协作取消：任务体观察取消后**正常返回值** ⇒ join 收 `Ok(7)`——
/// 协作取消的完成不是 [`TaskError::Cancelled`]（后者只属于 abort/接收端消亡）。
#[tokio::test]
async fn cooperative_cancel_completes_join_with_value_not_cancelled() {
    let (source, _pair_token) = cancel_pair();
    let scope = FxScope::new().with_source(source.clone());
    let token = scope.token();
    let handle = scope
        .spawn_tracked(async move {
            token.cancelled().await;
            7u8
        })
        .expect("admitted");
    source.cancel();
    assert_eq!(
        bounded("协作取消后 join 收值", handle.join()).await,
        Ok(7),
        "取消通知被任务体观察并正常返回 ⇒ join 收 Ok，不是 Cancelled"
    );
    scope.expect_body_idle();
}

/// ⑤cancel × 纯挂起任务体：取消通知**只是通知**——不看取消面的任务体既不被
/// 完成也不被中止（cancel ≠ abort）；只有显式 abort 才把 join 送进
/// `Cancelled`。
#[tokio::test]
async fn cancel_notification_alone_never_aborts_or_completes_body() {
    let (source, _pair_token) = cancel_pair();
    let scope = FxScope::new().with_source(source.clone());
    let handle = scope
        .spawn_tracked(std::future::pending::<()>())
        .expect("admitted");
    source.cancel();
    assert!(scope.token().is_cancelled(), "取消态本身已可见");
    let join_fut = handle.join();
    tokio::pin!(join_fut);
    assert_eq!(
        poll_once(&mut join_fut).await,
        None,
        "取消通知不完成不看取消面的任务体"
    );
    assert_eq!(
        poll_once(&mut join_fut).await,
        None,
        "第二次 poll 仍挂起（cancel 无 abort 语义）"
    );
    assert_eq!(scope.in_flight(), 1, "任务体仍在途：cancel 不产生终局");
    assert_eq!(scope.counts().active, 1);
    // scope drop 收尾：JoinSet abort 挂起任务（本测试不显式停机）。
}

/// ⑥panic 传播矩阵：payload 形状保真（format! ⇒ String 精确；非 string ⇒
/// 哨兵文案）+ 双重可见（句柄先丢 ⇒ panic 载荷入生命周期集，`try_reap` 照样
/// 交出——诊断面非 exactly-once，issue#13）。
#[tokio::test]
async fn panic_payload_shapes_reach_join_and_survive_dropped_handle() {
    let scope = FxScope::new();
    // String payload（format! 产物）：join 面精确交出原文。
    let msg = String::from("boom-string-payload");
    let h_string = scope
        .spawn_tracked(async move {
            panic!("{}", msg);
        })
        .expect("admitted");
    // 非 string payload：归一成哨兵文案，不 panic 收割面。
    let h_other = scope
        .spawn_tracked(async { std::panic::panic_any(41u32) })
        .expect("admitted");
    // 句柄先丢：panic 载荷必须仍从收割面可见。
    let h_lost = scope
        .spawn_tracked(async { panic!("reap-visible-payload") })
        .expect("admitted");
    drop(h_lost);

    assert_eq!(
        bounded("String payload join", h_string.join()).await,
        Err(TaskError::Panicked("boom-string-payload".to_owned())),
        "format! 的 String payload 精确透传"
    );
    assert_eq!(
        bounded("非 string payload join", h_other.join()).await,
        Err(TaskError::Panicked("non-string panic payload".to_owned())),
        "非 string payload 归一为哨兵文案（downcast 落空分支）"
    );
    wait_terminated(&scope, 3).await;
    let mut msgs: Vec<String> = scope
        .try_reap()
        .into_iter()
        .map(|te| match te {
            TaskError::Panicked(m) => m,
            other => panic!("本场景只允许 panic 终局，收到 {other:?}"),
        })
        .collect();
    msgs.sort();
    assert_eq!(
        msgs,
        vec![
            "boom-string-payload".to_owned(),
            "non-string panic payload".to_owned(),
            "reap-visible-payload".to_owned(),
        ],
        "句柄被丢的 panic 载荷不丢：收割面（try_reap）与 join 面双重可见"
    );
    scope.expect_fully_reaped_idle();
}

/// ⑦超时取消后资源归还——并发轴：`join_timeout` 返回 `TimedOut`（**未**确认
/// 终止）后，abort 生效即归还并发槽；闸门从未放行（旧任务体靠 abort 终局，
/// 不需任务体完成）⇒ 新任务即刻可准入并跑完。
#[tokio::test]
async fn timed_out_join_frees_concurrency_slot_for_new_admission() {
    let scope = FxScope::new().with_concurrency(1);
    let (gate_tx, gate_rx) = oneshot::channel::<()>();
    let handle = scope
        .spawn_tracked(async {
            gate_rx.await.ok();
            1u8
        })
        .expect("admitted");
    assert!(
        matches!(
            bounded(
                "gated join_timeout",
                handle.join_timeout(Duration::from_millis(50))
            )
            .await,
            Err(TaskError::TimedOut)
        ),
        "闸门未放行 ⇒ 截止必先到"
    );
    wait_terminated(&scope, 1).await;
    assert_eq!(scope.counts().active, 0, "abort 生效 ⇒ 并发槽已归还");
    assert_eq!(scope.counts().waiting, 0);
    // 归还验证：并发上限 1 的新任务准入并跑完（旧任务体的闸门从未放行）。
    let replacement = scope
        .try_spawn_tracked(async { 42u8 })
        .expect("超时回收后并发槽须可再准入");
    assert_eq!(
        bounded("超时后新任务完成", replacement.join()).await,
        Ok(42)
    );
    scope.expect_body_idle();
    drop(gate_tx); // 闸门至终未放行：归还与「任务体完成」无关
}

/// ⑧超时取消后资源归还——tracked 轴：`TimedOut` **不**释放保留槽（集合条目
/// 滞留 ⇒ `max_tracked` 仍触顶，typed 拒绝）；真终局 + `try_reap` 收割后才
/// 归还。abort 条目收割面 = [`TaskError::Cancelled`]。
#[tokio::test]
async fn timed_out_join_frees_tracked_slot_only_after_termination_and_reap() {
    let scope = FxScope::new().with_max_tracked(1);
    let (gate_tx, gate_rx) = oneshot::channel::<()>();
    let handle = scope
        .spawn_tracked(async {
            gate_rx.await.ok();
            1u8
        })
        .expect("admitted");
    assert!(matches!(
        bounded(
            "gated join_timeout",
            handle.join_timeout(Duration::from_millis(50))
        )
        .await,
        Err(TaskError::TimedOut)
    ));
    wait_terminated(&scope, 1).await;
    assert!(
        matches!(
            scope.try_spawn_tracked(async { 2u8 }),
            Err(AdmissionError::TrackedFull)
        ),
        "超时不释放 tracked 轴：条目仍滞留生命周期集 ⇒ 保留上界触顶（typed 拒绝）"
    );
    assert_eq!(
        scope.try_reap(),
        vec![TaskError::Cancelled],
        "abort 条目从收割面归一为 Cancelled"
    );
    // 真终局 + 收割之后：保留槽归还，新任务可准入并跑完。
    let replacement = scope
        .try_spawn_tracked(async { 3u8 })
        .expect("收割后 tracked 槽须归还");
    assert_eq!(bounded("收割后新任务完成", replacement.join()).await, Ok(3));
    let leftovers = scope.try_reap();
    assert!(leftovers.is_empty(), "收割后无滞留错误条目");
    scope.expect_fully_reaped_idle();
    drop(gate_tx);
}
