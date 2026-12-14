//! G28 重试 Corr⑥ 政策参数全域 property（GH #267 批次 G）。
//!
//! 缺口（seven-dim-gap-index G28 Corr ⑥）：裁决序/预算投影/耗尽回灌已有
//! 定向单测，缺「任意政策参数 attempts 上界 property」——本文件用确定性
//! LCG 采样政策参数域（次数 × base × max_delay × 预算），钉四条不变量：
//!
//! 1. **attempts 硬上界**：`1 ≤ attempts ≤ max_attempts` 恒成立（首试非重试，
//!    次数闸构造期必填 ≥1；任何路径不得越过次数闸）；
//! 2. **typed 终局一致**：`attempts == max ⇒ Exhausted`；`attempts < max ⇒
//!    OutOfBudget`（后者只在配了预算时可能——预算闸是唯一的提前停因）；
//! 3. **预算退化形**：`budget = 0` ⇒ 恰 1 次尝试即停（文档化「失败即停」）；
//! 4. **成功停机精确性**：op 在第 k 次（k ≤ max）成功 ⇒ Ok 且 op 恰被执行
//!    k 次（不虚试、不漏试）。
//!
//! 确定性：MockClock 虚拟推进（sleep 即 advance，时间线零真实 sleep）+
//! 恒等 jitter（`with_jitter(|d| d)`）——同 seed 失败可复现。
//! 禁三方：LCG 自写，零 proptest 依赖。

use std::sync::Arc;
use std::time::Duration;

use skeleton::clock::MockClock;
use std_ext::retry::{RetryError, RetryPolicy, retry};

/// 确定性 LCG（Numerical Recipes 常数）。
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    fn pick<T: Copy, const N: usize>(&mut self, table: &[T; N]) -> T {
        table[(self.next_u64() as usize) % N]
    }
}

/// 恒等 jitter 下的同步 retry 政策采样不变量：attempts 上界 + typed 终局一致。
///
/// 判别力：次数闸 off-by-one（`>=` 改 `>` 放行 max+1 次执行）直接违反不变量 1
/// 即红；预算闸删除（提前停因消失）违反不变量 2 的「OutOfBudget 只因预算」
/// 分支；budget=0 改成继续睡违反不变量 3。
#[test]
fn attempts_upper_bound_holds_across_policy_grid() {
    let mut rng = Lcg(0x1D3_2026_1214);
    let max_attempts_pool = [1u32, 2, 3, 5, 8];
    let base_pool = [
        Duration::from_millis(1),
        Duration::from_millis(2),
        Duration::from_millis(5),
    ];
    let max_delay_pool = [Duration::from_millis(10), Duration::from_millis(50)];
    let budget_pool: [Option<Duration>; 4] = [
        None,
        Some(Duration::ZERO),
        Some(Duration::from_millis(30)),
        Some(Duration::from_secs(10)),
    ];

    for _ in 0..512 {
        let max_attempts = max_attempts_pool[(rng.next_u64() as usize) % max_attempts_pool.len()];
        let base = rng.pick(&base_pool);
        let max_delay = rng.pick(&max_delay_pool);
        let budget = rng.pick(&budget_pool);

        let mut policy = RetryPolicy::new(max_attempts, base, max_delay).with_jitter(|d| d);
        if let Some(b) = budget {
            policy = policy.with_budget(b);
        }

        let exec = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let exec_for_op = exec.clone();
        let op = move || {
            exec_for_op.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err::<u32, _>("boom")
        };
        let clock = MockClock::new();
        let outcome = retry(op, &policy, &clock);

        match outcome {
            Err(RetryError::Exhausted { attempts, last }) => {
                assert_eq!(attempts, max_attempts, "次数闸停机: attempts 必须恰为 max");
                assert_eq!(last, "boom", "末次错误必须原样回灌");
            }
            Err(RetryError::OutOfBudget { attempts, .. }) => {
                assert!(
                    budget.is_some(),
                    "attempts={attempts}: 未配预算不得出现 OutOfBudget"
                );
                assert!(attempts < max_attempts, "预算停机: attempts 必须小于 max");
            }
            Ok(v) => panic!("恒失败 op 不得 Ok: {v:?}"),
        }

        // 不变量 1：硬上界（对两种终局统一断言）。
        let seen = exec.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            (1..=max_attempts).contains(&seen),
            "max={max_attempts}, budget={budget:?}: 执行次数 {seen} 越界"
        );
        // 不变量 2 反向：attempts == max 时终局必为 Exhausted 已由 match 证明；
        // 这里补「没配预算则绝无提前停」。
        if budget.is_none() {
            assert_eq!(seen, max_attempts, "无预算: 唯一停因是次数闸");
        }
        // 不变量 3：budget=0 失败即停（恰 1 次尝试）。
        if budget == Some(Duration::ZERO) {
            assert_eq!(seen, 1, "budget=0: 失败即停，恒 1 次尝试");
        }
    }
}

/// 成功停机精确性：op 第 k 次成功 ⇒ Ok 且恰执行 k 次（k 采样 1..=max）。
///
/// 判别力：多试一次（成功后仍进下一轮）或漏试（提前停）都会让执行计数
/// 偏离 k——op 计数就是测量仪。
#[test]
fn success_at_kth_attempt_runs_exactly_k_times() {
    let mut rng = Lcg(0x50FA_11E5_2026_1214);
    for _ in 0..256 {
        let max_attempts = 1u32 + (rng.next_u64() as u32) % 8;
        let k = 1u32 + (rng.next_u64() as u32) % max_attempts;
        let policy = RetryPolicy::new(
            max_attempts,
            Duration::from_millis(1),
            Duration::from_millis(10),
        )
        .with_jitter(|d| d);

        let exec = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let remaining = Arc::new(std::sync::atomic::AtomicU32::new(k - 1));
        let op = {
            let exec = exec.clone();
            let remaining = remaining.clone();
            move || {
                exec.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if remaining.fetch_sub(1, std::sync::atomic::Ordering::Relaxed) > 0 {
                    Err("transient")
                } else {
                    Ok(42u32)
                }
            }
        };
        let clock = MockClock::new();
        let outcome = retry(op, &policy, &clock);
        assert_eq!(outcome.unwrap(), 42, "k={k} 次后必须成功");
        assert_eq!(
            exec.load(std::sync::atomic::Ordering::Relaxed),
            k,
            "k={k}, max={max_attempts}: 必须恰执行 k 次"
        );
    }
}
