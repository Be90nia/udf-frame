//! ADP-B 主动粘滞调节纯决策核心（吸收 BBRPlusV3 参考相位冻结、真连续计数 MLFQ、
//! 所有权令牌试次与红线回底机制）。
//!
//! 本模块纯 `std`、零 `tokio` 依赖；`evaluate_q_window` 只做整数/u128 运算，不读时钟、
//! 不做 IO、不分配堆内存。只在 `sched_mu` 锁内由窗口闭合路径单写者调用。

use super::AdaptiveConfigError;
use super::adaptive::WindowStatus;

/// ADP-B 主动粘滞调节配置（opt-in，默认不开启；批次阶梯首项为安全底 `q_base`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdaptiveQControlConfig {
    /// 严格递增批次阶梯，首项 `q_ladder[0]` 必须等于 builder 的 `max_batch_q`（安全公平底 `q_base`），长度 `2..=16`。
    pub q_ladder: Vec<u32>,
    /// 观测窗口时长（纳秒，`> 0`；仅开 ADP-B 时驱动窗口闭合定时器）。
    pub window_ns: u64,
    /// 窗口判定为 `Valid` 所需的最小 pop 样本数（`>= 1`）。
    pub min_samples: u32,
    /// 连续压力窗口数阈值（`>= 1`），达到后 CoDel 风格单步降档。
    pub persist_down: u32,
    /// 连续零服务红线窗口数阈值（`>= 1`），达到后立即剥夺试次并回 `q_base`。
    pub redline_windows: u32,
    /// 降档/回滚/红线后的有效窗冷却数（递减只在 `Valid` 窗发生）。
    pub cooldown_valid_windows: u32,
    /// 两次降档/试次之间的最小有效窗驻留数。
    pub min_dwell_valid_windows: u32,
    /// 试次所需的有效验证窗数（`>= 2`）。
    pub trial_valid_windows: u32,
    /// 试次 Commit 后下一次探测的基础间隔有效窗数（退避基数）。
    pub probe_gap_base_windows: u32,
    /// 试次 Commit 后额外随机间隔窗口数上界（`0..=jitter` 均匀抽取）。
    pub probe_gap_jitter_windows: u32,
    /// 每个 epoch 的试次切换预算（`>= 2`；每次启动预留升+回 2 次预算）。
    pub switch_budget_per_epoch: u32,
    /// 预算重置的翻滚 epoch 长度（`>= 1` 个有效窗）。
    pub epoch_valid_windows: u32,
    /// 压力判定中活跃类的最低公平吞吐占比千分比（`0..=1000`）。
    pub pressure_fair_ratio_permille: u32,
    /// q 绑定门：窗口换盆率（换盆次数 / pop 数千分比）下限（`0..=1000`），低于则不启动探测。
    pub q_bind_switch_permille_min: u32,
    /// 确定性 xorshift64 PRNG 种子（`0` 自动替换为非零默认种子）。
    pub seed: u64,
}

impl AdaptiveQControlConfig {
    /// 用冻结的预注册默认参数构造配置，`q_ladder` 由调用方给出。
    pub fn new(q_ladder: Vec<u32>) -> Self {
        Self {
            q_ladder,
            window_ns: 10_000_000,
            min_samples: 16,
            persist_down: 2,
            redline_windows: 2,
            cooldown_valid_windows: 2,
            min_dwell_valid_windows: 2,
            trial_valid_windows: 3,
            probe_gap_base_windows: 6,
            probe_gap_jitter_windows: 4,
            switch_budget_per_epoch: 8,
            epoch_valid_windows: 64,
            pressure_fair_ratio_permille: 5,
            q_bind_switch_permille_min: 20,
            seed: 0x9E37_79B9_7F4A_7C15,
        }
    }

    /// 构建期校验：先查 legacy / 有界粘滞 / 公平 cap 三前置，再查字段数值域与阶梯约束。
    pub fn validate(
        &self,
        q_base: u32,
        legacy_enabled: bool,
        sticky_bounded: bool,
        fairness_cap: Option<u64>,
    ) -> Result<(), AdaptiveConfigError> {
        use AdaptiveConfigError as E;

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
        if self.persist_down == 0 {
            return Err(E::Invalid("persist_down must be >= 1"));
        }
        if self.redline_windows == 0 {
            return Err(E::Invalid("redline_windows must be >= 1"));
        }
        if self.persist_down > 1024 || self.redline_windows > 1024 {
            return Err(E::Invalid(
                "persist_down and redline_windows must be <= 1024",
            ));
        }
        if self.trial_valid_windows < 2 {
            return Err(E::Invalid("trial_valid_windows must be >= 2"));
        }
        if self.switch_budget_per_epoch < 2 {
            return Err(E::Invalid("switch_budget_per_epoch must be >= 2"));
        }
        if self.epoch_valid_windows == 0 {
            return Err(E::Invalid("epoch_valid_windows must be >= 1"));
        }
        if self.q_bind_switch_permille_min > 1000 {
            return Err(E::Invalid("q_bind_switch_permille_min must be <= 1000"));
        }
        if self.pressure_fair_ratio_permille > 1000 {
            return Err(E::Invalid("pressure_fair_ratio_permille must be <= 1000"));
        }

        let Some(max_ladder_q) = q_base.checked_mul(64) else {
            return Err(E::Invalid("q_base * 64 overflows u32"));
        };
        if !(2..=16).contains(&self.q_ladder.len()) {
            return Err(E::Invalid("q_ladder length must be in 2..=16"));
        }
        if self.q_ladder[0] != q_base {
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

/// ADP-B 主动粘滞调节只读统计快照（`q_limit` 为当前真实生效的 `s.sticky.q_limit`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdaptiveQControlStats {
    /// 当前真实生效的批次上限 `s.sticky.q_limit`（未配置 ADP-B 时为静态值）。
    pub q_limit: u32,
    /// 当前档位在 `q_ladder` 中的下标（未配置 ADP-B 时为 0）。
    pub cur_idx: usize,
    /// 累计闭合窗口数（含非 Valid 与 Fallback 窗）。
    pub windows_total: u64,
    /// 累计启动的探测试次数。
    pub probe_started: u64,
    /// 累计试次 Commit 次数。
    pub probe_committed: u64,
    /// 累计试次 Rollback（含硬超时回滚）次数（不含红线/压力剥夺）。
    pub probe_rolled_back: u64,
    /// 累计 P1 压力单步降档次。
    pub pressure_downs: u64,
    /// 累计 P0 红线从非零档剥夺回底次数。
    pub redline_drops: u64,
    /// 累计 Fallback（Stale / CloseFlush / 时钟回拨）次数。
    pub fallbacks: u64,
}

/// ADP-B 纯决策状态（除 `evaluate_q_window` 显式修改外无副作用）。
pub(crate) struct AdpQState {
    cur_idx: usize,
    valid_seq: u64,
    windows_total: u64,
    down_streak: u32,
    zero_service_streak: u32,
    codel_quiet_streak: u32,
    cooldown_left: u32,
    last_change_valid_seq: u64,
    budget_used: u32,
    trial_active: bool,
    trial_prev_idx: usize,
    trial_valid_done: u32,
    trial_total_windows: u32,
    trial_switches: u64,
    trial_pops: u64,
    trial_base_sw_pm: u64,
    trial_base_pops_per_win: u64,
    ref_sw_pm: u64,
    ref_pops_per_win: u64,
    ref_init: bool,
    probe_backoff: u32,
    probe_gap_left: u32,
    rng: u64,
    probe_started: u64,
    probe_committed: u64,
    probe_rolled_back: u64,
    pressure_downs: u64,
    redline_drops: u64,
    fallbacks: u64,
}

impl AdpQState {
    fn new(seed: u64) -> Self {
        Self {
            cur_idx: 0,
            valid_seq: 0,
            windows_total: 0,
            down_streak: 0,
            zero_service_streak: 0,
            codel_quiet_streak: 0,
            cooldown_left: 0,
            last_change_valid_seq: 0,
            budget_used: 0,
            trial_active: false,
            trial_prev_idx: 0,
            trial_valid_done: 0,
            trial_total_windows: 0,
            trial_switches: 0,
            trial_pops: 0,
            trial_base_sw_pm: 0,
            trial_base_pops_per_win: 0,
            ref_sw_pm: 0,
            ref_pops_per_win: 0,
            ref_init: false,
            probe_backoff: 0,
            probe_gap_left: 0,
            rng: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
            probe_started: 0,
            probe_committed: 0,
            probe_rolled_back: 0,
            pressure_downs: 0,
            redline_drops: 0,
            fallbacks: 0,
        }
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        x
    }

    fn try_hard_timeout(&mut self, cfg: &AdaptiveQControlConfig) {
        if self.trial_active && self.trial_total_windows > cfg.trial_valid_windows.saturating_mul(4)
        {
            self.cur_idx = self.trial_prev_idx;
            self.trial_active = false;
            self.probe_backoff = doubled_backoff(self.probe_backoff);
            self.probe_gap_left = self.probe_backoff;
            self.probe_rolled_back = self.probe_rolled_back.saturating_add(1);
        }
    }

    fn rollback_trial(&mut self, cfg: &AdaptiveQControlConfig) {
        self.cur_idx = self.trial_prev_idx;
        self.trial_active = false;
        self.probe_rolled_back = self.probe_rolled_back.saturating_add(1);
        self.cooldown_left = cfg.cooldown_valid_windows;
        self.probe_backoff = self.probe_backoff.max(1).saturating_mul(2).min(128);
        self.probe_gap_left = self.probe_backoff;
    }
}

/// ADP-B 窗口闭合运行态：配置 + 预分配每类 pop 计数 + 锁内簿记基线。
pub(crate) struct AdpQRuntime {
    pub(crate) cfg: AdaptiveQControlConfig,
    /// 长度 `k` 的当前窗口各类 pop 计数（预分配一次，闭合时原地清零，零堆分配）。
    pub(crate) tag_pops: Vec<u64>,
    /// 各 tag 在窗口起点时的排队积压（剔除窗末新到未服务伪影；建执行器时队列全空故初值全 0）。
    pub(crate) tag_backlog_start: Vec<u64>,
    /// 窗口起点 `s.hot.0.basin_switches` 基线。
    pub(crate) win_start_basin_switches: u64,
    pub(crate) state: AdpQState,
}

impl AdpQRuntime {
    pub(crate) fn new(
        cfg: AdaptiveQControlConfig,
        k: usize,
        win_start_basin_switches: u64,
    ) -> Self {
        Self {
            state: AdpQState::new(cfg.seed),
            cfg,
            tag_pops: vec![0; k],
            tag_backlog_start: vec![0; k],
            win_start_basin_switches,
        }
    }

    pub(crate) fn stats(&self, q_limit: u32) -> AdaptiveQControlStats {
        AdaptiveQControlStats {
            q_limit,
            cur_idx: self.state.cur_idx,
            windows_total: self.state.windows_total,
            probe_started: self.state.probe_started,
            probe_committed: self.state.probe_committed,
            probe_rolled_back: self.state.probe_rolled_back,
            pressure_downs: self.state.pressure_downs,
            redline_drops: self.state.redline_drops,
            fallbacks: self.state.fallbacks,
        }
    }
}

/// ADP-B 单窗口决策输入（纯值参数，全部在锁内采集）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AdpQWindowInput {
    pub(crate) status: WindowStatus,
    pub(crate) win_pops: u64,
    pub(crate) win_switches: u64,
    pub(crate) active_tags: u32,
    pub(crate) under_served: bool,
    pub(crate) zero_service_class: bool,
    pub(crate) close_flush: bool,
    pub(crate) clock_rollback: bool,
}

fn doubled_backoff(backoff: u32) -> u32 {
    backoff.max(1).saturating_mul(2).min(128)
}

/// ADP-B 单窗口固定优先级决策：Fallback > Sparse 中性 > P0 红线 > P1 压力 > Coalesced 降方向限定 > P2 试次验证 > P3 基线/探测。
///
/// `Coalesced`（窗口晚到合并、数据非负保守可用）不屏蔽安全：照常推进 streak 与 P0 红线 / P1 压力降档，
/// 但禁止 P2 试次 Commit 与新 Probe 启动（降方向永远保守安全，Coalesced 不屏蔽安全）。
/// cooldown 递减顺序固定：仅在非 Sparse 的非 Fallback 窗步骤 4 开头递减一次，随后 P0/P1 读取递减后的值。
pub(crate) fn evaluate_q_window(
    state: &mut AdpQState,
    input: AdpQWindowInput,
    cfg: &AdaptiveQControlConfig,
) -> u32 {
    state.windows_total = state.windows_total.saturating_add(1);
    if state.trial_active {
        state.trial_total_windows = state.trial_total_windows.saturating_add(1);
    }

    // 2. Fallback：立即回安全底 q_base 并清空瞬态控制状态。
    if input.close_flush || input.clock_rollback || input.status == WindowStatus::Stale {
        state.trial_active = false;
        state.down_streak = 0;
        state.zero_service_streak = 0;
        state.codel_quiet_streak = 0;
        state.cooldown_left = 0;
        state.cur_idx = 0;
        state.fallbacks = state.fallbacks.saturating_add(1);
        return cfg.q_ladder[0];
    }

    // 3. Sparse（样本太少不可信）：中性跳过，不动 streak / cooldown / trial_valid_done；只检查试次硬超时。
    if input.status == WindowStatus::Sparse {
        state.try_hard_timeout(cfg);
        return cfg.q_ladder[state.cur_idx];
    }

    // 4. Valid 与 Coalesced 共用：有效序号、翻滚预算重置、cooldown 递减、真连续计数（u32 饱和不截断）。
    state.valid_seq = state.valid_seq.saturating_add(1);
    if state
        .valid_seq
        .is_multiple_of(u64::from(cfg.epoch_valid_windows.max(1)))
    {
        state.budget_used = 0;
    }
    state.cooldown_left = state.cooldown_left.saturating_sub(1);

    if input.zero_service_class {
        state.zero_service_streak = state.zero_service_streak.saturating_add(1);
    } else {
        state.zero_service_streak = 0;
    }
    if input.under_served {
        state.down_streak = state.down_streak.saturating_add(1);
        state.codel_quiet_streak = 0;
    } else {
        state.down_streak = 0;
        state.codel_quiet_streak = state.codel_quiet_streak.saturating_add(1);
    }

    // 5. P0 红线：豁免预算与驻留，剥夺试次所有权直接回 q_base（绝不走 P2 回滚抬 q）。Coalesced 同样执行。
    if state.zero_service_streak >= cfg.redline_windows {
        state.trial_active = false;
        if state.cur_idx != 0 {
            state.cur_idx = 0;
            state.down_streak = 0;
            state.cooldown_left = cfg.cooldown_valid_windows;
            state.probe_backoff = doubled_backoff(state.probe_backoff);
            state.probe_gap_left = state.probe_backoff;
            state.redline_drops = state.redline_drops.saturating_add(1);
        }
        return cfg.q_ladder[0];
    }

    // 6. P1 压力退档（CoDel 风格）：无条件先剥夺试次所有权，再按驻留单步降档。Coalesced 同样执行。
    if state.down_streak >= cfg.persist_down {
        state.trial_active = false;
        if state.cur_idx > 0
            && state.valid_seq.saturating_sub(state.last_change_valid_seq)
                >= u64::from(cfg.min_dwell_valid_windows)
        {
            state.cur_idx -= 1;
            state.pressure_downs = state.pressure_downs.saturating_add(1);
            state.cooldown_left = cfg.cooldown_valid_windows;
            state.last_change_valid_seq = state.valid_seq;
            state.down_streak = 0;
        }
        return cfg.q_ladder[state.cur_idx];
    }

    // 6.5 Coalesced 限制：绝不走 P2 Commit 抬升或 P3 新探测/基线抬升，只受 P0/P1 与试次硬超时约束。
    if input.status == WindowStatus::Coalesced {
        state.try_hard_timeout(cfg);
        return cfg.q_ladder[state.cur_idx];
    }

    // 7. P2 试次验证（仅 Valid 窗）：累计有效验证窗与换盆/吞吐，到期按 5% 换盆率下降 + 3% 吞吐保护裁决。
    if state.trial_active {
        state.trial_valid_done = state.trial_valid_done.saturating_add(1);
        state.trial_switches = state.trial_switches.saturating_add(input.win_switches);
        state.trial_pops = state.trial_pops.saturating_add(input.win_pops);
        if state.trial_valid_done >= cfg.trial_valid_windows {
            let gain_ok = (state.trial_switches as u128) * 100_000
                <= (state.trial_pops as u128) * (state.trial_base_sw_pm as u128) * 95;
            let throughput_ok = (state.trial_pops as u128) * 100
                >= (state.trial_base_pops_per_win as u128)
                    * (u128::from(cfg.trial_valid_windows))
                    * 97;
            if gain_ok && throughput_ok {
                state.trial_active = false;
                state.probe_committed = state.probe_committed.saturating_add(1);
                state.probe_backoff = cfg.probe_gap_base_windows.max(1);
                let span = u64::from(cfg.probe_gap_jitter_windows) + 1;
                let jitter = (state.next_u64() % span) as u32;
                state.probe_gap_left = state.probe_backoff.saturating_add(jitter);
                state.last_change_valid_seq = state.valid_seq;
            } else {
                state.rollback_trial(cfg);
                state.last_change_valid_seq = state.valid_seq;
            }
        }
        return cfg.q_ladder[state.cur_idx];
    }

    // 8. P3 巡航基线慢 EWMA（仅无压力、非冷却且非试次期更新）与探测启动。
    if state.cooldown_left == 0 && input.win_pops > 0 {
        let win_sw_pm = ((u128::from(input.win_switches)) * 1000) / u128::from(input.win_pops);
        let win_sw_pm_u64 = win_sw_pm.min(u128::from(u64::MAX)) as u64;
        if !state.ref_init {
            state.ref_sw_pm = win_sw_pm_u64;
            state.ref_pops_per_win = input.win_pops;
            state.ref_init = true;
        } else {
            state.ref_sw_pm = ((3 * u128::from(state.ref_sw_pm) + win_sw_pm) / 4)
                .min(u128::from(u64::MAX)) as u64;
            state.ref_pops_per_win =
                ((3 * u128::from(state.ref_pops_per_win) + u128::from(input.win_pops)) / 4)
                    .min(u128::from(u64::MAX)) as u64;
        }
        if state.probe_gap_left > 0 {
            state.probe_gap_left -= 1;
        }
    }

    let q_binding_ok = u128::from(input.win_switches) * 1000
        >= u128::from(input.win_pops) * u128::from(cfg.q_bind_switch_permille_min);
    if state.cur_idx + 1 < cfg.q_ladder.len()
        && state.cooldown_left == 0
        && state.codel_quiet_streak >= 1
        && state.probe_gap_left == 0
        && input.active_tags >= 2
        && input.win_pops > 0
        && q_binding_ok
        && state.budget_used.saturating_add(2) <= cfg.switch_budget_per_epoch
        && state.valid_seq.saturating_sub(state.last_change_valid_seq)
            >= u64::from(cfg.min_dwell_valid_windows)
        && state.ref_init
    {
        state.budget_used += 2;
        state.trial_active = true;
        state.trial_prev_idx = state.cur_idx;
        state.trial_valid_done = 0;
        state.trial_total_windows = 0;
        state.trial_switches = 0;
        state.trial_pops = 0;
        state.trial_base_sw_pm = state.ref_sw_pm;
        state.trial_base_pops_per_win = state.ref_pops_per_win;
        state.cur_idx += 1;
        state.probe_started = state.probe_started.saturating_add(1);
        state.last_change_valid_seq = state.valid_seq;
        state.probe_backoff = cfg.probe_gap_base_windows.max(1);
        return cfg.q_ladder[state.cur_idx];
    }

    // 9. Hold。
    cfg.q_ladder[state.cur_idx]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_cfg() -> AdaptiveQControlConfig {
        AdaptiveQControlConfig::new(vec![4, 8, 16, 32])
    }

    fn valid_input(win_pops: u64, win_switches: u64) -> AdpQWindowInput {
        AdpQWindowInput {
            status: WindowStatus::Valid,
            win_pops,
            win_switches,
            active_tags: 2,
            under_served: false,
            zero_service_class: false,
            close_flush: false,
            clock_rollback: false,
        }
    }

    fn pressure_input() -> AdpQWindowInput {
        AdpQWindowInput {
            under_served: true,
            ..valid_input(100, 10)
        }
    }

    fn redline_input() -> AdpQWindowInput {
        AdpQWindowInput {
            zero_service_class: true,
            ..valid_input(100, 40)
        }
    }

    /// 用纯输入序列（高档换盆率安静窗）驱动到启动一个试次。
    fn drive_probe_start(state: &mut AdpQState, cfg: &AdaptiveQControlConfig) -> u32 {
        let started_before = state.probe_started;
        for _ in 0..64 {
            let q = evaluate_q_window(state, valid_input(100, 40), cfg);
            if state.probe_started > started_before {
                assert!(
                    state.trial_active,
                    "probe_started increment implies trial_active"
                );
                return q;
            }
        }
        panic!("probe did not start within 64 quiet high-switch windows");
    }

    #[test]
    fn qcfg_defaults_and_validate_matrix() {
        let cfg = base_cfg();
        assert!(cfg.validate(4, false, true, Some(16)).is_ok());
        assert_eq!(cfg.window_ns, 10_000_000);
        assert_eq!(cfg.min_samples, 16);
        assert_eq!(cfg.persist_down, 2);
        assert_eq!(cfg.redline_windows, 2);
        assert_eq!(cfg.cooldown_valid_windows, 2);
        assert_eq!(cfg.min_dwell_valid_windows, 2);
        assert_eq!(cfg.trial_valid_windows, 3);
        assert_eq!(cfg.probe_gap_base_windows, 6);
        assert_eq!(cfg.probe_gap_jitter_windows, 4);
        assert_eq!(cfg.switch_budget_per_epoch, 8);
        assert_eq!(cfg.epoch_valid_windows, 64);
        assert_eq!(cfg.pressure_fair_ratio_permille, 5);
        assert_eq!(cfg.q_bind_switch_permille_min, 20);
        assert_eq!(cfg.seed, 0x9E37_79B9_7F4A_7C15);

        assert_eq!(
            cfg.validate(4, true, true, Some(16)),
            Err(AdaptiveConfigError::ConflictWithLegacy)
        );
        assert_eq!(
            cfg.validate(4, false, false, Some(16)),
            Err(AdaptiveConfigError::RequiresBoundedSticky)
        );
        assert_eq!(
            cfg.validate(4, false, true, None),
            Err(AdaptiveConfigError::RequiresFairnessCap)
        );
        let mut bad = cfg.clone();
        bad.window_ns = 0;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.min_samples = 0;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.persist_down = 0;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.redline_windows = 0;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.persist_down = 1025;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.redline_windows = 1025;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.persist_down = 1024;
        bad.redline_windows = 1024;
        assert!(bad.validate(4, false, true, Some(16)).is_ok());
        bad = cfg.clone();
        bad.trial_valid_windows = 1;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.switch_budget_per_epoch = 1;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.epoch_valid_windows = 0;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.q_bind_switch_permille_min = 1001;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.pressure_fair_ratio_permille = 1001;
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.q_ladder = vec![4];
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.q_ladder = (0..17).map(|i| 4 + i * 4).collect();
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.q_ladder = vec![8, 16];
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.q_ladder = vec![4, 4, 16];
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        bad = cfg.clone();
        bad.q_ladder = vec![4, 4 * 64 + 4];
        assert!(bad.validate(4, false, true, Some(16)).is_err());
        assert!(bad.validate(u32::MAX, false, true, Some(16)).is_err());
    }

    #[test]
    fn qcfg_off_and_fallback_purity() {
        let cfg = base_cfg();
        for mode in 0..3 {
            let mut state = AdpQState::new(cfg.seed);
            drive_probe_start(&mut state, &cfg);
            assert!(state.trial_active);
            let _ = evaluate_q_window(&mut state, pressure_input(), &cfg);
            state.cooldown_left = 7;
            state.cur_idx = 2;

            let fallback = match mode {
                0 => AdpQWindowInput {
                    status: WindowStatus::Stale,
                    ..valid_input(0, 0)
                },
                1 => AdpQWindowInput {
                    close_flush: true,
                    ..valid_input(100, 40)
                },
                _ => AdpQWindowInput {
                    clock_rollback: true,
                    ..valid_input(100, 40)
                },
            };
            let q = evaluate_q_window(&mut state, fallback, &cfg);
            assert_eq!(q, cfg.q_ladder[0], "fallback must restore q_base");
            assert_eq!(state.cur_idx, 0);
            assert!(!state.trial_active, "fallback must strip trial ownership");
            assert_eq!(state.down_streak, 0);
            assert_eq!(state.zero_service_streak, 0);
            assert_eq!(state.cooldown_left, 0);
            assert_eq!(state.fallbacks, 1);
            assert_eq!(
                state.probe_rolled_back, 0,
                "fallback is not a trial rollback"
            );
        }
    }

    #[test]
    fn qcfg_consecutive_not_cumulative() {
        let mut cfg = base_cfg();
        cfg.min_dwell_valid_windows = 0;
        cfg.cooldown_valid_windows = 0;
        // 纯压力连续计数测试关闭探测试次干扰（本测试不考核探测分支）
        cfg.q_bind_switch_permille_min = 1000;
        let mut state = AdpQState::new(cfg.seed);
        state.cur_idx = 2;

        for _ in 0..20 {
            let qp = evaluate_q_window(&mut state, pressure_input(), &cfg);
            assert_eq!(qp, cfg.q_ladder[2], "single non-consecutive pressure holds");
            let qn = evaluate_q_window(&mut state, valid_input(100, 10), &cfg);
            assert_eq!(qn, cfg.q_ladder[2]);
        }
        assert_eq!(
            state.pressure_downs, 0,
            "alternating pressure must not accumulate"
        );

        let q1 = evaluate_q_window(&mut state, pressure_input(), &cfg);
        assert_eq!(q1, cfg.q_ladder[2]);
        let q2 = evaluate_q_window(&mut state, pressure_input(), &cfg);
        assert_eq!(
            q2, cfg.q_ladder[1],
            "2 consecutive pressure windows drop exactly 1 step"
        );
        assert_eq!(state.pressure_downs, 1);
        assert_eq!(state.cur_idx, 1);
    }

    #[test]
    fn qcfg_redline_overrides_cooldown_budget_and_trial() {
        let cfg = base_cfg();
        let mut state = AdpQState::new(cfg.seed);
        let qt = drive_probe_start(&mut state, &cfg);
        assert_eq!(qt, cfg.q_ladder[1]);
        state.cooldown_left = 5;
        state.budget_used = cfg.switch_budget_per_epoch;

        let mut q = qt;
        for _ in 0..cfg.redline_windows {
            q = evaluate_q_window(&mut state, redline_input(), &cfg);
        }
        assert_eq!(q, cfg.q_ladder[0], "redline must drop directly to q_base");
        assert_eq!(state.cur_idx, 0);
        assert!(!state.trial_active, "redline strips trial ownership");
        assert_eq!(
            state.probe_rolled_back, 0,
            "redline must NOT rollback to trial_prev_idx"
        );
        assert_eq!(state.redline_drops, 1);
        assert_eq!(state.cooldown_left, cfg.cooldown_valid_windows);

        // cur_idx == 0 越红线：剥夺试次但不重复累加 redline_drops
        let mut s0 = AdpQState::new(cfg.seed);
        for _ in 0..cfg.redline_windows {
            let q0 = evaluate_q_window(&mut s0, redline_input(), &cfg);
            assert_eq!(q0, cfg.q_ladder[0]);
        }
        assert_eq!(s0.redline_drops, 0);
        assert!(!s0.trial_active);
    }

    #[test]
    fn qcfg_pressure_cancels_trial_no_rollback_up() {
        let mut cfg = base_cfg();
        cfg.cooldown_valid_windows = 1;
        let mut state = AdpQState::new(cfg.seed);
        // 先建立巡航基线（低换盆率挡探测启动），再从 idx=1 启动试次升到 idx=2。
        for _ in 0..3 {
            let _ = evaluate_q_window(&mut state, valid_input(100, 0), &cfg);
        }
        assert!(
            !state.trial_active,
            "warmup low switch rate must not start probe"
        );
        state.cur_idx = 1;
        state.last_change_valid_seq = 0;
        state.cooldown_left = 0;
        state.probe_gap_left = 0;
        state.codel_quiet_streak = 5;
        let pre_trial_idx = state.cur_idx;
        let q_trial = evaluate_q_window(&mut state, valid_input(100, 40), &cfg);
        assert!(state.trial_active);
        assert_eq!(q_trial, cfg.q_ladder[pre_trial_idx + 1]);

        let mut prev_q = q_trial;
        let mut trace = Vec::new();
        for _ in 0..(cfg.persist_down * 3) {
            let q = evaluate_q_window(&mut state, pressure_input(), &cfg);
            assert!(
                q <= prev_q,
                "q must never increase during pressure: {q} > {prev_q}"
            );
            prev_q = q;
            trace.push(q);
        }
        assert!(
            !state.trial_active,
            "pressure must unconditionally cancel trial"
        );
        assert_eq!(
            state.probe_rolled_back, 0,
            "pressure must NOT count or run trial rollback"
        );
        assert_eq!(
            state.cur_idx, 0,
            "repeated pressure from idx=2 must step down past pre-trial idx=1 to 0"
        );
        assert!(
            state.cur_idx < pre_trial_idx,
            "final q tier must be below pre-trial tier: {trace:?}"
        );
    }

    fn trial_state_with_base(cfg: &AdaptiveQControlConfig) -> AdpQState {
        let mut s = AdpQState::new(cfg.seed);
        s.trial_active = true;
        s.trial_prev_idx = 0;
        s.cur_idx = 1;
        s.trial_valid_done = 0;
        s.trial_switches = 0;
        s.trial_pops = 0;
        s.trial_base_sw_pm = 200;
        s.trial_base_pops_per_win = 50_000;
        s
    }

    #[test]
    fn qcfg_trial_commit_and_rollback_5pct_boundary() {
        let mut cfg = base_cfg();
        cfg.trial_valid_windows = 2;

        // 基准换盆率 200‰，2 个试次窗总 pop = 100_000，base 期望换盆 = 20_000。
        // 阈值 95% = 19_000 次换盆。
        let cases = [
            (19_020_u64, false), // 降 4.9%：19_020*100_000 = 1_902_000_000 > 1_900_000_000 → rollback
            (19_000_u64, true),  // 降 5.0%：恰好等于阈值，<= 契约 → commit
            (18_980_u64, true),  // 降 5.1% → commit
        ];
        for (total_switches, expect_commit) in cases {
            let mut state = trial_state_with_base(&cfg);
            let half = total_switches / 2;
            let mut last_q = 0;
            for i in 0..2 {
                let sw = if i == 0 { half } else { total_switches - half };
                last_q = evaluate_q_window(&mut state, valid_input(50_000, sw), &cfg);
            }
            assert!(!state.trial_active);
            if expect_commit {
                assert_eq!(
                    state.probe_committed, 1,
                    "switches={total_switches} should commit"
                );
                assert_eq!(state.probe_rolled_back, 0);
                assert_eq!(state.cur_idx, 1);
                assert_eq!(last_q, cfg.q_ladder[1]);
            } else {
                assert_eq!(
                    state.probe_committed, 0,
                    "switches={total_switches} should rollback"
                );
                assert_eq!(state.probe_rolled_back, 1);
                assert_eq!(state.cur_idx, 0);
                assert_eq!(last_q, cfg.q_ladder[0]);
            }
        }

        // 吞吐下降 4%（96_000 / (50_000*2) = 96% < 97%）：即使换盆为 0 也不 commit
        let mut state = trial_state_with_base(&cfg);
        let _ = evaluate_q_window(&mut state, valid_input(48_000, 0), &cfg);
        let q = evaluate_q_window(&mut state, valid_input(48_000, 0), &cfg);
        assert!(!state.trial_active);
        assert_eq!(state.probe_committed, 0);
        assert_eq!(
            state.probe_rolled_back, 1,
            "throughput drop > 3% must block commit"
        );
        assert_eq!(state.cur_idx, 0);
        assert_eq!(q, cfg.q_ladder[0]);
    }

    #[test]
    fn qcfg_q_binding_gate_blocks_probe() {
        let cfg = base_cfg();
        let mut state = AdpQState::new(cfg.seed);
        let bound = cfg.q_bind_switch_permille_min;
        let below = bound.saturating_sub(5);
        for _ in 0..300 {
            let q = evaluate_q_window(&mut state, valid_input(10_000, u64::from(below) * 10), &cfg);
            assert_eq!(q, cfg.q_ladder[0]);
        }
        assert_eq!(
            state.probe_started, 0,
            "switch rate below binding threshold must block probe"
        );

        // 恰好门限边界（>= 门限）：codel_quiet_streak 与 ref_init 早已就绪，立即触发探测。
        let q = evaluate_q_window(&mut state, valid_input(10_000, u64::from(bound) * 10), &cfg);
        assert_eq!(
            state.probe_started, 1,
            "q binding boundary 250 permille must pass"
        );
        assert!(state.trial_active);
        assert_eq!(q, cfg.q_ladder[1]);

        // 低于门限的换盆率在独立干净状态必须挡住
        let mut low = AdpQState::new(cfg.seed);
        for _ in 0..50 {
            let _ = evaluate_q_window(&mut low, valid_input(10_000, u64::from(below) * 10), &cfg);
        }
        assert_eq!(low.probe_started, 0);
    }

    #[test]
    fn qcfg_budget_reservation_never_strands_trial() {
        for budget in [2_u32, 5_u32] {
            let mut cfg = base_cfg();
            cfg.switch_budget_per_epoch = budget;
            cfg.epoch_valid_windows = 50;
            cfg.cooldown_valid_windows = 0;
            cfg.min_dwell_valid_windows = 0;
            cfg.probe_gap_base_windows = 1;
            cfg.probe_gap_jitter_windows = 0;

            let mut state = AdpQState::new(cfg.seed);
            let mut epoch_starts = 0_u64;
            let mut total_starts_seen = 0_u64;
            for step in 0..2_000_u64 {
                let input = if state.trial_active {
                    // 按试次启动奇偶交替制造 Commit、Rollback 与红线剥夺
                    match state.probe_started % 3 {
                        1 => valid_input(100, 10),  // 换盆率降 75% → Commit
                        2 => valid_input(100, 100), // 换盆率暴涨 → Rollback
                        _ => {
                            if state.trial_valid_done + 1 == cfg.redline_windows {
                                redline_input()
                            } else {
                                valid_input(100, 100)
                            }
                        }
                    }
                } else if state.cur_idx == cfg.q_ladder.len() - 1 {
                    // 到达阶梯顶后制造压力降档，释放探测空间，避免顶格静默期误判预算饥饿
                    pressure_input()
                } else {
                    valid_input(100, 40)
                };
                let prev_seq = state.valid_seq;
                let _ = evaluate_q_window(&mut state, input, &cfg);

                assert!(state.budget_used <= budget, "budget overrun");
                assert_eq!(state.budget_used % 2, 0, "reservation must consume pairs");
                if state.valid_seq / u64::from(cfg.epoch_valid_windows)
                    != prev_seq / u64::from(cfg.epoch_valid_windows)
                {
                    // 跨过 valid_seq 的 epoch 整数倍：预算重置发生在本窗求值前、试次启动前
                    assert!(
                        epoch_starts <= u64::from(budget / 2),
                        "budget={budget} epoch_starts={epoch_starts}"
                    );
                    epoch_starts = 0;
                }
                if state.probe_started > total_starts_seen {
                    epoch_starts += state.probe_started - total_starts_seen;
                    total_starts_seen = state.probe_started;
                }
                if state.trial_active {
                    assert!(
                        state.trial_total_windows <= cfg.trial_valid_windows.saturating_add(1),
                        "trial stranded in non-terminal active state at step {step}"
                    );
                }
            }
            assert!(
                total_starts_seen >= 4,
                "both budget values must run multiple trials"
            );
            assert!(state.probe_committed > 0 && state.probe_rolled_back > 0);

            // 停止试次启动后必有界收敛，绝不留 trial_active=true 死锁
            for _ in 0..64 {
                if !state.trial_active {
                    break;
                }
                let mut sparse = valid_input(1, 1);
                sparse.status = WindowStatus::Sparse;
                let _ = evaluate_q_window(&mut state, sparse, &cfg);
            }
            assert!(
                !state.trial_active,
                "trial must terminate and never deadlock"
            );
        }
    }

    #[test]
    fn qcfg_trial_hard_timeout_on_sparse_windows() {
        let cfg = base_cfg();
        let mut state = AdpQState::new(cfg.seed);
        let _ = drive_probe_start(&mut state, &cfg);
        assert!(state.trial_active);

        let limit = cfg.trial_valid_windows.saturating_mul(4);
        let mut last_q = cfg.q_ladder[state.cur_idx];
        for _ in 0..limit {
            let mut input = valid_input(1, 1);
            input.status = WindowStatus::Sparse;
            last_q = evaluate_q_window(&mut state, input, &cfg);
        }
        assert!(
            state.trial_active,
            "hard timeout not exceeded at exactly *4 total windows"
        );
        assert_eq!(last_q, cfg.q_ladder[1]);

        let mut extra = valid_input(1, 1);
        extra.status = WindowStatus::Coalesced;
        last_q = evaluate_q_window(&mut state, extra, &cfg);
        assert!(
            !state.trial_active,
            "trial_total_windows > *4 must hard-timeout rollback"
        );
        assert_eq!(
            state.cur_idx, 0,
            "hard timeout must restore cur_idx to trial_prev_idx"
        );
        assert_eq!(last_q, cfg.q_ladder[0]);
        assert_eq!(state.probe_rolled_back, 1);
    }

    #[test]
    fn qcfg_sparse_windows_neutral() {
        let cfg = base_cfg();
        let mut state = AdpQState::new(cfg.seed);
        state.cur_idx = 1;
        let _ = evaluate_q_window(&mut state, pressure_input(), &cfg);
        assert_eq!(state.down_streak, 1);
        state.cooldown_left = 4;
        let seq_before = state.valid_seq;

        for under in [false, true] {
            let input = AdpQWindowInput {
                status: WindowStatus::Sparse,
                under_served: under,
                zero_service_class: true,
                ..valid_input(2, 1)
            };
            let q = evaluate_q_window(&mut state, input, &cfg);
            assert_eq!(q, cfg.q_ladder[1]);
            assert_eq!(state.down_streak, 1, "Sparse must not change down_streak");
            assert_eq!(state.cooldown_left, 4, "Sparse must not decrement cooldown");
            assert_eq!(
                state.zero_service_streak, 0,
                "Sparse must not push redline streak"
            );
            assert_eq!(
                state.codel_quiet_streak, 0,
                "Sparse must not push quiet streak"
            );
            assert_eq!(state.valid_seq, seq_before);
            assert!(!state.trial_active);
        }
    }

    #[test]
    fn qcfg_redline_from_high_tier_drops_directly_to_q_base() {
        let cfg = base_cfg();
        for start_idx in [2_usize, 3_usize] {
            let mut state = AdpQState::new(cfg.seed);
            state.cur_idx = start_idx;
            state.trial_active = true;
            state.trial_prev_idx = 1; // 非零回滚目标：回滚抬升与单步 -1 变异均必须失败
            state.trial_valid_done = 0;

            let mut q = cfg.q_ladder[start_idx];
            for _ in 0..cfg.redline_windows {
                q = evaluate_q_window(&mut state, redline_input(), &cfg);
            }
            assert_eq!(
                q, cfg.q_ladder[0],
                "redline from idx={start_idx} must jump straight to q_base"
            );
            assert_eq!(state.cur_idx, 0);
            assert!(!state.trial_active);
            assert_eq!(state.redline_drops, 1);
            assert_eq!(state.probe_rolled_back, 0);
        }
    }

    #[test]
    fn qcfg_streaks_saturate_u32_without_255_clamp() {
        let mut cfg = base_cfg();
        cfg.redline_windows = 300;
        let mut redline_only = redline_input();
        redline_only.win_switches = 0; // 挡住 P3 探测启动，纯隔离 zero_service_streak
        let mut s = AdpQState::new(cfg.seed);
        s.cur_idx = 1;
        for _ in 0..299 {
            assert_eq!(
                evaluate_q_window(&mut s, redline_only, &cfg),
                cfg.q_ladder[1]
            );
        }
        assert_eq!(
            s.redline_drops, 0,
            "299 streak must not fire redline_windows=300 (255 clamp mutant)"
        );
        assert_eq!(
            evaluate_q_window(&mut s, redline_only, &cfg),
            cfg.q_ladder[0]
        );
        assert_eq!(s.redline_drops, 1);

        cfg.persist_down = 300;
        cfg.min_dwell_valid_windows = 0;
        let mut p = AdpQState::new(cfg.seed);
        p.cur_idx = 1;
        for _ in 0..299 {
            assert_eq!(
                evaluate_q_window(&mut p, pressure_input(), &cfg),
                cfg.q_ladder[1]
            );
        }
        assert_eq!(
            p.pressure_downs, 0,
            "299 pressure streak must not fire persist_down=300"
        );
        assert_eq!(
            evaluate_q_window(&mut p, pressure_input(), &cfg),
            cfg.q_ladder[0]
        );
        assert_eq!(p.pressure_downs, 1);
    }

    #[test]
    fn qcfg_coalesced_preserves_safety_direction_and_blocks_up() {
        let mut cfg = base_cfg();
        cfg.min_dwell_valid_windows = 0;
        cfg.cooldown_valid_windows = 0;

        // 1. Coalesced 下 P0 红线仍直接回 q_base（不屏蔽安全）
        let mut r = AdpQState::new(cfg.seed);
        r.cur_idx = 2;
        r.trial_active = true;
        r.trial_prev_idx = 1;
        let mut qr = 0;
        for _ in 0..cfg.redline_windows {
            let mut input = redline_input();
            input.status = WindowStatus::Coalesced;
            qr = evaluate_q_window(&mut r, input, &cfg);
        }
        assert_eq!(qr, cfg.q_ladder[0]);
        assert_eq!(r.cur_idx, 0);
        assert!(!r.trial_active);

        // 2. Coalesced 下 P1 压力仍按步降档
        let mut p = AdpQState::new(cfg.seed);
        p.cur_idx = 2;
        for i in 0..cfg.persist_down {
            let mut input = pressure_input();
            input.status = WindowStatus::Coalesced;
            let q = evaluate_q_window(&mut p, input, &cfg);
            if i + 1 < cfg.persist_down {
                assert_eq!(q, cfg.q_ladder[2]);
            } else {
                assert_eq!(q, cfg.q_ladder[1]);
            }
        }
        assert_eq!(p.pressure_downs, 1);
        assert_eq!(p.cur_idx, 1);

        // 3. Coalesced 下禁止启动新 Probe
        let mut fresh = AdpQState::new(cfg.seed);
        for _ in 0..20 {
            let mut input = valid_input(100, 40);
            input.status = WindowStatus::Coalesced;
            assert_eq!(evaluate_q_window(&mut fresh, input, &cfg), cfg.q_ladder[0]);
        }
        assert_eq!(
            fresh.probe_started, 0,
            "Coalesced must never start new probe"
        );

        // 4. Coalesced 下在跑试次不 Commit 抬升；压力一来立即剥夺
        let mut t = AdpQState::new(cfg.seed);
        let _ = drive_probe_start(&mut t, &cfg);
        assert!(t.trial_active && t.cur_idx == 1);
        for _ in 0..cfg.trial_valid_windows {
            // 试次换盆率极低（够 Commit 的降盆收益），但窗是 Coalesced
            let mut input = valid_input(100, 1);
            input.status = WindowStatus::Coalesced;
            assert_eq!(evaluate_q_window(&mut t, input, &cfg), cfg.q_ladder[1]);
        }
        assert_eq!(t.probe_committed, 0, "Coalesced must never commit a trial");
        assert!(t.trial_active);
        assert_eq!(t.trial_valid_done, 0);
    }

    #[test]
    fn qcfg_intermittent_pressure_never_wedges_probes() {
        // 真-假交替的间歇压力永远凑不齐 persist_down=2（不该误降），
        // 但也绝不允许把探测永久楔死（旧 codel_quiet_streak>=3 在此模式下 probe_started 恒 0）。
        let cfg = base_cfg();
        let mut state = AdpQState::new(cfg.seed);
        for i in 0..200 {
            let mut input = valid_input(1_000, 400); // 400‰ 换盆，q 强绑定
            input.under_served = i % 2 == 0;
            let _ = evaluate_q_window(&mut state, input, &cfg);
        }
        assert_eq!(
            state.pressure_downs, 0,
            "alternating single pressure windows must never reach persist_down"
        );
        assert!(
            state.probe_started > 0,
            "intermittent non-consecutive pressure must not wedge probes forever"
        );
    }
}
