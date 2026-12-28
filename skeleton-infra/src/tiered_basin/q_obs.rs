//! #363 Rev.2 Gate 2 观测影（Q Shadow / `q_obs`）：按时间窗累计 arrivals / pops /
//! 认领空转与积压起止，闭合窗口产出合格判定快照（`WindowQualification`）。
//!
//! **只观测铁律（契约硬规则）**：q_obs 绝不写 `sticky.q_limit`、绝不改任务选择、
//! 绝不读写 ADP-A（`s.adp` / `a.ledger` / `DecisionRing`）任何状态——与
//! `adaptive-policy` 同开时互不干扰（ADR-A 隔离）。所有状态集中在 `SchedState`
//! 的 `Option<Box<QObsState>>`（`#[cfg(feature = "q-adaptive")]` 门控）：未开
//! feature 零字段零开销；开了未配置恒 `None`（热路径一次指针判空直通）。
//!
//! 热路径纪律：运行期窗口闭合只做普通整数拷贝/清零 + 写预分配定容环形
//! （满即拒绝并锁存 `overflow_latched`，绝不扩容分配）；读钟仅两处特许——
//! pop 成功路径复用已有的 `now`、claim 返回 None 冷门分支一次。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::core::{CloseState, SchedState};
use super::{K_MAX, W_MAX};

/// 快照环形定容：build 期一次 `with_capacity`，满后拒绝写入新快照（绝不覆盖
/// 未读旧数据），丢弃数计入 `ring_dropped` 并锁存 `overflow_latched`。
pub(crate) const QOBS_RING_CAP: usize = 4096;
/// 滚动组成基线的滑动窗口数（最近 N 个 `BacklogSaturated` 合格窗）。
const QOBS_BASELINE_WINDOWS: usize = 16;
/// Gate 2 不改 q：`q_gen` 恒 1（Gate 3 才切 `q_limit`，届时写路径递增）。
pub(crate) const QOBS_Q_GEN: u64 = 1;

/// Gate 2 观测影配置（builder 经 [`super::ExecutorBuilder::with_q_shadow`] 注入，
/// `build` 期校验；校验失败映射既有 `ConfigError` 变体防 semver 破坏）。
///
/// 数值域：`5ms <= window <= 10s`、`min_pops >= 1`、`1 <= drift_threshold_pm <= 1000`。
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QShadowConfig {
    /// 观测窗时长。
    pub window: Duration,
    /// 窗口合格所需最小 pop 数（低于即 `Insufficient`）。
    pub min_pops: u32,
    /// 组成漂移阈值（permille，严格大于才判 `CompositionChanged`）。
    pub drift_threshold_pm: u32,
}

impl QShadowConfig {
    /// 按字段直接构造（绕 [`Default`] 默认值）。
    pub fn new(window: Duration, min_pops: u32, drift_threshold_pm: u32) -> Self {
        Self {
            window,
            min_pops,
            drift_threshold_pm,
        }
    }

    /// 数值域校验（`build` 期调用；前置依赖 sticky/fairness 校验由 builder 负责）。
    pub(crate) fn validate_ranges(&self) -> bool {
        (Duration::from_millis(5)..=Duration::from_secs(10)).contains(&self.window)
            && self.min_pops >= 1
            && (1..=1000).contains(&self.drift_threshold_pm)
    }
}

impl Default for QShadowConfig {
    /// 冻结默认参数表：50ms 窗 / 64 最小 pop / 200‰ 组成漂移阈值。
    fn default() -> Self {
        Self {
            window: Duration::from_millis(50),
            min_pops: 64,
            drift_threshold_pm: 200,
        }
    }
}

/// 单窗合格判定（按冻结优先级公式从上到下首个命中即返回）。
///
/// `ExecutionSlotLimited` 为保留位：冻结参数表未给独立阈值（无 busy/workers 独立
/// 信号），Gate 2 分类器不产生该变体；`Washout` 供 Gate 3（切 q 后冲刷窗）保留，
/// Gate 2 分类器同样不产生。
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum WindowQualification {
    /// 饱和合格窗（基线组成信号来源）。
    BacklogSaturated,
    /// 供给不足（低积压起止或认领空转 > 0）。
    SupplyLimited,
    /// 执行槽受限（保留位：Gate 2 无独立信号，不产生）。
    ExecutionSlotLimited,
    /// 组成漂移超阈（相对滚动基线）。
    CompositionChanged,
    /// 不合格窗（时长不足或 pops 低于 `min_pops`）。
    Insufficient,
    /// 合窗（空闲期多窗合并，时长 ≥ 2×window）。
    Coalesced,
    /// 保留位：Gate 3 切 q 后的冲刷窗（Gate 2 不产生）。
    Washout,
    /// 失真窗（内部溢出锁存或时钟回退）。
    Stale,
    /// 关闭刷新窗（`close` 时对未闭合余窗的一次性幂等 flush，中性）。
    CloseFlush,
}

/// 已闭合观测窗的只读快照（固定尺寸 POD，锁内拷贝、锁外交付）。
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct QWindowSnapshot {
    /// 窗序号（从 1 起；CloseFlush 不递增）。
    pub window_index: u64,
    /// 窗口内读取的 `sticky.q_limit`（供未来 generation 验证；Gate 2 恒等于静态
    /// `q_base`，绝不改写）。
    pub q_at_window: u32,
    /// q 代数（Gate 2 恒 1）。
    pub q_gen: u64,
    /// 窗时长（ns；时钟回退记 0）。
    pub duration_ns: u64,
    /// 窗内成功 pop 数。
    pub pops: u64,
    /// 窗内入桶数（`tier_arrivals` 之和）。
    pub arrivals: u64,
    /// 窗内认领空转次数（`claim_locked` 返回 None 的 worker 循环轮数）。
    pub claim_empty: u64,
    /// 认领尝试总数（`pops + claim_empty` 的饱和值）。
    pub claim_attempts: u64,
    /// 窗起点积压（`pending_total`）。
    pub backlog_start: u64,
    /// 窗终点积压（`pending_total`）。
    pub backlog_end: u64,
    /// 各重量档入桶数（`0..W` 有效）。
    pub tier_arrivals: [u64; W_MAX],
    /// 合格判定。
    pub qualification: WindowQualification,
    /// 是否关闭刷新窗（至多 1 个）。
    pub close_flush: bool,
    /// 内部溢出锁存（环形满/计数溢出后置位，此后快照恒 `Stale`）。
    pub overflow_latched: bool,
}

/// Gate 2 观测影执行器内运行态（仅 `q_obs.is_some()` 时存在，随 `SchedState` 在
/// `sched_mu` 下访问；全部普通整数，零原子、零热路径分配）。
pub(crate) struct QObsState {
    pub(crate) cfg: QShadowConfig,
    /// 定容快照环（build 期预分配；满即拒绝写入，绝不覆盖未读旧数据）。
    pub(crate) ring: VecDeque<QWindowSnapshot>,
    pub(crate) ring_cap: usize,
    pub(crate) win_open_at: Instant,
    pub(crate) win_index: u64,
    pub(crate) win_pops: u64,
    pub(crate) win_tier_arrivals: [u64; W_MAX],
    pub(crate) win_claim_empty: u64,
    pub(crate) backlog_start: u64,
    /// 关闭刷新幂等防重标志（`close_state != Open` 后首次闭合置位）。
    pub(crate) close_flushed: bool,
    pub(crate) ring_dropped: u64,
    pub(crate) overflow_latched: bool,
    /// 滚动基线运行和（最近 `QOBS_BASELINE_WINDOWS` 个 `BacklogSaturated` 窗）。
    baseline_sum: [u64; W_MAX],
    baseline_count: u32,
    baseline_slots: [[u64; W_MAX]; QOBS_BASELINE_WINDOWS],
    baseline_idx: usize,
}

impl QObsState {
    /// 构造（build 期一次性调用；环形缓冲就地预分配，运行期零分配）。
    pub(crate) fn new(now: Instant, cfg: QShadowConfig, initial_backlog: u64) -> Self {
        Self::with_ring_cap(now, cfg, initial_backlog, QOBS_RING_CAP)
    }

    /// 测试构造函数：允许注入小容量环形验证满拒绝/锁存语义。
    pub(crate) fn with_ring_cap(
        now: Instant,
        cfg: QShadowConfig,
        initial_backlog: u64,
        ring_cap: usize,
    ) -> Self {
        Self {
            ring: VecDeque::with_capacity(ring_cap),
            ring_cap,
            cfg,
            win_open_at: now,
            win_index: 1,
            win_pops: 0,
            win_tier_arrivals: [0; W_MAX],
            win_claim_empty: 0,
            backlog_start: initial_backlog,
            close_flushed: false,
            ring_dropped: 0,
            overflow_latched: false,
            baseline_sum: [0; W_MAX],
            baseline_count: 0,
            baseline_slots: [[0; W_MAX]; QOBS_BASELINE_WINDOWS],
            baseline_idx: 0,
        }
    }

    /// 已闭合快照（老 → 新）拷贝（`Executor::q_shadow_snapshots` 锁内调用）。
    pub(crate) fn snapshots(&self) -> Vec<QWindowSnapshot> {
        self.ring.iter().copied().collect()
    }

    /// 定容写环：满即拒绝（丢弃计数 +1 并锁存溢出），绝不覆盖未读旧数据。
    fn push_snapshot(&mut self, snap: QWindowSnapshot) {
        if self.ring.len() >= self.ring_cap {
            self.ring_dropped = self.ring_dropped.saturating_add(1);
            self.overflow_latched = true;
            return;
        }
        self.ring.push_back(snap);
    }

    /// 滚动基线均值（无合格窗时 `None`——分类器不判组成漂移）。
    fn baseline_mean(&self) -> Option<[u64; W_MAX]> {
        if self.baseline_count == 0 {
            return None;
        }
        let n = u64::from(self.baseline_count);
        Some(self.baseline_sum.map(|v| v / n))
    }

    /// 仅 `BacklogSaturated` 合格窗入基线；滑动窗口定长环形槽位 + 运行和出栈
    /// （零分配）。
    fn record_baseline(&mut self, tier_arrivals: [u64; W_MAX]) {
        if self.baseline_count == QOBS_BASELINE_WINDOWS as u32 {
            let old = self.baseline_slots[self.baseline_idx];
            for (sum, &old_v) in self.baseline_sum.iter_mut().zip(old.iter()) {
                *sum = sum.saturating_sub(old_v);
            }
        } else {
            self.baseline_count += 1;
        }
        self.baseline_slots[self.baseline_idx] = tier_arrivals;
        self.baseline_idx = (self.baseline_idx + 1) % QOBS_BASELINE_WINDOWS;
        for (sum, &v) in self.baseline_sum.iter_mut().zip(tier_arrivals.iter()) {
            *sum = sum.saturating_add(v);
        }
    }
}

/// 样本分类器（纯函数，可单测全分支）：按冻结优先级公式从上到下首个命中即返回。
///
/// - `clock_rollback`：窗口闭合处 `checked_duration_since` 失败时置位传入
///   （回退窗记 `duration_ns = 0`）。
/// - `backlog_min`：`B_min = max(N_workers, 1)`。
/// - `baseline_arrivals_mean`：滚动基线（无则不判组成漂移）。
/// - `baseline_mean_pops_per_ns`：保留参数（Gate 3 pops 速率基线接入；Gate 2
///   传 `None`，无独立执行槽信号，不强行触发 `ExecutionSlotLimited`）。
pub(crate) fn classify_q_window(
    cur: &QWindowSnapshot,
    clock_rollback: bool,
    backlog_min: u64,
    baseline_arrivals_mean: Option<&[u64; W_MAX]>,
    baseline_mean_pops_per_ns: Option<u64>,
    cfg: &QShadowConfig,
) -> WindowQualification {
    let _ = baseline_mean_pops_per_ns; // Gate 3 保留位（见 rustdoc）
    let window_ns = cfg.window.as_nanos();
    // 1. 内部溢出锁存（环形满/计数溢出）⇒ 失真
    if cur.overflow_latched {
        return WindowQualification::Stale;
    }
    // 2. 关闭刷新窗（中性）
    if cur.close_flush {
        return WindowQualification::CloseFlush;
    }
    // 3. 时钟回退 ⇒ 失真
    if clock_rollback {
        return WindowQualification::Stale;
    }
    // 4. 合窗（空闲期多窗合并；u128 防乘法溢出）
    if u128::from(cur.duration_ns) >= window_ns.saturating_mul(2) {
        return WindowQualification::Coalesced;
    }
    // 5. 不合格（时长不足或 pops 低于最小样本数）
    if u128::from(cur.duration_ns) < window_ns || cur.pops < u64::from(cfg.min_pops) {
        return WindowQualification::Insufficient;
    }
    // 6. 供给不足（低积压起止或认领空转）
    if cur.backlog_start < backlog_min || cur.backlog_end < backlog_min || cur.claim_empty > 0 {
        return WindowQualification::SupplyLimited;
    }
    // 7. 组成漂移（冻结公式 Σ|a_i·S0 − a0_i·S| / (S·S0)，permille；u128 中间量，
    //    S==0 || S0==0 无组成信号可比不判）
    if let Some(baseline) = baseline_arrivals_mean {
        let s: u128 = cur.tier_arrivals.iter().map(|&v| u128::from(v)).sum();
        let s0: u128 = baseline.iter().map(|&v| u128::from(v)).sum();
        if s == 0 || s0 == 0 {
            return WindowQualification::BacklogSaturated;
        }
        let mut num = 0u128;
        for (&a_i, &b_i) in cur.tier_arrivals.iter().zip(baseline.iter()) {
            let a = u128::from(a_i).checked_mul(s0);
            let b = u128::from(b_i).checked_mul(s);
            match (a, b) {
                (Some(x), Some(y)) => num = num.saturating_add(x.abs_diff(y)),
                // u128 乘积溢出 ⇒ 偏离必然远超任何 permille 阈值（保守判变，绝不 panic）
                _ => return WindowQualification::CompositionChanged,
            }
        }
        let drift_pm = match s.checked_mul(s0) {
            Some(d) => num.saturating_mul(1_000) / d,
            None => return WindowQualification::CompositionChanged,
        };
        if drift_pm > u128::from(cfg.drift_threshold_pm) {
            return WindowQualification::CompositionChanged;
        }
    }
    // 8. 其余 ⇒ 饱和合格窗
    WindowQualification::BacklogSaturated
}

/// pop 成功记账（`pop_bucket_and_account_locked` 调用；`now` 复用 pop 已读时钟，
/// 零额外读钟）：先闭合到期窗口，再把本次 pop 记入当前窗。arrivals 只在提交
/// 入桶路径记账（单任务 + 批次收口），pop 路径绝不重复计 arrivals。
pub(crate) fn q_obs_note_pop_locked(s: &mut SchedState, now: Instant) {
    q_obs_check_window_locked(s, now);
    if let Some(q) = s.q_obs.as_mut() {
        q.win_pops = q.win_pops.saturating_add(1);
    }
}

/// 认领空转记账（worker 主循环 claim None 冷门分支调用）。
pub(crate) fn q_obs_note_claim_empty_locked(s: &mut SchedState) {
    if let Some(q) = s.q_obs.as_mut() {
        q.win_claim_empty = q.win_claim_empty.saturating_add(1);
    }
}

/// 批次提交入桶记账（`submit_items_core` B1 后调用；按类计数表一次性累加，
/// 不读钟、不用原子）。
pub(crate) fn q_obs_note_batch_arrivals_locked(s: &mut SchedState, cnt: &[[usize; K_MAX]; W_MAX]) {
    let (w, k) = (s.w, s.k);
    if let Some(q) = s.q_obs.as_mut() {
        for (t, row) in cnt.iter().enumerate().take(w) {
            for &n_c in row.iter().take(k) {
                if n_c > 0 {
                    q.win_tier_arrivals[t] = q.win_tier_arrivals[t].saturating_add(n_c as u64);
                }
            }
        }
    }
}

/// 窗口到期或进入关闭态时在同一 `sched_mu` 临界区闭合；返回是否写入了一条记录。
/// 关闭态 flush 一次性幂等（`close_flushed` 防重，参照 ADP-A 同名纪律、状态存
/// `QObsState` 自己的字段）。
pub(crate) fn q_obs_check_window_locked(s: &mut SchedState, now: Instant) -> bool {
    let Some(q) = s.q_obs.as_ref() else {
        return false;
    };
    let closing = s.close_state != CloseState::Open;
    if closing && q.close_flushed {
        return false;
    }
    let due = closing
        || now
            .checked_duration_since(q.win_open_at)
            .is_none_or(|d| d.as_nanos() >= q.cfg.window.as_nanos());
    if due {
        q_obs_close_window_locked(s, now, closing);
        true
    } else {
        false
    }
}

/// 空闲限时 park 余量（worker 主循环 claim None 冷门分支一次读钟后计算）：
/// 空闲期窗口按墙钟到期闭合，产出 `SupplyLimited` 标签。
pub(crate) fn q_obs_window_rem(s: &SchedState, now: Instant) -> Duration {
    let Some(q) = s.q_obs.as_ref() else {
        return Duration::from_millis(1);
    };
    let elapsed_ns = now
        .checked_duration_since(q.win_open_at)
        .map_or(0, |d| d.as_nanos());
    let rem_ns = q
        .cfg
        .window
        .as_nanos()
        .saturating_sub(elapsed_ns)
        .min(u128::from(u64::MAX)) as u64;
    Duration::from_nanos(rem_ns.max(1))
}

/// 窗口闭合（严格在同一 `sched_mu` 临界区内；`now` 由调用方只读一次传入）：
/// 组装 POD 快照 → 分类 → 入滚动基线 → 定容写环 → 清零开新窗（CloseFlush 不开新窗）。
fn q_obs_close_window_locked(s: &mut SchedState, now: Instant, close_flush: bool) {
    let backlog_now = s.pending_total as u64;
    let workers = s.workers_alive as u64;
    let q_limit_at_window = s.sticky.q_limit;
    let Some(q) = s.q_obs.as_mut() else {
        return;
    };
    let clock_rollback = now.checked_duration_since(q.win_open_at).is_none();
    let duration_ns = now
        .checked_duration_since(q.win_open_at)
        .map_or(0, |d| d.as_nanos().min(u128::from(u64::MAX)) as u64);
    let arrivals = q
        .win_tier_arrivals
        .iter()
        .fold(0u64, |acc, &v| acc.saturating_add(v));
    let snap = QWindowSnapshot {
        window_index: q.win_index,
        q_at_window: q_limit_at_window,
        q_gen: QOBS_Q_GEN,
        duration_ns,
        pops: q.win_pops,
        arrivals,
        claim_empty: q.win_claim_empty,
        claim_attempts: q.win_pops.saturating_add(q.win_claim_empty),
        backlog_start: q.backlog_start,
        backlog_end: backlog_now,
        tier_arrivals: q.win_tier_arrivals,
        qualification: WindowQualification::Insufficient,
        close_flush,
        overflow_latched: q.overflow_latched,
    };
    let baseline = q.baseline_mean();
    let mut snap = snap;
    snap.qualification = classify_q_window(
        &snap,
        clock_rollback,
        workers.max(1),
        baseline.as_ref(),
        None,
        &q.cfg,
    );
    if snap.qualification == WindowQualification::BacklogSaturated {
        q.record_baseline(snap.tier_arrivals);
    }
    q.push_snapshot(snap);
    // 清零窗口计数、置窗口起点（CloseFlush 不开启新窗）
    q.win_pops = 0;
    q.win_tier_arrivals = [0; W_MAX];
    q.win_claim_empty = 0;
    q.backlog_start = backlog_now;
    q.win_open_at = now;
    if close_flush {
        q.close_flushed = true;
    } else {
        q.win_index = q.win_index.saturating_add(1);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::{Duration, Instant};

    use super::super::core::lock;
    use super::*;
    use crate::tiered_basin::{
        BasinClock, CancelToken, CloseMode, ClosePoolPolicy, ExecutorBuilder, StickyMode,
        SubmitItem, SubmitOptions, TaskExit,
    };

    fn cfg() -> QShadowConfig {
        QShadowConfig::new(Duration::from_millis(10), 64, 200)
    }

    /// 规范饱和合格窗基座：duration == window、pops ≥ min_pops、积压 ≥ B_min、
    /// claim_empty == 0 → 无基线时分类为 `BacklogSaturated`。
    fn base_snap() -> QWindowSnapshot {
        QWindowSnapshot {
            window_index: 1,
            q_at_window: 4,
            q_gen: QOBS_Q_GEN,
            duration_ns: 10_000_000,
            pops: 100,
            arrivals: 100,
            claim_empty: 0,
            claim_attempts: 100,
            backlog_start: 50,
            backlog_end: 50,
            tier_arrivals: [100, 0, 0, 0, 0, 0, 0, 0],
            qualification: WindowQualification::Insufficient,
            close_flush: false,
            overflow_latched: false,
        }
    }

    fn classify(snap: &QWindowSnapshot, baseline: Option<&[u64; W_MAX]>) -> WindowQualification {
        classify_q_window(snap, false, 4, baseline, None, &cfg())
    }

    // ---- 分类器：优先级顺序逐分支 ----

    #[test]
    fn classify_overflow_latched_beats_close_flush() {
        let mut s = base_snap();
        s.overflow_latched = true;
        assert_eq!(classify(&s, None), WindowQualification::Stale);
        s.close_flush = true;
        assert_eq!(
            classify(&s, None),
            WindowQualification::Stale,
            "优先级 1 > 2"
        );
    }

    #[test]
    fn classify_close_flush_neutral() {
        let mut s = base_snap();
        s.close_flush = true;
        assert_eq!(classify(&s, None), WindowQualification::CloseFlush);
        // close_flush 不入基线（分类非 BacklogSaturated 的推论由 close 路径保证）
    }

    #[test]
    fn classify_clock_rollback_stale() {
        let mut s = base_snap();
        s.duration_ns = 0; // 回退窗记 0
        assert_eq!(
            classify_q_window(&s, true, 4, None, None, &cfg()),
            WindowQualification::Stale
        );
        // 回退优先于合窗：duration 巨大但 rollback 仍 Stale
        let mut s2 = base_snap();
        s2.duration_ns = u64::MAX;
        assert_eq!(
            classify_q_window(&s2, true, 4, None, None, &cfg()),
            WindowQualification::Stale
        );
    }

    #[test]
    fn classify_coalesced_priority_over_supply_limited() {
        let mut s = base_snap();
        s.duration_ns = 20_000_000; // == 2×window
        s.claim_empty = 5; // 同时满足 SupplyLimited 信号
        assert_eq!(
            classify(&s, None),
            WindowQualification::Coalesced,
            "优先级 4 > 6"
        );
        let mut s2 = base_snap();
        s2.duration_ns = u64::MAX;
        assert_eq!(
            classify(&s2, None),
            WindowQualification::Coalesced,
            "u64::MAX 不 panic"
        );
    }

    #[test]
    fn classify_insufficient_short_or_sparse() {
        let mut s = base_snap();
        s.duration_ns = 9_999_999; // < window
        assert_eq!(classify(&s, None), WindowQualification::Insufficient);
        let mut s2 = base_snap();
        s2.pops = 63; // < min_pops(64)
        assert_eq!(classify(&s2, None), WindowQualification::Insufficient);
    }

    #[test]
    fn classify_supply_limited_low_backlog_or_claim_empty() {
        let mut s = base_snap();
        s.backlog_end = 3; // < B_min(4)
        assert_eq!(classify(&s, None), WindowQualification::SupplyLimited);
        let mut s2 = base_snap();
        s2.backlog_start = 0;
        assert_eq!(classify(&s2, None), WindowQualification::SupplyLimited);
        let mut s3 = base_snap();
        s3.claim_empty = 1;
        assert_eq!(classify(&s3, None), WindowQualification::SupplyLimited);
    }

    #[test]
    fn classify_no_baseline_skips_drift() {
        // 规范窗 + 基线 None ⇒ 不判组成漂移，直接饱和合格
        assert_eq!(
            classify(&base_snap(), None),
            WindowQualification::BacklogSaturated
        );
    }

    #[test]
    fn classify_drift_boundary_and_composition_changed() {
        let baseline = [100u64, 100, 0, 0, 0, 0, 0, 0];
        // 同组成 ⇒ drift 0 ⇒ 饱和合格
        let mut same = base_snap();
        same.tier_arrivals = [90u64, 90, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            classify(&same, Some(&baseline)),
            WindowQualification::BacklogSaturated
        );
        // 全偏移（|a·S0 − a0·S| = S·S0 ⇒ 1000‰）> 200 ⇒ CompositionChanged
        let mut all = base_snap();
        all.tier_arrivals = [100u64, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            classify(&all, Some(&baseline)),
            WindowQualification::CompositionChanged
        );
        // 恰在阈值（drift == 200）不判变：a=[80,20] 对 baseline=[100,100]
        // drift = |80·200−100·100|+|20·200−100·100| = 6000+6000 = 12000，S·S0=200·200=40000
        // ⇒ 300‰ > 200；改用 [78,22]：|78·200−10000|+|22·200−10000| = 5600+5600=11200 ⇒ 280‰。
        // 取 drift 恰 200 的组成：a=[95,5] ⇒ 1000+9000=10000? 否；直接断言严格大于：
        let mut half = base_snap();
        half.tier_arrivals = [99u64, 1, 0, 0, 0, 0, 0, 0];
        // drift = |99·200−100·100|+|1·200−100·100| = 9800+9800 = 19600 / 40000 = 490‰ > 200
        assert_eq!(
            classify(&half, Some(&baseline)),
            WindowQualification::CompositionChanged
        );
        // 阈值上界：drift_threshold_pm = 1000 时全偏移恰等（不严格大于）⇒ 饱和合格
        let cfg_hi = QShadowConfig::new(Duration::from_millis(10), 64, 1000);
        assert_eq!(
            classify_q_window(&all, false, 4, Some(&baseline), None, &cfg_hi),
            WindowQualification::BacklogSaturated,
            "drift == 1000 不严格大于阈值"
        );
    }

    #[test]
    fn classify_zero_sum_no_division_panic() {
        let baseline = [0u64; W_MAX];
        let mut s = base_snap();
        s.tier_arrivals = [0; W_MAX]; // S == 0
        assert_eq!(
            classify(&s, Some(&baseline)),
            WindowQualification::BacklogSaturated
        );
        let s2 = base_snap();
        // S0 == 0（基线全零）而 S > 0
        assert_eq!(
            classify(&s2, Some(&baseline)),
            WindowQualification::BacklogSaturated
        );
    }

    #[test]
    fn classify_u64_max_inputs_no_panic() {
        let huge = [u64::MAX; W_MAX];
        let mut s = base_snap();
        s.tier_arrivals = [u64::MAX; W_MAX];
        // 全部乘积溢出 u128 ⇒ 保守 CompositionChanged，绝不 panic
        assert_eq!(
            classify(&s, Some(&huge)),
            WindowQualification::CompositionChanged
        );
        let mut s3 = base_snap();
        s3.tier_arrivals = [u64::MAX, 1, 0, 0, 0, 0, 0, 0];
        assert_eq!(
            classify(&s3, Some(&huge)),
            WindowQualification::CompositionChanged,
            "duration 正常窗的大数漂移走规则 7（u64::MAX duration 的窗已由规则 4 判 Coalesced）"
        );
    }

    #[test]
    fn classify_duration_boundaries() {
        // duration == window 恰达标（不 Insufficient）
        let s = base_snap();
        assert_eq!(classify(&s, None), WindowQualification::BacklogSaturated);
        // duration == 2×window − 1ns 仍非合窗
        let mut s2 = base_snap();
        s2.duration_ns = 19_999_999;
        assert_eq!(classify(&s2, None), WindowQualification::BacklogSaturated);
    }

    #[test]
    fn config_range_validation() {
        assert!(cfg().validate_ranges());
        assert!(QShadowConfig::default().validate_ranges());
        assert!(!QShadowConfig::new(Duration::from_millis(4), 1, 200).validate_ranges());
        assert!(!QShadowConfig::new(Duration::from_secs(11), 1, 200).validate_ranges());
        assert!(!QShadowConfig::new(Duration::from_millis(5), 0, 200).validate_ranges());
        assert!(!QShadowConfig::new(Duration::from_millis(5), 1, 0).validate_ranges());
        assert!(!QShadowConfig::new(Duration::from_millis(5), 1, 1001).validate_ranges());
        assert!(QShadowConfig::new(Duration::from_millis(5), 1, 1).validate_ranges());
        assert!(QShadowConfig::new(Duration::from_secs(10), 1, 1000).validate_ranges());
    }

    // ---- QObsState：定容环满拒绝 + 滚动基线滑出 ----

    #[test]
    fn ring_full_rejects_and_latches_stale() {
        let mut q = QObsState::with_ring_cap(Instant::now(), cfg(), 0, 2);
        for idx in 0..2u64 {
            let mut s = base_snap();
            s.window_index = idx + 1;
            s.overflow_latched = false;
            q.push_snapshot(s);
        }
        assert_eq!(q.ring.len(), 2);
        assert_eq!(q.ring_dropped, 0);
        assert!(!q.overflow_latched);
        q.push_snapshot(base_snap());
        assert_eq!(q.ring.len(), 2, "满后拒绝写入，绝不覆盖未读旧数据");
        assert_eq!(q.ring_dropped, 1);
        assert!(q.overflow_latched);
        // 锁存后：分类器把 overflow_latched 快照判 Stale（规则 1）
        let mut latched = base_snap();
        latched.overflow_latched = true;
        assert_eq!(classify(&latched, None), WindowQualification::Stale);
        q.push_snapshot(base_snap());
        assert_eq!(q.ring_dropped, 2);
    }

    #[test]
    fn baseline_sliding_mean_evicts_oldest() {
        let mut q = QObsState::with_ring_cap(Instant::now(), cfg(), 0, 4);
        for r in 0..18u64 {
            let mut arr = [0u64; W_MAX];
            arr[0] = (r + 1) * 16; // 第 r 窗 tier0 arrivals
            q.record_baseline(arr);
        }
        // 最近 16 窗 = r∈[2,17] ⇒ mean = sum(48..=288 step16)/16 = 168
        let mean = q.baseline_mean().expect("baseline ready");
        assert_eq!(mean[0], 168);
        assert_eq!(q.baseline_count, 16);
        assert_eq!(mean[1], 0);
        let empty = QObsState::with_ring_cap(Instant::now(), cfg(), 0, 4);
        assert!(empty.baseline_mean().is_none(), "无合格窗不产基线");
    }

    // ---- 执行器级（单 worker 确定性）：只观测不改 q + 账本守恒 ----

    #[derive(Clone)]
    struct StepClock {
        now: Arc<Mutex<Instant>>,
    }

    impl StepClock {
        fn new() -> Self {
            Self {
                now: Arc::new(Mutex::new(Instant::now())),
            }
        }

        fn advance(&self, d: Duration) {
            let mut g = self.now.lock().unwrap_or_else(PoisonError::into_inner);
            *g += d;
        }
    }

    impl BasinClock for StepClock {
        fn now(&self) -> Instant {
            *self.now.lock().unwrap_or_else(PoisonError::into_inner)
        }
    }

    fn q_builder(clock: &StepClock, workers: usize) -> ExecutorBuilder {
        ExecutorBuilder::new(2, 2)
            .sticky_mode(StickyMode::BoundedStickyImmersion {
                max_batch_q: 4,
                max_slice_t: Duration::from_secs(3600),
            })
            .fairness_dispatch_cap(Some(16))
            .close_pool_policy(ClosePoolPolicy::DropOnReturn)
            .worker_count(workers)
            .with_clock(clock.clone())
            .with_q_shadow(QShadowConfig::new(Duration::from_millis(10), 1, 1000))
    }

    /// 闸门阻塞任务：job 先登记 entered 再阻塞在通道上（gate1 确定性模式）。
    fn hold_submit<H: Send + Sync + 'static>(
        ex: &crate::tiered_basin::Executor,
        opts: SubmitOptions,
        handle: H,
    ) -> std::sync::mpsc::Sender<()> {
        use std::sync::mpsc::channel;
        let (tx, rx) = channel::<()>();
        let entered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let e = Arc::clone(&entered);
        let _ = ex
            .submit(SubmitItem {
                options: opts,
                handle,
                job: move |_tok: CancelToken, _h: H| {
                    e.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let _ = rx.recv();
                    TaskExit::Completed(())
                },
            })
            .expect("hold submit");
        tx
    }

    /// 单 worker + 闸门 + 注入时钟：pop 全部入账守恒（Σ snapshot.pops + 无未闭合
    /// 残留 == 11）、close flush 恰 1 个、运行期 `sticky.q_limit` 恒不变。
    #[test]
    fn q_obs_conservation_close_flush_once_and_q_limit_invariant() {
        let clock = StepClock::new();
        let ex = q_builder(&clock, 1).build().expect("build");
        let c0 = ex.class_id(0).expect("class 0");
        let c1 = ex.class_id(1).expect("class 1");
        let opts = |cid, tier: u8| SubmitOptions {
            weight_tier: tier,
            class_id: cid,
            cancellable: false,
        };
        {
            let g = lock(&ex.core.sched_mu);
            assert!(g.q_obs.is_some());
            assert_eq!(g.sticky.q_limit, 4, "观测影绝不改 sticky.q_limit");
        }
        let release = hold_submit(&ex, opts(c0, 0), 100u64);
        let mut handles = Vec::new();
        for i in 0..10u64 {
            let h = ex
                .submit(SubmitItem {
                    options: opts(if i % 2 == 0 { c0 } else { c1 }, (i % 2) as u8),
                    handle: i,
                    job: move |_tok: CancelToken, v: u64| TaskExit::Completed(v),
                })
                .expect("submit");
            handles.push(h);
        }
        // worker 已被 hold 占住：推进时钟后放行，pop 阶段窗口因注入时钟到期闭合
        {
            let g = lock(&ex.core.sched_mu);
            assert_eq!(g.sticky.q_limit, 4, "运行期 q_limit 恒不变");
            assert!(g.q_obs.is_some());
        }
        clock.advance(Duration::from_millis(30));
        release.send(()).expect("release hold");
        for (i, h) in handles.iter().enumerate() {
            assert_eq!(
                h.wait_timeout(Duration::from_secs(5)),
                crate::tiered_basin::WaitOutcome::Completed(i as u64),
                "task {i} completed"
            );
        }
        // close(Drain)：唤醒 worker → claim None 分支在退出检查前执行 close flush
        assert!(ex.close(CloseMode::Drain));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let alive = {
                let g = lock(&ex.core.sched_mu);
                g.workers_alive
            };
            if alive == 0 {
                break;
            }
            assert!(Instant::now() < deadline, "worker did not exit");
            std::thread::yield_now();
        }
        let snaps = ex.q_shadow_snapshots();
        let total_pops: u64 = snaps.iter().map(|s| s.pops).sum();
        assert_eq!(total_pops, 11, "Σ pops == 1 hold + 10 plain（账本守恒）");
        let total_arrivals: u64 = snaps.iter().map(|s| s.arrivals).sum();
        assert_eq!(total_arrivals, 11, "Σ arrivals == 全部提交");
        let flush_count = snaps.iter().filter(|s| s.close_flush).count();
        assert_eq!(flush_count, 1, "close flush 恰 1 个");
        assert_eq!(ex.q_shadow_ring_dropped(), 0);
        for s in &snaps {
            assert_eq!(s.q_at_window, 4, "快照 q_at_window 恒等于静态 q_base");
            assert_eq!(s.q_gen, 1);
        }
        let report = ex.join();
        assert_eq!(report.completed_total, 11);
    }

    /// 与 ADP-A 同开：两者各自产生窗口记录、互不读写对方状态、`sticky.q_limit`
    /// 恒不变（ADR-A 隔离 + 只观测铁律）。
    #[cfg(feature = "adaptive-policy")]
    #[test]
    fn q_obs_and_adp_a_coexist_without_interference() {
        use crate::tiered_basin::TieredBasinAdaptivePolicy;
        let policy = TieredBasinAdaptivePolicy {
            q_ladder: vec![4, 8],
            window_ns: 10_000_000,
            min_samples: 4,
            rise_backlog_permille: 600,
            down_backlog_permille: 200,
            min_idle_ratio_permille: 800,
            rise_streak: 1,
            down_streak: 1,
            cooldown_windows: 0,
            switch_budget_per_epoch: 16,
            epoch_windows: 64,
            ring_cap: 64,
        };
        // 双影窗口都按墙钟闭合——用默认系统时钟（注入假时钟不推进则永不到期）
        let ex = ExecutorBuilder::new(2, 2)
            .sticky_mode(StickyMode::BoundedStickyImmersion {
                max_batch_q: 4,
                max_slice_t: Duration::from_secs(3600),
            })
            .fairness_dispatch_cap(Some(16))
            .close_pool_policy(ClosePoolPolicy::DropOnReturn)
            .worker_count(4)
            .with_q_shadow(QShadowConfig::new(Duration::from_millis(10), 1, 1000))
            .adaptive_policy(policy)
            .build()
            .expect("build");
        let c0 = ex.class_id(0).expect("class 0");
        let mut handles = Vec::new();
        for i in 0..200u64 {
            let h = ex
                .submit(SubmitItem {
                    options: SubmitOptions {
                        weight_tier: (i % 2) as u8,
                        class_id: c0,
                        cancellable: false,
                    },
                    handle: i,
                    job: move |_tok: CancelToken, v: u64| {
                        let mut acc = 0u64;
                        for k in 0..2_000u64 {
                            acc = acc.wrapping_add(k ^ v);
                        }
                        std::hint::black_box(acc);
                        TaskExit::Completed(v)
                    },
                })
                .expect("submit");
            handles.push((i, h));
        }
        for (i, h) in handles {
            assert_eq!(
                h.wait_timeout(Duration::from_secs(10)),
                crate::tiered_basin::WaitOutcome::Completed(i),
                "task {i} completed"
            );
        }
        // 两影窗口都在空闲 park 唤醒点按墙钟闭合（10ms 窗）——有界轮询等待产窗
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let (written, _) = ex.adaptive_policy_log_stats();
            let q_ready = !ex.q_shadow_snapshots().is_empty();
            if written > 0 && q_ready {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "双影未产窗：adp={written} q_ready={q_ready}"
            );
            std::thread::yield_now();
        }
        let (written, _) = ex.adaptive_policy_log_stats();
        assert!(written > 0, "ADP-A 仍正常产窗");
        assert!(!ex.q_shadow_snapshots().is_empty(), "q_obs 仍正常产窗");
        {
            let g = lock(&ex.core.sched_mu);
            assert!(g.adp.is_some() && g.q_obs.is_some());
            assert_eq!(g.sticky.q_limit, 4, "双影同开 q_limit 恒不变");
        }
        ex.join();
    }
}
