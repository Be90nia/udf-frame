//! ADP-A shadow 纯逻辑（契约 V4.0 §5，Wave 2B；Wave 3 在 `core.rs`/`tiered_basin.rs` 接线）。
//!
//! 本模块只用纯 `std`（`adaptive-policy` 单开时不依赖 `tokio`），纯函数路径不读时钟、
//! 不做 IO、不分配堆内存（`DecisionRing::read_latest` 返回快照 Vec 除外）。

use std::time::Instant;

/// Tiered Basin 专属自适应批次策略配置（V4.0 §5.1）。
///
/// `q_ladder` 含 `Vec<u32>`，故意只实现 `Clone` 不实现 `Copy`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TieredBasinAdaptivePolicy {
    /// 严格递增建议阶梯；首项须等于 builder 的 `max_batch_q`，各项 `<= max_batch_q * 64`。
    pub q_ladder: Vec<u32>,
    /// 观测窗口时长（纳秒，`> 0`）。
    pub window_ns: u64,
    /// Up 所需的最小窗口 pop 样本数（`>= 1`，不门控 Down）。
    pub min_samples: u32,
    /// Up 积压水位阈值（千分比，`0..=1000`，须大于 `down_backlog_permille`）。
    pub rise_backlog_permille: u32,
    /// Down 积压水位阈值（千分比，`0..=1000`，须小于 `rise_backlog_permille`）。
    pub down_backlog_permille: u32,
    /// Down 所需最低空闲率（千分比，`0..=1000`）。
    pub min_idle_ratio_permille: u32,
    /// Up 连续命中窗口数（`>= 1`）。
    pub rise_streak: u32,
    /// Down 连续命中窗口数（`>= 1`）。
    pub down_streak: u32,
    /// 建议切换后的冷却窗口数（可为 0）。
    pub cooldown_windows: u32,
    /// 每个翻滚 epoch 的建议切换次数上限（`>= 1`）。
    pub switch_budget_per_epoch: u32,
    /// 固定翻滚 epoch 的窗口数（`>= 1`）。
    pub epoch_windows: u32,
    /// 预分配决策日志环容量（`1..=65536`）。
    pub ring_cap: usize,
}

impl TieredBasinAdaptivePolicy {
    /// 构建期校验（PR-A semver 修订后返回独立的 `AdaptiveConfigError`）。
    ///
    /// 先查三类互斥/前置依赖（legacy、bounded sticky、公平兜底 cap），再查字段数值域。
    pub fn validate(
        &self,
        q_base: u32,
        legacy_enabled: bool,
        sticky_bounded: bool,
        fairness_cap: Option<u64>,
    ) -> Result<(), super::AdaptiveConfigError> {
        use super::AdaptiveConfigError as E;

        if legacy_enabled {
            return Err(E::ConflictWithLegacy);
        }
        if !sticky_bounded {
            return Err(E::RequiresBoundedSticky);
        }
        if !matches!(fairness_cap, Some(m) if m >= 1) {
            return Err(E::RequiresFairnessCap);
        }

        if self.window_ns == 0 {
            return Err(E::Invalid("window_ns must be > 0"));
        }
        if self.min_samples == 0 {
            return Err(E::Invalid("min_samples must be >= 1"));
        }
        if self.rise_streak == 0 {
            return Err(E::Invalid("rise_streak must be >= 1"));
        }
        if self.down_streak == 0 {
            return Err(E::Invalid("down_streak must be >= 1"));
        }
        if self.switch_budget_per_epoch == 0 {
            return Err(E::Invalid("switch_budget_per_epoch must be >= 1"));
        }
        if self.epoch_windows == 0 {
            return Err(E::Invalid("epoch_windows must be >= 1"));
        }
        if !(1..=65_536).contains(&self.ring_cap) {
            return Err(E::Invalid("ring_cap must be in 1..=65536"));
        }
        if self.rise_backlog_permille > 1000 || self.down_backlog_permille > 1000 {
            return Err(E::Invalid("backlog permille thresholds must be <= 1000"));
        }
        if self.min_idle_ratio_permille > 1000 {
            return Err(E::Invalid("min_idle_ratio_permille must be <= 1000"));
        }
        if self.down_backlog_permille >= self.rise_backlog_permille {
            return Err(E::Invalid(
                "down_backlog_permille must be < rise_backlog_permille",
            ));
        }

        let Some(max_ladder_q) = q_base.checked_mul(64) else {
            return Err(E::Invalid("q_base * 64 overflows u32"));
        };
        let Some(first) = self.q_ladder.first() else {
            return Err(E::Invalid("q_ladder must be non-empty"));
        };
        if *first != q_base {
            return Err(E::Invalid("q_ladder[0] must equal q_base"));
        }
        if self.q_ladder.iter().any(|&q| q > max_ladder_q) {
            return Err(E::Invalid("q_ladder entry exceeds q_base * 64"));
        }
        if self.q_ladder.windows(2).any(|w| w[0] >= w[1]) {
            return Err(E::Invalid("q_ladder must be strictly increasing"));
        }

        Ok(())
    }
}

/// 窗口闭合状态（V4.0 §5.5，4 态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowStatus {
    /// 窗口时长在 `[1, 2)×window_ns`、样本达标且利用率可用。
    Valid,
    /// 窗口时长在 `[1, 2)×window_ns`、样本不足（含 0-pop 空窗）但利用率可用。
    Sparse,
    /// 时钟回拨或利用率不可用（`util_invalid` 时进入 Fallback，否则中性跳过）。
    Stale,
    /// 迟到合并窗（`elapsed >= 2*window_ns`），中性跳过不推动 streak。
    Coalesced,
}

/// shadow 建议动作（只观察不改行为）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestedAction {
    /// 建议维持当前档位（shadow 下不触发任何实际变更）。
    Hold,
    /// 建议升档。
    Raise,
    /// 建议降档。
    Lower,
}

/// 决策原因码（与 §5.5 序 0～7 一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionReason {
    FallbackLatched,
    CloseFlush,
    EnterFallback,
    CoalescedWindow,
    InCooldown,
    DownHysteresisMet,
    EpochSwitchBudgetExhausted,
    DownStreakPending,
    UpHysteresisMet,
    UpStreakPending,
    HoldSteady,
}

/// 窗口净增/净减趋势（带符号差的枚举表达，避免负数混乱）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetTrend {
    Growing { permille: u32 },
    Shrinking { permille: u32 },
    Flat,
}

/// 执行器级自适应模式；`FallbackLatched` 只能锁存到 Executor 生命周期结束（恢复须新建 Executor）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdaptiveModeState {
    /// 正常观测中。
    Observing,
    /// 已锁存 Fallback：后续建议恒为 Hold，仅新建 `Executor` 可恢复。
    FallbackLatched,
}

/// 触发永久 Fallback 的首因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallbackReason {
    /// 入队序号 `next_enqueue_seq` 达到 `u64::MAX` 饱和。
    SeqSaturated,
    /// 窗口计数或日志计数 checked_add 溢出。
    CounterOverflow,
    /// 时钟回拨导致账本时间差为负。
    ClockRollback,
    /// worker 存活/忙碌积分账本不变式或算术检查失败。
    LedgerInvalid,
}

/// worker 存活/忙碌时间全链路 checked 积分账本（V4.0 §5.3）。
///
/// `settle` 由调用方在锁内只读一次时钟后显式传入 `now`，函数内部绝不读时钟。
/// `util_invalid` 一旦置位在 Executor 生命周期内永不清除。
pub(crate) struct WorkerTimeLedger {
    pub(crate) last_settle_at: Instant,
    pub(crate) live_ns_total: u128,
    pub(crate) busy_ns_total: u128,
    pub(crate) win_start_live_ns: u128,
    pub(crate) win_start_busy_ns: u128,
    pub(crate) util_invalid: bool,
}

impl WorkerTimeLedger {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            last_settle_at: now,
            live_ns_total: 0,
            busy_ns_total: 0,
            win_start_live_ns: 0,
            win_start_busy_ns: 0,
            util_invalid: false,
        }
    }

    /// 积分结算；返回 `false` 表示账本已锁存失效（本次未累加或保持失效）。
    pub(crate) fn settle(
        &mut self,
        now: Instant,
        workers_alive: usize,
        busy_workers: usize,
    ) -> bool {
        if self.util_invalid {
            return false;
        }
        let Some(dt) = now
            .checked_duration_since(self.last_settle_at)
            .map(|d| d.as_nanos())
        else {
            self.util_invalid = true;
            return false;
        };
        let live = workers_alive as u128;
        let busy = busy_workers as u128;
        if busy > live {
            self.util_invalid = true;
            return false;
        }

        let Some(dl) = dt.checked_mul(live) else {
            self.util_invalid = true;
            return false;
        };
        let Some(db) = dt.checked_mul(busy) else {
            self.util_invalid = true;
            return false;
        };
        let Some(nl) = self.live_ns_total.checked_add(dl) else {
            self.util_invalid = true;
            return false;
        };
        let Some(nb) = self.busy_ns_total.checked_add(db) else {
            self.util_invalid = true;
            return false;
        };
        if nl.checked_sub(self.win_start_live_ns).is_none()
            || nb.checked_sub(self.win_start_busy_ns).is_none()
        {
            self.util_invalid = true;
            return false;
        }

        self.live_ns_total = nl;
        self.busy_ns_total = nb;
        self.last_settle_at = now;
        true
    }

    /// 当前窗口忙碌利用率（千分比）。`None` = Unknown；分母 `wl == 0` 不锁存，其余异常锁存。
    pub(crate) fn util_permille(&mut self) -> Option<u32> {
        if self.util_invalid {
            return None;
        }
        let Some(wl) = self.live_ns_total.checked_sub(self.win_start_live_ns) else {
            self.util_invalid = true;
            return None;
        };
        let Some(wb) = self.busy_ns_total.checked_sub(self.win_start_busy_ns) else {
            self.util_invalid = true;
            return None;
        };
        if wb > wl {
            self.util_invalid = true;
            return None;
        }
        if wl == 0 {
            return None;
        }
        match wb.checked_mul(1000).and_then(|v| v.checked_div(wl)) {
            Some(p) if p <= 1000 => Some(p as u32), // p <= 1000 保证可无损转 u32
            _ => {
                self.util_invalid = true;
                None
            }
        }
    }

    /// 窗口闭合第 4 步：把积分基线滚动到当前累计值。
    pub(crate) fn roll_window_baseline(&mut self) {
        self.win_start_live_ns = self.live_ns_total;
        self.win_start_busy_ns = self.busy_ns_total;
    }
}

/// 纯状态游标与计数器（除这些字段外 `evaluate_window` 无任何副作用）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControllerState {
    pub cur_idx: usize,
    pub up_streak: u32,
    pub down_streak: u32,
    pub cooldown_left: u32,
    pub epoch_pos: u32,
    pub switch_used_in_epoch: u32,
    pub mode_state: AdaptiveModeState,
    pub first_fallback_reason: Option<FallbackReason>,
}

impl Default for ControllerState {
    fn default() -> Self {
        Self::new(0)
    }
}

impl ControllerState {
    pub fn new(cur_idx: usize) -> Self {
        Self {
            cur_idx,
            up_streak: 0,
            down_streak: 0,
            cooldown_left: 0,
            epoch_pos: 0,
            switch_used_in_epoch: 0,
            mode_state: AdaptiveModeState::Observing,
            first_fallback_reason: None,
        }
    }

    /// 锁存 Fallback 并保留第一次触发原因（首因不被后续原因覆盖）。
    pub fn enter_fallback(&mut self, reason: FallbackReason) {
        if self.mode_state != AdaptiveModeState::FallbackLatched {
            self.mode_state = AdaptiveModeState::FallbackLatched;
            self.first_fallback_reason = Some(reason);
        }
    }
}

/// 窗口计数器累加入口：checked_add 溢出时锁存 `CounterOverflow` Fallback 且不改原计数。
pub fn checked_add_window_count(state: &mut ControllerState, acc: &mut u64, delta: u64) -> bool {
    match acc.checked_add(delta) {
        Some(next) => {
            *acc = next;
            true
        }
        None => {
            state.enter_fallback(FallbackReason::CounterOverflow);
            false
        }
    }
}

/// 窗口闭合前的外部异常信号锁存入口：序号 `u64::MAX` 饱和 / 计数溢出 / 积分账本失效。
///
/// `next_enqueue_seq` 未饱和（`< u64::MAX`）时绝不因序号差触发 Fallback。
pub fn latch_fallback_from_signals(
    state: &mut ControllerState,
    next_enqueue_seq: u64,
    counter_overflow: bool,
    util_invalid: bool,
) {
    if next_enqueue_seq == u64::MAX {
        state.enter_fallback(FallbackReason::SeqSaturated);
    } else if counter_overflow {
        state.enter_fallback(FallbackReason::CounterOverflow);
    } else if util_invalid {
        state.enter_fallback(FallbackReason::LedgerInvalid);
    }
}

/// 单窗口决策输入（全部为纯值参数，`enqueue_seq_lag` 仅诊断不触发 Fallback）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowInputs {
    pub status: WindowStatus,
    pub win_pops: u64,
    pub win_arrivals: u64,
    pub backlog_now: u64,
    pub backlog_level_permille: u32,
    pub net_trend: NetTrend,
    pub util_permille: Option<u32>,
    pub close_flush: bool,
    pub clock_rollback: bool,
    pub util_invalid: bool,
    pub enqueue_seq_lag: u64,
}

impl Default for WindowInputs {
    fn default() -> Self {
        Self {
            status: WindowStatus::Valid,
            win_pops: 10,
            win_arrivals: 10,
            backlog_now: 10,
            backlog_level_permille: 0,
            net_trend: NetTrend::Flat,
            util_permille: Some(0),
            close_flush: false,
            clock_rollback: false,
            util_invalid: false,
            enqueue_seq_lag: 0,
        }
    }
}

/// 纯决策输出。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub action: SuggestedAction,
    pub reason: DecisionReason,
    pub q_suggested: u32,
    pub cur_idx: usize,
}

fn make_decision(
    action: SuggestedAction,
    reason: DecisionReason,
    cfg: &TieredBasinAdaptivePolicy,
    cur_idx: usize,
) -> Decision {
    let q_suggested = cfg
        .q_ladder
        .get(cur_idx)
        .copied()
        .or_else(|| cfg.q_ladder.last().copied())
        .unwrap_or(0);
    Decision {
        action,
        reason,
        q_suggested,
        cur_idx,
    }
}

/// 翻滚 epoch 推进。调用点冻结：序 0/1/2 不调；序 3/4/5/6/7 各出口恰好调一次。
fn advance_epoch_pos(state: &mut ControllerState, cfg: &TieredBasinAdaptivePolicy) {
    state.epoch_pos = state.epoch_pos.saturating_add(1);
    if state.epoch_pos >= cfg.epoch_windows {
        state.epoch_pos = 0;
        state.switch_used_in_epoch = 0;
    }
}

fn eval_down(
    state: &mut ControllerState,
    cfg: &TieredBasinAdaptivePolicy,
    budget_ok: bool,
) -> Decision {
    state.down_streak = state.down_streak.saturating_add(1);
    state.up_streak = 0;
    let (action, reason) = if state.down_streak >= cfg.down_streak {
        if budget_ok {
            state.cur_idx -= 1; // 调用处已保证 cur_idx > 0
            state.switch_used_in_epoch += 1; // budget_ok 保证 < u32::MAX
            state.cooldown_left = cfg.cooldown_windows;
            state.down_streak = 0;
            (SuggestedAction::Lower, DecisionReason::DownHysteresisMet)
        } else {
            state.cooldown_left = 0;
            (
                SuggestedAction::Hold,
                DecisionReason::EpochSwitchBudgetExhausted,
            )
        }
    } else {
        (SuggestedAction::Hold, DecisionReason::DownStreakPending)
    };
    advance_epoch_pos(state, cfg);
    make_decision(action, reason, cfg, state.cur_idx)
}

fn eval_up(
    state: &mut ControllerState,
    cfg: &TieredBasinAdaptivePolicy,
    budget_ok: bool,
) -> Decision {
    state.up_streak = state.up_streak.saturating_add(1);
    state.down_streak = 0;
    let (action, reason) = if state.up_streak >= cfg.rise_streak {
        if budget_ok {
            state.cur_idx += 1; // 调用处已保证 cur_idx + 1 < q_ladder.len()
            state.switch_used_in_epoch += 1;
            state.cooldown_left = cfg.cooldown_windows;
            state.up_streak = 0;
            (SuggestedAction::Raise, DecisionReason::UpHysteresisMet)
        } else {
            (
                SuggestedAction::Hold,
                DecisionReason::EpochSwitchBudgetExhausted,
            )
        }
    } else {
        (SuggestedAction::Hold, DecisionReason::UpStreakPending)
    };
    advance_epoch_pos(state, cfg);
    make_decision(action, reason, cfg, state.cur_idx)
}

/// 窗口决策表（V4.0 §5.5 唯一有序匹配序列 0～7，首个命中即返回）。
///
/// 除显式修改 `state` 外无 IO、无时钟、无随机、无浮点、无堆分配；同一输入序列重放 100% 一致。
pub fn evaluate_window(
    input: &WindowInputs,
    state: &mut ControllerState,
    cfg: &TieredBasinAdaptivePolicy,
) -> Decision {
    let level_ok_down = input.backlog_level_permille <= cfg.down_backlog_permille;
    let idle_ok = input
        .util_permille
        .is_some_and(|u| u <= 1000u32.saturating_sub(cfg.min_idle_ratio_permille));
    let level_ok_up = input.backlog_level_permille >= cfg.rise_backlog_permille;
    let trend_ok_up = matches!(input.net_trend, NetTrend::Growing { .. });
    let busy_ok_up = input.util_permille.is_some_and(|u| u >= 500);
    let samples_ok = input.win_pops >= u64::from(cfg.min_samples);
    let budget_ok = state.switch_used_in_epoch < cfg.switch_budget_per_epoch;

    // 0. 已锁存 Fallback：恒 Hold，不改任何计数器。
    if state.mode_state == AdaptiveModeState::FallbackLatched {
        return make_decision(
            SuggestedAction::Hold,
            DecisionReason::FallbackLatched,
            cfg,
            state.cur_idx,
        );
    }
    // 1. 关闭态收尾窗口：只输出观测记录，不动游标/streak/cooldown/epoch。
    if input.close_flush {
        return make_decision(
            SuggestedAction::Hold,
            DecisionReason::CloseFlush,
            cfg,
            state.cur_idx,
        );
    }
    // 2. 时钟回拨或积分失效：进入永久 Fallback（本轮原因 EnterFallback）。
    if input.clock_rollback || input.util_invalid {
        let reason = if input.clock_rollback {
            FallbackReason::ClockRollback
        } else {
            FallbackReason::LedgerInvalid
        };
        state.enter_fallback(reason);
        return make_decision(
            SuggestedAction::Hold,
            DecisionReason::EnterFallback,
            cfg,
            state.cur_idx,
        );
    }
    // 3. 迟到合并窗或利用率不可信（非 util_invalid）的中性 Stale：不清不增 streak/cooldown。
    if input.status == WindowStatus::Coalesced || input.status == WindowStatus::Stale {
        advance_epoch_pos(state, cfg);
        return make_decision(
            SuggestedAction::Hold,
            DecisionReason::CoalescedWindow,
            cfg,
            state.cur_idx,
        );
    }
    // 4. 冷却期：递减 cooldown_left，streak 不变。
    if state.cooldown_left > 0 {
        state.cooldown_left -= 1;
        advance_epoch_pos(state, cfg);
        return make_decision(
            SuggestedAction::Hold,
            DecisionReason::InCooldown,
            cfg,
            state.cur_idx,
        );
    }
    // 5. Down 不看 min_samples、允许 Sparse 0-pop 空窗。
    if state.cur_idx > 0 && level_ok_down && idle_ok {
        return eval_down(state, cfg, budget_ok);
    }
    // 6. Up 必须同时满足水位、净增、繁忙度、min_samples 与 Valid 状态（Sparse 不推动 Up）。
    if state.cur_idx.saturating_add(1) < cfg.q_ladder.len()
        && level_ok_up
        && trend_ok_up
        && busy_ok_up
        && samples_ok
        && input.status == WindowStatus::Valid
    {
        return eval_up(state, cfg, budget_ok);
    }
    // 7. 信号消失：清 streak。
    state.up_streak = 0;
    state.down_streak = 0;
    advance_epoch_pos(state, cfg);
    make_decision(
        SuggestedAction::Hold,
        DecisionReason::HoldSteady,
        cfg,
        state.cur_idx,
    )
}

/// 预分配环形决策日志记录（固定尺寸 POD，§5.6）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecisionRecord {
    /// 环内单调写入序号（从 1 开始，覆盖不重置）。
    pub seq: u64,
    /// 窗口序号。
    pub win_index: u64,
    /// 闭合窗口归类。
    pub status: WindowStatus,
    /// shadow 建议动作。
    pub action: SuggestedAction,
    /// 决策原因码。
    pub reason: DecisionReason,
    /// 决策后建议游标下标。
    pub cur_idx: u16,
    /// 决策后建议批次大小。
    pub q_suggested: u32,
    /// 窗口闭合瞬间物理排队任务数。
    pub backlog_now: u64,
    /// 窗口内累计成功入队数。
    pub win_arrivals: u64,
    /// 窗口内累计成功 pop 数。
    pub win_pops: u64,
    /// 诊断用入队序号跨度（仅观测，不触发 Fallback）。
    pub enqueue_seq_lag: u64,
    /// 窗口忙碌利用率千分比；`util_known == false` 时无意义。
    pub util_permille: u32,
    /// 利用率是否已知（区分 Unknown 与 0‰）。
    pub util_known: bool,
    /// 决策后的 epoch 内窗口位置。
    pub epoch_pos: u32,
    /// 决策后本 epoch 已用建议切换次数。
    pub switch_used_in_epoch: u32,
    /// 是否为关闭态收尾观测窗（不开启新窗、不动控制计数器）。
    pub close_flush: bool,
}

impl Default for DecisionRecord {
    fn default() -> Self {
        Self {
            seq: 0,
            win_index: 0,
            status: WindowStatus::Valid,
            action: SuggestedAction::Hold,
            reason: DecisionReason::HoldSteady,
            cur_idx: 0,
            q_suggested: 0,
            backlog_now: 0,
            win_arrivals: 0,
            win_pops: 0,
            enqueue_seq_lag: 0,
            util_permille: 0,
            util_known: false,
            epoch_pos: 0,
            switch_used_in_epoch: 0,
            close_flush: false,
        }
    }
}

impl DecisionRecord {
    /// 由本窗输入、决策与状态组装快照记录（`util_known` 显式区分利用率 Unknown）。
    pub(crate) fn from_window(
        seq: u64,
        win_index: u64,
        input: &WindowInputs,
        decision: &Decision,
        state: &ControllerState,
    ) -> Self {
        Self {
            seq,
            win_index,
            status: input.status,
            action: decision.action,
            reason: decision.reason,
            cur_idx: u16::try_from(state.cur_idx).unwrap_or(u16::MAX),
            q_suggested: decision.q_suggested,
            backlog_now: input.backlog_now,
            win_arrivals: input.win_arrivals,
            win_pops: input.win_pops,
            enqueue_seq_lag: input.enqueue_seq_lag,
            util_permille: input.util_permille.unwrap_or(0),
            util_known: input.util_permille.is_some(),
            epoch_pos: state.epoch_pos,
            switch_used_in_epoch: state.switch_used_in_epoch,
            close_flush: input.close_flush,
        }
    }
}

/// 固定预分配决策日志环（启动一次性分配；`push` 原地覆盖零堆分配）。
pub struct DecisionRing {
    pub(crate) buf: Vec<DecisionRecord>,
    pub(crate) head: usize,
    pub(crate) total_written: u64,
    pub(crate) dropped_log_count: u64,
    pub(crate) overflow_latched: bool,
}

impl DecisionRing {
    pub fn new(cap: usize) -> Self {
        Self {
            buf: vec![DecisionRecord::default(); cap],
            head: 0,
            total_written: 0,
            dropped_log_count: 0,
            overflow_latched: false,
        }
    }

    /// 覆盖最旧记录并推进写指针；`seq` 由环统一赋单调写入号（= 累加后的 `total_written`）。
    /// 计数器 checked_add 溢出时锁存内部溢出标志不 wrap。
    pub fn push(&mut self, mut rec: DecisionRecord) {
        if self.buf.is_empty() {
            return;
        }
        if self.total_written >= self.buf.len() as u64 {
            match self.dropped_log_count.checked_add(1) {
                Some(v) => self.dropped_log_count = v,
                None => self.overflow_latched = true,
            }
        }
        match self.total_written.checked_add(1) {
            Some(v) => self.total_written = v,
            None => self.overflow_latched = true,
        }
        rec.seq = self.total_written;
        self.buf[self.head] = rec;
        self.head = (self.head + 1) % self.buf.len();
    }

    /// 返回环内最新 `min(max_n, live)` 条记录，按写入顺序（序号 `seq`）从老到新排列。
    pub fn read_latest(&self, max_n: usize) -> Vec<DecisionRecord> {
        let cap = self.buf.len();
        if cap == 0 || max_n == 0 || self.total_written == 0 {
            return Vec::new();
        }
        let live = self
            .total_written
            .saturating_sub(self.dropped_log_count)
            .min(cap as u64) as usize;
        let n = max_n.min(live);
        if n == 0 {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(n);
        let start = (self.head + cap - n) % cap;
        for i in 0..n {
            out.push(self.buf[(start + i) % cap]);
        }
        out
    }

    pub fn log_stats(&self) -> (u64, u64) {
        (self.total_written, self.dropped_log_count)
    }
}

/// `Executor::adaptive_policy_snapshot` 返回的只读 Copy 快照（V4.0 §5.6）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdaptivePolicySnapshot {
    /// 当前 shadow 建议档位下标（未配置策略时为 0）。
    pub cur_idx: usize,
    /// 当前建议的批次大小（未配置策略时为 0）。
    pub q_suggested: u32,
    /// 当前自适应模式（`Observing` / `FallbackLatched`）。
    pub mode_state: AdaptiveModeState,
    /// 触发 Fallback 的首因（未锁存为 `None`；永不覆盖首因）。
    pub first_fallback_reason: Option<FallbackReason>,
    /// 剩余建议冷却窗口数。
    pub cooldown_left: u32,
    /// 本翻滚 epoch 已用建议切换次数。
    pub switch_used_in_epoch: u32,
    /// 积分账本是否已失效锁存（一旦 `true` 生命周期内不复位）。
    pub util_invalid: bool,
    /// 当前连续 Up 信号窗口计数。
    pub up_streak: u32,
    /// 当前连续 Down 信号窗口计数。
    pub down_streak: u32,
    /// 当前 epoch 内窗口位置。
    pub epoch_pos: u32,
}

impl Default for AdaptivePolicySnapshot {
    fn default() -> Self {
        Self {
            cur_idx: 0,
            q_suggested: 0,
            mode_state: AdaptiveModeState::Observing,
            first_fallback_reason: None,
            cooldown_left: 0,
            switch_used_in_epoch: 0,
            util_invalid: false,
            up_streak: 0,
            down_streak: 0,
            epoch_pos: 0,
        }
    }
}

/// ADP-A shadow 执行器内运行态（仅 `adp.is_some()` 时存在，随 `SchedState` 在 `sched_mu` 下访问）。
pub(crate) struct AdaptiveState {
    pub(crate) policy: TieredBasinAdaptivePolicy,
    pub(crate) ledger: WorkerTimeLedger,
    pub(crate) controller: ControllerState,
    pub(crate) ring: DecisionRing,
    pub(crate) win_open_at: Instant,
    pub(crate) win_arrivals: u64,
    pub(crate) win_pops: u64,
    pub(crate) win_index: u64,
    pub(crate) win_start_backlog: u64,
    pub(crate) win_first_seq: Option<u64>,
    pub(crate) win_last_seq: u64,
    pub(crate) pops_since_window_check: u32,
    pub(crate) close_flushed: bool,
}

impl AdaptiveState {
    /// 构造 shadow 账本；调用方须已持有 `sched_mu` 并只读一次 `now` 传入。
    pub(crate) fn new(
        now: Instant,
        policy: TieredBasinAdaptivePolicy,
        initial_backlog: u64,
    ) -> Self {
        let ring = DecisionRing::new(policy.ring_cap);
        Self {
            policy,
            ledger: WorkerTimeLedger::new(now),
            controller: ControllerState::new(0),
            ring,
            win_open_at: now,
            win_arrivals: 0,
            win_pops: 0,
            win_index: 1,
            win_start_backlog: initial_backlog,
            win_first_seq: None,
            win_last_seq: 0,
            pops_since_window_check: 0,
            close_flushed: false,
        }
    }

    pub(crate) fn snapshot(&self) -> AdaptivePolicySnapshot {
        let q_suggested = self
            .policy
            .q_ladder
            .get(self.controller.cur_idx)
            .copied()
            .or_else(|| self.policy.q_ladder.last().copied())
            .unwrap_or(0);
        AdaptivePolicySnapshot {
            cur_idx: self.controller.cur_idx,
            q_suggested,
            mode_state: self.controller.mode_state,
            first_fallback_reason: self.controller.first_fallback_reason,
            cooldown_left: self.controller.cooldown_left,
            switch_used_in_epoch: self.controller.switch_used_in_epoch,
            util_invalid: self.ledger.util_invalid,
            up_streak: self.controller.up_streak,
            down_streak: self.controller.down_streak,
            epoch_pos: self.controller.epoch_pos,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::AdaptiveConfigError;
    use super::*;
    use std::time::{Duration, Instant};

    fn base_policy(q_base: u32) -> TieredBasinAdaptivePolicy {
        TieredBasinAdaptivePolicy {
            q_ladder: vec![q_base, q_base * 2, q_base * 4],
            window_ns: 1_000_000_000,
            min_samples: 4,
            rise_backlog_permille: 600,
            down_backlog_permille: 200,
            min_idle_ratio_permille: 800,
            rise_streak: 2,
            down_streak: 2,
            cooldown_windows: 0,
            switch_budget_per_epoch: 4,
            epoch_windows: 16,
            ring_cap: 16,
        }
    }

    fn assert_invalid(res: Result<(), AdaptiveConfigError>) {
        match res {
            Err(AdaptiveConfigError::Invalid(msg)) => {
                assert!(!msg.is_empty(), "Invalid reason must be non-empty");
            }
            other => panic!("expected AdaptiveConfigError::Invalid, got {other:?}"),
        }
    }

    // T-26
    #[test]
    fn adp_validate_rejects_legacy_nonsticky_and_uncapped_fairness() {
        use AdaptiveConfigError as E;
        let cfg = base_policy(4);
        assert_eq!(cfg.validate(4, false, true, Some(8)), Ok(()));
        assert_eq!(
            cfg.validate(4, true, true, Some(8)),
            Err(E::ConflictWithLegacy)
        );
        assert_eq!(
            cfg.validate(4, false, false, Some(8)),
            Err(E::RequiresBoundedSticky)
        );
        assert_eq!(
            cfg.validate(4, false, true, None),
            Err(E::RequiresFairnessCap)
        );
        assert_eq!(
            cfg.validate(4, false, true, Some(0)),
            Err(E::RequiresFairnessCap)
        );
        // 三类互斥优先级高于字段数值域。
        let mut bad = cfg.clone();
        bad.min_samples = 0;
        assert_eq!(
            bad.validate(4, true, false, None),
            Err(E::ConflictWithLegacy)
        );
        assert_eq!(
            bad.validate(4, false, false, None),
            Err(E::RequiresBoundedSticky)
        );
        assert_eq!(
            bad.validate(4, false, true, None),
            Err(E::RequiresFairnessCap)
        );
    }

    // T-27
    #[test]
    fn adp_validate_checks_ladder_streak_thresholds_and_ring_bounds() {
        let cfg = base_policy(4);

        let mut c = cfg.clone();
        c.q_ladder = vec![];
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.q_ladder = vec![4, 8, 8];
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.q_ladder = vec![4, 16, 8];
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.q_ladder = vec![8, 16, 32];
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.q_ladder = vec![4, 257]; // q_base * 64 = 256
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.q_ladder = vec![u32::MAX];
        assert_invalid(c.validate(u32::MAX, false, true, Some(1))); // checked_mul(64) 溢出

        let mut c = cfg.clone();
        c.down_backlog_permille = 600; // >= rise 600 滞回倒置
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.rise_backlog_permille = 1001;
        c.down_backlog_permille = 1000;
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.min_idle_ratio_permille = 1001;
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.window_ns = 0;
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.min_samples = 0;
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.rise_streak = 0;
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.down_streak = 0;
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.switch_budget_per_epoch = 0;
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.epoch_windows = 0;
        assert_invalid(c.validate(4, false, true, Some(1)));

        let mut c = cfg.clone();
        c.ring_cap = 0;
        assert_invalid(c.validate(4, false, true, Some(1)));
        let mut c = cfg.clone();
        c.ring_cap = 65_537;
        assert_invalid(c.validate(4, false, true, Some(1)));

        for ok_cap in [1usize, 65_536] {
            let mut c = cfg.clone();
            c.ring_cap = ok_cap;
            c.cooldown_windows = 0; // cooldown_windows 允许为 0
            assert_eq!(c.validate(4, false, true, Some(1)), Ok(()));
        }
        assert!(!format!("{:?}", cfg).is_empty()); // Clone + Debug + Eq 契约
        let cloned = cfg.clone();
        assert_eq!(cfg, cloned);
    }

    // T-28
    // 变异判别说明：若实现把 dt.checked_mul(live)/busy 换成 saturating_mul，或把
    // live_ns_total/busy_ns_total.checked_add 换成 saturating_add，本测试下列溢出断言必然变红。
    #[test]
    fn adp_ledger_checked_mul_and_add_overflow_latch_unknown() {
        let t0 = Instant::now();
        // dt_ns = 1e21 ns（1e12 s，远小于 Windows QPC 计数可表示上限，t0 + dt 不溢出）。
        let dur = Duration::from_secs(1_000_000_000_000);
        let dt_ns = dur.as_nanos();
        // 取恰好越过 u128::MAX / dt_ns 的 worker 数（纯值参数，不创建真实线程）。
        let overflow_live = usize::try_from(u128::MAX / dt_ns + 1).expect("fits u64/usize");

        // 1. dt * live 溢出（同时把 busy=live 覆盖 dt * busy 组合溢出入口）
        let mut ledger = WorkerTimeLedger::new(t0);
        assert!(!ledger.settle(t0 + dur, overflow_live, overflow_live));
        assert!(ledger.util_invalid);
        assert_eq!(
            ledger.live_ns_total, 0,
            "失败结算不得部分提交 live_ns_total"
        );
        assert_eq!(ledger.busy_ns_total, 0);
        // 后续窗口即使给正常参数也恒 Unknown（生命周期锁存）
        assert!(!ledger.settle(t0 + dur * 2, 4, 2));
        assert_eq!(ledger.util_permille(), None);
        assert!(ledger.util_invalid);

        // 2. dt * busy 入口在 busy <= live 合法约束下的最坏情形同样锁存（不 wrap）
        let mut ledger_b = WorkerTimeLedger::new(t0);
        assert!(!ledger_b.settle(t0 + dur, overflow_live, overflow_live - 1));
        assert!(ledger_b.util_invalid);
        assert_eq!(ledger_b.util_permille(), None);

        // 3. live_ns_total 累加溢出：小 dt 乘法本身不溢出，但累加越过 u128::MAX
        let mut ledger_c = WorkerTimeLedger::new(t0);
        ledger_c.live_ns_total = u128::MAX - 10;
        assert!(!ledger_c.settle(t0 + Duration::from_secs(10), 4, 2));
        assert!(ledger_c.util_invalid);
        assert_eq!(
            ledger_c.live_ns_total,
            u128::MAX - 10,
            "溢出后原累计值保持不变"
        );
        assert_eq!(ledger_c.util_permille(), None);

        // 4. busy_ns_total 累加溢出独立分支
        let mut ledger_d = WorkerTimeLedger::new(t0);
        ledger_d.busy_ns_total = u128::MAX - 5;
        assert!(!ledger_d.settle(t0 + Duration::from_secs(10), 4, 4));
        assert!(ledger_d.util_invalid);
        assert_eq!(ledger_d.busy_ns_total, u128::MAX - 5);
        assert_eq!(ledger_d.util_permille(), None);

        // 5. 正面对照：正常区间不误报（证明上面断言具备鉴别力）
        let mut ok = WorkerTimeLedger::new(t0);
        assert!(ok.settle(t0 + Duration::from_secs(1), 4, 3));
        assert_eq!(ok.util_permille(), Some(750));
    }

    // T-29
    #[test]
    fn adp_ledger_baseline_inversion_rollback_and_busy_gt_live() {
        let t0 = Instant::now();

        // 时钟回拨：now < last_settle_at
        let mut l = WorkerTimeLedger::new(t0);
        assert!(l.settle(t0 + Duration::from_secs(10), 4, 2));
        assert!(!l.settle(t0 + Duration::from_secs(5), 4, 2));
        assert!(l.util_invalid);
        assert_eq!(l.util_permille(), None);

        // busy > live
        let mut l = WorkerTimeLedger::new(t0);
        assert!(!l.settle(t0 + Duration::from_secs(1), 2, 3));
        assert!(l.util_invalid);
        assert_eq!(l.util_permille(), None);

        // wl checked_sub 基线倒挂（util_permille 内锁存）
        let mut l = WorkerTimeLedger::new(t0);
        l.live_ns_total = 500;
        l.win_start_live_ns = 1000;
        l.busy_ns_total = 100;
        assert_eq!(l.util_permille(), None);
        assert!(l.util_invalid);

        // settle 内的基线倒挂防护（新累加值仍低于窗口起点基线）
        let mut l = WorkerTimeLedger::new(t0);
        l.win_start_live_ns = 10_000_000_000;
        assert!(!l.settle(t0 + Duration::from_secs(1), 1, 1));
        assert!(l.util_invalid);

        // wb checked_sub 基线倒挂
        let mut l = WorkerTimeLedger::new(t0);
        l.live_ns_total = 10_000;
        l.win_start_live_ns = 0;
        l.busy_ns_total = 200;
        l.win_start_busy_ns = 500;
        assert_eq!(l.util_permille(), None);
        assert!(l.util_invalid);

        // 窗口内 wb > wl 不变式破坏锁存
        let mut l = WorkerTimeLedger::new(t0);
        l.live_ns_total = 100;
        l.busy_ns_total = 150;
        assert_eq!(l.util_permille(), None);
        assert!(l.util_invalid);

        // wl == 0 分母为 0 返回 None（Unknown）但不锁存
        let mut l = WorkerTimeLedger::new(t0);
        l.live_ns_total = 777;
        l.win_start_live_ns = 777;
        l.busy_ns_total = 111;
        l.win_start_busy_ns = 111;
        assert_eq!(l.util_permille(), None);
        assert!(
            !l.util_invalid,
            "wl == 0 只是利用率 Unknown，不得锁存 util_invalid"
        );
    }

    // T-30
    #[test]
    fn adp_ledger_window_baseline_rolls_and_ratio_overflow_safe() {
        let t0 = Instant::now();
        let mut l = WorkerTimeLedger::new(t0);

        // 窗口 1：4 个 worker 全部忙碌 100ms
        let w1_end = t0 + Duration::from_millis(100);
        assert!(l.settle(w1_end, 4, 4));
        assert_eq!(l.util_permille(), Some(1000));

        // 窗口 1 闭合第 4 步：滚动积分基线
        l.roll_window_baseline();
        assert_eq!(l.win_start_live_ns, l.live_ns_total);
        assert_eq!(l.win_start_busy_ns, l.busy_ns_total);

        // 窗口 2：4 个 worker 全部空闲 100ms ⇒ 本窗利用率 ≈0‰，而非历史均值 500‰
        let w2_end = t0 + Duration::from_millis(200);
        assert!(l.settle(w2_end, 4, 0));
        assert_eq!(
            l.util_permille(),
            Some(0),
            "基线必须真正滚动，窗口 2 反映本窗空闲"
        );
        assert!(!l.util_invalid);

        // 比例 checked_mul(1000) 溢出分支：wl = wb = u128::MAX，wb <= wl 通过但 wb*1000 溢出
        let mut l2 = WorkerTimeLedger::new(t0);
        l2.live_ns_total = u128::MAX;
        l2.busy_ns_total = u128::MAX;
        assert_eq!(l2.util_permille(), None);
        assert!(l2.util_invalid, "比例乘法溢出必须锁存 util_invalid");
        assert_eq!(l2.util_permille(), None, "锁存后恒 Unknown");
    }

    // T-31
    #[test]
    fn adp_window_sparse_zero_pop_can_down_and_min_samples_only_gates_up() {
        let mut cfg = base_policy(4);
        cfg.min_samples = 5;
        cfg.down_streak = 2;
        cfg.rise_streak = 1;

        // 1. Sparse 0-pop 空窗：低积压 + 高空闲，正常累计 down_streak 并触发 Lower
        let mut state = ControllerState::new(2); // q_ladder = [4, 8, 16]
        let down_in = WindowInputs {
            status: WindowStatus::Sparse,
            win_pops: 0,
            win_arrivals: 0,
            backlog_now: 0,
            backlog_level_permille: 100, // <= down 200
            net_trend: NetTrend::Flat,
            util_permille: Some(10), // 空闲 99% >= min_idle_ratio 800
            ..WindowInputs::default()
        };
        let d1 = evaluate_window(&down_in, &mut state, &cfg);
        assert_eq!(
            (d1.action, d1.reason),
            (SuggestedAction::Hold, DecisionReason::DownStreakPending)
        );
        assert_eq!(state.down_streak, 1);
        let d2 = evaluate_window(&down_in, &mut state, &cfg);
        assert_eq!(
            (d2.action, d2.reason),
            (SuggestedAction::Lower, DecisionReason::DownHysteresisMet)
        );
        assert_eq!(state.cur_idx, 1);
        assert_eq!(d2.q_suggested, 8);

        // 2a. Up 被 min_samples 阻断：status 人为给 Valid，仅 win_pops < min_samples（隔离 samples_ok 条件）
        let up_inputs_low_pops = WindowInputs {
            status: WindowStatus::Valid,
            win_pops: u64::from(cfg.min_samples - 1),
            win_arrivals: u64::from(cfg.min_samples - 1),
            backlog_now: 80,
            backlog_level_permille: 800, // >= rise 600
            net_trend: NetTrend::Growing { permille: 200 },
            util_permille: Some(900), // >= 500
            ..WindowInputs::default()
        };
        let mut s = ControllerState::new(0);
        for _ in 0..4 {
            let d = evaluate_window(&up_inputs_low_pops, &mut s, &cfg);
            assert_eq!(
                (d.action, d.reason),
                (SuggestedAction::Hold, DecisionReason::HoldSteady)
            );
            assert_eq!(s.up_streak, 0);
            assert_eq!(s.cur_idx, 0);
        }

        // 2b. 样本数达标后同一 Up 信号立即推动（rise_streak = 1）
        let up_ready = WindowInputs {
            win_pops: u64::from(cfg.min_samples),
            win_arrivals: u64::from(cfg.min_samples),
            ..up_inputs_low_pops
        };
        let d = evaluate_window(&up_ready, &mut s, &cfg);
        assert_eq!(
            (d.action, d.reason),
            (SuggestedAction::Raise, DecisionReason::UpHysteresisMet)
        );
        assert_eq!(s.cur_idx, 1);
        assert_eq!(d.q_suggested, 8);
    }

    // T-32
    #[test]
    fn adp_down_requires_low_backlog_high_net_backlog_flat_or_growing_never_downs() {
        let mut cfg = base_policy(4);
        cfg.down_streak = 1; // 最容易触发 Down 的激进配置
        cfg.min_idle_ratio_permille = 0; // 任何已知利用率都满足 idle_ok

        for trend in [
            NetTrend::Flat,
            NetTrend::Growing { permille: 50 },
            NetTrend::Shrinking { permille: 50 },
        ] {
            let mut s = ControllerState::new(1);
            let high_bl = WindowInputs {
                status: WindowStatus::Valid,
                backlog_level_permille: 800, // 高积压 > down 200
                net_trend: trend,
                util_permille: Some(0), // 100% 空闲仍不足以在高压水位 Down
                win_arrivals: 30,
                win_pops: 30,
                ..WindowInputs::default()
            };
            let d = evaluate_window(&high_bl, &mut s, &cfg);
            assert_ne!(
                d.action,
                SuggestedAction::Lower,
                "高积压绝不 Down, trend={trend:?}"
            );
            assert_eq!(
                (d.action, d.reason),
                (SuggestedAction::Hold, DecisionReason::HoldSteady)
            );
            assert_eq!(s.cur_idx, 1);
            assert_eq!(s.down_streak, 0);
        }

        // 积压守恒：backlog_end == backlog_start + arrivals - pops（有符号差校验净增与净减两向）
        for (start, arrivals, pops, end) in [(100u64, 30u64, 20u64, 110u64), (100, 10, 40, 70)] {
            let backlog_end = start + arrivals - pops;
            assert_eq!(backlog_end, end);
            let signed_net = i128::from(arrivals) - i128::from(pops);
            assert_eq!(i128::from(end), i128::from(start) + signed_net);
        }

        // 正面对照：低积压 + 高空闲时 Flat 趋势正常 Down（证明上面非全局禁 Down）
        let mut s = ControllerState::new(1);
        let low_bl = WindowInputs {
            backlog_level_permille: 100,
            net_trend: NetTrend::Flat,
            ..WindowInputs::default()
        };
        let d = evaluate_window(&low_bl, &mut s, &cfg);
        assert_eq!(
            (d.action, d.reason),
            (SuggestedAction::Lower, DecisionReason::DownHysteresisMet)
        );
    }

    // T-33
    #[test]
    fn adp_stale_and_coalesced_do_not_advance_streak_and_seq_lag_diagnostic_only() {
        let mut cfg = base_policy(4);
        cfg.epoch_windows = 3;

        for status in [WindowStatus::Coalesced, WindowStatus::Stale] {
            let mut s = ControllerState {
                cur_idx: 1,
                up_streak: 1,
                down_streak: 2,
                cooldown_left: 2,
                epoch_pos: 0,
                switch_used_in_epoch: 1,
                mode_state: AdaptiveModeState::Observing,
                first_fallback_reason: None,
            };
            let input = WindowInputs {
                status,
                util_permille: None, // Unknown 绝不当作空闲 Down
                ..WindowInputs::default()
            };
            let d = evaluate_window(&input, &mut s, &cfg);
            assert_eq!(
                (d.action, d.reason),
                (SuggestedAction::Hold, DecisionReason::CoalescedWindow)
            );
            assert_eq!(s.up_streak, 1, "中性跳过不清不增 up_streak");
            assert_eq!(s.down_streak, 2, "中性跳过不清不增 down_streak");
            assert_eq!(s.cooldown_left, 2, "序 3 不动 cooldown_left");
            assert_eq!(s.epoch_pos, 1, "序 3 推进一次 epoch_pos 保持时间节律");
            assert_eq!(s.switch_used_in_epoch, 1);
            assert_eq!(s.mode_state, AdaptiveModeState::Observing);

            // 时间节律继续推进：第 2 次 epoch_pos=2，第 3 次翻滚归 0 且清 epoch 内已用切换预算
            evaluate_window(&input, &mut s, &cfg);
            assert_eq!(s.epoch_pos, 2);
            evaluate_window(&input, &mut s, &cfg);
            assert_eq!(s.epoch_pos, 0);
            assert_eq!(s.switch_used_in_epoch, 0);
            assert_eq!(s.up_streak, 1);
            assert_eq!(s.down_streak, 2);
            assert_eq!(s.cooldown_left, 2);
        }

        // util_invalid = true 的 Stale 不属中性跳过，触发 EnterFallback 锁存
        let mut s = ControllerState::new(0);
        let stale_invalid = WindowInputs {
            status: WindowStatus::Stale,
            util_invalid: true,
            util_permille: None,
            ..WindowInputs::default()
        };
        let d = evaluate_window(&stale_invalid, &mut s, &cfg);
        assert_eq!(
            (d.action, d.reason),
            (SuggestedAction::Hold, DecisionReason::EnterFallback)
        );
        assert_eq!(s.mode_state, AdaptiveModeState::FallbackLatched);
        assert_eq!(s.first_fallback_reason, Some(FallbackReason::LedgerInvalid));

        // close_flush 收尾窗：不动计数器、不推进 epoch、不锁存
        let mut s = ControllerState::new(1);
        let flush = WindowInputs {
            close_flush: true,
            ..WindowInputs::default()
        };
        let d = evaluate_window(&flush, &mut s, &cfg);
        assert_eq!(
            (d.action, d.reason),
            (SuggestedAction::Hold, DecisionReason::CloseFlush)
        );
        assert_eq!(s.epoch_pos, 0);
        assert_eq!(s.cur_idx, 1);
        assert_eq!(s.mode_state, AdaptiveModeState::Observing);

        // enqueue_seq_lag 任意大（含 u64::MAX）只写诊断字段，不触发 Fallback、不影响决策
        let mut s = ControllerState::new(1);
        let huge_lag = WindowInputs {
            enqueue_seq_lag: u64::MAX,
            ..WindowInputs::default()
        };
        let d = evaluate_window(&huge_lag, &mut s, &cfg);
        assert_eq!(s.mode_state, AdaptiveModeState::Observing);
        assert_eq!(s.first_fallback_reason, None);
        let rec = DecisionRecord::from_window(1, 1, &huge_lag, &d, &s);
        assert_eq!(rec.enqueue_seq_lag, u64::MAX);
        assert_eq!(s.mode_state, AdaptiveModeState::Observing);

        // next_enqueue_seq < u64::MAX 不触发 SeqSaturated；== u64::MAX 锁存首因并永久 Hold
        let mut s = ControllerState::new(0);
        latch_fallback_from_signals(&mut s, u64::MAX - 1, false, false);
        assert_eq!(s.mode_state, AdaptiveModeState::Observing);

        latch_fallback_from_signals(&mut s, u64::MAX, false, false);
        assert_eq!(s.mode_state, AdaptiveModeState::FallbackLatched);
        assert_eq!(s.first_fallback_reason, Some(FallbackReason::SeqSaturated));

        // 锁存后后续信号不覆盖首因；evaluate_window 走序 0 不改计数器
        let epoch_before = s.epoch_pos;
        latch_fallback_from_signals(&mut s, u64::MAX, true, true);
        assert_eq!(s.first_fallback_reason, Some(FallbackReason::SeqSaturated));
        let d = evaluate_window(&WindowInputs::default(), &mut s, &cfg);
        assert_eq!(
            (d.action, d.reason),
            (SuggestedAction::Hold, DecisionReason::FallbackLatched)
        );
        assert_eq!(s.epoch_pos, epoch_before, "序 0 不推进 epoch_pos");

        // 窗口计数 checked_add 溢出 → CounterOverflow 锁存且不 wrap 原计数器
        let mut s = ControllerState::new(0);
        let mut arrivals = u64::MAX - 1;
        assert!(checked_add_window_count(&mut s, &mut arrivals, 1));
        assert_eq!(arrivals, u64::MAX);
        assert_eq!(s.mode_state, AdaptiveModeState::Observing);
        assert!(!checked_add_window_count(&mut s, &mut arrivals, 1));
        assert_eq!(arrivals, u64::MAX, "溢出不得回绕成 0");
        assert_eq!(s.mode_state, AdaptiveModeState::FallbackLatched);
        assert_eq!(
            s.first_fallback_reason,
            Some(FallbackReason::CounterOverflow)
        );
    }

    // T-34
    #[test]
    fn adp_hysteresis_cooldown_epoch_budget_and_ring_wrap_deterministic() {
        let mut cfg = base_policy(4);
        cfg.q_ladder = vec![4, 8, 16, 32]; // 四档，避免测预算时顶到阶梯上限
        cfg.min_samples = 2;
        cfg.rise_streak = 3;
        cfg.down_streak = 2;
        cfg.cooldown_windows = 2;
        cfg.switch_budget_per_epoch = 2;
        cfg.epoch_windows = 100;

        let up_in = WindowInputs {
            status: WindowStatus::Valid,
            win_pops: 10,
            win_arrivals: 12,
            backlog_now: 80,
            backlog_level_permille: 800,
            net_trend: NetTrend::Growing { permille: 200 },
            util_permille: Some(900),
            ..WindowInputs::default()
        };
        let mut s = ControllerState::new(0);

        // 双阈值防抖：rise_streak = 3 前两次只 pending
        for expected_streak in 1..=2u32 {
            let d = evaluate_window(&up_in, &mut s, &cfg);
            assert_eq!(
                (d.action, d.reason),
                (SuggestedAction::Hold, DecisionReason::UpStreakPending)
            );
            assert_eq!(s.up_streak, expected_streak);
            assert_eq!(s.cur_idx, 0);
        }
        // 第 3 次命中 Raise 到 idx=1，进入冷却 2 窗
        let d = evaluate_window(&up_in, &mut s, &cfg);
        assert_eq!(
            (d.action, d.reason),
            (SuggestedAction::Raise, DecisionReason::UpHysteresisMet)
        );
        assert_eq!((s.cur_idx, d.q_suggested), (1, 8));
        assert_eq!(s.cooldown_left, 2);
        assert_eq!(s.switch_used_in_epoch, 1);

        // 冷却窗：即使 Up 信号持续也只返回 InCooldown 且不推 streak
        for left in [1u32, 0u32] {
            let d = evaluate_window(&up_in, &mut s, &cfg);
            assert_eq!(
                (d.action, d.reason),
                (SuggestedAction::Hold, DecisionReason::InCooldown)
            );
            assert_eq!(s.cooldown_left, left);
            assert_eq!(s.up_streak, 0);
        }

        // 再次攒满 streak Raise 到 idx=2，用完全部 switch_budget_per_epoch = 2
        for expected in [
            (SuggestedAction::Hold, DecisionReason::UpStreakPending),
            (SuggestedAction::Hold, DecisionReason::UpStreakPending),
            (SuggestedAction::Raise, DecisionReason::UpHysteresisMet),
        ] {
            let d = evaluate_window(&up_in, &mut s, &cfg);
            assert_eq!((d.action, d.reason), expected);
        }
        assert_eq!(s.cur_idx, 2);
        assert_eq!(s.switch_used_in_epoch, 2);

        // 消耗冷却但预算仍耗尽：此时 epoch_windows = 100 不会翻滚清预算
        for _ in 0..2 {
            evaluate_window(&up_in, &mut s, &cfg);
        }
        assert_eq!(s.cooldown_left, 0);
        let mut saw_budget_exhausted = false;
        for _ in 0..3 {
            let d = evaluate_window(&up_in, &mut s, &cfg);
            if d.reason == DecisionReason::EpochSwitchBudgetExhausted {
                saw_budget_exhausted = true;
                assert_eq!(d.action, SuggestedAction::Hold);
                assert_eq!(s.cur_idx, 2, "预算耗尽游标不变");
                assert_eq!(s.cooldown_left, 0);
            }
        }
        assert!(
            saw_budget_exhausted,
            "切换预算耗尽必须返回 EpochSwitchBudgetExhausted"
        );

        // Down 方向同样受预算门控（预算仍 2/2 耗尽）
        let down_in = WindowInputs {
            backlog_level_permille: 50,
            util_permille: Some(10),
            ..WindowInputs::default()
        };
        let mut budget_blocked_down = false;
        for _ in 0..4 {
            let d = evaluate_window(&down_in, &mut s, &cfg);
            if d.reason == DecisionReason::EpochSwitchBudgetExhausted {
                budget_blocked_down = true;
                assert_eq!(d.action, SuggestedAction::Hold);
                assert_eq!(s.cooldown_left, 0);
            }
        }
        assert!(
            budget_blocked_down,
            "Down 预算耗尽返回 EpochSwitchBudgetExhausted"
        );
        assert_eq!(s.cur_idx, 2);

        // 翻滚 epoch 后预算清零恢复可切换
        let mut s_roll = ControllerState::new(0);
        s_roll.switch_used_in_epoch = cfg.switch_budget_per_epoch;
        s_roll.epoch_pos = cfg.epoch_windows - 1;
        let d = evaluate_window(&WindowInputs::default(), &mut s_roll, &cfg); // HoldSteady 触发 advance_epoch_pos
        assert_eq!(
            (d.action, d.reason),
            (SuggestedAction::Hold, DecisionReason::HoldSteady)
        );
        assert_eq!(s_roll.epoch_pos, 0);
        assert_eq!(s_roll.switch_used_in_epoch, 0);

        // DecisionRing 环满只覆盖最旧，dropped_log_count/total_written 精确
        let mut ring = DecisionRing::new(4);
        assert_eq!(ring.buf.len(), 4, "启动一次性预分配固定容量");
        for i in 0..6u64 {
            ring.push(DecisionRecord {
                win_index: i,
                ..DecisionRecord::default()
            });
        }
        assert_eq!(ring.log_stats(), (6, 2));
        assert_eq!(ring.total_written - ring.dropped_log_count, 4);
        let latest = ring.read_latest(10);
        assert_eq!(latest.len(), 4);
        assert_eq!(
            latest.iter().map(|r| r.win_index).collect::<Vec<_>>(),
            vec![2, 3, 4, 5]
        );

        // max_n 截最新 N 条且仍按 seq 从老到新
        let last2 = ring.read_latest(2);
        assert_eq!(
            last2.iter().map(|r| r.win_index).collect::<Vec<_>>(),
            vec![4, 5]
        );
        assert!(last2[0].seq < last2[1].seq);
        assert!(ring.read_latest(0).is_empty());
        for r in latest {
            assert!(r.seq >= 2);
        }

        for i in 6..10u64 {
            ring.push(DecisionRecord {
                win_index: i,
                ..DecisionRecord::default()
            });
        }
        assert_eq!(ring.log_stats(), (10, 6));
        assert_eq!(ring.total_written - ring.dropped_log_count, 4);
        assert_eq!(
            ring.read_latest(usize::MAX)
                .iter()
                .map(|r| r.win_index)
                .collect::<Vec<_>>(),
            vec![6, 7, 8, 9]
        );

        // 计数器 checked 溢出保护：预置近上限 total_written / dropped_log_count 不 wrap
        let mut ring_ov = DecisionRing::new(2);
        ring_ov.total_written = u64::MAX;
        ring_ov.dropped_log_count = u64::MAX;
        ring_ov.push(DecisionRecord::default());
        assert_eq!(ring_ov.total_written, u64::MAX);
        assert_eq!(ring_ov.dropped_log_count, u64::MAX);
        assert!(ring_ov.overflow_latched);

        // 确定性重放：同一 (input, state, cfg) 序列两次运行的 Decision 与日志逐项位级一致
        let script = build_replay_script(&cfg);
        let run = || {
            let mut st = ControllerState::new(1);
            let mut rg = DecisionRing::new(7);
            let mut decisions = Vec::with_capacity(script.len());
            for (idx, input) in script.iter().enumerate() {
                let dec = evaluate_window(input, &mut st, &cfg);
                decisions.push(dec);
                let rec = DecisionRecord::from_window(idx as u64, idx as u64, input, &dec, &st);
                rg.push(rec);
            }
            (decisions, rg.read_latest(usize::MAX), rg.log_stats(), st)
        };
        let a = run();
        let b = run();
        assert_eq!(a, b, "相同输入序列重放必须逐项一致");
    }

    fn build_replay_script(cfg: &TieredBasinAdaptivePolicy) -> Vec<WindowInputs> {
        let mut out = Vec::with_capacity(80);
        for i in 0..80u32 {
            let status = match i % 11 {
                7 => WindowStatus::Coalesced,
                8 => WindowStatus::Stale,
                9 if cfg.min_samples > 0 => WindowStatus::Sparse,
                _ => WindowStatus::Valid,
            };
            let (level, trend, util) = match i % 5 {
                0 | 1 => (800, NetTrend::Growing { permille: 120 }, Some(900)),
                2 => (80, NetTrend::Shrinking { permille: 100 }, Some(30)),
                3 => (400, NetTrend::Flat, Some(600)),
                _ => (90, NetTrend::Flat, None),
            };
            out.push(WindowInputs {
                status,
                win_pops: if i % 9 == 0 { 0 } else { 10 },
                win_arrivals: 10 + u64::from(i % 4),
                backlog_now: u64::from(i % 100),
                backlog_level_permille: level,
                net_trend: trend,
                util_permille: util,
                close_flush: i == 77,
                clock_rollback: i == 74,
                util_invalid: false,
                enqueue_seq_lag: u64::from(i) * 1_000_000,
            });
        }
        out
    }

    // T-35
    #[test]
    fn adp_size_of_layout_recorded() {
        let ledger_size = std::mem::size_of::<WorkerTimeLedger>();
        let record_size = std::mem::size_of::<DecisionRecord>();
        println!("size_of::<WorkerTimeLedger>() = {ledger_size}");
        println!("size_of::<DecisionRecord>() = {record_size}");
        assert!(ledger_size > 0);
        assert!(record_size > 0);
    }
}
