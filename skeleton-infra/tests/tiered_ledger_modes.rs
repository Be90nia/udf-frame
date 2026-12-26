#![cfg(feature = "pool")]
//! TieredByteBudget 账本模式（T1/T2）× ObjectPool 接线闭环（C1 证明 §7-⑦）。
//!
//! [`ObjectPool::with_tiered_byte_quota`] 本就接受预构建 `Arc<TieredByteBudget>`：
//! T1/T2 实例经 [`TieredByteBudget::with_ledger_mode`] 构造后直接注入，池侧槽位
//! 来源标记 / give_back 配对零改动。断言组镜像 tests/tiered_pool_budget.rs 的闭环
//! 清单（idle 认领/借出回落/归还回升/detach/prune/resize 裁剪/池 Drop 对称扣减），
//! 并追加 T2 聚合读数与池 metrics 的一致性。

use std::{sync::Arc, thread, time::Duration};

use skeleton::clock::SystemClock;
use skeleton_infra::objpool::{ObjectPool, ObjectPoolTuning};
use skeleton_infra::tiered_budget::{LedgerMode, TierSpec, TieredByteBudget};

fn spec(reserved_bytes: usize) -> TierSpec {
    TierSpec {
        reserved_bytes,
        elastic_enabled: true,
    }
}

/// T2 模式池全路径闭环：idle 认领 → 借出回落 → 归还回升 → detach 不双扣 →
/// prune 精确回落 → resize 裁剪 → 池 Drop 全量回卷归零。
#[test]
fn ledger_mode_pool_t2_full_paths_roll_back_symmetrically() {
    let budget = TieredByteBudget::with_ledger_mode(1024, &[spec(600)], LedgerMode::Aggregated);
    let pool = ObjectPool::with_tiered_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&budget),
        0,
        |v: &Vec<u8>| v.capacity(),
    );

    // 预置两件 300+300：恰落自身保底（Reserve 来源认领）。
    assert!(pool.insert(Vec::<u8>::with_capacity(300)).is_none());
    assert!(pool.insert(Vec::<u8>::with_capacity(300)).is_none());
    assert_eq!(
        budget.held(),
        600,
        "T2 aggregate must track pool claims exactly"
    );
    assert_eq!(budget.reserved_held(0), 600);

    // 借出弹出 idle：聚合读数按借出件精确回落。
    let h1 = pool.acquire();
    assert_eq!(budget.held(), 300);
    let h2 = pool.acquire();
    assert_eq!(budget.held(), 0);
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.elastic_held(), 0);

    // 归还入池：按件回升。
    drop(h2);
    assert_eq!(budget.held(), 300);
    assert_eq!(budget.reserved_held(0), 300);
    drop(h1);
    assert_eq!(budget.held(), 600);

    // detach：借出时已回卷，移交与池外析构都不再动账。
    let handle = pool.acquire();
    assert_eq!(budget.held(), 300);
    let obj = handle.detach();
    assert_eq!(budget.held(), 300, "detach must not touch the ledger twice");
    drop(obj);
    assert_eq!(budget.held(), 300);

    // prune（ZERO 全扫）：销毁剩余 idle 件，读数精确回落 0。
    assert_eq!(pool.prune_idle_with_clock(Duration::ZERO, &SystemClock), 1);
    assert_eq!(budget.held(), 0);
    assert_eq!(budget.reserved_held(0), 0);

    // resize 收缩裁剪：600 保底 + 300 弹性在账，缩 idle_cap 1 ⇒ 裁 2 件。
    for _ in 0..3 {
        assert!(pool.insert(Vec::<u8>::with_capacity(300)).is_none());
    }
    assert_eq!(budget.held(), 900);
    assert_eq!(budget.reserved_held(0), 600);
    assert_eq!(budget.elastic_held(), 300);
    let before = pool.metrics().core.dropped_overflow;
    pool.resize(ObjectPoolTuning {
        max: 8,
        idle_cap: 1,
    })
    .expect("resize to idle_cap=1 is valid");
    assert_eq!(pool.metrics().core.dropped_overflow, before + 2);
    assert_eq!(budget.held(), 300);

    // 池 Drop：最后一件 idle 随池析构回卷——三账本精确归零。
    drop(pool);
    assert_eq!(budget.held(), 0, "pool Drop must roll back all idle claims");
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.elastic_held(), 0);
    assert_eq!(budget.rejected_global_cap(), 0);
}

/// T2 聚合读数与池 metrics 一致：池的 byte_budget/idle_bytes 读全局总账，T2 下
/// 该总账即 Σ源账本聚合——观测面单一口径，池内不双记。
#[test]
fn ledger_mode_pool_t2_metrics_read_the_aggregated_ledger() {
    let budget =
        TieredByteBudget::with_ledger_mode(1000, &[spec(400), spec(400)], LedgerMode::Aggregated);
    let a = ObjectPool::with_tiered_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&budget),
        0,
        |v: &Vec<u8>| v.capacity(),
    );
    assert!(a.insert(Vec::<u8>::with_capacity(400)).is_none());
    let m = a.metrics();
    assert_eq!(m.byte_budget, 1000);
    assert_eq!(m.idle_bytes, 400);
    assert_eq!(budget.held(), 400);

    let b = ObjectPool::with_tiered_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&budget),
        1,
        |v: &Vec<u8>| v.capacity(),
    );
    assert!(b.insert(Vec::<u8>::with_capacity(100)).is_none());
    assert_eq!(
        a.metrics().idle_bytes,
        500,
        "metrics read the global ledger"
    );
    assert_eq!(budget.held(), 500, "aggregate == Σ(reserve) at rest");

    drop((a, b));
    assert_eq!(budget.held(), 0);
}

/// T1/T2 注入多池并发借还（镜像 tests/tiered_pool_budget.rs 的 4 池 × 8 线程
/// 压测）：配对错一处即 give_back_for 下溢 panic（join 失败）；结束后三账本
/// 全零、GlobalCapFull 计数恒 0。
#[test]
fn ledger_mode_pool_concurrent_pools_reconcile_to_zero() {
    for mode in [LedgerMode::CounterOnly, LedgerMode::Aggregated] {
        let budget = TieredByteBudget::with_ledger_mode(
            4096,
            &[spec(512), spec(512), spec(512), spec(512)],
            mode,
        );
        let pools: Vec<_> = (0..4)
            .map(|p| {
                Arc::new(ObjectPool::with_tiered_byte_quota(
                    64,
                    64,
                    || Vec::<u8>::with_capacity(64),
                    Arc::clone(&budget),
                    p,
                    |v: &Vec<u8>| v.capacity(),
                ))
            })
            .collect();

        let handles: Vec<_> = (0..8)
            .map(|t| {
                let pool = Arc::clone(&pools[t % 4]);
                thread::spawn(move || {
                    for _ in 0..2000 {
                        drop(pool.acquire());
                    }
                })
            })
            .collect();
        for h in handles {
            h.join()
                .expect("worker thread must not panic (ledger underflow = bookkeeping bug)");
        }

        drop(pools);
        assert_eq!(
            budget.held(),
            0,
            "{mode:?}: global ledger must fully roll back"
        );
        for p in 0..4 {
            assert_eq!(
                budget.reserved_held(p),
                0,
                "{mode:?}: participant {p} clean"
            );
        }
        assert_eq!(budget.elastic_held(), 0);
        assert_eq!(budget.rejected_global_cap(), 0);
    }
}
