//! G08 #284：`Clock` 实现者契约的可复用 contract 测试模板（DAR G08-D3）。
//!
//! 用途：第三方 `Clock` 实现把自家实例代入本文件同形断言，验证 trait 文档
//! 「实现者契约」中**可验证的子集**：
//!
//! - C1（全实现通用）：同实例多次读取单调非递减（允许相等）；
//! - C2（全实现通用）：并发读取下每读者自身序列仍非递减（跨线程对无全序
//!   语义，不作断言）；MockClock 变体加独立推进者，验证推进/读取并发串行化；
//! - C3（全实现通用）：挂钟面允许回拨，**不测单调**，只验证并发调用安全；
//! - MockClock 专属（不进通用模板——第三方实现无 `advance`）：advance 后
//!   Instant 面差值精确等于 delta；
//! - SystemClock 专属（不进通用模板）：双面直通 std 读数窗口。
//!
//! 模板纪律（DAR G08-D3）：helper 不要求实现提供 rewind/set_time/sleep/
//! 内部状态访问；不以真实 sleep 作为时序证明（全部 thread join 确定性同步）。

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use skeleton::clock::{Clock, MockClock, SystemClock};

/// C1（全实现通用）：同一实例连续 `reads` 次读取逐对非递减（允许相等）。
fn assert_same_instance_monotonic(clock: &dyn Clock, reads: usize) {
    let mut prev = clock.now_instant();
    for _ in 0..reads {
        let cur = clock.now_instant();
        assert!(
            cur >= prev,
            "now_instant 回退：{prev:?} -> {cur:?}（契约 C1）"
        );
        prev = cur;
    }
}

/// C2（全实现通用）：`threads` 个读者并发读同一实例，join 后逐一验证各读者
/// 自身序列非递减（同实例单调义务在并发下不被破坏；线程安全义务 C5）。
fn assert_concurrent_reads_monotonic(
    clock: Arc<dyn Clock>,
    threads: usize,
    reads_per_thread: usize,
) {
    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let clock = Arc::clone(&clock);
            thread::spawn(move || {
                (0..reads_per_thread)
                    .map(|_| clock.now_instant())
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    for seq in handles
        .into_iter()
        .map(|h| h.join().expect("读者线程 panic"))
    {
        for pair in seq.windows(2) {
            assert!(
                pair[1] >= pair[0],
                "并发读取回退：{:?} -> {:?}（契约 C1/C5）",
                pair[0],
                pair[1]
            );
        }
    }
}

// —— 通用契约（任何 Clock 实现可代入）——

#[test]
fn contract_c1_system_clock_same_instance_never_regresses() {
    assert_same_instance_monotonic(&SystemClock, 64);
}

#[test]
fn contract_c1_mock_clock_same_instance_never_regresses_across_advances() {
    let clock = MockClock::new();
    for _ in 0..8 {
        assert_same_instance_monotonic(&clock, 4);
        clock.advance(Duration::from_millis(1));
    }
}

#[test]
fn contract_c2_concurrent_readers_never_regress_system_clock() {
    assert_concurrent_reads_monotonic(Arc::new(SystemClock), 4, 32);
}

#[test]
fn contract_c2_mock_concurrent_readers_and_advancer_stay_ordered() {
    // 独立推进者与读者并发：读者序列仍须非递减（Mutex 串行化推进/读取），
    // 且全部推进被接受（并发推进不丢：终态 offset ≥ 全量 delta）。
    let clock = Arc::new(MockClock::new());
    let advancer = {
        let clock = Arc::clone(&clock);
        thread::spawn(move || {
            for _ in 0..32 {
                clock.advance(Duration::from_millis(1));
            }
        })
    };
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let clock = Arc::clone(&clock);
            thread::spawn(move || (0..32).map(|_| clock.now_instant()).collect::<Vec<_>>())
        })
        .collect();
    for seq in readers
        .into_iter()
        .map(|h| h.join().expect("读者线程 panic"))
    {
        for pair in seq.windows(2) {
            assert!(
                pair[1] >= pair[0],
                "推进并发下读取回退：{:?} -> {:?}",
                pair[0],
                pair[1]
            );
        }
    }
    advancer.join().expect("推进者线程 panic");
    assert!(
        clock.unix_offset() >= Duration::from_millis(32),
        "并发推进不得丢失：{}",
        clock.unix_offset().as_millis()
    );
}

#[test]
fn contract_c3_wall_clock_face_concurrently_safe_without_monotonicity_claim() {
    // now_system 允许回拨（NTP/管理员）：契约不提供单调性，模板不测单调——
    // 只验证并发双面调用全部安全完成（线程安全义务），返回类型正确。
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let clock = Arc::clone(&clock);
            thread::spawn(move || {
                for _ in 0..16 {
                    let _: Instant = clock.now_instant();
                    let _: SystemTime = clock.now_system();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("并发双面调用不得 panic");
    }
}

#[test]
fn trait_object_injection_shape_runs_generic_contract() {
    // Arc<dyn Clock> 注入形态（生产/测试标准形）在 dyn 面上走通用契约 C1。
    let mock: Arc<dyn Clock> = Arc::new(MockClock::new());
    assert_same_instance_monotonic(&*mock, 8);
}

// —— MockClock 专属（不进通用模板：第三方实现无 advance）——

#[test]
fn mock_only_advance_moves_instant_face_by_exactly_delta() {
    let clock = MockClock::new();
    let before = clock.now_instant();
    let delta = Duration::from_millis(150);
    clock.advance(delta);
    assert_eq!(
        clock.now_instant().checked_duration_since(before),
        Some(delta),
        "advance 后 Instant 面差值必须精确等于 delta"
    );
    assert_eq!(clock.unix_offset(), delta, "挂钟面 offset 同步精确推进");
}

// —— SystemClock 专属（不进通用模板）——

#[test]
fn system_only_faces_read_within_real_std_windows() {
    let clock = SystemClock;
    let i0 = Instant::now();
    let r0 = SystemTime::now();
    let vi = clock.now_instant();
    let vr = clock.now_system();
    let i1 = Instant::now();
    let r1 = SystemTime::now();
    assert!(i0 <= vi && vi <= i1, "Instant 面必须直通 std 单调钟");
    assert!(r0 <= vr && vr <= r1, "挂钟面必须直通 std 挂钟");
}
