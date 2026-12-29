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

pub(crate) fn policy_key_of(sticky: bool, tier_highest: bool, preserve_on_floor: bool) -> PolicyKey { todo!() }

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

/// 纯函数 A/B 选桶器（零锁、零分配——候选在栈数组切片上、零 `Vec`）。
pub(crate) fn select_bucket_p<P: PolicySpec>(input: &SelectionInput<'_>, t_expired_now: bool, w_tiers: u32, k_classes: u32) -> SelectOutcome { todo!() }

/// 把选桶结果映射为 §4.2 `CursorAction`；`None` 表示未发生 committed pop（不提交游标，外层回滚 `saved_pops`）。
pub(crate) fn decide_cursor_action<P: PolicySpec>(sel: &SelectOutcome, is_step0_floor: bool) -> Option<CursorAction> { todo!() }

pub(crate) fn rollback_pops_on_failure(local: &mut WorkerLocal, saved_pops: u32) { local.pops_since_clock = saved_pops; }
