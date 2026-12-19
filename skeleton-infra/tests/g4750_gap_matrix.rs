#![cfg(feature = "pool")]
//! G47–G50 池缺口矩阵补证（#335 A.7 真缺口；已覆盖项逐条台账见
//! `verify/2026-12-19-gaps/g4750-matrix/LEDGER.md`，本文件只补三条缺口）：
//!
//! 1. **G47-4**：`PoolHandle::replace_oldest` 单临界区原子——并发 shutdown
//!    竞态下「新任务/已接收队头」恰好存一、永不双丢（两步缺陷形状必红）；
//!    `pop_oldest`+`offer` 两步组合**非事务**——闸构造的停机窗内双丢，
//!    钉死「责任在调用方组合」契约。
//! 2. **G48-4**：共享 `ByteBudget` 双池 × resize 交错——A 池 resize 裁剪
//!    释放字节回卷共享账本、解锁 B 池归还；对象轴（idle_cap/max）与字节轴
//!    独立对账；全程总账守恒。
//! 3. **G49-5**：CallerRuns 多提交者 × 线程池 resize × shutdown 三元确定性
//!    交错——三相位零丢失、停机档内联仍执行、completed/rejected 恰一分账、
//!    降级轴全额留痕。
//!
//! 确定性纪律：跨线程推进全部用通道/Condvar 闸（禁 sleep 猜竞态）；等待
//! 一律 5s 超时即红。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Condvar, Mutex, MutexGuard, mpsc};
use std::thread;
use std::time::Duration;

use skeleton_infra::objpool::{ByteBudget, ObjectPool, ObjectPoolTuning, Pooled};
use skeleton_infra::pool::{PoolHandle, RejectPolicy, Task, ThreadPool, ThreadPoolTuning};
use skeleton_infra::pooled_thread_pool::PooledThreadPool;

/// 跨线程推进的有界上界：失效必须以此超时变红，不允许挂死。
const HANDOFF: Duration = Duration::from_secs(5);

type Gate = Arc<(Mutex<bool>, Condvar)>;

/// 锁中毒=此前持锁方 panic——测试语境恢复续走（同 tests/pooled_thread_pool.rs）。
fn lock_or_recover<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

fn open(gate: &Gate) {
    let (m, cv) = &**gate;
    *lock_or_recover(m) = true;
    cv.notify_all();
}

fn block(gate: &Gate) {
    let mut opened = lock_or_recover(&gate.0);
    while !*opened {
        opened = gate
            .1
            .wait(opened)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
    }
}

fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + HANDOFF;
    while !cond() {
        assert!(std::time::Instant::now() < deadline, "{what}：5s 未满足");
        thread::sleep(Duration::from_millis(1));
    }
}

fn new_gate() -> Gate {
    Arc::new((Mutex::new(false), Condvar::new()))
}

// ── G47-4a：pop_oldest+offer 两步组合非事务（停机窗双丢演示）─────────────

/// 在拒绝回调内执行「pop_oldest → 通知 → 等放行 → offer」两步组合的策略：
/// pop 与 offer 之间由主线程完成 shutdown（窗口确定性构造，非 sleep 竞猜）。
struct TwoStepWindowPolicy {
    popped_tx: mpsc::Sender<()>,
    resume: Gate,
}

impl RejectPolicy for TwoStepWindowPolicy {
    fn on_reject(&self, task: Task, pool: &PoolHandle) -> Result<(), Task> {
        // 第一步：取走**已接收**的队头（filler）——它从此不在池队列里。
        let popped = pool.pop_oldest();
        assert!(popped.is_some(), "满队列 pop 必有队头");
        self.popped_tx.send(()).expect("主线程存活");
        block(&self.resume);
        // 第二步：停机窗后补入队 ⇒ 恒拒（shutdown 后不新增队列条目）。
        let admitted = pool.offer(task);
        assert!(!admitted, "停机窗后 offer 必拒");
        drop(popped); // 责任窗：popped 既不在队（不被 drain）也未被池执行 ⇒ 双丢
        Ok(())
    }
}

#[test]
fn pop_oldest_offer_two_step_window_drops_both_sides_on_shutdown() {
    let ran_filler = Arc::new(AtomicUsize::new(0));
    let ran_third = Arc::new(AtomicUsize::new(0));

    let (popped_tx, popped_rx) = mpsc::channel();
    let resume = new_gate();
    let policy = Arc::new(TwoStepWindowPolicy {
        popped_tx,
        resume: Arc::clone(&resume),
    });
    let pool = Arc::new(ThreadPool::with_policy(
        ThreadPoolTuning::new(1, 1, 1),
        policy,
    ));

    let blocker_gate = new_gate();
    {
        let (g, ran) = (Arc::clone(&blocker_gate), Arc::new(AtomicUsize::new(0)));
        pool.execute(move || {
            ran.fetch_add(1, Ordering::SeqCst);
            block(&g);
        })
        .expect("blocker 提交时队列恒空必接收");
    }
    wait_until("blocker 认领", || pool.metrics().busy == 1);
    {
        let r = Arc::clone(&ran_filler);
        pool.execute(move || {
            r.fetch_add(1, Ordering::SeqCst);
        })
        .expect("filler 入队 1/1");
    }
    assert_eq!(pool.metrics().queue_len, 1, "队列满前置");

    // 第三件独立线程提交：拒绝策略在该线程内构造两步窗（禁在主线程自阻塞）。
    let rejecter = {
        let (pool, r) = (Arc::clone(&pool), Arc::clone(&ran_third));
        thread::spawn(move || {
            pool.execute(move || {
                r.fetch_add(1, Ordering::SeqCst);
            })
            .expect("两步窗策略 Ok 消化第三件");
        })
    };
    popped_rx
        .recv_timeout(HANDOFF)
        .expect("策略已 pop（窗前半）");
    pool.shutdown(); // 窗内停机
    open(&resume); // 放行 offer → 必拒 → 双丢落定
    rejecter.join().expect("拒绝线程不 panic");

    open(&blocker_gate);
    pool.join();

    let m = pool.metrics();
    // 判别点：若产品用 replace_oldest（单临界区）语义，filler 要么留队被
    // drain（ran_filler==1）要么被换血出队但第三件入队（ran_third==1）——
    // 永不双丢。两步组合在窗内两边都丢 = 非事务的事实证明。
    assert_eq!(
        ran_filler.load(Ordering::SeqCst),
        0,
        "两步窗：popped 任务已离队且永不被池执行"
    );
    assert_eq!(
        ran_third.load(Ordering::SeqCst),
        0,
        "两步窗：offer 恒拒 ⇒ 新任务在策略内丢弃"
    );
    assert_eq!(m.completed, 1, "仅 blocker 被 worker 执行");
    assert_eq!(m.rejected, 1, "第三件走策略分派（rejected 分账）");
    assert_eq!(
        m.discarded, 0,
        "两步组合不经 replace_oldest 的 discarded 账"
    );
}

// ── G47-4b：replace_oldest 单临界区原子（并发 shutdown 竞态恰一存一）─────

/// 竞态策略：拒绝回调与 shutdown 线程在 barrier 对齐后同时开跑——
/// 策略体就是 `replace_oldest(task)` 原样透传（DiscardOldest 的实现面）。
struct RaceReplacePolicy {
    start: Arc<Barrier>,
}

impl RejectPolicy for RaceReplacePolicy {
    fn on_reject(&self, task: Task, pool: &PoolHandle) -> Result<(), Task> {
        self.start.wait();
        pool.replace_oldest(task)
    }
}

#[test]
fn replace_oldest_atomic_never_loses_both_under_shutdown_race() {
    // 两臂分布留痕（不作断言——交错方向归 OS 调度；两臂分支断言各自独立成立）。
    let mut ok_rounds = 0usize;
    let mut err_rounds = 0usize;
    for round in 0..64 {
        let ran_replace = Arc::new(AtomicUsize::new(0));
        let ran_filler = Arc::new(AtomicUsize::new(0));

        let start = Arc::new(Barrier::new(2));
        let pool = Arc::new(ThreadPool::with_policy(
            ThreadPoolTuning::new(1, 1, 1),
            Arc::new(RaceReplacePolicy {
                start: Arc::clone(&start),
            }),
        ));

        let blocker_gate = new_gate();
        {
            let (g, ran) = (Arc::clone(&blocker_gate), Arc::new(AtomicUsize::new(0)));
            pool.execute(move || {
                ran.fetch_add(1, Ordering::SeqCst);
                block(&g);
            })
            .expect("blocker 提交");
        }
        wait_until(&format!("round {round}: blocker 认领"), || {
            pool.metrics().busy == 1
        });
        {
            let r = Arc::clone(&ran_filler);
            pool.execute(move || {
                r.fetch_add(1, Ordering::SeqCst);
            })
            .expect("filler 入队");
        }
        assert_eq!(pool.metrics().queue_len, 1);

        // 第三件在主线程提交（策略体在主线程 barrier 等齐）；shutdown 独立线程
        // 对齐后并发——「判停机/判满/pop/push」若非单临界区，窗内即现双丢。
        let shutdowner = {
            let (pool, start) = (Arc::clone(&pool), Arc::clone(&start));
            thread::spawn(move || {
                start.wait();
                pool.shutdown();
            })
        };
        let rr = Arc::clone(&ran_replace);
        let exec = pool.execute(move || {
            rr.fetch_add(1, Ordering::SeqCst);
        });
        shutdowner.join().expect("shutdown 线程不 panic");

        open(&blocker_gate);
        pool.join();

        let m = pool.metrics();
        match exec {
            // replace 先行：队头 filler 被弃（discarded 分账）、新任务入队被 drain。
            Ok(()) => {
                ok_rounds += 1;
                assert_eq!(m.discarded, 1, "round {round}: Ok 臂必弃队头");
                assert_eq!(ran_replace.load(Ordering::SeqCst), 1, "round {round}");
                assert_eq!(ran_filler.load(Ordering::SeqCst), 0, "round {round}");
            }
            // shutdown 先行：新任务原样退还（调用方不执行）、filler 已接收被 drain。
            Err(rejected) => {
                err_rounds += 1;
                drop(rejected);
                assert_eq!(m.discarded, 0, "round {round}: Err 臂不动队列账");
                assert_eq!(ran_replace.load(Ordering::SeqCst), 0, "round {round}");
                assert_eq!(ran_filler.load(Ordering::SeqCst), 1, "round {round}");
            }
        }
        assert_eq!(
            ran_replace.load(Ordering::SeqCst) + ran_filler.load(Ordering::SeqCst),
            1,
            "round {round}: 恰一存一——永不双丢（两步实现会 0+0 破不变量）"
        );
    }
    println!("race arms: ok(replace-first)={ok_rounds} err(shutdown-first)={err_rounds}");
}

// ── G48-4：共享 ByteBudget × 跨池 resize 交错对账 ────────────────────────

/// 借一块并填充到恰 8192 字节（weight = capacity，同 tests/object_pool.rs 装置）。
fn fill_8k(pool: &ObjectPool<Vec<u8>>) -> Pooled<'_, Vec<u8>> {
    let mut buf = pool.acquire();
    buf.resize(8192, 0u8);
    buf
}

#[test]
fn shared_byte_budget_resize_unlocks_sibling_pool_return() {
    let total: usize = 2 * 8192;
    let budget = Arc::new(ByteBudget::new(total));
    let mk = || {
        ObjectPool::with_shared_byte_quota(
            4,
            4,
            Vec::<u8>::new,
            Arc::clone(&budget),
            |v: &Vec<u8>| v.capacity(),
        )
    };
    let a = mk();
    let b = mk();

    // t1：A 归还 2×8k ⇒ 共享预算占满。
    {
        let x = fill_8k(&a);
        let y = fill_8k(&a);
        drop(x);
        drop(y);
    }
    assert_eq!(a.metrics().core.idle, 2);
    assert_eq!(budget.available(), 0, "A 池认领全部共享余额");

    // t2：B 归还被拒（预算零余额）——多池仲裁前置。
    drop(fill_8k(&b));
    assert_eq!(b.metrics().core.idle, 0);

    // t3（缺口核心）：A 池 resize 收缩 idle_cap 2→1 ⇒ 裁剪超额 idle，
    // 字节回卷**共享**账本——这是跨池可见的释放。
    a.resize(ObjectPoolTuning {
        max: 4,
        idle_cap: 1,
    })
    .expect("合法收缩");
    assert_eq!(a.metrics().core.idle, 1, "裁剪后 A 剩 1 件");
    assert_eq!(
        budget.available(),
        8192,
        "A 池 resize 释放字节回卷共享账本（非 A 私账）"
    );

    // t4：A 腾出的余额解锁 B 归还——跨池 resize×return 的确定性交错落点。
    drop(fill_8k(&b));
    assert_eq!(b.metrics().core.idle, 1, "B 归还被接纳");
    assert_eq!(budget.available(), 0);

    // t5：A 借出持有（借出即回卷认领）⇒ 余额回升；B resize 收对象轴
    // （max 4→1，idle_cap 不变）——对象轴操作不得触碰字节账。
    let held = a.acquire();
    assert_eq!(a.metrics().core.idle, 0);
    assert_eq!(budget.available(), 8192, "借出回卷认领");
    b.resize(ObjectPoolTuning {
        max: 1,
        idle_cap: 1,
    })
    .expect("对象轴收缩");
    assert_eq!(b.metrics().core.idle, 1, "对象轴缩不动 idle 字节账");
    assert_eq!(budget.available(), 8192);

    // t6：B 再归还 ⇒ 对象轴（idle_cap 满）拒收，dropped_overflow 分账，
    // 字节轴读数原封不动——两轴独立对账。
    drop(fill_8k(&b));
    let mb = b.metrics();
    assert_eq!(mb.core.idle, 1);
    assert_eq!(mb.core.dropped_overflow, 1, "对象轴拒收（非字节轴因）");
    assert_eq!(budget.available(), 8192, "对象轴操作不触碰字节账");

    // 总账守恒：available + 在池认领 == total（借出件认领已回卷）。
    let parked = (a.metrics().core.idle + b.metrics().core.idle) * 8192;
    assert_eq!(budget.available() + parked, total, "共享账本全程守恒");

    // 收尾：A 借出件归还回池（idle_cap=1 有位、余额恰够）⇒ 认领回账。
    drop(held);
    assert_eq!(a.metrics().core.idle, 1);
    assert_eq!(
        budget.available(),
        0,
        "归还认领回账：available+Σidle==total"
    );
}

// ── G49-5：CallerRuns 多提交者 × resize × shutdown 三元确定性交错 ────────

#[test]
fn caller_runs_multi_submitter_resize_shutdown_triple_interleave() {
    let buffers = Arc::new(ObjectPool::<Vec<u8>>::new(1, 1, Vec::new));
    // core1/max2/cap1：resize 有扩容空间，队列满时走策略。
    let ptp = Arc::new(PooledThreadPool::with_caller_runs(
        Arc::clone(&buffers),
        ThreadPoolTuning::new(1, 2, 1),
    ));

    // blocker 占住唯一 worker 与宇宙唯一缓冲件（直至收尾放行）⇒ 此后全部
    // acquire 降级直构，degraded/constructed 全额确定性。
    let blocker_gate = new_gate();
    {
        let g = Arc::clone(&blocker_gate);
        ptp.submit(move |_: &mut Vec<u8>| block(&g))
            .expect("blocker 提交时队列恒空必接收");
    }
    wait_until("blocker 认领且宇宙件已建", || {
        let m = ptp.threads().metrics();
        m.busy == 1 && buffers.metrics().constructed == 1
    });

    // 两提交者 × 三相位（pre / resize 后 mid / shutdown 后 post），闸推进。
    let phases: [Arc<AtomicUsize>; 3] = [
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    ];
    let mid_gate = new_gate();
    let post_gate = new_gate();
    let mut submitters = Vec::new();
    for _ in 0..2 {
        let (ptp, mid, post) = (
            Arc::clone(&ptp),
            Arc::clone(&mid_gate),
            Arc::clone(&post_gate),
        );
        let counters = (
            Arc::clone(&phases[0]),
            Arc::clone(&phases[1]),
            Arc::clone(&phases[2]),
        );
        submitters.push(thread::spawn(move || {
            let (c0, c1, c2) = counters;
            ptp.submit(move |_: &mut Vec<u8>| {
                c0.fetch_add(1, Ordering::SeqCst);
            })
            .expect("pre 件必消化");
            block(&mid);
            ptp.submit(move |_: &mut Vec<u8>| {
                c1.fetch_add(1, Ordering::SeqCst);
            })
            .expect("mid 件必消化");
            block(&post);
            ptp.submit(move |_: &mut Vec<u8>| {
                c2.fetch_add(1, Ordering::SeqCst);
            })
            .expect("post 件（停机档 CallerRuns）必 Ok 消化");
        }));
    }

    // 主线程推进：resize 扩容生效后再放 mid；shutdown 完成后再放 post。
    ptp.threads()
        .resize(ThreadPoolTuning::new(2, 2, 1))
        .expect("扩容到 core=2");
    wait_until("第二 worker 到位", || {
        ptp.threads().metrics().workers == 2
    });
    open(&mid_gate);
    ptp.threads().shutdown();
    open(&post_gate);

    for handle in submitters {
        handle.join().expect("提交者不 panic");
    }
    // 六件提交完毕且 shutdown 已发：先等 graceful drain 收敛（queue 空、busy 只剩
    // blocker）——此窗口内宇宙件仍被 blocker 持有 ⇒ 认领件必降级直构，degraded
    // 读数由此定格。禁先放 blocker：认领晚于归还的任务会合法复用宇宙件（非降级
    // 路径），degraded==6 将退化为交错竞猜。
    wait_until("非 blocker 任务全部执行完", || {
        let tm = ptp.threads().metrics();
        tm.queue_len == 0 && tm.busy == 1
    });
    open(&blocker_gate);
    ptp.threads().join();

    // 三相位零丢失：每相位恰 2 件全部执行（worker 认领或提交线程内联）。
    assert_eq!(phases[0].load(Ordering::SeqCst), 2, "pre 相位零丢失");
    assert_eq!(
        phases[1].load(Ordering::SeqCst),
        2,
        "mid 相位（resize 后）零丢失"
    );
    assert_eq!(
        phases[2].load(Ordering::SeqCst),
        2,
        "post 相位（shutdown 后）CallerRuns 仍内联执行"
    );

    let tm = ptp.threads().metrics();
    // 恰一分账：blocker（入队）+ 六件（worker 认领→completed / 策略内联→rejected）。
    assert_eq!(
        tm.completed + tm.rejected,
        7,
        "blocker + 六件各恰一账（completed/rejected 不重叠不遗漏）"
    );
    assert!(tm.completed >= 1, "blocker 必被 worker 执行");
    assert_eq!(tm.task_panics, 0);

    // 降级轴全额留痕：宇宙唯一件被 blocker 持有至收尾 ⇒ 六件全降级直构。
    let m = buffers.metrics();
    assert_eq!(m.degraded, 6, "六件全部降级直构（宇宙被 blocker 占满）");
    assert_eq!(m.constructed, 7, "宇宙件 1 + 降级件 6");
    assert_eq!(m.core.borrowed, 0, "全部归还回卷（degraded 件归还即销毁）");
    assert_eq!(m.core.idle, 1, "宇宙件回池");
    assert_eq!(ptp.threads().metrics().workers, 0, "停机终态清零");
}
