#![cfg(feature = "pool")]
//! G47 线程池交错矩阵（GH #267 批次 B）：resize-vs-worker 执行、
//! retirement-vs-acquire 交错——确定性编排（门闩会合，禁 sleep 猜竞态），
//! 全部等待有界（5s 超时分支，超时带 metrics 现场快照）。
//!
//! 四格：
//! 1. 缩容令牌等待在途任务跑完才退役（resize 不中断执行中任务）；
//! 2. 退出令牌优先于队列取任务（退役 worker 不偷队列任务，幸存者接管）；
//! 3. 回扩撤销未消费的缩容令牌（issue#34 stale 令牌防护的确定性锚）；
//! 4. 扩容补建返回即到数 + 新 worker 接管积压队列（resize-vs-worker 执行窗）。

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use skeleton_infra::pool::{ThreadPool, ThreadPoolTuning};

/// 单点有界等待上限（每用例 <5s 纪律）。
const BOUND: Duration = Duration::from_secs(5);

/// 有界等待 + 现场诊断（`thread_pool.rs` 同款纪律：禁裸 sleep 定时、禁无界
/// 等待——不变量被破坏时无界等待 = 挂死，比一条红更难诊断）。
fn wait_until(what: &str, mut f: impl FnMut() -> bool, snapshot: impl Fn() -> String) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < BOUND,
            "timeout waiting for {what} (elapsed {:?})\n  snapshot: {}",
            start.elapsed(),
            snapshot()
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// 门闩：任务体阻塞到放行为止（确定性编排长任务）。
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

/// 门闩任务负载：进入置位 `entered`、阻塞在 `gate`、放行后置位 `done`。
fn gated_task(
    entered: Arc<AtomicUsize>,
    done: Arc<AtomicBool>,
    gate: Gate,
) -> impl FnOnce() + Send + 'static {
    move || {
        entered.fetch_add(1, Ordering::SeqCst);
        gate.wait_open();
        done.store(true, Ordering::SeqCst);
    }
}

/// 普通任务负载：跑完置位 `done`（验收「队列任务不丢失」）。
fn plain_task(done: Arc<AtomicBool>) -> impl FnOnce() + Send + 'static {
    move || done.store(true, Ordering::SeqCst)
}

/// 优雅收尾：先有界等存活 worker 归零，再 join（此时必立即返回）。
fn join_bounded(pool: &ThreadPool, what: &str) {
    wait_until(
        &format!("{what}: workers -> 0"),
        || pool.metrics().workers == 0,
        || format!("metrics={:?}", pool.metrics()),
    );
    pool.join();
}

/// 格 1：缩容令牌在 worker 执行中下发 ⇒ 当前任务跑完才退役（不中断执行）。
#[test]
fn shrink_token_waits_for_in_flight_task_then_retires() {
    let pool = ThreadPool::new(ThreadPoolTuning::new(2, 2, 8));
    let (ga, gb) = (Gate::new(), Gate::new());
    let (entered_a, done_a) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (entered_b, done_b) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    pool.execute(gated_task(entered_a.clone(), done_a.clone(), ga.clone()))
        .unwrap();
    pool.execute(gated_task(entered_b.clone(), done_b.clone(), gb.clone()))
        .unwrap();
    wait_until(
        "both workers busy on gated tasks",
        || pool.metrics().busy == 2 && entered_a.load(Ordering::SeqCst) == 1,
        || format!("metrics={:?}", pool.metrics()),
    );

    // 缩容令牌下发时两名 worker 均在途：令牌挂起，无人被中断。
    pool.resize(ThreadPoolTuning::new(1, 2, 8)).unwrap();
    let m = pool.metrics();
    assert_eq!(m.core, 1, "缩容目标已提交");
    assert_eq!(
        m.workers, 2,
        "缩容令牌已发但 worker 在途，不得中断执行中任务"
    );

    // A 跑完 → 该 worker 回环认领令牌退役；退役只发生在任务完成后。
    ga.release();
    wait_until(
        "shrink takes effect (workers == 1)",
        || pool.metrics().workers == 1,
        || {
            format!(
                "metrics={:?} done_a={} done_b={}",
                pool.metrics(),
                done_a.load(Ordering::SeqCst),
                done_b.load(Ordering::SeqCst)
            )
        },
    );
    assert!(
        done_a.load(Ordering::SeqCst),
        "退役发生在当前任务完成之后（任务不被中断）"
    );

    // B 跑完，队列排空，账本分账正确。
    gb.release();
    wait_until(
        "remaining task completes and queue drains",
        || pool.metrics().completed == 2 && pool.metrics().queue_len == 0,
        || format!("metrics={:?}", pool.metrics()),
    );
    pool.shutdown();
    join_bounded(&pool, "shrink interleave");
    let m = pool.metrics();
    assert_eq!(m.completed, 2);
    assert_eq!(m.task_panics, 0);
}

/// 格 2：退出令牌优先于队列取任务——退役 worker 不得偷走已排队任务，
/// 幸存 worker 接管执行（retirement-vs-acquire 交错）。
#[test]
fn retire_token_beats_queued_task_acquire() {
    let pool = ThreadPool::new(ThreadPoolTuning::new(2, 2, 8));
    let (ga, gb) = (Gate::new(), Gate::new());
    let (entered_a, done_a) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (entered_b, done_b) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let done_c = Arc::new(AtomicBool::new(false));
    pool.execute(gated_task(entered_a.clone(), done_a.clone(), ga.clone()))
        .unwrap();
    pool.execute(gated_task(entered_b.clone(), done_b.clone(), gb.clone()))
        .unwrap();
    wait_until(
        "both workers busy",
        || pool.metrics().busy == 2 && entered_a.load(Ordering::SeqCst) == 1,
        || format!("metrics={:?}", pool.metrics()),
    );
    // 两名 worker 均堵在门上时把 C 压进队列（此时无人能取它）。
    pool.execute(plain_task(done_c.clone())).unwrap();
    wait_until(
        "task C queued behind busy workers",
        || pool.metrics().queue_len == 1,
        || format!("metrics={:?}", pool.metrics()),
    );

    // 缩容令牌下发（两名 worker 在途、队列持 C）。
    pool.resize(ThreadPoolTuning::new(1, 2, 8)).unwrap();
    ga.release();
    wait_until(
        "one worker retires (workers == 1)",
        || pool.metrics().workers == 1,
        || format!("metrics={:?}", pool.metrics()),
    );
    let m = pool.metrics();
    assert_eq!(
        m.queue_len, 1,
        "退役 worker 认领令牌而非队列任务（令牌优先于取任务）"
    );
    assert_eq!(
        m.completed, 1,
        "C 未被执行（仍在队列）；已完成者仅 A（B 仍在途）"
    );

    // 幸存 worker 接管 C：放行 B 后 C 必须被唯一存活的 worker 执行。
    gb.release();
    wait_until(
        "survivor drains C",
        || pool.metrics().completed == 3 && pool.metrics().queue_len == 0,
        || format!("metrics={:?}", pool.metrics()),
    );
    assert!(done_c.load(Ordering::SeqCst), "C 不丢失：幸存者执行");
    pool.shutdown();
    join_bounded(&pool, "retire-vs-acquire");
}

/// 格 3：回扩撤销未消费的缩容令牌——worker 回环时无令牌可认领，不退役
/// （issue#34 stale 令牌防护的确定性交错锚）。
#[test]
fn reexpand_cancels_pending_retire_token() {
    let pool = ThreadPool::new(ThreadPoolTuning::new(2, 2, 8));
    let (ga, gb) = (Gate::new(), Gate::new());
    let (entered_a, done_a) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (entered_b, done_b) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    pool.execute(gated_task(entered_a.clone(), done_a.clone(), ga.clone()))
        .unwrap();
    pool.execute(gated_task(entered_b.clone(), done_b.clone(), gb.clone()))
        .unwrap();
    wait_until(
        "both workers busy",
        || pool.metrics().busy == 2 && entered_a.load(Ordering::SeqCst) == 1,
        || format!("metrics={:?}", pool.metrics()),
    );

    // 缩容令牌下发后、worker 回环消费前回扩：令牌被撤销。
    pool.resize(ThreadPoolTuning::new(1, 2, 8)).unwrap();
    pool.resize(ThreadPoolTuning::new(2, 2, 8)).unwrap();
    assert_eq!(pool.metrics().core, 2);

    ga.release();
    wait_until(
        "task A completes (worker returns to loop)",
        || pool.metrics().busy == 1,
        || format!("metrics={:?}", pool.metrics()),
    );
    assert_eq!(
        pool.metrics().workers,
        2,
        "回扩已撤销令牌：worker 回环不退役（保活层保持满员）"
    );
    assert!(
        done_a.load(Ordering::SeqCst),
        "A 正常完成（无令牌消费路径被触发）"
    );

    // 池保持双 worker 服务能力：新提交立即可被执行。
    let done_d = Arc::new(AtomicBool::new(false));
    pool.execute(plain_task(done_d.clone())).unwrap();
    gb.release();
    wait_until(
        "all tasks complete",
        || pool.metrics().completed == 3 && pool.metrics().queue_len == 0,
        || format!("metrics={:?}", pool.metrics()),
    );
    assert!(done_d.load(Ordering::SeqCst));
    pool.shutdown();
    join_bounded(&pool, "reexpand cancels token");
    assert_eq!(pool.metrics().completed, 3);
}

/// 格 4：扩容补建返回即到数，新 worker 接管积压队列（resize-vs-worker 执行窗
/// 的扩容侧）。
#[test]
fn growth_starts_worker_that_drains_backlog() {
    let pool = ThreadPool::new(ThreadPoolTuning::new(1, 2, 4));
    let ga = Gate::new();
    let (entered_a, done_a) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    pool.execute(gated_task(entered_a.clone(), done_a.clone(), ga.clone()))
        .unwrap();
    wait_until(
        "sole worker busy",
        || pool.metrics().busy == 1,
        || format!("metrics={:?}", pool.metrics()),
    );
    // 唯一 worker 堵门期间积压两件任务。
    let (done_c, done_d) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    pool.execute(plain_task(done_c.clone())).unwrap();
    pool.execute(plain_task(done_d.clone())).unwrap();
    wait_until(
        "backlog queued",
        || pool.metrics().queue_len == 2,
        || format!("metrics={:?}", pool.metrics()),
    );

    // 扩容补建：返回即到数（无需轮询过渡态）。
    pool.resize(ThreadPoolTuning::new(2, 2, 4)).unwrap();
    let m = pool.metrics();
    assert_eq!(m.workers, 2, "resize 返回即到数");
    assert_eq!(m.core, 2);

    // 新 worker 接管积压队列；老 worker 放行后池全排空。
    ga.release();
    wait_until(
        "backlog drained by new worker",
        || {
            pool.metrics().completed == 3
                && pool.metrics().queue_len == 0
                && pool.metrics().busy == 0
        },
        || format!("metrics={:?}", pool.metrics()),
    );
    assert!(done_a.load(Ordering::SeqCst));
    assert!(done_c.load(Ordering::SeqCst));
    assert!(done_d.load(Ordering::SeqCst));
    pool.shutdown();
    join_bounded(&pool, "growth drains backlog");
    assert_eq!(pool.metrics().completed, 3);
    assert_eq!(pool.metrics().task_panics, 0);
}
