//! #363 Rev.3 Gate 2 观测影（Q Shadow / `q_obs`）：按时间窗累计 arrivals / pops /
//! 认领空转与积压起止，闭合窗口产出合格判定快照（`WindowQualification`）。
//!
//! **只观测铁律（契约硬规则）**：q_obs 绝不写 `sticky.q_limit`、绝不改任务选择、
//! 绝不读写 ADP-A（`s.adp` / `a.ledger` / `DecisionRing`）任何状态——与
//! `adaptive-policy` 同开时互不干扰（ADR-A 隔离）。所有状态集中在 `SchedState`
//! 的 `Option<Box<QObsState>>`（`#[cfg(feature = "q-adaptive")]` 门控）：未开
//! feature 零字段零开销；开了未配置恒 `None`（热路径一次指针判空直通）。
//!
//! 热路径纪律（Rev.3.3.A.1）：成功 pop 路径零读钟、零 `Duration`/u128 运算、
//! 零 4KB 数组写——只做 `win_pops += 1` 与 `pops_since_win_check += 1` 两个
//! 标量自增，每 16 次成功 pop 摊销一次「到期点整数比较」（对齐 ADP-A
//! `pops_since_window_check >= 16` 先例）；claim 返回 None 冷门分支照旧逐次
//! 检查到期与关闭态（非热路径）。运行期窗口闭合只做普通整数拷贝/清零 +
//! 写预分配定容环形（满即拒绝并锁存 `overflow_latched`，绝不扩容分配）。
//! 到期判断用闭窗时预计算的 `win_due_at: Instant` 整数比较，热路径绝不做
//! `checked_duration_since` / `Duration::as_nanos()`。16-pop 摊销使闭合滞后至多
//! 15 pop；慢流（pop 间距大于 window/15）的窗口可能以 `>= 2×window` 闭合而判
//! `Coalesced`（排除失真拉长样本，属预期分类语义）。
//!
//! # 联合 (tier, class) 构成画像（Rev.3）
//!
//! 入桶记账按 `(t, c)` 桶精确落到 `joint_arrivals` 定长向量（`idx = t * K_MAX + c`，
//! 行跨度 `K_MAX = 64`；未用槽恒 0）；pop 侧只维护 `pops` 标量（Rev.3.5：Gate 2
//! 无 pops 护栏，不记联合出桶向量）。组成漂移按 512 槽联合入桶向量对滚动基线
//! 判 L1 距离——**同 tier 内 class mix 变化可被识别**（tier 级聚合会把它抹平，
//! 这是 Rev.3 强制 joint profile 的核心动机）。
//!
//! # 内存预算（build 期一次分配，运行期零扩容）
//!
//! - `size_of::<QWindowSnapshot>()` ≈ 4.2KB（实测 4184B：一个 `[u64; 512]`
//!   联合入桶向量 + 标量组；实测字节数由 lib 测试 `snapshot_size_budget`
//!   断言留档）。
//! - 快照环形定容 `QShadowConfig::ring_capacity`（默认 512 槽 ≈ 2.1MB，
//!   硬上限 1024 槽 ≈ 4.2MB）：`build` 时 `VecDeque::with_capacity(cap)` 一次
//!   分配；满即拒绝写新快照（`ring_dropped += 1`、锁存 `overflow_latched`），
//!   后续快照恒 `Stale`，绝不覆盖未读旧数据。
//! - 滚动构成基线：最近 16 个 `BacklogSaturated` 窗的 `joint_arrivals` 均值
//!   向量，定长滑环 `[[u64; 512]; 16]` = 64KB，build 期随 `QObsState` 一次分配。
//!
//! # close-flush 后的 drain 尾窗（M-1 明示契约）
//!
//! close-flush 之后进入 Closing 的 drain 尾 pop 只推进账本不再产新快照（终端
//! 中性窗尾，其 pop 计入永不闭合的死窗），故带积压 `close(Drain)` 时
//! `Σ snapshot.pops` 可能小于最终完成数；守恒校验应在自然完成后 close，或按
//! terminal 总数核对，不要对「close 后的快照总和」做守恒断言。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::core::{CloseState, SchedState};
use super::{K_MAX, W_MAX};

/// 联合 (tier, class) 向量槽位数：`W_MAX * K_MAX = 8 * 64 = 512`，
/// `idx = t * K_MAX + c`（行跨度 = 每行类数上限）。
pub(crate) const JOINT_LEN: usize = W_MAX * K_MAX;
/// 滚动组成基线的滑动窗口数（最近 N 个 `BacklogSaturated` 合格窗）。
const QOBS_BASELINE_WINDOWS: usize = 16;
/// 成功 pop 路径的到期检查摊销步长（Rev.3.3.A.1；与 ADP-A
/// `pops_since_window_check >= 16` 先例对齐）。
const QOBS_POP_CHECK_AMORTIZE: u32 = 16;
/// Gate 2 不改 q：`q_gen` 恒 1（Gate 3 才切 `q_limit`，届时写路径递增）。
pub(crate) const QOBS_Q_GEN: u64 = 1;

/// Gate 2 观测影配置（builder 经 [`super::ExecutorBuilder::with_q_shadow`] 注入，
/// `build` 期校验；校验失败映射既有 `ConfigError` 变体防 semver 破坏）。
///
/// 数值域：`5ms <= window <= 10s`、`min_pops >= 1`、`min_arrivals >= 1`、
/// `1 <= drift_threshold_pm <= 2000`、`64 <= ring_capacity <= 1024`。
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QShadowConfig {
    /// 观测窗时长。
    pub window: Duration,
    /// 窗口合格所需最小 pop 数（低于即第 7 级 `Insufficient`）。
    pub min_pops: u32,
    /// 窗口进入组成漂移判定与合格所需最小入桶数（低于即第 7 级
    /// `Insufficient`，且跳过 drift 判定——样本过稀无组成信号可比）。
    pub min_arrivals: u32,
    /// 组成漂移阈值（permille，严格大于才判 `CompositionChanged`）。
    ///
    /// 域 `1..=2000` 依据：漂移量是两个概率分布的 L1 距离
    /// `Σ|a_i/S − a0_i/S0|`（permille 化后 ∈ `[0, 2000]`——两个分布完全不相交
    /// 时 L1 = 2 = 2000‰），理论可取到 2000，允许重校准取高阈值。
    pub drift_threshold_pm: u32,
    /// 快照环形容量（`64..=1024`）。默认 512 槽 ≈ 2.1MB，硬上限 1024 槽
    /// ≈ 4.2MB；build 期一次分配，运行期绝不扩容。
    pub ring_capacity: usize,
}

impl QShadowConfig {
    /// 三参便捷构造（绕 [`Default`] 默认值）：`min_arrivals` 取 `min_pops`、
    /// `ring_capacity` 取默认 512；细粒度用 pub 字段直接改（或
    /// [`Self::with_ring_capacity`]）。
    pub fn new(window: Duration, min_pops: u32, drift_threshold_pm: u32) -> Self {
        Self {
            window,
            min_pops,
            min_arrivals: min_pops,
            drift_threshold_pm,
            ring_capacity: 512,
        }
    }

    /// 链式设置快照环形容量（其余字段不变）。
    pub fn with_ring_capacity(mut self, ring_capacity: usize) -> Self {
        self.ring_capacity = ring_capacity;
        self
    }

    /// 数值域校验（`build` 期调用；前置依赖 sticky/fairness 校验由 builder 负责）。
    pub(crate) fn validate_ranges(&self) -> bool {
        (Duration::from_millis(5)..=Duration::from_secs(10)).contains(&self.window)
            && self.min_pops >= 1
            && self.min_arrivals >= 1
            && (1..=2000).contains(&self.drift_threshold_pm)
            && (64..=1024).contains(&self.ring_capacity)
    }
}

impl Default for QShadowConfig {
    /// 冻结默认参数表：50ms 窗 / 64 最小 pop / 64 最小 arrivals / 200‰ 组成漂移
    /// 阈值 / 512 槽环形。
    fn default() -> Self {
        Self {
            window: Duration::from_millis(50),
            min_pops: 64,
            min_arrivals: 64,
            drift_threshold_pm: 200,
            ring_capacity: 512,
        }
    }
}

/// 单窗合格判定（Rev.3.2 + R3-C2 冻结优先级，从上到下首个命中即返回）。
///
/// `Washout`（Gate 3 切 q 后冲刷窗）与 `TransitionContaminated`（Gate 3 切 q
/// 后迁移污染窗）为保留位：Gate 2 分类器不产生二者，仅供下游枚举穷举预留。
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum WindowQualification {
    /// 饱和合格窗（基线组成信号来源）。
    BacklogSaturated,
    /// 供给不足（认领空转 > 0 或积压起/止为 0；`B_min` 固定 1）。
    SupplyLimited,
    /// 组成漂移超阈（联合 (tier,class) 向量相对滚动基线）。
    CompositionChanged,
    /// 不合格窗（时长不足 / pops 低于 `min_pops` / arrivals 低于 `min_arrivals`）。
    Insufficient,
    /// 合窗（空闲期多窗合并，时长 ≥ 2×window）。
    Coalesced,
    /// 失真窗（溢出锁存 / 时钟回退 / backlog 守恒破坏）。
    Stale,
    /// 保留位：Gate 3 切 q 后的冲刷窗（Gate 2 分类器不产生）。
    Washout,
    /// 保留位：Gate 3 切 q 后的迁移污染窗（Gate 2 分类器不产生）。
    TransitionContaminated,
    /// 关闭刷新窗（`close` 时对未闭合余窗的一次性幂等 flush，中性）。
    CloseFlush,
}

/// 已闭合观测窗的只读快照（固定尺寸 POD，锁内拷贝、锁外交付；≈4.2KB，实测
/// 4184B，内存预算见模块 rustdoc）。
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
    /// 窗内入桶数（`joint_arrivals` 有效元素之和，饱和累加）。
    pub arrivals: u64,
    /// 窗内认领空转次数（`claim_locked` 返回 None 的 worker 循环轮数，含限时
    /// park 超时唤醒后的真实重查认领）。
    pub claim_empty: u64,
    /// 认领尝试总数（`pops + claim_empty` 的饱和值）。
    pub claim_attempts: u64,
    /// 窗起点积压（`pending_total`）。
    pub backlog_start: u64,
    /// 窗终点积压（`pending_total`）。
    pub backlog_end: u64,
    /// 联合 (tier, class) 入桶数：`idx = t * 64 + c`（`K_MAX = 64` 行跨度），
    /// 其余槽恒 0。
    pub joint_arrivals: [u64; 512],
    /// 迁移期认领数（Gate 2 恒 0，Gate 3 才写）。
    pub transition_claims: u64,
    /// 合格判定。
    pub qualification: WindowQualification,
    /// 是否关闭刷新窗（至多 1 个）。
    pub close_flush: bool,
    /// 内部溢出锁存（环形满/计数溢出后置位，此后快照恒 `Stale`）。
    pub overflow_latched: bool,
}

/// Gate 2 观测影执行器内运行态（仅 `q_obs.is_some()` 时存在，随 `SchedState` 在
/// `sched_mu` 下访问；全部普通整数，零原子、零热路径分配）。整体经 `Box` 堆
/// 装箱（含 64KB 基线滑环），build 期一次性构造。
pub(crate) struct QObsState {
    pub(crate) cfg: QShadowConfig,
    /// 定容快照环（build 期按 `cfg.ring_capacity` 一次预分配；满即拒绝写入，
    /// 绝不覆盖未读旧数据）。
    pub(crate) ring: VecDeque<QWindowSnapshot>,
    pub(crate) ring_cap: usize,
    pub(crate) win_open_at: Instant,
    /// 当前窗到期点（开/闭窗时一次 `+ cfg.window` 预计算；热路径到期判断只做
    /// `now >= win_due_at` 整数比较，绝不做 `Duration` 运算）。
    pub(crate) win_due_at: Instant,
    pub(crate) win_index: u64,
    pub(crate) win_pops: u64,
    /// 成功 pop 路径的到期检查摊销计数（每 `QOBS_POP_CHECK_AMORTIZE` 次清零并
    /// 检查一次到期/关闭态）。
    pub(crate) pops_since_win_check: u32,
    /// 当前窗联合 (tier, class) 入桶向量（`idx = t * K_MAX + c`）。
    pub(crate) win_joint_arrivals: [u64; JOINT_LEN],
    /// 当前窗入桶总数标量（提交路径增量维护；闭窗直接读，避免 512 元素扫描）。
    pub(crate) win_arrivals_sum: u64,
    pub(crate) win_claim_empty: u64,
    pub(crate) backlog_start: u64,
    /// 关闭刷新幂等防重标志（`close_state != Open` 后首次闭合置位）。
    pub(crate) close_flushed: bool,
    pub(crate) ring_dropped: u64,
    pub(crate) overflow_latched: bool,
    /// 滚动基线运行和（最近 `QOBS_BASELINE_WINDOWS` 个 `BacklogSaturated` 窗的
    /// joint_arrivals 向量；均值 = 和 / count）。
    baseline_sum: [u64; JOINT_LEN],
    baseline_count: u32,
    /// 定长滑环槽位（build 期随 `QObsState` 一次分配，64KB）。
    baseline_slots: [[u64; JOINT_LEN]; QOBS_BASELINE_WINDOWS],
    baseline_idx: usize,
}

impl QObsState {
    /// 构造（build 期一次性调用；环形缓冲按 `cfg.ring_capacity` 就地预分配，
    /// 运行期零分配）。
    pub(crate) fn new(now: Instant, cfg: QShadowConfig, initial_backlog: u64) -> Self {
        let win_due_at = now.checked_add(cfg.window).unwrap_or(now);
        Self {
            ring: VecDeque::with_capacity(cfg.ring_capacity),
            ring_cap: cfg.ring_capacity,
            cfg,
            win_open_at: now,
            win_due_at,
            win_index: 1,
            win_pops: 0,
            pops_since_win_check: 0,
            win_joint_arrivals: [0; JOINT_LEN],
            win_arrivals_sum: 0,
            win_claim_empty: 0,
            backlog_start: initial_backlog,
            close_flushed: false,
            ring_dropped: 0,
            overflow_latched: false,
            baseline_sum: [0; JOINT_LEN],
            baseline_count: 0,
            baseline_slots: [[0; JOINT_LEN]; QOBS_BASELINE_WINDOWS],
            baseline_idx: 0,
        }
    }

    /// 已闭合快照（老 → 新）拷贝（`Executor::q_shadow_snapshots` 锁内调用）。
    pub(crate) fn snapshots(&self) -> Vec<QWindowSnapshot> {
        self.ring.iter().copied().collect()
    }

    /// 定容写环：满即拒绝（丢弃计数 +1 并锁存溢出），绝不覆盖未读旧数据。
    /// （8.3KB POD 按引用传入；`VecDeque::push_back` 内部自行拷贝入槽。）
    fn push_snapshot(&mut self, snap: &QWindowSnapshot) {
        if self.ring.len() >= self.ring_cap {
            self.ring_dropped = self.ring_dropped.saturating_add(1);
            self.overflow_latched = true;
            return;
        }
        self.ring.push_back(*snap);
    }

    /// 滚动基线均值向量（不足 1 个基线窗或基线向量总和为 0 时 `None`——分类器
    /// 不判组成漂移）。
    fn baseline_mean(&self) -> Option<[u64; JOINT_LEN]> {
        if self.baseline_count == 0 {
            return None;
        }
        if self.baseline_sum.iter().all(|&v| v == 0) {
            return None;
        }
        let n = u64::from(self.baseline_count);
        Some(self.baseline_sum.map(|v| v / n))
    }

    /// 仅 `BacklogSaturated` 合格窗入基线；滑动窗口定长环形槽位 + 运行和出栈
    /// （零分配；4KB 向量按引用传入，槽位写入时拷贝）。
    fn record_baseline(&mut self, joint_arrivals: &[u64; JOINT_LEN]) {
        if self.baseline_count == QOBS_BASELINE_WINDOWS as u32 {
            let old = self.baseline_slots[self.baseline_idx];
            for (sum, &old_v) in self.baseline_sum.iter_mut().zip(old.iter()) {
                *sum = sum.saturating_sub(old_v);
            }
        } else {
            self.baseline_count += 1;
        }
        self.baseline_slots[self.baseline_idx] = *joint_arrivals;
        self.baseline_idx = (self.baseline_idx + 1) % QOBS_BASELINE_WINDOWS;
        for (sum, &v) in self.baseline_sum.iter_mut().zip(joint_arrivals.iter()) {
            *sum = sum.saturating_add(v);
        }
    }
}

/// 样本分类器（纯函数，可单测全分支）：Rev.3.2 + R3-C2 冻结优先级，从上到下
/// 首个命中即返回。
///
/// - `clock_rollback`：窗口闭合处 `checked_duration_since` 失败时置位传入
///   （回退窗记 `duration_ns = 0`）。
/// - `closed_while_open`：该窗闭合时执行器仍处于 `Open` 状态（正常自然闭合）；
///   backlog 守恒判据仅在此且 `!close_flush` 时执行（Closing/close_flush 下的
///   孤儿清理只在异常退出态发生，守恒判据跳过）。
/// - `baseline_joint_mean`：滚动联合构成基线（`None` / 总和 0 则不判组成漂移）。
pub(crate) fn classify_q_window(
    cur: &QWindowSnapshot,
    clock_rollback: bool,
    closed_while_open: bool,
    baseline_joint_mean: Option<&[u64; JOINT_LEN]>,
    cfg: &QShadowConfig,
) -> WindowQualification {
    let window_ns = cfg.window.as_nanos();
    // 1. 失真：内部溢出锁存 / 时钟回退 / backlog 守恒破坏（守恒仅在正常闭合
    //    且执行器仍 Open 时判——Closing/CloseFlush 路径有孤儿清理，跳过）
    let conserved = match u128::from(cur.backlog_start).checked_add(u128::from(cur.arrivals)) {
        Some(lhs) => lhs == u128::from(cur.backlog_end) + u128::from(cur.pops),
        None => false,
    };
    if cur.overflow_latched
        || clock_rollback
        || (closed_while_open && !cur.close_flush && !conserved)
    {
        return WindowQualification::Stale;
    }
    // 2. 关闭刷新窗（中性）
    if cur.close_flush {
        return WindowQualification::CloseFlush;
    }
    // 3. 合窗（空闲期多窗合并；u128 防乘法溢出）
    if u128::from(cur.duration_ns) >= window_ns.saturating_mul(2) {
        return WindowQualification::Coalesced;
    }
    // 4. 不合格（时长不足；生产路径不可达，闭合只发生在 due 或 closing——防御性保留）
    if u128::from(cur.duration_ns) < window_ns {
        return WindowQualification::Insufficient;
    }
    // 5. 供给不足（认领空转或积压起/止为 0；B_min 固定 1，不再使用 N_workers）。
    //    先于第 7 级 pops/arrivals 下限：有真实供给证据（空转/无积压）的窗按
    //    供给语义标注，样本稀薄不让位（Rev.3.2 优先级拆分，I-1 修正）。
    if cur.claim_empty > 0 || cur.backlog_start < 1 || cur.backlog_end < 1 {
        return WindowQualification::SupplyLimited;
    }
    // 6. 组成漂移（联合 (tier,class) 向量 L1 距离，permille）：
    //    drift_pm = Σ|a_i·S0 − a0_i·S|·1000 / (S·S0)。仅当基线有效（S0 > 0）且
    //    本窗 arrivals ≥ min_arrivals（样本过稀不判 drift，落入第 7 级）。
    //    u128 全程；任一中间乘法/累加溢出 ⇒ 偏离必然远超任何 permille 阈值，
    //    保守返回 `CompositionChanged`，绝不 panic。
    if let Some(baseline) = baseline_joint_mean {
        let s0: u128 = baseline.iter().map(|&v| u128::from(v)).sum();
        if s0 > 0 && u128::from(cur.arrivals) >= u128::from(cfg.min_arrivals) {
            let s: u128 = cur.joint_arrivals.iter().map(|&v| u128::from(v)).sum();
            if s > 0 {
                let mut num = 0u128;
                let mut overflowed = false;
                for (&a_i, &b_i) in cur.joint_arrivals.iter().zip(baseline.iter()) {
                    match (
                        u128::from(a_i).checked_mul(s0),
                        u128::from(b_i).checked_mul(s),
                    ) {
                        (Some(x), Some(y)) => match num.checked_add(x.abs_diff(y)) {
                            Some(acc) => num = acc,
                            None => {
                                overflowed = true;
                                break;
                            }
                        },
                        _ => {
                            overflowed = true;
                            break;
                        }
                    }
                }
                let drift_pm = if overflowed {
                    return WindowQualification::CompositionChanged;
                } else {
                    match num.checked_mul(1_000) {
                        Some(n) => match s.checked_mul(s0) {
                            Some(d) => n / d,
                            None => return WindowQualification::CompositionChanged,
                        },
                        None => return WindowQualification::CompositionChanged,
                    }
                };
                if drift_pm > u128::from(cfg.drift_threshold_pm) {
                    return WindowQualification::CompositionChanged;
                }
            }
        }
    }
    // 7. 不合格（样本稀薄：pops / arrivals 低于最小样本数）
    if cur.pops < u64::from(cfg.min_pops) || cur.arrivals < u64::from(cfg.min_arrivals) {
        return WindowQualification::Insufficient;
    }
    // 8. 其余 ⇒ 饱和合格窗
    WindowQualification::BacklogSaturated
}

/// pop 成功记账（`pop_bucket_and_account_locked` 调用；`#[inline]` 展开进热路径；
/// `now` 复用 pop 已读时钟，零额外读钟）：**热路径每次只做两个标量自增**
/// `win_pops += 1`、`pops_since_win_check += 1`（Rev.3.3.A.1：计数器在内存上界
/// 内不可能溢出，普通 `+= 1`，无需 saturating）；每
/// `QOBS_POP_CHECK_AMORTIZE`（16）次才重置计数并做一次「到期点整数比较
/// `now >= win_due_at` 或关闭态检查」，命中才调闭窗。顺序铁律：pop 的
/// `pending_total` 扣减已先于本函数发生，且先记账后闭窗——闭合窗的 `backlog_end`
/// 与 `pops` 同窗配对，守恒精确成立（`start + arrivals == end + pops`）。
/// arrivals 只在提交入桶路径记账（单任务 + 批次收口），pop 路径绝不重复计。
#[inline]
pub(crate) fn q_obs_note_pop_locked(s: &mut SchedState, now: Instant) {
    let Some(q) = s.q_obs.as_mut() else {
        return;
    };
    q.win_pops += 1;
    q.pops_since_win_check += 1;
    if q.pops_since_win_check >= QOBS_POP_CHECK_AMORTIZE {
        q.pops_since_win_check = 0;
        if q.win_due_at <= now || s.close_state != CloseState::Open {
            q_obs_check_window_locked(s, now);
        }
    }
}

/// 认领空转记账（worker 主循环 claim None 冷门分支调用）。含限时 park 超时
/// 唤醒后的真实重查认领（返回 None 亦计入）；对 `BacklogSaturated` 无假阳性
/// 污染——饱和窗队列非空，claim-None 不发生，空转计数只出现在供给不足窗。
pub(crate) fn q_obs_note_claim_empty_locked(s: &mut SchedState) {
    if let Some(q) = s.q_obs.as_mut() {
        q.win_claim_empty = q.win_claim_empty.saturating_add(1);
    }
}

/// 批次提交入桶记账（`submit_items_core` B1 后调用；`cnt` 为按 `(t, c)` 桶
/// 精确计数表——submit_items_core 阶段 A 与 B1 用同一 `(t, c)` 决议表达式且其
/// 间无状态变更，跨 tier 批次按桶精确累加，绝不跨桶混加；只做 O(激活桶数)
/// 循环 + 标量累加，不读钟、不用原子）。
pub(crate) fn q_obs_note_batch_arrivals_locked(s: &mut SchedState, cnt: &[[usize; K_MAX]; W_MAX]) {
    let (w, k) = (s.w, s.k);
    if let Some(q) = s.q_obs.as_mut() {
        for (t, row) in cnt.iter().enumerate().take(w) {
            for (c, &n_c) in row.iter().enumerate().take(k) {
                if n_c > 0 {
                    let idx = t * K_MAX + c;
                    q.win_joint_arrivals[idx] += n_c as u64;
                    q.win_arrivals_sum += n_c as u64;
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
    // 到期判断：预计算到期点整数比较（热路径摊销检查与冷分支共用，零 Duration 运算）。
    let due = closing || now >= q.win_due_at;
    if due {
        q_obs_close_window_locked(s, now, closing);
        true
    } else {
        false
    }
}

/// 空闲限时 park 余量（worker 主循环 claim None 冷门分支一次读钟后计算）：
/// 空闲期窗口按墙钟到期闭合，产出 `SupplyLimited` 标签。冷路径——用预计算到期
/// 点差值，恒 ≥ 1ns（无零超时空转）。
pub(crate) fn q_obs_window_rem(s: &SchedState, now: Instant) -> Duration {
    let Some(q) = s.q_obs.as_ref() else {
        return Duration::from_millis(1);
    };
    q.win_due_at
        .checked_duration_since(now)
        .unwrap_or(Duration::ZERO)
        .max(Duration::from_nanos(1))
}

/// 窗口闭合（严格在同一 `sched_mu` 临界区内；`now` 由调用方只读一次传入）：
/// 组装 POD 快照 → 分类 → 入滚动基线 → 定容写环 → 清零开新窗（CloseFlush 不开
/// 新窗）。`duration_ns` 只在此刻算一次；`arrivals` 直读增量标量
/// `win_arrivals_sum`（零 512 元素扫描）；新窗到期点一次预计算。
fn q_obs_close_window_locked(s: &mut SchedState, now: Instant, close_flush: bool) {
    let backlog_now = s.pending_total as u64;
    let q_limit_at_window = s.sticky.q_limit;
    // backlog 守恒判据仅在「正常自然闭合且执行器仍 Open」时交给分类器
    // （Closing / close_flush 下有孤儿清理，守恒不成立是预期，跳过判据）。
    let closed_while_open = !close_flush && s.close_state == CloseState::Open;
    let Some(q) = s.q_obs.as_mut() else {
        return;
    };
    let clock_rollback = now.checked_duration_since(q.win_open_at).is_none();
    let duration_ns = now
        .checked_duration_since(q.win_open_at)
        .map_or(0, |d| d.as_nanos().min(u128::from(u64::MAX)) as u64);
    let arrivals = q.win_arrivals_sum;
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
        joint_arrivals: q.win_joint_arrivals,
        transition_claims: 0,
        qualification: WindowQualification::Insufficient,
        close_flush,
        overflow_latched: q.overflow_latched,
    };
    let baseline = q.baseline_mean();
    let mut snap = snap;
    snap.qualification = classify_q_window(
        &snap,
        clock_rollback,
        closed_while_open,
        baseline.as_ref(),
        &q.cfg,
    );
    if snap.qualification == WindowQualification::BacklogSaturated {
        q.record_baseline(&snap.joint_arrivals);
    }
    q.push_snapshot(&snap);
    // 清零窗口计数、置窗口起点与到期点（CloseFlush 不开启新窗）
    q.win_pops = 0;
    q.pops_since_win_check = 0;
    q.win_joint_arrivals = [0; JOINT_LEN];
    q.win_arrivals_sum = 0;
    q.win_claim_empty = 0;
    q.backlog_start = backlog_now;
    q.win_open_at = now;
    q.win_due_at = now.checked_add(q.cfg.window).unwrap_or(now);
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

    /// 规范饱和合格窗基座：duration == window、pops = arrivals = 100（≥ min 值）、
    /// 积压 ≥ B_min(1)、claim_empty == 0、backlog 守恒成立 → 无基线时分类为
    /// `BacklogSaturated`。
    fn base_snap() -> QWindowSnapshot {
        let mut joint = [0u64; JOINT_LEN];
        joint[0] = 100; // (t=0, c=0) 桶 100 个入桶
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
            joint_arrivals: joint,
            transition_claims: 0,
            qualification: WindowQualification::Insufficient,
            close_flush: false,
            overflow_latched: false,
        }
    }

    /// 自然闭合（执行器 Open）默认形态的分类。
    fn classify(
        snap: &QWindowSnapshot,
        baseline: Option<&[u64; JOINT_LEN]>,
    ) -> WindowQualification {
        classify_q_window(snap, false, true, baseline, &cfg())
    }

    // ---- 分类器：Rev.3.2 8 级优先级逐分支 + 相邻竞争 ----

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
    fn classify_clock_rollback_stale() {
        let mut s = base_snap();
        s.duration_ns = 0; // 回退窗记 0
        assert_eq!(
            classify_q_window(&s, true, true, None, &cfg()),
            WindowQualification::Stale
        );
        // 回退优先于合窗：duration 巨大但 rollback 仍 Stale
        let mut s2 = base_snap();
        s2.duration_ns = u64::MAX;
        assert_eq!(
            classify_q_window(&s2, true, true, None, &cfg()),
            WindowQualification::Stale
        );
    }

    #[test]
    fn classify_backlog_conservation_violation_stale() {
        // 正常闭合（Open）且守恒不成立 ⇒ Stale（规则 1 第三判据）
        let mut s = base_snap();
        s.backlog_end = 999; // 50 + 100 != 999 + 100
        assert_eq!(classify(&s, None), WindowQualification::Stale);
        // 同一失真窗但闭合时执行器已进 Closing ⇒ 跳过守恒判据（孤儿清理预期）
        assert_eq!(
            classify_q_window(&s, false, false, None, &cfg()),
            WindowQualification::BacklogSaturated
        );
        // close_flush 窗永不走守恒判据（规则 2 中性）
        let mut f = base_snap();
        f.backlog_end = 999;
        f.close_flush = true;
        assert_eq!(
            classify_q_window(&f, false, true, None, &cfg()),
            WindowQualification::CloseFlush
        );
        // 守恒恰成立（base 形态 50+100 == 50+100）⇒ 不 Stale
        assert_ne!(classify(&base_snap(), None), WindowQualification::Stale);
    }

    #[test]
    fn classify_close_flush_neutral() {
        let mut s = base_snap();
        s.close_flush = true;
        assert_eq!(classify(&s, None), WindowQualification::CloseFlush);
    }

    #[test]
    fn classify_coalesced_priority_over_supply_limited() {
        let mut s = base_snap();
        s.duration_ns = 20_000_000; // == 2×window
        s.claim_empty = 5; // 同时满足 SupplyLimited 信号
        assert_eq!(
            classify(&s, None),
            WindowQualification::Coalesced,
            "优先级 3 > 5"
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
    fn classify_insufficient_short_window_beats_supply_limited() {
        let mut s = base_snap();
        s.duration_ns = 9_999_999; // < window
        s.claim_empty = 5; // 同时满足 SupplyLimited 信号
        assert_eq!(
            classify(&s, None),
            WindowQualification::Insufficient,
            "短窗（第 4 级）先于供给不足（第 5 级）"
        );
    }

    #[test]
    fn classify_supply_limited_pure_idle_window() {
        // I-1 回归闸：纯空闲窗（pops=0、claim_empty=1、duration == window）
        // 必须判 `SupplyLimited`，不得被低 pops 压成 `Insufficient`。
        let mut s = base_snap();
        s.pops = 0;
        s.arrivals = 0;
        s.joint_arrivals = [0; JOINT_LEN];
        s.claim_empty = 1;
        s.claim_attempts = 1;
        s.duration_ns = 10_000_000;
        s.backlog_start = 0;
        s.backlog_end = 0;
        assert_eq!(classify(&s, None), WindowQualification::SupplyLimited);
        // 有积压但纯空转的窗同样判 SupplyLimited（claim_empty 信号独立成立；
        // backlog_end=150 维持守恒 50+100 == 150+0）
        let mut s2 = base_snap();
        s2.pops = 0;
        s2.claim_empty = 1;
        s2.claim_attempts = 1;
        s2.backlog_end = 150;
        assert_eq!(classify(&s2, None), WindowQualification::SupplyLimited);
    }

    #[test]
    fn classify_supply_limited_low_backlog_or_claim_empty() {
        // backlog_end == 0 < B_min(1)；守恒保持（50+0 == 0+50）
        let mut s = base_snap();
        s.pops = 50;
        s.arrivals = 0;
        s.joint_arrivals = [0; JOINT_LEN];
        s.backlog_end = 0;
        assert_eq!(classify(&s, None), WindowQualification::SupplyLimited);
        // backlog_start == 0 < B_min(1)；守恒保持（0+50 == 50+0）
        let mut s2 = base_snap();
        s2.pops = 0;
        s2.arrivals = 50;
        s2.joint_arrivals[0] = 50;
        s2.backlog_start = 0;
        s2.backlog_end = 50;
        assert_eq!(classify(&s2, None), WindowQualification::SupplyLimited);
        let mut s3 = base_snap();
        s3.claim_empty = 1;
        assert_eq!(classify(&s3, None), WindowQualification::SupplyLimited);
    }

    #[test]
    fn classify_supply_limited_beats_insufficient_low_pops() {
        // 相邻竞争：claim_empty > 0 且 pops < min_pops ⇒ SupplyLimited（第 5 级
        // 先于第 7 级，供给证据优先于样本稀薄）
        let mut s = base_snap();
        s.pops = 3;
        s.claim_empty = 1;
        s.claim_attempts = 4;
        s.backlog_end = 147; // 守恒 50+100 == 147+3
        assert_eq!(classify(&s, None), WindowQualification::SupplyLimited);
    }

    #[test]
    fn classify_composition_changed_beats_insufficient_low_pops() {
        // 相邻竞争：pops < min_pops 但 arrivals ≥ min_arrivals 且 drift 超阈 ⇒
        // CompositionChanged（第 6 级先于第 7 级）
        let baseline = {
            let mut b = [0u64; JOINT_LEN];
            b[0] = 100;
            b[1] = 100;
            b
        }; // S0 = 200
        let mut s = base_snap();
        s.pops = 3; // < min_pops(64)
        s.arrivals = 100; // ≥ min_arrivals(64)
        s.joint_arrivals[0] = 100;
        s.joint_arrivals[1] = 0;
        s.backlog_end = 147; // 守恒 50+100 == 147+3
        // drift = |100·200 − 100·100| / (100·200) = 10000/20000 = 500‰ > 200
        assert_eq!(
            classify(&s, Some(&baseline)),
            WindowQualification::CompositionChanged
        );
    }

    #[test]
    fn classify_insufficient_low_pops_without_supply_signals() {
        // 第 7 级：无任何供给证据（claim_empty == 0、积压 ≥ 1）且 pops 不足
        let mut s = base_snap();
        s.pops = 63; // < min_pops(64)
        s.backlog_end = 87; // 守恒 50+100 == 87+63
        assert_eq!(classify(&s, None), WindowQualification::Insufficient);
    }

    #[test]
    fn classify_insufficient_low_arrivals_skips_drift() {
        // arrivals < min_arrivals ⇒ 不判 drift（即使漂移巨大）而落入第 7 级
        let baseline = {
            let mut b = [0u64; JOINT_LEN];
            b[0] = 100;
            b[1] = 100;
            b
        };
        let mut s = base_snap();
        s.pops = 100; // ≥ min_pops
        s.arrivals = 63; // < min_arrivals(64)
        s.joint_arrivals[0] = 63;
        s.backlog_end = 13; // 守恒 50+63 == 13+100
        // 真实漂移 1000‰（全偏移）但样本过稀不判
        assert_eq!(
            classify(&s, Some(&baseline)),
            WindowQualification::Insufficient
        );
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
        let baseline = {
            let mut b = [0u64; JOINT_LEN];
            b[0] = 100;
            b[1] = 100;
            b
        }; // S0 = 200
        // 同组成（不同总量）⇒ drift 0 ⇒ 饱和合格
        let mut same = base_snap();
        same.joint_arrivals[0] = 90;
        same.joint_arrivals[1] = 90;
        same.arrivals = 180;
        same.backlog_end = 130; // 守恒 50+180 == 130+100
        assert_eq!(
            classify(&same, Some(&baseline)),
            WindowQualification::BacklogSaturated
        );
        // 全偏移（|a·S0 − a0·S| = S·S0 ⇒ 1000‰）> 200 ⇒ CompositionChanged
        // [100, 0] vs [100, 100]：|100·200−100·100| + |0−100·100| = 10000+10000
        // = 20000，S·S0 = 100·200 = 20000 ⇒ 1000‰
        let mut all = base_snap();
        all.joint_arrivals[0] = 100;
        all.joint_arrivals[1] = 0;
        assert_eq!(
            classify(&all, Some(&baseline)),
            WindowQualification::CompositionChanged
        );
        // [99, 1]：|99·200−100·100| + |1·200−100·100| = 9800+9800 = 19600，
        // 分母 S·S0 = 100·200 = 20000 ⇒ 19600·1000/20000 = 980‰ > 200
        let mut half = base_snap();
        half.joint_arrivals[0] = 99;
        half.joint_arrivals[1] = 1;
        assert_eq!(
            classify(&half, Some(&baseline)),
            WindowQualification::CompositionChanged
        );
        // 阈值上界：drift_threshold_pm = 1000 时全偏移恰等 1000‰（不严格大于）
        // ⇒ 饱和合格
        let cfg_hi = QShadowConfig::new(Duration::from_millis(10), 64, 1000);
        assert_eq!(
            classify_q_window(&all, false, true, Some(&baseline), &cfg_hi),
            WindowQualification::BacklogSaturated,
            "drift == 1000‰ 不严格大于阈值"
        );
        // Rev.3 放宽后的重校准高阈值：2000 恒不判变（drift ≤ 2000‰ 理论上界）
        let cfg_max = QShadowConfig::new(Duration::from_millis(10), 64, 2000);
        assert_eq!(
            classify_q_window(&all, false, true, Some(&baseline), &cfg_max),
            WindowQualification::BacklogSaturated
        );
    }

    #[test]
    fn classify_class_mix_change_within_same_tier_detected() {
        // Rev.3 核心验收点：**同 tier 内 class mix 变化**必须被识别。
        // tier 0 总量两侧都是 100（tier 级聚合 drift = 0，旧 tier 级聚合
        // 形态完全不可见），但 (t=0, c=0)/(t=0, c=1) 占比 [50, 50] → [95, 5]：
        // |95·100−50·100| + |5·100−50·100| = 4500+4500 = 9000，
        // 分母 S·S0 = 100·100 = 10000 ⇒ 900‰ > 200 ⇒ CompositionChanged。
        let baseline = {
            let mut b = [0u64; JOINT_LEN];
            b[0] = 50; // (t=0, c=0)
            b[1] = 50; // (t=0, c=1)
            b
        }; // S0 = 100
        let mut mixed = base_snap();
        mixed.joint_arrivals[0] = 95;
        mixed.joint_arrivals[1] = 5;
        // tier 0 总量与基线相同（100），唯 class mix 变化
        assert_eq!(
            classify(&mixed, Some(&baseline)),
            WindowQualification::CompositionChanged,
            "同 tier 内 class mix [50,50]→[95,5] 必须判组成漂移"
        );
        // 对照：mix 相同仅总量缩放 ⇒ 不判变（[50,50]（S0=100）vs [100,100]
        // （S=200）：|100·100−50·200|+|100·100−50·200| = 0）
        let mut scaled_same_mix = base_snap();
        scaled_same_mix.joint_arrivals[0] = 100;
        scaled_same_mix.joint_arrivals[1] = 100;
        scaled_same_mix.arrivals = 200;
        scaled_same_mix.backlog_end = 150; // 守恒 50+200 == 150+100
        assert_eq!(
            classify(&scaled_same_mix, Some(&baseline)),
            WindowQualification::BacklogSaturated
        );
    }

    #[test]
    fn classify_cross_tier_mix_change_detected() {
        // 跨 tier 构成变化同样按联合向量识别（tier 级总量守恒、tier 间 mix 变化）
        let baseline = {
            let mut b = [0u64; JOINT_LEN];
            b[0] = 50; // (t=0, c=0)
            b[K_MAX] = 50; // (t=1, c=0)
            b
        }; // S0 = 100
        let mut s = base_snap();
        s.joint_arrivals[0] = 90;
        s.joint_arrivals[K_MAX] = 10;
        // |90·100−50·100|+|10·100−50·100| = 4000+4000 = 8000/10000 = 800‰
        assert_eq!(
            classify(&s, Some(&baseline)),
            WindowQualification::CompositionChanged
        );
    }

    #[test]
    fn classify_zero_sum_no_division_panic() {
        let baseline = [0u64; JOINT_LEN];
        let mut s = base_snap();
        s.joint_arrivals = [0; JOINT_LEN]; // S == 0（且 arrivals == 0 落第 7 级）
        s.arrivals = 0;
        s.pops = 0;
        s.claim_attempts = 0; // 守恒 50+0 == 50+0
        assert_eq!(
            classify(&s, Some(&baseline)),
            WindowQualification::Insufficient
        );
        let s2 = base_snap();
        // S0 == 0（基线全零）⇒ 基线无效不判 drift ⇒ 饱和合格
        assert_eq!(
            classify(&s2, Some(&baseline)),
            WindowQualification::BacklogSaturated
        );
    }

    #[test]
    fn classify_u64_max_inputs_no_panic() {
        let huge = [u64::MAX; JOINT_LEN];
        let mut s = base_snap();
        s.joint_arrivals = [u64::MAX; JOINT_LEN];
        // 512 槽全 u64::MAX：乘积溢出 u128 ⇒ 保守 CompositionChanged，绝不 panic
        assert_eq!(
            classify(&s, Some(&huge)),
            WindowQualification::CompositionChanged
        );
        let mut s3 = base_snap();
        s3.joint_arrivals[0] = u64::MAX;
        s3.joint_arrivals[1] = 1;
        assert_eq!(
            classify(&s3, Some(&huge)),
            WindowQualification::CompositionChanged,
            "duration 正常窗的大数漂移走规则 6（u64::MAX duration 的窗已由规则 3 判 Coalesced）"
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

    // ---- 配置：域校验与便捷构造 ----

    #[test]
    fn config_range_validation() {
        assert!(cfg().validate_ranges());
        assert!(QShadowConfig::default().validate_ranges());
        // window 域
        assert!(!QShadowConfig::new(Duration::from_millis(4), 1, 200).validate_ranges());
        assert!(!QShadowConfig::new(Duration::from_secs(11), 1, 200).validate_ranges());
        assert!(QShadowConfig::new(Duration::from_millis(5), 1, 200).validate_ranges());
        assert!(QShadowConfig::new(Duration::from_secs(10), 1, 200).validate_ranges());
        // min_pops / min_arrivals ≥ 1
        assert!(!QShadowConfig::new(Duration::from_millis(5), 0, 200).validate_ranges());
        let mut zero_arr = QShadowConfig::new(Duration::from_millis(5), 1, 200);
        zero_arr.min_arrivals = 0;
        assert!(!zero_arr.validate_ranges());
        // drift 阈值域 1..=2000（概率分布 L1 距离 permille 上限 = 2000）
        assert!(!QShadowConfig::new(Duration::from_millis(5), 1, 0).validate_ranges());
        assert!(!QShadowConfig::new(Duration::from_millis(5), 1, 2001).validate_ranges());
        assert!(QShadowConfig::new(Duration::from_millis(5), 1, 1).validate_ranges());
        assert!(QShadowConfig::new(Duration::from_millis(5), 1, 2000).validate_ranges());
        // ring 容量域 64..=1024
        assert!(
            !QShadowConfig::new(Duration::from_millis(5), 1, 200)
                .with_ring_capacity(63)
                .validate_ranges()
        );
        assert!(
            !QShadowConfig::new(Duration::from_millis(5), 1, 200)
                .with_ring_capacity(1025)
                .validate_ranges()
        );
        assert!(
            QShadowConfig::new(Duration::from_millis(5), 1, 200)
                .with_ring_capacity(64)
                .validate_ranges()
        );
        assert!(
            QShadowConfig::new(Duration::from_millis(5), 1, 200)
                .with_ring_capacity(1024)
                .validate_ranges()
        );
    }

    #[test]
    fn config_convenience_constructor_and_chaining() {
        let c = QShadowConfig::new(Duration::from_millis(50), 64, 200);
        assert_eq!(c.min_arrivals, 64, "三参构造 min_arrivals = min_pops");
        assert_eq!(c.ring_capacity, 512, "三参构造 ring_capacity = 默认 512");
        let chained = c.with_ring_capacity(128);
        assert_eq!(chained.ring_capacity, 128);
        assert_eq!(chained.min_arrivals, 64, "链式不触碰其他字段");
        assert_eq!(
            QShadowConfig::default(),
            QShadowConfig::new(Duration::from_millis(50), 64, 200),
            "默认表与三参冻结默认等价"
        );
    }

    #[test]
    fn snapshot_size_budget() {
        // 内存预算留档（Rev.3.5 砍掉 Gate 2 不消费的 joint_pops 后）：
        // 快照 ≈ 4.2KB（实测 4184B）；默认 ring 512 ≈ 2.1MB；硬上限 1024 ≈ 4.2MB；
        // 基线滑环 16×512×8 = 64KB。
        let snap_bytes = std::mem::size_of::<QWindowSnapshot>();
        println!("size_of::<QWindowSnapshot>() = {snap_bytes} bytes");
        assert!(
            (4_100..=4_300).contains(&snap_bytes),
            "快照尺寸漂移超出预算区间：{snap_bytes}"
        );
        assert!(
            (2_000_000..=2_300_000).contains(&(snap_bytes * 512)),
            "默认 ring（512 槽）超出 ≈2.1–2.2MB 预算"
        );
        assert!(
            (4_000_000..=4_600_000).contains(&(snap_bytes * 1024)),
            "硬上限 ring（1024 槽）超出 ≈4.2–4.3MB 预算"
        );
        assert_eq!(
            std::mem::size_of::<[[u64; JOINT_LEN]; QOBS_BASELINE_WINDOWS]>(),
            64 * 1024,
            "基线滑环恒 64KB"
        );
    }

    // ---- QObsState：定容环满拒绝 + 滚动基线滑出 ----

    #[test]
    fn ring_full_rejects_and_latches_stale() {
        let small = QShadowConfig::new(Duration::from_millis(10), 64, 200).with_ring_capacity(2);
        let mut q = QObsState::new(Instant::now(), small, 0);
        for idx in 0..2u64 {
            let mut s = base_snap();
            s.window_index = idx + 1;
            s.overflow_latched = false;
            q.push_snapshot(&s);
        }
        assert_eq!(q.ring.len(), 2);
        assert_eq!(q.ring_dropped, 0);
        assert!(!q.overflow_latched);
        q.push_snapshot(&base_snap());
        assert_eq!(q.ring.len(), 2, "满后拒绝写入，绝不覆盖未读旧数据");
        assert_eq!(q.ring_dropped, 1);
        assert!(q.overflow_latched);
        // 锁存后：分类器把 overflow_latched 快照判 Stale（规则 1）
        let mut latched = base_snap();
        latched.overflow_latched = true;
        assert_eq!(classify(&latched, None), WindowQualification::Stale);
        q.push_snapshot(&base_snap());
        assert_eq!(q.ring_dropped, 2);
    }

    #[test]
    fn baseline_sliding_mean_evicts_oldest() {
        let mut q = QObsState::new(Instant::now(), cfg(), 0);
        for r in 0..18u64 {
            let mut arr = [0u64; JOINT_LEN];
            arr[0] = (r + 1) * 16; // 第 r 窗 (t=0,c=0) arrivals
            q.record_baseline(&arr);
        }
        // 最近 16 窗 = r∈[2,17] ⇒ mean = sum(48..=288 step16)/16 = 168
        let mean = q.baseline_mean().expect("baseline ready");
        assert_eq!(mean[0], 168);
        assert_eq!(q.baseline_count, 16);
        assert_eq!(mean[1], 0);
        let empty = QObsState::new(Instant::now(), cfg(), 0);
        assert!(empty.baseline_mean().is_none(), "无合格窗不产基线");
    }

    #[test]
    fn baseline_all_zero_mean_returns_none() {
        let mut q = QObsState::new(Instant::now(), cfg(), 0);
        q.record_baseline(&[0u64; JOINT_LEN]);
        assert_eq!(q.baseline_count, 1);
        assert!(
            q.baseline_mean().is_none(),
            "基线向量总和为 0 ⇒ 无组成信号可比 ⇒ None"
        );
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
    /// 残留 == 11）、close flush 恰 1 个、运行期 `sticky.q_limit` 恒不变、
    /// joint_arrivals 按桶精确记账。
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
            assert_eq!(s.transition_claims, 0, "Gate 2 迁移认领恒 0");
        }
        // 联合向量按桶精确：t0c0 = hold + 5 个 even = 6、t1c1 = 5 个 odd = 5
        // （idx = t·K_MAX + c：slot 0 与 slot K_MAX+1）
        let t0c0: u64 = snaps.iter().map(|s| s.joint_arrivals[0]).sum();
        let t1c1: u64 = snaps.iter().map(|s| s.joint_arrivals[K_MAX + 1]).sum();
        assert_eq!(t0c0, 6, "(t=0,c=0) 桶精确入桶数");
        assert_eq!(t1c1, 5, "(t=1,c=1) 桶精确入桶数（跨 tier 批次不混加）");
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
