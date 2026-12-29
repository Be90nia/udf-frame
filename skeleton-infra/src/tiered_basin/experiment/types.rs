use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::collections::VecDeque;

use crate::tiered_basin::core::{Envelope, TaskSlot};
use crate::tiered_basin::{TaskExit, TaskHandle, TaskOutcome, WaitOutcome};
use super::lease_gate::LeasePermit;
use super::topology_g::GQueues;
use super::topology_h::HQueues;
use super::topology_o::OQueues;
use super::topology_s::SQueues;

pub(crate) use crate::tiered_basin::core::WorkerLocal as ExpWorkerLocal;

/// v3.7 §7.3.1 紧凑桶元素：模型估值 48B（测试断言 `size_of::<LocalBucket>()` 实测核对）。
pub struct LocalBucket {
    pub(crate) q: VecDeque<Envelope>,
    pub(crate) tag_len: usize,
    pub(crate) t: u16,
    pub(crate) c: u16,
}

impl LocalBucket {
    pub(crate) fn new(t: u16, c: u16, initial_cap: usize) -> Self {
        Self { q: VecDeque::with_capacity(initial_cap), tag_len: 0, t, c }
    }
}

/// 独立 64B 缓存行对齐原子布尔（`d_lease_avail` 镜像）。
#[repr(align(64))]
pub(crate) struct AlignedAtomicBool(pub std::sync::atomic::AtomicBool);

impl AlignedAtomicBool {
    pub(crate) fn new(v: bool) -> Self { Self(std::sync::atomic::AtomicBool::new(v)) }
    pub(crate) fn load(&self) -> bool { self.0.load(Ordering::Acquire) }
}

/// 分组桶表锁内状态。`pos_of` 长度恒 `w*k`：全局桶号 `t*k+c` → 本组 `buckets` 局部下标，不属于本组则为 `u32::MAX`。
pub(crate) struct GroupShardData {
    pub(crate) buckets: Vec<LocalBucket>,
    pub(crate) pos_of: Box<[u32]>,
    pub(crate) non_empty_hint: u64,
    pub(crate) pending_in_group: u64,
}

/// 四拓扑队列集合枚举分派（零 `dyn`；`with_group` 任意时刻至多锁 1 个分组锁）。
pub(crate) enum TopologyQueues {
    G(GQueues),
    S(SQueues),
    O(OQueues),
    H(HQueues),
}

impl TopologyQueues {
    pub(crate) fn group_count(&self) -> usize {
        match self {
            Self::G(_) => 1,
            Self::S(q) => q.shards.len(),
            Self::O(q) => q.owners.len(),
            Self::H(q) => q.shards_h.len(),
        }
    } // G=1, S=P_s, O=N, H=4
    pub(crate) fn bucket_w(&self) -> usize {
        match self {
            Self::G(q) => q.w,
            Self::S(q) => q.w,
            Self::O(q) => q.w,
            Self::H(q) => q.w,
        }
    }
    pub(crate) fn bucket_k(&self) -> usize {
        match self {
            Self::G(q) => q.k,
            Self::S(q) => q.k,
            Self::O(q) => q.k,
            Self::H(q) => q.k,
        }
    }
    pub(crate) fn group_of(&self, t: usize, c: usize) -> usize {
        let k = self.bucket_k();
        match self {
            Self::G(_) => 0,
            Self::S(q) => (t * k + c) % q.shards.len(),
            Self::O(q) => c % q.owners.len(),
            Self::H(q) => (t * k + c) % q.shards_h.len(),
        }
    }
    /// 阻塞短锁进入分组 `g`；闭包 `f` 内严禁获取任何其它锁（严禁嵌套调用 `with_group`/`lease_mu`/`park_mu`）。
    pub(crate) fn with_group<R>(&self, g: usize, f: impl FnOnce(&mut GroupShardData) -> R) -> R {
        match self {
            Self::G(q) => {
                let mut guard = q.sched_mu.lock();
                f(&mut guard)
            }
            Self::S(q) => {
                let mut guard = q.shards[g].lock();
                f(&mut guard)
            }
            Self::O(q) => {
                let mut guard = q.owners[g].lock();
                f(&mut guard)
            }
            Self::H(q) => {
                let mut guard = q.shards_h[g].lock();
                f(&mut guard)
            }
        }
    }
    pub(crate) fn total_pending_items(&self) -> usize {
        (0..self.group_count()).map(|g| self.with_group(g, |d| d.pending_in_group as usize)).sum()
    }
    pub(crate) fn capacity_bytes_used(&self) -> usize {
        (0..self.group_count())
            .map(|g| {
                self.with_group(g, |d| {
                    d.buckets
                        .iter()
                        .map(|b| b.q.capacity() * std::mem::size_of::<Envelope>())
                        .sum::<usize>()
                })
            })
            .sum()
    }
}

/// 已提交认领结果：返回给 worker 时 `commit_mu`、全部分组锁、`lease_mu` 均已释放；仅持纯值 `LeasePermit`（如有）。
pub(crate) struct ClaimedTask {
    pub env: Envelope,
    pub pop_now: Instant,
    pub lease_permit: Option<LeasePermit>,
}

/// 原子预算账（CAS 循环无互斥锁、不引入锁边；所有 PoC 臂统一同一实现与成本）。
pub(crate) struct ExpBudgetLedger {
    pub(crate) live_bytes_used: AtomicUsize,
    pub(crate) pending_queued: AtomicUsize,
    pub(crate) peak_high_watermark: AtomicUsize,
    pub(crate) metadata_budget: usize,
    pub(crate) max_pending_tasks: usize,
}

impl ExpBudgetLedger {
    pub(crate) fn new(metadata_budget: usize, max_pending_tasks: usize) -> Self {
        Self {
            live_bytes_used: AtomicUsize::new(0),
            pending_queued: AtomicUsize::new(0),
            peak_high_watermark: AtomicUsize::new(0),
            metadata_budget,
            max_pending_tasks,
        }
    }
    pub(crate) fn try_reserve_batch(&self, total_charge: usize, count: usize) -> bool {
        // Reserve queued task slots first via CAS; roll back if byte budget fails.
        loop {
            let cur_p = self.pending_queued.load(Ordering::Relaxed);
            let Some(next_p) = cur_p.checked_add(count) else { return false };
            if next_p > self.max_pending_tasks {
                return false;
            }
            if self.pending_queued.compare_exchange_weak(cur_p, next_p, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
                break;
            }
        }
        loop {
            let cur_b = self.live_bytes_used.load(Ordering::Relaxed);
            let Some(next_b) = cur_b.checked_add(total_charge) else {
                self.pending_queued.fetch_sub(count, Ordering::AcqRel);
                return false;
            };
            if next_b > self.metadata_budget {
                self.pending_queued.fetch_sub(count, Ordering::AcqRel);
                return false;
            }
            if self.live_bytes_used.compare_exchange_weak(cur_b, next_b, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
                self.peak_high_watermark.fetch_max(next_b, Ordering::Relaxed);
                return true;
            }
        }
    }
    pub(crate) fn release_one(&self, charge: usize) {
        let prev_b = self.live_bytes_used.fetch_sub(charge, Ordering::AcqRel);
        let prev_p = self.pending_queued.fetch_sub(1, Ordering::AcqRel);
        debug_assert!(prev_b >= charge && prev_p >= 1, "budget release underflow");
    }
    pub(crate) fn live_bytes(&self) -> usize { self.live_bytes_used.load(Ordering::Acquire) }
}

/// 公开实验任务句柄：包装内部 `TaskHandle<R>`，句柄 `Drop` 时退还一次槽位预算（与 `main` 槽生命周期对齐）。
pub struct ExperimentTaskHandle<R> {
    pub(crate) inner: Option<TaskHandle<R>>,
    pub(crate) budget: Arc<ExpBudgetLedger>,
    pub(crate) charge: usize,
}

impl<R: 'static> ExperimentTaskHandle<R> {
    pub(crate) fn new(inner: TaskHandle<R>, budget: Arc<ExpBudgetLedger>, charge: usize) -> Self {
        Self { inner: Some(inner), budget, charge }
    }
    pub fn task_id(&self) -> u64 { self.inner.as_ref().map_or(0, |h| h.task_id()) }
    pub fn request_cancel(&self) -> bool { self.inner.as_ref().is_some_and(|h| h.request_cancel()) }
    pub fn outcome(&self) -> Option<TaskOutcome> { self.inner.as_ref().and_then(|h| h.outcome()) }
    pub fn wait(mut self) -> WaitOutcome<R> { self.inner.take().expect("handle inner present").wait() }
    pub fn wait_timeout(&self, dur: Duration) -> WaitOutcome<R> { self.inner.as_ref().expect("handle inner present").wait_timeout(dur) }
}

impl<R> std::fmt::Debug for ExperimentTaskHandle<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExperimentTaskHandle").field("charge", &self.charge).finish()
    }
}

impl<R> Drop for ExperimentTaskHandle<R> {
    fn drop(&mut self) { self.budget.release_one(self.charge); }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExperimentMemoryReport {
    pub delta_h_fixed_bytes: usize,
    pub delta_h_fixed_limit_bytes: usize, // 恒 65_536
    pub h_fixed_gate_ok: bool,
    pub capacity_bytes_used_now: usize,
    pub live_bytes_used_now: usize,
    pub topology_queue_budget_now: usize, // capacity_bytes + live_bytes
    pub peak_high_watermark: usize,
    pub metadata_budget: usize,
    pub budget_gate_ok: bool,
    pub size_of_local_bucket: usize,
    pub size_of_envelope: usize,
    pub size_of_mutex_unit: usize,
    pub size_of_condvar: usize,
}

// 保持 TaskSlot 类型名在签名核对中可解析（内部辅助函数可见）：
pub(crate) fn make_slot_for_experiment(charge: usize, ct: crate::tiered_basin::CancelToken) -> Arc<TaskSlot> {
    Arc::new(TaskSlot::new(charge, std::sync::Weak::new(), ct))
}
// 实现固定为 `Arc::new(TaskSlot::new(charge, std::sync::Weak::new(), ct))`（`TaskSlot::new` 第二参为 `Weak<SharedCore>`，`Weak::new()` 类型推导匹配）。

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiered_basin::CancelToken;

    #[test]
    fn t_types_local_bucket_and_budget_ledger_reserve_release() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let lb = LocalBucket::new(2, 5, 8);
        assert_eq!((lb.t, lb.c, lb.tag_len), (2, 5, 0));
        assert!(lb.q.capacity() >= 8);

        let budget = ExpBudgetLedger::new(100, 3);
        assert!(budget.try_reserve_batch(60, 2));
        assert_eq!(budget.live_bytes(), 60);
        assert_eq!(budget.pending_queued.load(Ordering::Acquire), 2);
        assert_eq!(budget.peak_high_watermark.load(Ordering::Acquire), 60);

        // Over byte budget -> rejected without mutating balances.
        assert!(!budget.try_reserve_batch(50, 1));
        assert_eq!(budget.live_bytes(), 60);
        assert_eq!(budget.pending_queued.load(Ordering::Acquire), 2);

        // Within byte budget but over task count -> rejected without mutating balances.
        assert!(!budget.try_reserve_batch(10, 2));
        assert_eq!(budget.live_bytes(), 60);
        assert_eq!(budget.pending_queued.load(Ordering::Acquire), 2);

        budget.release_one(30);
        assert_eq!(budget.live_bytes(), 30);
        assert_eq!(budget.pending_queued.load(Ordering::Acquire), 1);
        assert!(budget.try_reserve_batch(70, 2));
        assert_eq!(budget.live_bytes(), 100);
        assert_eq!(budget.pending_queued.load(Ordering::Acquire), 3);
        budget.release_one(100);
        budget.release_one(0);
        budget.release_one(0);
        assert_eq!(budget.live_bytes(), 0);
        assert_eq!(budget.pending_queued.load(Ordering::Acquire), 0);
    }

    #[test]
    fn t_types_aligned_atomic_bool_and_make_slot() {
        let flag = AlignedAtomicBool::new(false);
        assert!(!flag.load());
        flag.0.store(true, Ordering::Release);
        assert!(flag.load());
        assert_eq!(std::mem::align_of::<AlignedAtomicBool>(), 64);

        // ct constructed via Default-free crate helper in sibling module context.
        let ct = CancelToken { flag: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)) };
        let slot = make_slot_for_experiment(128, ct);
        assert_eq!(slot.meta_charge, 128);
        assert_eq!(slot.outcome(), None);
    }
}
