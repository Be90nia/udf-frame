use std::mem::MaybeUninit;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::tiered_basin::core::{Envelope, WorkerLocal};

use super::cursor::{
    apply_cursor_action, decide_cursor_action, rollback_pops_on_failure, select_bucket_p_indexed, BucketCandidate,
    CursorAction, PolicySpec, SelectOutcome, SelectionInput,
};
use super::lease_gate::{LeasePermit, WindowGate};
use super::lock_audit::{AuditMutex, LockId};
use super::park_hub::{ParkHub, WorkerParkState};
use super::types::{ClaimedTask, GroupShardData, TopologyQueues};

/// 栈上候选缓冲容量：冻结矩阵 W*k <= 32，256 覆盖非标准单测几何且热路径零 Vec 堆分配。
const MAX_GCST_CANDIDATES: usize = 256;
/// lease 复查失败最多重试 2 次（初始尝试 + 最多 2 次剔除重过滤）。
const MAX_LEASE_ATTEMPTS: usize = 3;
const MAX_EXCLUDED_COORDS: usize = MAX_LEASE_ATTEMPTS - 1;
const MAX_HELP_TARGETS: usize = 32;

pub(crate) type GcstClaimEventHook = Arc<dyn Fn(usize, usize, u64) + Send + Sync>;

pub(crate) struct GcstState {
    pub since_last_floor_pop: u64,
    pub basin_switches: u64,
    pub committed_total: u64,
    pub help_rr: Vec<usize>,
    pub help_hint_claims_total: u64,
    /// 选桶轮转游标（B=0 / A=0 用，仅 commit_mu 内普通整数更新；步骤 0 floor 不消耗也不更新）。
    pub tier_rr_cursor: u32,
    pub c_rr_cursor: [u32; 8],
    /// 提交线性化点（仅持 commit_mu、分组锁与 lease_mu 均已放）同步触发的 claim 事件 hook；clean 臂恒 None。
    pub on_claim_event: Option<GcstClaimEventHook>,
}

pub(crate) struct GcstCommitter {
    pub commit_mu: AuditMutex<GcstState>,
    is_d_class: Vec<bool>,
    sticky_q_bounded: Option<bool>,
    pub(crate) floor_heads: Arc<[std::sync::atomic::AtomicU64]>,
    /// 提交域公平帽 M 违例计数（由执行器在装配时注入；None 时计数点为零开销直穿）。
    pub(crate) m_violation: Option<Arc<std::sync::atomic::AtomicU64>>,
}

impl GcstCommitter {
    pub(crate) fn new(p_park: usize) -> Self {
        Self {
            commit_mu: AuditMutex::new(
                GcstState {
                    since_last_floor_pop: 0,
                    basin_switches: 0,
                    committed_total: 0,
                    help_rr: vec![0; p_park],
                    help_hint_claims_total: 0,
                    tier_rr_cursor: 0,
                    c_rr_cursor: [0; 8],
                    on_claim_event: None,
                },
                LockId::CommitMu,
            ),
            is_d_class: Vec::new(),
            sticky_q_bounded: None,
            floor_heads: Arc::from(Vec::new().into_boxed_slice()),
            m_violation: None,
        }
    }

    pub(crate) fn configure_floor_heads(&mut self, heads: Arc<[std::sync::atomic::AtomicU64]>) {
        self.floor_heads = heads;
    }

    /// I-topo 在包 `Arc` 前配置下游 D 类掩码（长度 k）与 `sticky_q_bounded`（StickyFIFO 传 false，有界粘滞传 true）。
    /// 未配置 `is_d_class`（空表）时 fail-safe：若 `gate.is_some()` 一律视为 D 桶先取 permit（绝不漏 permit），`gate=None` 纯 CPU 零 permit。
    pub(crate) fn configure_gcst(&mut self, is_d_class: Vec<bool>, sticky_q_bounded: bool) {
        self.is_d_class = is_d_class;
        self.sticky_q_bounded = Some(sticky_q_bounded);
    }

    pub(crate) fn with_commit<R>(&self, f: impl FnOnce(&mut GcstState) -> R) -> R {
        let mut guard = self.commit_mu.lock();
        f(&mut guard)
    }

    fn class_is_d(&self, c: usize, gate_present: bool) -> bool {
        if self.is_d_class.is_empty() {
            gate_present
        } else {
            self.is_d_class.get(c).copied().unwrap_or(false)
        }
    }
}

// ── 纯逻辑辅助（零锁、零游标桩依赖，组 1 直接单测） ──────────────────────────

pub(crate) fn advance_help_rr(cur: usize, c_cand: usize) -> usize {
    if c_cand == 0 { 0 } else { (cur % c_cand + 1) % c_cand }
}

pub(crate) fn is_floor_due(since_last_floor_pop: u64, fairness_cap: Option<u64>) -> bool {
    fairness_cap.is_some_and(|m| since_last_floor_pop >= m)
}

pub(crate) fn candidate_is_lease_eligible(tag_len: usize, is_d: bool, d_lease_ok: bool) -> bool {
    tag_len > 0 && (!is_d || d_lease_ok)
}

pub(crate) fn pick_oldest_candidate(cands: &[BucketCandidate]) -> Option<BucketCandidate> {
    cands.iter().copied().min_by_key(|b| (b.head_seq, b.t, b.c))
}

struct CandidateBuf {
    // MaybeUninit：免 256 项整片栈擦写；读侧只访问 [0, len) 已写区间。
    // 安全性：下标 < len 的槽位均在 slice_assume_init_ref 前逐项 write，且读取期间无 &mut 别名。
    items: [MaybeUninit<BucketCandidate>; MAX_GCST_CANDIDATES],
    len: usize,
}

impl CandidateBuf {
    fn new() -> Self {
        Self { items: [MaybeUninit::uninit(); MAX_GCST_CANDIDATES], len: 0 }
    }

    /// 复用同一缓冲：只重置有效长度，不再重复初始化数组。
    fn reset(&mut self) { self.len = 0; }

    fn push(&mut self, cand: BucketCandidate) {
        debug_assert!(self.len < MAX_GCST_CANDIDATES, "candidate stack buffer overflow");
        if self.len < MAX_GCST_CANDIDATES {
            self.items[self.len].write(cand);
            self.len += 1;
        }
    }

    fn slice(&self) -> &[BucketCandidate] {
        // 1.96 移除了 MaybeUninit::slice_assume_init_ref 关联函数，改用等价的 from_raw_parts 惯用法。
        unsafe { std::slice::from_raw_parts(self.items.as_ptr() as *const BucketCandidate, self.len) }
    }
}

fn find_bucket_local_index(gd: &GroupShardData, t: usize, c: usize, k: usize) -> Option<usize> {
    if let Some(&pos) = gd.pos_of.get(t.checked_mul(k)?.checked_add(c)?) {
        if pos != u32::MAX {
            let p = pos as usize;
            if p < gd.buckets.len() && gd.buckets[p].t as usize == t && gd.buckets[p].c as usize == c {
                return Some(p);
            }
        }
    }
    gd.buckets.iter().position(|b| b.t as usize == t && b.c as usize == c)
}

/// 锁内 FIFO pop 并同步桶 `tag_len` / 组 `pending_in_group`（调用方已持分组锁，不持 lease_mu）。
fn pop_bucket_fifo(
    gd: &mut GroupShardData,
    t: usize,
    c: usize,
    k: usize,
    floor_heads: &[std::sync::atomic::AtomicU64],
) -> Option<Envelope> {
    let idx = find_bucket_local_index(gd, t, c, k)?;
    let env = gd.buckets[idx].q.pop_front()?;
    gd.buckets[idx].tag_len = gd.buckets[idx].tag_len.saturating_sub(1);
    gd.pending_in_group = gd.pending_in_group.saturating_sub(1);
    if idx < 64 {
        if gd.buckets[idx].tag_len == 0 {
            gd.non_empty_hint &= !(1u64 << idx);
        } else {
            gd.non_empty_hint |= 1u64 << idx;
        }
    }
    if let Some(bidx) = t.checked_mul(k).and_then(|v| v.checked_add(c)) {
        if bidx < floor_heads.len() {
            let next_seq = gd.buckets[idx].q.front().map_or(u64::MAX, |e| e.enqueue_seq);
            floor_heads[bidx].store(next_seq, Ordering::Release);
        }
    }
    Some(env)
}

fn collect_candidates_into(
    gd: &GroupShardData,
    d_lease_ok: bool,
    excluded: &[(usize, usize)],
    need_head_seq: bool,
    committer: &GcstCommitter,
    gate_present: bool,
    out: &mut CandidateBuf,
) {
    // 提示位图直查：pos<64 时 non_empty_hint 恒等于 (tag_len > 0)，跳过空桶线性扫；
    // >64 桶的组退回全量线性扫描保持旧覆盖面。
    if gd.buckets.len() <= 64 {
        let mut bits = gd.non_empty_hint;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let b = &gd.buckets[i];
            let t = b.t as usize;
            let c = b.c as usize;
            let is_d = committer.class_is_d(c, gate_present);
            let not_excluded = excluded.is_empty() || !excluded.contains(&(t, c));
            if candidate_is_lease_eligible(b.tag_len, is_d, d_lease_ok) && not_excluded {
                // 仅 floor 的 pick_oldest_candidate 消费 head_seq；非 floor 的 select_bucket_p 不读该字段。
                let head_seq = if need_head_seq { b.q.front().map_or(u64::MAX, |e| e.enqueue_seq) } else { 0 };
                out.push(BucketCandidate { t, c, head_seq, tag_len: b.tag_len, is_d_bucket: is_d });
            }
        }
    } else {
        for b in &gd.buckets {
            let t = b.t as usize;
            let c = b.c as usize;
            let is_d = committer.class_is_d(c, gate_present);
            if !candidate_is_lease_eligible(b.tag_len, is_d, d_lease_ok) {
                continue;
            }
            if !excluded.is_empty() && excluded.contains(&(t, c)) {
                continue;
            }
            let head_seq = if need_head_seq { b.q.front().map_or(u64::MAX, |e| e.enqueue_seq) } else { 0 };
            out.push(BucketCandidate { t, c, head_seq, tag_len: b.tag_len, is_d_bucket: is_d });
        }
    }
}

struct GcstEnv<'a> {
    committer: &'a GcstCommitter,
    park_hub: &'a ParkHub,
    tables: &'a TopologyQueues,
    gate: Option<&'a Arc<WindowGate>>,
    q_limit: u32,
    t_limit: Duration,
    clock_check_interval: u32,
    fairness_cap: Option<u64>,
    cached_mono_ms: u64,
    sticky_q_bounded: bool,
    gate_present: bool,
    k: usize,
    w: usize,
    group_count: usize,
}

impl GcstEnv<'_> {
    fn select_from_buf<P: PolicySpec>(
        &self,
        buf: &CandidateBuf,
        state: &GcstState,
        local: &WorkerLocal,
        now: Instant,
    ) -> SelectOutcome {
        let amort_due = !P::NONSTICKY
            && self.t_limit != Duration::MAX
            && self.clock_check_interval > 0
            && local.pops_since_clock.saturating_add(1) >= self.clock_check_interval;
        let t_expired_now = amort_due
            && now.saturating_duration_since(local.sticky_started_at) >= self.t_limit;
        let input = SelectionInput {
            candidates: buf.slice(),
            local,
            sticky_q_bounded: self.sticky_q_bounded,
            q_limit: self.q_limit,
            t_limit: self.t_limit,
            now,
            tier_rr_cursor: state.tier_rr_cursor,
            c_rr_cursor: state.c_rr_cursor,
        };
        select_bucket_p_indexed::<P>(&input, t_expired_now, self.w as u32, self.k as u32)
    }

    fn read_d_lease_ok(&self) -> bool {
        match self.gate {
            Some(g) => g.lease_ok_snapshot(),
            None => true,
        }
    }

    fn try_permit(&self, c: usize) -> Result<Option<LeasePermit>, ()> {
        if self.committer.class_is_d(c, self.gate_present) {
            if let Some(g) = self.gate {
                return g.try_acquire(self.cached_mono_ms).map(Some).ok_or(());
            }
        }
        Ok(None)
    }

    fn commit_pop<P: PolicySpec>(
        &self,
        state: &mut GcstState,
        sel: &SelectOutcome,
        is_floor: bool,
        coord: (usize, usize),
        env_seq: u64,
        now_slot: &mut Option<Instant>,
        local: &mut WorkerLocal,
    ) {
        state.committed_total = state.committed_total.saturating_add(1);
        if local.cur_basin != Some(coord) {
            state.basin_switches = state.basin_switches.saturating_add(1);
        }
        if is_floor {
            state.since_last_floor_pop = 0;
        } else {
            state.since_last_floor_pop = state.since_last_floor_pop.saturating_add(1);
            // 真实公平帽 M 违例审计：floor 在 since>=M 即触发，正确实现下非 floor 提交后不可能越 M。
            if let Some(m) = self.fairness_cap {
                if state.since_last_floor_pop > m {
                    if let Some(counter) = &self.committer.m_violation {
                        counter.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            if let SelectOutcome::Reselect { next_tier_rr, next_c_rr, .. } = *sel {
                state.tier_rr_cursor = next_tier_rr;
                state.c_rr_cursor = next_c_rr;
            }
        }
        // 调用前 pop 已发生（已提交 dispatch），cursor action 必存在；Empty 兜底不会走到此处。
        let action = decide_cursor_action::<P>(sel, is_floor)
            .unwrap_or(CursorAction::AdoptSlice { basin: coord });
        // 读钟摊销：仅 AdoptSlice 需要真实时间戳；ContinueSlice/PreserveCursor 复用缓存值不读钟。
        let fallback_now = local.sticky_started_at;
        let pop_now = match action {
            CursorAction::AdoptSlice { .. } => *now_slot.get_or_insert_with(Instant::now),
            _ => now_slot.unwrap_or(fallback_now),
        };
        apply_cursor_action(&action, local, pop_now, self.clock_check_interval.max(1));
        if let Some(hook) = &state.on_claim_event {
            hook(coord.0, coord.1, env_seq);
        }
    }

    /// 全程在调用方已持 `commit_mu` 下运行；返回时本函数已放全部分组锁与 lease_mu。
    fn run_under_commit<P: PolicySpec>(
        &self,
        state: &mut GcstState,
        worker_id: usize,
        local: &mut WorkerLocal,
        worker_park: &mut WorkerParkState,
        leftover_permit: &mut Option<LeasePermit>,
        now_slot: &mut Option<Instant>,
    ) -> Option<ClaimedTask> {
        if self.group_count == 0 {
            return None;
        }
        let s_w = worker_id % self.park_hub.layout.p_park.max(1);
        let floor_due = is_floor_due(state.since_last_floor_pop, self.fairness_cap);
        let mut d_lease_ok = self.read_d_lease_ok();
        let mut excluded = [(usize::MAX, usize::MAX); MAX_EXCLUDED_COORDS];
        let mut excl_len = 0usize;
        // 时钟摊销判定（P 单态化常量折叠）：仅 16-pop 检查点需要真实时间戳。
        let amort_due = !P::NONSTICKY
            && self.t_limit != Duration::MAX
            && self.clock_check_interval > 0
            && local.pops_since_clock.saturating_add(1) >= self.clock_check_interval;

        // O(1) 粘性直通：非 floor、q/t 配额未耗尽且 cur_basin 属于本条纹候选域时，跳过候选收集直接 pop。
        'sticky_fastpath: {
            if P::NONSTICKY || floor_due { break 'sticky_fastpath; }
            let Some((t, c)) = local.cur_basin else { break 'sticky_fastpath };
            if self.sticky_q_bounded && local.consumed_in_sticky >= self.q_limit { break 'sticky_fastpath; }
            let target_group = self.tables.group_of(t, c);
            let in_domain = target_group < self.group_count
                && self.park_hub.layout.d_s.get(s_w).map_or(false, |gs| gs.contains(&target_group));
            if !in_domain { break 'sticky_fastpath; }
            // 与 select_from_buf 同式摊销判到期；非摊销点不读钟。
            let t_exp = amort_due && {
                let now = *now_slot.get_or_insert_with(Instant::now);
                now.saturating_duration_since(local.sticky_started_at) >= self.t_limit
            };
            let is_d = self.committer.class_is_d(c, self.gate_present);
            if t_exp || (is_d && !d_lease_ok) {
                break 'sticky_fastpath;
            }
            if !is_d {
                // 非 D 桶无需 permit；commit_mu 全程持有使其它消费者无法抽空桶，直接单次组锁 pop，失败落慢路径。
                let popped = self.tables.with_group(target_group, |gd| {
                    pop_bucket_fifo(gd, t, c, self.k, &self.committer.floor_heads)
                });
                if let Some(env) = popped {
                    let sel = SelectOutcome::KeepCurrent { coord: (t, c) };
                    self.commit_pop::<P>(state, &sel, false, (t, c), env.enqueue_seq, now_slot, local);
                    let pop_now = now_slot.unwrap_or(local.sticky_started_at);
                    return Some(ClaimedTask { env, pop_now, lease_permit: None });
                }
                break 'sticky_fastpath;
            }
            // D 桶取 permit 前先验目标桶非空（持 commit_mu 期间无其它消费者能抽空），避免空桶白耗 permit。
            let bucket_non_empty = self.tables.with_group(target_group, |gd| {
                find_bucket_local_index(gd, t, c, self.k).map_or(false, |i| gd.buckets[i].tag_len > 0)
            });
            if !bucket_non_empty { break 'sticky_fastpath; }
            // permit 失败或未 pop 出不写 excluded，落入慢路径走原生 lease 重试与重选。
            let Ok(permit) = self.try_permit(c) else { break 'sticky_fastpath };
            let popped = self.tables.with_group(target_group, |gd| {
                pop_bucket_fifo(gd, t, c, self.k, &self.committer.floor_heads)
            });
            match popped {
                Some(env) => {
                    let sel = SelectOutcome::KeepCurrent { coord: (t, c) };
                    self.commit_pop::<P>(state, &sel, false, (t, c), env.enqueue_seq, now_slot, local);
                    let pop_now = now_slot.unwrap_or(local.sticky_started_at);
                    return Some(ClaimedTask { env, pop_now, lease_permit: permit });
                }
                None => *leftover_permit = permit,
            }
        }
        // 候选缓冲跨尝试/跨帮助步骤复用：整条 claim 只初始化一次（MaybeUninit 零擦写）。
        let mut buf = CandidateBuf::new();
        let heads: &[std::sync::atomic::AtomicU64] = &self.committer.floor_heads;

        for _attempt in 0..MAX_LEASE_ATTEMPTS {
            buf.reset();
            let selection: Option<(SelectOutcome, bool)> = if floor_due {
                // 步骤 0 floor：全局 0..group_count 选 lease-eligible 最老桶 argmin(head_seq, t, c)。
                let mirror_usable = excl_len == 0
                    && (!self.gate_present || d_lease_ok)
                    && self.k > 0
                    && self.w.checked_mul(self.k) == Some(heads.len())
                    && heads.len() % self.k == 0;
                if mirror_usable {
                    let mut best: Option<(u64, usize)> = None;
                    for (idx, head) in heads.iter().enumerate() {
                        let seq = head.load(Ordering::Acquire);
                        if seq != u64::MAX && best.map_or(true, |(bseq, bidx)| (seq, idx) < (bseq, bidx)) {
                            best = Some((seq, idx));
                        }
                    }
                    best.map(|(_, best_idx)| {
                        let coord = (best_idx / self.k, best_idx % self.k);
                        (SelectOutcome::KeepCurrent { coord }, true)
                    })
                } else {
                    for g in 0..self.group_count {
                        self.tables.with_group(g, |gd| {
                            collect_candidates_into(gd, d_lease_ok, &excluded[..excl_len], true, self.committer, self.gate_present, &mut buf);
                        });
                    }
                    pick_oldest_candidate(buf.slice()).map(|cand| {
                        (SelectOutcome::KeepCurrent { coord: (cand.t, cand.c) }, true)
                    })
                }
            } else {
                if let Some(groups) = self.park_hub.layout.d_s.get(s_w) {
                    for &g in groups {
                        if g < self.group_count {
                            self.tables.with_group(g, |gd| {
                                collect_candidates_into(gd, d_lease_ok, &excluded[..excl_len], false, self.committer, self.gate_present, &mut buf);
                            });
                        }
                    }
                }
                if buf.len == 0 {
                    None
                } else {
                    // 确有候选才读钟：仅摊销检查点取真实时间戳（select_bucket_p 不消费该值，
                    // 仅 select_from_buf 内部的 t_expired 判定消费，非摊销点传占位值即恒 false）。
                    let now = if amort_due { *now_slot.get_or_insert_with(Instant::now) } else { local.sticky_started_at };
                    let sel = self.select_from_buf::<P>(&buf, state, local, now);
                    match sel {
                        SelectOutcome::Empty => None,
                        _ => Some((sel, false)),
                    }
                }
            };

            let Some((sel, is_floor)) = selection else { break };
            let coord = match sel {
                SelectOutcome::Empty => break,
                SelectOutcome::KeepCurrent { coord } | SelectOutcome::Reselect { coord, .. } => coord,
            };

            let permit = match self.try_permit(coord.1) {
                Ok(p) => p,
                Err(()) => {
                    // 窗口许可复查失败：不 pop、不改计数与游标，临时剔除该桶重选（最多重试 2 次）。
                    if excl_len < MAX_EXCLUDED_COORDS {
                        excluded[excl_len] = coord;
                        excl_len += 1;
                    }
                    d_lease_ok = self.read_d_lease_ok();
                    continue;
                }
            };

            let target_group = self.tables.group_of(coord.0, coord.1);
            // 仅持 commit_mu（lease_mu 已由 try_acquire 内部释放）锁目标分组短锁 FIFO pop。
            let popped = self.tables.with_group(target_group, |gd| {
                pop_bucket_fifo(gd, coord.0, coord.1, self.k, &self.committer.floor_heads)
            });
            match popped {
                Some(env) => {
                    self.commit_pop::<P>(state, &sel, is_floor, coord, env.enqueue_seq, now_slot, local);
                    let pop_now = now_slot.unwrap_or(local.sticky_started_at);
                    return Some(ClaimedTask { env, pop_now, lease_permit: permit });
                }
                None => {
                    // commit_mu 内其它消费者被互斥不可能抽空；防御性回退：放 commit_mu 后再 drop permit。
                    *leftover_permit = permit;
                    if excl_len < MAX_EXCLUDED_COORDS {
                        excluded[excl_len] = coord;
                        excl_len += 1;
                    }
                    d_lease_ok = self.read_d_lease_ok();
                }
            }
        }

        if floor_due {
            // floor 到期但暂无可提交 lease-eligible 任务：冻结计数与游标，不穿插非 floor pop。
            return None;
        }

        self.help_scan::<P>(state, s_w, local, worker_park, leftover_permit, now_slot)
    }

    fn help_scan<P: PolicySpec>(
        &self,
        state: &mut GcstState,
        s_w: usize,
        local: &mut WorkerLocal,
        worker_park: &mut WorkerParkState,
        leftover_permit: &mut Option<LeasePermit>,
        now_slot: &mut Option<Instant>,
    ) -> Option<ClaimedTask> {
        let amort_due = !P::NONSTICKY
            && self.t_limit != Duration::MAX
            && self.clock_check_interval > 0
            && local.pops_since_clock.saturating_add(1) >= self.clock_check_interval;
        let layout = &self.park_hub.layout;
        let help_targets = layout.help_targets.get(s_w).map(Vec::as_slice).unwrap_or(&[]);
        let c_cand = layout.c_cand.get(s_w).copied().unwrap_or(0);
        if c_cand == 0 {
            return None;
        }
        let cand_groups = match layout.helper_candidate_groups.get(s_w) {
            Some(v) if !v.is_empty() => v.as_slice(),
            _ => return None,
        };

        // 扫描开始前记录本轮 HelpStripeTargets(s_w) 各 t 的 helper_gen 快照 h_t（纯原子 load，不取 park_mu）。
        let mut h_snap = [(0usize, 0u64); MAX_HELP_TARGETS];
        let mut h_len = 0usize;
        for &t in help_targets {
            if h_len < MAX_HELP_TARGETS {
                if let Some(slot) = self.park_hub.helper_gen_pub.get(t) {
                    h_snap[h_len] = (t, slot.gen.load(std::sync::atomic::Ordering::Acquire));
                    h_len += 1;
                }
            }
        }

        let d_lease_ok = self.read_d_lease_ok();
        let mut buf = CandidateBuf::new();
        for _step in 0..c_cand {
            let idx = state.help_rr.get(s_w).copied().unwrap_or(0) % c_cand;
            let next_rr = advance_help_rr(idx, c_cand);
            let mut hit: Option<(Envelope, SelectOutcome, (usize, usize), Option<LeasePermit>)> = None;

            if let Some(&g) = cand_groups.get(idx) {
                if g < self.group_count {
                    buf.reset();
                    self.tables.with_group(g, |gd| {
                        collect_candidates_into(gd, d_lease_ok, &[], false, self.committer, self.gate_present, &mut buf);
                    });
                    if buf.len > 0 {
                        // 帮助扫描同样只在摊销检查点读钟（确有候选）。
                        let now = if amort_due { *now_slot.get_or_insert_with(Instant::now) } else { local.sticky_started_at };
                        let sel = self.select_from_buf::<P>(&buf, state, local, now);
                        if let SelectOutcome::KeepCurrent { coord } | SelectOutcome::Reselect { coord, .. } = sel {
                            match self.try_permit(coord.1) {
                                Ok(permit) => {
                                    // 先放组锁 → lease_mu try_acquire（已在 try_permit 内完成并放 lease_mu）→ 组锁 FIFO pop。
                                    let popped = self.tables.with_group(g, |gd| {
                                        pop_bucket_fifo(gd, coord.0, coord.1, self.k, &self.committer.floor_heads)
                                    });
                                    match popped {
                                        Some(env) => hit = Some((env, sel, coord, permit)),
                                        None => *leftover_permit = permit,
                                    }
                                }
                                Err(()) => {} // 本组窗口暂不可派，继续扫下一候选组
                            }
                        }
                    }
                }
            }

            // 每查看一个候选组后游标前进一格（模 c_cand 回绕）；命中提前退出时已查看组也已推进。
            if s_w < state.help_rr.len() {
                state.help_rr[s_w] = next_rr;
            }

            if let Some((env, sel, coord, permit)) = hit {
                // 一旦 pop 出 1 个外部任务立即停：更新计数/游标/help 计数；绝不写 tls_seen_gen。
                // AdoptSlice 的真实时间戳由 commit_pop 经 now_slot 惰性解析，ClaimedTask.pop_now 与之一致。
                self.commit_pop::<P>(state, &sel, false, coord, env.enqueue_seq, now_slot, local);
                state.help_hint_claims_total = state.help_hint_claims_total.saturating_add(1);
                worker_park.help_hint_claims_local = worker_park.help_hint_claims_local.saturating_add(1);
                let pop_now = now_slot.unwrap_or(local.sticky_started_at);
                return Some(ClaimedTask { env, pop_now, lease_permit: permit });
            }
        }

        // 完整空扫（扫满 c_cand 个不同候选分组未 pop）：写回扫描前快照 h_t（绝不写扫描后重读的最新值）。
        for &(t, h) in &h_snap[..h_len] {
            if let Some(dst) = worker_park.tls_seen_gen.get_mut(t) {
                *dst = h;
            }
        }
        None
    }
}

/// GCST 普通 claim + 跨条纹有界帮助扫描（非 G 拓扑调用；返回时 commit_mu/分组锁/lease_mu 全释放）。
pub(crate) fn gcst_claim<P: PolicySpec>(
    committer: &GcstCommitter,
    park_hub: &ParkHub,
    tables: &TopologyQueues,
    gate: Option<&Arc<WindowGate>>,
    worker_id: usize,
    local: &mut WorkerLocal,
    worker_park: &mut WorkerParkState,
    q_limit: u32,
    t_limit: Duration,
    clock_check_interval: u32,
    fairness_cap: Option<u64>,
    cached_mono_ms: u64,
) -> Option<ClaimedTask> {
    let saved_pops = local.pops_since_clock;
    // 时钟摊销（与 G 路径同语义）：读钟推迟到确有候选之后，空扫零读钟。
    let mut now_slot: Option<Instant> = None;
    let gate_present = gate.is_some();
    let sticky_q_bounded = committer.sticky_q_bounded.unwrap_or(q_limit != u32::MAX);
    let k = tables.bucket_k().max(1);
    let w = tables.bucket_w().max(1);
    let group_count = tables.group_count();
    let result = {
        let mut state = committer.commit_mu.lock();
        let mut leftover_permit: Option<LeasePermit> = None;
        let env = GcstEnv {
            committer,
            park_hub,
            tables,
            gate,
            q_limit,
            t_limit,
            clock_check_interval,
            fairness_cap,
            cached_mono_ms,
            sticky_q_bounded,
            gate_present,
            k,
            w,
            group_count,
        };
        let res = env.run_under_commit::<P>(&mut state, worker_id, local, worker_park, &mut leftover_permit, &mut now_slot);
        // commit_mu guard 与 leftover_permit 都在本块末尾析构——先显式 drop guard 保证 leftover permit 在无锁态 drop。
        drop(state);
        drop(leftover_permit);
        res
    };
    if result.is_none() {
        rollback_pops_on_failure(local, saved_pops);
    }
    result
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{mpsc, Mutex};
    use std::thread;

    use crate::tiered_basin::core::Envelope;
    use crate::tiered_basin::CancelToken;

    use super::super::cursor::PolicyImpl;
    use super::super::lock_audit::{is_allowed_edge, is_forbidden_pair};
    use super::super::park_hub::{PredDiagMode, PredGroupRef, StripePredInline, G_PRED_MAX};
    use super::super::topology_h::HQueues;
    use super::super::topology_o::OQueues;
    use super::super::types::make_slot_for_experiment;
    use super::*;

    fn make_env(seq: u64) -> Envelope {
        Envelope {
            task_id: seq,
            enqueue_seq: seq,
            cancellable: true,
            cancel_token: CancelToken::new(),
            slot: make_slot_for_experiment(64, CancelToken::new()),
            run: None,
        }
    }

    // ── 组 1：本地独立 worktree 必跑（零 select_bucket_p / decide_cursor_action / gcst_claim） ──

    #[test]
    fn t_gcst_commit_mu_pure_mutex_no_cursor_deps() {
        let committer = Arc::new(GcstCommitter::new(4));
        let in_cs = Arc::new(AtomicUsize::new(0));
        let overlaps = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();
        let mut handles = Vec::new();

        for tid in 0..8usize {
            let c = Arc::clone(&committer);
            let in_cs_t = Arc::clone(&in_cs);
            let overlaps_t = Arc::clone(&overlaps);
            let tx_t = tx.clone();
            handles.push(thread::spawn(move || {
                for _ in 0..1000 {
                    c.with_commit(|st| {
                        if in_cs_t.fetch_add(1, Ordering::SeqCst) != 0 {
                            overlaps_t.fetch_add(1, Ordering::SeqCst);
                        }
                        st.committed_total += 1;
                        st.since_last_floor_pop += 1;
                        st.help_rr[tid % 4] += 1;
                        if tid % 2 == 0 {
                            std::thread::yield_now();
                        }
                        in_cs_t.fetch_sub(1, Ordering::SeqCst);
                    });
                }
                let _ = tx_t.send(tid);
            }));
        }
        drop(tx);
        for _ in 0..8 {
            rx.recv_timeout(Duration::from_secs(15)).expect("all 8 worker threads must finish within watchdog");
        }
        for h in handles {
            h.join().expect("worker thread no panic");
        }

        assert_eq!(in_cs.load(Ordering::SeqCst), 0);
        assert_eq!(overlaps.load(Ordering::SeqCst), 0, "commit_mu critical sections must never overlap");
        committer.with_commit(|st| {
            assert_eq!(st.committed_total, 8000);
            assert_eq!(st.since_last_floor_pop, 8000);
            assert_eq!(st.help_rr, vec![2000usize, 2000, 2000, 2000]);
        });

        // F10 纯锁图边表断言（W0 真实表）。
        assert!(is_allowed_edge(LockId::CommitMu, LockId::ShardSMu(0)));
        assert!(is_allowed_edge(LockId::CommitMu, LockId::OwnerMu(0)));
        assert!(is_allowed_edge(LockId::CommitMu, LockId::ShardHMu(0)));
        assert!(is_allowed_edge(LockId::CommitMu, LockId::LeaseMu));
        assert!(!is_allowed_edge(LockId::OwnerMu(0), LockId::CommitMu));
        assert!(!is_allowed_edge(LockId::ShardSMu(0), LockId::ShardSMu(1)));
        assert!(!is_forbidden_pair(LockId::CommitMu, LockId::OwnerMu(0)));
        assert!(!is_forbidden_pair(LockId::CommitMu, LockId::LeaseMu));
        assert!(is_forbidden_pair(LockId::ShardSMu(0), LockId::ShardSMu(1)));
        assert!(is_forbidden_pair(LockId::LeaseMu, LockId::OwnerMu(0)));
        assert!(is_forbidden_pair(LockId::ParkMu(0), LockId::CommitMu));

        // AuditMutex 直通锁互斥验证。
        assert_eq!(committer.commit_mu.id, LockId::CommitMu);
        {
            let mut g = committer.commit_mu.lock();
            assert_eq!(g.committed_total, 8000);
            g.committed_total = 9000;
        }
        assert_eq!(committer.with_commit(|st| st.committed_total), 9000);
    }

    #[test]
    fn t_gcst_state_atomic_counters_no_claim() {
        let committer = GcstCommitter::new(4);
        committer.with_commit(|st| {
            assert_eq!(st.since_last_floor_pop, 0);
            assert_eq!(st.basin_switches, 0);
            assert_eq!(st.committed_total, 0);
            assert_eq!(st.help_rr, vec![0, 0, 0, 0]);
            assert_eq!(st.help_hint_claims_total, 0);
            assert_eq!(st.tier_rr_cursor, 0);
            assert_eq!(st.c_rr_cursor, [0; 8]);
            assert!(st.on_claim_event.is_none());
        });

        // 锁内普通整数计数更新语义与 floor 清零/普通 +1。
        committer.with_commit(|st| {
            for _ in 0..63 {
                assert!(!is_floor_due(st.since_last_floor_pop, Some(64)));
                st.since_last_floor_pop = st.since_last_floor_pop.saturating_add(1);
                st.committed_total = st.committed_total.saturating_add(1);
            }
            assert_eq!(st.since_last_floor_pop, 63);
            assert!(!is_floor_due(st.since_last_floor_pop, Some(64)));
            st.since_last_floor_pop += 1;
            assert!(is_floor_due(st.since_last_floor_pop, Some(64)));
            assert!(!is_floor_due(st.since_last_floor_pop, None));
            assert!(is_floor_due(80, Some(64)));
        });
        // floor 触发清零（与 D 无关）。
        committer.with_commit(|st| {
            st.since_last_floor_pop = 0;
            st.help_hint_claims_total += 3;
            st.committed_total += 1;
        });
        committer.with_commit(|st| {
            assert_eq!(st.since_last_floor_pop, 0);
            assert_eq!(st.help_hint_claims_total, 3);
            assert_eq!(st.committed_total, 64);
            assert!(!is_floor_due(st.since_last_floor_pop, Some(64)));
        });

        // lease-eligible 谓词与 argmin(head_seq, t, c) 纯逻辑。
        assert!(!candidate_is_lease_eligible(0, false, true));
        assert!(candidate_is_lease_eligible(3, false, false));
        assert!(candidate_is_lease_eligible(3, true, true));
        assert!(!candidate_is_lease_eligible(3, true, false));
        assert!(!candidate_is_lease_eligible(0, true, true));
        assert_eq!(pick_oldest_candidate(&[]), None);
        let cands = [
            BucketCandidate { t: 2, c: 0, head_seq: 9, tag_len: 1, is_d_bucket: false },
            BucketCandidate { t: 1, c: 3, head_seq: 7, tag_len: 1, is_d_bucket: true },
            BucketCandidate { t: 0, c: 4, head_seq: 7, tag_len: 1, is_d_bucket: false },
            BucketCandidate { t: 0, c: 1, head_seq: 8, tag_len: 1, is_d_bucket: false },
        ];
        assert_eq!(pick_oldest_candidate(&cands), Some(cands[2]));

        // pop_bucket_fifo 纯锁内簿记辅助（不走游标）。
        let oq = OQueues::new_o(4, 4, 4, 4);
        let mut gd = oq.owners[1].lock();
        let (t, c) = (gd.buckets[0].t as usize, gd.buckets[0].c as usize);
        let local_idx = 0;
        assert_eq!(find_bucket_local_index(&gd, t, c, 4), Some(local_idx));
        gd.buckets[local_idx].q.push_back(make_env(10));
        gd.buckets[local_idx].q.push_back(make_env(11));
        gd.buckets[local_idx].tag_len = 2;
        gd.pending_in_group = 2;
        gd.non_empty_hint |= 1u64 << local_idx;
        drop(gd);
        let mut gd = oq.owners[1].lock();
        assert_eq!(pop_bucket_fifo(&mut gd, t, c, 4, &[]).map(|e| e.enqueue_seq), Some(10));
        assert_eq!(gd.buckets[local_idx].tag_len, 1);
        assert_eq!(gd.pending_in_group, 1);
        assert_ne!(gd.non_empty_hint & (1 << local_idx), 0);
        assert_eq!(pop_bucket_fifo(&mut gd, t, c, 4, &[]).map(|e| e.enqueue_seq), Some(11));
        assert_eq!(gd.buckets[local_idx].tag_len, 0);
        assert_eq!(gd.pending_in_group, 0);
        assert_eq!(gd.non_empty_hint & (1 << local_idx), 0);
        assert!(pop_bucket_fifo(&mut gd, t, c, 4, &[]).is_none());
        assert_eq!(gd.pending_in_group, 0);
    }

    #[test]
    fn t_gcst_help_rr_table_pure_index() {
        assert_eq!(advance_help_rr(0, 0), 0);
        assert_eq!(advance_help_rr(123, 0), 0);
        assert_eq!(advance_help_rr(5, 1), 0);
        for &c_cand in &[2usize, 3, 4, 8, 16] {
            for start in 0..c_cand {
                let mut pos = start;
                let mut seen = HashSet::new();
                for step in 0..c_cand {
                    let inspected = pos;
                    assert!(seen.insert(inspected), "must inspect c_cand distinct candidates before wrap");
                    assert_eq!(inspected, (start + step) % c_cand);
                    pos = advance_help_rr(pos, c_cand);
                    assert!(pos < c_cand);
                }
                assert_eq!(pos, start, "after full c_cand circle cursor returns to initial position");
            }
        }

        // GcstState.help_rr 按条纹独立存取（commit_mu 保护）。
        let committer = GcstCommitter::new(4);
        committer.with_commit(|st| {
            st.help_rr[2] = 1;
            // 模拟 c_cand=3 的一整圈扫描：查看下标 1、2、0，每看一组推进一格。
            let c_cand = 3usize;
            let mut order = Vec::new();
            for _ in 0..c_cand {
                let idx = st.help_rr[2] % c_cand;
                order.push(idx);
                st.help_rr[2] = advance_help_rr(idx, c_cand);
            }
            assert_eq!(order, vec![1, 2, 0]);
            assert_eq!(st.help_rr[2], 1);
        });
        committer.with_commit(|st| {
            assert_eq!(st.help_rr, vec![0, 0, 1, 0], "only stripe 2 cursor changed");
        });
    }

    // ── 组 2：调用完整 gcst_claim（依赖 W1-A select_bucket_p/decide_cursor_action）──
    // 独立 worktree 不运行，合入 wt-int 后由 PM 全量运行。

    use super::super::park_hub::ParkLayout;

    fn h_test_layout(k: usize) -> ParkLayout {
        let p_park = 4;
        let help_targets = vec![vec![1usize, 2], vec![2, 3], vec![3, 0], vec![0, 1]];
        ParkLayout {
            n_workers: 16,
            g_cnt: 4,
            k,
            p_park,
            p_resp: 4,
            is_single_group: false,
            d_s: vec![vec![0], vec![1], vec![2], vec![3]],
            s_d: vec![0, 1, 2, 3],
            w_d: vec![0, 1, 2, 3],
            helper_candidate_groups: help_targets.clone(),
            help_targets,
            helper_source_set: vec![vec![2, 3], vec![3, 0], vec![0, 1], vec![1, 2]],
            c_cand: vec![2, 2, 2, 2],
            c_cand_max: 2,
            l_pred_max: 0,
            d_s_max: 1,
            b_reads_max: 0,
            pred_inline: (0..p_park)
                .map(|_| StripePredInline {
                    entries: [PredGroupRef::default(); G_PRED_MAX],
                    count: 0,
                    own_len: 0,
                })
                .collect(),
            pred_flat: Vec::new().into_boxed_slice(),
            d_group_set: vec![0, 1, 2, 3],
            bucket_group_set: vec![0, 1, 2, 3],
        }
    }

    fn push_task(tables: &TopologyQueues, t: usize, c: usize, seq: u64) {
        let k = tables.bucket_k();
        let g = tables.group_of(t, c);
        tables.with_group(g, |gd| {
            let idx = super::find_bucket_local_index(gd, t, c, k).expect("bucket exists in group");
            gd.buckets[idx].q.push_back(make_env(seq));
            gd.buckets[idx].tag_len += 1;
            gd.pending_in_group += 1;
            if idx < 64 {
                gd.non_empty_hint |= 1u64 << idx;
            }
        });
    }

    fn new_local(pops_since_clock: u32) -> WorkerLocal {
        WorkerLocal {
            cur_basin: None,
            consumed_in_sticky: 0,
            sticky_started_at: Instant::now(),
            pops_since_clock,
        }
    }

    fn new_worker_park(p_park: usize) -> WorkerParkState {
        WorkerParkState {
            tls_seen_gen: vec![0; p_park],
            help_hint_wakes_local: 0,
            help_hint_claims_local: 0,
            parks_local: 0,
        }
    }

    #[test]
    fn t_gcst_help_rr_and_full_empty_scan_writeback_rule() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let hq = HQueues::new_h(4, 4, 4);
        let tables = hq.into_topology_queues();
        let layout = h_test_layout(4);
        let hub = ParkHub::new(layout, None, PredDiagMode::Clean);
        let committer = GcstCommitter::new(4);
        // worker_id = 0 → s_w = 0，D_0 = [0]，HelpStripeTargets(0) = [1, 2]，HelperCandidateGroups(0) = [1, 2]。
        // H 在 k=4 下 shard_h(t,c) = c % 4：组 1 = c=1 类桶、组 2 = c=2 类桶。

        // 阶段 1：全部桶为空 + 目标条纹代际非零 → 完整空扫写回扫描前快照 h_t。
        hub.helper_gen_pub[1].gen.store(7, Ordering::Release);
        hub.helper_gen_pub[2].gen.store(9, Ordering::Release);
        let mut local = new_local(5);
        let mut wp = new_worker_park(4);

        let r0 = gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, None, 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 0,
        );
        assert!(r0.is_none());
        assert_eq!(local.pops_since_clock, 5, "失败返回必须回滚 pops_since_clock 为 saved_pops");
        assert_eq!(local.cur_basin, None);
        assert_eq!(local.consumed_in_sticky, 0);
        assert_eq!(wp.tls_seen_gen, vec![0, 7, 9, 0], "只写 HelpStripeTargets(0)=[1,2] 的快照 7、9");
        committer.with_commit(|st| {
            assert_eq!(st.help_rr[0], 0, "扫满 c_cand=2 步后游标回到原点");
            assert_eq!(st.committed_total, 0);
            assert_eq!(st.help_hint_claims_total, 0);
            assert_eq!(st.since_last_floor_pop, 0);
        });

        // 扫描后新入队把 helper_gen 推到 8：tls_seen_gen 仍是扫描前旧快照 7（不写扫描后最新值）。
        hub.helper_gen_pub[1].gen.store(8, Ordering::Release);
        assert_eq!(wp.tls_seen_gen[1], 7);

        // 阶段 2：外部组命中提前退出 → 绝不更新 tls_seen_gen，且 help_rr 只推进已查看组数。
        // 先把 help_rr[0] 设为 1：第一候选为 cand_groups[0][1] = 2（外部组）。
        committer.with_commit(|st| st.help_rr[0] = 1);
        push_task(&tables, 0, 2, 101);
        push_task(&tables, 0, 2, 102);
        hub.helper_gen_pub[1].gen.store(20, Ordering::Release);
        hub.helper_gen_pub[2].gen.store(30, Ordering::Release);

        let r1 = gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, None, 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 0,
        ).expect("help scan must find task in external group 2");
        assert_eq!(r1.env.enqueue_seq, 101);
        drop(r1);
        assert_eq!(wp.tls_seen_gen, vec![0, 7, 9, 0], "提前命中 pop 绝不写 tls_seen_gen");
        committer.with_commit(|st| {
            assert_eq!(st.help_rr[0], 0, "只查看 1 组（idx=1）后游标 1→0");
            assert_eq!(st.help_hint_claims_total, 1);
            assert_eq!(st.committed_total, 1);
            assert_eq!(st.since_last_floor_pop, 1, "帮助 pop 按非步骤 0 派发 since_last_floor_pop +1");
        });
        assert_eq!(wp.help_hint_claims_local, 1);

        // 第 2 次：help_rr=0 → 先看组 1（空）再看组 2（命中 seq=102）：查看 2 组游标回 0，仍不写 hint。
        let r2 = gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, None, 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 0,
        ).expect("help scan second external task");
        assert_eq!(r2.env.enqueue_seq, 102);
        drop(r2);
        assert_eq!(wp.tls_seen_gen, vec![0, 7, 9, 0]);
        assert_eq!(wp.help_hint_claims_local, 2);

        // 第 3 次：外部已空 → 完整空扫写回当前 h_t（组 1→20、组 2→30），local 摊销计数仍 5。
        local.pops_since_clock = 11;
        let r3 = gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, None, 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 0,
        );
        assert!(r3.is_none());
        assert_eq!(wp.tls_seen_gen, vec![0, 20, 30, 0]);
        assert_eq!(local.pops_since_clock, 11);
        assert_eq!(wp.help_hint_claims_local, 2);
    }

    #[test]
    fn t_gcst_claim_floor_m64_global_oldest_and_cursor_commit() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let hq = HQueues::new_h(4, 4, 4);
        let tables = hq.into_topology_queues();
        let layout = h_test_layout(4);
        let hub = ParkHub::new(layout, None, PredDiagMode::Clean);
        let committer = GcstCommitter::new(4);
        let mut wp = new_worker_park(4);

        // 全局最老任务 seq=1 放在外部组 1（c=1，shard 1，不在 worker 0 的 D_0=[0] 内）。
        push_task(&tables, 0, 1, 1);
        push_task(&tables, 0, 2, 2);
        // 本责任组 0（c=0）放 70 个较新的同桶任务 seq=100..169。
        for i in 0..70u64 {
            push_task(&tables, 0, 0, 100 + i);
        }

        let log = Arc::new(Mutex::new(Vec::<(usize, usize, u64)>::new()));
        let log_w = Arc::clone(&log);
        committer.with_commit(|st| {
            st.on_claim_event = Some(Arc::new(move |t, c, seq| {
                log_w.lock().unwrap().push((t, c, seq));
            }));
        });

        // 前 64 次普通派发不触发步骤 0 floor（M=64 真实参数），全部从本责任集 FIFO pop。
        let mut local = new_local(0);
        for i in 0..64u64 {
            let ct = gcst_claim::<PolicyImpl<false, false, false>>(
                &committer, &hub, &tables, None, 0, &mut local, &mut wp,
                64, Duration::from_millis(50), 16, Some(64), 0,
            ).expect("primary D_0 has tasks");
            assert_eq!(ct.env.enqueue_seq, 100 + i);
            assert!(ct.lease_permit.is_none());
            drop(ct);
        }
        committer.with_commit(|st| {
            assert_eq!(st.since_last_floor_pop, 64);
            assert_eq!(st.committed_total, 64);
        });

        // 第 65 次 floor 触发：全局 lease-eligible 最老桶是外部组 seq=1，pop 成功清 0，D=adopt 更新游标。
        let ct65 = gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, None, 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 0,
        ).expect("floor pops global oldest outside D_s");
        assert_eq!(ct65.env.enqueue_seq, 1);
        assert_eq!(ct65.pop_now, local.sticky_started_at);
        assert_eq!(local.cur_basin, Some((0, 1)));
        assert_eq!(local.consumed_in_sticky, 1);
        assert_eq!(local.pops_since_clock, 0);
        committer.with_commit(|st| {
            assert_eq!(st.since_last_floor_pop, 0);
            assert_eq!(st.committed_total, 65);
        });
        drop(ct65);

        // D=preserve 步骤 0 floor：清 since_last_floor_pop=0 但保留游标三字段与 pops_since_clock。
        let mut local_p = WorkerLocal {
            cur_basin: Some((2, 0)),
            consumed_in_sticky: 17,
            sticky_started_at: Instant::now() - Duration::from_millis(5),
            pops_since_clock: 9,
        };
        let prev_started = local_p.sticky_started_at;
        committer.with_commit(|st| st.since_last_floor_pop = 64);
        let ctp = gcst_claim::<PolicyImpl<false, false, true>>(
            &committer, &hub, &tables, None, 0, &mut local_p, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 0,
        ).expect("floor preserve pops seq=2");
        assert_eq!(ctp.env.enqueue_seq, 2);
        drop(ctp);
        assert_eq!(local_p.cur_basin, Some((2, 0)));
        assert_eq!(local_p.consumed_in_sticky, 17);
        assert_eq!(local_p.sticky_started_at, prev_started);
        assert_eq!(local_p.pops_since_clock, 9);
        committer.with_commit(|st| assert_eq!(st.since_last_floor_pop, 0));

        // hook 日志长度 == committed_total，且顺序与提交序列一致。
        let committed = committer.with_commit(|st| st.committed_total);
        assert_eq!(committed, 66);
        assert_eq!(log.lock().unwrap().len(), 66);
        assert_eq!(log.lock().unwrap()[64], (0, 1, 1));
        assert_eq!(log.lock().unwrap()[65], (0, 2, 2));

        // 清空剩余任务后返回 None 时 since_last_floor_pop 冻结、pops_since_clock 回滚。
        while let Some(rem) = gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, None, 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 0,
        ) {
            drop(rem);
        }
        local.pops_since_clock = 7;
        let before_floor = committer.with_commit(|st| st.since_last_floor_pop);
        assert!(gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, None, 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 0,
        ).is_none());
        assert_eq!(local.pops_since_clock, 7);
        assert_eq!(committer.with_commit(|st| st.since_last_floor_pop), before_floor);
    }

    #[test]
    fn t_gcst_claim_concurrent_no_lost_no_dup_and_fifo() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        const W: usize = 4;
        const K: usize = 8;
        const ROUNDS: u64 = 64;
        const TOTAL: u64 = W as u64 * K as u64 * ROUNDS;

        let tables = Arc::new(OQueues::new_o(16, W, K, 16).into_topology_queues());
        let mut d_s = vec![Vec::new(); 4];
        for g in 0..16 {
            d_s[g % 4].push(g);
        }
        // HelperCandidateGroups(s) = ⋃_{t ∈ HelpStripeTargets(s)} D_t ∩ bucket_group_set（g_cnt=16, P_resp=4, K_help=2）。
        let help_targets = vec![vec![1usize, 2], vec![2, 3], vec![3, 0], vec![0, 1]];
        let mut cand_groups = Vec::new();
        for targets in &help_targets {
            let mut gs: Vec<usize> = targets.iter().flat_map(|&t| d_s[t].iter().copied()).collect();
            gs.sort_unstable();
            cand_groups.push(gs);
        }
        let layout = ParkLayout {
            n_workers: 16,
            g_cnt: 16,
            k: K,
            p_park: 4,
            p_resp: 4,
            is_single_group: false,
            d_s,
            s_d: vec![0, 1, 2, 3],
            w_d: vec![0, 1, 2, 3],
            helper_candidate_groups: cand_groups,
            help_targets,
            helper_source_set: Vec::new(),
            c_cand: vec![8, 8, 8, 8],
            c_cand_max: 8,
            l_pred_max: 8,
            d_s_max: 4,
            b_reads_max: 0,
            pred_inline: Vec::new(),
            pred_flat: Vec::new().into_boxed_slice(),
            d_group_set: Vec::new(),
            bucket_group_set: (0..16).collect(),
        };
        let hub = ParkHub::new(layout, None, PredDiagMode::Clean);
        let committer = Arc::new(GcstCommitter::new(4));

        // 各类各层交错发号入队（每类独立递增 seq）。
        let mut seq = 1u64;
        for _round in 0..ROUNDS {
            for t in 0..W {
                for c in 0..K {
                    push_task(&tables, t, c, seq);
                    seq += 1;
                }
            }
        }
        assert_eq!(tables.total_pending_items(), TOTAL as usize);

        let log = Arc::new(Mutex::new(Vec::<(usize, usize, u64)>::new()));
        let log_w = Arc::clone(&log);
        committer.with_commit(|st| {
            st.on_claim_event = Some(Arc::new(move |t, c, seq| {
                log_w.lock().unwrap().push((t, c, seq));
            }));
        });

        let remaining = Arc::new(AtomicUsize::new(TOTAL as usize));
        let (done_tx, done_rx) = mpsc::channel();
        let mut handles = Vec::new();
        for wid in 0..16usize {
            let tables_t = Arc::clone(&tables);
            let committer_t = Arc::clone(&committer);
            let hub_t = Arc::clone(&hub);
            let remaining_t = Arc::clone(&remaining);
            let done_tx_t = done_tx.clone();
            handles.push(thread::spawn(move || {
                let mut local = new_local(0);
                let mut wp = new_worker_park(4);
                while remaining_t.load(Ordering::Acquire) > 0 {
                    let claimed = gcst_claim::<PolicyImpl<false, false, false>>(
                        &committer_t, &hub_t, &tables_t, None, wid, &mut local, &mut wp,
                        64, Duration::from_millis(50), 16, Some(64), 0,
                    );
                    match claimed {
                        Some(ct) => {
                            remaining_t.fetch_sub(1, Ordering::AcqRel);
                            drop(ct);
                        }
                        None => std::thread::yield_now(),
                    }
                }
                let _ = done_tx_t.send(());
            }));
        }
        drop(done_tx);
        for _ in 0..16 {
            done_rx.recv_timeout(Duration::from_secs(20)).expect("all 16 GCST workers drained within watchdog");
        }
        for h in handles {
            h.join().expect("worker no panic");
        }

        assert_eq!(remaining.load(Ordering::Acquire), 0);
        assert_eq!(tables.total_pending_items(), 0);
        assert_eq!(committer.with_commit(|st| st.committed_total), TOTAL);
        assert!(committer.with_commit(|st| st.since_last_floor_pop <= 64));

        let entries = log.lock().unwrap();
        assert_eq!(entries.len(), TOTAL as usize);
        let all_seqs: HashSet<u64> = entries.iter().map(|&(_, _, s)| s).collect();
        assert_eq!(all_seqs.len(), TOTAL as usize, "no duplicate claim");
        for s in 1..=TOTAL {
            assert!(all_seqs.contains(&s), "lost task seq={s}");
        }

        // 同一逻辑提交点顺序（on_claim_event 在 commit_mu 内同步记录）下每桶 enqueue_seq 严格 FIFO 递增。
        let mut seen_per_bucket: Vec<Vec<u64>> = vec![Vec::new(); W * K];
        for &(t, c, seq) in entries.iter() {
            assert!(t < W && c < K);
            seen_per_bucket[t * K + c].push(seq);
        }
        for (idx, seqs) in seen_per_bucket.iter().enumerate() {
            assert_eq!(seqs.len() as u64, ROUNDS, "bucket {idx} count conserved");
            for w in seqs.windows(2) {
                assert!(w[0] < w[1], "bucket {idx} enqueue_seq strictly increasing FIFO");
            }
        }
    }

    #[test]
    fn t_gcst_claim_d_lease_before_dequeue_and_release() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let hq = HQueues::new_h(2, 3, 4);
        let tables = hq.into_topology_queues();
        let layout = h_test_layout(3);
        let hub = ParkHub::new(layout, None, PredDiagMode::Clean);
        let gate = super::super::lease_gate::WindowGate::new(2, Arc::clone(&hub));
        let mut committer = GcstCommitter::new(4);
        // class 1 = D 类（requires_downstream=true），class 0 = 纯 CPU。
        committer.configure_gcst(vec![false, true, false, false], true);

        // k=3 下 shard(0,0)=0、shard(1,1)=(3+1)%4=0：CPU (0,0) 与 D (1,1) 同在 shard 0（worker 0 的 D_0）。
        // 窗口容量 N_static = 2：放 3 个 D 任务与 1 个 CPU 任务。
        push_task(&tables, 1, 1, 11);
        push_task(&tables, 1, 1, 12);
        push_task(&tables, 1, 1, 13);
        push_task(&tables, 0, 0, 21);
        let mut local = new_local(3);
        let mut wp = new_worker_park(4);

        // 前两次认领 D：获得纯值 LeasePermit 且 active_inflight 递增到 2。
        let c1 = gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, Some(&gate), 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 100,
        ).expect("first D task gets permit");
        assert_eq!(c1.env.enqueue_seq, 11);
        assert!(c1.lease_permit.is_some());
        assert_eq!(gate.stats().active_inflight, 1);

        let c2 = gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, Some(&gate), 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 100,
        ).expect("second D task gets last permit");
        assert_eq!(c2.env.enqueue_seq, 12);
        assert!(c2.lease_permit.is_some());
        assert_eq!(gate.stats().active_inflight, 2);

        // 窗口满：同责任集仍有纯 CPU 桶 (t=1,c=0) 可派（不被 D 阻塞、不占 permit）。
        let c3 = gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, Some(&gate), 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 100,
        ).expect("CPU bucket still dispatchable when D window full");
        assert_eq!(c3.env.enqueue_seq, 21);
        assert!(c3.lease_permit.is_none());
        assert_eq!(gate.stats().active_inflight, 2);
        drop(c3);

        // 只剩 D 桶且窗口满：返回 None，回滚 pops_since_clock，不改计数。
        local.pops_since_clock = 6;
        let floor_before = committer.with_commit(|st| st.since_last_floor_pop);
        assert!(gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, Some(&gate), 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 100,
        ).is_none());
        assert_eq!(local.pops_since_clock, 6);
        assert_eq!(committer.with_commit(|st| st.since_last_floor_pop), floor_before);

        // 释放 1 份 permit（锁外 drop）后立即可再次认领剩余 D 任务 seq=13。
        drop(c1);
        assert_eq!(gate.stats().active_inflight, 1);
        let c4 = gcst_claim::<PolicyImpl<false, false, false>>(
            &committer, &hub, &tables, Some(&gate), 0, &mut local, &mut wp,
            64, Duration::from_millis(50), 16, Some(64), 100,
        ).expect("D task dispatches after permit release");
        assert_eq!(c4.env.enqueue_seq, 13);
        drop(c4.lease_permit);
        drop(c2);
        assert_eq!(gate.stats().active_inflight, 0);
    }
}
