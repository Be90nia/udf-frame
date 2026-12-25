//! IT-14..IT-16。

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use crate::objpool::ObjectPool;

use super::core::WorkerLocal;
use super::tests::{
    ManualClock, assert_masks_zero_and_queues_empty, base_builder, opts, park_gate_ex, recv3,
};
use super::*;

struct DropObj {
    tag: usize,
    drops: Arc<AtomicUsize>,
}

impl Drop for DropObj {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::Relaxed);
    }
}

/// MUT-13 对账探针替身：`ObjectPool::release` 与 `Owned.pool` 为 objpool 模块私有，
/// 产品包装层物理上无法越界调用（架构免疫二次 release）。本探针在测试侧计量每次
/// `Owned::detach()` 对应的真实宇宙释放次数，MUT-13 变异在其后多加一次释放计数/重复释放。
fn detach_for_return_probe<T>(owned: crate::objpool::Owned<T>, release_calls: &AtomicUsize) -> T {
    release_calls.fetch_add(1, Ordering::Relaxed);
    let raw = owned.detach();
    // MUT-13-MUTATION-POINT: detach 后额外一次宇宙释放记账
    raw
}

fn universe_alive(pool: &ObjectPool<DropObj>) -> usize {
    pool.shard_quotas().iter().map(|q| q.alive).sum()
}

#[test]
fn it14_drop_on_return_delayed_after_join() {
    let drops = Arc::new(AtomicUsize::new(0));
    let drops_f = Arc::clone(&drops);
    let pool = Arc::new(ObjectPool::new(4, 4, move || DropObj {
        tag: 1,
        drops: Arc::clone(&drops_f),
    }));
    let ex = base_builder(1, 2, 1)
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("slot 0");

    let idle0 = pool.metrics().core.idle;
    let alive0 = universe_alive(&pool);

    let owned = pool.acquire_owned();
    let shared_main = ex.wrap_shared(owned);
    let shared_task = shared_main.clone();

    let (started_tx, started_rx) = mpsc::channel::<()>();
    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, false),
            handle: shared_task,
            job: move |_, s: SharedPooled<DropObj>| {
                started_tx.send(()).ok();
                thread::sleep(Duration::from_millis(230));
                TaskExit::Completed(s.tag)
            },
        })
        .expect("submit");
    recv3(&started_rx);
    let timeout_at = Instant::now();
    assert_eq!(
        h.wait_timeout(Duration::from_millis(10)),
        WaitOutcome::TimedOut
    );

    let report = ex.join(); // close(DropOnReturn 策略 pool_open=false) + join
    assert_eq!(report.workers_joined, 1);
    assert_eq!(h.outcome(), Some(TaskOutcome::Completed));

    {
        let m = pool.metrics();
        assert_eq!(
            m.core.idle, idle0,
            "object must NOT be in idle while main holds SharedPooled"
        );
        assert_eq!(
            m.core.borrowed, 1,
            "object still borrowed out to main's last ref"
        );
        assert_eq!(
            drops.load(Ordering::Relaxed),
            0,
            "not destroyed while main holds last ref"
        );
        assert_eq!(
            universe_alive(&pool),
            alive0 + 1,
            "universe alive occupied by held object"
        );
    }

    // 外部延迟至少 200ms（自 timeout 起算）再 drop 最后一份 SharedPooled
    let elapsed = timeout_at.elapsed();
    if elapsed < Duration::from_millis(200) {
        thread::sleep(Duration::from_millis(200) - elapsed);
    }
    drop(shared_main);

    {
        let m = pool.metrics();
        assert_eq!(
            m.core.idle, idle0,
            "DropOnReturn after close must NOT put object into idle"
        );
        assert_eq!(m.core.borrowed, 0, "detach released borrowed count once");
        assert_eq!(
            drops.load(Ordering::Relaxed),
            1,
            "object destroyed exactly once"
        );
        assert_eq!(
            universe_alive(&pool),
            alive0,
            "universe alive quota returned to baseline"
        );
        assert_eq!(m.core.max, 4, "pool max configuration unchanged");
        assert_eq!(m.panic_dropped, 0);
    }

    // 宇宙配额既未泄漏也未被二次多扣：池仍可正常借满 max=4 个对象
    let mut again = Vec::new();
    for _ in 0..4 {
        again.push(pool.acquire_owned());
    }
    assert_eq!(pool.metrics().core.borrowed, 4);
    drop(again);
    assert_eq!(pool.metrics().core.borrowed, 0);

    // MUT-13 夹具对账：两次 detach 必须恰好对应两次释放计数与两次宇宙配额回卷
    let rel_calls = AtomicUsize::new(0);
    let o1 = pool.acquire_owned();
    let o2 = pool.acquire_owned();
    let alive_before_detach = universe_alive(&pool);
    let r1 = detach_for_return_probe(o1, &rel_calls);
    let r2 = detach_for_return_probe(o2, &rel_calls);
    drop((r1, r2));
    assert_eq!(
        rel_calls.load(Ordering::Relaxed),
        2,
        "one detach == one universe release"
    );
    assert_eq!(pool.metrics().core.borrowed, 0);
    assert_eq!(
        universe_alive(&pool),
        alive_before_detach - 2,
        "two detaches release exactly two universe slots"
    );
}

struct ClockProxy(Arc<ManualClock>);

impl BasinClock for ClockProxy {
    fn now(&self) -> Instant {
        self.0.current()
    }
}

#[test]
#[allow(deprecated)] // legacy 动态档插件观察口（gh-346，函数级最小豁免）
fn it15_auto_tier_hysteresis_manual_clock() {
    let clock = ManualClock::new();
    let t_start = clock.current();
    let cfg = AutoTierConfig {
        initial_tier: 1,
        max_tier: 3,
        rise_threshold: 10,
        fall_threshold: 4,
        hold_window: Duration::from_millis(10),
        settle_window: Duration::from_millis(10),
        cooldown: Duration::from_millis(40),
    };
    let (ex, gate) = park_gate_ex(
        Executor::builder(2, 4)
            .mode(ExecutorMode::DynamicTierPlugin { cfg })
            .sticky_mode(StickyMode::BoundedStickyImmersion {
                max_batch_q: 4,
                max_slice_t: Duration::from_secs(60),
            })
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .worker_count(1)
            .with_clock(ClockProxy(Arc::clone(&clock))),
    );
    let c0 = ex.class_id(0).expect("slot 0");
    let local_init = || WorkerLocal {
        cur_basin: None,
        consumed_in_sticky: 0,
        sticky_started_at: clock.current(),
        pops_since_clock: 0,
    };

    // ① 造深度 11 > rise_threshold(10)
    let mut depth_handles = Vec::new();
    for _ in 0..11 {
        depth_handles.push(
            ex.submit(SubmitItem {
                options: opts(0, c0, true),
                handle: (),
                job: |_, _| TaskExit::Completed(()),
            })
            .expect("submit depth task"),
        );
    }
    assert_eq!(ex.metrics_snapshot().class_queue_depth[0], 11);
    ex.debug_evaluate_tiers_now();
    assert_eq!(
        ex.auto_tier_snapshot()[0],
        1,
        "before hold_window elapsed tier unchanged"
    );
    clock.advance(cfg.hold_window);
    ex.debug_evaluate_tiers_now();
    assert_eq!(
        ex.auto_tier_snapshot()[0],
        2,
        "after hold_window rises from 1 to 2"
    );

    // ② 冷却期内（cooldown/2、再推进 cooldown/4 仍 < cooldown）不变档
    clock.advance(Duration::from_millis(cfg.cooldown.as_millis() as u64 / 2));
    ex.debug_evaluate_tiers_now();
    assert_eq!(ex.auto_tier_snapshot()[0], 2, "tier 2 inside cooldown/2");
    clock.advance(Duration::from_millis(cfg.cooldown.as_millis() as u64 / 4));
    ex.debug_evaluate_tiers_now();
    assert_eq!(
        ex.auto_tier_snapshot()[0],
        2,
        "tier must stay 2 inside cooldown even if hold_window would otherwise elapse"
    );
    clock.advance(Duration::from_millis(5)); // 距变档累计 35ms < cooldown 40ms
    ex.debug_evaluate_tiers_now();
    assert_eq!(ex.auto_tier_snapshot()[0], 2);

    // ③ 消费至滞回带 [fall_threshold, rise_threshold] = [4, 10]（取 7），超过 cooldown 后仍层 2
    clock.advance(Duration::from_millis(35)); // 累计 80ms，距上次变档（10ms 处）70ms > cooldown 40ms
    let mut local = local_init();
    for _ in 0..4 {
        super::tests::unit_claim_and_dispose(&ex.core, &mut local);
    }
    assert_eq!(ex.metrics_snapshot().class_queue_depth[0], 7);
    ex.debug_evaluate_tiers_now();
    assert_eq!(ex.auto_tier_snapshot()[0], 2);
    clock.advance(cfg.settle_window);
    ex.debug_evaluate_tiers_now();
    assert_eq!(
        ex.auto_tier_snapshot()[0],
        2,
        "hysteresis band must hold tier steady"
    );

    // ④ 消费至 depth=3 < fall_threshold：先评估记 below_since，再推进 settle_window，再评估降到 1
    for _ in 0..4 {
        super::tests::unit_claim_and_dispose(&ex.core, &mut local);
    }
    assert_eq!(ex.metrics_snapshot().class_queue_depth[0], 3);
    ex.debug_evaluate_tiers_now(); // 初始化 below_since = now
    assert_eq!(
        ex.auto_tier_snapshot()[0],
        2,
        "before settle_window elapsed fall not yet applied"
    );
    clock.advance(cfg.settle_window);
    ex.debug_evaluate_tiers_now();
    assert_eq!(
        ex.auto_tier_snapshot()[0],
        1,
        "after settle_window falls from 2 to 1"
    );

    let (rise, fall) = ex.auto_tier_counts();
    assert!(
        rise[0] >= 1 && fall[0] >= 1,
        "rise_count={} fall_count={}",
        rise[0],
        fall[0]
    );
    assert!(
        rise.iter().sum::<u64>() > 0 && fall.iter().sum::<u64>() > 0,
        "self-check rise>0 && fall>0"
    );
    let total_changes = rise[0] + fall[0];
    let elapsed = clock.current().saturating_duration_since(t_start);
    let max_allowed = elapsed.as_nanos() / cfg.cooldown.as_nanos() + 1;
    assert!(
        (total_changes as u128) <= max_allowed,
        "changes {total_changes} <= floor(Δ/cooldown)+1 = {max_allowed}"
    );

    gate.open();
    drop(depth_handles);
    let _ = ex.join();
}

#[test]
fn it16_aging_global_oldest_dispatch_bound() {
    const M: u64 = 32;
    let ex = Executor::builder(2, 2)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(Some(M))
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(4)
        .build()
        .expect("build");
    let c0 = ex.class_id(0).expect("c0");
    let c1 = ex.class_id(1).expect("c1");

    struct Obs {
        unserved: BTreeSet<u64>,
        window_oldest: Option<u64>,
        window_others: u64,
        max_others: u64,
        bucket_last_seq: HashMap<(usize, usize), u64>,
        fifo_violations: u64,
        claims: u64,
    }
    let obs = Arc::new(std::sync::Mutex::new(Obs {
        unserved: BTreeSet::new(),
        window_oldest: None,
        window_others: 0,
        max_others: 0,
        bucket_last_seq: HashMap::new(),
        fifo_violations: 0,
        claims: 0,
    }));

    let obs_enq = Arc::clone(&obs);
    let obs_clm = Arc::clone(&obs);
    super::tests::set_hook(&ex, |h| {
        h.on_enqueue_event = Some(Arc::new(move |first_seq: u64, count: usize| {
            let mut o = obs_enq.lock().unwrap_or_else(PoisonError::into_inner);
            for s in first_seq..first_seq.saturating_add(count as u64) {
                o.unserved.insert(s);
            }
            if o.window_oldest.is_none() {
                o.window_oldest = o.unserved.iter().next().copied();
                o.window_others = 0;
            }
        }));
        h.on_claim_event = Some(Arc::new(move |t: usize, c: usize, seq: u64| {
            let mut o = obs_clm.lock().unwrap_or_else(PoisonError::into_inner);
            o.claims = o.claims.saturating_add(1);
            if let Some(prev) = o.bucket_last_seq.insert((t, c), seq) {
                if seq <= prev {
                    o.fifo_violations += 1;
                }
            }
            o.unserved.remove(&seq);
            match o.window_oldest {
                Some(w) if w == seq => {
                    o.max_others = o.max_others.max(o.window_others);
                    o.window_oldest = o.unserved.iter().next().copied();
                    o.window_others = 0;
                }
                Some(_) => {
                    o.window_others = o.window_others.saturating_add(1);
                }
                None => {
                    o.window_oldest = o.unserved.iter().next().copied();
                    o.window_others = 0;
                }
            }
        }));
    });
    let mut handles = Vec::new();

    // 先放一批低档老任务作为「全局最老 Ready」候选，再持续注入高档 2ms 长任务与低档洪泛
    for i in 0..40u32 {
        handles.push(
            ex.submit(SubmitItem {
                options: opts(0, c0, false),
                handle: i,
                job: |_, v| {
                    thread::sleep(Duration::from_millis(1));
                    TaskExit::Completed(v)
                },
            })
            .expect("seed low"),
        );
    }
    thread::scope(|s| {
        s.spawn(|| {
            for i in 0..30u32 {
                for _ in 0..4 {
                    if ex
                        .submit(SubmitItem {
                            options: opts(0, c0, false),
                            handle: i,
                            job: |_, _| {
                                thread::sleep(Duration::from_micros(300));
                                TaskExit::Completed(())
                            },
                        })
                        .is_err()
                    {
                        panic!("unexpected reject in open executor");
                    }
                }
            }
        });
        for _ in 0..48u32 {
            handles.push(
                ex.submit(SubmitItem {
                    options: opts(1, c1, false),
                    handle: 1,
                    job: |_, v| {
                        thread::sleep(Duration::from_millis(2));
                        TaskExit::Completed(v)
                    },
                })
                .expect("high 2ms task"),
            );
        }
    });

    let core_ref = Arc::clone(&ex.core);
    let _ = ex.join();
    {
        let o = obs.lock().unwrap_or_else(PoisonError::into_inner);
        assert!(o.claims > 0);
        assert_eq!(
            o.fifo_violations, 0,
            "same-bucket FIFO must never be violated"
        );
        assert!(
            o.max_others <= M,
            "global oldest Ready non-self dispatch window {} must be <= M={M}",
            o.max_others
        );
        assert!(o.unserved.is_empty());
    }
    assert!(
        handles
            .iter()
            .all(|h| h.outcome() == Some(TaskOutcome::Completed))
    );
    assert_masks_zero_and_queues_empty(&core_ref);
}
