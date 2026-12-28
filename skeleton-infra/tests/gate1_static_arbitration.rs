#![cfg(feature = "class-basin")]

//! #363 Rev.2 Gate 1：现有静态二维调度实现的契约交错测试（纯测试侧）。
//!
//! 全部走公开 API（真实 OS worker），不触碰产品调度逻辑。确定性来源：
//! - 唯一 worker（`worker_count(1)`）时 claim 顺序 = 执行顺序，逐条可断言；
//! - 「闸门阻塞任务」占住唯一 worker → 主线程在静态状态下填入各层/各类任务 →
//!   放行；放行后的 claim 序列由 `claim_locked` 在固定状态下唯一决定（零 sleep
//!   依赖）；
//! - `t_limit` 的 16-pop 摊销检查用注入 `BasinClock` 假时钟推进，无真实等待；
//! - 全部等待均为事件驱动 + 有界超时（超时即红）。
//!
//! 覆盖 #363 Rev.2 §8 第 1–5 条：静态不变量、仲裁顺序（floor 开/关两组）、粘滞
//! q/t 边界、取消与账本守恒（含 WorkerExitGuard 公开可达路径）、公平兜底成本
//! 结构报告（只打印数字与断言正确性，无 ns 硬门）。
//!
//! 闸门 panic 安全：测试线程若在 release 前断言失败 panic，`Hold.release` 的
//! tx 随 unwind drop，被阻塞的 job 从 `recv()` 恢复并完成，worker 绝不悬挂。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use skeleton_infra::tiered_basin::{
    BasinClock, CancelToken, ClassId, CloseMode, ClosePoolPolicy, Executor, ExecutorBuilder,
    StickyMode, SubmitErrorKind, SubmitItem, SubmitOptions, TaskExit, TaskOutcome,
};

/// 永不触发的粘滞时间片（测试墙钟内不可能到达）。
const LONG: Duration = Duration::from_secs(3600);
/// 有界等待上限：任何事件等待超此即红。
const BOUND_SECS: u64 = 20;

type Log = Arc<Mutex<Vec<u32>>>;
type Ran = Arc<AtomicUsize>;

fn opts(tier: u8, cid: ClassId, cancellable: bool) -> SubmitOptions {
    SubmitOptions {
        weight_tier: tier,
        class_id: cid,
        cancellable,
    }
}

fn push(log: &Log, id: u32) {
    log.lock().expect("log lock").push(id);
}

fn log_snapshot(log: &Log) -> Vec<u32> {
    log.lock().expect("log lock").clone()
}

fn ran_count(ran: &Ran) -> usize {
    ran.load(Ordering::SeqCst)
}

/// 事件驱动有界等待（超时即红，禁裸 sleep 定窗断言）。
fn wait_until(what: &str, mut pred: impl FnMut() -> bool) {
    let start = Instant::now();
    while !pred() {
        assert!(
            start.elapsed() < Duration::from_secs(BOUND_SECS),
            "timeout waiting for: {what}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn bounded(q: u32) -> StickyMode {
    StickyMode::BoundedStickyImmersion {
        max_batch_q: q,
        max_slice_t: LONG,
    }
}

fn exec(k: u32, w: u8, workers: usize, sticky: StickyMode, cap: Option<u64>) -> Executor {
    ExecutorBuilder::with_shape(k, w)
        .sticky_mode(sticky)
        .fairness_dispatch_cap(cap)
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(workers)
        .build()
        .expect("executor config valid")
}

fn exec_floor(
    k: u32,
    w: u8,
    workers: usize,
    sticky: StickyMode,
    cap: Option<u64>,
    groups: Vec<u8>,
) -> Executor {
    ExecutorBuilder::with_shape(k, w)
        .sticky_mode(sticky)
        .fairness_dispatch_cap(cap)
        .min_active_floor(groups)
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(workers)
        .build()
        .expect("floor executor config valid")
}

/// 闸门阻塞任务：job 先登记 entered，再阻塞在通道上；`release()`（或测试线程
/// panic 使 tx 随 unwind drop）后 job 记日志并完成。
struct Hold {
    entered: Arc<AtomicUsize>,
    release: Sender<()>,
}

impl Hold {
    fn release(self) {
        let _ = self.release.send(());
    }
    fn entered(&self) -> bool {
        self.entered.load(Ordering::SeqCst) > 0
    }
}

#[allow(clippy::type_complexity)] // 闸门+任务对：闭包为 impl Trait 无法具名，复杂度是构造需要不是坏味道
fn hold_item(
    log: &Log,
    id: u32,
    cid: ClassId,
    tier: u8,
) -> (
    Hold,
    SubmitItem<usize, impl FnOnce(CancelToken, usize) -> TaskExit<()>>,
) {
    let entered = Arc::new(AtomicUsize::new(0));
    let (tx, rx): (Sender<()>, Receiver<()>) = channel();
    let e = Arc::clone(&entered);
    let l = Arc::clone(log);
    let job = move |_tok: CancelToken, _h: usize| {
        e.fetch_add(1, Ordering::SeqCst);
        let _ = rx.recv();
        push(&l, id);
        TaskExit::Completed(())
    };
    (
        Hold {
            entered,
            release: tx,
        },
        SubmitItem {
            options: opts(tier, cid, false),
            handle: 0usize,
            job,
        },
    )
}

/// 普通任务：执行即记日志。
fn plain_item(
    log: &Log,
    id: u32,
    cid: ClassId,
    tier: u8,
) -> SubmitItem<usize, impl FnOnce(CancelToken, usize) -> TaskExit<()>> {
    let l = Arc::clone(log);
    SubmitItem {
        options: opts(tier, cid, false),
        handle: id as usize,
        job: move |_tok, _h| {
            push(&l, id);
            TaskExit::Completed(())
        },
    }
}

/// 计数任务：执行即记日志 + 计数（用于「闭包执行次数 == 0」断言）。
fn counted_item(
    log: &Log,
    ran: &Ran,
    id: u32,
    cid: ClassId,
    tier: u8,
    cancellable: bool,
) -> SubmitItem<usize, impl FnOnce(CancelToken, usize) -> TaskExit<()>> {
    let l = Arc::clone(log);
    let r = Arc::clone(ran);
    SubmitItem {
        options: opts(tier, cid, cancellable),
        handle: id as usize,
        job: move |_tok, _h| {
            r.fetch_add(1, Ordering::SeqCst);
            push(&l, id);
            TaskExit::Completed(())
        },
    }
}

// ---------------------------------------------------------------------------
// §8.1 静态不变量：盆内 FIFO、自然重选最高层、跨执行器串号拒绝
// ---------------------------------------------------------------------------

/// 唯一 worker + 闸门：同盆任务严格按提交序消费（盆内 FIFO）；粘滞盆吃空后自然
/// 重选命中全局最高非空层（weight_tier 优先）。
#[test]
fn g1_01_bucket_fifo_and_highest_tier_reselect() {
    // 盆内 FIFO：闸门与填充同桶 (tier0, class0)，执行序 = 提交序。
    let log = Log::default();
    let ex = exec(4, 3, 1, bounded(u32::MAX), None);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("gate task claimed", || gate.entered());
    for i in 1..=6u32 {
        let it = plain_item(&log, i, ex.class_id(0).expect("c0"), 0);
        let _ = ex.submit(it).expect("fifo submit");
    }
    gate.release();
    wait_until("fifo all done", || log_snapshot(&log).len() >= 7);
    assert_eq!(
        log_snapshot(&log),
        vec![100, 1, 2, 3, 4, 5, 6],
        "同盆必须严格 FIFO"
    );
    let r = ex.join();
    assert_eq!(r.completed_total, 7);

    // 自然重选：粘滞盆 (0,0) 吃空后，下一 claim 命中最高非空层 (t2) 而非同层低盆。
    let log = Log::default();
    let ex = exec(4, 3, 1, bounded(u32::MAX), None);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("gate task claimed", || gate.entered());
    let low = plain_item(&log, 1, ex.class_id(1).expect("c1"), 0);
    let high = plain_item(&log, 2, ex.class_id(2).expect("c2"), 2);
    let _ = ex.submit(low).expect("low submit");
    let _ = ex.submit(high).expect("high submit");
    gate.release();
    wait_until("tier all done", || log_snapshot(&log).len() >= 3);
    assert_eq!(
        log_snapshot(&log),
        vec![100, 2, 1],
        "粘滞盆吃空后必须先服务最高非空层"
    );
    let r = ex.join();
    assert_eq!(r.completed_total, 3);
}

/// `ClassId` 跨执行器串号必须被拒绝（ForeignClassRegistry），且拒绝不消费闭包
/// （原封退回后可在正确执行器上重新提交并执行）；tier/slot 越界同理精确报错。
#[test]
fn g1_02_foreign_registry_and_invalid_submit_conservation() {
    let exa = exec(2, 2, 1, StickyMode::StickyFIFO, None);
    let exb = exec(2, 2, 1, StickyMode::StickyFIFO, None);
    let ran = Ran::default();
    let log = Log::default();
    let item = counted_item(&log, &ran, 1, exa.class_id(0).expect("a.c0"), 0, false);

    let err = exb.submit(item).expect_err("cross-registry must reject");
    assert_eq!(*err.kind(), SubmitErrorKind::ForeignClassRegistry);
    let item = err.into_item();
    assert_eq!(ran_count(&ran), 0, "拒绝路径绝不执行闭包");

    // 原封退回后重投正确执行器：闭包未被消费，可执行。
    let h = exa.submit(item).expect("resubmit ok");
    wait_until("resubmitted task done", || ran_count(&ran) >= 1);
    assert_eq!(h.outcome(), Some(TaskOutcome::Completed));

    // tier 越界（w=2 传 2）。InvalidTier 公开可达；InvalidClass 不可公开构造（ClassRegistry::id 越界即拒、
    // ClassId.slot 为 pub(crate)，tag 校验又先行）——见审计报告纵深防御条目。
    let err = exa
        .submit(plain_item(&log, 2, exa.class_id(0).expect("c0"), 2))
        .expect_err("tier out of range");
    assert_eq!(
        *err.kind(),
        SubmitErrorKind::InvalidTier { got: 2, max_w: 2 }
    );
    let _ = err.into_item();

    let ra = exa.join();
    let rb = exb.join();
    assert_eq!(ra.completed_total, 1, "仅重投的 1 个任务执行");
    assert_eq!(rb.completed_total, 0, "串号执行器零任务");
}

// ---------------------------------------------------------------------------
// §8.2 公平 cap 到期优先于低层 sticky（floor 关闭组）
// ---------------------------------------------------------------------------

/// 公平 cap 到期：全局最老 Ready 任务优先于粘滞盆内更新的任务。
/// cap=Some(1) 与 cap=None 同输入对照：放行后第一 pop 分别为 O1 / S1，判别
/// 「步骤 0 到期抽样」与「纯粘滞」两条路径。
#[test]
fn g1_03_fairness_cap_due_beats_sticky_global_oldest() {
    // cap=Some(1)：闸门任务占住 worker（普通 claim 使 since_last_floor_pop=1），
    // 放行后第一 claim 步骤 0 到期 → 全局最老 O1(class1) 胜过粘滞盆 S1(class0)。
    let log = Log::default();
    let ex = exec(4, 4, 1, bounded(u32::MAX), Some(1));
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("gate task claimed", || gate.entered());
    // O1 先提交（seq 更小，全局更老）、S1 后提交但位于粘滞盆。
    let older = plain_item(&log, 1, ex.class_id(1).expect("c1"), 0);
    let sticky = plain_item(&log, 2, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(older).expect("older submit");
    let _ = ex.submit(sticky).expect("sticky submit");
    gate.release();
    wait_until("cap due all done", || log_snapshot(&log).len() >= 3);
    assert_eq!(
        log_snapshot(&log),
        vec![100, 1, 2],
        "cap 到期必须先弹全局最老 O1，再自然重选弹粘滞盆 S1"
    );
    let r = ex.join();
    assert_eq!(r.completed_total, 3);

    // 对照 cap=None：无步骤 0 → 粘滞盆 S1 先弹，O1 在自然重选时才被服务。
    let log = Log::default();
    let ex = exec(4, 4, 1, bounded(u32::MAX), None);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("gate task claimed", || gate.entered());
    let older = plain_item(&log, 1, ex.class_id(1).expect("c1"), 0);
    let sticky = plain_item(&log, 2, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(older).expect("older submit");
    let _ = ex.submit(sticky).expect("sticky submit");
    gate.release();
    wait_until("plain sticky all done", || log_snapshot(&log).len() >= 3);
    assert_eq!(
        log_snapshot(&log),
        vec![100, 2, 1],
        "无 cap 时粘滞优先：S1 先于更老的 O1"
    );
    let r = ex.join();
    assert_eq!(r.completed_total, 3);
}

// ---------------------------------------------------------------------------
// §8.3 粘滞与 q/t 边界：q_limit 精确条数、高层新任务不抢占未到期粘滞
// ---------------------------------------------------------------------------

/// 粘滞未到期不被高层新任务打断；q_limit 精确耗尽后的下一次 claim 才重选最高层。
/// 闸门 claim 已消耗 1 个粘滞名额（consumed_in_sticky=1），故放行后恰再消费
/// `q_limit - 1` 条粘滞盆任务即重选。q=3 与 q=2 双执行器对照精确条数。
#[test]
fn g1_04_sticky_exact_q_limit_then_reselect() {
    // q=3：放行后 S1、S2（共 2 条，加闸门 1 条 = 3）→ 第 3 次 claim 重选弹 H1。
    let log = Log::default();
    let ex = exec(4, 4, 1, bounded(3), None);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("gate task claimed", || gate.entered());
    for i in 1..=5u32 {
        let it = plain_item(&log, i, ex.class_id(0).expect("c0"), 0);
        let _ = ex.submit(it).expect("sticky fill");
    }
    let high = plain_item(&log, 9, ex.class_id(2).expect("c2"), 2);
    let low = plain_item(&log, 8, ex.class_id(1).expect("c1"), 0);
    let _ = ex.submit(high).expect("high submit");
    let _ = ex.submit(low).expect("low submit");
    gate.release();
    wait_until("q3 all done", || log_snapshot(&log).len() >= 8);
    assert_eq!(
        log_snapshot(&log),
        vec![100, 1, 2, 9, 3, 4, 5, 8],
        "q=3：闸门+2 条粘滞后精确重选 H1；H1 后回最高非空层继续清粘滞盆，\
         粘滞盆再满额后 limit_hit 轮转到 L1，最后收尾 S5"
    );
    let r = ex.join();
    assert_eq!(r.completed_total, 8);

    // q=2：闸门+1 条粘滞（S1）→ 第 2 次 claim 重选 H1；随后粘滞盆回填
    // S2、S3 后再次到期 → 轮转 L1 → S4 → S5。高层 H1 在粘滞未到期时绝不抢占。
    let log = Log::default();
    let ex = exec(4, 4, 1, bounded(2), None);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("gate task claimed q2", || gate.entered());
    for i in 1..=5u32 {
        let it = plain_item(&log, i, ex.class_id(0).expect("c0"), 0);
        let _ = ex.submit(it).expect("sticky fill q2");
    }
    let high = plain_item(&log, 9, ex.class_id(2).expect("c2"), 2);
    let low = plain_item(&log, 8, ex.class_id(1).expect("c1"), 0);
    let _ = ex.submit(high).expect("high submit q2");
    let _ = ex.submit(low).expect("low submit q2");
    gate.release();
    wait_until("q2 all done", || log_snapshot(&log).len() >= 8);
    assert_eq!(
        log_snapshot(&log),
        vec![100, 1, 9, 2, 3, 8, 4, 5],
        "q=2：闸门+1 条粘滞后精确重选 H1"
    );
    let r = ex.join();
    assert_eq!(r.completed_total, 8);
}

/// t_limit 每 16 次 pop 摊销检查（STICKY_CLOCK_CHECK_POPS=16）：注入假时钟把
/// 「粘滞开始」后的时刻推进到超限，放行后第 16 次 sticky claim 恰好触发重选。
#[test]
fn g1_05_t_limit_16_pop_amortized_fake_clock() {
    #[derive(Clone)]
    struct FakeClock(Arc<Mutex<Instant>>);
    impl BasinClock for FakeClock {
        fn now(&self) -> Instant {
            *self.0.lock().expect("clock lock")
        }
    }

    let base = Instant::now();
    let clock = FakeClock(Arc::new(Mutex::new(base)));
    let log = Log::default();
    let sticky = StickyMode::BoundedStickyImmersion {
        max_batch_q: u32::MAX,
        max_slice_t: Duration::from_millis(1),
    };
    let ex = ExecutorBuilder::with_shape(4, 4)
        .sticky_mode(sticky)
        .fairness_dispatch_cap(None)
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(1)
        .with_clock(clock.clone())
        .build()
        .expect("clock executor valid");
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("gate task claimed t", || gate.entered());
    for i in 1..=20u32 {
        let it = plain_item(&log, i, ex.class_id(0).expect("c0"), 0);
        let _ = ex.submit(it).expect("t fill");
    }
    let high = plain_item(&log, 99, ex.class_id(2).expect("c2"), 2);
    let _ = ex.submit(high).expect("t high submit");

    // 时钟推进发生在放行前：闸门 claim 已把 sticky_started_at 定格在 base。
    *clock.0.lock().expect("clock lock") = base + Duration::from_secs(10);
    gate.release();
    wait_until("t_limit all done", || log_snapshot(&log).len() >= 22);
    let mut expected = vec![100u32];
    expected.extend(1..=15u32);
    expected.push(99);
    expected.extend(16..=20u32);
    assert_eq!(
        log_snapshot(&log),
        expected,
        "第 16 次 sticky pop 摊销读钟恰好触发重选：先弹 15 条，第 16 次弹 H1"
    );
    let r = ex.join();
    assert_eq!(r.completed_total, 22);
}

// ---------------------------------------------------------------------------
// §8.2b floor 开启组：cap → Min-Active Floor → sticky 三者优先级可区分
// ---------------------------------------------------------------------------

/// floor 覆盖粘滞与重量层（2 worker；另一 worker 被闸门钉死保证单认领者）：
/// 放行后第一 claim 是 floor 保底的更老低层任务 L_old，而非粘滞盆内的高层
/// H_sticky；floor 关闭对照则相反。
#[test]
fn g1_06_floor_overrides_sticky_and_weight_tier() {
    let run = |floor_on: bool| {
        let log = Log::default();
        let ex = if floor_on {
            exec_floor(2, 4, 2, bounded(u32::MAX), None, vec![0, 1])
        } else {
            exec(2, 4, 2, bounded(u32::MAX), None)
        };
        let c_heavy = ex.class_id(1).expect("c1");
        let c_light = ex.class_id(0).expect("c0");
        let (ga, ia) = hold_item(&log, 100, c_heavy, 3);
        let (gb, ib) = hold_item(&log, 101, c_heavy, 3);
        let _ = ex.submit(ia).expect("A1 submit");
        let _ = ex.submit(ib).expect("A2 submit");
        wait_until("both workers occupied", || ga.entered() && gb.entered());
        // 填充：L_old 更老但低层低组；H_sticky 更新但位于粘滞盆（高层重活）。
        let l_old = plain_item(&log, 1, c_light, 0);
        let h_sticky = plain_item(&log, 2, c_heavy, 3);
        let _ = ex.submit(l_old).expect("L submit");
        let _ = ex.submit(h_sticky).expect("H submit");

        ga.release();
        wait_until("first discriminating claim done", || {
            log_snapshot(&log).len() >= 2
        });
        let prefix = log_snapshot(&log);
        assert_eq!(prefix[0], 100, "A1 先完成");
        if floor_on {
            assert_eq!(
                prefix[1], 1,
                "floor 开：更老低组 L_old 胜过粘滞盆高层 H_sticky"
            );
        } else {
            assert_eq!(prefix[1], 2, "floor 关：粘滞盆高层 H_sticky 先于更老 L_old");
        }

        gb.release();
        wait_until("floor all done", || log_snapshot(&log).len() >= 4);
        let mut got = log_snapshot(&log);
        got.sort_unstable();
        assert_eq!(got, vec![1, 2, 100, 101], "全部任务守恒完成");
        let r = ex.join();
        assert_eq!(r.completed_total, 4);
    };
    run(true);
    run(false);
}

/// cap 到期 > floor：全局最老任务即便位于「在途非零」的保底组（floor 分支会跳过
/// 它）也必须被步骤 0 抽样弹走；cap=None 对照则由 floor 跳过在途组改弹轻组。
#[test]
fn g1_07_cap_due_reaches_active_floor_group_beats_floor() {
    let run = |cap: Option<u64>| {
        let log = Log::default();
        let ex = exec_floor(2, 4, 2, bounded(u32::MAX), cap, vec![0, 1]);
        let c_heavy = ex.class_id(1).expect("c1");
        let c_light = ex.class_id(0).expect("c0");
        let (ga, ia) = hold_item(&log, 100, c_heavy, 3);
        let (gb, ib) = hold_item(&log, 101, c_heavy, 3);
        let _ = ex.submit(ia).expect("A1 submit");
        let _ = ex.submit(ib).expect("A2 submit");
        wait_until("both workers occupied cap", || ga.entered() && gb.entered());
        // H_old 全局最老但在重组（该组仍有 A2 在途）；L_new 更新但在零在途轻组。
        let h_old = plain_item(&log, 1, c_heavy, 3);
        let l_new = plain_item(&log, 2, c_light, 0);
        let _ = ex.submit(h_old).expect("H_old submit");
        let _ = ex.submit(l_new).expect("L_new submit");

        ga.release();
        wait_until("cap discriminating claim done", || {
            log_snapshot(&log).len() >= 2
        });
        let prefix = log_snapshot(&log);
        assert_eq!(prefix[0], 100, "A1 先完成");
        match cap {
            Some(2) => assert_eq!(
                prefix[1], 1,
                "cap 到期：步骤 0 无视在途组，全局最老 H_old 胜过 floor 候选 L_new"
            ),
            _ => assert_eq!(
                prefix[1], 2,
                "cap=None：floor 跳过在途重组，改弹零在途轻组 L_new"
            ),
        }

        gb.release();
        wait_until("cap floor all done", || log_snapshot(&log).len() >= 4);
        let mut got = log_snapshot(&log);
        got.sort_unstable();
        assert_eq!(got, vec![1, 2, 100, 101], "全部任务守恒完成");
        let r = ex.join();
        assert_eq!(r.completed_total, 4);
    };
    run(Some(2));
    run(None);
}

// ---------------------------------------------------------------------------
// §8.4 取消与账本守恒
// ---------------------------------------------------------------------------

/// 入队后、领取前取消：pop 后转 `CancelledBeforeStart`，闭包执行次数为 0；
/// 非 cancellable 对照 `request_cancel` 恒 false 且正常执行；任务守恒不丢。
#[test]
fn g1_08_cancel_before_start_zero_closure_runs() {
    let log = Log::default();
    let ex = exec(4, 2, 1, StickyMode::StickyFIFO, None);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("gate task claimed cancel", || gate.entered());

    let ran1 = Ran::default();
    let ran2 = Ran::default();
    let t1 = counted_item(&log, &ran1, 1, ex.class_id(1).expect("c1"), 0, true);
    let t2 = counted_item(&log, &ran2, 2, ex.class_id(1).expect("c1"), 0, false);
    let h1 = ex.submit(t1).expect("t1 submit");
    let h2 = ex.submit(t2).expect("t2 submit");
    assert!(h1.request_cancel(), "cancellable 任务必须接受取消请求");
    assert!(
        !h2.request_cancel(),
        "非 cancellable 任务 request_cancel 恒 false"
    );

    gate.release();
    wait_until("cancel scenario done", || log_snapshot(&log).len() >= 2);
    assert_eq!(log_snapshot(&log), vec![100, 2], "被取消任务绝不记执行日志");
    assert_eq!(ran_count(&ran1), 0, "未开始取消：闭包执行次数必须为 0");
    assert_eq!(ran_count(&ran2), 1);
    assert_eq!(h1.outcome(), Some(TaskOutcome::CancelledBeforeStart));
    assert_eq!(h2.outcome(), Some(TaskOutcome::Completed));
    let r = ex.join();
    assert_eq!(r.cancelled_before_start_total, 1);
    assert_eq!(r.completed_total, 2, "守恒：闸门+T2，被取消 T1 不计完成");
    assert_eq!(r.workers_joined, 1);
}

/// `close(Drain)` 排空全部已入队任务；`close(Cancel)` 只摘除 cancellable 未开始
/// 任务（立即落 `CancelledBeforeStart`）、不可取消任务继续执行；panic 由
/// `catch_unwind` 截停落 `Panicked`，账本守恒（pending/running 归零、floor 在途
/// 组计数归零、无死锁）。
#[test]
fn g1_09_close_drain_cancel_panic_conservation() {
    // Drain（floor 开启）：闸门 + 排空期间入队的 3 个任务全部完成；floor 统计
    // floor_claims == 4（单 worker 认领时各组在途恒零，逐次保底）且归零守恒。
    let log = Log::default();
    let ex = exec_floor(4, 2, 1, bounded(u32::MAX), None, vec![0, 0, 1, 1]);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("drain gate claimed", || gate.entered());
    for i in 1..=3u32 {
        let it = plain_item(&log, i, ex.class_id(2).expect("c2"), 1);
        let _ = ex.submit(it).expect("drain fill");
    }
    assert!(ex.close(CloseMode::Drain), "首次 close(Drain) 必须成功");
    assert!(!ex.close(CloseMode::Drain), "重复 close 幂等返回 false");
    gate.release();
    wait_until("drain all done", || log_snapshot(&log).len() >= 4);
    assert_eq!(
        log_snapshot(&log),
        vec![100, 1, 2, 3],
        "Drain 保留并执行全部"
    );
    let stats = ex.min_active_floor_stats().expect("floor enabled");
    assert_eq!(stats.floor_claims, 4, "单 worker floor 场景逐 claim 保底");
    assert_eq!(
        stats.active_by_group,
        vec![0, 0],
        "全部结算后在途组计数归零"
    );
    let r = ex.join();
    assert_eq!(r.completed_total, 4);
    assert_eq!(r.cancelled_before_start_total, 0);

    // Cancel：仅摘除 cancellable 未开始任务；不可取消任务照常执行。
    let log = Log::default();
    let ex = exec(4, 2, 1, StickyMode::StickyFIFO, None);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("cancel close gate claimed", || gate.entered());
    let log_for_c1 = Arc::clone(&log);
    let item_c1 = SubmitItem {
        options: opts(0, ex.class_id(1).expect("c1"), true),
        handle: 1usize,
        job: move |_tok, _h| {
            push(&log_for_c1, 1);
            TaskExit::Completed(())
        },
    };
    let h_c1 = ex.submit(item_c1).expect("c1 submit");
    let k2 = plain_item(&log, 2, ex.class_id(1).expect("c1"), 0);
    let _ = ex.submit(k2).expect("k2 submit");
    assert!(ex.close(CloseMode::Cancel), "首次 close(Cancel) 必须成功");
    assert!(!ex.close(CloseMode::Cancel), "重复 close 幂等返回 false");
    assert_eq!(
        h_c1.outcome(),
        Some(TaskOutcome::CancelledBeforeStart),
        "close(Cancel) 立即结算排队中的 cancellable 任务"
    );
    gate.release();
    wait_until("cancel close done", || log_snapshot(&log).len() >= 2);
    assert_eq!(log_snapshot(&log), vec![100, 2], "不可取消任务照常执行");
    let r = ex.join();
    assert_eq!(r.cancelled_before_start_total, 1);
    assert_eq!(r.completed_total, 2);

    // panic 守恒：闭包 panic 被 catch_unwind 截停落 Panicked，后续任务不受影响。
    let log = Log::default();
    let ex = exec(2, 2, 1, StickyMode::StickyFIFO, None);
    let p1 = ex
        .submit(SubmitItem {
            options: opts(0, ex.class_id(0).expect("c0"), false),
            handle: 1usize,
            job: move |_tok: CancelToken, _h: usize| -> TaskExit<()> {
                panic!("intentional gate1 panic probe");
            },
        })
        .expect("p1 submit");
    let p2 = plain_item(&log, 2, ex.class_id(1).expect("c1"), 0);
    let _ = ex.submit(p2).expect("p2 submit");
    wait_until("p2 done after p1 panic", || !log_snapshot(&log).is_empty());
    assert_eq!(
        log_snapshot(&log),
        vec![2],
        "panic 任务不记日志，后续任务正常"
    );
    assert_eq!(p1.outcome(), Some(TaskOutcome::Panicked));
    let r = ex.join();
    assert_eq!(r.panicked_total, 1);
    assert_eq!(r.completed_total, 1);
    assert_eq!(r.workers_joined, 1, "panic 不带走 worker 线程");
}

/// 运行中协作取消：闭包启动后检查令牌返回 `TaskExit::Cancelled` →
/// `CancelledCooperative`。
#[test]
fn g1_10_cooperative_cancel_midrun() {
    let log = Log::default();
    let ex = exec(2, 2, 1, StickyMode::StickyFIFO, None);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("coop gate claimed", || gate.entered());

    let entered = Arc::new(AtomicUsize::new(0));
    let (tx, rx) = channel::<()>();
    let e = Arc::clone(&entered);
    let job = move |tok: CancelToken, _h: usize| {
        e.fetch_add(1, Ordering::SeqCst);
        let _ = rx.recv();
        if tok.is_cancelled() {
            TaskExit::Cancelled
        } else {
            push(&log, 1);
            TaskExit::Completed(())
        }
    };
    let h = ex
        .submit(SubmitItem {
            options: opts(0, ex.class_id(1).expect("c1"), true),
            handle: 1usize,
            job,
        })
        .expect("coop submit");

    gate.release();
    wait_until("coop task started", || entered.load(Ordering::SeqCst) > 0);
    assert!(h.request_cancel(), "运行中任务可请求协作取消");
    let _ = tx.send(());
    wait_until("coop outcome", || h.outcome().is_some());
    assert_eq!(h.outcome(), Some(TaskOutcome::CancelledCooperative));
    let r = ex.join();
    assert_eq!(r.cancelled_coop_total, 1);
    assert_eq!(r.completed_total, 1);
}

/// WorkerExitGuard 公开可达路径：未开始任务的闭包（持有 panic 型 Drop 句柄）在
/// 「取消即弃」路径上析构 panic → worker 线程意外退出 → inflight 任务与孤儿队列
/// 任务均被兜底写 `WorkerExit`，executor 仍可 join、账本守恒（闭包零执行）。
#[test]
fn g1_11_worker_exit_guard_public_reachability() {
    struct PanicOnDrop(u32);
    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            if self.0 == 42 {
                panic!("intentional drop panic (worker-exit trigger)");
            }
        }
    }

    let log = Log::default();
    let ex = exec(4, 2, 1, StickyMode::StickyFIFO, None);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("exit gate claimed", || gate.entered());

    let ran1 = Ran::default();
    let ran_in_job = Arc::clone(&ran1);
    let h1 = ex
        .submit(SubmitItem {
            options: opts(0, ex.class_id(1).expect("c1"), true),
            handle: PanicOnDrop(42),
            job: move |_tok: CancelToken, _h: PanicOnDrop| {
                ran_in_job.fetch_add(1, Ordering::SeqCst);
                TaskExit::Completed(())
            },
        })
        .expect("t1 submit");
    let ran2 = Ran::default();
    let t2 = counted_item(&log, &ran2, 2, ex.class_id(1).expect("c1"), 0, true);
    let h2 = ex.submit(t2).expect("t2 submit");
    assert!(h1.request_cancel());

    gate.release();
    wait_until("worker exit outcomes", || {
        h1.outcome().is_some() && h2.outcome().is_some()
    });
    assert_eq!(
        h1.outcome(),
        Some(TaskOutcome::WorkerExit),
        "取消即弃路径先 drop 闭包（panic）后写终态，WorkerExitGuard 兜底接管"
    );
    assert_eq!(
        h2.outcome(),
        Some(TaskOutcome::WorkerExit),
        "孤儿队列任务兜底"
    );
    assert_eq!(ran_count(&ran1), 0, "闭包零执行");
    assert_eq!(ran_count(&ran2), 0, "孤儿任务闭包零执行");
    assert_eq!(log_snapshot(&log), vec![100]);
    let r = ex.join();
    assert_eq!(r.worker_exit_total, 2);
    assert_eq!(r.workers_joined, 1, "意外退出 worker 也计入 join");
}

// ---------------------------------------------------------------------------
// §8.5 公平兜底成本结构测量（只报告数字 + 正确性断言，无 ns 硬门）
// ---------------------------------------------------------------------------

/// O(N_tiers × N_classes) = 8×64 规模下的结构关系测量：
/// 1. cap=Some(1)（几乎每次认领做全局最老 O(W·K) 扫描）vs cap=None（零扫描）
///    的静态吞吐对照——只打印 ns/op 与比值，不断言绝对耗时；
/// 2. floor 开启 + 单 worker：floor_claims == 认领总数（每个非空 claim 必经保底
///    分支），执行序 = 全局入队序（保底按 min enqueue_seq 选桶）。
#[test]
fn g1_12_fairness_floor_cost_structure_report() {
    const K: u32 = 64;
    const W: u8 = 8;
    const M: usize = 512;

    let timed_run = |cap: Option<u64>| -> (Duration, u64) {
        let log = Log::default();
        let ex = exec(K, W, 4, bounded(u32::MAX), cap);
        let start = Instant::now();
        for i in 0..M {
            let it = plain_item(
                &log,
                i as u32,
                ex.class_id(i as u32 % K).expect("cid"),
                (i % 8) as u8,
            );
            let _ = ex.submit(it).expect("cost submit");
        }
        wait_until("cost run drained", || log_snapshot(&log).len() >= M);
        let dur = start.elapsed();
        let mut got = log_snapshot(&log);
        got.sort_unstable();
        let expected: Vec<u32> = (0..M as u32).collect();
        assert_eq!(got, expected, "全部任务守恒完成");
        let r = ex.join();
        assert_eq!(r.completed_total, M as u64);
        assert_eq!(r.panicked_total, 0);
        (dur, r.completed_total)
    };

    let (dur_cap1, n_cap1) = timed_run(Some(1));
    let (dur_none, n_none) = timed_run(None);
    let per_op = |d: Duration| d.as_nanos() / M as u128;
    println!(
        "gate1 cost report: cap=Some(1) {} ms ({} ns/op, {} tasks), \
         cap=None {} ms ({} ns/op, {} tasks), ratio(x) {:.3}",
        dur_cap1.as_millis(),
        per_op(dur_cap1),
        n_cap1,
        dur_none.as_millis(),
        per_op(dur_none),
        n_none,
        per_op(dur_cap1) as f64 / per_op(dur_none).max(1) as f64,
    );

    // floor 开启 + 单 worker：闸门保证填充先于全部认领，floor 逐 claim 触发。
    let log = Log::default();
    let groups: Vec<u8> = (0..K).map(|c| (c % 8) as u8).collect();
    let ex = exec_floor(K, W, 1, bounded(u32::MAX), None, groups);
    let (gate, item) = hold_item(&log, 100, ex.class_id(0).expect("c0"), 0);
    let _ = ex.submit(item).expect("hold submit");
    wait_until("floor gate claimed", || gate.entered());
    let start = Instant::now();
    for i in 0..M {
        let it = plain_item(
            &log,
            i as u32,
            ex.class_id(i as u32 % K).expect("cid"),
            (i % 8) as u8,
        );
        let _ = ex.submit(it).expect("floor submit");
    }
    gate.release();
    wait_until("floor run drained", || log_snapshot(&log).len() > M);
    let dur_floor = start.elapsed();
    let mut expected = vec![100u32];
    expected.extend(0..M as u32);
    assert_eq!(
        log_snapshot(&log),
        expected,
        "floor + 单 worker：保底按全局最小 enqueue_seq 选桶 ⇒ 执行序 = 入队序"
    );
    let stats = ex.min_active_floor_stats().expect("floor enabled");
    assert_eq!(
        stats.floor_claims,
        (M + 1) as u64,
        "结构关系：单 worker 下每个非空 claim 都经保底分支，触发频率 = 认领数"
    );
    assert!(stats.active_by_group.iter().all(|&g| g == 0));
    let r = ex.join();
    assert_eq!(r.completed_total, (M + 1) as u64);
    println!(
        "gate1 floor report: floor_on 1-worker {} ms ({} ns/op), floor_claims={} (== claims), \
         active_by_group all zero after drain",
        dur_floor.as_millis(),
        dur_floor.as_nanos() / (M as u128 + 1),
        stats.floor_claims,
    );
}
