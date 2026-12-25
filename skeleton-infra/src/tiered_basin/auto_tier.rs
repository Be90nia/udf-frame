//! 零先验动态升降档插件状态机（契约 §9.1、§9.2）。
//!
//! 所有函数要求调用方已持有 `sched_mu`。升降档只修改 `next_enqueue_tier[c]`，
//! 绝不搬动已在队任务（物理桶坐标永久有效），也不触碰位图（位图只反映桶非空）。

use std::time::Instant;

use super::core::SchedState;
use super::{AutoTierConfig, K_MAX};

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

fn in_cooldown(s: &SchedState, c: usize, now: Instant) -> bool {
    let cd = s.auto.cfg.cooldown;
    s.auto.last_change_at[c].is_some_and(|t| now.saturating_duration_since(t) < cd)
}

fn commit_tier_change(s: &mut SchedState, c: usize, now: Instant, rising: bool) {
    s.auto.last_change_at[c] = Some(now);
    s.auto.above_since[c] = None;
    s.auto.below_since[c] = None;
    if rising {
        s.auto.rise_count[c] = s.auto.rise_count[c].saturating_add(1);
    } else {
        s.auto.fall_count[c] = s.auto.fall_count[c].saturating_add(1);
    }
}

pub(crate) fn eval_class_rise_only_locked(s: &mut SchedState, c: usize, now: Instant) {
    if !s.auto.enabled {
        return;
    }
    let cfg = s.auto.cfg;
    if in_cooldown(s, c, now) {
        s.auto.above_since[c] = None;
        return;
    }
    if s.auto.next_enqueue_tier[c] < cfg.max_tier && s.class_queue_depth[c] > cfg.rise_threshold {
        let since = s.auto.above_since[c].get_or_insert(now);
        if now.saturating_duration_since(*since) >= cfg.hold_window {
            s.auto.next_enqueue_tier[c] = s.auto.next_enqueue_tier[c].saturating_add(1);
            commit_tier_change(s, c, now, true);
        }
    } else {
        s.auto.above_since[c] = None;
    }
}

pub(crate) fn eval_all_fall_and_hygiene_locked(s: &mut SchedState, now: Instant) {
    if !s.auto.enabled {
        return;
    }
    let cfg = s.auto.cfg;
    for c in 0..s.k {
        if in_cooldown(s, c, now) {
            s.auto.above_since[c] = None;
            s.auto.below_since[c] = None;
            continue;
        }
        if s.class_queue_depth[c] <= cfg.rise_threshold {
            s.auto.above_since[c] = None;
        }
        if s.auto.next_enqueue_tier[c] > 0 && s.class_queue_depth[c] < cfg.fall_threshold {
            let since = s.auto.below_since[c].get_or_insert(now);
            if now.saturating_duration_since(*since) >= cfg.settle_window {
                s.auto.next_enqueue_tier[c] = s.auto.next_enqueue_tier[c].saturating_sub(1);
                commit_tier_change(s, c, now, false);
            }
        } else {
            s.auto.below_since[c] = None;
        }
    }
}
