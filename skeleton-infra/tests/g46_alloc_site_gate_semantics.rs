#![cfg(feature = "memgov")]
//! G46 AllocSite 整改测试：两级 Relaxed 开关的采样语义与并发可见性（#322）。
//!
//! 票面钉牢的判据：
//! - **per-call sampled semantics**：每次 bump 独立按读取时观察到的两级开关
//!   判定，无记忆化；并发 toggle 只验证采样口径（同线程单调、无崩溃、计数
//!   ≤ 发出数），**不断言 toggle 返回即全局静止**——静止点由调用方外部
//!   barrier 建立，测试以 join + 复位闸后的精确计数段证明静止态语义。
//! - 单线程 on/off/re-enable、宏表声明序/独立性/重名 first-wins、零分配锚
//!   由 `tests/alloc_site.rs` 既有覆盖，本文件不重复。
//! - armor 9/10（开关非事务/禁作权限闸、计数可回绕/统计口径）为文档钉牢项，
//!   对应改动在 `src/alloc_site.rs` 模块与 API 文档。

use std::sync::{Mutex, MutexGuard, PoisonError};

use skeleton_infra::alloc_site::{AllocSite, set_global_enabled};
use skeleton_infra::alloc_sites;

// 本文件独立宏表（每个测试二进制独立命名空间，与他表互不干扰）。
alloc_sites! {
    static G46_SITES = {
        G46_TGT_A,
        G46_TGT_B,
    };
}

// ---- 文件内串行闸：语义测试拨进程级全局闸，必须互斥（同 alloc_site.rs 形态）----

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 测试前复位：两级开关全开 + 站点计数归零（串行闸内调用）。
fn fresh(site: &AllocSite) {
    set_global_enabled(true);
    site.set_enabled(true);
    site.reset();
}

/// 确定性逐 call 重判：两级开关的每一次组合变化都被**下一次** bump 独立
/// 重读——任何「开关缓存/记忆化」回归都会在首个跨组合 bump 上变红。
#[test]
fn per_call_gate_reevaluated_with_no_memoization() {
    let _g = serial();
    fresh(&G46_TGT_A);

    set_global_enabled(false);
    G46_TGT_A.set_enabled(false);
    G46_TGT_A.bump();
    assert_eq!(G46_TGT_A.count(), 0, "双关 ⇒ 零写入");

    G46_TGT_A.set_enabled(true);
    G46_TGT_A.bump();
    assert_eq!(
        G46_TGT_A.count(),
        0,
        "站点重开但全局仍关 ⇒ 仍零写入（全局闸逐 call 重读）"
    );

    set_global_enabled(true);
    G46_TGT_A.bump();
    assert_eq!(
        G46_TGT_A.count(),
        1,
        "两级都开 ⇒ 恰计 1（两级开关都被重读）"
    );

    // 反向次序（先关全局、再关站点）同样逐 call 重判；旁路历史保留。
    set_global_enabled(false);
    G46_TGT_A.bump();
    assert_eq!(G46_TGT_A.count(), 1, "全局关 ⇒ 旁路");
    set_global_enabled(true);
    G46_TGT_A.set_enabled(false);
    G46_TGT_A.bump();
    assert_eq!(G46_TGT_A.count(), 1, "站点关 ⇒ 旁路（历史保留）");
}

/// 并发全局闸 toggle stress：只断言 per-call sampled semantics——同线程两次
/// 读同一计数原子必须单调（原子 coherence）、全程无 panic、计数不超发出数；
/// **不断言** toggler 结束前闸处于任何特定状态。
#[test]
fn concurrent_global_toggle_only_sampled_semantics() {
    let _g = serial();
    fresh(&G46_TGT_A);

    const BUMPERS: usize = 4;
    const ITERS: u64 = 2_000;
    const TOTAL: u64 = BUMPERS as u64 * ITERS;
    const TOGGLE_ITERS: u32 = 40_000;

    let mut handles = Vec::new();
    for _ in 0..BUMPERS {
        handles.push(std::thread::spawn(|| {
            let mut last = 0u64;
            for _ in 0..ITERS {
                G46_TGT_A.bump();
                let now = G46_TGT_A.count();
                assert!(
                    now >= last,
                    "同线程对同一计数原子的两次读必须单调（coherence）"
                );
                last = now;
            }
        }));
    }
    handles.push(std::thread::spawn(|| {
        for i in 0..TOGGLE_ITERS {
            set_global_enabled(i % 2 == 0);
            if i % 256 == 0 {
                std::thread::yield_now();
            }
        }
    }));
    for h in handles {
        h.join().expect("并发 toggle 下 bump/toggle 均不得 panic");
    }

    let final_count = G46_TGT_A.count();
    assert!(
        final_count <= TOTAL,
        "采样语义上界：并发闸下计数不得超过发出数（final={final_count}, total={TOTAL}）"
    );

    // 静止态：所有生产者/toggler 已 join、闸复位为开 ⇒ per-call 精确语义
    // 恢复（这正是「静止点 = 外部 barrier（此处 join 即 barrier）」的正面
    // 证据；toggler 可能停在任意拍，闸复位由测试主体负责）。
    set_global_enabled(true);
    G46_TGT_A.reset();
    for _ in 0..5 {
        G46_TGT_A.bump();
    }
    assert_eq!(G46_TGT_A.count(), 5, "静止 + 闸开 ⇒ 逐 call 精确计数");
}

/// 并发站点开关 toggle stress：全局闸全程开，toggler 翻站点开关——判据同上
///（单调/无 panic/≤ 发出数），覆盖「global-off 与 site-off 两条旁路在并发面
/// 都只服从采样语义」。
#[test]
fn concurrent_site_toggle_only_sampled_semantics() {
    let _g = serial();
    fresh(&G46_TGT_B);

    const BUMPERS: usize = 4;
    const ITERS: u64 = 2_000;
    const TOTAL: u64 = BUMPERS as u64 * ITERS;
    const TOGGLE_ITERS: u32 = 40_000;

    let mut handles = Vec::new();
    for _ in 0..BUMPERS {
        handles.push(std::thread::spawn(|| {
            let mut last = 0u64;
            for _ in 0..ITERS {
                G46_TGT_B.bump();
                let now = G46_TGT_B.count();
                assert!(now >= last, "同线程读必须单调（coherence）");
                last = now;
            }
        }));
    }
    handles.push(std::thread::spawn(|| {
        for i in 0..TOGGLE_ITERS {
            G46_TGT_B.set_enabled(i % 2 == 0);
            if i % 256 == 0 {
                std::thread::yield_now();
            }
        }
    }));
    for h in handles {
        h.join().expect("并发 site toggle 下均不得 panic");
    }

    let final_count = G46_TGT_B.count();
    assert!(
        final_count <= TOTAL,
        "采样语义上界：计数不得超过发出数（final={final_count}, total={TOTAL}）"
    );

    // 静止态精确语义（join = 外部 barrier；站点闸复位为开）。
    G46_TGT_B.set_enabled(true);
    G46_TGT_B.reset();
    for _ in 0..5 {
        G46_TGT_B.bump();
    }
    assert_eq!(G46_TGT_B.count(), 5, "静止 + 站点开 ⇒ 逐 call 精确计数");
}
