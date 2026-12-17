//! G17 `backoff_delay` 性质矩阵（gh-293 P2 / DAR G17-D2）：Duration 端点与
//! 代数性质证据。公式唯一真源 = `min(base.saturating_mul(attempt), max)`；
//! 本文件不改公式，只钉证据。
//!
//! 零依赖纪律：随机对拍用固定种子 LCG（确定性回放，禁引入 rng crate）。
//!
//! Mutation 对账（票面验收）：
//! - `saturating_mul` → `*`：溢出臂 panic（debug 溢出检查）⇒ 红；
//! - 删/错置 `.min(max)`：截平臂红；
//! - attempt=0 语义改变：ZERO 臂红；
//! - 线性 → 指数 / 引入 jitter：模型对拍臂与端点表红（偏离定义式必不等）；
//! - 插入时钟/分配/回调：`src/backoff.rs` 的 log-embed 纯度测试与默认依赖
//!   隔离门红（`--features log-embed` 下 Counting Subscriber 计数非 0）。

use std::time::Duration;
use std_ext::backoff::backoff_delay;

/// 固定种子 LCG：确定性、无依赖、可回放。
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    /// 全域 Duration（含 ZERO、纳秒档、秒/纳秒跨界档）。秒数压在 8s 内防
    /// 与大 attempt 相乘时恒饱和——饱和臂由端点测试显式钉，不靠随机撞。
    fn next_duration(&mut self) -> Duration {
        let secs = self.next_u64() % 9;
        let nanos = (self.next_u64() % 1_000_000_000) as u32;
        Duration::new(secs, nanos)
    }
}

/// 模型：DAR 定义式逐字复刻。实现对错判据 = 与本函数恒等。
fn model(attempt: u32, base: Duration, max: Duration) -> Duration {
    base.saturating_mul(attempt).min(max)
}

/// ① 对拍性质：任意输入下结果 ≤ max，且恒等于定义式（无 round/jitter/指数）。
#[test]
fn backoff_matches_model_and_never_exceeds_max_on_random_inputs() {
    let mut rng = Lcg(0x29317);
    for _ in 0..2_000 {
        let attempt = match rng.next_u64() % 4 {
            0 => 0,
            1 => 1,
            2 => (rng.next_u64() % u32::MAX as u64) as u32,
            _ => u32::MAX,
        };
        let base = rng.next_duration();
        let max = rng.next_duration();
        let got = backoff_delay(attempt, base, max);
        assert!(
            got <= max,
            "结果超上限：attempt={attempt} base={base:?} max={max:?} got={got:?}"
        );
        assert_eq!(
            got,
            model(attempt, base, max),
            "偏离定义式：attempt={attempt} base={base:?} max={max:?} got={got:?}"
        );
    }
}

/// ② attempt=0 ⇒ ZERO：对任意 base/max 端点（含 ZERO/MAX）恒成立。
#[test]
fn backoff_attempt_zero_returns_zero_for_all_duration_endpoints() {
    let endpoints = [
        Duration::ZERO,
        Duration::from_nanos(1),
        Duration::from_secs(7),
        Duration::MAX,
    ];
    for base in endpoints {
        for max in endpoints {
            assert_eq!(
                backoff_delay(0, base, max),
                Duration::ZERO,
                "attempt=0 必须 ZERO：base={base:?} max={max:?}"
            );
        }
    }
}

/// ③ max=0 是合法入参且恒返回 ZERO（G17 允许；RetryPolicy 拒绝零 max_delay
/// 是 G28 政策，不得反向污染本函数——DAR G17-D2 裁决）。
#[test]
fn backoff_zero_max_is_legal_and_always_zero() {
    for base in [
        Duration::ZERO,
        Duration::from_nanos(1),
        Duration::from_secs(3),
        Duration::MAX,
    ] {
        for attempt in [0u32, 1, 2, 16, u32::MAX] {
            assert_eq!(
                backoff_delay(attempt, base, Duration::ZERO),
                Duration::ZERO,
                "max=0 恒 ZERO：base={base:?} attempt={attempt}"
            );
        }
    }
}

/// ④ base=0 ⇒ ZERO：MAX attempt 端点也不 panic 不 wrap。
#[test]
fn backoff_zero_base_is_always_zero_including_max_attempt() {
    for max in [Duration::ZERO, Duration::MAX] {
        for attempt in [0u32, 1, u32::MAX] {
            assert_eq!(backoff_delay(attempt, Duration::ZERO, max), Duration::ZERO);
        }
    }
}

/// ⑤ base>max：attempt>0 恒返回 max（截平是定义行为，非错误）。
#[test]
fn backoff_base_above_max_clamps_to_max_for_every_attempt() {
    let max = Duration::from_millis(250);
    for attempt in 1..=64u32 {
        assert_eq!(
            backoff_delay(attempt, Duration::from_millis(300), max),
            max,
            "attempt={attempt}"
        );
    }
    // 极端档：base=MAX / max=1ns 同性质。
    assert_eq!(
        backoff_delay(1, Duration::MAX, Duration::from_nanos(1)),
        Duration::from_nanos(1)
    );
}

/// ⑥ 恰好命中 cap：base×attempt == max ⇒ max（截平起点边界）。
#[test]
fn backoff_exact_cap_hit_returns_max() {
    let base = Duration::from_millis(250);
    let max = Duration::from_secs(1);
    assert_eq!(base * 4, max); // 夹具自检：250ms×4 恰为 1s
    assert_eq!(backoff_delay(4, base, max), max);
    assert_eq!(backoff_delay(3, base, max), Duration::from_millis(750)); // 未及
}

/// ⑦ 秒/纳秒跨界与 u32::MAX attempt：与模型恒等，不 panic 不 wrap。
#[test]
fn backoff_second_nanosecond_crossover_and_max_attempt_match_model() {
    // 跨界档：2s+999_999_999ns ×2 进位到 5s+999_999_998ns，未截平。
    let base = Duration::new(2, 999_999_999);
    assert_eq!(
        backoff_delay(2, base, Duration::from_secs(10)),
        Duration::new(5, 999_999_998)
    );
    // 1ns × u32::MAX ≈ 4.29s：既不饱和也不截平的中间档。
    assert_eq!(
        backoff_delay(u32::MAX, Duration::from_nanos(1), Duration::from_secs(3600)),
        Duration::from_nanos(u32::MAX as u64)
    );
    // 秒字段溢出档：saturating_mul 饱和到 Duration::MAX 后仍被 min 闸住。
    assert_eq!(
        backoff_delay(u32::MAX, Duration::from_secs(1 << 33), Duration::MAX),
        Duration::MAX
    );
    assert_eq!(
        backoff_delay(
            u32::MAX,
            Duration::from_secs(1 << 33),
            Duration::from_secs(1)
        ),
        Duration::from_secs(1)
    );
}

/// ⑧ Duration::MAX cap：未截平结果透传（含饱和透传）。
#[test]
fn backoff_duration_max_cap_passes_unclamped_results_through() {
    assert_eq!(
        backoff_delay(3, Duration::from_secs(9), Duration::MAX),
        Duration::from_secs(27)
    );
    assert_eq!(
        backoff_delay(1, Duration::MAX, Duration::MAX),
        Duration::MAX
    );
}
