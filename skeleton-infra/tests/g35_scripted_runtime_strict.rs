#![cfg(feature = "testing")]
//! G35 整改证据（issue#311）：严格脚本耗尽、消费诊断、Emit 拒绝可见、
//! 外部任务终局边界（scope 级 `ShutdownReport`）、receive 证据保留契约。
//!
//! 外部构建无 cfg(test) 句柄——任务终局的公共观测面是 `FxScope::shutdown()`
//! /`shutdown_timeout()` 的 `ShutdownReport` 五桶（completed/cancelled/
//! panicked/failed/still_running）；本文件全部脚本任务终局断言走该公共面，
//! 顺带证明「cfg(test) 句柄非公共能力」的文档边界成立（G35-D2）。

use skeleton::{ActionSender, Effect, EffectId, EffectRuntime as _, EffectWriter, Reducer};
use skeleton_infra::fx::FxScope;
use skeleton_infra::testing::{
    ExpectedEffect, Script, ScriptExhaustion, ScriptedRuntime, TestStore,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

/// 有界等待至所有任务体终局（in_flight==0）。等待纪律：轮询窗 1ms、停滞界
/// 10s（10_000 次 ×1ms）——超界即 panic 红，禁无限等。shutdown 会 abort 在途
/// 任务（终局桶只收已终局条目），故断言终局桶前必须先等任务体自己走完。
async fn wait_bodies_idle(scope: &FxScope) {
    for _ in 0..10_000 {
        if scope.in_flight() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!(
        "bodies not idle: {} task(s) still in flight (10s bound)",
        scope.in_flight()
    );
}

/// 捕获 panic 载荷文本（子串断言防 catch_unwind 假绿，同既有测试纪律）。
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

/// 全收 sender：Emit 断言只看返回值，action 本身即弃。
fn accepting_back<A: Send + 'static>() -> ActionSender<A> {
    ActionSender::new(|_| true)
}

/// 全拒 sender：`false` = store 已闭的确定性形状（store closed 拒绝语义）。
fn refusing_back<A: Send + 'static>() -> ActionSender<A> {
    ActionSender::new(|_| false)
}

/// 宽松档（默认）：空脚本=no-op 不 spawn——默认行为必须在集成面可复现（默认
/// 宽松是文档契约， mutation「移除静默 return」会在此红）。
#[test]
fn relaxed_default_ignores_effect_when_script_queue_empty() {
    let scope = Arc::new(FxScope::new());
    let mut rt = ScriptedRuntime::<u8, ()>::new(Arc::clone(&scope));
    rt.run(
        Effect::Cancel {
            id: EffectId::new(0),
        },
        &accepting_back(),
    );
    assert_eq!(rt.consumed_scripts(), 0, "空脚本零消费");
    assert_eq!(rt.remaining_scripts(), 0);
}

/// 严格档：空脚本 fail-fast，报文点名 strict 并含已消费步数（G35-D1）。
#[test]
fn strict_exhaustion_fails_fast_on_missing_feed() {
    let scope = Arc::new(FxScope::new());
    let mut rt = ScriptedRuntime::<u8, ()>::new(Arc::clone(&scope))
        .with_exhaustion(ScriptExhaustion::Strict);
    let err = catch_unwind(AssertUnwindSafe(|| {
        rt.run(
            Effect::Cancel {
                id: EffectId::new(1),
            },
            &accepting_back(),
        );
    }))
    .expect_err("strict 档空脚本必须 fail-fast");
    let m = panic_message(err.as_ref());
    assert!(m.contains("strict"), "报文点名严格档：{m}");
    assert!(m.contains("0 consumed"), "报文含已消费步数：{m}");
}

/// feed 数量不足（中途耗尽）：首步正常消费、次步 strict fail-fast；已消费
/// 脚本的任务终局经 scope 报告可见（外部公共面，G35-D2）。
#[tokio::test]
async fn strict_fails_midway_when_feed_runs_short() {
    let scope = Arc::new(FxScope::new());
    let mut rt = ScriptedRuntime::<u8, ()>::new(Arc::clone(&scope))
        .with_exhaustion(ScriptExhaustion::Strict);
    rt.feed([Script::Run(())]);
    rt.run(
        Effect::Cancel {
            id: EffectId::new(2),
        },
        &accepting_back(),
    );
    assert_eq!(rt.consumed_scripts(), 1);
    assert_eq!(rt.remaining_scripts(), 0);

    let err = catch_unwind(AssertUnwindSafe(|| {
        rt.run(
            Effect::Cancel {
                id: EffectId::new(3),
            },
            &accepting_back(),
        );
    }))
    .expect_err("feed 不足：第二条效果无脚本可耗，strict 必须 fail-fast");
    assert!(
        panic_message(err.as_ref()).contains("1 consumed"),
        "报文含已消费步数诊断"
    );

    wait_bodies_idle(&scope).await;
    let report = scope.shutdown().await;
    assert_eq!(
        report.completed, 1,
        "已消费 Run 的任务终局经 scope 报告可见"
    );
    assert!(report.panicked.is_empty());
}

/// feed 数量过多：剩余脚本经 remaining_scripts 诊断可见（G35-D1「过多可见」）。
#[tokio::test]
async fn overfed_scripts_remain_visible_in_diagnostics() {
    let scope = Arc::new(FxScope::new());
    let mut rt = ScriptedRuntime::<u8, ()>::new(Arc::clone(&scope));
    rt.feed([Script::Run(()), Script::Run(()), Script::Run(())]);
    rt.run(
        Effect::Cancel {
            id: EffectId::new(4),
        },
        &accepting_back(),
    );
    assert_eq!(rt.consumed_scripts(), 1);
    assert_eq!(
        rt.remaining_scripts(),
        2,
        "超量 feed 必须可观测，禁静默丢弃"
    );

    wait_bodies_idle(&scope).await;
    let report = scope.shutdown().await;
    assert_eq!(report.completed, 1);
    assert!(report.panicked.is_empty());
}

/// Emit 被拒（sender 返回 false = store 已闭）必须显式失败，禁吞 false——
/// 失败载荷经 scope 报告可见（G35 验收「Emit 被拒绝可见」+ fail-closed 链）。
#[tokio::test]
async fn emit_rejection_is_visible_through_scope_report() {
    let scope = Arc::new(FxScope::new());
    let mut rt = ScriptedRuntime::<u8, ()>::new(Arc::clone(&scope));
    rt.feed([Script::Emit(7u8)]);
    rt.run(
        Effect::Cancel {
            id: EffectId::new(5),
        },
        &refusing_back(),
    );

    wait_bodies_idle(&scope).await;
    let report = scope.shutdown().await;
    assert_eq!(
        report.panicked.len(),
        1,
        "Emit 被拒必须显式失败（panic），禁吞 false：{:?}",
        report.panicked
    );
    assert!(
        report.panicked[0].contains("scripted Emit rejected"),
        "拒绝语义点名：{:?}",
        report.panicked
    );
}

/// 每种脚本终局经 scope 公共面可见（Run=completed / Panic=panicked /
/// Never=timed_out 申报）：外部 testing feature 的任务终局边界有真实接口
/// （G35-D2/D1；Never 永不完成 ⇒ 外部禁裸 shutdown 等待，须 timeout 档）。
#[tokio::test]
async fn scope_report_is_the_external_task_terminal() {
    let scope = Arc::new(FxScope::new());
    let mut rt = ScriptedRuntime::<(), ()>::new(Arc::clone(&scope));
    rt.feed([Script::Run(()), Script::Panic("boom"), Script::Never]);
    for id in 6..9u64 {
        rt.run(
            Effect::Cancel {
                id: EffectId::new(id),
            },
            &accepting_back::<()>(),
        );
    }

    // 先等 Run/Panic 两个有限任务体终局（Never 永不终局，等待它只会白耗）：
    // 只等 in_flight 降到 1（Never 独占），再超时停机。
    for _ in 0..10_000 {
        if scope.in_flight() <= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert!(
        scope.in_flight() <= 1,
        "Run/Panic 未在 10s 内终局：{}",
        scope.in_flight()
    );

    // shutdown_timeout 的停机序 = close + abort_all + take：在途的 Never 会被
    // abort 落 cancelled 桶（排空在截止前完成，timeout 分支不触发）；timed_out
    // 只在不可中止滞留时 >0。
    let report = scope.shutdown_timeout(Duration::from_secs(2)).await;
    assert_eq!(report.completed, 1, "Run 终局=completed");
    assert_eq!(report.panicked, ["boom".to_owned()], "Panic 终局载荷入报告");
    assert_eq!(report.cancelled, 1, "Never 挂起面被停机 abort 显式申报");
    assert_eq!(report.timed_out, 0, "排空在截止前完成：零截止计数");
}

// ── TestStore：receive 证据保留契约（G35-D3 peek-compare-pop）─────────────

#[derive(Debug)]
enum Act {
    Go,
}

/// 单效果 reducer：Go 产一条 Run(op=1)。
struct Notify;

impl Reducer for Notify {
    type State = ();
    type Action = Act;
    type Op = u8;
    fn initial(&self) {}
    fn reduce(&self, _s: &(), _a: Act, out: &mut EffectWriter<Act, u8>) {
        out.push(Effect::Run {
            id: EffectId::new(0),
            op: 1,
        });
    }
}

/// mismatch（种类不符）：panic 且效果**保留在队首**作失败证据——
/// pending 不减、finish 仍报出（peek-compare-pop 保留证据的可观测面；
/// mutation 锚：改回 pop-then-compare 会让 pending==0 而红）。
#[test]
fn receive_mismatch_retains_effect_as_evidence() {
    let mut ts = TestStore::<(), Act, u8>::new(Notify);
    ts.dispatch(Act::Go);

    let err = catch_unwind(AssertUnwindSafe(|| {
        ts.receive(ExpectedEffect::Cancel { id: None });
    }))
    .expect_err("kind mismatch 必须 panic");
    let m = panic_message(err.as_ref());
    assert!(m.contains("effect mismatch"), "报文本体：{m}");
    assert!(m.contains("retained"), "证据保留契约须写进报文：{m}");

    assert_eq!(
        ts.pending_effects(),
        1,
        "peek-compare-pop：失败效果保留在队首"
    );
    let err =
        catch_unwind(AssertUnwindSafe(|| ts.finish())).expect_err("证据保留后 finish 仍必须报残留");
    assert!(
        panic_message(err.as_ref()).contains("1 unexpected effect"),
        "finish 报文含残留计数"
    );
}
