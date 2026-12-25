#![cfg(feature = "pool")]
//! TieredByteBudget ↔ ObjectPool 接线（L 档）端到端验收：
//!
//! 1. 两池共享 `Arc<TieredByteBudget>` 各自认领保底——A 灌满自身 reserve+elastic
//!    后 B 仍能拿回自身 ≥reserve 保底；与无保底共享 `ByteBudget` 做同负载对照
//!    （A 抢占导致 B 入池全拒）。
//! 2. 借出-归还循环回卷对称：借出弹出 idle 按件回落、归还按件回升；prune /
//!    resize 收缩 / detach / 池 Drop 后 `held() == 0`（无泄漏、无下溢 panic）。
//! 3. 来源判别：elastic 来源件归还 / 销毁后 `elastic_held()` 精确回落 0（而非
//!    错从 `reserved_held` 减）。
//! 4. 多线程并发借还压测（4 池 × 不同 participant，8 线程 × 2000 往返）结束后
//!    三账本全零。
//! 5. participant 越界构造立即 panic（fail-fast）。
//! 6. metrics 在 tiered 构造路读全局总账（`byte_budget`/`idle_bytes`）。

use std::{sync::Arc, thread, time::Duration};

use skeleton::clock::SystemClock;
use skeleton_infra::objpool::{ByteBudget, ObjectPool, ObjectPoolTuning};
use skeleton_infra::tiered_budget::{TierSpec, TieredByteBudget};

fn spec(reserve: usize) -> TierSpec {
    TierSpec {
        reserved_bytes: reserve,
        elastic_enabled: true,
    }
}

/// 同负载灌池到首个拒收，返回成功入池件数（`insert` 返回 `Some` = 拒收交回）。
fn fill_until_rejected(pool: &ObjectPool<Vec<u8>>, obj_bytes: usize, attempts: usize) -> usize {
    for stored in 0..attempts {
        if pool.insert(Vec::<u8>::with_capacity(obj_bytes)).is_some() {
            return stored;
        }
    }
    attempts
}

// ── ① 保底不被抢光：tiered vs 无保底共享 ByteBudget 同负载对照 ────────────────

#[test]
fn shared_tiered_budget_guarantees_participant_floor_vs_flat_budget() {
    // total=1000：A/B 各保底 400，弹性恰 200。对象计重 = capacity。
    let tiered = TieredByteBudget::new(1000, &[spec(400), spec(400)]);
    let a = ObjectPool::with_tiered_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&tiered),
        0,
        |v: &Vec<u8>| v.capacity(),
    );
    let b = ObjectPool::with_shared_tiered_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&tiered),
        1,
        |v: &Vec<u8>| v.capacity(),
    );

    // A 先灌到拒收：3×200 = 600（自身保底 400 + 弹性 200 全占）。
    let a_stored = fill_until_rejected(&a, 200, 8);
    assert_eq!(a_stored, 3, "A caps at its reserve + all elastic");
    assert_eq!(tiered.reserved_held(0), 400);
    assert_eq!(tiered.elastic_held(), 200);

    // B 仍能拿回自身完整保底（A 已抢走全部弹性）。
    let b_stored = fill_until_rejected(&b, 200, 8);
    assert_eq!(b_stored, 2, "B gets its full 400B floor");
    assert_eq!(tiered.reserved_held(1), 400);
    assert_eq!(tiered.held(), 1000);
    // 拒收与 ByteBudget 路径同一计数（容量因，不另造计数器）。
    assert_eq!(b.metrics().core.dropped_overflow, 1);

    // 对照：无保底共享 ByteBudget(1000)，同负载 A 先抢满 ⇒ B 一件都进不去。
    let flat = Arc::new(ByteBudget::new(1000));
    let fa = ObjectPool::with_shared_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&flat),
        |v: &Vec<u8>| v.capacity(),
    );
    let fb = ObjectPool::with_shared_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&flat),
        |v: &Vec<u8>| v.capacity(),
    );
    let fa_stored = fill_until_rejected(&fa, 200, 8);
    assert_eq!(fa_stored, 5, "flat budget: A grabs 5x200 = 1000");
    assert!(fb.insert(Vec::<u8>::with_capacity(200)).is_some());
    assert_eq!(fb.metrics().core.idle, 0);
    assert_eq!(fb.metrics().core.dropped_overflow, 1);
    assert_eq!(
        b.metrics().core.idle,
        2,
        "tiered budget kept B's floor alive"
    );
}

// ── ② 借还循环回卷对称 + prune / resize / detach / Drop 全路径归零 ────────────

#[test]
fn borrow_return_cycle_rolls_back_symmetrically_and_teardown_releases_all() {
    let budget = TieredByteBudget::new(1024, &[spec(600)]);
    let pool = ObjectPool::with_tiered_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&budget),
        0,
        |v: &Vec<u8>| v.capacity(),
    );

    // 预置两件：300+300 恰落自身保底（600），首次记账走 Reserve。
    let _ = pool.insert(Vec::<u8>::with_capacity(300));
    let _ = pool.insert(Vec::<u8>::with_capacity(300));
    assert_eq!(budget.held(), 600);

    // 借出弹出 idle：held 按借出件精确回落；全借出后三账本零。
    let h1 = pool.acquire();
    assert_eq!(budget.held(), 300);
    let h2 = pool.acquire();
    assert_eq!(budget.held(), 0);
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.elastic_held(), 0);

    // 归还入池：按入池件回升（300 ≤ 保底 600 → Reserve 来源）。
    drop(h2);
    assert_eq!(budget.held(), 300);
    assert_eq!(budget.reserved_held(0), 300);
    drop(h1);
    assert_eq!(budget.held(), 600);

    // detach：借出时已回卷、移交不再动账；对象在池外析构无账面影响。
    let handle = pool.acquire();
    assert_eq!(budget.held(), 300);
    let obj = handle.detach();
    assert_eq!(budget.held(), 300, "detach must not touch the ledger twice");
    drop(obj);
    assert_eq!(budget.held(), 300);

    // prune（ZERO 全扫）：池内剩 1 件 idle（借出的那件已随 detach 离池），
    // held 按被释放件精确回落到 0。
    let pruned = pool.prune_idle_with_clock(Duration::ZERO, &SystemClock);
    assert_eq!(pruned, 1);
    assert_eq!(budget.held(), 0);
    assert_eq!(budget.reserved_held(0), 0);

    // resize 收缩裁剪：3 件入池（600 保底 + 300 弹性），缩 idle_cap 1 ⇒ 裁 2 件。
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

    // 池 Drop：最后一件（idle 驻留）随池析构回卷——三账本精确归零。
    drop(pool);
    assert_eq!(budget.held(), 0, "pool Drop must roll back all idle claims");
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.elastic_held(), 0);
}

// ── ③ 来源判别：elastic 来源件从 elastic 账回卷，不从 reserved 错减 ──────────

#[test]
fn elastic_claimed_slots_release_from_elastic_ledger_not_reserve() {
    // 保底 100、弹性 300（total 400）：200 字节件必走 elastic（保底剩 100 < 200）。
    let budget = TieredByteBudget::new(400, &[spec(100)]);
    let pool = ObjectPool::with_tiered_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&budget),
        0,
        |v: &Vec<u8>| v.capacity(),
    );

    let _ = pool.insert(Vec::<u8>::with_capacity(200));
    assert_eq!(
        budget.reserved_held(0),
        0,
        "200 > remaining reserve 100 → elastic claim"
    );
    assert_eq!(budget.elastic_held(), 200);

    // 借出 → elastic 精确回落 0；归还 → elastic 再回升（来源追踪对称）。
    let handle = pool.acquire();
    assert_eq!(budget.elastic_held(), 0);
    assert_eq!(budget.reserved_held(0), 0);
    drop(handle);
    assert_eq!(budget.elastic_held(), 200);
    assert_eq!(budget.reserved_held(0), 0);

    // prune 销毁 elastic 来源件：elastic 归零、reserved 不动。
    assert_eq!(pool.prune_idle_with_clock(Duration::ZERO, &SystemClock), 1);
    assert_eq!(budget.elastic_held(), 0);
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.held(), 0);

    // 混合来源（50 保底 + 200 弹性）prune：两本各自精确归零。
    assert!(pool.insert(Vec::<u8>::with_capacity(50)).is_none());
    assert_eq!(budget.reserved_held(0), 50);
    assert!(pool.insert(Vec::<u8>::with_capacity(200)).is_none());
    assert_eq!(budget.elastic_held(), 200);
    assert_eq!(pool.prune_idle_with_clock(Duration::ZERO, &SystemClock), 2);
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.elastic_held(), 0);

    // 混合来源池 Drop：同判别，两本归零（来源错配会在这里下溢 panic）。
    assert!(pool.insert(Vec::<u8>::with_capacity(50)).is_none());
    assert!(pool.insert(Vec::<u8>::with_capacity(200)).is_none());
    drop(pool);
    assert_eq!(budget.held(), 0);
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.elastic_held(), 0);
}

// ── ④ 多池多线程并发借还压测：结束后三账本全零 ──────────────────────────────

#[test]
fn concurrent_pools_on_shared_tiered_budget_reconcile_to_zero() {
    // total 4096：4 参与者各保底 512、共享弹性 2048；64B 件多池并发借还必跨
    // reserve/elastic 两源，配对错一处即 give_back_for 下溢 panic（join 失败）。
    let budget = TieredByteBudget::new(4096, &[spec(512), spec(512), spec(512), spec(512)]);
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

    // 线程结束时空闲驻留仍在账上；池全部析构（并发 Drop 回卷）后必须精确归零。
    drop(pools);
    assert_eq!(budget.held(), 0, "global held must fully roll back");
    for p in 0..4 {
        assert_eq!(
            budget.reserved_held(p),
            0,
            "participant {p} reserve must be clean"
        );
    }
    assert_eq!(budget.elastic_held(), 0);
}

// ── ⑤ 构造期 fail-fast：participant 越界 / 双预算互斥 ───────────────────────

#[test]
#[should_panic(expected = "participant index out of range")]
fn out_of_range_participant_panics_at_construction() {
    let budget = TieredByteBudget::new(1024, &[spec(100), spec(100)]);
    let _ = ObjectPool::with_tiered_byte_quota(
        4,
        4,
        Vec::<u8>::new,
        budget,
        2, // 越界：participant_count == 2
        |v: &Vec<u8>| v.capacity(),
    );
}

#[test]
fn tiered_pool_never_touches_a_flat_byte_budget_ledger() {
    // 互斥的第一道闸是公开构造器签名（单池只能挂一套账本，无法双 Some 构造
    // ——runtime 互斥断言在私有 build 收口，integration 面不可达）；本测试钉
    // 第二道语义闸：tiered 池的认领/回卷只走三账本，`ByteBudget` 式全局单账
    // （byte_budget/idle_bytes 读的是 tiered 总账）不被双记。
    let tiered = TieredByteBudget::new(1024, &[spec(100)]);
    let pool =
        ObjectPool::with_tiered_byte_quota(4, 4, Vec::<u8>::new, tiered, 0, |v: &Vec<u8>| {
            v.capacity()
        });
    assert!(pool.insert(Vec::<u8>::with_capacity(50)).is_none());
    let m = pool.metrics();
    assert_eq!(m.byte_budget, 1024, "metrics read the tiered total ledger");
    assert_eq!(m.idle_bytes, 50, "metrics read the tiered held ledger");
    assert_eq!(pool.metrics().core.dropped_overflow, 0);
}

// ── ⑥ metrics 读全局三账本总账 ─────────────────────────────────────────────

#[test]
fn metrics_report_global_tiered_ledger() {
    let budget = TieredByteBudget::new(1000, &[spec(400), spec(400)]);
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

    // B 入池后，A 的 metrics 读数含 B 的认领（全局总账语义，池内不双记）。
    let b = ObjectPool::with_shared_tiered_byte_quota(
        8,
        8,
        Vec::<u8>::new,
        Arc::clone(&budget),
        1,
        |v: &Vec<u8>| v.capacity(),
    );
    assert!(b.insert(Vec::<u8>::with_capacity(100)).is_none());
    assert_eq!(a.metrics().idle_bytes, 500);
    // B 的 100 字节件落在自身保底内 → Reserve；两池保底各自在账、elastic 零。
    assert_eq!(tiered_snapshot(&budget), (1000, 500, 400, 100, 0));
}

/// 三账本读数聚合（文档化语义锚：total, held, reserved(0), reserved(1), elastic）。
fn tiered_snapshot(b: &TieredByteBudget) -> (usize, usize, usize, usize, usize) {
    (
        b.total(),
        b.held(),
        b.reserved_held(0),
        b.reserved_held(1),
        b.elastic_held(),
    )
}
