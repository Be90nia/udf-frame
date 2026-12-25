//! 变异杀红定向测试（MUT-07/08/10/14/16/19）与公开边界、配置校验、守恒反例自检。

use std::sync::Weak;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;

use crate::objpool::{ByteBudget, ObjectPool};

use super::core;
use super::tests::{
    DropCounter, ManualClock, RECV_TIMEOUT, base_builder, charge_of, opts, park_gate_ex, set_hook,
    unit_claim_and_dispose,
};
use super::*;

struct ClockP(Arc<ManualClock>);

impl BasinClock for ClockP {
    fn now(&self) -> Instant {
        self.0.current()
    }
}

fn fresh_local() -> WorkerLocalAlias {
    WorkerLocalAlias {
        cur_basin: None,
        consumed_in_sticky: 0,
        sticky_started_at: Instant::now(),
        pops_since_clock: 0,
    }
}

type WorkerLocalAlias = core::WorkerLocal;

// MUT-07：StickyFIFO 必须留在当前盆直到排空，不强制每次重选最高档
#[test]
fn sticky_fifo_keeps_current_basin_until_drained() {
    let (ex, gate) = park_gate_ex(base_builder(1, 2, 1));
    let c0 = ex.class_id(0).expect("slot 0");
    let mut low_handles = Vec::new();
    let mut low_ids = std::collections::HashSet::new();
    for _ in 0..6 {
        let h = ex
            .submit(SubmitItem {
                options: opts(0, c0, true),
                handle: (),
                job: |_, _| TaskExit::Completed(()),
            })
            .expect("low submit");
        low_ids.insert(h.task_id());
        low_handles.push(h);
    }
    let mut local = fresh_local();
    let first = unit_claim_and_dispose(&ex.core, &mut local).expect("first claim low");
    assert!(low_ids.contains(&first));
    assert_eq!(local.cur_basin, Some((0, 0)));

    // 当前盆尚未排空时新到 3 个高档任务：StickyFIFO 必须先排空当前盆
    let mut high_ids = std::collections::HashSet::new();
    let mut high_handles = Vec::new();
    for _ in 0..3 {
        let h = ex
            .submit(SubmitItem {
                options: opts(1, c0, true),
                handle: (),
                job: |_, _| TaskExit::Completed(()),
            })
            .expect("high submit");
        high_ids.insert(h.task_id());
        high_handles.push(h);
    }

    for step in 0..5 {
        let id = unit_claim_and_dispose(&ex.core, &mut local).expect("low continues");
        assert!(
            low_ids.contains(&id) && !high_ids.contains(&id),
            "StickyFIFO must finish current basin before switching (step {step}, got {id})"
        );
    }
    for _ in 0..3 {
        let id = unit_claim_and_dispose(&ex.core, &mut local).expect("high after drain");
        assert!(
            high_ids.contains(&id),
            "after low basin drained, high basin pops"
        );
    }
    gate.open();
    drop(low_handles);
    drop(high_handles);
    let _ = ex.join();
}

// MUT-08：BoundedStickyImmersion 必须受 max_batch_q 约束重选
#[test]
fn bounded_sticky_respects_q_limit() {
    let clock = ManualClock::new();
    let (ex, gate) = park_gate_ex(
        base_builder(1, 2, 1)
            .sticky_mode(StickyMode::BoundedStickyImmersion {
                max_batch_q: 4,
                max_slice_t: Duration::from_secs(60),
            })
            .with_clock(ClockP(clock)),
    );
    let c0 = ex.class_id(0).expect("slot 0");
    let mut low_ids = std::collections::HashSet::new();
    let mut low_handles = Vec::new();
    for _ in 0..20 {
        let h = ex
            .submit(SubmitItem {
                options: opts(0, c0, true),
                handle: (),
                job: |_, _| TaskExit::Completed(()),
            })
            .expect("low submit");
        low_ids.insert(h.task_id());
        low_handles.push(h);
    }
    let mut local = fresh_local();
    let first = unit_claim_and_dispose(&ex.core, &mut local).expect("first low");
    assert!(low_ids.contains(&first));
    assert_eq!(local.consumed_in_sticky, 1);

    let mut high_ids = std::collections::HashSet::new();
    let mut high_handles = Vec::new();
    for _ in 0..3 {
        let h = ex
            .submit(SubmitItem {
                options: opts(1, c0, true),
                handle: (),
                job: |_, _| TaskExit::Completed(()),
            })
            .expect("high submit");
        high_ids.insert(h.task_id());
        high_handles.push(h);
    }

    let mut first_high_idx = usize::MAX;
    for idx in 0..20 {
        match unit_claim_and_dispose(&ex.core, &mut local) {
            Some(id) if high_ids.contains(&id) => {
                first_high_idx = idx;
                break;
            }
            Some(id) => assert!(low_ids.contains(&id)),
            None => break,
        }
    }
    assert_eq!(
        first_high_idx, 3,
        "after 1 initial + 3 more low pops (consumed=4 = Q), 4th loop claim must reselect high tier"
    );
    gate.open();
    drop(low_handles);
    drop(high_handles);
    let _ = ex.join();
}

// MUT-10：fall_threshold < rise_threshold 硬校验
#[test]
#[allow(deprecated)] // legacy 动态档插件配置面（gh-346，函数级最小豁免）
fn auto_tier_config_rejects_invalid_thresholds() {
    let mk = |fall: usize, rise: usize| {
        Executor::builder(2, 4)
            .mode(ExecutorMode::DynamicTierPlugin {
                cfg: AutoTierConfig {
                    initial_tier: 1,
                    max_tier: 3,
                    rise_threshold: rise,
                    fall_threshold: fall,
                    hold_window: Duration::from_millis(5),
                    settle_window: Duration::from_millis(5),
                    cooldown: Duration::from_millis(20),
                },
            })
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .worker_count(1)
            .build()
    };
    assert_eq!(
        mk(16, 16).unwrap_err(),
        ConfigError::InvalidAutoTierThresholds
    );
    assert_eq!(
        mk(32, 16).unwrap_err(),
        ConfigError::InvalidAutoTierThresholds
    );
}

#[test]
#[allow(deprecated)] // legacy 动态档插件配置面（gh-346，函数级最小豁免）
fn builder_and_config_validation() {
    assert_eq!(
        Executor::builder(1, 0)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(None)
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::InvalidWeightTierCount
    );
    assert_eq!(
        Executor::builder(1, 9)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(None)
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::InvalidWeightTierCount
    );
    assert_eq!(
        Executor::builder(0, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(None)
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::InvalidClassCount
    );
    assert_eq!(
        Executor::builder(65, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(None)
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::InvalidClassCount
    );
    for n in [0usize, 1025] {
        assert_eq!(
            base_builder(1, 2, n).build().unwrap_err(),
            ConfigError::InvalidWorkerCount
        );
    }
    assert_eq!(
        Executor::builder(1, 2)
            .fairness_dispatch_cap(None)
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::StickyModeRequired
    );
    assert_eq!(
        Executor::builder(1, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::FairnessCapRequired
    );
    assert_eq!(
        Executor::builder(1, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(0))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::InvalidFairnessCap
    );
    assert_eq!(
        Executor::builder(1, 2)
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(None)
            .build()
            .unwrap_err(),
        ConfigError::ClosePolicyRequired
    );
    assert_eq!(
        Executor::builder(1, 2)
            .sticky_mode(StickyMode::BoundedStickyImmersion {
                max_batch_q: 0,
                max_slice_t: Duration::from_millis(2),
            })
            .fairness_dispatch_cap(None)
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::InvalidStickyBatch
    );
    assert_eq!(
        Executor::builder(1, 3)
            .mode(ExecutorMode::DynamicTierPlugin {
                cfg: AutoTierConfig::default(),
            })
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::DynamicTierRequiresFourTiers
    );
    for bad_cap in [None, Some(0)] {
        assert_eq!(
            Executor::builder(1, 4)
                .mode(ExecutorMode::DynamicTierPlugin {
                    cfg: AutoTierConfig::default(),
                })
                .sticky_mode(StickyMode::StickyFIFO)
                .fairness_dispatch_cap(bad_cap)
                .close_pool_policy(ClosePoolPolicy::RetainIdle)
                .build()
                .unwrap_err(),
            ConfigError::DynamicTierRequiresFairnessCap
        );
    }
    for bad_cfg in [
        AutoTierConfig {
            initial_tier: 0,
            ..AutoTierConfig::default()
        },
        AutoTierConfig {
            initial_tier: 2,
            ..AutoTierConfig::default()
        },
        AutoTierConfig {
            max_tier: 4,
            ..AutoTierConfig::default()
        },
    ] {
        assert_eq!(
            Executor::builder(1, 4)
                .mode(ExecutorMode::DynamicTierPlugin { cfg: bad_cfg })
                .sticky_mode(StickyMode::StickyFIFO)
                .fairness_dispatch_cap(Some(64))
                .close_pool_policy(ClosePoolPolicy::RetainIdle)
                .build()
                .unwrap_err(),
            ConfigError::InvalidAutoTierConfig
        );
    }
    let bad_cd = AutoTierConfig {
        cooldown: Duration::from_millis(2),
        ..AutoTierConfig::default()
    };
    assert_eq!(
        Executor::builder(1, 4)
            .mode(ExecutorMode::DynamicTierPlugin { cfg: bad_cd })
            .sticky_mode(StickyMode::StickyFIFO)
            .fairness_dispatch_cap(Some(64))
            .close_pool_policy(ClosePoolPolicy::RetainIdle)
            .build()
            .unwrap_err(),
        ConfigError::InvalidAutoTierCooldown
    );
    assert!(matches!(
        base_builder(1, 2, 1).metadata_budget(16).build(),
        Err(ConfigError::MetadataBudgetSmallerThanBase { .. })
    ));
    assert_eq!(
        ClassRegistry::new(0).unwrap_err(),
        ConfigError::InvalidClassCount
    );
    assert_eq!(
        ClassRegistry::new(65).unwrap_err(),
        ConfigError::InvalidClassCount
    );
    let reg64 = ClassRegistry::new(64).expect("reg64");
    assert_eq!(reg64.len(), 64);
    assert_eq!(
        reg64.id(64).unwrap_err(),
        ClassIdError::OutOfRange { index: 64, k: 64 }
    );
    assert_eq!(
        ClassRegistry::new(1).expect("r").id(1).unwrap_err(),
        ClassIdError::OutOfRange { index: 1, k: 1 }
    );
}

#[test]
#[allow(deprecated)] // legacy 动态档插件拒绝面（gh-346，函数级最小豁免）
fn submit_rejection_kinds_return_items_intact() {
    let (ex, gate) = park_gate_ex(base_builder(1, 2, 1).max_pending_tasks(2));
    let c0 = ex.class_id(0).expect("c0");

    let foreign = ClassRegistry::new(1)
        .expect("foreign reg")
        .id(0)
        .expect("id0");
    let err = ex
        .submit(SubmitItem {
            options: opts(0, foreign, true),
            handle: 42usize,
            job: |_, n| TaskExit::Completed(n),
        })
        .expect_err("foreign registry rejected");
    assert_eq!(*err.kind(), SubmitErrorKind::ForeignClassRegistry);
    assert_eq!(err.into_item().handle, 42);

    let err = ex
        .submit(SubmitItem {
            options: opts(2, c0, true),
            handle: 43usize,
            job: |_, n| TaskExit::Completed(n),
        })
        .expect_err("tier out of range");
    assert_eq!(
        *err.kind(),
        SubmitErrorKind::InvalidTier { got: 2, max_w: 2 }
    );
    assert_eq!(err.into_item().handle, 43);

    let h1 = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: 1usize,
            job: |_, n| TaskExit::Completed(n),
        })
        .expect("first");
    let h2 = ex
        .submit(SubmitItem {
            options: opts(1, c0, true),
            handle: 2usize,
            job: |_, n| TaskExit::Completed(n),
        })
        .expect("second");
    assert_eq!(ex.metrics_snapshot().pending_total, 2);
    let err = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: 44usize,
            job: |_, n| TaskExit::Completed(n),
        })
        .expect_err("soft cap exceeded");
    assert_eq!(
        *err.kind(),
        SubmitErrorKind::QueueSoftCapExceeded { cap: 2 }
    );
    assert_eq!(err.into_item().handle, 44);

    // 动态模式 weight_tier 非 0 拒绝
    let ex_dyn = base_builder(1, 4, 1)
        .mode(ExecutorMode::DynamicTierPlugin {
            cfg: AutoTierConfig::default(),
        })
        .fairness_dispatch_cap(Some(64))
        .build()
        .expect("dynamic build");
    let dc0 = ex_dyn.class_id(0).expect("dc0");
    let err = ex_dyn
        .submit(SubmitItem {
            options: opts(1, dc0, true),
            handle: 99usize,
            job: |_, n| TaskExit::Completed(n),
        })
        .expect_err("dynamic tier must be 0");
    assert_eq!(
        *err.kind(),
        SubmitErrorKind::InvalidTier { got: 1, max_w: 1 }
    );
    assert_eq!(err.into_item().handle, 99);
    let _ = ex_dyn.join();

    gate.open();
    drop((h1, h2));
    let _ = ex.join();
}

// MUT-14：SliceHandle 溢出与空区间边界
#[test]
fn slice_handle_boundaries() {
    assert_eq!(
        SliceHandle {
            start: u64::MAX,
            len: 1,
        }
        .validate(16),
        Err(SliceError::Overflow)
    );
    assert_eq!(
        SliceHandle {
            start: u64::MAX - 1,
            len: 5,
        }
        .validate(u64::MAX),
        Err(SliceError::Overflow)
    );
    assert_eq!(
        SliceHandle { start: 4, len: 1 }.validate(4),
        Err(SliceError::OutOfBounds {
            start: 4,
            len: 1,
            backing_len: 4
        })
    );
    assert_eq!(
        SliceHandle { start: 5, len: 0 }.validate(4),
        Err(SliceError::OutOfBounds {
            start: 5,
            len: 0,
            backing_len: 4
        })
    );
    assert_eq!(SliceHandle { start: 4, len: 0 }.validate(4), Ok(4..4));
    let data = b"abcdef";
    assert_eq!(SliceHandle { start: 1, len: 3 }.get(data), Ok(&b"bcd"[..]));
    assert_eq!(SliceHandle { start: 6, len: 0 }.get(data), Ok(&[][..]));
}

// MUT-16：ByteBudget 窗口对账（h 元组第二元素为外部共享 ByteBudget 探针入口）
#[test]
fn byte_budget_window_reconciles_to_baseline() {
    let budget = Arc::new(ByteBudget::new(1 << 20));
    let pool = Arc::new(ObjectPool::with_shared_byte_quota(
        8,
        8,
        || vec![0u8; 1024],
        Arc::clone(&budget),
        |b: &Vec<u8>| b.len(),
    ));
    {
        let mut warm = Vec::new();
        for _ in 0..8 {
            warm.push(pool.acquire_owned());
        }
        drop(warm);
    }
    assert_eq!(pool.metrics().core.idle, 8);
    let baseline_held = budget.held();
    assert_eq!(baseline_held, 8 * 1024);

    let ex = base_builder(1, 2, 4).build().expect("build");
    let c0 = ex.class_id(0).expect("c0");
    let mut handles = Vec::new();
    for _ in 0..64 {
        handles.push(
            ex.submit(SubmitItem {
                options: opts(0, c0, true),
                handle: (Arc::clone(&pool), Arc::clone(&budget)),
                job: |_, h: (Arc<ObjectPool<Vec<u8>>>, Arc<ByteBudget>)| {
                    // MUT-16-MUTATION-POINT: 正常代码绝不调用 h.1.try_take，仅池自身管理预算
                    let _unused_probe = &h.1;
                    let owned = h.0.acquire_owned();
                    let checksum: usize = owned.iter().map(|&b| b as usize).sum();
                    drop(owned);
                    TaskExit::Completed(checksum)
                },
            })
            .expect("submit budget window"),
        );
    }
    for h in handles {
        assert_eq!(h.wait_timeout(RECV_TIMEOUT), WaitOutcome::Completed(0));
    }
    let _ = ex.join();
    assert_eq!(pool.metrics().core.borrowed, 0);
    assert_eq!(pool.metrics().core.idle, 8);
    assert_eq!(
        budget.held(),
        baseline_held,
        "ByteBudget::held must return to exact baseline with zero leaked/double accounting"
    );
}

// MUT-19：TaskSlot 与 R 的析构绝不发生在持有 sched_mu 下
struct LockProbeResult {
    core_weak: Weak<core::SharedCore>,
    tx: mpsc::Sender<&'static str>,
}

impl Drop for LockProbeResult {
    fn drop(&mut self) {
        if let Some(core) = self.core_weak.upgrade() {
            match core.sched_mu.try_lock() {
                Ok(g) => drop(g),
                Err(std::sync::TryLockError::WouldBlock) => {
                    let _ = self.tx.send("dropped_under_sched_lock");
                }
                Err(std::sync::TryLockError::Poisoned(_)) => {
                    let _ = self.tx.send("mutex_poisoned");
                }
            }
        }
    }
}

#[test]
fn result_drop_never_under_sched_lock() {
    let ex = base_builder(1, 2, 1).build().expect("build");
    let c0 = ex.class_id(0).expect("c0");
    let (tx, rx) = mpsc::channel::<&'static str>();
    let core_weak = Arc::downgrade(&ex.core);
    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, false),
            handle: (),
            job: move |_, _| {
                thread::sleep(Duration::from_millis(10));
                TaskExit::Completed(LockProbeResult { core_weak, tx })
            },
        })
        .expect("submit probe R");
    drop(h); // 提前丢弃 TaskHandle：inflight 成为清理时唯一持有结果的 Arc 来源

    let core_ref = Arc::clone(&ex.core);
    let report = ex.join();
    assert_eq!(report.completed_total, 1);
    assert_eq!(report.panicked_total, 0);
    assert_eq!(
        rx.try_recv(),
        Err(TryRecvError::Disconnected),
        "no lock-held drop message must be sent (sender only disconnects on clean drop)"
    );
    assert_eq!(core_ref.result_unobserved.load(Ordering::Relaxed), 1);
    {
        let s = core::lock(&core_ref.sched_mu);
        assert_eq!(s.crashed_workers, 0);
        assert_eq!(s.workers_alive, 0);
    }
}

#[test]
fn pooled_handle_share_deref_slice_and_shell_drop_lifecycle() {
    let pool = Arc::new(ObjectPool::new(4, 4, || vec![10u8; 16]));
    let ex = base_builder(1, 2, 2).build().expect("build");
    let mut p = ex.wrap_owned(pool.acquire_owned());
    p[0] = 55; // DerefMut 可用
    assert_eq!(p[0], 55);
    assert_eq!(
        p.resolve_slice(SliceHandle { start: 1, len: 3 }),
        Ok(&[10u8, 10, 10][..])
    );
    let shared = p.share();
    assert_eq!(shared[0], 55);
    assert_eq!(
        shared.resolve_slice(SliceHandle { start: 4, len: 20 }),
        Err(SliceError::OutOfBounds {
            start: 4,
            len: 20,
            backing_len: 16
        })
    );
    drop(shared);
    assert_eq!(
        pool.metrics().core.idle,
        1,
        "pool still open before close: idle return"
    );

    // Executor 外壳未 close 直接 drop：非阻塞（done 仍 false），任务后台安全跑完
    let c0 = ex.class_id(0).expect("c0");
    let done = Arc::new(AtomicBool::new(false));
    let done_in = Arc::clone(&done);
    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, false),
            handle: (),
            job: move |_, _| {
                thread::sleep(Duration::from_millis(120));
                done_in.store(true, Ordering::Release);
                TaskExit::Completed(77usize)
            },
        })
        .expect("submit long task");
    drop(ex);
    assert!(
        !done.load(Ordering::Acquire),
        "drop(Executor) must NOT block waiting for job completion"
    );
    assert_eq!(h.wait_timeout(RECV_TIMEOUT), WaitOutcome::Completed(77));

    // RetainIdle 在 close 之后延迟回池仍正常入 idle
    let pool2 = Arc::new(ObjectPool::new(4, 4, || vec![3u8; 8]));
    let ex2 = base_builder(1, 2, 1).build().expect("build2");
    let owned2 = pool2.acquire_owned();
    assert!(ex2.close(CloseMode::Drain));
    let ph2 = ex2.wrap_owned(owned2);
    drop(ph2);
    assert_eq!(
        pool2.metrics().core.idle,
        1,
        "RetainIdle still pools after close"
    );
    let _ = ex2.join();
}

#[test]
fn charge_and_budget_metadata_accounting_consistency() {
    // 元数据 live_bytes 在 handle 提前 drop 与 slot 释放后精确退还（TaskSlot::drop 唯一退点）
    let (ex, gate) = park_gate_ex(base_builder(1, 1, 1));
    let c0 = ex.class_id(0).expect("c0");
    let job = |_: CancelToken, _: DropCounter| TaskExit::Completed(1usize);
    let charge = charge_of(&job);
    let drops = Arc::new(AtomicUsize::new(0));
    let m0 = ex.metrics_snapshot();
    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: DropCounter {
                count: Arc::clone(&drops),
            },
            job,
        })
        .expect("submit");
    let m1 = ex.metrics_snapshot();
    assert_eq!(m1.live_bytes_used - m0.live_bytes_used, charge);
    drop(h); // 外部句柄 drop，但任务尚未跑完/槽未释放
    let m2 = ex.metrics_snapshot();
    assert_eq!(
        m2.live_bytes_used, m1.live_bytes_used,
        "budget not refunded early before slot release"
    );
    gate.open();
    let core_ref = Arc::clone(&ex.core);
    let _report = ex.join();
    let m3 = {
        let s = core::lock(&core_ref.sched_mu);
        core::metrics_snapshot_locked(&core_ref, &s)
    };
    assert_eq!(
        m3.live_bytes_used, m0.live_bytes_used,
        "live_bytes refunded once slot drops"
    );
    assert_eq!(m3.metadata_used_total, m3.capacity_bytes_used);
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

// 守恒对账谓词的算术自检（Gate 1 范围诚实声明，非真实执行器路径反例夹具）。
//
// 本测试仅构造三组算术 Ledger 计数样本验证 `created == idle + out + destroyed` 谓词本身
// 不是恒真摆设。契约 §10.3 的真实执行器路径三夹具——(M-leak-1) close 摘除临时 Vec 用
// `mem::forget` 泄漏打红 LeakGuard 存活对账、(M-uaf-1) 测试替身未等末引用归零提前回池
// 打红 idle+out 对账、(M-double-1) detach 后再人为触发一次归还打红宇宙配额计数——属于
// Gate 3 泄漏与零 payload copy 验收项，本期 Gate 1 未实现。
#[test]
fn ledger_conservation_predicate_arithmetic_self_checks() {
    #[derive(Clone, Copy)]
    struct Ledger {
        created: usize,
        idle: usize,
        out: usize,
        destroyed: usize,
    }
    impl Ledger {
        fn conserved(&self) -> bool {
            self.created == self.idle + self.out + self.destroyed
        }
    }
    // 正常路径：1 创建、借出 1、归还 idle 1、detach 销毁 1 → 守恒
    let ok = Ledger {
        created: 1,
        idle: 0,
        out: 0,
        destroyed: 1,
    };
    assert!(ok.conserved());

    // 算术样本 1（对应 M-leak-1 的数值形态：out 被抹零但对象未回 idle/销毁）→ 谓词判 false
    let m_leak = Ledger {
        created: 2,
        idle: 1,
        out: 0,
        destroyed: 0,
    };
    assert!(
        !m_leak.conserved(),
        "M-leak-1 must break conservation check"
    );

    // 算术样本 2（对应 M-uaf-1 的数值形态：同一件同时计入 idle 与 out）→ 谓词判 false
    let m_uaf = Ledger {
        created: 1,
        idle: 1,
        out: 1,
        destroyed: 0,
    };
    assert!(
        !m_uaf.conserved(),
        "M-uaf-1 premature return double occupancy detected"
    );

    // 算术样本 3（对应 M-double-1 的数值形态：idle 与 destroyed 同时多记一件）→ 谓词判 false
    let m_double = Ledger {
        created: 1,
        idle: 1,
        out: 0,
        destroyed: 1,
    };
    assert!(!m_double.conserved(), "M-double-1 double release detected");
}

/// F-1 契约修订留痕对应语义：Completed 的 R 恰好交付一次，后续非超时观察恒返回固定
/// `Panicked` 哨兵且不污染真实终态/计数；非 Completed 终态重复观察幂等。
#[test]
fn completed_result_delivered_once_repeat_wait_fixed_sentinel() {
    let ex = base_builder(1, 2, 1).build().expect("build");
    let c0 = ex.class_id(0).expect("c0");
    let h = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: (),
            job: |_, _| TaskExit::Completed(77usize),
        })
        .expect("submit");
    assert_eq!(h.wait_timeout(RECV_TIMEOUT), WaitOutcome::Completed(77));
    assert_eq!(h.outcome(), Some(TaskOutcome::Completed));
    assert_eq!(
        h.wait_timeout(RECV_TIMEOUT),
        WaitOutcome::Panicked,
        "repeat after R taken returns fixed non-Completed sentinel"
    );
    assert_eq!(
        h.wait_timeout(Duration::from_millis(1)),
        WaitOutcome::Panicked,
        "sentinel independent of timeout duration"
    );
    assert_eq!(
        h.outcome(),
        Some(TaskOutcome::Completed),
        "sentinel must never overwrite real TaskOutcome"
    );
    assert_eq!(
        ex.metrics_snapshot().panicked_total,
        0,
        "sentinel must never increment panicked_total"
    );
    let _ = ex.join();

    let ex2 = base_builder(1, 2, 1).build().expect("build2");
    let c2 = ex2.class_id(0).expect("c2");
    let hc = ex2
        .submit(SubmitItem {
            options: opts(0, c2, true),
            handle: (),
            job: |_, _| TaskExit::<usize>::Cancelled,
        })
        .expect("submit cancel");
    assert_eq!(
        hc.wait_timeout(RECV_TIMEOUT),
        WaitOutcome::Cancelled(CancelKind::Cooperative)
    );
    assert_eq!(
        hc.wait_timeout(RECV_TIMEOUT),
        WaitOutcome::Cancelled(CancelKind::Cooperative),
        "non-Completed outcome repeats idempotently"
    );
    assert_eq!(hc.outcome(), Some(TaskOutcome::CancelledCooperative));
    let _ = ex2.join();
}

// 有界粘滞上限耗尽重选：必须切到「非旧 tag」的非空桶（洪泛公平修复），且全局只有
// 旧 tag 有活时回落旧盆（work-conserving 不空睡）。
#[test]
fn bounded_sticky_limit_reselect_switches_off_old_basin() {
    let (ex, gate) = park_gate_ex(base_builder(2, 1, 1).sticky_mode(
        StickyMode::BoundedStickyImmersion {
            max_batch_q: 2,
            max_slice_t: Duration::from_secs(60),
        },
    ));
    let c0 = ex.class_id(0).expect("c0");
    let c1 = ex.class_id(1).expect("c1");
    let mut ids0 = std::collections::HashSet::new();
    let mut ids1 = std::collections::HashSet::new();
    let mut handles = Vec::new();
    for _ in 0..5 {
        let h = ex
            .submit(SubmitItem {
                options: opts(0, c0, true),
                handle: (),
                job: |_, _| TaskExit::Completed(()),
            })
            .expect("submit c0");
        ids0.insert(h.task_id());
        handles.push(h);
    }
    let h1 = ex
        .submit(SubmitItem {
            options: opts(0, c1, true),
            handle: (),
            job: |_, _| TaskExit::Completed(()),
        })
        .expect("submit c1");
    ids1.insert(h1.task_id());
    handles.push(h1);

    let mut local = fresh_local();
    let first = unit_claim_and_dispose(&ex.core, &mut local).expect("claim 1");
    assert!(ids0.contains(&first), "first claim lands in old basin c0");
    assert_eq!(local.cur_basin, Some((0, 0)));
    // claim 2：粘滞窗口内（consumed=1 < Q=2）留在 c0
    let second = unit_claim_and_dispose(&ex.core, &mut local).expect("claim 2");
    assert!(ids0.contains(&second));
    // claim 3：consumed=2 == Q 触发上限耗尽重选 → 必须切到非空旧盆之外的同档 tag c1
    let third = unit_claim_and_dispose(&ex.core, &mut local).expect("claim 3");
    assert!(
        ids1.contains(&third),
        "q_limit exhaustion must switch to the other non-empty tag, got {third}"
    );
    assert_eq!(local.cur_basin, Some((0, 1)));
    // claim 4：c1 已空 → 自然重选回 c0；此后每 2 次 pop 重复上限耗尽重选，
    // 但全局只有 c0 有活 → 必须回落 c0（work-conserving，绝不空睡）
    for step in 0..3 {
        let id = unit_claim_and_dispose(&ex.core, &mut local)
            .unwrap_or_else(|| panic!("work-conserving fallback claim {step}"));
        assert!(
            ids0.contains(&id),
            "fallback must stay on sole live basin c0"
        );
    }
    // 队列已全部排空
    assert_eq!(ex.metrics_snapshot().pending_total, 0);
    gate.open();
    drop(handles);
    let _ = ex.join();
}

// 羊群效应修复：多个空闲 worker（fresh local）自然重选时平局扫描按 rr_cursor 轮转，
// 连续 4 个空闲 worker 落到 4 个不同非空 tag，而不是全部挤进最小索引桶串行清。
#[test]
fn natural_reselect_rotates_across_equal_buckets() {
    const K: u32 = 4;
    let (ex, gate) = park_gate_ex(base_builder(K, 1, 1));
    let mut ids_by_class: Vec<std::collections::HashSet<u64>> =
        vec![Default::default(); K as usize];
    let mut handles = Vec::new();
    for c in 0..K {
        let cid = ex.class_id(c).expect("class id");
        for _ in 0..2 {
            let h = ex
                .submit(SubmitItem {
                    options: opts(0, cid, true),
                    handle: (),
                    job: |_, _| TaskExit::Completed(()),
                })
                .expect("submit equal-depth task");
            ids_by_class[c as usize].insert(h.task_id());
            handles.push(h);
        }
    }
    // 四个「新空闲 worker」各自首次认领：平局（各桶深度相等）按轮转起始扫，互不挤同桶
    let mut hit = Vec::new();
    for _ in 0..K {
        let mut local = fresh_local();
        let id = unit_claim_and_dispose(&ex.core, &mut local).expect("claim");
        let cls = ids_by_class
            .iter()
            .position(|ids| ids.contains(&id))
            .expect("claimed id belongs to a seeded class");
        hit.push(cls);
    }
    hit.sort_unstable();
    assert_eq!(
        hit,
        vec![0, 1, 2, 3],
        "four idle workers must spread across all four non-empty tags, got {hit:?}"
    );
    gate.open();
    drop(handles);
    let _ = ex.join();
}
/// I-1 判别探针：结果 R 活在 TaskSlot 的 outcome 里，槽归还析构时才掉。
struct PrevDoneProbe {
    count: Arc<AtomicUsize>,
}

impl Drop for PrevDoneProbe {
    fn drop(&mut self) {
        self.count.fetch_add(1, Ordering::Relaxed);
    }
}

// I-1 回归：worker 空闲驻留（cv_sched.wait）前必须归还上一任务的 inflight 槽——
// 否则已完成任务的结果 R 与元数据预算（live_bytes_used 在 TaskSlot::drop 才减账）
// 在整个睡眠期被钉住，紧预算下执行器明明空闲却拒收新任务。确定性：before_cv_wait
// 钩子（持 sched_mu 调用 ⇒ 钩子只发信号，绝不读锁内状态）在修复后的冷路径释放
// 之后触发，钩子触发即 worker 即将驻留；断言全为硬指标，零固定睡眠。
#[test]
fn idle_park_releases_prev_done_slot_under_tight_metadata_budget() {
    let drops = Arc::new(AtomicUsize::new(0));
    let job = {
        let drops = Arc::clone(&drops);
        move |_: CancelToken, _: usize| {
            TaskExit::Completed(PrevDoneProbe {
                count: Arc::clone(&drops),
            })
        }
    };
    let one_charge = charge_of(&job);

    // 同构双胞胎执行器测基准容量：idle 时 metadata_used_total = 队列容量字节，
    // live_bytes_used = 0。
    let twin = base_builder(1, 1, 1)
        .metadata_budget(256 * 1024 * 1024)
        .build()
        .expect("twin build");
    let base_cap = twin.metrics_snapshot().metadata_used_total;
    assert_eq!(twin.metrics_snapshot().live_bytes_used, 0);
    let _ = twin.join();

    // 紧预算执行器（k=1, w=1, 1 worker）：恰好 = 基准容量 + 单任务元数据占用。
    let (ex, gate) = park_gate_ex(base_builder(1, 1, 1).metadata_budget(base_cap + one_charge));
    let m0 = ex.metrics_snapshot();
    assert_eq!(m0.live_bytes_used, 0);
    assert_eq!(m0.metadata_used_total, base_cap);

    let (in_window_tx, in_window_rx) = mpsc::channel::<()>();
    let armed = Arc::new(AtomicBool::new(true));
    let armed_in = Arc::clone(&armed);
    set_hook(&ex, |h| {
        h.before_cv_wait = Some(Arc::new(move || {
            if armed_in.swap(false, Ordering::SeqCst) {
                in_window_tx.send(()).ok();
            }
        }));
    });

    let c0 = ex.class_id(0).expect("slot 0");
    let h1 = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: 1usize,
            job,
        })
        .expect("task 1 accepted");
    drop(h1); // 放弃观察：结果 R 留在槽里，槽归还时才析构
    gate.open();

    in_window_rx
        .recv_timeout(RECV_TIMEOUT)
        .expect("worker reached park window (before_cv_wait fired)");

    // 硬指标（修复后释放先于钩子 ⇒ 首查即成立，轮询只为有界防挂死）：
    // live_bytes_used 回落基线 0 + 结果探针已析构（锁外释放的直接证据）。
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let live = ex.core.live_bytes_used.load(Ordering::Relaxed);
        let dropped = drops.load(Ordering::Relaxed);
        if live == 0 && dropped == 1 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "prev_done not released before park: live_bytes_used={live}, drops={dropped}"
        );
        thread::sleep(Duration::from_millis(1));
    }

    // 空闲紧预算执行器必须立即收下新任务（修复前：MetadataBudgetExhausted）。
    let h2 = ex
        .submit(SubmitItem {
            options: opts(0, c0, true),
            handle: 2usize,
            job: |_: CancelToken, _: usize| TaskExit::Completed(42usize),
        })
        .expect("task 2 accepted while worker parked (prev_done released)");
    assert_eq!(
        h2.wait_timeout(Duration::from_secs(2)),
        WaitOutcome::Completed(42),
        "task 2 must run to honest completion (no pinned-slot pollution)"
    );

    let _ = ex.join();
}
