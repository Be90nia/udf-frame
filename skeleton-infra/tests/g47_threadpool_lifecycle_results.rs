#![cfg(feature = "pool")]
//! G47 整改补证（issue#323）：生命周期结果语义与 shutdown × 拒绝策略唯一表。
//!
//! 分工：并发 resize 竞争 / 失败回滚 / stale shrink token 已在
//! `tests/threadpool_resize_reservation.rs`；shrink token × 任务/队列/回扩在
//! `tests/thread_pool_interleave.rs`；四策略饱和矩阵在 `tests/thread_pool.rs`；
//! DiscardOldest × shutdown 在 `tests/pool_reject_shutdown.rs`——本文件只补
//! 尚未覆盖的组合边界：
//!
//! ① shutdown 已完成后 resize：Ok = 目标边界已提交（零 worker 复活 + Resized
//!    事件只声称边界）；② resize 补建批次被 shutdown 截断的确定性交错（闸门
//!    挂住创建、批内单席位完成交接后退役、余量回滚、Ok 返回）；③ join 的
//!    「逻辑退役屏障」次序证明（最后任务完成记账先于 join 返回）；④ 停机后
//!    提交 × Abort/CallerRuns/Discard 三策略结果矩阵（DiscardOldest 已有专测）；
//!    ⑤ CallerRuns panic 与自定义策略 panic 的传播线程/账本口径。
//!
//! 确定性纪律：所有跨线程推进用通道/Condvar 闸门；等待一律 5s 超时即红，
//! 禁挂死、禁 sleep 猜测时序。

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use skeleton::pool::PoolAuditKind;
use skeleton_infra::pool::{
    AbortPolicy, CallerRunsPolicy, DiscardPolicy, PoolHandle, RejectCause, RejectPolicy, SpawnGate,
    Task, ThreadPool, ThreadPoolTuning, ThreadSpawnError,
};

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

/// 有界等待谓词（失效 = 超时红 + 快照诊断；同 thread_pool.rs 手法）。
fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + HANDOFF;
    while !cond() {
        assert!(std::time::Instant::now() < deadline, "{what}：5s 未满足");
        thread::sleep(Duration::from_millis(1));
    }
}

/// 有界 join：先等存活 worker 归零（不变量破坏 ⇒ 超时红而非挂死），再 join。
/// 同 `tests/thread_pool.rs::join_bounded` 模式。
fn join_bounded<G: SpawnGate>(pool: &ThreadPool<G>, what: &str) {
    wait_until(&format!("{what}：存活 worker 归零"), || {
        pool.metrics().workers == 0
    });
    pool.join();
}

/// 等待 busy 到位（确定性饱和纪律：提交后队列状态不再依赖调度时序）。
fn wait_busy(pool: &ThreadPool, target: usize, what: &str) {
    let deadline = std::time::Instant::now() + HANDOFF;
    while pool.metrics().busy < target {
        assert!(
            std::time::Instant::now() < deadline,
            "{what}: busy 未到 {target}"
        );
        thread::sleep(Duration::from_millis(1));
    }
}

// ── ① shutdown 已完成后 resize：Ok = 目标边界已提交，零复活 ──────────────

#[test]
fn resize_after_shutdown_commits_boundary_and_never_revives_workers() {
    let pool = ThreadPool::new(ThreadPoolTuning::new(1, 2, 8));
    let _ticket = pool.subscribe_audit(|_| {}); // 保持订阅活：事件可取
    pool.shutdown();
    join_bounded(&pool, "shutdown-first");

    // shutdown 后 resize：Ok = 目标边界已提交（唯一结果表），零 worker 复活。
    pool.resize(ThreadPoolTuning::new(2, 3, 8))
        .expect("boundary commit is Ok");
    let m = pool.metrics();
    assert_eq!(m.core, 2, "目标 core 已提交");
    assert_eq!(m.workers, 0, "shutdown 是终态：resize 不复活 worker");
    assert_eq!(m.spawn_failures, 0);

    // Resized 事件只声称「目标边界已提交」——停机路径照样发射，不暗示到数。
    let taken = pool.take_audit_events();
    assert_eq!(taken.len(), 1, "仅 resize 发射一条事件");
    assert!(matches!(taken[0].kind, PoolAuditKind::Resized));

    // 终态下提交仍走策略分派（Abort → Err）；再缩边界仍 Ok 且零复活。
    let rejected = pool
        .execute(|| panic!("shutdown 后提交的任务禁被执行"))
        .expect_err("Abort 退还");
    assert!(matches!(rejected.cause(), RejectCause::Policy));
    drop(rejected);
    pool.resize(ThreadPoolTuning::new(1, 1, 8))
        .expect("shrink boundary commit is Ok");
    assert_eq!(pool.metrics().workers, 0, "缩边界同样不复活 worker");
    pool.try_join().expect("零 worker 时 join 立即返回");
}

// ── ② resize 补建批次被 shutdown 截断：交接中席位退役、余量回滚、Ok ─────

/// 两段式闸：前 `pass` 次创建静默放行（构造期 core 层），此后每次创建先发
/// `entered` 信号再挂闸（resize 补建窗），等测试放行。
struct TwoStageGate {
    pass: AtomicUsize,
    entered: mpsc::Sender<()>,
    gate: Gate,
}

impl SpawnGate for TwoStageGate {
    fn check_spawn(&self, _worker_id: u64) -> Result<(), ThreadSpawnError> {
        if self.pass.fetch_sub(1, Ordering::SeqCst) > 0 {
            return Ok(());
        }
        let _ = self.entered.send(());
        block(&self.gate);
        Ok(())
    }
}

#[test]
fn shutdown_during_blocked_growth_completes_handoff_then_rolls_back_batch() {
    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    let (entered_tx, entered_rx) = mpsc::channel();
    let pool = Arc::new(
        ThreadPool::try_with_gate(
            ThreadPoolTuning::new(1, 3, 8),
            Arc::new(AbortPolicy),
            TwoStageGate {
                pass: AtomicUsize::new(1), // 仅构造期 core 层放行
                entered: entered_tx,
                gate: Arc::clone(&gate),
            },
        )
        .expect("构造期唯一 gate 调用已放行"),
    );

    // resize 1→3（补建缺口 2 席）在独立线程：其首次创建挂闸。
    let pool2 = Arc::clone(&pool);
    let resizer = thread::spawn(move || pool2.resize(ThreadPoolTuning::new(3, 3, 8)));
    entered_rx
        .recv_timeout(HANDOFF)
        .expect("resize 补建必须推进到创建闸");

    // 创建挂闸窗内 shutdown：批次截断的唯一确定性交错点。
    pool.shutdown();
    open(&gate);

    // 唯一结果表：Ok = 目标边界已提交；交接中的单席位完成后退役、余量回滚。
    let outcome = resizer.join().expect("resize 线程不 panic");
    assert!(
        outcome.is_ok(),
        "shutdown 截断批次仍返回 Ok（= 边界已提交），实际 {outcome:?}"
    );
    join_bounded(&pool, "truncated-batch");

    let m = pool.metrics();
    assert_eq!(m.workers, 0, "交接中席位完成后按 shutdown 退役");
    assert_eq!(m.spawn_failures, 0, "截断回滚不是创建失败");
    assert_eq!(m.completed, 0);
    assert_eq!(m.core, 3, "目标边界已提交");
    let _ = pool.take_audit_events();
}

// ── ③ join 次序证明：最后任务完成记账先于 join 返回 ─────────────────────

#[test]
fn join_returns_only_after_last_task_is_accounted() {
    let pool = Arc::new(ThreadPool::new(ThreadPoolTuning::new(1, 1, 16)));
    let log: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));
    let names = ["t0", "t1", "t2", "t3", "t4", "t5", "t6"];
    for (i, name) in names.iter().enumerate() {
        let log2 = Arc::clone(&log);
        let expected = *name;
        pool.execute(move || {
            log2.lock().expect("log").push(expected);
        })
        .unwrap_or_else(|_| panic!("任务 {i} 队列有位"));
    }
    let log_last = Arc::clone(&log);
    pool.execute(move || {
        log_last.lock().expect("log").push("last_done");
    })
    .expect("队列有位");

    pool.shutdown();
    let (joined_tx, joined_rx) = mpsc::channel();
    {
        let log_watcher = Arc::clone(&log);
        let pool2 = Arc::clone(&pool);
        thread::spawn(move || {
            pool2.join();
            log_watcher.lock().expect("log").push("joined");
            joined_tx.send(()).expect("watcher send");
        });
    }
    joined_rx
        .recv_timeout(HANDOFF)
        .expect("join 必须在全部任务落账后返回");

    let order = log.lock().expect("log").clone();
    assert_eq!(order.len(), 9, "七件普通任务 + last_done + joined");
    let last_done = order
        .iter()
        .position(|e| *e == "last_done")
        .expect("last_done 在日志中");
    let joined = order
        .iter()
        .position(|e| *e == "joined")
        .expect("joined 在日志中");
    assert!(
        last_done < joined,
        "join 返回不得早于最后一个任务完成记账：{order:?}"
    );
    assert_eq!(pool.metrics().completed, 8, "全部任务 worker 侧落账");
}

// ── ④ 停机后提交 × 策略矩阵（Abort / CallerRuns / Discard）──────────────

#[test]
fn shutdown_submit_abort_returns_task_and_touches_no_worker_ledger() {
    let pool = ThreadPool::new(ThreadPoolTuning::new(1, 1, 4));
    pool.shutdown();
    join_bounded(&pool, "abort-shutdown");

    let ran = Arc::new(AtomicUsize::new(0));
    let ran2 = Arc::clone(&ran);
    let rejected = pool
        .execute(move || {
            ran2.fetch_add(1, Ordering::SeqCst);
        })
        .expect_err("Abort 停机退还");
    assert!(
        matches!(rejected.cause(), RejectCause::Policy),
        "停机拒绝归因策略档（非 SpawnFailed）"
    );
    drop(rejected); // 任务由调用方处置：不执行
    assert_eq!(ran.load(Ordering::SeqCst), 0, "Abort 退还的任务禁被池执行");

    let m = pool.metrics();
    assert_eq!(m.rejected, 1, "策略触发恰一次");
    assert_eq!(m.completed, 0);
    assert_eq!(m.discarded, 0, "shutdown 不增加 discarded");
    assert_eq!(m.task_panics, 0);
}

#[test]
fn shutdown_submit_caller_runs_executes_inline_on_submitter_thread() {
    let pool = ThreadPool::with_policy(ThreadPoolTuning::new(1, 1, 4), Arc::new(CallerRunsPolicy));
    pool.shutdown();
    join_bounded(&pool, "caller-runs-shutdown");

    let submitter = thread::current().id();
    let ran = Arc::new(AtomicUsize::new(0));
    let ran2 = Arc::clone(&ran);
    pool.execute(move || {
        ran2.fetch_add(1, Ordering::SeqCst);
        assert_eq!(
            thread::current().id(),
            submitter,
            "停机后 CallerRuns 仍在提交线程内联执行"
        );
    })
    .expect("CallerRuns 消化返回 Ok");

    let m = pool.metrics();
    assert_eq!(ran.load(Ordering::SeqCst), 1, "内联立即执行");
    assert_eq!(m.rejected, 1);
    assert_eq!(m.completed, 0, "completed 只统计 worker 执行，内联不进账");
    assert_eq!(m.task_panics, 0);
}

#[test]
fn shutdown_submit_discard_consumes_without_executing_or_counting_discarded() {
    let pool = ThreadPool::with_policy(ThreadPoolTuning::new(1, 1, 4), Arc::new(DiscardPolicy));
    pool.shutdown();
    join_bounded(&pool, "discard-shutdown");

    let ran = Arc::new(AtomicUsize::new(0));
    let ran2 = Arc::clone(&ran);
    let outcome = pool.execute(move || {
        ran2.fetch_add(1, Ordering::SeqCst);
    });
    assert!(outcome.is_ok(), "Discard 消费返回 Ok——Ok 不等于执行");

    assert_eq!(
        ran.load(Ordering::SeqCst),
        0,
        "Discard 的 Ok：任务被静默丢弃"
    );
    let m = pool.metrics();
    assert_eq!(m.rejected, 1);
    assert_eq!(m.completed, 0);
    assert_eq!(
        m.discarded, 0,
        "discarded 只计已接收任务被策略消灭，停机新提交不计"
    );
}

// ── ⑤ panic 语义：CallerRuns 内联 panic / 自定义策略 panic ──────────────

#[test]
fn caller_runs_panic_propagates_on_submitter_and_stays_out_of_worker_panics() {
    let pool = ThreadPool::with_policy(ThreadPoolTuning::new(1, 1, 1), Arc::new(CallerRunsPolicy));
    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    {
        let g = Arc::clone(&gate);
        pool.execute(move || block(&g))
            .expect("blocker 占住唯一 worker");
    }
    wait_busy(&pool, 1, "blocker");
    // queue_cap=1：先占满队列（已接收），再触发拒绝内联。
    pool.execute(|| {}).expect("filler 入队");
    assert_eq!(pool.metrics().queue_len, 1, "filler 已接收");

    let payload = catch_unwind(AssertUnwindSafe(|| {
        let _ = pool.execute(|| panic!("inline boom"));
    }))
    .expect_err("内联任务 panic 在提交线程原样传播");

    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&'static str>()
                .map(|s| (*s).to_string())
        })
        .unwrap_or_default();
    assert!(message.contains("inline boom"), "panic 原样：{message}");

    let m = pool.metrics();
    assert_eq!(m.rejected, 1, "策略触发已先记账");
    assert_eq!(m.task_panics, 0, "内联 panic 不计入 worker task_panics");
    assert_eq!(m.completed, 0);

    open(&gate);
    pool.shutdown();
    join_bounded(&pool, "caller-runs-panic-drain");
    assert_eq!(
        pool.metrics().completed,
        2,
        "blocker + filler 照常 worker 侧落账"
    );
}

struct PanickyPolicy {
    seen: Arc<AtomicUsize>,
}

impl RejectPolicy for PanickyPolicy {
    fn on_reject(&self, _task: Task, _pool: &PoolHandle) -> Result<(), Task> {
        self.seen.fetch_add(1, Ordering::SeqCst);
        panic!("policy boom");
    }
}

#[test]
fn custom_policy_panic_propagates_and_leaves_ledger_consistent() {
    let seen = Arc::new(AtomicUsize::new(0));
    let pool = ThreadPool::with_policy(
        ThreadPoolTuning::new(1, 1, 1),
        Arc::new(PanickyPolicy {
            seen: Arc::clone(&seen),
        }),
    );
    let gate: Gate = Arc::new((Mutex::new(false), Condvar::new()));
    {
        let g = Arc::clone(&gate);
        pool.execute(move || block(&g)).expect("blocker");
    }
    wait_busy(&pool, 1, "blocker");
    pool.execute(|| {}).expect("filler 入队占满队列");

    let payload = catch_unwind(AssertUnwindSafe(|| {
        let _ = pool.execute(|| panic!("任务体不应运行"));
    }))
    .expect_err("自定义策略 panic 在提交线程传播");
    let message = payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&'static str>()
                .map(|s| (*s).to_string())
        })
        .unwrap_or_default();
    assert!(
        message.contains("policy boom"),
        "传播的是策略 panic：{message}"
    );

    assert_eq!(seen.load(Ordering::SeqCst), 1, "策略触发恰一次");
    let m = pool.metrics();
    assert_eq!(m.rejected, 1, "rejected 在策略触发时已计数（panic 前）");
    assert_eq!(m.task_panics, 0, "策略 panic 不进 worker task_panics");
    assert_eq!(m.completed, 0, "任务所有权随 unwind 消失，未执行");

    open(&gate);
    pool.shutdown();
    join_bounded(&pool, "policy-panic-drain");
    assert_eq!(
        pool.metrics().completed,
        2,
        "池不被策略 panic 破坏：既有工作照常排空"
    );
    assert_eq!(pool.metrics().task_panics, 0);
}
