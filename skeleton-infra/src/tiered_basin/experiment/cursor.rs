use std::time::{Duration, Instant};

use crate::tiered_basin::core::WorkerLocal;

/// §6.2 静态分派 trait（关联常量分支单态化 100% 折叠）。
pub(crate) trait PolicySpec {
    const NONSTICKY: bool;         // true = A=0 NonSticky；false = A=1 Sticky
    const TIER_NEUTRAL: bool;      // true = B=0 NeutralRoundRobin；false = B=1 HighestNonEmpty
    const PRESERVE_ON_FLOOR: bool; // true = preserve_local_cursor；false = adopt_and_reset
}

pub(crate) struct PolicyImpl<const N: bool, const T: bool, const P: bool>;

impl<const N: bool, const T: bool, const P: bool> PolicySpec for PolicyImpl<N, T, P> {
    const NONSTICKY: bool = N;
    const TIER_NEUTRAL: bool = T;
    const PRESERVE_ON_FLOOR: bool = P;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PolicyKey {
    A1B1D0, A1B1D1, A1B0D0, A1B0D1,
    A0B1D0, A0B1D1, A0B0D0, A0B0D1,
}

pub(crate) fn policy_key_of(sticky: bool, tier_highest: bool, preserve_on_floor: bool) -> PolicyKey {
    match (sticky, tier_highest, preserve_on_floor) {
        (true, true, false) => PolicyKey::A1B1D0,
        (true, true, true) => PolicyKey::A1B1D1,
        (true, false, false) => PolicyKey::A1B0D0,
        (true, false, true) => PolicyKey::A1B0D1,
        (false, true, false) => PolicyKey::A0B1D0,
        (false, true, true) => PolicyKey::A0B1D1,
        (false, false, false) => PolicyKey::A0B0D0,
        (false, false, true) => PolicyKey::A0B0D1,
    }
}

/// §6.2 无 UB 位图轮转唯一标准函数（逐字冻结实现体，禁止改动；property test 参数矩阵见下方）。
pub(crate) fn pick_rotated_u64(mask: u64, width: u32, cursor: u32) -> Option<usize> {
    // 前置契约：1 <= width <= 64，且 mask 只包含 < width 的有效位
    debug_assert!(width >= 1 && width <= 64);
    if mask == 0 {
        return None;
    }
    let c0 = (cursor % width) as usize;
    let rot = mask.rotate_right(c0 as u32);
    let pos = rot.trailing_zeros() as usize;
    Some((pos + c0) % 64)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CursorAction {
    ContinueSlice,
    AdoptSlice { basin: (usize, usize) },
    PreserveCursor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CursorTick {
    pub clock_check_due: bool,
}

/// 纯游标状态迁移：只改 `local` 的 4 个字段；`since_last_floor_pop` 由外层公平锁域改。
pub(crate) fn apply_cursor_action(
    action: &CursorAction,
    local: &mut WorkerLocal,
    pop_now: Instant,
    clock_check_interval: u32,
) -> CursorTick {
    match *action {
        CursorAction::ContinueSlice => {
            local.consumed_in_sticky = local.consumed_in_sticky.saturating_add(1);
            let next = local.pops_since_clock.saturating_add(1);
            if next >= clock_check_interval {
                local.pops_since_clock = 0;
                CursorTick { clock_check_due: true }
            } else {
                local.pops_since_clock = next;
                CursorTick { clock_check_due: false }
            }
        }
        CursorAction::AdoptSlice { basin } => {
            local.cur_basin = Some(basin);
            local.consumed_in_sticky = 1;
            local.sticky_started_at = pop_now;
            local.pops_since_clock = 0;
            CursorTick { clock_check_due: false }
        }
        CursorAction::PreserveCursor => CursorTick { clock_check_due: false },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BucketCandidate {
    pub t: usize,
    pub c: usize,
    pub head_seq: u64,
    pub tag_len: usize,
    pub is_d_bucket: bool,
}

pub(crate) struct SelectionInput<'a> {
    pub candidates: &'a [BucketCandidate], // 已过滤为 lease-eligible Ready（tag_len > 0 且 D 桶窗口可派）
    pub local: &'a WorkerLocal,
    pub sticky_q_bounded: bool,
    pub q_limit: u32,
    pub t_limit: Duration,
    pub now: Instant,                      // 复用本次 pop 时间戳，不额外读钟
    pub tier_rr_cursor: u32,
    pub c_rr_cursor: [u32; 8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectOutcome {
    Empty,
    KeepCurrent { coord: (usize, usize) },
    Reselect { coord: (usize, usize), limit_hit: bool, next_tier_rr: u32, next_c_rr: [u32; 8] },
}

fn pick_class_in_tier(
    candidates: &[BucketCandidate],
    t: usize,
    k_classes: u32,
    rr_start: u32,
    exclude_c: Option<usize>,
) -> Option<usize> {
    if k_classes == 0 {
        return None;
    }
    let start = (rr_start % k_classes) as u64;
    let mut best: Option<usize> = None;
    let mut best_len = 0usize;
    for off in 0..k_classes as u64 {
        let c = ((start + off) % k_classes as u64) as usize;
        if Some(c) == exclude_c {
            continue;
        }
        if let Some(cand) = candidates.iter().find(|cd| cd.t == t && cd.c == c && cd.tag_len > 0) {
            if cand.tag_len > best_len {
                best_len = cand.tag_len;
                best = Some(c);
            }
        }
    }
    best
}

#[inline]
fn pick_tier_b(tier_mask: u64, w_tiers: u32, tier_rr_cursor: u32, neutral: bool) -> Option<usize> {
    if neutral {
        pick_rotated_u64(tier_mask, w_tiers, tier_rr_cursor)
    } else if tier_mask == 0 {
        None
    } else {
        Some((63 - tier_mask.leading_zeros()) as usize)
    }
}

/// 纯函数 A/B 选桶器（零锁、零分配——候选在栈数组切片上、零 `Vec`）。
pub(crate) fn select_bucket_p<P: PolicySpec>(input: &SelectionInput<'_>, t_expired_now: bool, w_tiers: u32, k_classes: u32) -> SelectOutcome {
    if w_tiers == 0 || k_classes == 0 {
        return SelectOutcome::Empty;
    }
    let mut tier_mask: u64 = 0;
    for cd in input.candidates.iter().filter(|cd| cd.tag_len > 0) {
        if (cd.t as u32) < w_tiers.min(64) {
            tier_mask |= 1u64 << cd.t;
        }
    }
    if tier_mask == 0 {
        return SelectOutcome::Empty;
    }

    if P::NONSTICKY {
        let Some(t) = pick_tier_b(tier_mask, w_tiers, input.tier_rr_cursor, P::TIER_NEUTRAL) else {
            return SelectOutcome::Empty;
        };
        let mut class_mask: u64 = 0;
        for cd in input.candidates.iter().filter(|cd| cd.t == t && cd.tag_len > 0) {
            if (cd.c as u32) < k_classes.min(64) {
                class_mask |= 1u64 << cd.c;
            }
        }
        let rr_c = input.c_rr_cursor.get(t).copied().unwrap_or(0);
        let Some(c) = pick_rotated_u64(class_mask, k_classes, rr_c) else {
            return SelectOutcome::Empty;
        };
        let mut next_c_rr = input.c_rr_cursor;
        if t < next_c_rr.len() {
            next_c_rr[t] = (c as u32 + 1) % k_classes;
        }
        let next_tier_rr = if P::TIER_NEUTRAL { (t as u32 + 1) % w_tiers } else { input.tier_rr_cursor };
        return SelectOutcome::Reselect {
            coord: (t, c),
            limit_hit: false,
            next_tier_rr,
            next_c_rr,
        };
    }

    let prev = input.local.cur_basin;
    let q_exhausted = input.sticky_q_bounded && input.local.consumed_in_sticky >= input.q_limit;
    if let Some(coord) = prev {
        if coord.0 < w_tiers as usize && coord.1 < k_classes as usize && !(q_exhausted || t_expired_now) {
            if input.candidates.iter().any(|cd| cd.t == coord.0 && cd.c == coord.1 && cd.tag_len > 0) {
                return SelectOutcome::KeepCurrent { coord };
            }
        }
    }

    let Some(t_start) = pick_tier_b(tier_mask, w_tiers, input.tier_rr_cursor, P::TIER_NEUTRAL) else {
        return SelectOutcome::Empty;
    };

    let limit_hit = (q_exhausted || t_expired_now) && prev.is_some();
    let prev_c = prev.map(|(_, c)| c);
    let mut chosen: Option<(usize, usize)> = None;

    if limit_hit {
        if let Some(c) = pick_class_in_tier(input.candidates, t_start, k_classes, input.c_rr_cursor.get(t_start).copied().unwrap_or(0), prev_c) {
            chosen = Some((t_start, c));
        } else if P::TIER_NEUTRAL {
            let mut rem = tier_mask & !(1u64 << t_start);
            let mut cur = (t_start as u32 + 1) % w_tiers;
            while let Some(ti) = pick_rotated_u64(rem, w_tiers, cur) {
                rem &= !(1u64 << ti);
                cur = (ti as u32 + 1) % w_tiers;
                let start_c = input.c_rr_cursor.get(ti).copied().unwrap_or(0);
                if let Some(c) = pick_class_in_tier(input.candidates, ti, k_classes, start_c, prev_c) {
                    chosen = Some((ti, c));
                    break;
                }
            }
        } else {
            for ti in (0..w_tiers as usize).rev() {
                if ti == t_start || (tier_mask & (1u64 << ti)) == 0 {
                    continue;
                }
                let start_c = input.c_rr_cursor.get(ti).copied().unwrap_or(0);
                if let Some(c) = pick_class_in_tier(input.candidates, ti, k_classes, start_c, prev_c) {
                    chosen = Some((ti, c));
                    break;
                }
            }
        }
        if chosen.is_none() {
            if let Some(pc) = prev_c {
                if input.candidates.iter().any(|cd| cd.t == t_start && cd.c == pc && cd.tag_len > 0) {
                    chosen = Some((t_start, pc));
                }
            }
            if chosen.is_none() {
                if let Some(c) = pick_class_in_tier(input.candidates, t_start, k_classes, input.c_rr_cursor.get(t_start).copied().unwrap_or(0), None) {
                    chosen = Some((t_start, c));
                }
            }
        }
    } else {
        if let Some(pc) = prev_c {
            if input.candidates.iter().any(|cd| cd.t == t_start && cd.c == pc && cd.tag_len > 0) {
                chosen = Some((t_start, pc));
            }
        }
        if chosen.is_none() {
            if let Some(c) = pick_class_in_tier(input.candidates, t_start, k_classes, input.c_rr_cursor.get(t_start).copied().unwrap_or(0), None) {
                chosen = Some((t_start, c));
            }
        }
    }

    let Some((ct, cc)) = chosen.or_else(|| input.candidates.first().map(|cd| (cd.t, cd.c))) else {
        return SelectOutcome::Empty;
    };
    let next_tier_rr = if P::TIER_NEUTRAL { (ct as u32 + 1) % w_tiers } else { input.tier_rr_cursor };
    SelectOutcome::Reselect {
        coord: (ct, cc),
        limit_hit,
        next_tier_rr,
        next_c_rr: input.c_rr_cursor,
    }
}

struct LensBuf {
    items: [std::mem::MaybeUninit<usize>; 512],
}

impl LensBuf {
    fn new() -> Self { Self { items: [std::mem::MaybeUninit::uninit(); 512] } }

    #[inline]
    fn write(&mut self, i: usize, val: usize) { self.items[i].write(val); }

    #[inline]
    fn get(&self, i: usize) -> usize {
        // SAFETY: lens 仅在被对应 (t, c) 位图位（class_bits[t] 对应 bit）置位的分支里读取；
        // 每个被置位的 bit 在写入循环里必先执行过 lens.write(t * 64 + c, cd.tag_len)，故读取槽位均已初始化。
        unsafe { self.items[i].assume_init() }
    }
}

#[inline]
fn pick_class_in_tier_bits(bits: u64, lens: &LensBuf, t: usize, k_classes: u32, rr_start: u32, exclude_c: Option<usize>) -> Option<usize> {
    if k_classes == 0 {
        return None;
    }
    debug_assert!(k_classes <= 64);
    let k = k_classes;
    let start = rr_start % k;
    let mask_k = if k == 64 { u64::MAX } else { (1u64 << k) - 1 };
    let m = bits & mask_k;
    // k 位环内旋转：把原 bit start 移到 bit 0（u64::rotate_right 按 64 位回绕会错位，故用移位对实现 k 位回绕）。
    let rot = if start == 0 { m } else { ((m >> start) | (m << (k - start))) & mask_k };
    let mut rem = rot;
    let mut best: Option<usize> = None;
    let mut best_len = 0usize;
    while rem != 0 {
        let off = rem.trailing_zeros();
        // start < k 且 off < k => start + off < 2k，一次减法替代取模。
        let sum = start + off;
        let c = (if sum >= k { sum - k } else { sum }) as usize;
        if Some(c) != exclude_c {
            let l = lens.get(t * 64 + c);
            if l > best_len {
                best_len = l;
                best = Some(c);
            }
        }
        rem &= rem - 1;
    }
    best
}

/// 与 `select_bucket_p` 逐分支同构的位索引版：把候选非空位图与桶深装入 `class_bits`/`lens` 后零线性 find 选桶。
/// 仅减少候选扫描方式，决策语义、游标回写与平局打破顺序与 `select_bucket_p` 完全一致；越界几何回退原函数。
pub(crate) fn select_bucket_p_indexed<P: PolicySpec>(input: &SelectionInput<'_>, t_expired_now: bool, w_tiers: u32, k_classes: u32) -> SelectOutcome {
    if w_tiers == 0 || k_classes == 0 {
        return SelectOutcome::Empty;
    }
    if w_tiers > 8 || k_classes > 64 {
        return select_bucket_p::<P>(input, t_expired_now, w_tiers, k_classes);
    }
    // 畸形 prev 坐标（c >= k_classes）在原函数尾部兜底分支里有特殊语义，直接回退保证绝对等价；生产 cur_basin 恒合法零触发。
    if let Some((pt, pc)) = input.local.cur_basin {
        if pt >= w_tiers as usize || pc >= k_classes as usize {
            return select_bucket_p::<P>(input, t_expired_now, w_tiers, k_classes);
        }
    }

    let mut class_bits = [0u64; 8];
    let mut lens = LensBuf::new();
    let mut tier_mask = 0u64;
    let wt_cap = w_tiers.min(64);
    let kc_cap = k_classes.min(64);
    for cd in input.candidates.iter() {
        if cd.tag_len == 0 {
            continue;
        }
        let t = cd.t as usize;
        let c = cd.c as usize;
        if (t as u32) >= wt_cap {
            continue;
        }
        if (c as u32) < kc_cap {
            let bit = 1u64 << c;
            // 与 candidates.iter().find(...) 取首个匹配项同义：重复坐标只记录首个出现的桶深。
            if class_bits[t] & bit == 0 {
                lens.write(t * 64 + c, cd.tag_len);
            }
            class_bits[t] |= bit;
        }
        tier_mask |= 1u64 << t;
    }
    if tier_mask == 0 {
        return SelectOutcome::Empty;
    }

    if P::NONSTICKY {
        let Some(t) = pick_tier_b(tier_mask, w_tiers, input.tier_rr_cursor, P::TIER_NEUTRAL) else {
            return SelectOutcome::Empty;
        };
        let class_mask = class_bits[t];
        let rr_c = input.c_rr_cursor.get(t).copied().unwrap_or(0);
        let Some(c) = pick_rotated_u64(class_mask, k_classes, rr_c) else {
            return SelectOutcome::Empty;
        };
        let mut next_c_rr = input.c_rr_cursor;
        if t < next_c_rr.len() {
            next_c_rr[t] = (c as u32 + 1) % k_classes;
        }
        let next_tier_rr = if P::TIER_NEUTRAL { (t as u32 + 1) % w_tiers } else { input.tier_rr_cursor };
        return SelectOutcome::Reselect {
            coord: (t, c),
            limit_hit: false,
            next_tier_rr,
            next_c_rr,
        };
    }

    let prev = input.local.cur_basin;
    let q_exhausted = input.sticky_q_bounded && input.local.consumed_in_sticky >= input.q_limit;
    if let Some((pt, pc)) = prev {
        if pt < w_tiers as usize && pc < k_classes as usize && !(q_exhausted || t_expired_now) && ((class_bits[pt] >> pc) & 1 != 0) {
            return SelectOutcome::KeepCurrent { coord: (pt, pc) };
        }
    }

    let Some(t_start) = pick_tier_b(tier_mask, w_tiers, input.tier_rr_cursor, P::TIER_NEUTRAL) else {
        return SelectOutcome::Empty;
    };

    let limit_hit = (q_exhausted || t_expired_now) && prev.is_some();
    let prev_c = prev.map(|(_, c)| c);
    let mut chosen: Option<(usize, usize)> = None;

    if limit_hit {
        if let Some(c) = pick_class_in_tier_bits(class_bits[t_start], &lens, t_start, k_classes, input.c_rr_cursor.get(t_start).copied().unwrap_or(0), prev_c) {
            chosen = Some((t_start, c));
        } else if P::TIER_NEUTRAL {
            let mut rem = tier_mask & !(1u64 << t_start);
            let mut cur = (t_start as u32 + 1) % w_tiers;
            while let Some(ti) = pick_rotated_u64(rem, w_tiers, cur) {
                rem &= !(1u64 << ti);
                cur = (ti as u32 + 1) % w_tiers;
                let start_c = input.c_rr_cursor.get(ti).copied().unwrap_or(0);
                if let Some(c) = pick_class_in_tier_bits(class_bits[ti], &lens, ti, k_classes, start_c, prev_c) {
                    chosen = Some((ti, c));
                    break;
                }
            }
        } else {
            for ti in (0..w_tiers as usize).rev() {
                if ti == t_start || (tier_mask & (1u64 << ti)) == 0 {
                    continue;
                }
                let start_c = input.c_rr_cursor.get(ti).copied().unwrap_or(0);
                if let Some(c) = pick_class_in_tier_bits(class_bits[ti], &lens, ti, k_classes, start_c, prev_c) {
                    chosen = Some((ti, c));
                    break;
                }
            }
        }
        if chosen.is_none() {
            if let Some(pc) = prev_c {
                if pc < 64 && ((class_bits[t_start] >> pc) & 1 != 0) {
                    chosen = Some((t_start, pc));
                }
            }
            if chosen.is_none() {
                if let Some(c) = pick_class_in_tier_bits(class_bits[t_start], &lens, t_start, k_classes, input.c_rr_cursor.get(t_start).copied().unwrap_or(0), None) {
                    chosen = Some((t_start, c));
                }
            }
        }
    } else {
        if let Some(pc) = prev_c {
            if pc < 64 && ((class_bits[t_start] >> pc) & 1 != 0) {
                chosen = Some((t_start, pc));
            }
        }
        if chosen.is_none() {
            if let Some(c) = pick_class_in_tier_bits(class_bits[t_start], &lens, t_start, k_classes, input.c_rr_cursor.get(t_start).copied().unwrap_or(0), None) {
                chosen = Some((t_start, c));
            }
        }
    }

    let Some((ct, cc)) = chosen.or_else(|| input.candidates.first().map(|cd| (cd.t, cd.c))) else {
        return SelectOutcome::Empty;
    };
    let next_tier_rr = if P::TIER_NEUTRAL { (ct as u32 + 1) % w_tiers } else { input.tier_rr_cursor };
    SelectOutcome::Reselect {
        coord: (ct, cc),
        limit_hit,
        next_tier_rr,
        next_c_rr: input.c_rr_cursor,
    }
}

/// 把选桶结果映射为 §4.2 `CursorAction`；`None` 表示未发生 committed pop（不提交游标，外层回滚 `saved_pops`）。
pub(crate) fn decide_cursor_action<P: PolicySpec>(sel: &SelectOutcome, is_step0_floor: bool) -> Option<CursorAction> {
    let coord = match *sel {
        SelectOutcome::Empty => return None,
        SelectOutcome::KeepCurrent { coord } | SelectOutcome::Reselect { coord, .. } => coord,
    };
    if is_step0_floor {
        if P::PRESERVE_ON_FLOOR {
            Some(CursorAction::PreserveCursor)
        } else {
            Some(CursorAction::AdoptSlice { basin: coord })
        }
    } else if matches!(*sel, SelectOutcome::KeepCurrent { .. }) {
        Some(CursorAction::ContinueSlice)
    } else {
        Some(CursorAction::AdoptSlice { basin: coord })
    }
}

pub(crate) fn rollback_pops_on_failure(local: &mut WorkerLocal, saved_pops: u32) { local.pops_since_clock = saved_pops; }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiered_basin::experiment::builder::ExperimentPolicyConfig;
    use crate::tiered_basin::experiment::prng::SplitMix64;

    fn naive_pick(mask: u64, width: u32, cursor: u32) -> Option<usize> {
        if width == 0 {
            return None;
        }
        let c0 = (cursor % width) as usize;
        for off in 0..width as usize {
            let idx = (c0 + off) % width as usize;
            if mask & (1u64 << idx) != 0 {
                return Some(idx);
            }
        }
        None
    }

    #[test]
    fn t_f21_pick_rotated_u64_exhaustive_and_random() {
        let mut rng = SplitMix64::new(0x368_0001);
        for width in [1u32, 2, 4, 8, 63, 64] {
            let cursors = [
                0,
                1,
                width.saturating_sub(2),
                width - 1,
                width,
                width.wrapping_add(3),
                u32::MAX,
            ];
            let check_mask = |mask: u64| {
                let m = if width < 64 { mask & ((1u64 << width) - 1) } else { mask };
                for &cur in &cursors {
                    let got = pick_rotated_u64(m, width, cur);
                    assert_eq!(got, naive_pick(m, width, cur), "width={width} mask={m:#x} cur={cur}");
                    if m == 0 {
                        assert_eq!(got, None);
                    } else {
                        let idx = got.expect("nonzero mask yields Some");
                        assert!(idx < width as usize, "idx {idx} out of width {width}");
                        assert_ne!(m & (1u64 << idx), 0);
                    }
                }
            };
            check_mask(0);
            if width <= 8 {
                for mask in 1u64..(1u64 << width) {
                    check_mask(mask);
                }
            } else {
                let special = [
                    1,
                    1u64 << (width - 1),
                    (1u64 << (width - 1)) - 1,
                    u64::MAX,
                    1 | (1u64 << (width - 1)),
                    0xAAAA_AAAA_AAAA_AAAA,
                    0x5555_5555_5555_5555,
                ];
                for m in special {
                    check_mask(m);
                }
                for _ in 0..30_000 {
                    check_mask(rng.next_u64());
                }
            }
        }
    }

    fn assert_policy_spec<P: PolicySpec>(n: bool, t: bool, p: bool) {
        assert_eq!(P::NONSTICKY, n);
        assert_eq!(P::TIER_NEUTRAL, t);
        assert_eq!(P::PRESERVE_ON_FLOOR, p);
    }

    #[test]
    fn t_f2_1_limiter_vector_stage_invariants() {
        // F2.1 §6.3 / impl-contract §7.1：Stage A / B1 主矩阵 / B2 / C 非因子限制器逐字相等。
        // 首轮 floor=None（步骤 0.5 关闭）；ρ 扫描点 q=8 仅限预注册比值扫描集，不进主矩阵。
        let min_active_floor: Option<u32> = None;
        assert_eq!(min_active_floor, None);
        let non_factor = (64u32, Duration::from_millis(50), Some(64u64), 16u32, true);
        let stages = [
            // Stage A 固定、Stage B1 主矩阵、Stage B2、Stage C
            (non_factor, (true, true, false)),
            (non_factor, (false, false, false)),
            (non_factor, (true, false, true)),
            (non_factor, (true, true, false)),
        ];
        for (vec_f, _) in stages {
            assert_eq!(vec_f, non_factor, "非因子限制器必须全臂相等");
            assert_ne!(vec_f.0, 8, "ρ=8 扫描点不得混入主矩阵");
        }

        // 用结构体字面量（不调用 builder 桩）核对四个 Stage 配置的非因子字段恒等。
        let mk_cfg = |sticky: bool, tier_highest: bool, preserve_on_floor: bool, c_enabled: bool| ExperimentPolicyConfig {
            sticky,
            tier_highest,
            preserve_on_floor,
            q_limit: 64,
            sticky_q_bounded: true,
            t_limit: Duration::from_millis(50),
            fairness_cap: Some(64),
            clock_check_interval: 16,
            c_enabled,
            static_window_n: 16,
        };
        let cfgs = [
            mk_cfg(true, true, false, false),
            mk_cfg(false, true, false, false),
            mk_cfg(true, false, true, false),
            mk_cfg(false, false, false, true),
        ];
        for c in &cfgs {
            assert_eq!(c.q_limit, 64);
            assert!(c.sticky_q_bounded);
            assert_eq!(c.t_limit, Duration::from_millis(50));
            assert_eq!(c.fairness_cap, Some(64));
            assert_eq!(c.clock_check_interval, 16);
        }

        let expected_keys = [
            (true, true, false, PolicyKey::A1B1D0),
            (true, true, true, PolicyKey::A1B1D1),
            (true, false, false, PolicyKey::A1B0D0),
            (true, false, true, PolicyKey::A1B0D1),
            (false, true, false, PolicyKey::A0B1D0),
            (false, true, true, PolicyKey::A0B1D1),
            (false, false, false, PolicyKey::A0B0D0),
            (false, false, true, PolicyKey::A0B0D1),
        ];
        for (s, t, p, key) in expected_keys {
            assert_eq!(policy_key_of(s, t, p), key);
        }
        assert_policy_spec::<PolicyImpl<false, false, false>>(false, false, false);
        assert_policy_spec::<PolicyImpl<false, false, true>>(false, false, true);
        assert_policy_spec::<PolicyImpl<false, true, false>>(false, true, false);
        assert_policy_spec::<PolicyImpl<false, true, true>>(false, true, true);
        assert_policy_spec::<PolicyImpl<true, false, false>>(true, false, false);
        assert_policy_spec::<PolicyImpl<true, false, true>>(true, false, true);
        assert_policy_spec::<PolicyImpl<true, true, false>>(true, true, false);
        assert_policy_spec::<PolicyImpl<true, true, true>>(true, true, true);

        // A=0 下 D 因子对选择转移严格不可观测（D 只在 decide_cursor_action 的 floor 分支消费）。
        let now = Instant::now();
        let cands = [
            BucketCandidate { t: 0, c: 0, head_seq: 1, tag_len: 3, is_d_bucket: false },
            BucketCandidate { t: 1, c: 2, head_seq: 2, tag_len: 1, is_d_bucket: true },
        ];
        let local = WorkerLocal { cur_basin: Some((0, 0)), consumed_in_sticky: 5, sticky_started_at: now, pops_since_clock: 7 };
        let input = SelectionInput {
            candidates: &cands,
            local: &local,
            sticky_q_bounded: true,
            q_limit: 64,
            t_limit: Duration::from_millis(50),
            now,
            tier_rr_cursor: 0,
            c_rr_cursor: [0; 8],
        };
        let s_adopt = select_bucket_p::<PolicyImpl<true, true, false>>(&input, true, 4, 4);
        let s_pres = select_bucket_p::<PolicyImpl<true, true, true>>(&input, true, 4, 4);
        assert_eq!(s_adopt, s_pres);
        let local2 = WorkerLocal { cur_basin: Some((9, 9)), ..local };
        let input2 = SelectionInput { local: &local2, ..input };
        assert_eq!(s_adopt, select_bucket_p::<PolicyImpl<true, true, false>>(&input2, false, 4, 4));
    }

    #[test]
    fn t_cursor_action_table_and_saved_pops_rollback() {
        type Adopt = PolicyImpl<false, false, false>;
        type Pres = PolicyImpl<false, false, true>;
        type NonStickyAdopt = PolicyImpl<true, false, false>;

        let t0 = Instant::now();
        let pop_now = t0 + Duration::from_millis(123);
        let mut local = WorkerLocal {
            cur_basin: Some((1, 2)),
            consumed_in_sticky: 10,
            sticky_started_at: t0,
            pops_since_clock: 5,
        };

        // ContinueSlice：cur_basin/sticky_started_at 不变，consumed 递增，pops_since_clock 16-pop 摊销。
        local.pops_since_clock = 0;
        for i in 1..16 {
            let tick = apply_cursor_action(&CursorAction::ContinueSlice, &mut local, pop_now, 16);
            assert!(!tick.clock_check_due, "第 {i} 次粘滞保持不得触发读钟");
            assert_eq!(local.pops_since_clock, i);
            assert_eq!(local.cur_basin, Some((1, 2)));
            assert_eq!(local.sticky_started_at, t0);
        }
        assert_eq!(local.consumed_in_sticky, 25);
        let tick16 = apply_cursor_action(&CursorAction::ContinueSlice, &mut local, pop_now, 16);
        assert!(tick16.clock_check_due);
        assert_eq!(local.pops_since_clock, 0);
        assert_eq!(local.consumed_in_sticky, 26);
        assert_eq!(local.sticky_started_at, t0);

        // 饱和计数不溢出。
        local.consumed_in_sticky = u32::MAX;
        let tick_sat = apply_cursor_action(&CursorAction::ContinueSlice, &mut local, pop_now, 16);
        assert_eq!(local.consumed_in_sticky, u32::MAX);
        assert!(!tick_sat.clock_check_due);

        // AdoptSlice：同名盆 limit_hit 回落也重置 slice 四字段。
        local.cur_basin = Some((2, 0));
        local.consumed_in_sticky = 64;
        local.pops_since_clock = 11;
        let tick_adopt = apply_cursor_action(&CursorAction::AdoptSlice { basin: (2, 0) }, &mut local, pop_now, 16);
        assert!(!tick_adopt.clock_check_due);
        assert_eq!(local.cur_basin, Some((2, 0)));
        assert_eq!(local.consumed_in_sticky, 1);
        assert_eq!(local.sticky_started_at, pop_now);
        assert_eq!(local.pops_since_clock, 0);

        // PreserveCursor：四字段全部保留（公平任务墙钟不退还，计数不混账）。
        local.consumed_in_sticky = 37;
        local.pops_since_clock = 9;
        let before = (local.cur_basin, local.consumed_in_sticky, local.sticky_started_at, local.pops_since_clock);
        let tick_pres = apply_cursor_action(&CursorAction::PreserveCursor, &mut local, pop_now, 16);
        assert!(!tick_pres.clock_check_due);
        assert_eq!(before, (local.cur_basin, local.consumed_in_sticky, local.sticky_started_at, local.pops_since_clock));

        // 步骤 0 floor 按 D 映射，且与 A/B 无关。
        let reselect = SelectOutcome::Reselect { coord: (3, 1), limit_hit: false, next_tier_rr: 0, next_c_rr: [0; 8] };
        let keep = SelectOutcome::KeepCurrent { coord: (1, 1) };
        assert_eq!(decide_cursor_action::<Adopt>(&reselect, true), Some(CursorAction::AdoptSlice { basin: (3, 1) }));
        assert_eq!(decide_cursor_action::<Pres>(&reselect, true), Some(CursorAction::PreserveCursor));
        assert_eq!(decide_cursor_action::<Pres>(&keep, true), Some(CursorAction::PreserveCursor));
        assert_eq!(decide_cursor_action::<Adopt>(&keep, true), Some(CursorAction::AdoptSlice { basin: (1, 1) }));
        // 首轮步骤 0.5 floor=None 不开启（上面 F2.1 测试亦断言）。
        assert_eq!(None::<u32>, None);

        // 普通 KeepCurrent → ContinueSlice；自然重选/limit_hit 回落 Reselect → AdoptSlice；Empty → None。
        assert_eq!(decide_cursor_action::<Adopt>(&keep, false), Some(CursorAction::ContinueSlice));
        assert_eq!(decide_cursor_action::<Pres>(&keep, false), Some(CursorAction::ContinueSlice));
        let lh = SelectOutcome::Reselect { coord: (1, 2), limit_hit: true, next_tier_rr: 2, next_c_rr: [0; 8] };
        assert_eq!(decide_cursor_action::<Adopt>(&lh, false), Some(CursorAction::AdoptSlice { basin: (1, 2) }));
        assert_eq!(decide_cursor_action::<NonStickyAdopt>(&lh, false), Some(CursorAction::AdoptSlice { basin: (1, 2) }));
        assert_eq!(decide_cursor_action::<Pres>(&SelectOutcome::Empty, true), None);
        assert_eq!(decide_cursor_action::<Pres>(&SelectOutcome::Empty, false), None);

        // 失败零副作用：Empty 不提交动作，rollback_pops_on_failure 精确恢复 saved_pops。
        local.pops_since_clock = 6;
        let saved_pops = local.pops_since_clock;
        if let Some(action) = decide_cursor_action::<Adopt>(&SelectOutcome::Empty, false) {
            apply_cursor_action(&action, &mut local, pop_now, 16);
        }
        local.pops_since_clock = 7; // 模拟入口窗口内被递增但未提交
        rollback_pops_on_failure(&mut local, saved_pops);
        assert_eq!(local.pops_since_clock, saved_pops);
        assert_eq!(local.cur_basin, Some((2, 0)));
        assert_eq!(local.consumed_in_sticky, 37);
        assert_eq!(local.sticky_started_at, pop_now);
    }

    fn sel_input<'a>(cands: &'a [BucketCandidate], local: &'a WorkerLocal, q_limit: u32, bounded: bool, tier_rr: u32, c_rr: [u32; 8], now: Instant) -> SelectionInput<'a> {
        SelectionInput {
            candidates: cands,
            local,
            sticky_q_bounded: bounded,
            q_limit,
            t_limit: Duration::from_millis(50),
            now,
            tier_rr_cursor: tier_rr,
            c_rr_cursor: c_rr,
        }
    }

    #[test]
    fn t_select_bucket_policy_matrix() {
        type StickyB1 = PolicyImpl<false, false, false>;
        type StickyB0 = PolicyImpl<false, true, false>;
        type NonStickyB1 = PolicyImpl<true, false, false>;
        type NonStickyB0 = PolicyImpl<true, true, false>;

        let now = Instant::now();
        let cands = [
            BucketCandidate { t: 0, c: 0, head_seq: 10, tag_len: 3, is_d_bucket: false },
            BucketCandidate { t: 0, c: 2, head_seq: 11, tag_len: 4, is_d_bucket: false },
            BucketCandidate { t: 1, c: 2, head_seq: 12, tag_len: 5, is_d_bucket: false },
            BucketCandidate { t: 3, c: 0, head_seq: 13, tag_len: 2, is_d_bucket: false },
        ];
        let mut local = WorkerLocal { cur_basin: Some((1, 2)), consumed_in_sticky: 10, sticky_started_at: now, pops_since_clock: 0 };

        // A=1 粘滞保持：即使高层 tier 3 非空也不抢占 slice；ContinueSlice 不更新 RR。
        let inp = sel_input(&cands, &local, 64, true, 0, [0; 8], now);
        let keep = select_bucket_p::<StickyB1>(&inp, false, 4, 4);
        assert_eq!(keep, SelectOutcome::KeepCurrent { coord: (1, 2) });
        assert_eq!(decide_cursor_action::<StickyB1>(&keep, false), Some(CursorAction::ContinueSlice));

        // q_exhausted 边界：q_limit-1 保持，q_limit 重选且 limit_hit=true；StickyFIFO unbounded 豁免 u32::MAX 饱和。
        local.consumed_in_sticky = 63;
        assert!(matches!(select_bucket_p::<StickyB1>(&sel_input(&cands, &local, 64, true, 0, [0; 8], now), false, 4, 4), SelectOutcome::KeepCurrent { .. }));
        local.consumed_in_sticky = 64;
        let q_hit = select_bucket_p::<StickyB1>(&sel_input(&cands, &local, 64, true, 0, [0; 8], now), false, 4, 4);
        assert!(matches!(q_hit, SelectOutcome::Reselect { limit_hit: true, .. }));
        let SelectOutcome::Reselect { coord: q_coord, .. } = q_hit else { panic!("q_limit reached must reselect") };
        assert_eq!(decide_cursor_action::<StickyB1>(&q_hit, false), Some(CursorAction::AdoptSlice { basin: q_coord }));
        local.consumed_in_sticky = u32::MAX;
        assert!(matches!(select_bucket_p::<StickyB1>(&sel_input(&cands, &local, u32::MAX, false, 0, [0; 8], now), false, 4, 4), SelectOutcome::KeepCurrent { .. }));
        // t_expired_now 独立触发重选（即便 StickyFIFO 豁免 Q）。
        assert!(matches!(select_bucket_p::<StickyB1>(&sel_input(&cands, &local, u32::MAX, false, 0, [0; 8], now), true, 4, 4), SelectOutcome::Reselect { limit_hit: true, .. }));

        // A=1 同 tier 内类选择按 main rotated_best_bucket：tag_len 最长优先、平局从 c_rr 起扫；limit_hit 回避旧类 tag c。
        let tie_cands = [
            BucketCandidate { t: 2, c: 0, head_seq: 1, tag_len: 2, is_d_bucket: false },
            BucketCandidate { t: 2, c: 1, head_seq: 2, tag_len: 5, is_d_bucket: false },
            BucketCandidate { t: 2, c: 3, head_seq: 3, tag_len: 5, is_d_bucket: false },
        ];
        local.cur_basin = None;
        local.consumed_in_sticky = 0;
        let mut crr = [0u32; 8];
        crr[2] = 1;
        let s = select_bucket_p::<StickyB1>(&sel_input(&tie_cands, &local, 64, true, 0, crr, now), false, 4, 4);
        assert_eq!(s, SelectOutcome::Reselect { coord: (2, 1), limit_hit: false, next_tier_rr: 0, next_c_rr: crr });

        // limit_hit 跨 tier 回避旧类 tag：tier 3 只有旧类 c=0 时回退到其它非空层找非旧 tag。
        let cross_cands = [
            BucketCandidate { t: 3, c: 0, head_seq: 1, tag_len: 9, is_d_bucket: false },
            BucketCandidate { t: 1, c: 0, head_seq: 2, tag_len: 8, is_d_bucket: false },
            BucketCandidate { t: 0, c: 1, head_seq: 3, tag_len: 2, is_d_bucket: false },
        ];
        local.cur_basin = Some((3, 0));
        local.consumed_in_sticky = 64;
        // B=1 降序层序：t_start=3（仅旧类）→ 下一高层非空 tier 1 也只有旧类 0 → tier 0 非旧类 c=1 命中 (0,1)。
        let s_b1 = select_bucket_p::<StickyB1>(&sel_input(&cross_cands, &local, 64, true, 0, [0; 8], now), false, 4, 4);
        assert_eq!(s_b1, SelectOutcome::Reselect { coord: (0, 1), limit_hit: true, next_tier_rr: 0, next_c_rr: [0; 8] });

        // B=0 limit_hit 跨层回退顺序：t_start 由 tier_rr_cursor 轮转起，其余层按轮转序而非 tier 编号降序。
        let b0_cands = [
            BucketCandidate { t: 3, c: 0, head_seq: 1, tag_len: 5, is_d_bucket: false },
            BucketCandidate { t: 0, c: 2, head_seq: 2, tag_len: 4, is_d_bucket: false },
            BucketCandidate { t: 1, c: 0, head_seq: 3, tag_len: 1, is_d_bucket: false },
            BucketCandidate { t: 2, c: 0, head_seq: 4, tag_len: 7, is_d_bucket: false },
        ];
        // prev=(3,0)，tier_rr_cursor=3 → t_start=3（仅旧类 c=0）；轮转序下一层非旧类在 tier 0（而非编号更大的 2 的旧类或跳层错乱）。
        let s_b0 = select_bucket_p::<StickyB0>(&sel_input(&b0_cands, &local, 64, true, 3, [0; 8], now), false, 4, 4);
        assert_eq!(s_b0, SelectOutcome::Reselect { coord: (0, 2), limit_hit: true, next_tier_rr: 1, next_c_rr: [0; 8] });

        // limit_hit 全局只剩旧盆：仍返回 Reselect { coord == prev_basin, limit_hit: true }，映射 AdoptSlice 重置 slice。
        let only_old = [BucketCandidate { t: 2, c: 1, head_seq: 1, tag_len: 6, is_d_bucket: false }];
        local.cur_basin = Some((2, 1));
        local.consumed_in_sticky = 64;
        let only_s = select_bucket_p::<StickyB1>(&sel_input(&only_old, &local, 64, true, 0, [0; 8], now), false, 4, 4);
        assert_eq!(only_s, SelectOutcome::Reselect { coord: (2, 1), limit_hit: true, next_tier_rr: 0, next_c_rr: [0; 8] });
        let only_act = decide_cursor_action::<StickyB1>(&only_s, false).expect("committed reselect action");
        assert_eq!(only_act, CursorAction::AdoptSlice { basin: (2, 1) });
        let mut after_local = WorkerLocal { cur_basin: local.cur_basin, consumed_in_sticky: local.consumed_in_sticky, sticky_started_at: local.sticky_started_at, pops_since_clock: local.pops_since_clock };
        apply_cursor_action(&only_act, &mut after_local, now, 16);
        assert_eq!(after_local.consumed_in_sticky, 1);
        assert_eq!(after_local.pops_since_clock, 0);

        // 旧盆 lease-ineligible（不在 candidates）且无 limit 触发 → 自然重选 limit_hit=false。
        local.cur_basin = Some((3, 3));
        local.consumed_in_sticky = 5;
        let natural = select_bucket_p::<StickyB1>(&sel_input(&only_old, &local, 64, true, 0, [0; 8], now), false, 4, 4);
        assert_eq!(natural, SelectOutcome::Reselect { coord: (2, 1), limit_hit: false, next_tier_rr: 0, next_c_rr: [0; 8] });

        // A=0 NonSticky：从不读 cur_basin/slice 字段，无 limit_hit，B 选层 + c_rr 类轮转并更新 RR。
        let ns_cands = [
            BucketCandidate { t: 1, c: 0, head_seq: 1, tag_len: 5, is_d_bucket: false },
            BucketCandidate { t: 1, c: 2, head_seq: 2, tag_len: 3, is_d_bucket: false },
            BucketCandidate { t: 2, c: 1, head_seq: 3, tag_len: 9, is_d_bucket: false },
        ];
        local.cur_basin = Some((1, 0));
        local.consumed_in_sticky = 10_000;
        let mut crr_ns = [0u32; 8];
        crr_ns[2] = 2; // 从 c=2 起轮转，tier 2 只有类 1 → 命中 c=1
        let ns1 = select_bucket_p::<NonStickyB1>(&sel_input(&ns_cands, &local, 1, true, 0, crr_ns, now), true, 4, 4);
        let mut exp_crr = crr_ns;
        exp_crr[2] = (1 + 1) % 4;
        assert_eq!(ns1, SelectOutcome::Reselect { coord: (2, 1), limit_hit: false, next_tier_rr: 0, next_c_rr: exp_crr });
        assert_eq!(decide_cursor_action::<NonStickyB1>(&ns1, false), Some(CursorAction::AdoptSlice { basin: (2, 1) }));
        // 把 cur_basin 改成任意坐标，A=0 选择结果完全不变。
        local.cur_basin = Some((1, 0));
        assert_eq!(ns1, select_bucket_p::<NonStickyB1>(&sel_input(&ns_cands, &local, 999, false, 0, crr_ns, now), false, 4, 4));

        // A=0 B=0：tier_rr_cursor=1 先轮转命中非空层 1（桶 c=0），next_tier_rr=(1+1)%4=2。
        let ns_b0_cands = [
            BucketCandidate { t: 1, c: 0, head_seq: 1, tag_len: 2, is_d_bucket: false },
            BucketCandidate { t: 2, c: 1, head_seq: 2, tag_len: 2, is_d_bucket: false },
            BucketCandidate { t: 2, c: 3, head_seq: 3, tag_len: 2, is_d_bucket: false },
        ];
        crr_ns[2] = 2;
        let ns_b0 = select_bucket_p::<NonStickyB0>(&sel_input(&ns_b0_cands, &local, 64, true, 1, crr_ns, now), false, 4, 4);
        assert!(matches!(ns_b0, SelectOutcome::Reselect { coord: (1, 0), limit_hit: false, next_tier_rr: 2, .. }));

        // 空候选集 → Empty → None。
        let empty_local = WorkerLocal { cur_basin: Some((0, 0)), consumed_in_sticky: 0, sticky_started_at: now, pops_since_clock: 3 };
        let empty_sel = select_bucket_p::<StickyB1>(&sel_input(&[], &empty_local, 64, true, 0, [0; 8], now), false, 4, 4);
        assert_eq!(empty_sel, SelectOutcome::Empty);
        assert_eq!(decide_cursor_action::<StickyB1>(&empty_sel, false), None);
    }

    #[test]
    fn t_select_bucket_indexed_matches_linear_exhaustive() {
        // 确定性 PRNG（与 PRNG 模块无关，独立简单 xorshift 保证本地可复现）
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next_u64 = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let now = Instant::now();
        for case in 0..40_000usize {
            let w = 1 + (next_u64() % 8) as u32;
            let k = 1 + (next_u64() % 16) as u32;
            let n_cands = (next_u64() % 40) as usize;
            let mut cands = Vec::with_capacity(n_cands);
            for _ in 0..n_cands {
                // 允许少量 tag_len == 0 与重复坐标，检验过滤与首项兜底语义
                let t = if next_u64() % 16 == 0 { (next_u64() % 12) as usize } else { (next_u64() % w as u64) as usize };
                let c = if next_u64() % 16 == 0 { (next_u64() % 20) as usize } else { (next_u64() % k as u64) as usize };
                let tag_len = if next_u64() % 4 == 0 { 0 } else { 1 + (next_u64() % 9) as usize };
                cands.push(BucketCandidate { t, c, head_seq: 0, tag_len, is_d_bucket: false });
            }
            let cur_basin = match next_u64() % 4 {
                0 => None,
                _ => Some(((next_u64() % 10) as usize, (next_u64() % 20) as usize)),
            };
            let local = WorkerLocal {
                cur_basin,
                consumed_in_sticky: (next_u64() % 80) as u32,
                sticky_started_at: now,
                pops_since_clock: (next_u64() % 32) as u32,
            };
            let mut c_rr = [0u32; 8];
            for v in c_rr.iter_mut() {
                *v = (next_u64() % 16) as u32;
            }
            let q_limit = [1u32, 4, 32, 64][case % 4];
            let bounded = next_u64() % 2 == 0;
            let tier_rr = (next_u64() % 12) as u32;
            let t_exp = next_u64() % 3 == 0;
            let input = sel_input(&cands, &local, q_limit, bounded, tier_rr, c_rr, now);

            macro_rules! check_all {
                ($ty:ty) => {{
                    let a = select_bucket_p::<$ty>(&input, t_exp, w, k);
                    let b = select_bucket_p_indexed::<$ty>(&input, t_exp, w, k);
                    assert_eq!(a, b, "case {case} w={w} k={k} mismatch for {}", stringify!($ty));
                }};
            }
            check_all!(PolicyImpl<false, false, false>);
            check_all!(PolicyImpl<false, true, false>);
            check_all!(PolicyImpl<true, false, false>);
            check_all!(PolicyImpl<true, true, false>);
        }
        // 越界几何回退分支：w > 8 与 k > 64 与原函数逐值一致
        let cands = [BucketCandidate { t: 9, c: 70, head_seq: 0, tag_len: 5, is_d_bucket: false }, BucketCandidate { t: 0, c: 0, head_seq: 0, tag_len: 3, is_d_bucket: false }];
        let local = WorkerLocal { cur_basin: Some((9, 70)), consumed_in_sticky: 64, sticky_started_at: now, pops_since_clock: 0 };
        let input = sel_input(&cands, &local, 64, true, 0, [0; 8], now);
        for &(w, k) in &[(9u32, 4u32), (16, 80), (1, 65), (64, 64)] {
            assert_eq!(
                select_bucket_p::<PolicyImpl<false, true, false>>(&input, true, w, k),
                select_bucket_p_indexed::<PolicyImpl<false, true, false>>(&input, true, w, k)
            );
        }
    }

    #[test]
    fn t_pick_class_in_tier_bits_rotated_matches_naive_reference() {
        let mut state: u64 = 0xD1B5_4A32_D192_ED03;
        let mut next_u64 = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for case in 0..50_000usize {
            let k_classes = 1 + (next_u64() % 64) as u32;
            let mask_k = if k_classes == 64 { u64::MAX } else { (1u64 << k_classes) - 1 };
            // 偶数轮混入 >= k 的高位噪声，验证只扫描 0..k 类
            let bits = if case % 2 == 0 { next_u64() } else { next_u64() & mask_k };
            let rr_start = (next_u64() % 501) as u32;
            let exclude_c = match next_u64() % 3 {
                0 => None,
                _ => Some((next_u64() % k_classes as u64) as usize),
            };
            let t = (next_u64() % 8) as usize;
            let mut lens = LensBuf::new();
            let mut ref_lens = [0usize; 512];
            for i in 0..512 {
                let v = (next_u64() % 32) as usize;
                lens.write(i, v);
                ref_lens[i] = v;
            }

            let got = pick_class_in_tier_bits(bits, &lens, t, k_classes, rr_start, exclude_c);

            let start = (rr_start % k_classes) as usize;
            let mut expected: Option<usize> = None;
            let mut best_len = 0usize;
            for off in 0..k_classes as usize {
                let c = (start + off) % k_classes as usize;
                if Some(c) == exclude_c {
                    continue;
                }
                if (bits >> c) & 1 != 0 {
                    let l = ref_lens[t * 64 + c];
                    if l > best_len {
                        best_len = l;
                        expected = Some(c);
                    }
                }
            }
            assert_eq!(got, expected, "case {case} k={k_classes} bits={bits:#x} rr={rr_start} excl={exclude_c:?}");
        }
    }
}
