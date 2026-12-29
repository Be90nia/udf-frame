use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar};

use super::lock_audit::{AuditMutex, AuditedGuard, LockId};
use super::types::TopologyQueues;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PredLimitField { D_s, PredScanLeafLocks, HelpScanCandidates, PredTagReads }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TopologyConfigError {
    PredicateFanoutExceeded { field: PredLimitField, actual: usize, limit: usize },
    InvalidGeometry,
}

pub(crate) const D_S_CAP: usize = 8;
pub(crate) const G_PRED_MAX: usize = 24;
pub(crate) const C_PRED_MAX: usize = 16;
pub(crate) const B_PRED_READS_MAX: usize = 24;
pub(crate) const P_PARK_FORMAL: usize = 4;

pub(crate) fn stripe_of(g: usize, p_resp: usize) -> usize { g % p_resp }
pub(crate) fn worker_stripe(w: usize, p_park: usize) -> usize { w % p_park }

pub(crate) fn validate_pred_limits(
    d_s_max: usize,
    l_pred: usize,
    c_cand: usize,
    b_reads: usize,
) -> Result<(), TopologyConfigError> {
    if d_s_max > D_S_CAP {
        return Err(TopologyConfigError::PredicateFanoutExceeded {
            field: PredLimitField::D_s,
            actual: d_s_max,
            limit: D_S_CAP,
        });
    }
    if l_pred > G_PRED_MAX {
        return Err(TopologyConfigError::PredicateFanoutExceeded {
            field: PredLimitField::PredScanLeafLocks,
            actual: l_pred,
            limit: G_PRED_MAX,
        });
    }
    if c_cand > C_PRED_MAX {
        return Err(TopologyConfigError::PredicateFanoutExceeded {
            field: PredLimitField::HelpScanCandidates,
            actual: c_cand,
            limit: C_PRED_MAX,
        });
    }
    if b_reads > B_PRED_READS_MAX {
        return Err(TopologyConfigError::PredicateFanoutExceeded {
            field: PredLimitField::PredTagReads,
            actual: b_reads,
            limit: B_PRED_READS_MAX,
        });
    }
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct PredGroupRef {
    pub group_id: u32,
    pub entry_start: u32,
    pub entry_len: u32,
}

pub(crate) struct StripePredInline {
    pub entries: [PredGroupRef; G_PRED_MAX],
    pub count: u32,
    pub own_len: u32, // 下标 < own_len 属于 BucketGroups_s
}

pub(crate) struct ParkLayout {
    pub n_workers: usize,
    pub g_cnt: usize,
    pub k: usize,
    pub p_park: usize,
    pub p_resp: usize,          // is_single_group ? 1 : min(N, P_park)
    pub is_single_group: bool,  // G_PoC / G-win 为 true；S/O/H 为 false
    pub d_s: Vec<Vec<usize>>,   // 长度 P_park，s >= P_resp 恒空
    pub s_d: Vec<usize>,
    pub w_d: Vec<usize>,
    pub help_targets: Vec<Vec<usize>>,
    pub helper_source_set: Vec<Vec<usize>>,
    pub helper_candidate_groups: Vec<Vec<usize>>,
    pub c_cand: Vec<usize>,
    pub c_cand_max: usize,
    pub l_pred_max: usize,
    pub d_s_max: usize,
    pub b_reads_max: usize,
    pub pred_inline: Vec<StripePredInline>, // 长度 P_park
    pub pred_flat: Box<[u32]>,              // 编码 `local_idx | ((is_d as u32) << 16)`
    pub d_group_set: Vec<usize>,
    pub bucket_group_set: Vec<usize>,
}

/// 构造期纯函数（在分配队列锁与 spawn 线程之前调用，超限立即返回 Err，绝不截断扫描集合）。
pub(crate) fn compute_park_layout(
    n_workers: usize,
    g_cnt: usize,
    k: usize,
    p_park: NonZeroUsize,
    is_single_group: bool,
    group_to_buckets: &[Vec<(usize, usize)>],
    is_d_class: &[bool],
) -> Result<ParkLayout, TopologyConfigError> {
    let p_park_u = p_park.get();
    if n_workers == 0 || g_cnt == 0 || k == 0 || group_to_buckets.len() != g_cnt || is_d_class.len() < k {
        return Err(TopologyConfigError::InvalidGeometry);
    }
    for buckets in group_to_buckets {
        for &(_t, c) in buckets {
            if c >= k || is_d_class.get(c).is_none() {
                return Err(TopologyConfigError::InvalidGeometry);
            }
        }
    }

    let p_resp = if is_single_group { 1 } else { n_workers.min(p_park_u) };
    let k_help = p_resp.saturating_sub(1).min(2);

    // 每桶归属查表（O(1) 集合成员判断）。
    let is_bucket_group: Vec<bool> = (0..g_cnt).map(|g| !group_to_buckets[g].is_empty()).collect();
    let is_d_group: Vec<bool> = (0..g_cnt)
        .map(|g| group_to_buckets[g].iter().any(|&(_, c)| is_d_class[c]))
        .collect();
    let bucket_group_set: Vec<usize> = (0..g_cnt).filter(|&g| is_bucket_group[g]).collect();
    let d_group_set: Vec<usize> = (0..g_cnt).filter(|&g| is_d_group[g]).collect();

    let d_s: Vec<Vec<usize>> = (0..p_park_u)
        .map(|s| {
            if s >= p_resp {
                Vec::new()
            } else {
                (0..g_cnt).filter(|g| stripe_of(*g, p_resp) == s).collect()
            }
        })
        .collect();

    let help_targets: Vec<Vec<usize>> = (0..p_park_u)
        .map(|s| {
            if is_single_group || s >= p_resp || k_help == 0 {
                Vec::new()
            } else {
                (1..=k_help).map(|j| (s + j) % p_resp).collect()
            }
        })
        .collect();

    let helper_source_set: Vec<Vec<usize>> = (0..p_park_u)
        .map(|t| {
            if t >= p_resp {
                Vec::new()
            } else {
                (0..p_resp).filter(|&s| s != t && help_targets[s].contains(&t)).collect()
            }
        })
        .collect();

    let helper_candidate_groups: Vec<Vec<usize>> = (0..p_park_u)
        .map(|s| {
            let mut out = Vec::new();
            for &t in &help_targets[s] {
                for &g in &d_s[t] {
                    if is_bucket_group[g] {
                        out.push(g);
                    }
                }
            }
            out.sort_unstable();
            out.dedup();
            out
        })
        .collect();
    let c_cand: Vec<usize> = helper_candidate_groups.iter().map(Vec::len).collect();
    let c_cand_max = c_cand.iter().copied().max().unwrap_or(0);

    let mut s_d = Vec::new();
    for (s, groups) in d_s.iter().enumerate().take(p_resp) {
        if groups.iter().any(|&g| is_d_group[g]) {
            s_d.push(s);
        }
    }
    let w_d = if is_single_group {
        vec![0]
    } else {
        let mut wd = s_d.clone();
        for &t in &s_d {
            wd.extend_from_slice(&helper_source_set[t]);
        }
        wd.sort_unstable();
        wd.dedup();
        wd
    };

    let d_s_max = (0..p_resp).map(|s| d_s[s].len()).max().unwrap_or(0);
    let mut l_pred_max = 0usize;
    let mut b_reads_max = 0usize;
    let mut refs_per_stripe: Vec<Vec<PredGroupRef>> = Vec::with_capacity(p_park_u);
    let mut own_len_per_stripe: Vec<usize> = Vec::with_capacity(p_park_u);
    let mut flat_vec: Vec<u32> = Vec::new();

    for s in 0..p_park_u {
        let own_groups: Vec<usize> = d_s[s].iter().copied().filter(|&g| is_bucket_group[g]).collect();
        let own_len = own_groups.len();
        let help_d_groups: Vec<usize> = helper_candidate_groups[s]
            .iter()
            .copied()
            .filter(|&g| is_d_group[g])
            .collect();
        let mut refs = Vec::with_capacity(own_len + help_d_groups.len());
        let mut b_reads_s = 0usize;
        for (idx, &g) in own_groups.iter().chain(help_d_groups.iter()).enumerate() {
            let start = flat_vec.len();
            for (local_idx, &(_, c)) in group_to_buckets[g].iter().enumerate() {
                let is_d = is_d_class[c];
                if idx < own_len || is_d {
                    flat_vec.push((local_idx as u32) | ((is_d as u32) << 16));
                }
            }
            let entry_len = flat_vec.len() - start;
            b_reads_s += entry_len;
            refs.push(PredGroupRef {
                group_id: g as u32,
                entry_start: start as u32,
                entry_len: entry_len as u32,
            });
        }
        l_pred_max = l_pred_max.max(refs.len());
        b_reads_max = b_reads_max.max(b_reads_s);
        refs_per_stripe.push(refs);
        own_len_per_stripe.push(own_len);
    }

    validate_pred_limits(d_s_max, l_pred_max, c_cand_max, b_reads_max)?;

    let pred_inline: Vec<StripePredInline> = refs_per_stripe
        .into_iter()
        .zip(own_len_per_stripe)
        .map(|(refs, own_len)| {
            let mut entries = [PredGroupRef::default(); G_PRED_MAX];
            let count = refs.len() as u32;
            entries[..refs.len()].copy_from_slice(&refs);
            StripePredInline { entries, count, own_len: own_len as u32 }
        })
        .collect();

    Ok(ParkLayout {
        n_workers,
        g_cnt,
        k,
        p_park: p_park_u,
        p_resp,
        is_single_group,
        d_s,
        s_d,
        w_d,
        help_targets,
        helper_source_set,
        helper_candidate_groups,
        c_cand,
        c_cand_max,
        l_pred_max,
        d_s_max,
        b_reads_max,
        pred_inline,
        pred_flat: flat_vec.into_boxed_slice(),
        d_group_set,
        bucket_group_set,
    })
}

pub(crate) fn pred_tables_fixed_bytes(p_park: usize) -> usize { 384 * p_park + 64 }

#[repr(align(64))]
pub(crate) struct HelperGenSlot {
    pub gen: AtomicU64,
}

pub(crate) struct ParkStripeState {
    pub wakeups: u64,
    pub parked_workers: u64,
}

pub(crate) struct ParkStripeStats {
    pub parks_started: u64,
    pub wakeups_total: u64,
    pub currently_parked_workers: usize,
}

pub(crate) struct WorkerParkState {
    pub tls_seen_gen: Vec<u64>,
    pub help_hint_wakes_local: u64,
    pub help_hint_claims_local: u64,
    pub parks_local: u64,
}

pub(crate) enum EnqueueNotifyResult {
    Normal,
    HelperGenExhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PredDiagMode { Clean, MLat, MHolding }

pub(crate) struct ParkPredEval {
    pub ready: bool,
    pub leaf_locks_acquired: usize,
    pub tag_len_reads: usize,
}

pub(crate) struct ParkHub {
    pub(crate) layout: ParkLayout,
    pub(crate) park_mu: Vec<AuditMutex<ParkStripeState>>, // 即 `park_mu[s]`；单组 `P_park=1` 时 `park_mu[0]` 即 `park_mu_G`
    pub(crate) park_cv: Vec<Condvar>,                     // `park_cv[s]` / `park_cv_G`
    pub(crate) helper_gen_pub: Vec<HelperGenSlot>,
    pub(crate) helper_exhausted: AtomicBool,
    pub(crate) fatal_reason: AtomicU8, // 0=无；1=HELPER_GEN_EXHAUSTED（CAS 0→1）
    pub(crate) diag_mode: PredDiagMode,
    parks_started: Vec<std::sync::atomic::AtomicU64>,
    #[cfg(test)]
    test_counts: ParkHubTestCounts,
}

#[cfg(test)]
struct ParkHubTestCounts {
    park_mu_locks: Vec<std::sync::atomic::AtomicUsize>,
    notify_one_calls: Vec<std::sync::atomic::AtomicUsize>,
    notify_all_calls: Vec<std::sync::atomic::AtomicUsize>,
}

impl ParkHub {
    /// `helper_gen_init_override` 仅测试用（F14 注入 MAX-1/MAX）；正式传 None 全 0。`diag_mode` 正式 Clean 臂恒 `PredDiagMode::Clean`。
    pub(crate) fn new(layout: ParkLayout, helper_gen_init_override: Option<&[u64]>, diag_mode: PredDiagMode) -> Arc<Self> {
        let p = layout.p_park;
        let park_mu = (0..p)
            .map(|s| AuditMutex::new(ParkStripeState { wakeups: 0, parked_workers: 0 }, LockId::ParkMu(s)))
            .collect();
        let park_cv = (0..p).map(|_| Condvar::new()).collect();
        let helper_gen_pub = (0..p)
            .map(|s| {
                let init = helper_gen_init_override.and_then(|v| v.get(s)).copied().unwrap_or(0);
                HelperGenSlot { gen: AtomicU64::new(init) }
            })
            .collect();
        let parks_started = (0..p).map(|_| std::sync::atomic::AtomicU64::new(0)).collect();
        #[cfg(test)]
        let test_counts = ParkHubTestCounts {
            park_mu_locks: (0..p).map(|_| std::sync::atomic::AtomicUsize::new(0)).collect(),
            notify_one_calls: (0..p).map(|_| std::sync::atomic::AtomicUsize::new(0)).collect(),
            notify_all_calls: (0..p).map(|_| std::sync::atomic::AtomicUsize::new(0)).collect(),
        };
        Arc::new(Self {
            layout,
            park_mu,
            park_cv,
            helper_gen_pub,
            helper_exhausted: AtomicBool::new(false),
            fatal_reason: AtomicU8::new(0),
            diag_mode,
            parks_started,
            #[cfg(test)]
            test_counts,
        })
    }

    fn lock_stripe(&self, s: usize) -> AuditedGuard<'_, ParkStripeState> {
        let g = self.park_mu[s].lock();
        #[cfg(test)]
        self.test_counts.park_mu_locks[s].fetch_add(1, Ordering::Relaxed);
        g
    }

    fn helper_hint_pending(&self, s: usize, worker: &WorkerParkState) -> bool {
        if self.layout.is_single_group || s >= self.layout.p_resp || self.helper_exhausted.load(Ordering::Acquire) {
            return false;
        }
        self.layout.help_targets[s].iter().any(|&t| {
            let pub_gen = self.helper_gen_pub[t].gen.load(Ordering::Acquire);
            let seen = worker.tls_seen_gen.get(t).copied().unwrap_or(0);
            pub_gen != seen
        })
    }

    /// 调用者必须已持有 `park_mu[s]`（不重入 `park_mu`）；谓词 (a)→统一 leaf 扫描 (b)(c)→(d)，只短读 leaf 分组锁。
    fn eval_locked(
        &self,
        s: usize,
        tables: &TopologyQueues,
        d_lease_avail: &std::sync::atomic::AtomicBool,
        worker: &WorkerParkState,
        close_state_u8: u8,
    ) -> ParkPredEval {
        // (a) 生命周期 close/cancel 或 helper_gen 耗尽首因 fail-closed：零 leaf 锁直接放行。
        if close_state_u8 != 0 || self.fatal_reason.load(Ordering::Acquire) != 0 {
            return ParkPredEval { ready: true, leaf_locks_acquired: 0, tag_len_reads: 0 };
        }

        let inline = &self.layout.pred_inline[s];
        let count = inline.count as usize;
        let own_len = inline.own_len as usize;
        let mut leaf_locks_acquired = 0usize;
        let mut tag_len_reads = 0usize;
        let mut any_cpu = false;
        let mut any_d = false;

        for (idx, gref) in inline.entries[..count].iter().enumerate() {
            let start = gref.entry_start as usize;
            let end = start + gref.entry_len as usize;
            let slice = &self.layout.pred_flat[start..end];
            // 单次 leaf 短锁内同时读取本组 CPU 与 D 桶 tag_len（(b)(c) 共享结果绝不二次取锁）。
            let (cpu_g, d_g) = tables.with_group(gref.group_id as usize, |data| {
                let mut cpu = false;
                let mut d = false;
                for &enc in slice {
                    let local_idx = (enc & 0xFFFF) as usize;
                    let is_d = ((enc >> 16) & 1) != 0;
                    let non_empty = data.buckets[local_idx].tag_len > 0;
                    if is_d {
                        d |= non_empty;
                    } else {
                        cpu |= non_empty;
                    }
                }
                (cpu, d)
            });
            leaf_locks_acquired += 1;
            tag_len_reads += slice.len();
            if idx < own_len {
                any_cpu |= cpu_g;
            }
            any_d |= d_g;
            // leaf 锁已释放后的栈上布尔提前返回检查。
            if any_cpu || (d_lease_avail.load(Ordering::Acquire) && any_d) {
                return ParkPredEval { ready: true, leaf_locks_acquired, tag_len_reads };
            }
        }

        let lease_ok = d_lease_avail.load(Ordering::Acquire);
        let hint = self.helper_hint_pending(s, worker);
        ParkPredEval {
            ready: any_cpu || (lease_ok && any_d) || hint,
            leaf_locks_acquired,
            tag_len_reads,
        }
    }

    /// 调用前必须不持任何锁；内部锁 `park_mu[s]` 评估谓词后放锁返回（内部私有 `eval_locked` 供 `wait_until_work` 复用避免重入）。
    pub(crate) fn eval_park_pred(
        &self,
        s: usize,
        tables: &TopologyQueues,
        d_lease_avail: &std::sync::atomic::AtomicBool,
        worker: &WorkerParkState,
        close_state_u8: u8,
    ) -> ParkPredEval {
        let guard = self.lock_stripe(s);
        let out = self.eval_locked(s, tables, d_lease_avail, worker, close_state_u8);
        drop(guard);
        out
    }

    /// 无超时停车循环（无 `wait_timeout` 参数）：内部持 `park_mu[s]` 评估谓词（用私有 `eval_locked`，不重锁 `park_mu`），
    /// 真则放锁返回 true；假则 `guard.cv_wait(&self.park_cv[s])` 后重检，并维护 `parked_workers`/`wakeups` 计数。
    pub(crate) fn wait_until_work(
        self: &Arc<Self>,
        s: usize,
        tables: &TopologyQueues,
        d_lease_avail: &std::sync::atomic::AtomicBool,
        worker: &mut WorkerParkState,
        close_state: &AtomicU8,
    ) -> bool {
        let mut guard = self.lock_stripe(s);
        loop {
            let close_u8 = close_state.load(Ordering::Acquire);
            let ev = self.eval_locked(s, tables, d_lease_avail, worker, close_u8);
            if ev.ready {
                if close_u8 == 0
                    && self.fatal_reason.load(Ordering::Acquire) == 0
                    && self.helper_hint_pending(s, worker)
                {
                    worker.help_hint_wakes_local += 1;
                }
                drop(guard);
                return true;
            }
            // 仍在同一临界区：先登记 parked_workers 再原子释放 park_mu 进入 Condvar 等待（Mesa 无丢唤醒交接）。
            guard.parked_workers += 1;
            worker.parks_local += 1;
            self.parks_started[s].fetch_add(1, Ordering::Relaxed);
            guard = guard.cv_wait(&self.park_cv[s]);
            guard.parked_workers -= 1;
        }
    }

    /// 入队后统一事件源（调用前所有分组锁与 commit_mu/sched_mu 已放）：按传入目标条纹去重升序遍历；单条纹最多 1+K_help ≤ 3 把 park_mu。
    pub(crate) fn publish_enqueue_and_notify(&self, target_stripes_sorted_dedup: &[usize]) -> EnqueueNotifyResult {
        if self.layout.is_single_group {
            let mut g = self.lock_stripe(0);
            g.wakeups += 1;
            self.park_cv[0].notify_all();
            #[cfg(test)]
            self.test_counts.notify_all_calls[0].fetch_add(1, Ordering::Relaxed);
            return EnqueueNotifyResult::Normal;
        }

        let mut any_exhausted = false;
        for (idx, &t) in target_stripes_sorted_dedup.iter().enumerate() {
            if t >= self.layout.p_resp || target_stripes_sorted_dedup[..idx].contains(&t) {
                continue;
            }
            let published = {
                let mut g = self.lock_stripe(t);
                let cur = self.helper_gen_pub[t].gen.load(Ordering::Relaxed);
                match cur.checked_add(1) {
                    Some(next) => {
                        self.helper_gen_pub[t].gen.store(next, Ordering::Release);
                        g.wakeups += 1;
                        self.park_cv[t].notify_all();
                        #[cfg(test)]
                        self.test_counts.notify_all_calls[t].fetch_add(1, Ordering::Relaxed);
                        true
                    }
                    None => {
                        // F14：计数器永停 u64::MAX 不回绕，置 helper_exhausted 与一次性首因 fatal_reason。
                        self.helper_exhausted.store(true, Ordering::Release);
                        let _ = self.fatal_reason.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire);
                        false
                    }
                }
            };
            if published {
                for &s in &self.layout.helper_source_set[t] {
                    let mut gs = self.lock_stripe(s);
                    gs.wakeups += 1;
                    self.park_cv[s].notify_one();
                    #[cfg(test)]
                    self.test_counts.notify_one_calls[s].fetch_add(1, Ordering::Relaxed);
                }
            } else {
                any_exhausted = true;
            }
        }

        if any_exhausted {
            // 放锁后生命周期广播：所有已停车 worker 醒来见分支 (a) 恒真立即退出，绝不挂死。
            self.notify_all_lifecycle();
            EnqueueNotifyResult::HelperGenExhausted
        } else {
            EnqueueNotifyResult::Normal
        }
    }

    /// `LeasePermit::drop` 通知（调用前 `lease_mu` 已放）：对 `layout.w_d` 每条纹锁 `park_mu` → `notify_one` → 放锁；返回 `park_mu` 加锁次数。
    pub(crate) fn notify_lease_released(&self) -> usize {
        let mut locks = 0usize;
        for &s in &self.layout.w_d {
            if s < self.park_mu.len() {
                let mut g = self.lock_stripe(s);
                g.wakeups += 1;
                self.park_cv[s].notify_one();
                #[cfg(test)]
                self.test_counts.notify_one_calls[s].fetch_add(1, Ordering::Relaxed);
                locks += 1;
            }
        }
        locks
    }

    /// 控制器窗口上调通知（调用前 `lease_mu` 已放）：对 `w_d` 每条纹锁一次 `park_mu`，锁内 `min(free_now as usize, 4)` 次 `notify_one` 后放锁。
    pub(crate) fn notify_window_increase(&self, free_now: u64) {
        let n = (free_now as usize).min(4);
        for &s in &self.layout.w_d {
            if s < self.park_mu.len() {
                let _g = self.lock_stripe(s);
                for _ in 0..n {
                    self.park_cv[s].notify_one();
                    #[cfg(test)]
                    self.test_counts.notify_one_calls[s].fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    /// close/cancel 生命周期广播：对每个 `s ∈ 0..P_park` 锁内 `notify_all` 后放锁。
    pub(crate) fn notify_all_lifecycle(&self) {
        for s in 0..self.park_mu.len() {
            let _g = self.lock_stripe(s);
            self.park_cv[s].notify_all();
            #[cfg(test)]
            self.test_counts.notify_all_calls[s].fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn stripe_stats(&self, s: usize) -> ParkStripeStats {
        let g = self.lock_stripe(s);
        ParkStripeStats {
            parks_started: self.parks_started[s].load(Ordering::Relaxed),
            wakeups_total: g.wakeups,
            currently_parked_workers: g.parked_workers as usize,
        }
    }
    pub(crate) fn total_wakeups(&self) -> u64 {
        (0..self.park_mu.len()).map(|s| self.lock_stripe(s).wakeups).sum()
    }
    pub(crate) fn helper_gen(&self, t: usize) -> u64 { self.helper_gen_pub[t].gen.load(Ordering::Acquire) }
    pub(crate) fn helper_exhausted(&self) -> bool { self.helper_exhausted.load(Ordering::Acquire) }

    /// 仅测试：把 worker 的 tls_seen_gen 同步到初始注入代际（避免 F14 注入 MAX-1 初值时首睡被假 hint 放行）。
    #[cfg(test)]
    pub(crate) fn init_worker_seen_for_test(&self, worker: &mut WorkerParkState) {
        worker.tls_seen_gen.clear();
        worker.tls_seen_gen.reserve(self.helper_gen_pub.len());
        for slot in &self.helper_gen_pub {
            worker.tls_seen_gen.push(slot.gen.load(Ordering::Acquire));
        }
    }

    #[cfg(test)]
    fn test_reset_counts(&self) {
        for v in &self.test_counts.park_mu_locks {
            v.store(0, Ordering::Relaxed);
        }
        for v in &self.test_counts.notify_one_calls {
            v.store(0, Ordering::Relaxed);
        }
        for v in &self.test_counts.notify_all_calls {
            v.store(0, Ordering::Relaxed);
        }
    }

    #[cfg(test)]
    fn test_count_snapshot(&self, counters: &[std::sync::atomic::AtomicUsize]) -> Vec<usize> {
        counters.iter().map(|c| c.load(Ordering::Relaxed)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiered_basin::experiment::lock_audit::{
        audit_violation_count, global_violation_pairs_for_test, reset_audit_for_thread,
    };
    use crate::tiered_basin::experiment::topology_g::GQueues;
    use crate::tiered_basin::experiment::topology_s::SQueues;
    use crate::tiered_basin::experiment::types::{GroupShardData, LocalBucket};
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn nz(v: usize) -> NonZeroUsize { NonZeroUsize::new(v).expect("non-zero test constant") }

    fn new_worker_state(p_park: usize) -> WorkerParkState {
        WorkerParkState {
            tls_seen_gen: vec![0; p_park],
            help_hint_wakes_local: 0,
            help_hint_claims_local: 0,
            parks_local: 0,
        }
    }

    fn make_group_data(buckets: &[(usize, usize, usize)], w: usize, k: usize) -> GroupShardData {
        let mut local = Vec::with_capacity(buckets.len());
        let mut pos_of = vec![u32::MAX; w * k];
        for (i, &(t, c, tag_len)) in buckets.iter().enumerate() {
            let mut b = LocalBucket::new(t as u16, c as u16, 4);
            b.tag_len = tag_len;
            if t * k + c < pos_of.len() {
                pos_of[t * k + c] = i as u32;
            }
            local.push(b);
        }
        GroupShardData {
            buckets: local,
            pos_of: pos_of.into_boxed_slice(),
            non_empty_hint: 0,
            pending_in_group: 0,
        }
    }

    fn make_s_queues(specs: &[Vec<(usize, usize, usize)>], w: usize, k: usize) -> TopologyQueues {
        let shards = specs
            .iter()
            .enumerate()
            .map(|(g, b)| AuditMutex::new(make_group_data(b, w, k), LockId::ShardSMu(g)))
            .collect();
        TopologyQueues::S(SQueues { shards, p_s: specs.len(), k, w })
    }

    fn make_g_queues(buckets: &[(usize, usize, usize)], w: usize, k: usize) -> TopologyQueues {
        TopologyQueues::G(GQueues {
            sched_mu: AuditMutex::new(make_group_data(buckets, w, k), LockId::SchedMu),
            k,
            w,
        })
    }

    fn g2b_from_specs(specs: &[Vec<(usize, usize, usize)>]) -> Vec<Vec<(usize, usize)>> {
        specs
            .iter()
            .map(|v| v.iter().map(|&(t, c, _)| (t, c)).collect())
            .collect()
    }

    fn s_geom_groups(p_s: usize, w: usize, k: usize) -> Vec<Vec<(usize, usize)>> {
        let mut out = vec![Vec::new(); p_s];
        for t in 0..w {
            for c in 0..k {
                out[(t * k + c) % p_s].push((t, c));
            }
        }
        out
    }

    fn wait_until_cond(timeout: Duration, mut cond: impl FnMut() -> bool) {
        let deadline = Instant::now() + timeout;
        while !cond() {
            assert!(Instant::now() < deadline, "condition timed out after {timeout:?}");
            std::thread::yield_now();
        }
    }

    #[test]
    fn t_f13_mapping_non_multiple_of_4_matrix() {
        let combos = [
            (5usize, 11usize, 4usize),
            (6, 13, 4),
            (3, 7, 4),
            (1, 2, 4),
            (7, 10, 3),
            (4, 6, 5),
        ];
        for (n, g_cnt, p_park) in combos {
            let mut group_to_buckets = vec![Vec::new(); g_cnt];
            let bucket_groups = g_cnt.min(12);
            for (g, slots) in group_to_buckets.iter_mut().enumerate().take(bucket_groups) {
                // 每组至多 1 个桶，保证 D_s/L_pred/B_reads 上限内。
                slots.push((g % 2, g % 3));
            }
            let is_d_class = vec![false, true, false];
            let layout = compute_park_layout(
                n, g_cnt, 3, nz(p_park), false, &group_to_buckets, &is_d_class,
            )
            .expect("small F13 geometry within caps");

            assert_eq!(layout.p_park, p_park);
            assert_eq!(layout.p_resp, n.min(p_park));
            let p_resp = layout.p_resp;
            let p_active: Vec<usize> = (0..p_resp).collect();
            let k_help = (p_resp - 1).min(2);

            // ① s_w 映射与每个活跃条纹责任 worker 非空（w = s 在集内）。
            for w in 0..n {
                assert_eq!(worker_stripe(w, p_park), w % p_park);
                assert!(worker_stripe(w, p_park) < p_park);
            }
            for &s in &p_active {
                let rworkers: Vec<usize> = (0..n).filter(|&w| worker_stripe(w, p_park) == s).collect();
                assert!(!rworkers.is_empty() && rworkers.contains(&s));
            }

            // ② stripe_of 与 D_s 两两不交完备划分，s >= P_resp 恒空。
            let mut seen_groups = vec![0usize; g_cnt];
            assert_eq!(layout.d_s.len(), p_park);
            for s in 0..p_park {
                if s >= p_resp {
                    assert!(layout.d_s[s].is_empty());
                    assert!(layout.help_targets[s].is_empty());
                    assert!(layout.helper_source_set[s].is_empty());
                    assert!(layout.helper_candidate_groups[s].is_empty());
                    continue;
                }
                for &g in &layout.d_s[s] {
                    assert!(g < g_cnt);
                    assert_eq!(stripe_of(g, p_resp), s);
                    assert_eq!(g % p_resp, s);
                    seen_groups[g] += 1;
                }
            }
            assert!(seen_groups.iter().all(|&c| c == 1));

            // ③ S_D / W_D / HelpStripeTargets / HelperSourceSet 全部 ⊆ P_active 且有序去重。
            for set in [&layout.s_d, &layout.w_d] {
                let mut sorted = set.clone();
                sorted.sort_unstable();
                sorted.dedup();
                assert_eq!(*set, sorted);
                assert!(set.iter().all(|s| p_active.contains(s)));
            }
            for s in 0..p_park {
                for &t in &layout.help_targets[s] {
                    assert!(p_active.contains(&t) && t != s);
                }
                for &src in &layout.helper_source_set[s] {
                    assert!(p_active.contains(&src) && src != s);
                }
            }

            // ④ 转置互逆、HelperSourceSet 精确规模与 help_targets 无自反/重复。
            for t in 0..p_park {
                if t >= p_resp {
                    continue;
                }
                assert_eq!(layout.helper_source_set[t].len(), k_help);
                for &s in &layout.helper_source_set[t] {
                    assert!(layout.help_targets[s].contains(&t));
                }
            }
            for s in 0..p_park {
                for &t in &layout.help_targets[s] {
                    assert!(layout.helper_source_set[t].contains(&s));
                }
            }

            // ⑤ HelperCandidateGroups 精确等于目标责任集持桶组并集、不含本条纹组、与 c_cand 一致。
            for s in 0..p_park {
                let mut expected_cand = Vec::new();
                for &t in &layout.help_targets[s] {
                    for &g in &layout.d_s[t] {
                        if group_to_buckets[g].is_empty() {
                            continue;
                        }
                        assert!(!expected_cand.contains(&g));
                        expected_cand.push(g);
                    }
                }
                expected_cand.sort_unstable();
                assert_eq!(layout.helper_candidate_groups[s], expected_cand);
                assert!(layout.helper_candidate_groups[s].iter().all(|&g| !layout.d_s[s].contains(&g)));
                assert_eq!(layout.c_cand[s], layout.helper_candidate_groups[s].len());
            }
            assert_eq!(layout.c_cand_max, layout.c_cand.iter().copied().max().unwrap_or(0));

            // ⑥ PredScanGroups 结构、own_len 前缀、条目编码与四项 max 字段一致。
            assert_eq!(layout.pred_inline.len(), p_park);
            let mut max_l = 0;
            let mut max_b = 0;
            let mut max_d = 0;
            for s in 0..p_resp {
                let inl = &layout.pred_inline[s];
                max_d = max_d.max(layout.d_s[s].len());
                max_l = max_l.max(inl.count as usize);
                let own_expected: Vec<usize> = layout.d_s[s]
                    .iter()
                    .copied()
                    .filter(|&g| !group_to_buckets[g].is_empty())
                    .collect();
                assert_eq!(inl.own_len as usize, own_expected.len());
                let mut sum_entries = 0usize;
                for i in 0..inl.count as usize {
                    let r = &inl.entries[i];
                    let g = r.group_id as usize;
                    if i < inl.own_len as usize {
                        assert_eq!(g, own_expected[i]);
                    } else {
                        assert!(own_expected.binary_search(&g).is_err());
                        assert!(layout.helper_candidate_groups[s].contains(&g));
                        assert!(layout.d_group_set.binary_search(&g).is_ok());
                    }
                    sum_entries += r.entry_len as usize;
                }
                max_b = max_b.max(sum_entries);
            }
            assert_eq!(layout.d_s_max, max_d);
            assert_eq!(layout.l_pred_max, max_l);
            assert_eq!(layout.b_reads_max, max_b);
            assert!(validate_pred_limits(
                layout.d_s_max, layout.l_pred_max, layout.c_cand_max, layout.b_reads_max,
            ).is_ok());
            for groups in &layout.helper_candidate_groups {
                for &g in groups {
                    assert!(!group_to_buckets[g].is_empty() && layout.bucket_group_set.binary_search(&g).is_ok());
                }
            }
            // W_D 覆盖 S_D 与 S_D 的 helper 源闭包。
            if !layout.s_d.is_empty() {
                assert!(layout.s_d.iter().all(|s| layout.w_d.contains(s)));
            }
            for &t in &layout.s_d {
                assert!(layout.helper_source_set[t].iter().all(|s| layout.w_d.contains(s)));
            }
        }
    }

    #[test]
    fn t_f13_p_park_formal_constant_is_4() {
        assert_eq!(P_PARK_FORMAL, 4);
        assert_eq!(D_S_CAP, 8);
        assert_eq!(G_PRED_MAX, 24);
        assert_eq!(C_PRED_MAX, 16);
        assert_eq!(B_PRED_READS_MAX, 24);
        assert_eq!(pred_tables_fixed_bytes(4), 384 * 4 + 64);
        let g2b = s_geom_groups(4, 4, 4);
        let layout = compute_park_layout(
            16, 4, 4, nz(P_PARK_FORMAL), false, &g2b, &[false, false, true, true],
        )
        .unwrap();
        assert_eq!(layout.p_park, 4);
        assert_eq!(layout.p_resp, 4);
    }

    #[test]
    fn t_f15_t3_fail_fast_and_thread_spawn_zero() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        static TEST_SPAWNS: AtomicUsize = AtomicUsize::new(0);
        fn counted_spawn(f: impl FnOnce() + Send + 'static) -> std::thread::JoinHandle<()> {
            TEST_SPAWNS.fetch_add(1, Ordering::Relaxed);
            std::thread::spawn(f)
        }

        // 模拟「先布局校验、后创建 worker 线程」的构造顺序：失败必须在 spawn 前同步返回 Err。
        fn try_spawn_workers_after_layout(
            n: usize, g_cnt: usize, k: usize, p_park: usize, g2b: &[Vec<(usize, usize)>], is_d: &[bool],
        ) -> Result<Vec<std::thread::JoinHandle<()>>, TopologyConfigError> {
            let layout = compute_park_layout(n, g_cnt, k, nz(p_park), false, g2b, is_d)?;
            Ok((0..layout.n_workers.min(4)).map(|_| counted_spawn(|| {})).collect())
        }

        // T3a: S N=32, W=4, k=8, P_park=2 -> D_s = 16 > 8（① 优先于其它超限项）。
        let g2b_a = s_geom_groups(32, 4, 8);
        let err_a = compute_park_layout(32, 32, 8, nz(2), false, &g2b_a, &[false; 8]).err().expect("T3a must Err");
        assert_eq!(
            err_a,
            TopologyConfigError::PredicateFanoutExceeded {
                field: PredLimitField::D_s, actual: 16, limit: 8,
            }
        );
        let before = TEST_SPAWNS.load(Ordering::Relaxed);
        let res_a = try_spawn_workers_after_layout(32, 32, 8, 2, &g2b_a, &[false; 8]);
        assert!(res_a.is_err());
        assert_eq!(TEST_SPAWNS.load(Ordering::Relaxed) - before, 0);

        // T3b: S N=4, W=4, k=16, P_park=4 全 D -> ① D_s=1、② L_pred=3、③ C_cand=2 全过，④ B_reads=48 > 24。
        let g2b_b = s_geom_groups(4, 4, 16);
        let is_d_all = vec![true; 16];
        let err_b = compute_park_layout(4, 4, 16, nz(4), false, &g2b_b, &is_d_all).err().expect("T3b must Err");
        assert_eq!(
            err_b,
            TopologyConfigError::PredicateFanoutExceeded {
                field: PredLimitField::PredTagReads, actual: 48, limit: 24,
            }
        );
        let before_b = TEST_SPAWNS.load(Ordering::Relaxed);
        let res_b = try_spawn_workers_after_layout(4, 4, 16, 4, &g2b_b, &is_d_all);
        assert!(res_b.is_err());
        assert_eq!(TEST_SPAWNS.load(Ordering::Relaxed) - before_b, 0);

        // 控制组：合法布局确实通过包装器 spawn 了线程（证明计数包装器有判别力），并全部回收。
        let g2b_ok = s_geom_groups(4, 4, 2);
        let handles = try_spawn_workers_after_layout(4, 4, 2, 4, &g2b_ok, &[false, false]).unwrap();
        assert_eq!(handles.len(), 4);
        assert_eq!(TEST_SPAWNS.load(Ordering::Relaxed) - before_b, 4);
        for h in handles {
            h.join().unwrap();
        }

        // 非法几何输入同步返回 InvalidGeometry（不截断、不 panic）。
        assert_eq!(
            compute_park_layout(0, 4, 2, nz(4), false, &g2b_ok, &[false, false]).err().expect("zero workers must Err"),
            TopologyConfigError::InvalidGeometry
        );
        assert_eq!(
            compute_park_layout(4, 5, 2, nz(4), false, &g2b_ok, &[false, false]).err().expect("g2b len mismatch must Err"),
            TopologyConfigError::InvalidGeometry
        );
        assert_eq!(
            compute_park_layout(4, 4, 2, nz(4), false, &g2b_ok, &[false]).err().expect("short is_d_class must Err"),
            TopologyConfigError::InvalidGeometry
        );
    }

    #[test]
    fn t_f15_t3c_validate_pred_limits_priority() {
        assert_eq!(
            validate_pred_limits(1, 25, 16, 24),
            Err(TopologyConfigError::PredicateFanoutExceeded {
                field: PredLimitField::PredScanLeafLocks, actual: 25, limit: 24,
            })
        );
        assert_eq!(
            validate_pred_limits(1, 24, 17, 24),
            Err(TopologyConfigError::PredicateFanoutExceeded {
                field: PredLimitField::HelpScanCandidates, actual: 17, limit: 16,
            })
        );
        // 顺序 ① → ② → ③ → ④ 短路优先级。
        assert_eq!(
            validate_pred_limits(9, 25, 17, 25),
            Err(TopologyConfigError::PredicateFanoutExceeded {
                field: PredLimitField::D_s, actual: 9, limit: 8,
            })
        );
        assert_eq!(
            validate_pred_limits(8, 25, 17, 25),
            Err(TopologyConfigError::PredicateFanoutExceeded {
                field: PredLimitField::PredScanLeafLocks, actual: 25, limit: 24,
            })
        );
        assert_eq!(
            validate_pred_limits(8, 24, 17, 25),
            Err(TopologyConfigError::PredicateFanoutExceeded {
                field: PredLimitField::HelpScanCandidates, actual: 17, limit: 16,
            })
        );
        assert_eq!(
            validate_pred_limits(8, 24, 16, 25),
            Err(TopologyConfigError::PredicateFanoutExceeded {
                field: PredLimitField::PredTagReads, actual: 25, limit: 24,
            })
        );
        assert_eq!(validate_pred_limits(8, 24, 16, 24), Ok(()));
        assert_eq!(validate_pred_limits(0, 0, 0, 0), Ok(()));
    }

    #[test]
    fn t_f15_t4_pure_mapping_large_g_cnt() {
        let combos = [(4usize, 5usize, 10_003usize), (7, 13, 999), (1, 1, 1), (3, 3, 10_001)];
        for (p_park, n, g_cnt) in combos {
            let p_resp = n.min(p_park);
            for g in 0..g_cnt {
                let s = stripe_of(g, p_resp);
                assert!(s < p_resp && s < p_park);
            }
            // ①② 两两不交完备划分：按 D_s 定义收集再核对每组恰一次且属于唯一 s。
            let mut assigned = vec![usize::MAX; g_cnt];
            for s in 0..p_resp {
                for (g, slot) in assigned.iter_mut().enumerate() {
                    if g % p_resp == s {
                        assert_eq!(*slot, usize::MAX);
                        *slot = s;
                    }
                }
            }
            assert!(assigned.iter().all(|&s| s < p_resp));

            // ③ 每个非空 D_s 与每个 s ∈ P_active 责任 worker w=s 非空。
            for (s, &a_s) in assigned.iter().enumerate().take(p_resp) {
                let rworkers: Vec<usize> = (0..n).filter(|&w| worker_stripe(w, p_park) == s).collect();
                assert!(rworkers.contains(&s));
                if s < g_cnt {
                    assert_eq!(a_s, s);
                }
            }

            // ④ 小实例全布局（D_s 可过上限者）目标/源集合 ⊆ P_active。
            if g_cnt <= 100 {
                let mut g2b = vec![Vec::new(); g_cnt];
                for (g, slots) in g2b.iter_mut().enumerate() {
                    slots.push((0, g % 2));
                }
                let layout = compute_park_layout(n, g_cnt, 2, nz(p_park), false, &g2b, &[false, false]).unwrap();
                for s in &layout.s_d {
                    assert!(*s < p_resp);
                }
                for t in &layout.help_targets {
                    assert!(t.iter().all(|x| *x < p_resp));
                }
                for src in &layout.helper_source_set {
                    assert!(src.iter().all(|x| *x < p_resp));
                }
            }
        }
    }

    #[test]
    fn t_park_hub_unit_predicate_four_branches_and_eval_counts() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();

        // 组 0 同持 1 CPU 桶 + 1 D 桶；组 1、2 各 1 外部帮助 D 桶；组 3 有 1 本责任外 CPU 桶。
        let specs = vec![
            vec![(0, 0, 0usize), (0, 1, 0usize)],
            vec![(0, 1, 0usize)],
            vec![(0, 1, 0usize)],
            vec![(0, 0, 0usize)],
        ];
        let g2b = g2b_from_specs(&specs);
        let is_d = [false, true];
        let tables = make_s_queues(&specs, 1, 2);
        let layout = compute_park_layout(4, 4, 2, nz(4), false, &g2b, &is_d).unwrap();
        assert_eq!(layout.pred_inline[0].count, 3); // BucketGroups={0}, HelpDGroups={1,2}
        assert_eq!(layout.pred_inline[0].own_len, 1);
        assert_eq!(layout.b_reads_max, 4); // 组0两条目 + 组1一条目 + 组2一条目

        let hub = ParkHub::new(layout, None, PredDiagMode::Clean);
        let d_lease_avail = AtomicBool::new(false);
        let mut worker = new_worker_state(4);
        hub.init_worker_seen_for_test(&mut worker);

        // 基线全假：完整非短路扫描，leaf_locks == count 且不超上限，tag_len_reads == 4 <= 24。
        let ev0 = hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0);
        assert!(!ev0.ready);
        assert_eq!(ev0.leaf_locks_acquired, 3);
        assert_eq!(ev0.leaf_locks_acquired, hub.layout.pred_inline[0].count as usize);
        assert!(ev0.leaf_locks_acquired <= G_PRED_MAX);
        assert_eq!(ev0.tag_len_reads, 4);
        assert!(ev0.tag_len_reads <= B_PRED_READS_MAX);

        // (b) 纯 CPU 责任桶非空独立触发（d_lease_avail=false、hint 已同步）。
        tables.with_group(0, |d| d.buckets[0].tag_len = 1);
        let ev_b = hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0);
        assert!(ev_b.ready);
        assert_eq!(ev_b.leaf_locks_acquired, 1); // 首组命中提前返回
        assert!(ev_b.tag_len_reads <= 24);
        tables.with_group(0, |d| d.buckets[0].tag_len = 0);

        // (b)(c) 共用单次 leaf 锁：组 0 仅 D 桶非空且 d_lease_avail=true -> 一次锁同时判 (b)/(c)，只取 1 次组 0 锁。
        tables.with_group(0, |d| d.buckets[1].tag_len = 1);
        assert!(!hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0).ready); // 窗口满 (c) 假且组0 CPU=0
        let ev_c_own = hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0);
        assert!(!ev_c_own.ready && ev_c_own.leaf_locks_acquired == 3); // 非短路全扫仅 3 次 leaf 锁
        d_lease_avail.store(true, Ordering::Release);
        let ev_bc_shared = hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0);
        assert!(ev_bc_shared.ready);
        assert_eq!(ev_bc_shared.leaf_locks_acquired, 1, "(b)/(c) must share one leaf lock");
        tables.with_group(0, |d| d.buckets[1].tag_len = 0);

        // (c) 扩展帮助目标 D 组非空：s=0 的 D_s 无 D 积压但帮助组 2 有 D 积压且窗口可用 -> 放行。
        tables.with_group(2, |d| d.buckets[0].tag_len = 1);
        assert!(hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0).ready);
        d_lease_avail.store(false, Ordering::Release);
        assert!(!hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0).ready);
        tables.with_group(2, |d| d.buckets[0].tag_len = 0);

        // (d) 跨条纹帮助 hint：发布目标 t=1（s=0 的帮助目标）后独立触发；消费 tls_seen_gen 后回假不自激。
        assert!(matches!(hub.publish_enqueue_and_notify(&[1]), EnqueueNotifyResult::Normal));
        assert_eq!(hub.helper_gen(1), 1);
        let ev_d = hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0);
        assert!(ev_d.ready, "hint branch (d) alone must be ready");
        assert!(ev_d.leaf_locks_acquired <= 3 && ev_d.tag_len_reads <= 24);
        worker.tls_seen_gen[1] = hub.helper_gen(1);
        assert!(!hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0).ready);

        // (a) close_state != 0 与 fatal_reason != 0 均零 leaf 锁直接放行。
        let ev_close1 = hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 1);
        assert!(ev_close1.ready && ev_close1.leaf_locks_acquired == 0);
        let ev_close2 = hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 2);
        assert!(ev_close2.ready && ev_close2.leaf_locks_acquired == 0);

        // publish_enqueue_and_notify 单目标条纹 park_mu 加锁 <= 3、源条纹 notify_one 恰 |HelperSourceSet(t)| 次。
        for t in [0usize, 2usize] {
            hub.test_reset_counts();
            assert!(matches!(hub.publish_enqueue_and_notify(&[t, t]), EnqueueNotifyResult::Normal));
            let locks: usize = hub.test_count_snapshot(&hub.test_counts.park_mu_locks).iter().sum();
            let expected_locks = 1 + hub.layout.helper_source_set[t].len();
            assert_eq!(locks, expected_locks);
            assert!(locks <= 3);
            let one_calls = hub.test_count_snapshot(&hub.test_counts.notify_one_calls);
            let all_calls = hub.test_count_snapshot(&hub.test_counts.notify_all_calls);
            for (s, &got_one) in one_calls.iter().enumerate().take(4) {
                let expected_one = usize::from(hub.layout.helper_source_set[t].contains(&s));
                assert_eq!(got_one, expected_one, "source notify_one stripe {s}");
            }
            assert_eq!(all_calls[t], 1, "target stripe notify_all once");
        }

        // G-win / 单停车组对照：is_single_group 无 helper_gen 自增、分支 (d) 恒假、W_D = {0}、只取 sched_mu 一次。
        let g_tables = make_g_queues(&[(0, 0, 0), (0, 1, 0)], 1, 2);
        let g_g2b = vec![vec![(0, 0), (0, 1)]];
        let g_layout = compute_park_layout(4, 1, 2, nz(1), true, &g_g2b, &is_d).unwrap();
        assert_eq!(g_layout.p_resp, 1);
        assert_eq!(g_layout.w_d, vec![0]);
        let g_hub = ParkHub::new(g_layout, None, PredDiagMode::Clean);
        for _ in 0..3 {
            assert!(matches!(g_hub.publish_enqueue_and_notify(&[0, 0]), EnqueueNotifyResult::Normal));
        }
        assert_eq!(g_hub.helper_gen(0), 0);
        assert_eq!(g_hub.helper_gen_pub[0].gen.swap(99, Ordering::AcqRel), 0);
        let mut g_worker = new_worker_state(1);
        g_worker.tls_seen_gen[0] = 0;
        let g_lease = AtomicBool::new(true);
        let ev_g_hint = g_hub.eval_park_pred(0, &g_tables, &g_lease, &g_worker, 0);
        assert!(!ev_g_hint.ready, "single-group branch (d) must be always false");
        g_tables.with_group(0, |d| d.buckets[1].tag_len = 2);
        let ev_g_d = g_hub.eval_park_pred(0, &g_tables, &g_lease, &g_worker, 0);
        assert!(ev_g_d.ready && ev_g_d.leaf_locks_acquired == 1);

        assert_eq!(
            audit_violation_count(),
            0,
            "ParkHub lock graph must have zero F10 violations, pairs: {:?}",
            global_violation_pairs_for_test()
        );
    }

    #[test]
    fn t_f11_helper_generation_no_stale_overwrite_no_self_loop() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();

        // 8 组每组 1 CPU 桶 -> HelperCandidateGroups 非空；s=0 的 HelpStripeTargets = [1, 2]，HelperSourceSet(1) = [0, 3]。
        let specs: Vec<Vec<(usize, usize, usize)>> = (0..8).map(|_| vec![(0, 0, 0usize)]).collect();
        let g2b = g2b_from_specs(&specs);
        let tables = Arc::new(make_s_queues(&specs, 1, 1));
        let layout = compute_park_layout(4, 8, 1, nz(4), false, &g2b, &[false]).unwrap();
        assert_eq!(layout.help_targets[0], vec![1, 2]);
        assert_eq!(layout.helper_source_set[1], vec![0, 3]);
        let hub = ParkHub::new(layout, None, PredDiagMode::Clean);
        let d_lease_avail = Arc::new(AtomicBool::new(false));
        let close_state = Arc::new(AtomicU8::new(0));

        // 真实睡眠中的 helper worker 在条纹 0 停车；向目标条纹 t=1 仅发 hint（无队列任务）必须经 notify_one 唤醒它。
        let (tx, rx) = mpsc::channel();
        let hub_w = Arc::clone(&hub);
        let tables_w = Arc::clone(&tables);
        let lease_w = Arc::clone(&d_lease_avail);
        let close_w = Arc::clone(&close_state);
        let handle = std::thread::spawn(move || {
            let mut w = new_worker_state(4);
            hub_w.init_worker_seen_for_test(&mut w);
            let ok = hub_w.wait_until_work(0, &tables_w, &lease_w, &mut w, &close_w);
            tx.send((ok, w.help_hint_wakes_local, w.parks_local)).unwrap();
        });
        wait_until_cond(Duration::from_secs(2), || hub.stripe_stats(0).currently_parked_workers == 1);
        assert!(matches!(hub.publish_enqueue_and_notify(&[1]), EnqueueNotifyResult::Normal));
        let (ok, hint_wakes, parks) = rx.recv_timeout(Duration::from_secs(10)).expect("helper wake recv_timeout");
        handle.join().unwrap();
        assert!(ok && hint_wakes >= 1 && parks >= 1);

        // 旧 h_t 写回注入：扫描前快照 h_t=1，扫描期间新入队把 helper_gen[1] 推到 2；写回 h_t 后 hint 仍为真（未被旧值清除）。
        let mut worker = new_worker_state(4);
        hub.init_worker_seen_for_test(&mut worker);
        let h_t = hub.helper_gen(1);
        assert!(matches!(hub.publish_enqueue_and_notify(&[1]), EnqueueNotifyResult::Normal));
        assert_eq!(hub.helper_gen(1), h_t + 1);
        worker.tls_seen_gen[1] = h_t; // 契约：只写回扫描开始前读到的快照 h_t，绝不写扫描后重读值
        assert!(worker.tls_seen_gen[1] < hub.helper_gen(1));
        assert!(hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0).ready);

        // 下一轮完整空扫快照推进到最新 h_t2 后 hint 变假、进入安静睡眠不自激。
        let h_t2 = hub.helper_gen(1);
        worker.tls_seen_gen[1] = h_t2;
        assert!(!hub.eval_park_pred(0, &tables, &d_lease_avail, &worker, 0).ready);
        let wakes_before = hub.total_wakeups();
        let parks_before = hub.stripe_stats(0).parks_started;
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(hub.total_wakeups(), wakes_before);
        assert_eq!(hub.stripe_stats(0).parks_started, parks_before);
        assert!(!hub.helper_exhausted());

        // 窗口释放与窗口上调只通知 W_D，且次数严格受控。
        let mut cpu_only_layout = compute_park_layout(4, 8, 1, nz(4), false, &g2b, &[false]).unwrap();
        cpu_only_layout.w_d = vec![0, 2]; // 显式给定 W_D 验证通知面
        let hub2 = ParkHub::new(cpu_only_layout, None, PredDiagMode::Clean);
        assert_eq!(hub2.notify_lease_released(), 2);
        hub2.notify_window_increase(100);
        let one_calls = hub2.test_count_snapshot(&hub2.test_counts.notify_one_calls);
        assert_eq!(one_calls[0], 1 + 4);
        assert_eq!(one_calls[2], 1 + 4);
        assert_eq!(one_calls[1], 0);
        assert_eq!(one_calls[3], 0);
        assert_eq!(audit_violation_count(), 0, "pairs: {:?}", global_violation_pairs_for_test());
    }

    #[test]
    fn t_f14_helper_gen_exhaustion_fail_closed_and_bounded_exit() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();

        // F14-T1 单元面：MAX-1 -> MAX 正常发布，不置 exhausted、不改 fatal_reason。
        let specs: Vec<Vec<(usize, usize, usize)>> = (0..4).map(|_| vec![(0, 0, 0usize)]).collect();
        let g2b = g2b_from_specs(&specs);
        let layout = compute_park_layout(4, 4, 1, nz(4), false, &g2b, &[false]).unwrap();
        let init = [u64::MAX - 1, 0, 0, 0];
        let hub = ParkHub::new(layout, Some(&init), PredDiagMode::Clean);
        let tables = Arc::new(make_s_queues(&specs, 1, 1));
        let d_lease_avail = Arc::new(AtomicBool::new(false));
        let close_state = Arc::new(AtomicU8::new(0)); // 故意保持 0：验证 fatal_reason 自身即可唤醒全部睡眠者

        assert!(matches!(hub.publish_enqueue_and_notify(&[0]), EnqueueNotifyResult::Normal));
        assert_eq!(hub.helper_gen(0), u64::MAX);
        assert!(!hub.helper_exhausted());
        assert_eq!(hub.fatal_reason.load(Ordering::Acquire), 0);

        // 4 个 worker 分别在各条纹进入真实 cv_wait 停车。
        let (tx, rx) = mpsc::channel();
        let mut handles = Vec::new();
        for s in 0..4 {
            let hub_w = Arc::clone(&hub);
            let tables_w = Arc::clone(&tables);
            let lease_w = Arc::clone(&d_lease_avail);
            let close_w = Arc::clone(&close_state);
            let tx_w = tx.clone();
            handles.push(std::thread::spawn(move || {
                let mut w = new_worker_state(4);
                hub_w.init_worker_seen_for_test(&mut w);
                let t0 = Instant::now();
                let ok = hub_w.wait_until_work(s, &tables_w, &lease_w, &mut w, &close_w);
                tx_w.send((s, ok, t0.elapsed())).unwrap();
            }));
        }
        wait_until_cond(Duration::from_secs(2), || {
            (0..4).map(|s| hub.stripe_stats(s).currently_parked_workers).sum::<usize>() == 4
        });

        // 第二次发布触发 cur == u64::MAX -> checked_add None -> fail-closed。
        hub.test_reset_counts();
        assert!(matches!(hub.publish_enqueue_and_notify(&[0]), EnqueueNotifyResult::HelperGenExhausted));
        assert_eq!(hub.helper_gen(0), u64::MAX, "helper_gen must never wrap to 0");
        assert!(hub.helper_exhausted());
        assert_eq!(hub.fatal_reason.load(Ordering::Acquire), 1);
        assert_eq!(hub.helper_gen(1), 0, "unexhausted stripe gen untouched");
        let one_total: usize = hub.test_count_snapshot(&hub.test_counts.notify_one_calls).iter().sum();
        assert_eq!(one_total, 0, "exhausted target must skip helper notify_one sequence");

        // 全部 4 个已停车线程在 1s 总预算内退出 wait_until_work（close_state 仍为 0，由 fatal_reason 分支 (a) 放行）。
        let exit_deadline = Instant::now() + Duration::from_secs(1);
        for _ in 0..4 {
            let remaining = exit_deadline.saturating_duration_since(Instant::now());
            let (s, ok, _) = rx.recv_timeout(remaining).expect("parked worker must exit within 1s on F14");
            assert!(ok, "worker on stripe {s} woke via lifecycle/fatal branch (a)");
        }
        for h in handles {
            h.join().unwrap();
        }

        // 新 park 立即 fail-closed 返回（零睡眠）；其它未耗尽条纹仍可走 Some 分支但 hint 已被 helper_exhausted 屏蔽。
        let mut w_new = new_worker_state(4);
        hub.init_worker_seen_for_test(&mut w_new);
        let t_new = Instant::now();
        assert!(hub.wait_until_work(2, &tables, &d_lease_avail, &mut w_new, &close_state));
        assert!(t_new.elapsed() < Duration::from_millis(200));
        let ev_after = hub.eval_park_pred(2, &tables, &d_lease_avail, &w_new, 0);
        assert!(ev_after.ready && ev_after.leaf_locks_acquired == 0);
        assert!(matches!(hub.publish_enqueue_and_notify(&[0]), EnqueueNotifyResult::HelperGenExhausted));
        assert_eq!(hub.helper_gen(0), u64::MAX);
        assert_eq!(hub.fatal_reason.load(Ordering::Acquire), 1);
        assert_eq!(audit_violation_count(), 0, "pairs: {:?}", global_violation_pairs_for_test());
    }

    #[test]
    fn t_f14_concurrent_producers_monotonic_and_no_wrap_and_gwin_control() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();

        let specs: Vec<Vec<(usize, usize, usize)>> = (0..4).map(|_| vec![(0, 0, 0usize)]).collect();
        let g2b = g2b_from_specs(&specs);
        let layout = compute_park_layout(4, 4, 1, nz(4), false, &g2b, &[false]).unwrap();
        let init = [u64::MAX - 5, u64::MAX - 3, 0, 0];
        let hub = ParkHub::new(layout, Some(&init), PredDiagMode::Clean);
        let (tx, rx) = mpsc::channel();
        let mut handles = Vec::new();
        for tid in 0..8 {
            let hub_w = Arc::clone(&hub);
            let tx_w = tx.clone();
            handles.push(std::thread::spawn(move || {
                let mut ok_count = 0u32;
                for it in 0..20 {
                    let targets: &[usize] = if (tid + it) % 2 == 0 { &[0, 1] } else { &[1, 0] };
                    if matches!(hub_w.publish_enqueue_and_notify(targets), EnqueueNotifyResult::Normal) {
                        ok_count += 1;
                    }
                }
                tx_w.send(ok_count).unwrap();
            }));
        }
        for _ in 0..8 {
            rx.recv_timeout(Duration::from_secs(10)).expect("concurrent producer finished");
        }
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(hub.helper_gen(0), u64::MAX);
        assert_eq!(hub.helper_gen(1), u64::MAX);
        assert_eq!(hub.helper_gen(2), 0);
        assert_eq!(hub.helper_gen(3), 0);
        assert!(hub.helper_exhausted());
        assert_eq!(hub.fatal_reason.load(Ordering::Acquire), 1);

        // G-win 对照：单组发布永不自增 helper_gen，即便 gen 槽停在 MAX 也不触发 helper 耗尽。
        let g_layout = compute_park_layout(2, 1, 1, nz(1), true, &[vec![(0, 0)]], &[false]).unwrap();
        let g_hub = ParkHub::new(g_layout, Some(&[u64::MAX]), PredDiagMode::Clean);
        assert!(matches!(g_hub.publish_enqueue_and_notify(&[0]), EnqueueNotifyResult::Normal));
        assert_eq!(g_hub.helper_gen(0), u64::MAX);
        assert!(!g_hub.helper_exhausted());
        assert_eq!(g_hub.fatal_reason.load(Ordering::Acquire), 0);
        assert_eq!(audit_violation_count(), 0, "pairs: {:?}", global_violation_pairs_for_test());
    }

    #[test]
    fn t_f7_park_deterministic_interleaves_and_e2e_close_silence() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();

        // 切点 1：producer 在 worker 检查谓词之前完成 push + notify -> worker 绝不睡（直接命中）。
        let specs: Vec<Vec<(usize, usize, usize)>> = (0..4).map(|_| vec![(0, 0, 0usize)]).collect();
        let g2b = g2b_from_specs(&specs);
        let tables = Arc::new(make_s_queues(&specs, 1, 1));
        let layout = compute_park_layout(4, 4, 1, nz(4), false, &g2b, &[false]).unwrap();
        let hub = ParkHub::new(layout, None, PredDiagMode::Clean);
        let d_lease_avail = AtomicBool::new(false);
        let close_state = AtomicU8::new(0);
        let mut w1 = new_worker_state(4);
        tables.with_group(0, |d| { d.buckets[0].tag_len += 1; d.pending_in_group += 1; });
        assert!(matches!(hub.publish_enqueue_and_notify(&[0]), EnqueueNotifyResult::Normal));
        let t0 = Instant::now();
        assert!(hub.wait_until_work(0, &tables, &d_lease_avail, &mut w1, &close_state));
        assert!(t0.elapsed() < Duration::from_millis(200) && w1.parks_local == 0);
        tables.with_group(0, |d| { d.buckets[0].tag_len -= 1; d.pending_in_group -= 1; });

        // 切点 2：worker 已在 cv_wait 登记等待（currently_parked_workers==1）后 producer 才 push + notify -> 必醒、零丢失。
        let (tx2, rx2) = mpsc::channel();
        let hub2 = Arc::clone(&hub);
        let tables2 = Arc::clone(&tables);
        let handle2 = std::thread::spawn(move || {
            let mut w = new_worker_state(4);
            hub2.init_worker_seen_for_test(&mut w);
            let lease = AtomicBool::new(false);
            let close = AtomicU8::new(0);
            let ok = hub2.wait_until_work(1, &tables2, &lease, &mut w, &close);
            tx2.send((ok, w.parks_local)).unwrap();
        });
        wait_until_cond(Duration::from_secs(2), || hub.stripe_stats(1).currently_parked_workers == 1);
        tables.with_group(1, |d| { d.buckets[0].tag_len += 1; d.pending_in_group += 1; });
        assert!(matches!(hub.publish_enqueue_and_notify(&[1]), EnqueueNotifyResult::Normal));
        let (ok2, parks2) = rx2.recv_timeout(Duration::from_secs(10)).expect("interleave 2 wakeup");
        handle2.join().unwrap();
        assert!(ok2 && parks2 >= 1);

        // 端到端多线程生产-消费 + 跨条纹帮助扫描 + 代际快照写回 + 排空后静默 + close 1s 有界退出。
        let e2e_g2b = s_geom_groups(8, 2, 4); // 8 组各 1 桶，4 停车条纹各责任 2 组
        let e2e_specs: Vec<Vec<(usize, usize, usize)>> = e2e_g2b
            .iter()
            .map(|b| b.iter().map(|&(t, c)| (t, c, 0usize)).collect())
            .collect();
        let e2e_tables = Arc::new(make_s_queues(&e2e_specs, 2, 4));
        let e2e_layout = compute_park_layout(4, 8, 4, nz(4), false, &e2e_g2b, &[false; 4]).unwrap();
        let e2e_hub = ParkHub::new(e2e_layout, None, PredDiagMode::Clean);
        let commit_mu = Arc::new(AuditMutex::new(0u64, LockId::CommitMu));
        let prod_done = Arc::new(AtomicBool::new(false));
        let e2e_close = Arc::new(AtomicU8::new(0));
        let e2e_lease = Arc::new(AtomicBool::new(false));
        const TOTAL: usize = 4_000;

        let (done_tx, done_rx) = mpsc::channel();
        let mut worker_handles = Vec::new();
        for w in 0..4usize {
            let hub_c = Arc::clone(&e2e_hub);
            let tables_c = Arc::clone(&e2e_tables);
            let commit_c = Arc::clone(&commit_mu);
            let prod_done_c = Arc::clone(&prod_done);
            let close_c = Arc::clone(&e2e_close);
            let lease_c = Arc::clone(&e2e_lease);
            let done_tx_c = done_tx.clone();
            worker_handles.push(std::thread::spawn(move || {
                let s = worker_stripe(w, hub_c.layout.p_park);
                let mut ws = new_worker_state(hub_c.layout.p_park);
                let mut claimed_local = 0usize;
                let mut help_claims_local = 0usize;
                loop {
                    let mut got = false;
                    {
                        // 模拟 GCST：commit_mu 保护认领，内层一次只短锁 1 个分组（F10 CommitMu -> ShardSMu）。
                        let _cm = commit_c.lock();
                        for &g in &hub_c.layout.d_s[s] {
                            if tables_c.with_group(g, |d| {
                                if d.buckets[0].tag_len > 0 {
                                    d.buckets[0].tag_len -= 1;
                                    d.pending_in_group -= 1;
                                    true
                                } else { false }
                            }) {
                                got = true;
                                claimed_local += 1;
                                break;
                            }
                        }
                        if !got {
                            // 跨条纹帮助：扫描前记录快照 h_t，完整空扫才写回 tls_seen_gen。
                            let mut snaps: Vec<(usize, u64)> = Vec::with_capacity(hub_c.layout.help_targets[s].len());
                            for &t in &hub_c.layout.help_targets[s] {
                                snaps.push((t, hub_c.helper_gen(t)));
                            }
                            let mut help_hit = false;
                            for &g in &hub_c.layout.helper_candidate_groups[s] {
                                if tables_c.with_group(g, |d| {
                                    if d.buckets[0].tag_len > 0 {
                                        d.buckets[0].tag_len -= 1;
                                        d.pending_in_group -= 1;
                                        true
                                    } else { false }
                                }) {
                                    help_hit = true;
                                    claimed_local += 1;
                                    help_claims_local += 1;
                                    break;
                                }
                            }
                            if !help_hit {
                                for (t, h) in snaps {
                                    ws.tls_seen_gen[t] = h;
                                }
                            }
                        }
                    } // commit_mu 在此释放，绝不持 CommitMu 进入 park_mu

                    if got {
                        continue;
                    }
                    if prod_done_c.load(Ordering::Acquire) {
                        if tables_c.total_pending_items() == 0 {
                            break;
                        }
                        std::thread::yield_now();
                        continue;
                    }
                    assert!(hub_c.wait_until_work(s, &tables_c, &lease_c, &mut ws, &close_c));
                }
                done_tx_c.send((w, claimed_local, help_claims_local, ws.parks_local)).unwrap();
            }));
        }

        let producer_hub = Arc::clone(&e2e_hub);
        let producer_tables = Arc::clone(&e2e_tables);
        let producer_done = Arc::clone(&prod_done);
        let (p_tx, p_rx) = mpsc::channel();
        let producer_handle = std::thread::spawn(move || {
            for i in 0..TOTAL {
                let g = i % producer_tables.group_count();
                producer_tables.with_group(g, |d| {
                    d.buckets[0].tag_len += 1;
                    d.pending_in_group += 1;
                });
                let target = stripe_of(g, producer_hub.layout.p_resp);
                assert!(matches!(producer_hub.publish_enqueue_and_notify(&[target]), EnqueueNotifyResult::Normal));
            }
            producer_done.store(true, Ordering::Release);
            // 最后一次全条纹事件发布，唤醒所有仍在 cv_wait 的 worker 进入退出检查。
            let all: Vec<usize> = (0..producer_hub.layout.p_resp).collect();
            assert!(matches!(producer_hub.publish_enqueue_and_notify(&all), EnqueueNotifyResult::Normal));
            p_tx.send(()).unwrap();
        });

        p_rx.recv_timeout(Duration::from_secs(10)).expect("producer finished within 10s");
        let mut total_claimed = 0usize;
        let mut total_help_claims = 0usize;
        let mut total_parks = 0u64;
        for _ in 0..4 {
            let (_w, c, hc, pk) = done_rx.recv_timeout(Duration::from_secs(10)).expect("worker drain recv_timeout");
            total_claimed += c;
            total_help_claims += hc;
            total_parks += pk;
        }
        producer_handle.join().unwrap();
        for h in worker_handles {
            h.join().unwrap();
        }
        assert_eq!(total_claimed, TOTAL, "zero lost or duplicated tasks across stripes");
        assert_eq!(e2e_tables.total_pending_items(), 0);
        assert!(total_help_claims > 0, "cross-stripe help path actually claimed foreign tasks");
        assert!(total_parks > 0, "workers genuinely parked and woke on notifications");

        // F7-1 机制单元核对：排空后无通知源静默窗内 wakeups 与 parks_started 增量 == 0。
        let park_targets: Vec<usize> = (0..4).collect();
        assert!(matches!(e2e_hub.publish_enqueue_and_notify(&park_targets), EnqueueNotifyResult::Normal));
        std::thread::sleep(Duration::from_millis(50)); // 等残留通知处理完（此处无新 worker 在睡）
        let wake_base = e2e_hub.total_wakeups();
        let parks_base: u64 = (0..4).map(|s| e2e_hub.stripe_stats(s).parks_started).sum();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(e2e_hub.total_wakeups(), wake_base);
        assert_eq!((0..4).map(|s| e2e_hub.stripe_stats(s).parks_started).sum::<u64>(), parks_base);

        // 生命周期关闭阶段：新起 4 个 worker 停车后 close_state=2 + notify_all_lifecycle，1s 内全部退出。
        let (c_tx, c_rx) = mpsc::channel();
        let mut close_handles = Vec::new();
        for w in 0..4usize {
            let hub_c = Arc::clone(&e2e_hub);
            let tables_c = Arc::clone(&e2e_tables);
            let close_c = Arc::clone(&e2e_close);
            let lease_c = Arc::clone(&e2e_lease);
            let c_tx_c = c_tx.clone();
            close_handles.push(std::thread::spawn(move || {
                let s = worker_stripe(w, 4);
                let mut ws = new_worker_state(4);
                hub_c.init_worker_seen_for_test(&mut ws);
                let exited_cleanly = hub_c.wait_until_work(s, &tables_c, &lease_c, &mut ws, &close_c)
                    && close_c.load(Ordering::Acquire) != 0;
                c_tx_c.send(exited_cleanly).unwrap();
            }));
        }
        wait_until_cond(Duration::from_secs(2), || {
            (0..4).map(|s| e2e_hub.stripe_stats(s).currently_parked_workers).sum::<usize>() == 4
        });
        // 4 个已停车 worker 静默 100ms 验证唤醒计数零增长（无周期轮询/无自激）。
        let silent_wakes = e2e_hub.total_wakeups();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(e2e_hub.total_wakeups(), silent_wakes);

        e2e_close.store(2, Ordering::Release);
        e2e_hub.notify_all_lifecycle();
        let close_deadline = Instant::now() + Duration::from_secs(1);
        for _ in 0..4 {
            let rem = close_deadline.saturating_duration_since(Instant::now());
            assert!(c_rx.recv_timeout(rem).expect("close 1s bounded exit"));
        }
        for h in close_handles {
            h.join().unwrap();
        }
        assert_eq!(
            audit_violation_count(),
            0,
            "end-to-end F10 runtime audit must be zero, pairs: {:?}",
            global_violation_pairs_for_test()
        );
    }
}
