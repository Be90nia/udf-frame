use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar};

use super::lock_audit::{AuditMutex, LockId};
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
) -> Result<(), TopologyConfigError> { todo!() }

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
) -> Result<ParkLayout, TopologyConfigError> { todo!() }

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
        Arc::new(Self {
            layout,
            park_mu,
            park_cv,
            helper_gen_pub,
            helper_exhausted: AtomicBool::new(false),
            fatal_reason: AtomicU8::new(0),
            diag_mode,
        })
    }

    /// 调用前必须不持任何锁；内部锁 `park_mu[s]` 评估谓词后放锁返回（内部私有 `eval_locked` 供 `wait_until_work` 复用避免重入）。
    pub(crate) fn eval_park_pred(
        &self,
        s: usize,
        tables: &TopologyQueues,
        d_lease_avail: &std::sync::atomic::AtomicBool,
        worker: &WorkerParkState,
        close_state_u8: u8,
    ) -> ParkPredEval { todo!() }

    /// 无超时停车循环（无 `wait_timeout` 参数）：内部持 `park_mu[s]` 评估谓词（用私有 `eval_locked`，不重锁 `park_mu`），
    /// 真则放锁返回 true；假则 `guard.cv_wait(&self.park_cv[s])` 后重检，并维护 `parked_workers`/`wakeups` 计数。
    pub(crate) fn wait_until_work(
        self: &Arc<Self>,
        s: usize,
        tables: &TopologyQueues,
        d_lease_avail: &std::sync::atomic::AtomicBool,
        worker: &mut WorkerParkState,
        close_state: &AtomicU8,
    ) -> bool { todo!() }

    /// 入队后统一事件源（调用前所有分组锁与 commit_mu/sched_mu 已放）：按传入目标条纹去重升序遍历；单条纹最多 1+K_help ≤ 3 把 park_mu。
    pub(crate) fn publish_enqueue_and_notify(&self, target_stripes_sorted_dedup: &[usize]) -> EnqueueNotifyResult {
        let mut last_s = None;
        for &s in target_stripes_sorted_dedup {
            if s >= self.park_mu.len() || last_s == Some(s) {
                continue;
            }
            last_s = Some(s);
            {
                let mut g = self.park_mu[s].lock();
                g.wakeups += 1;
                self.park_cv[s].notify_one();
            }
        }
        EnqueueNotifyResult::Normal
    }

    /// `LeasePermit::drop` 通知（调用前 `lease_mu` 已放）：对 `layout.w_d` 每条纹锁 `park_mu` → `notify_one` → 放锁；返回 `park_mu` 加锁次数。
    pub(crate) fn notify_lease_released(&self) -> usize {
        let mut locks = 0usize;
        for &s in &self.layout.w_d {
            if s < self.park_mu.len() {
                let mut g = self.park_mu[s].lock();
                g.wakeups += 1;
                self.park_cv[s].notify_one();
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
                let _g = self.park_mu[s].lock();
                for _ in 0..n {
                    self.park_cv[s].notify_one();
                }
            }
        }
    }

    /// close/cancel 生命周期广播：对每个 `s ∈ 0..P_park` 锁内 `notify_all` 后放锁。
    pub(crate) fn notify_all_lifecycle(&self) {
        for s in 0..self.park_mu.len() {
            let _g = self.park_mu[s].lock();
            self.park_cv[s].notify_all();
        }
    }

    pub(crate) fn stripe_stats(&self, s: usize) -> ParkStripeStats {
        let g = self.park_mu[s].lock();
        ParkStripeStats {
            parks_started: 0,
            wakeups_total: g.wakeups,
            currently_parked_workers: g.parked_workers as usize,
        }
    }
    pub(crate) fn total_wakeups(&self) -> u64 {
        (0..self.park_mu.len()).map(|s| self.park_mu[s].lock().wakeups).sum()
    }
    pub(crate) fn helper_gen(&self, t: usize) -> u64 { self.helper_gen_pub[t].gen.load(Ordering::Acquire) }
    pub(crate) fn helper_exhausted(&self) -> bool { self.helper_exhausted.load(Ordering::Acquire) }

    /// 仅测试：把 worker 的 tls_seen_gen 同步到初始注入代际（避免 F14 注入 MAX-1 初值时首睡被假 hint 放行）。
    #[cfg(test)]
    pub(crate) fn init_worker_seen_for_test(&self, worker: &mut WorkerParkState) { todo!() }
}
