//! 自检入口（进程内小 N，全臂全负载）：机械不变量——
//! ① 全 4 臂 × L3/L4 完成守恒/零重复/零降级/时间戳有序/checksum 两轮一致
//!    （且同配四轮 checksum 互一致：预算形态/reserve 档位不改变任务可见行为）；
//! ② L3 争抢成立判据在全 4 臂触发（dropped_overflow>0），TIERED 臂
//!    reserve 零隔离违反（FLAT 臂无分层账本无此断言面）；
//! ③ L4 零争抢（全臂 dropped_overflow==0 且高命中率）；
//! ④ 池全部析构后预算账完全回卷（FLAT：held 清零；TIERED：held/elastic/reserved 清零）。
use std::sync::Arc;
use std::thread;

use reserve_sensitivity_harness::plan::{ALL_LOADS, K, LOAD_N_SELFTEST, Load};
use reserve_sensitivity_harness::runner::{Budget, RoundSpec, build_reg, calibrate, run_round};
use reserve_sensitivity_harness::{ALL_ARMS, Arm};

const WORKERS: usize = 4;

/// 确定性 L3 争抢探针：W 线程各借满本类字节目标（9MiB），屏障会齐后同时释放。
/// 归还波 Σ=36MiB > 8MiB 总预算 ⇒ 溢出丢弃必然发生（不依赖调度时机）。
fn l3_pressure_probe(arm: Arm) -> u64 {
    use std::sync::Barrier;
    let spin = [8u32; 4];
    let reg = build_reg(arm, Load::L3, WORKERS, LOAD_N_SELFTEST, spin);
    let barrier = Arc::new(Barrier::new(WORKERS));
    thread::scope(|s| {
        for t in 0..WORKERS {
            let reg = &reg;
            let barrier = &barrier;
            s.spawn(move || {
                let cls = t % K;
                let pool = &reg.pools[reg.pool_of_class[cls]];
                let batch = reg.batch[cls];
                let mut holds = Vec::with_capacity(batch);
                for _ in 0..batch {
                    holds.push(pool.acquire());
                }
                barrier.wait();
                drop(holds);
            });
        }
    });
    let mut dropped = 0u64;
    for pool in &reg.pools {
        dropped += pool.metrics().core.dropped_overflow;
        assert_eq!(pool.metrics().degraded, 0, "probe degraded borrow");
    }
    assert!(reg.budget.held() <= reg.total_bytes, "probe held<=total");
    if let Budget::Tiered(tb) = &reg.budget {
        assert_eq!(
            tb.reserve_isolation_violation(),
            0,
            "probe reserve isolation"
        );
        assert!(
            tb.reserved_held(0) <= tb.reserved_bytes(0),
            "probe reserved_held over reserve"
        );
    }
    drop(reg);
    dropped
}

fn small_spec(load: Load) -> RoundSpec {
    RoundSpec {
        load,
        workers: WORKERS,
        n: LOAD_N_SELFTEST,
    }
}

fn main() {
    let spin = calibrate();
    // ① 全臂守恒 + checksum 确定性（同臂两轮同 checksum；任务输出与调度无关）。
    for &load in ALL_LOADS.iter() {
        for &arm in ALL_ARMS.iter() {
            let spec = small_spec(load);
            let a = run_round(spec, arm, spin);
            assert_eq!(
                a.completed as usize,
                spec.n,
                "conservation {} {}",
                load.id(),
                arm.as_str()
            );
            assert_eq!(a.duplicates, 0, "duplicates {} {}", load.id(), arm.as_str());
            assert_eq!(a.degraded, 0, "degraded {} {}", load.id(), arm.as_str());
            assert_eq!(a.panicked, 0, "panicked {} {}", load.id(), arm.as_str());
            assert!(
                a.held_end <= a.total_bytes,
                "held<=total {} {}",
                load.id(),
                arm.as_str()
            );
            assert!(
                a.cache_hit_rate >= 0.0 && a.cache_hit_rate <= 1.0,
                "hit rate range {} {}",
                load.id(),
                arm.as_str()
            );
            assert!(a.held_read_ns_per_op > 0, "held_read observed");
            let b = run_round(spec, arm, spin);
            assert_eq!(
                a.checksum,
                b.checksum,
                "checksum determinism {} {}",
                load.id(),
                arm.as_str()
            );
            println!(
                "[selftest] {} {} ok makespan_ms={} tp={:.0} dropped={} peak_held={} held_read_ns/op={}",
                load.id(),
                arm.as_str(),
                a.makespan_ns / 1_000_000,
                a.tp,
                a.dropped_overflow,
                a.peak_held_bytes,
                a.held_read_ns_per_op
            );
        }
    }
    // 同配四臂 checksum 互一致（任务可见行为与预算形态/reserve 档位无关）。
    {
        let spec = small_spec(Load::L4);
        let flat = run_round(spec, Arm::Flat, spin);
        let t0 = run_round(spec, Arm::Tiered0, spin);
        let t20 = run_round(spec, Arm::Tiered20, spin);
        let t50 = run_round(spec, Arm::Tiered50, spin);
        assert_eq!(flat.checksum, t0.checksum, "checksum FLAT==TIERED-0");
        assert_eq!(flat.checksum, t20.checksum, "checksum FLAT==TIERED-20");
        assert_eq!(flat.checksum, t50.checksum, "checksum FLAT==TIERED-50");
        println!(
            "[selftest] cross-arm checksum equality ok (FLAT==TIERED-0==TIERED-20==TIERED-50)"
        );
    }
    // ② L3 成立判据（PREREG §3：只打 FLAT 臂作有效轮判据；此处四臂均探确定性成立）：
    // 确定性屏障探针——W 个线程各借满本类 9MiB 批、于屏障处会齐后**同时**释放
    // ⇒ 归还波对 8MiB 总预算，单波即越限 ⇒ dropped_overflow>0 不依赖调度时机。
    for &arm in ALL_ARMS.iter() {
        let dropped = l3_pressure_probe(arm);
        assert!(
            dropped > 0,
            "L3 pressure gate failed on arm {}",
            arm.as_str()
        );
        println!(
            "[selftest] L3 gate {} barrier probe dropped_overflow={dropped}",
            arm.as_str()
        );
    }
    // ③ L4 零争抢：全臂 dropped_overflow==0（结构保证：峰值驻留 < 预算）。
    for &arm in ALL_ARMS.iter() {
        let out = run_round(small_spec(Load::L4), arm, spin);
        assert_eq!(
            out.dropped_overflow,
            0,
            "L4 must be contention-free: arm {}",
            arm.as_str()
        );
        assert!(
            out.cache_hit_rate > 0.5,
            "L4 hit rate low on {}: {}",
            arm.as_str(),
            out.cache_hit_rate
        );
    }
    println!("[selftest] L4 zero-contention ok (all arms dropped_overflow==0)");
    // ④ 池析构后预算完全回卷：FLAT（held 清零）与 TIERED（held/elastic/reserved 清零）逐一验证。
    for &arm in ALL_ARMS.iter() {
        let reg = build_reg(arm, Load::L4, WORKERS, 64, spin);
        let budget = reg.budget.clone();
        drop(reg.pools[0].acquire());
        drop(reg);
        assert_eq!(budget.held(), 0, "held drain {}", arm.as_str());
        if let Budget::Tiered(tb) = &budget {
            assert_eq!(tb.elastic_held(), 0, "elastic drain {}", arm.as_str());
            assert_eq!(tb.reserved_held(0), 0, "reserve drain {}", arm.as_str());
        }
        println!(
            "[selftest] budget fully unwound after pool drop ({})",
            arm.as_str()
        );
    }
    println!("SELFTEST PASS: conservation/checksum/L3-gate/L4-zero/unwind all green");
}
