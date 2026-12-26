//! 统计小工具：XorShift64 RNG、最近秩百分位、未服务连续串、中位数。
//! 逐行照抄 verify/2026-12-26-phase3-factorial/harness/src/metrics.rs。

pub struct XorShift64 {
    state: u64,
}

impl XorShift64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed.max(1) }
    }

    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub fn gen_index(&mut self, upper: usize) -> usize {
        (self.next_u64() % upper as u64) as usize
    }
}

/// 最近秩百分位（已排序非降序列）：idx = ceil(p/100*n)-1（截断夹取）。
pub fn percentile_sorted(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let n = sorted.len();
    let idx = ((p / 100.0) * n as f64).ceil() as usize;
    sorted[idx.saturating_sub(1).min(n - 1)]
}

/// 完成序列中不含 `class_id` 服务的最长连续段（公平性护栏）。
pub fn max_unserved_streak(seq: &[usize], class_id: usize) -> usize {
    let mut best = 0usize;
    let mut cur = 0usize;
    for &c in seq {
        if c == class_id {
            cur = 0;
        } else {
            cur += 1;
            best = best.max(cur);
        }
    }
    best
}

/// 中位数（f64，内部排序副本）。
pub fn median_f64(values: &[f64]) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    if v.is_empty() {
        return 0.0;
    }
    if v.len() % 2 == 1 {
        v[v.len() / 2]
    } else {
        (v[v.len() / 2 - 1] + v[v.len() / 2]) / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_is_deterministic() {
        let mut r1 = XorShift64::new(20261226);
        let mut r2 = XorShift64::new(20261226);
        for _ in 0..1000 {
            assert_eq!(r1.next_u64(), r2.next_u64());
        }
    }

    #[test]
    fn percentile_edges() {
        assert_eq!(percentile_sorted(&[], 50.0), 0);
        assert_eq!(percentile_sorted(&[7], 95.0), 7);
        assert_eq!(percentile_sorted(&[1, 2, 3, 4], 50.0), 2);
        assert_eq!(percentile_sorted(&[1, 2, 3, 4], 100.0), 4);
        assert_eq!(percentile_sorted(&[1, 2, 3, 4], 0.0), 1);
    }

    #[test]
    fn streak_runs() {
        assert_eq!(max_unserved_streak(&[0, 1, 1, 0, 1, 1, 1], 0), 3);
        assert_eq!(max_unserved_streak(&[1, 1, 1], 0), 3);
        assert_eq!(max_unserved_streak(&[], 0), 0);
    }
}
