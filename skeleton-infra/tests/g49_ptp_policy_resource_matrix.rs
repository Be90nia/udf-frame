#![cfg(feature = "pool")]
//! G49 整改补证（issue#325）：组合层策略透传 / 资源边界 / 生命周期矩阵。
//!
//! 分工：借还时序/panic 双账本/借空降级/包装开销锚在 `tests/pooled_thread_pool.rs`
//! （含 #259 `deep_saturation_resize_caller_runs_combo`）；DiscardOldest × shutdown
//! 在 `tests/pool_reject_shutdown.rs`——本文件只补 G49 验收矩阵缺口腿：
//!
//! ① 饱和 × 四内建策略的组合面矩阵（用户函数是否执行 / 缓冲侧是否被触达 /
//!    三本账分账）；② 停机 × 策略矩阵（跟随 G47 #323 唯一表）；③ 多提交者
//!    CallerRuns 深饱和：总在用 T 峰值 > `ObjectPool.max` 是降级轴设计行为；
//!    ④ 双池 resize 两种顺序（非原子独立提交，中间态不禁）；⑤ wrapper Drop
//!    生命周期（在途 + 排队闭包持池 Arc，最后一份引用释放才析构，Drop 不 join）；
//!    ⑥ SpawnGate 失败：包装闭包原样退还、缓冲侧零触达；⑦ Abort RejectedTask
//!    持池 Arc 所有权。
//!
//! 确定性纪律：跨线程推进全部用通道/Condvar 闩；等待一律 5s 超时即红。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use skeleton_infra::objpool::{ObjectPool, ObjectPoolTuning};
use skeleton_infra::pool::{
    AbortPolicy, CallerRunsPolicy, DiscardOldestPolicy, DiscardPolicy, RejectPolicy, SpawnGate,
    ThreadPool, ThreadPoolTuning, ThreadSpawnError,
};
use skeleton_infra::pooled_thread_pool::PooledThreadPool;

/// 跨线程推进的有界上界：失效必须以此超时变红，不允许挂死。
const HANDOFF: Duration = Duration::from_secs(5);

type Gate = Arc<(Mutex<bool>, Condvar)>;

fn open(gate: &Gate) {
    let (m, cv) = &**gate;
    *m.lock().expect("gate lock poisoned") = true;
    cv.notify_all();
}

fn block(gate: &Gate) {
    let mut opened = gate.0.lock().expect("gate lock poisoned");
    while !*opened {
        opened = gate
            .1
            .wait(opened)
            .expect("gate lock poisoned (prior holder panicked)");
    }
}

fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + HANDOFF;
    while !cond() {
        assert!(std::time::Instant::now() < deadline, "{what}：5s 未满足");
        thread::sleep(Duration::from_millis(1));
    }
}

fn drain<T: Send + 'static, G: SpawnGate>(ptp: &PooledThreadPool<T, G>, what: &str) {
    ptp.threads().shutdown();
    wait_until(&format!("{what}：存活 worker 归零"), || {
        ptp.threads().metrics().workers == 0
    });
    ptp.threads().join();
}

/// 深饱和组合件：1 worker（被 blocker 占住、持宇宙唯一缓冲）+ 队列 1/1（filler
/// 占位）——此后任何 submit 必走拒绝策略。返回闸门与 filler/工厂留痕句柄。
struct Saturated {
    ptp: PooledThreadPool<Vec<u8>>,
    gate: Gate,
    filler_ran: Arc<AtomicUsize>,
    constructed: Arc<AtomicUsize>,
}

fn saturate_with(policy: Arc<dyn RejectPolicy>) -> Saturated {
    let constructed = Arc::new(AtomicUsize::new(0));
    let c2 = Arc::clone(&constructed);
    let buffers = Arc::new(ObjectPool::<Vec<u8>>::new(1, 1, move || {
        c2.fetch_add(1, Ordering::SeqCst);
        Vec::new()
    }));
    let ptp = PooledThreadPool::new(
        buffers,
        ThreadPool::with_policy(ThreadPoolTuning::new(1, 1, 1), policy),
    );
    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    {
        let g = Arc::clone(&gate);
        ptp.submit(move |_: &mut Vec<u8>| block(&g))
            .expect("blocker 提交时队列恒空必接收");
    }
    wait_until("blocker 被认领（busy==1 且宇宙件已建）", || {
        let m = ptp.threads().metrics();
        m.busy == 1 && constructed.load(Ordering::SeqCst) == 1
    });
    let filler_ran = Arc::new(AtomicUsize::new(0));
    {
        let f2 = Arc::clone(&filler_ran);
        ptp.submit(move |_: &mut Vec<u8>| {
            f2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("filler 入队");
    }
    assert_eq!(ptp.threads().metrics().queue_len, 1, "队列 1/1 占满");
    Saturated {
        ptp,
        gate,
        filler_ran,
        constructed,
    }
}

// ── ① 饱和 × 四内建策略：组合面结果矩阵 ─────────────────────────────────

#[test]
fn ptp_abort_saturation_returns_task_without_any_buffer_touch() {
    let s = saturate_with(Arc::new(AbortPolicy));
    let ran = Arc::new(AtomicUsize::new(0));
    let r2 = Arc::clone(&ran);
    let rejected = s
        .ptp
        .submit(move |_: &mut Vec<u8>| {
            r2.fetch_add(1, Ordering::SeqCst);
        })
        .expect_err("Abort 饱和退还包装闭包");
    assert!(matches!(
        rejected.cause(),
        skeleton_infra::pool::RejectCause::Policy
    ));
    drop(rejected);

    assert_eq!(ran.load(Ordering::SeqCst), 0, "Abort：用户函数不执行");
    assert_eq!(
        s.constructed.load(Ordering::SeqCst),
        1,
        "仅 blocker 的宇宙件——被拒闭包未 acquire"
    );
    let m = s.ptp.buffer_pool().metrics();
    assert_eq!(m.degraded, 0, "Abort 零触达缓冲侧");
    assert_eq!(m.core.borrowed, 1, "仅 blocker 在借");
    assert_eq!(s.ptp.threads().metrics().rejected, 1);
    open(&s.gate);
    drain(&s.ptp, "abort-saturation");
    assert_eq!(s.ptp.buffer_pool().metrics().core.borrowed, 0);
}

#[test]
fn ptp_caller_runs_saturation_executes_inline_with_degraded_buffer() {
    let s = saturate_with(Arc::new(CallerRunsPolicy));
    let ran = Arc::new(AtomicUsize::new(0));
    let r2 = Arc::clone(&ran);
    s.ptp
        .submit(move |_: &mut Vec<u8>| {
            r2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("CallerRuns 内联消化返回 Ok");

    assert_eq!(ran.load(Ordering::SeqCst), 1, "内联立即在提交线程执行");
    assert_eq!(
        s.constructed.load(Ordering::SeqCst),
        2,
        "宇宙件（blocker）+ 降级直构件（内联）各一次工厂调用"
    );
    let m = s.ptp.buffer_pool().metrics();
    assert_eq!(m.degraded, 1, "宇宙满 ⇒ 内联件降级直构（归还即销毁）");
    assert_eq!(m.core.borrowed, 1, "仅 blocker 在借——内联件已归还销毁");
    assert_eq!(s.ptp.threads().metrics().rejected, 1);
    assert_eq!(
        s.ptp.threads().metrics().completed,
        0,
        "内联不进 worker completed"
    );

    open(&s.gate);
    drain(&s.ptp, "caller-runs-saturation");
    let m = s.ptp.buffer_pool().metrics();
    assert_eq!(m.core.borrowed, 0);
    assert_eq!(
        s.ptp.threads().metrics().completed,
        2,
        "worker 侧 blocker + filler"
    );
    assert_eq!(s.filler_ran.load(Ordering::SeqCst), 1);
}

#[test]
fn ptp_discard_saturation_consumes_silently_without_execution_or_acquire() {
    let s = saturate_with(Arc::new(DiscardPolicy));
    let ran = Arc::new(AtomicUsize::new(0));
    let r2 = Arc::clone(&ran);
    let outcome = s.ptp.submit(move |_: &mut Vec<u8>| {
        r2.fetch_add(1, Ordering::SeqCst);
    });
    assert!(outcome.is_ok(), "Discard 的 Ok 不等于执行");

    assert_eq!(ran.load(Ordering::SeqCst), 0, "Discard：闭包被静默消费");
    assert_eq!(s.constructed.load(Ordering::SeqCst), 1, "未 acquire");
    assert_eq!(s.ptp.buffer_pool().metrics().degraded, 0);
    let tm = s.ptp.threads().metrics();
    assert_eq!(tm.rejected, 1);
    assert_eq!(tm.discarded, 0, "新提交被拒不计 discarded");
    open(&s.gate);
    drain(&s.ptp, "discard-saturation");
}

#[test]
fn ptp_discard_oldest_saturation_replaces_queued_closure_without_acquire() {
    let s = saturate_with(Arc::new(DiscardOldestPolicy));
    let ran = Arc::new(AtomicUsize::new(0));
    let r2 = Arc::clone(&ran);
    s.ptp
        .submit(move |_: &mut Vec<u8>| {
            r2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("DiscardOldest 换血入队返回 Ok");

    let tm = s.ptp.threads().metrics();
    assert_eq!(tm.rejected, 1, "策略触发恰一次");
    assert_eq!(
        tm.discarded, 1,
        "被弃的 filler 是已接收任务：discarded 分账"
    );
    assert_eq!(tm.queue_len, 1, "换血后队列仍是 1/1（新闭包在队）");
    assert_eq!(
        s.constructed.load(Ordering::SeqCst),
        1,
        "被弃旧闭包未 acquire——缓冲侧零触达"
    );

    open(&s.gate);
    drain(&s.ptp, "discard-oldest-saturation");
    assert_eq!(
        s.filler_ran.load(Ordering::SeqCst),
        0,
        "被换血丢弃的旧闭包永不执行（未 acquire，未 worker 认领）"
    );
    assert_eq!(ran.load(Ordering::SeqCst), 1, "新闭包由 worker 认领执行");
    assert_eq!(s.ptp.buffer_pool().metrics().core.borrowed, 0);
}

// ── ② 停机 × 策略：跟随 G47 #323 唯一表（组合面透传口径）────────────────

#[test]
fn ptp_shutdown_policy_matrix_follows_thread_pool_contract() {
    // Abort：Err 退还，缓冲侧零触达。
    let buffers = Arc::new(ObjectPool::<Vec<u8>>::new(1, 1, Vec::new));
    let ptp = PooledThreadPool::new(
        Arc::clone(&buffers),
        ThreadPool::new(ThreadPoolTuning::new(1, 1, 4)),
    );
    ptp.threads().shutdown();
    ptp.threads().join();
    let ran = Arc::new(AtomicUsize::new(0));
    let r2 = Arc::clone(&ran);
    let rejected = s_ptp_submit(&ptp, move |_: &mut Vec<u8>| {
        r2.fetch_add(1, Ordering::SeqCst);
    })
    .expect_err("停机 Abort 退还");
    assert!(matches!(
        rejected.cause(),
        skeleton_infra::pool::RejectCause::Policy
    ));
    drop(rejected);
    assert_eq!(ran.load(Ordering::SeqCst), 0);
    assert_eq!(buffers.metrics().constructed, 0, "停机被拒闭包未 acquire");
    assert_eq!(ptp.threads().metrics().rejected, 1);

    // CallerRuns：停机仍内联执行（策略分派不被 shutdown 改写）。
    let buffers2 = Arc::new(ObjectPool::<Vec<u8>>::new(1, 1, Vec::new));
    let ptp2 = PooledThreadPool::new(
        Arc::clone(&buffers2),
        ThreadPool::with_policy(ThreadPoolTuning::new(1, 1, 4), Arc::new(CallerRunsPolicy)),
    );
    ptp2.threads().shutdown();
    ptp2.threads().join();
    let ran2 = Arc::new(AtomicUsize::new(0));
    let r3 = Arc::clone(&ran2);
    s_ptp_submit(&ptp2, move |buf: &mut Vec<u8>| {
        buf.push(1);
        r3.fetch_add(1, Ordering::SeqCst);
    })
    .expect("停机 CallerRuns 内联消化 Ok");
    assert_eq!(
        ran2.load(Ordering::SeqCst),
        1,
        "停机后 CallerRuns 仍执行用户函数"
    );
    assert_eq!(
        buffers2.metrics().constructed,
        1,
        "内联在提交栈借还（宇宙未满正常建）"
    );
    assert_eq!(buffers2.metrics().degraded, 0);
    assert_eq!(
        ptp2.threads().metrics().completed,
        0,
        "内联不进 worker completed"
    );

    // Discard：Ok 但不执行、零触达。
    let buffers3 = Arc::new(ObjectPool::<Vec<u8>>::new(1, 1, Vec::new));
    let ptp3 = PooledThreadPool::new(
        Arc::clone(&buffers3),
        ThreadPool::with_policy(ThreadPoolTuning::new(1, 1, 4), Arc::new(DiscardPolicy)),
    );
    ptp3.threads().shutdown();
    ptp3.threads().join();
    let ran3 = Arc::new(AtomicUsize::new(0));
    let r4 = Arc::clone(&ran3);
    let outcome = s_ptp_submit(&ptp3, move |_: &mut Vec<u8>| {
        r4.fetch_add(1, Ordering::SeqCst);
    });
    assert!(outcome.is_ok(), "停机 Discard 仍 Ok");
    assert_eq!(ran3.load(Ordering::SeqCst), 0);
    assert_eq!(buffers3.metrics().constructed, 0);

    // DiscardOldest：停机退还新闭包（replace_oldest 不动已接收队列）。
    let buffers4 = Arc::new(ObjectPool::<Vec<u8>>::new(1, 1, Vec::new));
    let ptp4 = PooledThreadPool::new(
        Arc::clone(&buffers4),
        ThreadPool::with_policy(
            ThreadPoolTuning::new(1, 1, 4),
            Arc::new(DiscardOldestPolicy),
        ),
    );
    ptp4.threads().shutdown();
    ptp4.threads().join();
    let ran4 = Arc::new(AtomicUsize::new(0));
    let r5 = Arc::clone(&ran4);
    let rejected4 = s_ptp_submit(&ptp4, move |_: &mut Vec<u8>| {
        r5.fetch_add(1, Ordering::SeqCst);
    })
    .expect_err("停机 DiscardOldest 退还");
    drop(rejected4);
    assert_eq!(ran4.load(Ordering::SeqCst), 0);
    assert_eq!(buffers4.metrics().constructed, 0, "未 acquire");
    assert_eq!(ptp4.threads().metrics().discarded, 0, "停机不吃已接收任务");
}

/// 裸 fn 间接：绕开闭包捕获 `ptp` 引用的 'static 摩擦（停机矩阵四处复用）。
fn s_ptp_submit(
    ptp: &PooledThreadPool<Vec<u8>>,
    f: impl FnOnce(&mut Vec<u8>) + Send + 'static,
) -> Result<(), skeleton_infra::pool::RejectedTask> {
    ptp.submit(f)
}

// ── ③ 多提交者 CallerRuns 深饱和：总在用峰值 > ObjectPool.max 是设计行为 ──

#[test]
fn multi_submitter_caller_runs_degraded_peak_exceeds_object_pool_max() {
    let constructed = Arc::new(AtomicUsize::new(0));
    let c2 = Arc::clone(&constructed);
    let buffers = Arc::new(ObjectPool::<Vec<u8>>::new(1, 1, move || {
        c2.fetch_add(1, Ordering::SeqCst);
        Vec::new()
    }));
    let ptp = Arc::new(PooledThreadPool::with_caller_runs(
        buffers,
        ThreadPoolTuning::new(1, 1, 1),
    ));

    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    {
        let g = Arc::clone(&gate);
        ptp.submit(move |_: &mut Vec<u8>| block(&g))
            .expect("blocker");
    }
    wait_until("blocker 认领", || {
        ptp.threads().metrics().busy == 1 && constructed.load(Ordering::SeqCst) == 1
    });
    let filler_ran = Arc::new(AtomicUsize::new(0));
    {
        let f2 = Arc::clone(&filler_ran);
        ptp.submit(move |_: &mut Vec<u8>| {
            f2.fetch_add(1, Ordering::SeqCst);
        })
        .expect("filler 队列 1/1");
    }

    // 四个独立提交线程并发触发 CallerRuns；内联任务同持缓冲并在 4 闩同步——
    // 峰值在用 4 > ObjectPool.max 1 ⇒ 降级轴设计行为（禁误断言总数 ≤ max）。
    let held = Arc::new(Mutex::new(0usize));
    let reached = Arc::new(Mutex::new(false));
    let cv = Arc::new(Condvar::new());
    let inline_done = Arc::new(AtomicUsize::new(0));
    let mut submitters = Vec::new();
    for _ in 0..4 {
        let (held, reached, cv, done) = (
            Arc::clone(&held),
            Arc::clone(&reached),
            Arc::clone(&cv),
            Arc::clone(&inline_done),
        );
        let ptp = Arc::clone(&ptp);
        submitters.push(thread::spawn(move || {
            ptp.submit(move |_: &mut Vec<u8>| {
                {
                    let mut h = held.lock().expect("held");
                    *h += 1;
                    if *h == 4 {
                        *reached.lock().expect("reached") = true;
                        cv.notify_all();
                    }
                }
                // 4 件同持（deadline 内红，禁挂死）。
                let deadline = std::time::Instant::now() + HANDOFF;
                {
                    let mut r = reached.lock().expect("reached");
                    while !*r {
                        let (rv, timeout) = cv
                            .wait_timeout(r, Duration::from_millis(50))
                            .expect("reached");
                        r = rv;
                        assert!(
                            std::time::Instant::now() < deadline,
                            "四内联同持未达成（提交未被内联 = 饱和前提破坏）"
                        );
                        let _ = timeout;
                    }
                }
                let mut h = held.lock().expect("held");
                *h -= 1;
                drop(h);
                done.fetch_add(1, Ordering::SeqCst);
            })
            .expect("CallerRuns 必消化（队列满 + worker 到 max）");
        }));
    }
    for handle in submitters {
        handle.join().expect("submitter 不 panic");
    }

    assert_eq!(inline_done.load(Ordering::SeqCst), 4, "四内联全部执行");
    assert_eq!(
        *held.lock().expect("held"),
        0,
        "全部内联件归还（degraded 件归还即销毁）"
    );
    let m = ptp.buffer_pool().metrics();
    assert_eq!(m.degraded, 4, "四内联件各自降级直构（宇宙被 blocker 占满）");
    assert_eq!(m.core.borrowed, 1, "仅 blocker 在借——峰值 4 > max 1 已解");
    assert_eq!(ptp.threads().metrics().rejected, 4);
    assert_eq!(
        ptp.threads().metrics().completed,
        0,
        "内联不进 worker completed"
    );

    open(&gate);
    drain(&ptp, "degraded-peak");
    let m = ptp.buffer_pool().metrics();
    assert_eq!(m.core.borrowed, 0, "全部归还回卷");
    assert_eq!(ptp.threads().metrics().completed, 2, "blocker + filler");
    assert_eq!(filler_ran.load(Ordering::SeqCst), 1);
    assert_eq!(
        m.degraded, 4,
        "degraded 只记降级直构，不因峰值回卷而增减（设计允许峰值 > max 的留痕）"
    );
}

// ── ④ 双池 resize：两种顺序独立提交（非原子，中间态合法）────────────────

#[test]
fn two_pool_resize_interleaves_both_orders_with_inflight_tasks() {
    // 顺序 A：先缩线程池，再缩缓冲池。
    let buffers = Arc::new(ObjectPool::<Vec<u8>>::new(2, 2, Vec::new));
    let ptp = PooledThreadPool::new(buffers, ThreadPool::new(ThreadPoolTuning::new(2, 2, 4)));
    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    for _ in 0..2 {
        let g = Arc::clone(&gate);
        ptp.submit(move |_: &mut Vec<u8>| block(&g))
            .expect("blocker 占满两 worker");
    }
    wait_until("两 blocker 认领", || ptp.threads().metrics().busy == 2);

    ptp.threads()
        .resize(ThreadPoolTuning::new(1, 1, 4))
        .expect("线程池缩容独立提交");
    ptp.buffer_pool()
        .resize(ObjectPoolTuning {
            max: 1,
            idle_cap: 1,
        })
        .expect("缓冲池缩容独立提交");
    open(&gate);
    // 收敛判据在 drain 前（shutdown 是终态会清零 worker，新 core 收敛看这里）：
    // 缩容令牌按真实存活对账——恰好一个 worker 经令牌退役，一个留任新 core。
    wait_until("缩容收敛到新 core=1 且在途任务完成", || {
        let tm = ptp.threads().metrics();
        tm.workers == 1 && tm.completed == 2
    });
    let tm = ptp.threads().metrics();
    assert_eq!(tm.core, 1, "线程池侧目标边界已提交");
    assert_eq!(tm.completed, 2, "在途任务照常完成（无跨池事务也零丢失）");
    let m = ptp.buffer_pool().metrics();
    assert_eq!(m.core.borrowed, 0, "借还账回卷");
    assert!(m.core.idle <= 1, "缓冲池侧收敛到新 idle_cap");
    drain(&ptp, "resize-order-A");
    assert_eq!(ptp.threads().metrics().workers, 0, "drain 后终态清零");

    // 顺序 B：先缩缓冲池，再缩线程池。
    let buffers2 = Arc::new(ObjectPool::<Vec<u8>>::new(2, 2, Vec::new));
    let ptp2 = PooledThreadPool::new(buffers2, ThreadPool::new(ThreadPoolTuning::new(2, 2, 4)));
    let gate2: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    for _ in 0..2 {
        let g = Arc::clone(&gate2);
        ptp2.submit(move |_: &mut Vec<u8>| block(&g))
            .expect("blocker 占满两 worker");
    }
    wait_until("两 blocker 认领 B", || {
        ptp2.threads().metrics().busy == 2
    });

    ptp2.buffer_pool()
        .resize(ObjectPoolTuning {
            max: 1,
            idle_cap: 1,
        })
        .expect("缓冲池缩容独立提交（B 顺序）");
    ptp2.threads()
        .resize(ThreadPoolTuning::new(1, 1, 4))
        .expect("线程池缩容独立提交");
    open(&gate2);
    wait_until(
        "缩容收敛到新 core=1 且在途任务完成（B 顺序）",
        || {
            let tm = ptp2.threads().metrics();
            tm.workers == 1 && tm.completed == 2
        },
    );
    assert_eq!(ptp2.threads().metrics().core, 1);
    assert_eq!(ptp2.threads().metrics().completed, 2);
    let m2 = ptp2.buffer_pool().metrics();
    assert_eq!(m2.core.borrowed, 0);
    assert!(m2.core.idle <= 1);
    drain(&ptp2, "resize-order-B");
    assert_eq!(ptp2.threads().metrics().workers, 0);
}

// ── ⑤ wrapper Drop 生命周期：在途 + 排队闭包持池 Arc，Drop 不 join ────────

#[test]
fn wrapper_drop_keeps_inflight_and_queued_closures_alive_until_last_arc() {
    let buffers = Arc::new(ObjectPool::<Vec<u8>>::new(2, 2, Vec::new));
    let weak = Arc::downgrade(&buffers);
    let ptp = PooledThreadPool::new(buffers, ThreadPool::new(ThreadPoolTuning::new(1, 1, 4)));
    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));

    let (btx, brx) = mpsc::channel();
    {
        let g = Arc::clone(&gate);
        ptp.submit(move |_: &mut Vec<u8>| {
            block(&g);
            let _ = btx.send(());
        })
        .expect("blocker（worker 内 acquire 并挂闸）");
    }
    wait_until("blocker 认领", || ptp.threads().metrics().busy == 1);
    let (qtx, qrx) = mpsc::channel();
    ptp.submit(move |_: &mut Vec<u8>| {
        let _ = qtx.send(());
    })
    .expect("排队任务");

    // wrapper Drop：发 shutdown、不 join（立即返回即证明）；两闭包各持一份池
    // Arc 维持池存活。
    drop(ptp);
    assert!(
        weak.upgrade().is_some(),
        "在途 + 排队闭包仍持池 Arc：池不提前析构"
    );

    open(&gate);
    // 已接收任务按底层 graceful drain 合同完成（FIFO：blocker 先、排队件后）。
    brx.recv_timeout(HANDOFF)
        .expect("blocker 在 drain 合同下完成");
    qrx.recv_timeout(HANDOFF)
        .expect("排队任务在 drain 合同下完成");
    // 两闭包先后析构 + wrapper 自身 Arc 已释放 ⇒ 最后一份引用释放池才析构。
    let deadline = std::time::Instant::now() + HANDOFF;
    while weak.upgrade().is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "全部闭包释放后池 Arc 必须归零（永久保留 = 泄漏）"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

// ── ⑥ SpawnGate 失败：包装闭包原样退还，缓冲侧零触达 ────────────────────

struct SecondSpawnFails(AtomicUsize);

impl SpawnGate for SecondSpawnFails {
    fn check_spawn(&self, _worker_id: u64) -> Result<(), ThreadSpawnError> {
        if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
            Ok(())
        } else {
            Err(ThreadSpawnError::from(std::io::Error::other(
                "gate denies second spawn",
            )))
        }
    }
}

#[test]
fn spawn_failure_via_gate_returns_wrapper_closure_with_zero_acquire() {
    let buffers = Arc::new(ObjectPool::<Vec<u8>>::new(2, 2, Vec::new));
    let gate_pool = ThreadPool::try_with_gate(
        ThreadPoolTuning::new(1, 2, 1),
        Arc::new(AbortPolicy),
        SecondSpawnFails(AtomicUsize::new(0)),
    )
    .expect("构造期唯一创建已放行");
    let ptp = PooledThreadPool::new(Arc::clone(&buffers), gate_pool);

    // worker 占住 + 队列 1/1 ⇒ submit 走 first-task handoff ⇒ gate 拒绝创建。
    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    {
        let g = Arc::clone(&gate);
        ptp.threads()
            .execute(move || block(&g))
            .expect("blocker（不触缓冲）");
    }
    wait_until("blocker 认领", || ptp.threads().metrics().busy == 1);
    ptp.submit(|_| {}).expect("filler 队列 1/1");

    let ran = Arc::new(AtomicUsize::new(0));
    let r2 = Arc::clone(&ran);
    let rejected = ptp
        .submit(move |_: &mut Vec<u8>| {
            r2.fetch_add(1, Ordering::SeqCst);
        })
        .expect_err("创建失败：包装闭包原样退还");
    assert!(
        rejected.spawn_error().is_some(),
        "typed SpawnFailed 现场（非策略拒绝）"
    );
    assert_eq!(ran.load(Ordering::SeqCst), 0, "任务未执行");
    let m = ptp.buffer_pool().metrics();
    assert_eq!(
        m.constructed, 0,
        "SpawnGate/OS spawn 失败发生在 worker 获得闭包前——零预借"
    );
    assert_eq!(m.degraded, 0);
    assert_eq!(m.core.borrowed, 0);

    // 所有权完整：调用方手动执行包装闭包——此时才 acquire + 跑用户函数。
    let task = rejected.into_task();
    task();
    assert_eq!(ran.load(Ordering::SeqCst), 1, "退还的闭包可由调用方执行");
    assert_eq!(
        ptp.buffer_pool().metrics().constructed,
        1,
        "执行时才借（正常建）"
    );
    assert_eq!(
        ptp.buffer_pool().metrics().core.borrowed,
        0,
        "执行完 RAII 归还"
    );

    open(&gate);
    drain(&ptp, "gate-spawn-failure");
}

// ── ⑦ Abort RejectedTask 持池 Arc：调用方持有期间池不提前析构 ────────────

#[test]
fn abort_rejected_task_holds_pool_arc_until_caller_disposes() {
    let buffers = Arc::new(ObjectPool::<Vec<u8>>::new(1, 1, Vec::new));
    let weak = Arc::downgrade(&buffers);
    let ptp = PooledThreadPool::new(buffers, ThreadPool::new(ThreadPoolTuning::new(1, 1, 1)));

    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    {
        let g = Arc::clone(&gate);
        ptp.threads()
            .execute(move || block(&g))
            .expect("blocker（不触缓冲）");
    }
    wait_until("blocker 认领", || ptp.threads().metrics().busy == 1);
    ptp.threads()
        .execute(|| {})
        .expect("filler 队列 1/1（raw execute：不捕获池 Arc）");

    let ran = Arc::new(AtomicUsize::new(0));
    let r2 = Arc::clone(&ran);
    let rejected = ptp
        .submit(move |_: &mut Vec<u8>| {
            r2.fetch_add(1, Ordering::SeqCst);
        })
        .expect_err("Abort 饱和退还");
    assert_eq!(ran.load(Ordering::SeqCst), 0, "未执行、未 acquire");
    assert_eq!(ptp.buffer_pool().metrics().constructed, 0);

    // 外部 Arc 与 wrapper 皆亡（blocker/filler 均 raw execute 不捕获池 Arc）：
    // 唯一剩余池 Arc 在 RejectedTask 闭包内。
    drop(ptp);
    assert!(
        weak.upgrade().is_some(),
        "RejectedTask 持 Arc：调用方持有期间池不提前析构"
    );

    // 调用方处置（执行）：Box 消费闭包 ⇒ 其捕获的最后一份 Arc 随调用结束释放。
    let task = rejected.into_task();
    task();
    assert_eq!(ran.load(Ordering::SeqCst), 1, "调用方可执行退还的包装闭包");
    assert!(
        weak.upgrade().is_none(),
        "闭包执行完（Box 消费）⇒ 最后一份 Arc 释放"
    );

    open(&gate); // worker 收 shutdown（wrapper Drop）后自然退役，不悬挂
}
