#![cfg(feature = "pool")]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;

use skeleton_infra::tiered_budget::{
    ClaimSource, RejectReason, RetentionDenied, TierSpec, TieredByteBudget,
};

fn spec(reserved_bytes: usize, elastic_enabled: bool) -> TierSpec {
    TierSpec {
        reserved_bytes,
        elastic_enabled,
    }
}

fn assert_denied_reason(result: Result<ClaimSource, RetentionDenied>, expected: RejectReason) {
    match result {
        Ok(src) => panic!("expected rejection {expected:?}, got Ok({src:?})"),
        Err(err) => assert_eq!(err.reason(), expected),
    }
}

/// 无外部依赖的确定性 SplitMix64 PRNG（固定 seed 可复现）。
struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, upper: usize) -> usize {
        (self.next_u64() % (upper as u64)) as usize
    }
}

fn assert_quiescent_conservation(budget: &TieredByteBudget) {
    let sum_reserved: usize = (0..budget.participant_count())
        .map(|p| budget.reserved_held(p))
        .sum();
    assert_eq!(
        budget.held(),
        sum_reserved + budget.elastic_held(),
        "quiescent held must equal sum of source ledgers"
    );
    assert!(budget.held() <= budget.total());
    for p in 0..budget.participant_count() {
        assert!(budget.reserved_held(p) <= budget.reserved_bytes(p));
    }
    assert!(budget.elastic_held() <= budget.elastic_capacity());
}

#[test]
fn tiered_budget_boundary_matrix_full() {
    // Σreserve = total - 1：elastic_capacity = 1。
    let b = TieredByteBudget::new(100, &[spec(60, true), spec(39, true)]);
    assert_eq!(b.elastic_capacity(), 1);

    // Σreserve == total：elastic_capacity = 0，满自身保底后一律拒收。
    let full_reserve = TieredByteBudget::new(100, &[spec(60, true), spec(40, true)]);
    assert_eq!(full_reserve.elastic_capacity(), 0);
    assert_eq!(full_reserve.try_take_for(1, 40), Ok(ClaimSource::Reserve));
    assert_denied_reason(
        full_reserve.try_take_for(1, 1),
        RejectReason::SourceQuotaUnavailable,
    );
    assert_eq!(full_reserve.held(), 40);

    // 真实「剩余保底 + 1 转 Elastic（无部分认领）」：reserve 30 先占 10，剩余保底 20，认领 21 = 剩余保底 + 1。
    let partial = TieredByteBudget::new(100, &[spec(30, true), spec(0, true)]);
    assert_eq!(partial.try_take_for(0, 10), Ok(ClaimSource::Reserve));
    assert_eq!(partial.reserved_available(0), 20);
    assert_eq!(partial.try_take_for(0, 21), Ok(ClaimSource::Elastic));
    assert_eq!(
        partial.reserved_held(0),
        10,
        "partial reserve must not be taken"
    );
    assert_eq!(partial.elastic_held(), 21);
    partial.give_back_for(0, ClaimSource::Elastic, 21);
    partial.give_back_for(0, ClaimSource::Reserve, 10);
    assert_eq!(partial.held(), 0);

    // 剩余保底耗尽后 n=1（>剩余保底 0）转已满 elastic → SourceQuotaUnavailable；
    // 恰等 elastic 剩余 50 认领成功、elastic 剩余 0 后再认领必拒。
    let matrix = TieredByteBudget::new(100, &[spec(30, true), spec(20, true)]);
    assert_eq!(matrix.elastic_capacity(), 50);
    assert_eq!(matrix.try_take_for(0, 30), Ok(ClaimSource::Reserve));
    assert_eq!(matrix.reserved_available(0), 0);
    assert_eq!(matrix.try_take_for(0, 50), Ok(ClaimSource::Elastic));
    assert_eq!(matrix.elastic_held(), 50);
    assert_eq!(matrix.elastic_available(), 0);
    assert_denied_reason(
        matrix.try_take_for(0, 1),
        RejectReason::SourceQuotaUnavailable,
    );
    assert_denied_reason(
        matrix.try_take_for(0, usize::MAX),
        RejectReason::SourceQuotaUnavailable,
    );
    matrix.give_back_for(0, ClaimSource::Elastic, 50);
    assert_eq!(matrix.elastic_held(), 0);
    assert_eq!(matrix.held(), 30);
    assert_eq!(matrix.try_take_for(1, 50), Ok(ClaimSource::Elastic));
    assert_denied_reason(
        matrix.try_take_for(1, 21),
        RejectReason::SourceQuotaUnavailable,
    );
    assert_quiescent_conservation(&matrix);

    // `total` 校验允许 `Σreserve == total`，拒绝 `total + 1` 与溢出。
    assert!(
        std::panic::catch_unwind(|| {
            TieredByteBudget::new(100, &[spec(usize::MAX, true), spec(2, true)])
        })
        .is_err()
    );
    assert_eq!(matrix.available(), 100 - matrix.held());
}

#[test]
fn tiered_budget_elastic_enabled_false_never_borrows() {
    let budget = TieredByteBudget::new(200, &[spec(10, false), spec(0, false), spec(0, true)]);
    assert_eq!(budget.try_take_for(0, 10), Ok(ClaimSource::Reserve));
    assert_denied_reason(
        budget.try_take_for(0, 1),
        RejectReason::SourceQuotaUnavailable,
    );
    assert_denied_reason(
        budget.try_take_for(1, 1),
        RejectReason::SourceQuotaUnavailable,
    );
    assert_eq!(budget.try_take_for(2, 150), Ok(ClaimSource::Elastic));
    assert_eq!(budget.elastic_held(), 150);
    assert_eq!(budget.elastic_available(), 40);
    assert_eq!(budget.granted_elastic(), 1);
    assert_eq!(budget.granted_reserve(), 1);
    assert_eq!(budget.rejected(), 2);
    assert_eq!(budget.reserve_isolation_violation(), 0);
}

#[test]
fn tiered_budget_source_caps_and_claim_source_correspondence() {
    // 2 参与者 reserve 各 10，elastic_capacity = 20：单参与者硬顶 = reserve_i + elastic_capacity = 30。
    let budget = TieredByteBudget::new(40, &[spec(10, true), spec(10, true)]);
    for _ in 0..2 {
        assert_eq!(budget.try_take_for(0, 5), Ok(ClaimSource::Reserve));
    }
    assert_eq!(budget.reserved_held(0), 10);
    assert_eq!(budget.elastic_held(), 0);

    assert_eq!(budget.try_take_for(0, 20), Ok(ClaimSource::Elastic));
    assert_eq!(budget.reserved_held(0), 10);
    assert_eq!(budget.elastic_held(), 20);
    assert_eq!(budget.held(), 30);
    assert_denied_reason(
        budget.try_take_for(0, 1),
        RejectReason::SourceQuotaUnavailable,
    );
    assert_eq!(budget.try_take_for(1, 10), Ok(ClaimSource::Reserve));
    assert_denied_reason(
        budget.try_take_for(1, 1),
        RejectReason::SourceQuotaUnavailable,
    );
    assert_quiescent_conservation(&budget);
}

#[test]
fn tiered_budget_hard_reserve_guarantee_under_flood() {
    // A 保底 32 + elastic 开；B 保底 0 + elastic 洪泛；total 256（elastic_capacity 224）。
    let budget = TieredByteBudget::new(256, &[spec(32, true), spec(0, true)]);
    let b = Arc::clone(&budget);
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flood = Arc::clone(&stop);
    let flood = thread::spawn(move || {
        let mut local = Vec::new();
        while !stop_flood.load(Ordering::Relaxed) {
            if local.len() < 32 && b.try_take_for(1, 17).is_ok() {
                local.push(17usize);
            } else if let Some(n) = local.pop() {
                b.give_back_for(1, ClaimSource::Elastic, n);
            }
        }
        for n in local {
            b.give_back_for(1, ClaimSource::Elastic, n);
        }
    });

    let mut failure: Option<String> = None;
    for _ in 0..4_000usize {
        let avail = budget.reserved_available(0);
        if avail > 0 {
            let n = avail.min(4);
            match budget.try_take_for(0, n) {
                Ok(ClaimSource::Reserve) => budget.give_back_for(0, ClaimSource::Reserve, n),
                Ok(other) => {
                    failure = Some(format!("unexpected source from reserve quota: {other:?}"));
                    break;
                }
                Err(err) => {
                    failure = Some(format!(
                        "claim within own remaining reserve failed: {err:?}"
                    ));
                    break;
                }
            }
        }
        if budget.held() > budget.total() {
            failure = Some("held exceeded total".to_string());
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    flood.join().unwrap();
    assert!(failure.is_none(), "{}", failure.unwrap_or_default());
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.elastic_held(), 0);
    assert_eq!(budget.reserve_isolation_violation(), 0);
    assert_quiescent_conservation(&budget);
}

#[test]
fn tiered_budget_counters_exact_and_zero_roundtrip() {
    let budget = TieredByteBudget::new(100, &[spec(20, true), spec(20, false)]);
    let mut reserve_holds = [0usize; 2];
    let mut elastic_hold = 0usize;
    let mut src_counts = (0usize, 0usize, 0usize); // reserve ok, elastic ok, rejected

    let mut account = |p: usize, n: usize| match budget.try_take_for(p, n) {
        Ok(ClaimSource::Reserve) => {
            reserve_holds[p] += n;
            src_counts.0 += 1;
        }
        Ok(ClaimSource::Elastic) => {
            elastic_hold += n;
            src_counts.1 += 1;
        }
        Err(err) => {
            assert_eq!(err.reason(), RejectReason::SourceQuotaUnavailable);
            src_counts.2 += 1;
        }
    };
    for &n in &[0usize, 5, 15, 20, 1, 10, 30, 100, 0, 1, 1] {
        account(0, n);
        account(1, n);
    }
    assert_eq!(budget.attempts(), 22);
    assert_eq!(budget.granted(), src_counts.0 + src_counts.1);
    assert_eq!(budget.rejected(), src_counts.2);
    assert_eq!(budget.granted_reserve(), src_counts.0);
    assert_eq!(budget.granted_elastic(), src_counts.1);
    assert_eq!(budget.reserve_exhausted_reject(), src_counts.2);
    assert_eq!(budget.reserve_isolation_violation(), 0);

    for (p, &amount) in reserve_holds.iter().enumerate() {
        if amount > 0 {
            budget.give_back_for(p, ClaimSource::Reserve, amount);
        }
    }
    if elastic_hold > 0 {
        budget.give_back_for(0, ClaimSource::Elastic, elastic_hold);
    }
    assert_eq!(budget.held(), 0);
    assert_eq!(budget.elastic_held(), 0);
    assert_eq!(budget.reserved_held(0), 0);
    assert_eq!(budget.reserved_held(1), 0);
    assert_eq!(budget.reserved_available(0), 20);
    assert_eq!(budget.reserved_available(1), 20);
}

#[test]
fn tiered_budget_same_participant_concurrent_c2_exact_fill() {
    // C2 定向：同 participant 多 worker 并发认领同一剩余保底 + elastic，恰好占满不超额。
    let budget = TieredByteBudget::new(150, &[spec(100, true)]);
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let b = Arc::clone(&budget);
            thread::spawn(move || {
                let mut local_ok = 0usize;
                let mut local_reserve_ok = 0usize;
                let mut local_elastic_ok = 0usize;
                for _ in 0..2_000 {
                    if let Ok(src) = b.try_take_for(0, 7) {
                        match src {
                            ClaimSource::Reserve => local_reserve_ok += 1,
                            ClaimSource::Elastic => local_elastic_ok += 1,
                        }
                        local_ok += 1;
                    }
                    assert!(b.reserved_held(0) <= b.reserved_bytes(0));
                    assert!(b.elastic_held() <= b.elastic_capacity());
                    assert!(b.held() <= b.total());
                }
                (local_ok, local_reserve_ok, local_elastic_ok)
            })
        })
        .collect();
    let mut total_ok = 0usize;
    let mut total_r_ok = 0usize;
    let mut total_e_ok = 0usize;
    for h in threads {
        let (ok, r_ok, e_ok) = h.join().unwrap();
        total_ok += ok;
        total_r_ok += r_ok;
        total_e_ok += e_ok;
    }
    // reserve 100 容纳 14 笔 7（98B），elastic 50 容纳 7 笔 7（49B），合计恰 21 笔 = 147B。
    assert_eq!(total_ok, 21);
    assert_eq!(budget.reserved_held(0), 98);
    assert_eq!(budget.elastic_held(), 49);
    assert_eq!(budget.held(), 147);
    assert_eq!(budget.granted(), 21);
    assert_eq!(budget.granted_reserve(), 14);
    assert_eq!(budget.granted_elastic(), 7);
    assert_eq!(total_r_ok, budget.granted_reserve());
    assert_eq!(total_e_ok, budget.granted_elastic());
    assert_eq!(total_r_ok + total_e_ok, budget.granted());
    assert_quiescent_conservation(&budget);

    budget.give_back_for(0, ClaimSource::Reserve, 98);
    budget.give_back_for(0, ClaimSource::Elastic, 49);
    assert_eq!(budget.held(), 0);
    assert_eq!(budget.elastic_held(), 0);
    assert_eq!(budget.reserved_held(0), 0);
}

#[test]
fn tiered_budget_phantom_pressure_and_release_order_watchdog() {
    // ADR §7.3 gateway + 双序守夜：每个 victim 独占自己的 participant，每次仅持有 1 笔 5B
    // （< 自身保底 10B）且立即对称归还，故硬保证要求任何一次认领都不得 Err。本测试以高并发洪泛压力窗口
    // 守夜（无 rendezvous 强制撞窗，命中为概率性；对 M01/M02 反序的杀伤由 MUT 两轮全跑实测确认）。
    let total = 256;
    let victim_count = 4;
    let mut tiers = vec![spec(10, true); victim_count];
    tiers.push(spec(0, true)); // index 4：elastic 洪泛参与者
    let budget = TieredByteBudget::new(total, &tiers);

    let mut handles = Vec::new();
    for _ in 0..12 {
        let b = Arc::clone(&budget);
        handles.push(thread::spawn(move || {
            let mut local = Vec::new();
            for _ in 0..400_000usize {
                if local.len() < 6 {
                    if b.try_take_for(4, 12).is_ok() {
                        local.push(12usize);
                    }
                } else if let Some(n) = local.pop() {
                    b.give_back_for(4, ClaimSource::Elastic, n);
                }
                if local.len() >= 4 && b.held().is_multiple_of(3) {
                    if let Some(n) = local.pop() {
                        b.give_back_for(4, ClaimSource::Elastic, n);
                    }
                }
            }
            for n in local {
                b.give_back_for(4, ClaimSource::Elastic, n);
            }
        }));
    }

    let mut victims = Vec::new();
    for p in 0..victim_count {
        let b = Arc::clone(&budget);
        victims.push(thread::spawn(move || {
            for iter in 0..300_000usize {
                match b.try_take_for(p, 5) {
                    Ok(src) => {
                        assert_eq!(src, ClaimSource::Reserve);
                        assert!(b.reserved_held(p) <= b.reserved_bytes(p));
                        b.give_back_for(p, src, 5);
                    }
                    Err(err) => {
                        panic!(
                            "phantom/spurious reserve rejection at iter {iter}: p={p} err={err:?} \
                             observed_held={} total={} reserved_held={} elastic_held={}",
                            b.held(),
                            b.total(),
                            b.reserved_held(p),
                            b.elastic_held()
                        );
                    }
                }
            }
        }));
    }
    let mut join_failed = false;
    for h in victims.into_iter().chain(handles) {
        if h.join().is_err() {
            join_failed = true;
        }
    }
    assert!(
        !join_failed,
        "watchdog thread reported reserve rejection/panic"
    );
    assert_eq!(budget.held(), 0);
    assert_eq!(budget.elastic_held(), 0);
    assert_quiescent_conservation(&budget);
}

#[test]
fn tiered_budget_concurrent_mirror_conservation_16_threads() {
    // 契约最硬判据：16 线程并发认领/归还，测试侧维护独立在途字节镜像 `mirror`。
    // 任一时刻 mirror 对应的字节集合 ⊆ 模块 held 覆盖的字节集合（Ok 先落模块 held 再入
    // mirror；归还先调 give_back_for 减模块 held 再减 mirror），故 mirror <= total 恒成立。
    let total = 4_096usize;
    let mut tiers = Vec::new();
    for i in 0..8 {
        tiers.push(spec(256, i % 3 != 0)); // 部分 elastic_enabled=false
    }
    let budget = TieredByteBudget::new(total, &tiers);
    let mirror = Arc::new(AtomicUsize::new(0));
    let stop_monitor = Arc::new(AtomicBool::new(false));

    let mon_b = Arc::clone(&budget);
    let mon_mirror = Arc::clone(&mirror);
    let mon_stop = Arc::clone(&stop_monitor);
    let monitor = thread::spawn(move || {
        let mut max_held = 0usize;
        while !mon_stop.load(Ordering::Relaxed) {
            let h = mon_b.held();
            assert!(h <= total, "module held() exceeded total: {h} > {total}");
            max_held = max_held.max(h);
            assert!(mon_mirror.load(Ordering::Relaxed) <= total);
            assert!(mon_b.elastic_held() <= mon_b.elastic_capacity());
            for p in 0..8 {
                assert!(mon_b.reserved_held(p) <= mon_b.reserved_bytes(p));
            }
        }
        max_held
    });

    let mut workers = Vec::new();
    for t in 0..16usize {
        let b = Arc::clone(&budget);
        let m = Arc::clone(&mirror);
        workers.push(thread::spawn(move || {
            let mut rng = Rng(0xC0FF_EE00 + t as u64);
            let mut outstanding: Vec<(usize, ClaimSource, usize)> = Vec::new();
            let mut local_bytes = 0usize;
            for _ in 0..6_000usize {
                let p = rng.below(8);
                let choice = rng.below(4);
                let n = match choice {
                    0 => 0,
                    1 => rng.below(64) + 1,
                    2 => rng.below(320) + 1,
                    _ => rng.below(16) + 1,
                };
                if local_bytes + n <= 2_048 || n == 0 {
                    if let Ok(src) = b.try_take_for(p, n) {
                        local_bytes += n;
                        let now = m.fetch_add(n, Ordering::AcqRel) + n;
                        assert!(
                            now <= total,
                            "in-flight mirror exceeded total (Ok over-admission): {now} > {total}"
                        );
                        assert!(b.held() <= total);
                        outstanding.push((p, src, n));
                    }
                }
                while outstanding.len() > 4 && rng.below(3) != 0 {
                    let idx = rng.below(outstanding.len());
                    let (op, src, on) = outstanding.swap_remove(idx);
                    b.give_back_for(op, src, on);
                    local_bytes -= on;
                    m.fetch_sub(on, Ordering::AcqRel);
                }
            }
            for (p, src, n) in outstanding {
                b.give_back_for(p, src, n);
                m.fetch_sub(n, Ordering::AcqRel);
            }
        }));
    }
    let mut worker_failed = false;
    for w in workers {
        if w.join().is_err() {
            worker_failed = true;
        }
    }
    stop_monitor.store(true, Ordering::Relaxed);
    monitor.join().unwrap();
    assert!(!worker_failed, "16-thread mirror worker panicked");

    assert_eq!(mirror.load(Ordering::Relaxed), 0);
    assert_eq!(budget.held(), 0);
    assert_eq!(budget.elastic_held(), 0);
    for p in 0..budget.participant_count() {
        assert_eq!(budget.reserved_held(p), 0);
    }
    assert_quiescent_conservation(&budget);

    // 非零静息态精确守恒。
    let non_zero = TieredByteBudget::new(100, &[spec(20, true), spec(20, true)]);
    assert_eq!(non_zero.try_take_for(0, 15), Ok(ClaimSource::Reserve));
    assert_eq!(non_zero.try_take_for(1, 25), Ok(ClaimSource::Elastic));
    assert_quiescent_conservation(&non_zero);
    assert_eq!(non_zero.held(), 40);
}

#[test]
fn tiered_budget_random_seeded_serial_oracle_differential() {
    // ADR §7.1 串行参考模型对拍：固定 seed 生成含边界/溢出的随机操作序列，逐步比对。
    let tiers_arr = [
        spec(30, true),
        spec(20, false),
        spec(0, true),
        spec(50, true),
    ];
    let total = 150usize; // elastic_capacity = 50
    let budget = TieredByteBudget::new(total, &tiers_arr);
    let mut model_reserve = [0usize; 4];
    let mut model_elastic = 0usize;
    let mut outstanding: Vec<(usize, ClaimSource, usize)> = Vec::new();
    let mut rng = Rng(0x1234_5678_9ABC_DEF0);

    for _ in 0..20_000usize {
        if !outstanding.is_empty() && rng.below(3) == 0 {
            let idx = rng.below(outstanding.len());
            let (p, src, n) = outstanding.swap_remove(idx);
            budget.give_back_for(p, src, n);
            match src {
                ClaimSource::Reserve => model_reserve[p] -= n,
                ClaimSource::Elastic => model_elastic -= n,
            }
        } else {
            let p = rng.below(4);
            let n = match rng.below(5) {
                0 => 0,
                1 => rng.below(35),
                2 => rng.below(60),
                3 => rng.below(160),
                _ => usize::MAX - rng.below(3),
            };
            let remaining_reserve = tiers_arr[p].reserved_bytes - model_reserve[p];
            let expected: Result<ClaimSource, RejectReason> = if n == 0 || n <= remaining_reserve {
                Ok(ClaimSource::Reserve)
            } else if tiers_arr[p].elastic_enabled && n <= budget.elastic_capacity() - model_elastic
            {
                Ok(ClaimSource::Elastic)
            } else {
                Err(RejectReason::SourceQuotaUnavailable)
            };
            if expected == Ok(ClaimSource::Reserve) && n > 0 {
                assert!(n <= total - budget.held());
            }
            let actual = budget.try_take_for(p, n);
            assert_eq!(
                actual.map_err(|e| e.reason()),
                expected,
                "mismatch at p={p} n={n} reserve_model={model_reserve:?} elastic_model={model_elastic}"
            );
            match actual {
                Ok(ClaimSource::Reserve) => {
                    model_reserve[p] += n;
                    outstanding.push((p, ClaimSource::Reserve, n));
                }
                Ok(ClaimSource::Elastic) => {
                    model_elastic += n;
                    outstanding.push((p, ClaimSource::Elastic, n));
                }
                Err(_) => {}
            }
        }
        for (p, item) in model_reserve.iter().enumerate() {
            assert_eq!(budget.reserved_held(p), *item);
        }
        assert_eq!(budget.elastic_held(), model_elastic);
        assert_eq!(
            budget.held(),
            model_reserve.iter().sum::<usize>() + model_elastic
        );
        assert!(budget.held() <= total);
    }
    for (p, src, n) in outstanding {
        budget.give_back_for(p, src, n);
    }
    assert_eq!(budget.held(), 0);
    assert_quiescent_conservation(&budget);
}

#[test]
fn tiered_budget_multi_worker_counters_and_drain_conservation() {
    let budget = TieredByteBudget::new(
        320,
        &[
            spec(40, true),
            spec(40, false),
            spec(0, true),
            spec(80, true),
        ],
    );
    let granted_ok = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let rejected_by_reason = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let mut handles = Vec::new();
    for t in 0..8usize {
        let b = Arc::clone(&budget);
        let g = Arc::clone(&granted_ok);
        let r = Arc::clone(&rejected_by_reason);
        handles.push(thread::spawn(move || {
            let mut rng = Rng(99 + t as u64 * 7919);
            let mut local: Vec<(usize, ClaimSource, usize)> = Vec::new();
            for _ in 0..10_000 {
                let p = rng.below(4);
                let n = rng.below(24);
                match b.try_take_for(p, n) {
                    Ok(ClaimSource::Reserve) => {
                        g[0].fetch_add(1, Ordering::Relaxed);
                        local.push((p, ClaimSource::Reserve, n));
                    }
                    Ok(ClaimSource::Elastic) => {
                        g[1].fetch_add(1, Ordering::Relaxed);
                        local.push((p, ClaimSource::Elastic, n));
                    }
                    Err(err) => {
                        match err.reason() {
                            RejectReason::GlobalCapFull => r[0].fetch_add(1, Ordering::Relaxed),
                            RejectReason::SourceQuotaUnavailable => {
                                r[1].fetch_add(1, Ordering::Relaxed)
                            }
                        };
                    }
                }
                if local.len() > 6 {
                    if let Some((lp, lsrc, ln)) = local.pop() {
                        b.give_back_for(lp, lsrc, ln);
                    }
                }
                assert!(b.held() <= b.total());
            }
            for (lp, lsrc, ln) in local {
                b.give_back_for(lp, lsrc, ln);
            }
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(
        budget.granted_reserve(),
        granted_ok[0].load(Ordering::Relaxed)
    );
    assert_eq!(
        budget.granted_elastic(),
        granted_ok[1].load(Ordering::Relaxed)
    );
    let ext_global = rejected_by_reason[0].load(Ordering::Relaxed);
    let ext_source = rejected_by_reason[1].load(Ordering::Relaxed);
    assert_eq!(budget.rejected_global_cap(), ext_global);
    assert_eq!(budget.rejected_source_quota(), ext_source);
    assert_eq!(budget.rejected(), ext_global + ext_source);
    assert_eq!(budget.attempts(), budget.granted() + budget.rejected());
    assert_eq!(budget.held(), 0);
    assert_quiescent_conservation(&budget);
}

#[test]
fn tiered_budget_reject_reason_subcounters_and_underflow_compensation() {
    // 外部 crate 视角：公开 API 确定性触发 SourceQuotaUnavailable 各类子路径，
    // 并验证越界/下溢 panic 不计入拒收计数、源下溢 panic 后 held 完全回补。
    let budget = TieredByteBudget::new(40, &[spec(10, false), spec(10, true), spec(0, false)]);
    assert_eq!(budget.try_take_for(0, 10), Ok(ClaimSource::Reserve));
    assert_denied_reason(
        budget.try_take_for(0, 1),
        RejectReason::SourceQuotaUnavailable,
    );
    assert_denied_reason(
        budget.try_take_for(2, 1),
        RejectReason::SourceQuotaUnavailable,
    );
    assert_eq!(budget.try_take_for(1, 10), Ok(ClaimSource::Reserve));
    assert_eq!(budget.try_take_for(1, 20), Ok(ClaimSource::Elastic));
    assert_denied_reason(
        budget.try_take_for(1, 3),
        RejectReason::SourceQuotaUnavailable,
    );
    assert_denied_reason(
        budget.try_take_for(2, 5),
        RejectReason::SourceQuotaUnavailable,
    );

    assert_eq!(budget.rejected_source_quota(), 4);
    assert_eq!(budget.rejected_global_cap(), 0);
    assert_eq!(budget.rejected(), 4);
    assert_eq!(budget.reserve_exhausted_reject(), 4);
    assert_eq!(budget.granted(), 3);
    assert_eq!(budget.attempts(), 7);

    assert!(
        std::panic::catch_unwind(|| budget.give_back_for(0, ClaimSource::Elastic, 25)).is_err()
    );
    assert!(
        std::panic::catch_unwind(|| budget.give_back_for(99, ClaimSource::Elastic, 1)).is_err()
    );
    assert!(std::panic::catch_unwind(|| budget.try_take_for(99, 1)).is_err());
    assert_eq!(budget.held(), 40);
    assert_eq!(budget.reserved_held(0), 10);
    assert_eq!(budget.reserved_held(1), 10);
    assert_eq!(budget.elastic_held(), 20);
    assert_eq!(budget.rejected_source_quota(), 4);
    assert_eq!(budget.rejected_global_cap(), 0);
    assert_eq!(budget.rejected(), 4);
    assert_eq!(budget.granted(), 3);
    assert_eq!(budget.attempts(), 7);

    budget.give_back_for(0, ClaimSource::Reserve, 10);
    budget.give_back_for(1, ClaimSource::Reserve, 10);
    budget.give_back_for(1, ClaimSource::Elastic, 20);
    assert_eq!(budget.held(), 0);
    assert_quiescent_conservation(&budget);
    assert_eq!(budget.rejected(), 4);
}
