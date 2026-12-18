#![cfg(feature = "tokio")]
//! G34-D1 三资源轴权威状态表的回归锚：每轴 N-1/N/N+1 与 max=0 fail-fast、
//! typed 拒绝类型精确匹配、容量释放的生效点（reap 后准入恢复）。
//!
//! 与 `fx_resource_axes.rs` 的分工：那份钉「六条终态路径各释放恰一次」；本份
//! 钉**准入边界值**与**拒绝类型轴归属**（状态表的 N-1/N/N+1 行为列）。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use skeleton_infra::fx::{AdmissionError, FxScope};

/// 有界等待（5s 上限，禁无限等）：不变量破坏时以诊断 panic 收场。
async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !ready() {
        assert!(
            std::time::Instant::now() < deadline,
            "timeout waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// max=0：三轴构造期 fail-fast（状态表「max=0」行——无零容量 scope 语义）。
#[test]
fn zero_caps_fail_fast_at_build_time() {
    assert!(
        std::panic::catch_unwind(|| FxScope::new().with_concurrency(0)).is_err(),
        "concurrency 0 必须 fail-fast"
    );
    assert!(
        std::panic::catch_unwind(|| FxScope::new().with_max_pending(0)).is_err(),
        "pending 0 必须 fail-fast"
    );
    assert!(
        std::panic::catch_unwind(|| FxScope::new().with_max_tracked(0)).is_err(),
        "tracked 0 必须 fail-fast"
    );
}

/// tracked 轴 N-1/N/N+1：上限 N 内第 N 次准入成功、第 N+1 次 typed 拒绝
/// （`TrackedFull`）；reap 释放后准入恢复（容量释放的生效点）。
#[tokio::test]
async fn tracked_axis_admits_n_then_rejects_n_plus_one_until_reaped() {
    const N: usize = 2;
    let scope = FxScope::new().with_max_tracked(N);

    let mut handles = Vec::new();
    for i in 0..N as u32 {
        // 句柄持有：join 只消费结果不出集合 ⇒ 条目滞留（状态表「任务体终局」行）。
        handles.push(
            scope
                .try_spawn_tracked(async move { i })
                .expect("N 次准入全成功"),
        );
    }
    for h in handles {
        h.join().await.expect("任务正常");
    }
    wait_for("任务体全终局", || scope.in_flight() == 0).await;
    assert_eq!(
        scope.counts().completed_unreaped,
        N,
        "已完成未收割条目仍占 tracked 容量（占用期错位行）"
    );

    // N+1：typed 拒绝，类型精确 = TrackedFull（不是 PendingFull/Closed）。
    //（Spawned 无 Debug ⇒ 不可 expect_err，用 match 显式拆臂。）
    let err = match scope.try_spawn_tracked(async { 99u8 }) {
        Err(e) => e,
        Ok(_) => panic!("N+1 必须被拒（TrackedFull）"),
    };
    assert_eq!(err, AdmissionError::TrackedFull);
    assert_eq!(scope.counts().rejected, 1, "拒绝计数恰一次");

    // reap 释放：条目出集合 ⇒ 容量回落 ⇒ 准入恢复（动态生效点）。
    let reaped = scope.try_reap();
    assert!(reaped.is_empty(), "Ok 条目收割为空（丢弃面），但集合账已清");
    assert_eq!(scope.counts().completed_unreaped, 0);
    let again = scope
        .try_spawn_tracked(async { 7u8 })
        .expect("reap 后准入恢复");
    again.join().await.expect("恢复后任务正常");
    scope.expect_body_idle();
}

/// pending 轴 N-1/N/N+1：并发闸占满后等待档第 N+1 个被拒（`PendingFull`）；
/// 许可释放后等待者晋升（状态表「任务体取得许可」行），准入恢复。
#[tokio::test]
async fn pending_axis_rejects_n_plus_one_waiting_and_recovers_on_permit_release() {
    const N: usize = 1;
    let scope = Arc::new(FxScope::new().with_concurrency(1).with_max_pending(N));

    // 占住唯一许可：长睡任务（不 abort 则许可不还）。
    let holder = scope
        .try_spawn_tracked(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        })
        .expect("占位任务准入");
    wait_for("占位任务持证", || scope.counts().active == 1).await;

    // 等待档第 1 个（= N）：成功落等待档。
    let waiter = scope
        .try_spawn_tracked(async { 1u8 })
        .expect("等待档 N 个内成功");
    wait_for("等待者入等待档", || scope.counts().waiting == N).await;

    // 等待档第 N+1 个：typed 拒绝，类型精确 = PendingFull。
    let err = match scope.try_spawn_tracked(async { 2u8 }) {
        Err(e) => e,
        Ok(_) => panic!("等待档 N+1 必须被拒（PendingFull）"),
    };
    assert_eq!(err, AdmissionError::PendingFull);
    assert_eq!(scope.counts().rejected, 1);

    // 许可释放（abort 生效）⇒ 等待者晋升持有档（waiting→active）⇒ 可完成。
    holder.abort();
    assert_eq!(waiter.join().await, Ok(1), "等待者随许可释放完成");
    wait_for("容量全回收", || scope.in_flight() == 0).await;
    assert_eq!(scope.counts().waiting, 0, "等待档清空");

    // 准入恢复：拒绝后容量已回落，新准入照常。
    let again = scope.try_spawn_tracked(async { 3u8 }).expect("恢复准入");
    again.join().await.expect("恢复任务正常");
    scope.expect_body_idle();
}

/// 并发轴 N-1/N/N+1：N=1 时第 2 个任务不拒绝而落等待档，实际并发峰值 ≤ N
/// （状态表「并发轴过载不拒绝而落等待档」行）。
#[tokio::test]
async fn concurrency_axis_queues_beyond_n_and_never_exceeds_peak() {
    const N: usize = 1;
    let scope = FxScope::new().with_concurrency(N);
    let live = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::new();
    for _ in 0..4 {
        let live = Arc::clone(&live);
        let peak = Arc::clone(&peak);
        handles.push(
            scope
                .try_spawn_tracked(async move {
                    let now = live.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    live.fetch_sub(1, Ordering::SeqCst);
                })
                .expect("并发轴过载不拒绝（落等待档）"),
        );
    }
    for h in handles {
        h.join().await.expect("任务正常");
    }
    assert!(
        peak.load(Ordering::SeqCst) <= N,
        "实测并发峰值 {} 越过许可上限 {N}",
        peak.load(Ordering::SeqCst)
    );
    assert_eq!(scope.counts().rejected, 0, "并发轴零拒绝（排队不拒）");
    scope.expect_body_idle();
}

/// 三轴独立性：只设 tracked 上界不影响 pending/并发语义（状态表「互相独立」列）。
#[tokio::test]
async fn unconfigured_axes_do_not_inherit_bounds_from_each_other() {
    let scope = FxScope::new().with_max_tracked(1);
    // 并发/pending 未设（默认不限）⇒ tracked=1 只在集合账上生效：
    let h1 = scope.try_spawn_tracked(async { 1u8 }).expect("第 1 个准入");
    let h2 = match scope.try_spawn_tracked(async { 2u8 }) {
        Err(e) => e,
        Ok(_) => panic!("tracked=1 ⇒ 第 2 个拒（TrackedFull）"),
    };
    assert_eq!(h2, AdmissionError::TrackedFull);
    h1.join().await.expect("任务正常");
    scope.try_reap();
    let h3 = scope.try_spawn_tracked(async { 3u8 }).expect("reap 后恢复");
    h3.join().await.expect("任务正常");
    scope.expect_body_idle();
}
