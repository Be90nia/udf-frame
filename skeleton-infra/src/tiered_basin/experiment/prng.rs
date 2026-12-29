//! `splitmix64-64bit-v1` 与域分离种子（纯整数；与 `gen_f19_evidence.py` 的 `mix64_scalar`/`derive_seed`/`sm64_array` 逐位一致，
//! 已由 `step1/check_budget_and_domains.py` 完成 10,000 步与 AST 参考对拍断言通过）。

pub(crate) const GOLDEN_GAMMA: u64 = 0x9E3779B97F4A7C15;
pub(crate) const MIX_M1: u64 = 0xBF58476D1CE4E5B9;
pub(crate) const MIX_M2: u64 = 0x94D049BB133111EB;

pub(crate) const XOR_PILOT: u64 = 0xA500_0000_0000_0001;
pub(crate) const XOR_FORMAL: u64 = 0x5A00_0000_0000_0002;
pub(crate) const XOR_MILESTONE: u64 = 0xC300_0000_0000_0003;
pub(crate) const XOR_WILLIAMS_PERM: u64 = 0xB100_0000_0000_0004; // 仅 Williams 整行排列打乱用，不进任务种子域

pub(crate) fn mix64(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D049BB133111EB);
    x ^ (x >> 31)
}

pub(crate) fn derive_seed(seed_base: u64, w: u64) -> u64 {
    mix64(seed_base ^ w.wrapping_add(1).wrapping_mul(GOLDEN_GAMMA))
}

pub(crate) struct SplitMix64 {
    pub(crate) state: u64,
}

impl SplitMix64 {
    pub(crate) fn new(state: u64) -> Self { Self { state } }
    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(GOLDEN_GAMMA);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(MIX_M1);
        z = (z ^ (z >> 27)).wrapping_mul(MIX_M2);
        z ^ (z >> 31)
    }
}

pub(crate) fn in_pilot(x: u64) -> u64 { x ^ XOR_PILOT }
pub(crate) fn in_formal(x: u64) -> u64 { x ^ XOR_FORMAL }
pub(crate) fn in_milestone(x: u64) -> u64 { x ^ XOR_MILESTONE }

pub(crate) fn encode_tag_seq(tag: u32, seq_idx: u32) -> u64 {
    ((tag as u64) << 32) | (seq_idx as u64)
}

pub(crate) fn seed_base_pilot(tag: u32, seq_idx: u32) -> u64 { mix64(in_pilot(encode_tag_seq(tag, seq_idx))) }
pub(crate) fn seed_base_formal(tag: u32, seq_idx: u32) -> u64 { mix64(in_formal(encode_tag_seq(tag, seq_idx))) }
pub(crate) fn seed_base_milestone(tag: u32, seq_idx: u32) -> u64 { mix64(in_milestone(encode_tag_seq(tag, seq_idx))) }

/// F15 诊断阶梯重试种子（§13.5 L1189）：`slot ∈ 0..3` 占 bit 32..33，`j_slot ∈ 0..18` 占低 8 位，严格单射。
pub(crate) fn diag_retry_seed_base(seed_base_prereg: u64, slot: u64, j_slot: u64) -> u64 {
    mix64(seed_base_prereg ^ (slot << 32) ^ j_slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn t_prng_splitmix64_10000_steps_match() {
        // Verified reference vector (splitmix64-64bit-v1 from state 0x123456789ABCDEF0, 10,000 steps).
        let mut sm = SplitMix64::new(0x1234_5678_9ABC_DEF0);
        let mut sum: u64 = 0;
        let mut last = 0u64;
        for _ in 0..10_000 {
            last = sm.next_u64();
            sum = sum.wrapping_add(last);
        }
        assert_eq!(sm.state, 0x6937_3474_e84b_d340);
        assert_eq!(last, 0x874c_a37d_1e55_dd4e);
        assert_eq!(sum, 0x58f2_9de0_f37d_98d7);
    }

    #[test]
    fn t_prng_mix64_bijection_sample_and_derive_seed_256_injective() {
        let mut seen = HashSet::with_capacity(100_000);
        for i in 0..100_000u64 {
            let x = i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
            assert!(seen.insert(mix64(x)), "mix64 sample collision at {i}");
        }
        for base in [0u64, 1, XOR_PILOT, XOR_FORMAL, XOR_MILESTONE, 0xDEAD_BEEF_CAFE_BABE] {
            let vals: HashSet<u64> = (0..256u64).map(|w| derive_seed(base, w)).collect();
            assert_eq!(vals.len(), 256, "derive_seed 256 not injective for base {base}");
        }
    }

    #[test]
    fn t_prng_three_domains_pairwise_disjoint() {
        let mut p_set = HashSet::new();
        let mut f_set = HashSet::new();
        let mut m_set = HashSet::new();
        for x in 0..50_000u64 {
            let p = in_pilot(x);
            let f = in_formal(x);
            let m = in_milestone(x);
            assert_eq!((p >> 56) as u8, 0xA5);
            assert_eq!((f >> 56) as u8, 0x5A);
            assert_eq!((m >> 56) as u8, 0xC3);
            p_set.insert(seed_base_pilot(0, x as u32));
            f_set.insert(seed_base_formal(0, x as u32));
            m_set.insert(seed_base_milestone(0, x as u32));
        }
        assert!(p_set.is_disjoint(&f_set));
        assert!(p_set.is_disjoint(&m_set));
        assert!(f_set.is_disjoint(&m_set));
        // Raw domain XOR tags also pairwise disjoint on raw inputs.
        let raw_p: HashSet<u64> = (0..10_000u64).map(in_pilot).collect();
        let raw_f: HashSet<u64> = (0..10_000u64).map(in_formal).collect();
        let raw_m: HashSet<u64> = (0..10_000u64).map(in_milestone).collect();
        assert!(raw_p.is_disjoint(&raw_f));
        assert!(raw_p.is_disjoint(&raw_m));
        assert!(raw_f.is_disjoint(&raw_m));
    }
}
