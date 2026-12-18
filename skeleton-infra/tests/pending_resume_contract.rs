//! 运行时 Pending 队列级的**已提交前缀 + 后缀续转**契约（issue#239 结论 2）。
//!
//! buffer 层的 partial commit 用例住 `skeleton/tests/staging_multi_sibling.rs`；
//! 本文件钉运行时层：一个 action 提交 N 条效果、解释器在第 k 条转发时 panic ⇒
//! 已转发前缀（0..k）**不重放**、被中断那条（k）**不重试**、未转发后缀
//! （k+1..N）原样留在队首，由下一任成功排空**接着转**。
//!
//! 驱动方式：主队列空时排空环不进转发；续转只随「一次被处理的 action」发生
//! ⇒ 用一发**不产效果**的拍（`FOLLOW_UP`）驱动，断言不会混淆新产与续转。
//!
//! 断言面全部精确值：`seen`（解释器真实收到的 op 序列）/ `calls`（含被中断
//! 那次）/ 报告的 `segments`（`origin_action_seq` + `next_effect_index` + 条数）。
//! 全程握手/无 sleep；panic 原样上浮（worker `catch_unwind` 断言 true）。

#![cfg(feature = "runtime")]

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use skeleton::{ActionSender, Effect, EffectId, EffectRuntime, EffectWriter, Reducer, Store as _};
use skeleton_infra::runtime::{CloseReport, CloseReportOutcome, PendingSegmentSummary, SyncStore};

type UnderTest = Arc<SyncStore<u64, u64, u64>>;

/// 首拍：`state == 0` ⇒ 产 `per_action` 条 `Run`（op = 10000+i）。
const FIRST: u64 = 1;
/// 续转驱动拍：`state != 0` ⇒ 零效果（只让排空环跑一次，好把 pending 续转出去）。
const FOLLOW_UP: u64 = 2;

const TIMEOUT: Duration = Duration::from_secs(5);

/// 产效果器：仅首拍产 `per_action` 条效果；之后各拍只推进 state。
struct Producer {
    per_action: u64,
}

impl Reducer for Producer {
    type State = u64;
    type Action = u64;
    type Op = u64;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, state: &u64, _action: u64, out: &mut EffectWriter<u64, u64>) -> u64 {
        if *state == 0 {
            for i in 0..self.per_action {
                out.push(Effect::Run {
                    id: EffectId::new(i + 1),
                    op: 10_000 + i,
                });
            }
        }
        *state + 1
    }
}

/// 解释器：第 n 次调用落在 `panic_on` 里就 panic（模拟 `EffectRuntime::run` 中断），
/// 其余记录收到的 op。计数含被中断那次 —— 续转断言「每条恰跑一次」。
struct PanicOnCalls {
    panic_on: Vec<usize>,
    calls: Arc<AtomicUsize>,
    seen: Arc<Mutex<Vec<u64>>>,
}

impl EffectRuntime<u64, u64> for PanicOnCalls {
    fn run(&mut self, effect: Effect<u64, u64>, _back: &ActionSender<u64>) {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        if self.panic_on.contains(&n) {
            panic!("第 {n} 次效果转发中断（测试注入：已提交后缀必须留存并续转）");
        }
        if let Effect::Run { op, .. } = effect {
            self.seen.lock().expect("recorder").push(op);
        }
    }
}

struct Fixture {
    store: UnderTest,
    calls: Arc<AtomicUsize>,
    seen: Arc<Mutex<Vec<u64>>>,
}

fn fixture(per_action: u64, panic_on: &[usize]) -> Fixture {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let store = Arc::new(SyncStore::new(
        Producer { per_action },
        PanicOnCalls {
            panic_on: panic_on.to_vec(),
            calls: Arc::clone(&calls),
            seen: Arc::clone(&seen),
        },
    ));
    Fixture { store, calls, seen }
}

fn seen(fx: &Fixture) -> Vec<u64> {
    fx.seen.lock().expect("recorder").clone()
}

fn calls(fx: &Fixture) -> usize {
    fx.calls.load(Ordering::SeqCst)
}

/// 在 worker 线程 dispatch 一个必 panic 的拍：panic 必须原样上浮（fail-visible）。
fn dispatch_panics(store: &UnderTest, action: u64) {
    let store = Arc::clone(store);
    let handle =
        thread::spawn(move || catch_unwind(AssertUnwindSafe(|| store.dispatch(action))).is_err());
    assert!(
        handle.join().expect("worker 线程"),
        "效果转发 panic 必须原样上浮"
    );
}

fn drained(outcome: CloseReportOutcome) -> CloseReport {
    match outcome {
        CloseReportOutcome::Drained(report) => report,
        other => panic!("期望 Drained，实得 {other:?}"),
    }
}

/// ① 续转基线：5 条效果、第 2 条被中断 ⇒ 续转只转 3、4；前缀 0/1 不重放、
///    被中断的 2 不重试、报告归零。
#[test]
fn resume_forwards_only_the_committed_suffix_and_never_replays_the_prefix() {
    let fx = fixture(5, &[2]);
    dispatch_panics(&fx.store, FIRST);
    assert_eq!(seen(&fx), vec![10_000, 10_001], "中断前必须恰转发前缀 0、1");
    assert_eq!(calls(&fx), 3, "第 2 条已弹出并交给解释器（随后 panic）");

    // 主队列空时关闭路径不进转发环 ⇒ 用一次不产效果的拍驱动续转。
    fx.store.dispatch(FOLLOW_UP);

    assert_eq!(
        seen(&fx),
        vec![10_000, 10_001, 10_003, 10_004],
        "续转只转发未触达的后缀；前缀零重放、被中断那条零重试"
    );
    assert_eq!(
        calls(&fx),
        5,
        "每条效果恰进解释器一次（2 前缀 + 1 中断 + 2 后缀）"
    );

    let report = drained(fx.store.close_wait_with_report(TIMEOUT));
    assert_eq!(report.pending_effects.effects, 0, "续转完成后后缀必空");
    assert!(report.pending_effects.segments.is_empty());
    let interrupted = report
        .interrupted_effect
        .expect("中断归属是历史，不随后缀清空");
    assert_eq!(interrupted.effect_index, 2, "被中断的是第 2 条效果");
    assert_eq!(interrupted.effect_id, Some(EffectId::new(3)));
}

/// ② 多轮中断第一轮：中断后**未转发后缀**的段身份精确（起点 = 中断的下一条）。
#[test]
fn first_interruption_leaves_the_untouched_suffix_with_its_segment_identity() {
    let fx = fixture(7, &[2]);
    dispatch_panics(&fx.store, FIRST);

    let report = drained(fx.store.close_wait_with_report(TIMEOUT));
    assert_eq!(
        report.pending_effects.effects, 4,
        "7 条中 0、1 已转、2 被中断 ⇒ 剩 3..7"
    );
    assert_eq!(
        report.pending_effects.segments,
        vec![PendingSegmentSummary {
            origin_action_seq: 0, // 首个 action 的入队序号
            next_effect_index: 3,
            effects: 4,
        }],
        "段身份 = 产出 action 的入队序号 + 段内断点（禁伪造驱动拍序号）"
    );
}

/// ③ 多轮中断第二轮：第一次续转只走一部分又中断 ⇒ 剩下的后缀继续留存，段身份前移。
#[test]
fn second_interruption_leaves_only_the_later_suffix() {
    let fx = fixture(7, &[2, 4]);
    dispatch_panics(&fx.store, FIRST);
    dispatch_panics(&fx.store, FOLLOW_UP);
    assert_eq!(
        seen(&fx),
        vec![10_000, 10_001, 10_003],
        "第二轮只多转出第 3 条，第 4 条被中断"
    );
    assert_eq!(calls(&fx), 5);

    let report = drained(fx.store.close_wait_with_report(TIMEOUT));
    assert_eq!(report.pending_effects.effects, 2, "剩 5、6 两条");
    assert_eq!(
        report.pending_effects.segments,
        vec![PendingSegmentSummary {
            origin_action_seq: 0,
            next_effect_index: 5,
            effects: 2,
        }]
    );
    assert_eq!(
        report.interrupted_effect.expect("中断归属").effect_index,
        4,
        "最近一次中断覆盖历史（它是最后一次的归属）"
    );
}

/// ④ 多轮中断后一次续转到底：顺序不破、无重复、报告归零。
#[test]
fn repeated_interruptions_resume_to_completion_without_reordering_or_duplication() {
    let fx = fixture(7, &[2, 4]);
    dispatch_panics(&fx.store, FIRST);
    dispatch_panics(&fx.store, FOLLOW_UP);
    fx.store.dispatch(FOLLOW_UP);

    assert_eq!(
        seen(&fx),
        vec![10_000, 10_001, 10_003, 10_005, 10_006],
        "跨两轮中断后只按原序转出一次（无重复、无乱序）"
    );
    assert_eq!(calls(&fx), 7, "7 条各进解释器一次（含两次被中断的）");

    let report = drained(fx.store.close_wait_with_report(TIMEOUT));
    assert_eq!(report.pending_effects.effects, 0);
    assert!(report.pending_effects.segments.is_empty());
}

/// ⑤ fan-out = 0：无效果 ⇒ 不产段、无中断、报告 0 段（不得凭空造段身份）。
#[test]
fn zero_effect_action_reports_no_segment() {
    let fx = fixture(0, &[]);
    fx.store.dispatch(FIRST);
    fx.store.dispatch(FOLLOW_UP);
    assert!(seen(&fx).is_empty());
    assert_eq!(calls(&fx), 0);

    let report = drained(fx.store.close_wait_with_report(TIMEOUT));
    assert_eq!(report.pending_effects.effects, 0);
    assert!(report.pending_effects.segments.is_empty(), "零效果不得报段");
    assert!(report.interrupted_effect.is_none());
}

/// ⑥ fan-out = 1：唯一一条被中断 ⇒ 后缀为空；空壳段**不得**报成 0 条段的身份，
///    且续转不得重试被中断那条。
#[test]
fn single_effect_interruption_leaves_an_unreported_shell_and_no_retry() {
    let fx = fixture(1, &[0]);
    dispatch_panics(&fx.store, FIRST);
    assert!(seen(&fx).is_empty());
    assert_eq!(calls(&fx), 1);

    // 续转驱动拍只摘掉空壳段：宿主调用数不变（被中断条绝不重试）。
    fx.store.dispatch(FOLLOW_UP);
    assert!(seen(&fx).is_empty(), "空壳段无条目可续转");
    assert_eq!(calls(&fx), 1, "空壳段不得触发任何宿主调用");

    let report = drained(fx.store.close_wait_with_report(TIMEOUT));
    assert_eq!(report.pending_effects.effects, 0);
    assert!(
        report.pending_effects.segments.is_empty(),
        "空壳段没有身份可报（skip 分支）"
    );
    assert_eq!(report.interrupted_effect.expect("中断归属").effect_index, 0);
}

/// ⑦ close/report 准确性（续转在前）：报告的是**续转后**的剩余（0），闭门后
///    再 dispatch 是 no-op，不得偷偷续转任何东西。
#[test]
fn close_after_resume_reports_zero_remaining_and_closed_store_cannot_resume() {
    let fx = fixture(5, &[2]);
    dispatch_panics(&fx.store, FIRST);
    fx.store.dispatch(FOLLOW_UP);

    let report = drained(fx.store.close_wait_with_report(TIMEOUT));
    assert_eq!(report.pending_effects.effects, 0);
    assert!(report.pending_effects.segments.is_empty());
    assert_eq!(calls(&fx), 5);

    // 闭门后准入拒绝（no-op 并计数）：不得复活已空的后缀。
    fx.store.dispatch(FOLLOW_UP);
    assert_eq!(calls(&fx), 5, "闭门后 dispatch 不得跑宿主效果代码");
    let again = drained(fx.store.close_wait_with_report(TIMEOUT));
    assert_eq!(again.pending_effects, report.pending_effects);
}

/// ⑧ close/report 准确性（续转在后=不可达）：已闭门后 dispatch 是 no-op ⇒
///    续转路径**必须**在 close 前完成；报告如实给出留存后缀，不自动重试。
#[test]
fn close_before_resume_reports_the_suffix_and_forecloses_resume() {
    let fx = fixture(5, &[2]);
    dispatch_panics(&fx.store, FIRST);

    let report = drained(fx.store.close_wait_with_report(TIMEOUT));
    assert_eq!(report.pending_effects.effects, 2);
    assert_eq!(
        report.pending_effects.segments,
        vec![PendingSegmentSummary {
            origin_action_seq: 0,
            next_effect_index: 3,
            effects: 2,
        }]
    );

    fx.store.dispatch(FOLLOW_UP);
    assert_eq!(calls(&fx), 3, "闭门后不得自动重试/续转");
    assert_eq!(seen(&fx), vec![10_000, 10_001]);

    let again = drained(fx.store.close_wait_with_report(TIMEOUT));
    assert_eq!(
        again.pending_effects, report.pending_effects,
        "不得闭门后偷偷续转：留存后缀原样不动"
    );
}
