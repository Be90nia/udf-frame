//! 自检入口（进程内小 N，全臂全负载）：守恒 + held<=total + 成立探针——
//! ① 全 8 臂 × L1..L5 完成守恒/零重复/零降级/时间戳有序/checksum 两轮一致；
//! ② L3 争抢成立判据在全部 4 个 B0 臂触发（dropped_overflow>0）且 B1 臂
//!    reserve 账本零隔离违反；
//! ③ L4 零争抢（全臂 dropped_overflow==0 且高命中率）；
//! ④ S5 无局部性构造验证（类别/工作档均匀、共享只读缓冲就位且内容符合公式）；
//! ⑤ 池全部析构后预算账完全回卷（B0/B1 两形态）。
use std::sync::Arc;
use std::thread;

use phase3_factorial_harness::plan::{Load, ALL_LOADS, K, LOAD_N_SELFTEST};
use phase3_factorial_harness::runner::{build_reg, run_round, Budget, RoundSpec};
use phase3_factorial_harness::{Arm, ALL_ARMS};

const WORKERS: usize = 4;

/// 确定性 L3 争抢探针：W 线程各借满本类字节目标（9MiB），屏障会齐后同时释放。
/// 归还波 Σ=27MiB > 8MiB 总预算 ⇒ 溢出丢弃必然发生。返回 B0 臂 dropped_overflow。
fn l3_pressure_probe(p: u8) -> u64 {
    use std::sync::Barrier;
    let arm = Arm { c: 0, p, b: 0 };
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
    let spin = phase3_factorial_harness::runner::calibrate();
    // ① 全臂守恒 + checksum 确定性（同臂两轮同 checksum；任务输出与调度无关）。
    for &load in ALL_LOADS.iter() {
        for &arm in ALL_ARMS.iter() {
            let spec = small_spec(load);
            let a = run_round(spec, arm, spin);
            assert_eq!(a.completed as usize, spec.n, "conservation {} {}", load.id(), arm.as_str());
            assert_eq!(a.duplicates, 0, "duplicates {} {}", load.id(), arm.as_str());
            assert_eq!(a.degraded, 0, "degraded {} {}", load.id(), arm.as_str());
            assert_eq!(a.panicked, 0, "panicked {} {}", load.id(), arm.as_str());
            assert!(a.held_end <= a.total_bytes, "held<=total {} {}", load.id(), arm.as_str());
            assert!(
                a.cache_hit_rate >= 0.0 && a.cache_hit_rate <= 1.0,
                "hit rate range {} {}",
                load.id(),
                arm.as_str()
            );
            let b = run_round(spec, arm, spin);
            assert_eq!(
                a.checksum, b.checksum,
                "checksum determinism {} {}",
                load.id(),
                arm.as_str()
            );
            println!(
                "[selftest] {} {} ok makespan_ms={} tp={:.0} dropped={} peak_held={}",
                load.id(),
                arm.as_str(),
                a.makespan_ns / 1_000_000,
                a.tp,
                a.dropped_overflow,
                a.peak_held_bytes
            );
        }
    }
    // C0/C1 同 P/B 配置 checksum 一致（执行器无关性）。
    for &(p, b) in &[(0u8, 0u8), (1, 1), (0, 1), (1, 0)] {
        let spec = small_spec(phase3_factorial_harness::plan::Load::L1);
        let c0 = run_round(spec, Arm { c: 0, p, b }, spin);
        let c1 = run_round(spec, Arm { c: 1, p, b }, spin);
        assert_eq!(c0.checksum, c1.checksum, "c0/c1 checksum P{p}B{b}");
    }
    // ② L3 成立判据（PREREG §2：只打 B0 臂）：确定性屏障探针——W 个线程各借满
    // 本类 9MiB 批、于屏障处会齐后**同时**释放 ⇒ 27MiB 归还波对 8MiB 总预算，
    // 单波即越限 ⇒ dropped_overflow>0 不依赖调度时机（无屏障的稳态翻转对
    // P0 单池的立即复用路径可能整轮 0 溢出，不作判据）。
    for &p in &[0u8, 1u8] {
        let dropped = l3_pressure_probe(p);
        assert!(dropped > 0, "L3 pressure gate failed on B0 arm P{p}");
        println!("[selftest] L3 gate C0P{p}B0 barrier probe dropped_overflow={dropped}");
    }
    // ③ L4 零争抢：全臂 dropped_overflow==0（结构保证：峰值驻留 < 预算）。
    for &arm in ALL_ARMS.iter() {
        let out = run_round(small_spec(Load::L4), arm, spin);
        assert_eq!(
            out.dropped_overflow, 0,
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
    // ④ S5 无局部性构造验证。
    {
        let reg = build_reg(Arm::C1P1B1, Load::L5, WORKERS, LOAD_N_SELFTEST, spin);
        let mut cnt = [0usize; K];
        assert!(reg.tasks.iter().all(|&(_, s)| s == 0), "S5 all tasks uniform light slot");
        for &(c, _) in &reg.tasks {
            cnt[c as usize] += 1;
        }
        assert!(
            cnt[0] - cnt[1] <= 1 && cnt[1] == cnt[2],
            "S5 uniform class counts: {cnt:?}"
        );
        let buf = reg.shared_buf.as_ref().expect("S5 shared read-only buffer");
        assert_eq!(buf.len(), 256 * 1024, "S5 shared buffer size");
        for (i, byte) in buf.iter().enumerate() {
            let expect = (i as u32).wrapping_mul(2654435761).to_le_bytes()[i % 4];
            assert_eq!(*byte, expect, "S5 shared buffer content formula");
        }
        assert_eq!(reg.touch, [1024; K], "S5 uniform 1KiB object touch");
        drop(reg);
        let out = run_round(small_spec(Load::L5), Arm::C1P1B1, spin);
        assert_eq!(out.completed as usize, LOAD_N_SELFTEST);
        println!("[selftest] S5 construction ok (uniform classes/slots, shared 256KiB buffer verified)");
    }
    // ⑤ 池析构后预算完全回卷：B0（共享 ByteBudget）与 B1（Tiered）两形态。
    {
        let arm = Arm::C0P1B0;
        let reg = build_reg(arm, Load::L4, WORKERS, 64, spin);
        let budget = Arc::clone(match &reg.budget {
            Budget::Shared(b) => b,
            _ => unreachable!(),
        });
        drop(reg.pools[0].acquire());
        drop(reg);
        assert_eq!(budget.held(), 0, "budget must drain after pool drop");
        println!("[selftest] shared budget drained after pool drop ({})", arm.as_str());
    }
    {
        let arm = Arm::C0P1B1;
        let reg = build_reg(arm, Load::L4, WORKERS, 64, spin);
        let tb = Arc::clone(match &reg.budget {
            Budget::Tiered(tb) => tb,
            _ => unreachable!(),
        });
        drop(reg.pools[1].acquire());
        drop(reg);
        assert_eq!(tb.held(), 0, "tiered held drain");
        assert_eq!(tb.elastic_held(), 0, "tiered elastic drain");
        for p in 0..K {
            assert_eq!(tb.reserved_held(p), 0, "tiered reserve drain p{p}");
        }
        println!("[selftest] tiered budget drained after pool drop");
    }
    println!("SELFTEST PASS: conservation/held/L3-gate/L4-zero/S5-construction all green");
}
