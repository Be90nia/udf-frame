//! 零先验动态升降档插件状态机（契约 §9.1、§9.2）——legacy 实验插件（gh-346）。
//!
//! 所有函数要求调用方已持有 `sched_mu`。升降档只修改 `next_enqueue_tier[c]`，
//! 绝不搬动已在队任务（物理桶坐标永久有效），也不触碰位图（位图只反映桶非空）。
//!
//! PR-A 装箱隔离（V4.0 §2.1）：原内联进 `SchedState` 的 `AutoState`（约 4.2KB）
//! 移入堆装箱 [`LegacyAutoState`]，仅 `DynamicTierPlugin` 模式 `Some`、静态模式
//! 恒 `None`。类积压深度改由 `tag_len` 现场求和（与旧 `class_queue_depth` 的
//! 增减点一一对应，恒等：`Σ_w tag_len[t][c] == 旧 class_queue_depth[c]`）。

use std::time::Instant;

#[allow(deprecated)] // legacy 类型整链最小豁免：AutoTierConfig 已 #[deprecated]（gh-346）
use super::AutoTierConfig;
use super::K_MAX;
use super::core::SchedState;

/// `SchedState` 内联 legacy 自动升降档状态的堆装箱外壳（约 4.2KB 移出热路径内联）。
///
/// 仅 `ExecutorMode::DynamicTierPlugin` 构造为 `Some`；静态模式恒 `None`，
/// 全部求值入口在 `None` 时零开销直通（热路径不再触碰任何 legacy 状态）。
pub(crate) struct LegacyAutoState {
    pub(crate) state: AutoState,
}

impl LegacyAutoState {
    #[allow(deprecated)]
    pub(crate) fn new(enabled: bool, cfg: AutoTierConfig) -> Self {
        Self {
            state: AutoState::new(enabled, cfg),
        }
    }
}

#[allow(deprecated)]
pub(crate) struct AutoState {
    pub(crate) enabled: bool,
    pub(crate) cfg: AutoTierConfig,
    pub(crate) next_enqueue_tier: [u8; K_MAX],
    pub(crate) above_since: [Option<Instant>; K_MAX],
    pub(crate) below_since: [Option<Instant>; K_MAX],
    pub(crate) last_change_at: [Option<Instant>; K_MAX],
    pub(crate) rise_count: [u64; K_MAX],
    pub(crate) fall_count: [u64; K_MAX],
}

impl AutoState {
    #[allow(deprecated)]
    pub(crate) fn new(enabled: bool, cfg: AutoTierConfig) -> Self {
        Self {
            enabled,
            cfg,
            next_enqueue_tier: [cfg.initial_tier; K_MAX],
            above_since: [None; K_MAX],
            below_since: [None; K_MAX],
            last_change_at: [None; K_MAX],
            rise_count: [0; K_MAX],
            fall_count: [0; K_MAX],
        }
    }
}

/// 类 `c` 在全部物理层的排队总数（= 旧 `class_queue_depth[c]`；锁内 O(w) 现算）。
pub(crate) fn class_depth_locked(s: &SchedState, c: usize) -> usize {
    let mut d = 0usize;
    for row in s.tag_len.iter().take(s.w) {
        d += row[c] as usize;
    }
    d
}

/// 全部类的排队总数（快照/降档评估一次 O(k*w) 现算，替代旧内联维护数组）。
pub(crate) fn class_depths_locked(s: &SchedState) -> [usize; K_MAX] {
    let mut d = [0usize; K_MAX];
    for row in s.tag_len.iter().take(s.w) {
        for (c, &len) in row.iter().enumerate() {
            d[c] += len as usize;
        }
    }
    d
}

#[allow(deprecated)] // legacy-only 求值函数读取 deprecated AutoTierConfig 字段（gh-346 最小豁免）
fn in_cooldown(a: &AutoState, c: usize, now: Instant) -> bool {
    let cd = a.cfg.cooldown;
    a.last_change_at[c].is_some_and(|t| now.saturating_duration_since(t) < cd)
}

fn commit_tier_change(a: &mut AutoState, c: usize, now: Instant, rising: bool) {
    a.last_change_at[c] = Some(now);
    a.above_since[c] = None;
    a.below_since[c] = None;
    if rising {
        a.rise_count[c] = a.rise_count[c].saturating_add(1);
    } else {
        a.fall_count[c] = a.fall_count[c].saturating_add(1);
    }
}

/// 单类升档评估（`depth` = 该类当前排队总数；调用方锁内先算后传，避免装箱借用冲突）。
#[allow(deprecated)]
pub(crate) fn eval_class_rise_only_locked(a: &mut AutoState, c: usize, depth: usize, now: Instant) {
    if !a.enabled {
        return;
    }
    let cfg = a.cfg;
    if in_cooldown(a, c, now) {
        a.above_since[c] = None;
        return;
    }
    if a.next_enqueue_tier[c] < cfg.max_tier && depth > cfg.rise_threshold {
        let since = a.above_since[c].get_or_insert(now);
        if now.saturating_duration_since(*since) >= cfg.hold_window {
            a.next_enqueue_tier[c] = a.next_enqueue_tier[c].saturating_add(1);
            commit_tier_change(a, c, now, true);
        }
    } else {
        a.above_since[c] = None;
    }
}

/// 全类降档与计时器卫生评估（`depths[c]` = 类 c 当前排队总数；求值不触碰队列）。
#[allow(deprecated)]
pub(crate) fn eval_all_fall_and_hygiene_locked(
    a: &mut AutoState,
    k: usize,
    depths: &[usize; K_MAX],
    now: Instant,
) {
    if !a.enabled {
        return;
    }
    let cfg = a.cfg;
    for (c, &depth) in depths.iter().enumerate().take(k) {
        if in_cooldown(a, c, now) {
            a.above_since[c] = None;
            a.below_since[c] = None;
            continue;
        }
        if depth <= cfg.rise_threshold {
            a.above_since[c] = None;
        }
        if a.next_enqueue_tier[c] > 0 && depth < cfg.fall_threshold {
            let since = a.below_since[c].get_or_insert(now);
            if now.saturating_duration_since(*since) >= cfg.settle_window {
                a.next_enqueue_tier[c] = a.next_enqueue_tier[c].saturating_sub(1);
                commit_tier_change(a, c, now, false);
            }
        } else {
            a.below_since[c] = None;
        }
    }
}
