use std::cell::UnsafeCell;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::tiered_basin::TaskOutcome;

use super::exp_ledger::ExperimentTerminalLedger;
use super::ext_cap::ExtCapPool;
use super::lock_audit::{AuditMutex, LockId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SimOutcome { OnTime, Expired }

pub(crate) type SvcOutcome = SimOutcome;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlotState { Free, Queued, Serving, Completed, Expired }

pub(crate) struct CompletionCell {
    pub mu: AuditMutex<Option<SimOutcome>>,
    pub cv: Condvar, // 写 cell 后先放 cell.mu guard 再 cell.cv.notify_one()
}

pub(crate) struct SvcSlot {
    pub state: SlotState,
    pub slot_gen: u64,
    pub d_seq: u64,
    pub enqueued_at: Instant,
    pub t_cap_acq: Option<Instant>,
    pub t_svc_commit: Option<Instant>,
    pub t_svc_end: Option<Instant>,
    pub cell: CompletionCell,
}

pub(crate) struct SvcQueueState {
    pub q: VecDeque<(usize, u64)>,
    pub free_list: Vec<usize>,
    pub next_d_seq: u64,
    pub svc_close_flag: bool,
    pub svc_to_serving_total: u64,
    pub svc_completed_total: u64,
    pub svc_expired_total: u64,
    pub good_d_on_time_in_window: u64,
    pub t_barrier: Option<Instant>,
    pub t_meas: Duration,
    pub rt_min_win_ns: Option<u64>,
    pub comp_completed_in_win: u64,
    pub svc_outcome_log: Vec<u8>,          // 1=Completed, 2=Expired，初值 0，锁内写一次断言原值 0
    pub d_seq_for_submit_idx: Vec<u64>,    // 长度 max_d_requests + 余量由构造配置 max_d_requests 定，初值 u64::MAX
}

pub(crate) const CAP_SVC_SLOTS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvcPoolConfig {
    pub service_threads: usize,      // 正式冻结 32（校验 1..=32，正式调用恒 32）
    pub initial_target_cap: u32,     // 初始 W_svc，1..=32
    pub t_q_deadline_ms: u64,        // T_q_deadline（数值 PREREG 冻结值）
    pub h_target_us: u64,            // 纯服务 sleep 标称微秒（calibrate 冻结）
    pub max_d_requests: usize,       // 预分配 exp_reason / svc_outcome_log / d_seq_for_submit_idx 长度
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SvcPoolMetrics {
    pub svc_to_serving_total: u64,
    pub svc_completed_total: u64,
    pub svc_expired_total: u64,
    pub good_d_on_time_in_window: u64,
    pub svc_q_len: usize,
    pub free_slots: usize,
    pub busy_slots: usize,
    pub ext_cap_target: u32,
    pub ext_cap_in_use: u32,
    pub exp_on_time_total: u64,
    pub exp_deadline_timeout_total: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DLedgerAuditReport {
    pub next_d_seq: u64,
    pub admitted_d_from_handles: usize,
    pub exp_on_time_total: u64,
    pub exp_deadline_timeout_total: u64,
    pub d_cancelled_before_start_total: u64,
    pub d_other_abnormal_total: u64,
    pub d_abnormal_public_terminal: u64,
    pub svc_completed_total: u64,
    pub svc_expired_total: u64,
    pub free_list_len: usize,
    pub busy_slots: usize,
    pub svc_q_len: usize,
    pub three_way_mismatch_count: u64,
    pub conservation_ok: bool,
}

pub(crate) struct SvcShared {
    pub mu: AuditMutex<SvcQueueState>,
    pub svc_timeout_cv: Condvar,
    pub slots: Box<UnsafeCell<[SvcSlot; CAP_SVC_SLOTS]>>, // 固定 64 槽，UnsafeCell 覆盖标量内部可变性，Box 地址恒定
    pub ext_cap: Arc<ExtCapPool>,
    pub ledger: ExperimentTerminalLedger,
}

// SAFETY: SvcShared 通过 Arc 跨线程共享。`slots` 内非 `cell` 标量字段的所有读写都只在持 `mu`（svc_mu）
// 临界区内通过 `UnsafeCell::get()` 派生的原始指针执行，绝不形成指向这些标量字段的 `&`/`&mut` 引用逃逸；
// `cell`/`ext_cap`/`ledger` 各自内含 `AuditMutex`/`Condvar` 自同步，互不加锁嵌套。
unsafe impl Sync for SvcShared {}

type SlotsCell = UnsafeCell<[SvcSlot; CAP_SVC_SLOTS]>;

/// 由 `UnsafeCell::get()` 派生第 `i` 个槽位的原始指针（不做解引用、不创建 `&`/`&mut` 引用）。
#[inline]
fn s_ptr(slots: &SlotsCell, i: usize) -> *mut SvcSlot {
    debug_assert!(i < CAP_SVC_SLOTS);
    slots.get().cast::<SvcSlot>().wrapping_add(i)
}

// 标量字段读访问器：调用方必须持有 `svc_mu`；经 `UnsafeCell` 原始指针直接读 Copy 标量（不生成 `&` 引用）。
#[inline]
fn s_state(slots: &SlotsCell, i: usize) -> SlotState {
    unsafe { (*s_ptr(slots, i)).state }
}
#[inline]
fn s_gen(slots: &SlotsCell, i: usize) -> u64 {
    unsafe { (*s_ptr(slots, i)).slot_gen }
}
#[inline]
fn s_dseq(slots: &SlotsCell, i: usize) -> u64 {
    unsafe { (*s_ptr(slots, i)).d_seq }
}
#[inline]
fn s_enq(slots: &SlotsCell, i: usize) -> Instant {
    unsafe { (*s_ptr(slots, i)).enqueued_at }
}
#[inline]
fn s_cap_commit_end(slots: &SlotsCell, i: usize) -> (Option<Instant>, Option<Instant>, Option<Instant>) {
    unsafe {
        let p = s_ptr(slots, i);
        ((*p).t_cap_acq, (*p).t_svc_commit, (*p).t_svc_end)
    }
}

// 标量字段写访问器：写指针直接派生自 `UnsafeCell::get()`；调用方必须持 `svc_mu`，无并发标量引用或写。
#[inline]
fn s_set_state(slots: &SlotsCell, i: usize, v: SlotState) {
    unsafe { (*s_ptr(slots, i)).state = v; }
}
#[inline]
fn s_set_gen(slots: &SlotsCell, i: usize, v: u64) {
    unsafe { (*s_ptr(slots, i)).slot_gen = v; }
}
#[inline]
fn s_set_dseq(slots: &SlotsCell, i: usize, v: u64) {
    unsafe { (*s_ptr(slots, i)).d_seq = v; }
}
#[inline]
fn s_set_enq(slots: &SlotsCell, i: usize, v: Instant) {
    unsafe { (*s_ptr(slots, i)).enqueued_at = v; }
}
#[inline]
fn s_set_cap_commit(slots: &SlotsCell, i: usize, cap: Instant, commit: Instant) {
    unsafe {
        let p = s_ptr(slots, i);
        (*p).t_cap_acq = Some(cap);
        (*p).t_svc_commit = Some(commit);
    }
}
#[inline]
fn s_reset_timestamps(slots: &SlotsCell, i: usize) {
    unsafe {
        let p = s_ptr(slots, i);
        (*p).t_cap_acq = None;
        (*p).t_svc_commit = None;
        (*p).t_svc_end = None;
    }
}
#[inline]
fn s_set_end(slots: &SlotsCell, i: usize, end: Instant) {
    unsafe { (*s_ptr(slots, i)).t_svc_end = Some(end); }
}

/// 返回内嵌 `CompletionCell` 的共享引用：`cell` 字段一经构造绝不整体写入/移动，其可变性全部封装在内部 `AuditMutex` 中。
/// 调用方在持 `svc_mu` 时绝不对 `cell.mu` 加锁（避免叶子锁嵌套）。
#[inline]
fn s_cell(slots: &SlotsCell, i: usize) -> &CompletionCell {
    unsafe { &(*s_ptr(slots, i)).cell }
}

fn new_shared(config: &SvcPoolConfig) -> Arc<SvcShared> {
    let arr: [SvcSlot; CAP_SVC_SLOTS] = std::array::from_fn(|i| SvcSlot {
        state: SlotState::Free,
        slot_gen: 1,
        d_seq: u64::MAX,
        enqueued_at: Instant::now(),
        t_cap_acq: None,
        t_svc_commit: None,
        t_svc_end: None,
        cell: CompletionCell {
            mu: AuditMutex::new(None, LockId::CellMu(i)),
            cv: Condvar::new(),
        },
    });
    let slots: Box<SlotsCell> = Box::new(UnsafeCell::new(arr));
    Arc::new(SvcShared {
        mu: AuditMutex::new(
            SvcQueueState {
                q: VecDeque::with_capacity(CAP_SVC_SLOTS),
                free_list: (0..CAP_SVC_SLOTS).rev().collect(),
                next_d_seq: 0,
                svc_close_flag: false,
                svc_to_serving_total: 0,
                svc_completed_total: 0,
                svc_expired_total: 0,
                good_d_on_time_in_window: 0,
                t_barrier: None,
                t_meas: Duration::ZERO,
                rt_min_win_ns: None,
                comp_completed_in_win: 0,
                svc_outcome_log: vec![0; config.max_d_requests],
                d_seq_for_submit_idx: vec![u64::MAX; config.max_d_requests],
            },
            LockId::SvcMu,
        ),
        svc_timeout_cv: Condvar::new(),
        slots,
        ext_cap: ExtCapPool::new(config.initial_target_cap),
        ledger: ExperimentTerminalLedger::new(config.max_d_requests),
    })
}

/// 异常 unwind 兜底 RAII：声明在闭包内（LeasePermit 内层作用域，先于闭包外 LeasePermit 析构）。
pub(crate) struct SlotLeaseGuard {
    pub(crate) shared: Arc<SvcShared>,
    pub(crate) slot_idx: usize,
    pub(crate) slot_gen: u64,
    pub(crate) armed: bool,
}

impl SlotLeaseGuard {
    pub(crate) fn disarm(&mut self) { self.armed = false; }
}

impl Drop for SlotLeaseGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let slots = &self.shared.slots;
        if self.slot_idx >= CAP_SVC_SLOTS {
            return;
        }
        // Drop 绝不 panic、绝不嵌套其它锁：仅单独持 svc_mu 做保守两分支处理。
        let mut g = self.shared.mu.lock();
        if s_gen(slots, self.slot_idx) != self.slot_gen {
            return;
        }
        match s_state(slots, self.slot_idx) {
            SlotState::Queued => {
                // ① 仍在 svc_q 未转移给胜者：从队列摘除后还槽，代际 +1 使任何旧引用失效。
                let idx = self.slot_idx;
                let my_gen = self.slot_gen;
                g.q.retain(|&(i, gen)| !(i == idx && gen == my_gen));
                s_set_state(slots, idx, SlotState::Free);
                s_set_gen(slots, idx, s_gen(slots, idx).wrapping_add(1));
                g.free_list.push(idx);
            }
            SlotState::Expired | SlotState::Serving | SlotState::Completed | SlotState::Free => {
                // ② 胜者已把该项移出 svc_q：绝不归还槽位避免与锁外 cell 写入撞车，留孤儿槽由收尾回收。
            }
        }
    }
}

pub(crate) fn is_deadline_expired(enqueued_at: Instant, t_q_deadline: Duration, now: Instant) -> bool {
    now >= enqueued_at.checked_add(t_q_deadline).unwrap_or(now)
}

pub(crate) fn can_transition_queued_to_serving(slot_state: SlotState, enqueued_at: Instant, t_q_deadline: Duration, now_commit: Instant) -> bool {
    slot_state == SlotState::Queued && !is_deadline_expired(enqueued_at, t_q_deadline, now_commit)
}

// ---- 以下状态迁移辅助均在已持 svc_mu 下调用，不触碰 cell.mu / 其它锁 ----

fn write_outcome_log_locked(st: &mut SvcQueueState, d_seq: u64, code: u8) {
    if let Some(slot_b) = st.svc_outcome_log.get_mut(d_seq as usize) {
        assert_eq!(*slot_b, 0, "svc_outcome_log written twice for d_seq={d_seq}");
        *slot_b = code;
    }
}

/// 在已持 `svc_mu` 下把已确认 `Queued` 且已从 `svc_q` 摘出的项转为 `Expired`。
fn mark_expired_locked(slots: &SlotsCell, st: &mut SvcQueueState, idx: usize) -> (u64, u64) {
    let gen = s_gen(slots, idx);
    let d_seq = s_dseq(slots, idx);
    debug_assert_eq!(s_state(slots, idx), SlotState::Queued);
    s_set_state(slots, idx, SlotState::Expired);
    write_outcome_log_locked(st, d_seq, 2);
    st.svc_expired_total = st.svc_expired_total.saturating_add(1);
    (gen, d_seq)
}

/// 清理 `now` 时刻已到期（`now >= enqueued_at + T_q_deadline`）的队首连续前缀，返回写入 `out` 的条数。
/// 被 pop 的到期项 100% 记录进 `out`（缓冲满则保留在队首不摘，避免漏写 cell 通知）。
fn expire_due_prefix_locked(
    slots: &SlotsCell,
    st: &mut SvcQueueState,
    deadline: Duration,
    now: Instant,
    out: &mut [(usize, u64, u64)],
) -> usize {
    let mut n = 0usize;
    while let Some(&(idx, gen)) = st.q.front() {
        if idx >= CAP_SVC_SLOTS || s_gen(slots, idx) != gen || s_state(slots, idx) != SlotState::Queued {
            st.q.pop_front();
            continue;
        }
        if n == out.len() || !is_deadline_expired(s_enq(slots, idx), deadline, now) {
            break;
        }
        st.q.pop_front();
        let (_, d_seq) = mark_expired_locked(slots, st, idx);
        out[n] = (idx, gen, d_seq);
        n += 1;
    }
    n
}

/// 队首到期清理单槽辅助（供确定性测试与线性化点调用）。
pub(crate) fn expire_head_if_due_locked(
    slots: &SlotsCell,
    st: &mut SvcQueueState,
    deadline: Duration,
    now: Instant,
) -> Option<(usize, u64, u64)> {
    let mut one = [(0usize, 0u64, 0u64)];
    let n = expire_due_prefix_locked(slots, st, deadline, now, &mut one);
    if n > 0 { Some(one[0]) } else { None }
}

/// 在已持 `svc_mu` 下先清过期前缀，再对首个未过期队首执行 `Queued → Serving` 唯一线性化提交。
/// 显式传 `now_commit` 供测试钉死恰到期边界；生产路径传 `Instant::now()`。
/// 返回 `(committed_ref, cleaned_n)`；调用方放 `svc_mu` 后在锁外写 `cleaned[..cleaned_n]` 的 `Expired` cell。
pub(crate) fn try_serving_commit_at_locked(
    slots: &SlotsCell,
    st: &mut SvcQueueState,
    deadline: Duration,
    t_cap_acq: Instant,
    now_commit: Instant,
    out: &mut [(usize, u64, u64)],
) -> (Option<(usize, u64, u64)>, usize) {
    let mut n = expire_due_prefix_locked(slots, st, deadline, now_commit, out);
    while let Some(&(idx, gen)) = st.q.front() {
        if idx >= CAP_SVC_SLOTS || s_gen(slots, idx) != gen || s_state(slots, idx) != SlotState::Queued {
            st.q.pop_front();
            continue;
        }
        if !can_transition_queued_to_serving(s_state(slots, idx), s_enq(slots, idx), deadline, now_commit) {
            // 防清理与提交之间恰好跨界：同一临界区内按 Expired 规则出队后继续看下一未过期队首。
            if n == out.len() {
                return (None, n);
            }
            st.q.pop_front();
            let (_, d_seq) = mark_expired_locked(slots, st, idx);
            out[n] = (idx, gen, d_seq);
            n += 1;
            continue;
        }
        st.q.pop_front();
        let d_seq = s_dseq(slots, idx);
        s_set_state(slots, idx, SlotState::Serving);
        s_set_cap_commit(slots, idx, t_cap_acq, now_commit);
        st.svc_to_serving_total = st.svc_to_serving_total.saturating_add(1);
        return (Some((idx, gen, d_seq)), n);
    }
    (None, n)
}

fn try_serving_commit_locked(
    slots: &SlotsCell,
    st: &mut SvcQueueState,
    deadline: Duration,
    t_cap_acq: Instant,
    out: &mut [(usize, u64, u64)],
) -> (Option<(usize, u64, u64)>, usize) {
    try_serving_commit_at_locked(slots, st, deadline, t_cap_acq, Instant::now(), out)
}

/// 在已持 `svc_mu` 下执行 `Serving → Completed` 迁移与窗口纯服务时间记账；返回 true 才允许调用方锁外写 cell。
fn complete_serving_locked(
    slots: &SlotsCell,
    st: &mut SvcQueueState,
    idx: usize,
    expected_gen: u64,
    t_svc_start: Instant,
    t_svc_end: Instant,
) -> bool {
    if idx >= CAP_SVC_SLOTS || s_gen(slots, idx) != expected_gen || s_state(slots, idx) != SlotState::Serving {
        return false;
    }
    let d_seq = s_dseq(slots, idx);
    s_set_state(slots, idx, SlotState::Completed);
    s_set_end(slots, idx, t_svc_end);
    write_outcome_log_locked(st, d_seq, 1);
    st.svc_completed_total = st.svc_completed_total.saturating_add(1);
    let dt_ns = t_svc_end.saturating_duration_since(t_svc_start).as_nanos().min(u128::from(u64::MAX)) as u64;
    st.rt_min_win_ns = Some(st.rt_min_win_ns.map_or(dt_ns, |m| m.min(dt_ns)));
    st.comp_completed_in_win = st.comp_completed_in_win.saturating_add(1);
    if let Some(tb) = st.t_barrier {
        if let Some(te) = tb.checked_add(st.t_meas) {
            if t_svc_end >= tb && t_svc_end < te {
                st.good_d_on_time_in_window = st.good_d_on_time_in_window.saturating_add(1);
            }
        }
    }
    true
}

/// 状态机胜者锁外写 cell（一次写入、一次通知；写前与通知前均不持 `svc_mu`/`svc_cap_mu`/`cell.mu`）。
fn write_cell_once(slots: &SlotsCell, idx: usize, outcome: SimOutcome) {
    if idx >= CAP_SVC_SLOTS {
        return;
    }
    let cell = s_cell(slots, idx);
    let wrote = {
        let mut c = cell.mu.lock();
        if c.is_some() {
            false
        } else {
            *c = Some(outcome);
            true
        }
    };
    if wrote {
        cell.cv.notify_one();
    }
}

fn service_worker_loop(shared: Arc<SvcShared>, t_q_deadline: Duration, h_target: Duration) {
    let mut cleaned = [(0usize, 0u64, 0u64); CAP_SVC_SLOTS];
    loop {
        // ① 锁 svc_mu 等队列非空（不持 ExtCapPermit）；关闭则退出。
        {
            let mut g = shared.mu.lock();
            loop {
                if g.svc_close_flag {
                    return;
                }
                if !g.q.is_empty() {
                    break;
                }
                g = g.cv_wait(&shared.svc_timeout_cv);
            }
        }

        // ② 释放 svc_mu 后去锁 svc_cap_mu 获取外部 permit（等 svc_cap_cv 时不持 svc_mu）。
        let Some(permit) = shared.ext_cap.acquire() else {
            let closed = shared.mu.lock().svc_close_flag;
            if closed {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
            continue;
        };
        let t_cap_acq = Instant::now();

        // ③ 带 permit 再进 svc_mu：清过期前缀 + 对未过期队首做 Queued→Serving 唯一线性化点。
        let (committed, cleaned_n) = {
            let mut g = shared.mu.lock();
            if g.svc_close_flag {
                drop(g);
                drop(permit);
                return;
            }
            try_serving_commit_locked(&shared.slots, &mut g, t_q_deadline, t_cap_acq, &mut cleaned)
        };

        // 放 svc_mu 后：锁外写 cleaned 各 cell Expired 并通知（permit 纯值栈上持有，不持任何锁 guard）。
        for &(idx, _gen, _) in &cleaned[..cleaned_n] {
            write_cell_once(&shared.slots, idx, SimOutcome::Expired);
        }

        let Some((slot_idx, slot_gen, _d_seq)) = committed else {
            // 队空或全过期：立即归还 permit 回去睡 svc_timeout_cv，绝不把 permit 扔回重抢。
            drop(permit);
            continue;
        };

        // ④ 锁外纯服务体：t_svc_start → sleep(h_target)（不持 svc_mu）→ t_svc_end。
        let t_svc_start = Instant::now();
        if !h_target.is_zero() {
            std::thread::sleep(h_target);
        } else {
            std::hint::black_box(());
        }
        let t_svc_end = Instant::now();

        // ⑤ Serving→Completed：先放 svc_mu、再锁外 drop ExtCapPermit、最后写 cell OnTime。
        let completed_ok = {
            let mut g = shared.mu.lock();
            complete_serving_locked(&shared.slots, &mut g, slot_idx, slot_gen, t_svc_start, t_svc_end)
        };
        drop(permit);
        if completed_ok {
            write_cell_once(&shared.slots, slot_idx, SimOutcome::OnTime);
        }
    }
}

fn timeout_cleaner_loop(shared: Arc<SvcShared>, t_q_deadline: Duration) {
    let mut cleaned = [(0usize, 0u64, 0u64); CAP_SVC_SLOTS];
    loop {
        let mut g = shared.mu.lock();
        if g.svc_close_flag {
            return;
        }
        let now1 = Instant::now();
        let n = expire_due_prefix_locked(&shared.slots, &mut g, t_q_deadline, now1, &mut cleaned);
        if n > 0 {
            drop(g);
            for &(idx, _gen, _) in &cleaned[..n] {
                write_cell_once(&shared.slots, idx, SimOutcome::Expired);
            }
            continue; // cleaned 非空立即回①重查，不睡眠
        }
        // cleaned 为空且仍持 svc_mu：按最新队首绝对到期点精确睡眠（Mesa cv_wait / cv_wait_timeout）。
        if let Some(&(idx, _)) = g.q.front() {
            if idx >= CAP_SVC_SLOTS {
                drop(g);
                continue;
            }
            let due = s_enq(&shared.slots, idx).checked_add(t_q_deadline).unwrap_or_else(|| s_enq(&shared.slots, idx));
            let wait_dur = due.saturating_duration_since(Instant::now());
            if wait_dur.is_zero() {
                drop(g);
                continue;
            }
            let g2 = g.cv_wait_timeout(&shared.svc_timeout_cv, wait_dur);
            drop(g2);
        } else {
            let g2 = g.cv_wait(&shared.svc_timeout_cv);
            drop(g2);
        }
    }
}

pub struct SvcPool {
    pub(crate) shared: Arc<SvcShared>,
    pub(crate) cfg_threads: usize,
    pub(crate) cfg_t_q_deadline: Duration,
    pub(crate) cfg_h_target: Duration,
    pub(crate) threads: AuditMutex<Vec<JoinHandle<()>>>,
}

impl SvcPool {
    pub fn new(config: SvcPoolConfig) -> Result<Arc<Self>, super::ExperimentBuildError> {
        if !(1..=32).contains(&config.service_threads) {
            return Err(super::ExperimentBuildError::InvalidWorkerCount {
                got: config.service_threads,
                max: 32,
            });
        }
        if !(1..=32).contains(&config.initial_target_cap) {
            return Err(super::ExperimentBuildError::InvalidLimiters);
        }
        let shared = new_shared(&config);
        let cfg_t_q_deadline = Duration::from_millis(config.t_q_deadline_ms);
        let cfg_h_target = Duration::from_micros(config.h_target_us);
        let mut handles = Vec::with_capacity(config.service_threads + 1);

        for i in 0..config.service_threads {
            let sh = Arc::clone(&shared);
            let td = cfg_t_q_deadline;
            let ht = cfg_h_target;
            let h = std::thread::Builder::new()
                .name(format!("exp-svc-{i}"))
                .spawn(move || service_worker_loop(sh, td, ht))
                .map_err(|_| super::ExperimentBuildError::ClassRegistryInit)?;
            handles.push(h);
        }
        {
            let sh = Arc::clone(&shared);
            let td = cfg_t_q_deadline;
            let h = std::thread::Builder::new()
                .name("exp-svc-timeout".to_string())
                .spawn(move || timeout_cleaner_loop(sh, td))
                .map_err(|_| super::ExperimentBuildError::ClassRegistryInit)?;
            handles.push(h);
        }

        Ok(Arc::new(Self {
            shared,
            cfg_threads: config.service_threads,
            cfg_t_q_deadline,
            cfg_h_target,
            threads: AuditMutex::new(handles, LockId::TestHooksMu),
        }))
    }

    /// 外部 harness 标准 D 闭包入口：闭包捕获自己的 `d_submit_idx` 调用它，返回 `true`(OnTime)/`false`(Expired)。
    pub fn submit_d_and_wait(&self, d_submit_idx: u64) -> bool {
        self.submit_d_and_wait_internal(d_submit_idx) == SimOutcome::OnTime
    }

    pub(crate) fn submit_d_and_wait_internal(&self, d_submit_idx: u64) -> SimOutcome {
        self.submit_and_wait_impl(Some(d_submit_idx))
    }

    pub(crate) fn submit_anon_and_wait_internal(&self) -> SimOutcome {
        self.submit_and_wait_impl(None)
    }

    fn submit_and_wait_impl(&self, d_submit_idx: Option<u64>) -> SimOutcome {
        let slots = &self.shared.slots;
        // ① 分配槽位并入 svc_q（锁内绝不触碰 cell.mu / exp_ledger_mu / ext_cap）。
        let alloc = {
            let mut g = self.shared.mu.lock();
            if g.svc_close_flag {
                None
            } else {
                debug_assert!(!g.free_list.is_empty(), "CAP_SVC_SLOTS must not exhaust under LeasePermit invariant");
                if let Some(slot_idx) = g.free_list.pop() {
                    let gen = s_gen(slots, slot_idx).wrapping_add(1);
                    let d_seq = g.next_d_seq;
                    g.next_d_seq = g.next_d_seq.saturating_add(1);
                    s_set_gen(slots, slot_idx, gen);
                    s_set_dseq(slots, slot_idx, d_seq);
                    s_set_enq(slots, slot_idx, Instant::now());
                    s_reset_timestamps(slots, slot_idx);
                    s_set_state(slots, slot_idx, SlotState::Queued);
                    if let Some(idx_u64) = d_submit_idx {
                        if let Some(entry) = g.d_seq_for_submit_idx.get_mut(idx_u64 as usize) {
                            *entry = d_seq;
                        }
                    }
                    let old_len = g.q.len();
                    g.q.push_back((slot_idx, gen));
                    if old_len == 0 {
                        // Mesa 锁内通知：仅空转非空时 notify_all（同时唤醒空闲服务线程与超时线程）。
                        self.shared.svc_timeout_cv.notify_all();
                    }
                    Some((slot_idx, gen, d_seq))
                } else {
                    None
                }
            }
        };

        let Some((slot_idx, slot_gen, d_seq)) = alloc else {
            return SimOutcome::Expired;
        };

        // 声明在闭包内层作用域的 SlotLeaseGuard：若 worker 闭包 panic unwind，先于外层 LeasePermit 析构。
        let mut guard = SlotLeaseGuard {
            shared: Arc::clone(&self.shared),
            slot_idx,
            slot_gen,
            armed: true,
        };

        // ② 在 cell.mu 上 cv_wait 直到 Some 并 take() 恢复 None（cell.mu 在 svc_mu 外单独持有）。
        let cell = s_cell(slots, slot_idx);
        let outcome = {
            let mut c = cell.mu.lock();
            assert!(c.is_none(), "cell must be None at start of Free->Queued round");
            while c.is_none() {
                c = c.cv_wait(&cell.cv);
            }
            c.take().expect("cell checked Some")
        }; // 释放 cell.mu guard

        // ③ 不持任何其它锁单独写实验私有账本一次。
        let reason = match outcome {
            SimOutcome::OnTime => super::exp_ledger::ExperimentTerminalReason::OnTime,
            SimOutcome::Expired => super::exp_ledger::ExperimentTerminalReason::DeadlineTimeout,
        };
        self.shared.ledger.record_once(d_seq, reason);

        // ④ 单独锁 svc_mu 核对代际与状态并归还槽位（本轮内不改 slot_gen）→ disarm guard → 返回。
        {
            let mut g = self.shared.mu.lock();
            assert_eq!(s_gen(slots, slot_idx), slot_gen, "slot_gen ABA mismatch at owner reclaim");
            let expected = match outcome {
                SimOutcome::OnTime => SlotState::Completed,
                SimOutcome::Expired => SlotState::Expired,
            };
            assert_eq!(s_state(slots, slot_idx), expected, "slot state matches SimOutcome");
            s_set_state(slots, slot_idx, SlotState::Free);
            g.free_list.push(slot_idx);
        }
        guard.disarm();
        outcome
    }

    pub fn set_external_capacity(&self, target_cap: u32) {
        self.shared.ext_cap.set_target_cap(target_cap);
    }

    pub fn align_measurement_window(&self, t_barrier: Instant, t_meas: Duration) {
        let mut g = self.shared.mu.lock();
        g.t_barrier = Some(t_barrier);
        g.t_meas = t_meas;
    }

    pub(crate) fn drain_window_service_stats(&self) -> (u64, Option<u64>) {
        let mut g = self.shared.mu.lock();
        let n = g.comp_completed_in_win;
        g.comp_completed_in_win = 0;
        let rt = g.rt_min_win_ns.take();
        (n, rt)
    }

    pub fn metrics_snapshot(&self) -> SvcPoolMetrics {
        let (svc_to_serving_total, svc_completed_total, svc_expired_total, good_d, svc_q_len, free_slots, busy_slots) = {
            let g = self.shared.mu.lock();
            let mut non_free = 0usize;
            for i in 0..CAP_SVC_SLOTS {
                if s_state(&self.shared.slots, i) != SlotState::Free {
                    non_free += 1;
                }
            }
            (
                g.svc_to_serving_total,
                g.svc_completed_total,
                g.svc_expired_total,
                g.good_d_on_time_in_window,
                g.q.len(),
                g.free_list.len(),
                non_free,
            )
        }; // 先放 svc_mu 再读 ext_cap / ledger（叶子锁互不嵌套）
        let ext = self.shared.ext_cap.snapshot();
        let (exp_on_time_total, exp_deadline_timeout_total) = self.shared.ledger.snapshot_counts();
        SvcPoolMetrics {
            svc_to_serving_total,
            svc_completed_total,
            svc_expired_total,
            good_d_on_time_in_window: good_d,
            svc_q_len,
            free_slots,
            busy_slots,
            ext_cap_target: ext.target_cap,
            ext_cap_in_use: ext.in_use,
            exp_on_time_total,
            exp_deadline_timeout_total,
        }
    }

    /// 三方逐 req_id 对账（§10.1-2 / §13.5 F14）：`handle_outcomes` 每项为 `(d_submit_idx, handle.outcome(), handle 业务 bool 结果)`。
    pub fn audit_d_ledgers(&self, handle_outcomes: &[(u64, Option<TaskOutcome>, Option<bool>)]) -> DLedgerAuditReport {
        let (next_d_seq, svc_completed_total, svc_expired_total, svc_q_len, free_list_len, busy_slots, d_seq_map, outcome_log) = {
            let g = self.shared.mu.lock();
            let mut non_free = 0usize;
            for i in 0..CAP_SVC_SLOTS {
                if s_state(&self.shared.slots, i) != SlotState::Free {
                    non_free += 1;
                }
            }
            (
                g.next_d_seq,
                g.svc_completed_total,
                g.svc_expired_total,
                g.q.len(),
                g.free_list.len(),
                non_free,
                g.d_seq_for_submit_idx.clone(), // 仅对账点快照，非热路径
                g.svc_outcome_log.clone(),
            )
        };
        let (exp_on_time_total, exp_deadline_timeout_total) = self.shared.ledger.snapshot_counts();
        let exp_reasons = self.shared.ledger.snapshot_reasons();

        let admitted_d_from_handles = handle_outcomes.len();
        let mut d_cancelled_before_start_total = 0u64;
        let mut d_other_abnormal_total = 0u64;
        let mut three_way_mismatch_count = 0u64;
        let mut none_seen = false;

        for &(idx, out, bval) in handle_outcomes {
            match out {
                Some(TaskOutcome::Completed) => {
                    let d_seq = d_seq_map.get(idx as usize).copied().unwrap_or(u64::MAX);
                    let mut ok = d_seq < next_d_seq;
                    if ok {
                        let log = outcome_log.get(d_seq as usize).copied().unwrap_or(0);
                        let r = exp_reasons.get(d_seq as usize).copied().flatten();
                        ok = (log == 1
                            && r == Some(super::exp_ledger::ExperimentTerminalReason::OnTime)
                            && bval == Some(true))
                            || (log == 2
                                && r == Some(super::exp_ledger::ExperimentTerminalReason::DeadlineTimeout)
                                && bval == Some(false));
                    }
                    if !ok {
                        three_way_mismatch_count += 1;
                    }
                }
                Some(TaskOutcome::CancelledBeforeStart) => {
                    d_cancelled_before_start_total += 1;
                    let d_seq = d_seq_map.get(idx as usize).copied().unwrap_or(u64::MAX);
                    if d_seq != u64::MAX {
                        three_way_mismatch_count += 1;
                    }
                }
                Some(TaskOutcome::CancelledCooperative | TaskOutcome::Panicked | TaskOutcome::WorkerExit) => {
                    d_other_abnormal_total += 1;
                }
                None => {
                    d_other_abnormal_total += 1;
                    none_seen = true;
                }
            }
        }

        let d_abnormal_public_terminal = d_cancelled_before_start_total + d_other_abnormal_total;
        let admitted_u64 = admitted_d_from_handles as u64;
        let conservation_ok = three_way_mismatch_count == 0
            && !none_seen
            && svc_q_len == 0
            && busy_slots == 0
            && free_list_len == CAP_SVC_SLOTS
            && exp_on_time_total == svc_completed_total
            && exp_deadline_timeout_total == svc_expired_total
            && admitted_u64
                == exp_on_time_total
                    + exp_deadline_timeout_total
                    + d_cancelled_before_start_total
                    + d_other_abnormal_total
            && next_d_seq + d_cancelled_before_start_total == admitted_u64
            && d_other_abnormal_total == 0;

        DLedgerAuditReport {
            next_d_seq,
            admitted_d_from_handles,
            exp_on_time_total,
            exp_deadline_timeout_total,
            d_cancelled_before_start_total,
            d_other_abnormal_total,
            d_abnormal_public_terminal,
            svc_completed_total,
            svc_expired_total,
            free_list_len,
            busy_slots,
            svc_q_len,
            three_way_mismatch_count,
            conservation_ok,
        }
    }

    /// 严格顺序：先锁 svc_mu 置 svc_close_flag=true + 锁内 svc_timeout_cv.notify_all() → 放 svc_mu →
    /// 再单独锁 svc_cap_mu 置 closed=true + 锁内 svc_cap_cv.notify_all() → 放锁 → join 全部服务线程与超时线程；幂等。
    pub fn close_and_join(&self) {
        // 短暂持 threads 锁取出全部 JoinHandle 后立即释放 guard；绝不持 TestHooksMu 做状态迁移/notify/join。
        let handles: Vec<JoinHandle<()>> = {
            let mut g = self.threads.lock();
            std::mem::take(&mut *g)
        };
        {
            let mut g = self.shared.mu.lock();
            g.svc_close_flag = true;
            self.shared.svc_timeout_cv.notify_all();
        }
        self.shared.ext_cap.close();
        for h in handles {
            let _ = h.join();
        }
        // join 后静止点统一回收异常 unwind 遗留的孤儿槽；所有叶子锁均单独短暂持有、互不嵌套，幂等。
        {
            let mut g = self.shared.mu.lock();
            g.q.clear();
            g.free_list.clear();
            for i in 0..CAP_SVC_SLOTS {
                s_set_state(&self.shared.slots, i, SlotState::Free);
                g.free_list.push(i);
            }
        }
        for i in 0..CAP_SVC_SLOTS {
            let cell = s_cell(&self.shared.slots, i);
            let mut c = cell.mu.lock();
            *c = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiered_basin::experiment::exp_ledger as test_exp_ledger_mod;
    use crate::tiered_basin::CancelToken;
    use crate::tiered_basin::core::{write_terminal_once, TaskSlot};
    use crate::tiered_basin::experiment::lease_gate::{mono_now_ms, test_park_hub, WindowGate};
    use crate::tiered_basin::experiment::lock_audit::{audit_violation_count, reset_audit_for_thread};
    use crate::tiered_basin::experiment::types::make_slot_for_experiment;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Barrier;
    use std::sync::mpsc::channel;
    use std::thread;

    fn test_cfg(cap: u32, tqd_ms: u64, h_us: u64) -> SvcPoolConfig {
        SvcPoolConfig {
            service_threads: 4,
            initial_target_cap: cap,
            t_q_deadline_ms: tqd_ms,
            h_target_us: h_us,
            max_d_requests: 32768,
        }
    }

    fn bare_shared(cap: u32, max_d: usize) -> Arc<SvcShared> {
        new_shared(&SvcPoolConfig {
            service_threads: 4,
            initial_target_cap: cap,
            t_q_deadline_ms: 50,
            h_target_us: 100,
            max_d_requests: max_d,
        })
    }

    fn enqueue_manual_at(shared: &Arc<SvcShared>, enq: Instant) -> (usize, u64, u64) {
        let slots = &shared.slots;
        let mut g = shared.mu.lock();
        let slot_idx = g.free_list.pop().expect("free slot available");
        let gen = s_gen(slots, slot_idx) + 1;
        let d_seq = g.next_d_seq;
        g.next_d_seq += 1;
        s_set_gen(slots, slot_idx, gen);
        s_set_dseq(slots, slot_idx, d_seq);
        s_set_enq(slots, slot_idx, enq);
        s_reset_timestamps(slots, slot_idx);
        s_set_state(slots, slot_idx, SlotState::Queued);
        let old_len = g.q.len();
        g.q.push_back((slot_idx, gen));
        if old_len == 0 {
            shared.svc_timeout_cv.notify_all();
        }
        (slot_idx, gen, d_seq)
    }

    fn cell_take(shared: &Arc<SvcShared>, idx: usize) -> Option<SimOutcome> {
        let cell = s_cell(&shared.slots, idx);
        let mut c = cell.mu.lock();
        c.take()
    }

    fn reclaim_slot_after_owner_read(shared: &Arc<SvcShared>, idx: usize, gen: u64) {
        {
            let mut g = shared.mu.lock();
            assert_eq!(s_gen(&shared.slots, idx), gen);
            s_set_state(&shared.slots, idx, SlotState::Free);
            g.free_list.push(idx);
        }
    }

    fn owner_write_terminal_once(slot: &Arc<TaskSlot>, b: bool) -> (bool, bool, Option<TaskOutcome>) {
        let first = write_terminal_once(slot, TaskOutcome::Completed, Some(Box::new(b)));
        let second = write_terminal_once(slot, TaskOutcome::Completed, Some(Box::new(b)));
        (first, second, slot.outcome())
    }

    /// 服务角色单步：在 svc_mu 内按给定 `now_commit` 清过期前缀并尝试 `Queued→Serving`，锁外通知 cleaned。
    fn svc_step_at(shared: &Arc<SvcShared>, deadline: Duration, t_cap_acq: Instant, now_commit: Instant) -> bool {
        let mut cleaned = [(0usize, 0u64, 0u64); CAP_SVC_SLOTS];
        let (committed, n) = {
            let mut g = shared.mu.lock();
            try_serving_commit_at_locked(&shared.slots, &mut g, deadline, t_cap_acq, now_commit, &mut cleaned)
        };
        for &(ci, _, _) in &cleaned[..n] {
            write_cell_once(&shared.slots, ci, SimOutcome::Expired);
        }
        committed.is_some()
    }

    /// 清理角色单步：在 svc_mu 内按 `now` 清理到期前缀，锁外写 Expired cell 并通知一次。
    fn cleaner_step_at(shared: &Arc<SvcShared>, deadline: Duration, now: Instant) -> usize {
        let mut cleaned = [(0usize, 0u64, 0u64); CAP_SVC_SLOTS];
        let n = {
            let mut g = shared.mu.lock();
            expire_due_prefix_locked(&shared.slots, &mut g, deadline, now, &mut cleaned)
        };
        for &(ci, _, _) in &cleaned[..n] {
            write_cell_once(&shared.slots, ci, SimOutcome::Expired);
        }
        n
    }

    fn complete_one_step(shared: &Arc<SvcShared>, idx: usize, gen: u64, t_start: Instant, t_end: Instant) -> bool {
        let ok = {
            let mut g = shared.mu.lock();
            complete_serving_locked(&shared.slots, &mut g, idx, gen, t_start, t_end)
        };
        if ok {
            write_cell_once(&shared.slots, idx, SimOutcome::OnTime);
        }
        ok
    }

    fn slot_state_of(shared: &Arc<SvcShared>, idx: usize) -> SlotState {
        let _g = shared.mu.lock();
        s_state(&shared.slots, idx)
    }

    fn slot_gen_of(shared: &Arc<SvcShared>, idx: usize) -> u64 {
        let _g = shared.mu.lock();
        s_gen(&shared.slots, idx)
    }

    #[test]
    fn t_t8_1_deadline_boundary_simultaneous_race_both_orders() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        let tqd = Duration::from_millis(20);
        let base = Instant::now();
        assert!(is_deadline_expired(base, tqd, base + tqd), "now == deadline is Expired");
        assert!(!is_deadline_expired(base, tqd, base + tqd - Duration::from_nanos(1)));
        assert!(can_transition_queued_to_serving(SlotState::Queued, base, tqd, base + tqd - Duration::from_nanos(1)));
        assert!(!can_transition_queued_to_serving(SlotState::Queued, base, tqd, base + tqd));
        for st in [SlotState::Free, SlotState::Serving, SlotState::Completed, SlotState::Expired] {
            assert!(!can_transition_queued_to_serving(st, base, tqd, base + Duration::from_nanos(1)));
        }

        // 正反序 barrier 同时起跑 + 两角色线程抢真实 svc_mu（用令牌传递钉死本次线性化先后），各 100 次。
        for service_first in [true, false] {
            for _iter in 0..100u32 {
                let shared = bare_shared(1, 8);
                let enq = Instant::now();
                let deadline_at = enq + tqd;
                let (idx, gen, _d_seq) = enqueue_manual_at(&shared, enq);

                let b_start = Arc::new(Barrier::new(3));
                let b_mid = Arc::new(Barrier::new(2));
                let (svc_res_tx, svc_res_rx) = channel();
                let (cln_res_tx, cln_res_rx) = channel();

                let sh_svc = Arc::clone(&shared);
                let b_s0 = Arc::clone(&b_start);
                let b_s1 = Arc::clone(&b_mid);
                let h_svc = thread::spawn(move || {
                    b_s0.wait();
                    if !service_first {
                        b_s1.wait(); // 等清理者先完成其步骤
                    }
                    let won = svc_step_at(&sh_svc, tqd, enq, deadline_at - Duration::from_nanos(1));
                    if service_first {
                        b_s1.wait(); // 通知清理者服务已完成
                    }
                    svc_res_tx.send(won).unwrap();
                });

                let sh_cln = Arc::clone(&shared);
                let b_c0 = Arc::clone(&b_start);
                let b_c1 = Arc::clone(&b_mid);
                let h_cln = thread::spawn(move || {
                    b_c0.wait();
                    if service_first {
                        b_c1.wait(); // 等服务者先完成其步骤
                    }
                    let n = cleaner_step_at(&sh_cln, tqd, deadline_at);
                    if !service_first {
                        b_c1.wait(); // 通知服务者清理已完成
                    }
                    cln_res_tx.send(n).unwrap();
                });

                b_start.wait();
                let svc_won = svc_res_rx.recv_timeout(Duration::from_secs(10)).expect("svc role watchdog");
                let cln_n = cln_res_rx.recv_timeout(Duration::from_secs(10)).expect("cln role watchdog");
                h_svc.join().unwrap();
                h_cln.join().unwrap();

                if service_first {
                    assert!(svc_won, "service-first at deadline-1ns must win Serving");
                    assert_eq!(cln_n, 0, "cleaner afterwards skips item already removed from svc_q");
                    assert_eq!(slot_state_of(&shared, idx), SlotState::Serving);
                    assert!(complete_one_step(&shared, idx, gen, enq, enq + Duration::from_millis(5)));
                    assert_eq!(cell_take(&shared, idx), Some(SimOutcome::OnTime));
                } else {
                    assert!(!svc_won, "late service must be rejected after cleaner won Queued->Expired");
                    assert_eq!(cln_n, 1, "cleaner-first expires exactly one item");
                    assert_eq!(slot_state_of(&shared, idx), SlotState::Expired);
                    assert_eq!(cell_take(&shared, idx), Some(SimOutcome::Expired));
                }
                reclaim_slot_after_owner_read(&shared, idx, gen);
            }
        }
        assert_eq!(audit_violation_count(), 0, "F10 violations: {:?}", super::super::lock_audit::global_violation_pairs_for_test());
    }

    #[test]
    fn t_t8_2_serving_won_cleaner_skips() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        let shared = bare_shared(1, 64);
        let tqd = Duration::from_millis(40);
        let enq = Instant::now();
        let (idx, gen, d_seq) = enqueue_manual_at(&shared, enq);

        // 服务先赢 Queued→Serving（已出 svc_q 且 state=Serving）。
        let won = svc_step_at(&shared, tqd, enq + Duration::from_millis(1), enq + Duration::from_millis(5));
        assert!(won);
        // 清理者在 deadline 之后运行：只扫 svc_q 中的 Queued 项，必然跳过 Serving 槽。
        let cleaned_after = cleaner_step_at(&shared, tqd, enq + Duration::from_secs(1));
        assert_eq!(cleaned_after, 0, "cleaner skips item already in Serving");
        assert_eq!(slot_state_of(&shared, idx), SlotState::Serving);

        let t_start = Instant::now();
        let t_end = t_start + Duration::from_millis(3);
        assert!(complete_one_step(&shared, idx, gen, t_start, t_end));
        assert_eq!(cell_take(&shared, idx), Some(SimOutcome::OnTime), "exactly one OnTime cell outcome");
        assert_eq!(cell_take(&shared, idx), None, "owner take() restored cell to None");

        shared.ledger.record_once(d_seq, test_exp_ledger_mod::ExperimentTerminalReason::OnTime);
        reclaim_slot_after_owner_read(&shared, idx, gen);

        let task_slot = make_slot_for_experiment(128, CancelToken::new());
        let (first, second, out) = owner_write_terminal_once(&task_slot, true);
        assert!(first && !second && out == Some(TaskOutcome::Completed));
        assert_eq!(shared.ledger.snapshot_counts(), (1, 0));
        let m_g = shared.mu.lock();
        assert_eq!(m_g.svc_to_serving_total, 1);
        assert_eq!(m_g.svc_completed_total, 1);
        assert_eq!(m_g.svc_expired_total, 0);
        assert_eq!(m_g.q.len(), 0);
        assert_eq!(m_g.free_list.len(), CAP_SVC_SLOTS);
        assert_eq!(m_g.svc_outcome_log[d_seq as usize], 1);
        drop(m_g);
        assert_eq!(audit_violation_count(), 0);
    }

    #[test]
    fn t_t8_3_expired_won_stale_service_ref_rejected() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        let shared = bare_shared(1, 64);
        let tqd = Duration::from_millis(20);
        let enq = Instant::now();
        let (idx, gen, d_seq) = enqueue_manual_at(&shared, enq);

        // 超时清理先赢 Queued→Expired。
        assert_eq!(cleaner_step_at(&shared, tqd, enq + tqd), 1);
        assert_eq!(slot_state_of(&shared, idx), SlotState::Expired);

        // 迟到服务持旧 (slot_idx, gen) 引用尝试进 Serving → 被拒，状态仍为 Expired，不二次计数。
        let stale_commit = svc_step_at(&shared, tqd, enq + Duration::from_millis(21), enq + Duration::from_millis(21));
        assert!(!stale_commit);
        assert_eq!(slot_state_of(&shared, idx), SlotState::Expired);

        // 过期 cell 只写一次 OnTime 绝不会覆盖。
        write_cell_once(&shared.slots, idx, SimOutcome::OnTime); // cell 已有 Expired，忽略
        assert_eq!(cell_take(&shared, idx), Some(SimOutcome::Expired));
        shared.ledger.record_once(d_seq, test_exp_ledger_mod::ExperimentTerminalReason::DeadlineTimeout);
        reclaim_slot_after_owner_read(&shared, idx, gen);

        // ABA：槽位下一轮复用代际递增，旧 gen 的完成/服务引用不能改新槽状态。
        let (idx2, gen2, _) = enqueue_manual_at(&shared, Instant::now());
        assert_eq!(idx2, idx);
        assert!(gen2 > gen, "slot_gen increases across reuse rounds");
        let bad_complete = {
            let mut g = shared.mu.lock();
            complete_serving_locked(&shared.slots, &mut g, idx2, gen, Instant::now(), Instant::now())
        };
        assert!(!bad_complete, "stale gen cannot complete new round slot");
        assert_eq!(slot_state_of(&shared, idx2), SlotState::Queued);

        let task_slot = make_slot_for_experiment(128, CancelToken::new());
        // 模拟迟到服务对第 1 轮 Expired 请求：业务结果 false（Expired），公共 TaskOutcome 仍 Completed。
        let (first, second, out) = owner_write_terminal_once(&task_slot, false);
        assert!(first && !second && out == Some(TaskOutcome::Completed));
        assert_eq!(shared.ledger.snapshot_counts(), (0, 1));
    }

    #[test]
    fn t_t8_4_duplicate_expire_and_complete_single_cell_write() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        let shared = bare_shared(1, 64);
        let tqd = Duration::from_millis(10);
        let enq = Instant::now();
        let (idx, gen, d_seq) = enqueue_manual_at(&shared, enq);

        // 外部 permit 与窗口 permit 在闭包期间持有，重复清理/重复完成恰好各归还一次。
        let ext_p = shared.ext_cap.acquire().expect("external permit");
        assert_eq!(shared.ext_cap.snapshot().in_use, 1);
        let gate = WindowGate::new(1, test_park_hub());
        let lease_p = gate.try_acquire(mono_now_ms()).expect("lease permit");
        assert_eq!(gate.stats().active_inflight, 1);

        assert_eq!(cleaner_step_at(&shared, tqd, enq + tqd), 1);
        assert_eq!(cleaner_step_at(&shared, tqd, enq + tqd + Duration::from_secs(1)), 0, "duplicate expire is no-op");
        write_cell_once(&shared.slots, idx, SimOutcome::Expired); // 重复 cell 写幂等忽略
        assert_eq!(cell_take(&shared, idx), Some(SimOutcome::Expired));
        assert_eq!(cell_take(&shared, idx), None);

        // 完成路径也不能把已 Expired 的槽转 Completed。
        assert!(!complete_one_step(&shared, idx, gen, enq, enq + Duration::from_millis(20)));
        assert_eq!(slot_state_of(&shared, idx), SlotState::Expired);

        shared.ledger.record_once(d_seq, test_exp_ledger_mod::ExperimentTerminalReason::DeadlineTimeout);
        reclaim_slot_after_owner_read(&shared, idx, gen);
        // permit 归还：ExtCapPermit 与 LeasePermit 各一次，释放后计数回到 0（无双减无下溢）。
        drop(ext_p);
        assert_eq!(shared.ext_cap.snapshot().in_use, 0);
        drop(lease_p);
        assert_eq!(gate.stats().active_inflight, 0);
        assert_eq!(gate.stats().comp_total_on_time, 0, "Expired must NOT count into comp_total");

        {
            let g = shared.mu.lock();
            assert_eq!(g.svc_expired_total, 1);
            assert_eq!(g.svc_completed_total, 0);
            assert_eq!(g.svc_outcome_log[d_seq as usize], 2);
        }

        // Completed 分支幂等：重复 complete 返回 false，svc_completed_total 不双增、outcome_log 不二次写 panic。
        let (i2, g2, d2) = enqueue_manual_at(&shared, Instant::now());
        assert!(svc_step_at(&shared, Duration::from_secs(10), Instant::now(), Instant::now()));
        assert!(complete_one_step(&shared, i2, g2, Instant::now(), Instant::now()));
        assert!(!complete_one_step(&shared, i2, g2, Instant::now(), Instant::now()));
        assert_eq!(cell_take(&shared, i2), Some(SimOutcome::OnTime));
        shared.ledger.record_once(d2, test_exp_ledger_mod::ExperimentTerminalReason::OnTime);
        reclaim_slot_after_owner_read(&shared, i2, g2);
        assert_eq!(shared.mu.lock().svc_completed_total, 1);
    }

    #[test]
    fn t_f12_t1_permit_before_svc_mu_timeout_wins_no_service_exec() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        // 真实 20ms deadline / >=60ms 外部 permit 占用：持有 permit 者在进 svc_mu 前被阻塞/暂停，
        // 超时清理线程赢，服务体执行 == 0，permit 最终 in_use 归零。
        let pool = SvcPool::new(test_cfg(1, 20, 1_000)).expect("pool config valid");
        let held_permit = pool.shared.ext_cap.acquire().expect("manual sole external permit");
        assert_eq!(pool.shared.ext_cap.snapshot().in_use, 1);

        let (tx, rx) = channel();
        let pool_w = Arc::clone(&pool);
        let w = thread::spawn(move || {
            let r = pool_w.submit_d_and_wait(0);
            tx.send(r).unwrap();
        });

        // 真实等待 60ms（远超 20ms deadline），期间槽位应仍为 Queued（外部容量等待计入排队驻留超时）。
        thread::sleep(Duration::from_millis(60));
        let snap_during = pool.metrics_snapshot();
        assert_eq!(snap_during.svc_to_serving_total, 0, "never transitioned to Serving while permit unavailable");
        assert_eq!(snap_during.svc_completed_total, 0);

        // 释放外部 permit 后，服务线程醒来拿 permit 进 svc_mu：即便先扫到该项也已 Expired，不得开始服务体。
        drop(held_permit);
        let got = rx.recv_timeout(Duration::from_secs(10)).expect("owner receives timeout outcome");
        w.join().unwrap();
        assert!(!got, "owner receives Expired (false)");
        // 给剩余已唤醒但未取活的空转服务线程一点有界时间归还 permit（它们发现队空立即放 permit）。
        let t0 = Instant::now();
        while pool.metrics_snapshot().ext_cap_in_use != 0 && t0.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(5));
        }

        let m = pool.metrics_snapshot();
        assert_eq!(m.svc_to_serving_total, 0, "service body executions == 0");
        assert_eq!(m.svc_completed_total, 0);
        assert_eq!(m.svc_expired_total, 1);
        assert_eq!(m.exp_on_time_total, 0);
        assert_eq!(m.exp_deadline_timeout_total, 1);
        assert_eq!(m.busy_slots, 0);
        assert_eq!(m.free_slots, CAP_SVC_SLOTS);
        assert_eq!(m.svc_q_len, 0);

        pool.close_and_join();
        // join 全部线程后的静止点校验 in_use 归零（运行期空队列服务线程短暂交接 permit 会造成瞬时非零快照）。
        assert_eq!(pool.metrics_snapshot().ext_cap_in_use, 0, "in_use returns to zero at quiescent point");
        assert!(audit_violation_count() == 0, "F10 violations: {:?}", super::super::lock_audit::global_violation_pairs_for_test());
    }

    #[test]
    fn t_f12_t2_serving_commit_then_cleaner_skips_on_time_once() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        let pool = SvcPool::new(test_cfg(2, 500, 5_000)).expect("pool");
        let tb = Instant::now();
        pool.align_measurement_window(tb, Duration::from_secs(5));

        let task_slots: Vec<Arc<TaskSlot>> = (0..8).map(|_| make_slot_for_experiment(128, CancelToken::new())).collect();
        let (tx, rx) = channel();
        let mut handles = Vec::new();
        for i in 0..8u64 {
            let p = Arc::clone(&pool);
            let ts = Arc::clone(&task_slots[i as usize]);
            let tx = tx.clone();
            handles.push(thread::spawn(move || {
                // 测试 owner 闭包模拟：闭包体调 submit_d_and_wait，返回 bool 后由 owner 调一次 write_terminal_once。
                let b = p.submit_d_and_wait(i);
                let first = write_terminal_once(&ts, TaskOutcome::Completed, Some(Box::new(b)));
                tx.send((i, b, first)).unwrap();
            }));
        }
        drop(tx);
        let mut pairs = Vec::new();
        for _ in 0..8 {
            pairs.push(rx.recv_timeout(Duration::from_secs(10)).expect("owner worker watchdog"));
        }
        for h in handles { h.join().unwrap(); }
        pool.close_and_join();

        for &(i, b, first) in &pairs {
            assert!(b, "task {i} committed before generous 500ms deadline -> OnTime");
            assert!(first, "first write_terminal_once returns true");
        }
        for ts in &task_slots {
            let (f2, out) = (write_terminal_once(ts, TaskOutcome::Completed, Some(Box::new(true))), ts.outcome());
            assert!(!f2, "second write_terminal_once returns false");
            assert_eq!(out, Some(TaskOutcome::Completed));
            assert_eq!(ts.outcome(), Some(TaskOutcome::Completed));
        }

        let m = pool.metrics_snapshot();
        assert_eq!(m.svc_to_serving_total, 8);
        assert_eq!(m.svc_completed_total, 8);
        assert_eq!(m.svc_expired_total, 0);
        assert_eq!(m.exp_on_time_total, 8);
        assert_eq!(m.exp_deadline_timeout_total, 0);
        assert_eq!(m.good_d_on_time_in_window, 8, "good_d counted by t_svc_end in [t_barrier, t_barrier+t_meas)");
        assert_eq!(m.busy_slots, 0);
        assert_eq!(m.free_slots, CAP_SVC_SLOTS);
        assert_eq!(m.ext_cap_in_use, 0);

        // 窗口服务统计快照与重置（rt_min_win_ns 为纯 dt_svc 最小值 >= sleep(5ms) 标称量级）。
        let (n_win, rt_min) = pool.drain_window_service_stats();
        assert_eq!(n_win, 8);
        assert!(rt_min.is_some_and(|ns| ns >= 4_000_000), "RTprop min from pure dt_svc >= ~5ms sleep, got {rt_min:?}");
        assert_eq!(pool.drain_window_service_stats(), (0, None), "drain resets window stats");
    }

    #[test]
    fn t_f12_t3_permit_wait_counts_in_queue_deadline_and_dt_svc_separate() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();

        // A) permit 等待 60ms < T_q_deadline=200ms：等待时间完整计入排队驻留，不提前转 Serving、也不从驻留中扣除；
        //    而 dt_svc 纯服务时间只含 sleep(2ms) 量级，绝不混入 permit 等待。
        let pool = SvcPool::new(test_cfg(1, 200, 2_000)).expect("pool A");
        let held = pool.shared.ext_cap.acquire().unwrap();
        let (tx, rx) = channel();
        let pool_w = Arc::clone(&pool);
        let h = thread::spawn(move || {
            let r = pool_w.submit_d_and_wait(0);
            tx.send(r).unwrap();
        });
        thread::sleep(Duration::from_millis(25));
        // 外部 permit 被占：请求仍在 Queued，t_cap_acq 尚未记录（没有提前转 Serving 豁免超时）。
        {
            let g = pool.shared.mu.lock();
            assert_eq!(g.q.len(), 1);
            let qi = g.q[0].0;
            assert_eq!(s_state(&pool.shared.slots, qi), SlotState::Queued);
        }
        thread::sleep(Duration::from_millis(35)); // 累计 permit 等待 >= 60ms
        drop(held);
        let r_a = rx.recv_timeout(Duration::from_secs(10)).expect("permit wait OnTime result");
        h.join().unwrap();
        assert!(r_a);
        assert_eq!(pool.metrics_snapshot().svc_completed_total, 1);
        assert_eq!(pool.metrics_snapshot().svc_expired_total, 0);

        let (dt_cap_plus_commit_ns, dt_svc_ns) = {
            let _g = pool.shared.mu.lock();
            let mut found = None;
            for i in 0..CAP_SVC_SLOTS {
                if s_dseq(&pool.shared.slots, i) == 0 {
                    found = Some((i, s_enq(&pool.shared.slots, i)));
                    break;
                }
            }
            let (si, enq) = found.expect("slot for d_seq=0");
            let (cap_acq_opt, commit_opt, end_opt) = s_cap_commit_end(&pool.shared.slots, si);
            let cap_acq = cap_acq_opt.unwrap();
            let commit = commit_opt.unwrap();
            let end = end_opt.unwrap();
            // 时间戳关系：enqueued_at <= t_cap_acq <= t_svc_commit <= t_svc_end。
            assert!(enq <= cap_acq && cap_acq <= commit && commit <= end);
            let dt_cap_wait_ms = cap_acq.saturating_duration_since(enq).as_millis();
            assert!(dt_cap_wait_ms >= 55, "dt_cap_wait includes permit wait (~60ms), got {dt_cap_wait_ms}ms");
            (cap_acq.saturating_duration_since(enq).as_nanos(), commit.saturating_duration_since(cap_acq).as_nanos())
        };
        assert!(dt_cap_plus_commit_ns > 50_000_000);
        let _ = dt_svc_ns;
        let (n_completed_win, rt_min_ns) = pool.drain_window_service_stats();
        assert_eq!(n_completed_win, 1);
        let rt_ms = rt_min_ns.unwrap() as f64 / 1e6;
        assert!(rt_ms >= 1.5 && rt_ms < 50.0, "dt_svc pure service (~2ms) excludes 60ms permit wait: {rt_ms}ms");
        pool.close_and_join();

        // B) permit 等待 60ms > T_q_deadline=20ms：拿到 permit 进 svc_mu 后因 now_commit >= deadline 判 Expired，绝不豁免超时。
        let pool_b = SvcPool::new(test_cfg(1, 20, 2_000)).expect("pool B");
        let held_b = pool_b.shared.ext_cap.acquire().unwrap();
        let (btx, brx) = channel();
        let pool_bw = Arc::clone(&pool_b);
        let hb = thread::spawn(move || {
            let r = pool_bw.submit_d_and_wait(0);
            btx.send(r).unwrap();
            r
        });
        thread::sleep(Duration::from_millis(60));
        drop(held_b);
        let r_b = brx.recv_timeout(Duration::from_secs(10)).expect("expired owner wakes");
        assert!(!r_b);
        hb.join().unwrap();
        let mb = pool_b.metrics_snapshot();
        assert_eq!(mb.svc_to_serving_total, 0, "expired during permit wait never starts Serving");
        assert_eq!(mb.svc_expired_total, 1);
        assert_eq!(mb.exp_deadline_timeout_total, 1);
        pool_b.close_and_join();
        assert_eq!(pool_b.metrics_snapshot().ext_cap_in_use, 0, "in_use zero after close_and_join");
    }

    #[test]
    fn t_svc_slot_gen_aba_and_legal_chain_assertions() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        let shared = bare_shared(1, 64);
        let tqd = Duration::from_millis(100);

        // 合法链 1：Free → Queued → Serving → Completed → Free，slot_gen 只在 Free→Queued 自增。
        let (idx, gen1, d1) = enqueue_manual_at(&shared, Instant::now());
        assert_eq!(slot_state_of(&shared, idx), SlotState::Queued);
        assert!(svc_step_at(&shared, tqd, Instant::now(), Instant::now()));
        assert_eq!(slot_state_of(&shared, idx), SlotState::Serving);
        assert_eq!(slot_gen_of(&shared, idx), gen1);
        assert!(complete_one_step(&shared, idx, gen1, Instant::now(), Instant::now()));
        assert_eq!(slot_state_of(&shared, idx), SlotState::Completed);
        assert_eq!(slot_gen_of(&shared, idx), gen1);
        assert_eq!(cell_take(&shared, idx), Some(SimOutcome::OnTime));
        reclaim_slot_after_owner_read(&shared, idx, gen1);
        assert_eq!(slot_state_of(&shared, idx), SlotState::Free);

        // 合法链 2：Free → Queued → Expired → Free（同槽复用 gen 递增）。
        let (idx2, gen2, d2) = enqueue_manual_at(&shared, Instant::now() - Duration::from_secs(1));
        assert_eq!(idx2, idx);
        assert!(gen2 > gen1);
        assert!(slot_gen_of(&shared, idx2) == gen2);
        assert_eq!(cleaner_step_at(&shared, tqd, Instant::now()), 1);
        assert_eq!(slot_state_of(&shared, idx2), SlotState::Expired);
        assert_eq!(cell_take(&shared, idx2), Some(SimOutcome::Expired));
        reclaim_slot_after_owner_read(&shared, idx2, gen2);
        assert_eq!(slot_state_of(&shared, idx2), SlotState::Free);
        let _ = (d1, d2);

        // 非法迁移拒绝：Queued 直接 complete 返回 false；非 Queued 不可 Serving；gen 不符 guard 不动槽。
        let (iq, gq, _) = enqueue_manual_at(&shared, Instant::now());
        assert!(!complete_one_step(&shared, iq, gq, Instant::now(), Instant::now()), "Queued cannot jump to Completed");
        assert!(!shared.mu.lock().free_list.is_empty(), "other free slots exist");
        assert_eq!(slot_state_of(&shared, iq), SlotState::Queued);

        // SlotLeaseGuard unwind 分支①：Queued 状态 panic → Drop 从 svc_q 摘除、置 Free、gen+1、归还 free_list。
        let free_before_q = {
            let g = shared.mu.lock();
            g.free_list.len()
        };
        let guard_shared = Arc::clone(&shared);
        let r1 = catch_unwind(AssertUnwindSafe(|| {
            let _guard = SlotLeaseGuard { shared: guard_shared, slot_idx: iq, slot_gen: gq, armed: true };
            panic!("simulated worker unwind while Queued");
        }));
        assert!(r1.is_err());
        assert_eq!(slot_state_of(&shared, iq), SlotState::Free);
        assert!(slot_gen_of(&shared, iq) > gq, "branch ① bumps slot_gen to invalidate stale refs");
        {
            let g = shared.mu.lock();
            assert!(!g.q.iter().any(|&(i, _)| i == iq), "unwind guard removed Queued item from svc_q");
            assert_eq!(g.free_list.len(), free_before_q + 1);
        }

        // SlotLeaseGuard unwind 分支②：已被胜者转 Expired（不在 svc_q）时 guard unwind → 绝不归还 free_list，留胜者写 cell。
        let (ie, ge, _) = enqueue_manual_at(&shared, Instant::now() - Duration::from_secs(1));
        assert_eq!(cleaner_step_at(&shared, tqd, Instant::now()), 1); // 胜者状态迁移完成、尚未写 cell（cleaner_step 已写 cell；再直接手工构造未写场景）
        // 为保证“胜者尚未写 cell”窗口精确，重置 cell 已取走后模拟胜者刚完成状态迁移：
        assert_eq!(cell_take(&shared, ie), Some(SimOutcome::Expired));
        let free_before_unwind2 = shared.mu.lock().free_list.len();
        let r2 = catch_unwind(AssertUnwindSafe(|| {
            let _guard = SlotLeaseGuard { shared: Arc::clone(&shared), slot_idx: ie, slot_gen: ge, armed: true };
            panic!("simulated unwind after Expired transition");
        }));
        assert!(r2.is_err());
        assert_eq!(slot_state_of(&shared, ie), SlotState::Expired, "slot stays Expired for winner");
        assert_eq!(shared.mu.lock().free_list.len(), free_before_unwind2, "orphan slot NOT pushed back to free_list");
        // 胜者随后正常写完 cell 一次；收尾静止点回收孤儿槽。
        write_cell_once(&shared.slots, ie, SimOutcome::Expired);
        assert_eq!(cell_take(&shared, ie), Some(SimOutcome::Expired));
        reclaim_slot_after_owner_read(&shared, ie, ge);

        // SlotLeaseGuard 正常 disarm 幂等：disarm 后 drop 零副作用；过期 gen guard drop 不碰新槽。
        let (id, gd, _) = enqueue_manual_at(&shared, Instant::now());
        let mut guard = SlotLeaseGuard { shared: Arc::clone(&shared), slot_idx: id, slot_gen: gd, armed: true };
        guard.disarm();
        drop(guard);
        assert_eq!(slot_state_of(&shared, id), SlotState::Queued, "disarmed guard must not reclaim slot");
        // 清理回收测试槽 iq / id
        assert_eq!(cell_take(&shared, id), None);
        reclaim_slot_after_owner_read(&shared, id, gd);
        assert_eq!(audit_violation_count(), 0, "leaf locks never nested in slot state machine or guard Drop: {:?}", super::super::lock_audit::global_violation_pairs_for_test());
        assert_eq!(std::mem::size_of::<SlotsCell>(), std::mem::size_of::<[SvcSlot; CAP_SVC_SLOTS]>());
        assert_eq!(std::mem::align_of::<SlotsCell>(), std::mem::align_of::<[SvcSlot; CAP_SVC_SLOTS]>());
        let _ = AtomicUsize::new(0);
    }

    #[test]
    fn t_svc_pool_e2e_window_extcap_service_lifecycle_and_audit() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        // 端到端真实多 worker：WindowGate 许可 → SvcPool D 闭包（内部 ExtCapPool permit + SlotLeaseGuard）→
        // 纯服务延迟 → OnTime/Expired → 槽归还 → 写账本 → mark_on_time/drop LeasePermit。
        let gate = WindowGate::new(8, test_park_hub());
        let pool = SvcPool::new(SvcPoolConfig {
            service_threads: 8,
            initial_target_cap: 4,
            t_q_deadline_ms: 35,
            h_target_us: 3_000, // 3ms 非 CPU sleep 模拟下游阻塞延迟
            max_d_requests: 32768,
        }).expect("e2e pool");

        let total_submits = 12 * 60; // 720 个 D 请求，d_submit_idx = wid*60+round 互异
        let handle_slots: Vec<Arc<TaskSlot>> = (0..total_submits).map(|_| make_slot_for_experiment(128, CancelToken::new())).collect();
        let (tx, rx) = channel();
        let done_workers = Arc::new(AtomicUsize::new(0));

        let mut worker_handles = Vec::new();
        for wid in 0..12u64 {
            let g = Arc::clone(&gate);
            let p = Arc::clone(&pool);
            let tx = tx.clone();
            let dw = Arc::clone(&done_workers);
            let ts_clone: Vec<Arc<TaskSlot>> = handle_slots.to_vec();
            worker_handles.push(thread::spawn(move || {
                let mut local_sent = 0u64;
                let deadline_budget = Instant::now() + Duration::from_secs(15);
                for round in 0..60u64 {
                    let mut lease = loop {
                        if let Some(lp) = g.try_acquire(mono_now_ms()) {
                            break lp;
                        }
                        assert!(Instant::now() < deadline_budget, "lease acquire livelock guard");
                        thread::yield_now();
                    };
                    // 在 worker 内自行分配唯一 d_submit_idx（避免跨线程锁），用 wid*60+round < 720。
                    let idx = wid * 60 + round;
                    let b = p.submit_d_and_wait(idx);
                    if b {
                        lease.mark_on_time();
                    }
                    // 测试 owner 结算：归还槽（submit 内已完成）并返回闭包后写公共终态、drop LeasePermit。
                    let ts = &ts_clone[idx as usize];
                    let first = write_terminal_once(ts, TaskOutcome::Completed, Some(Box::new(b)));
                    assert!(first);
                    drop(lease); // 闭包返回后释放窗口许可
                    local_sent += 1;
                }
                let _ = local_sent;
                dw.fetch_add(1, Ordering::Relaxed);
                tx.send(()).unwrap();
            }));
        }
        drop(tx);
        for _ in 0..12 {
            rx.recv_timeout(Duration::from_secs(20)).expect("e2e worker completion watchdog");
        }
        for h in worker_handles { h.join().unwrap(); }
        assert_eq!(done_workers.load(Ordering::Relaxed), 12);

        // 终态后所有资源回到零泄漏。
        let gs = gate.stats();
        assert_eq!(gs.active_inflight, 0, "WindowGate active_inflight back to 0");
        assert!(gate.d_lease_avail.load(), "WindowGate available mirror true");
        assert_eq!(gs.comp_total_on_time, pool.metrics_snapshot().svc_completed_total, "comp_total only counts OnTime");

        // 构造 handle_outcomes（含外部取消样本验证通用四式与非零守恒）。
        let mut handle_outcomes: Vec<(u64, Option<TaskOutcome>, Option<bool>)> = Vec::with_capacity(total_submits);
        for i in 0..total_submits {
            let b = {
                let guard = handle_slots[i].mu.lock().unwrap_or_else(|e| e.into_inner());
                guard.result.as_ref().and_then(|r| r.downcast_ref::<bool>()).copied().unwrap_or(false)
            };
            handle_outcomes.push((i as u64, handle_slots[i].outcome(), Some(b)));
        }
        pool.close_and_join();
        // 二次 close_and_join 幂等不挂起。
        pool.close_and_join();

        let report = pool.audit_d_ledgers(&handle_outcomes);
        assert_eq!(report.three_way_mismatch_count, 0, "per-d_seq three-way ledger mismatch");
        assert!(report.conservation_ok, "three-way ledger conservation failed: {report:?}");
        assert_eq!(report.free_list_len, CAP_SVC_SLOTS);
        assert_eq!(report.busy_slots, 0);
        assert_eq!(report.svc_q_len, 0);
        assert_eq!(report.exp_on_time_total + report.exp_deadline_timeout_total, total_submits as u64);

        let m = pool.metrics_snapshot();
        assert_eq!(m.ext_cap_in_use, 0, "ExtCapPool in_use back to 0 (full capacity available)");
        assert_eq!(m.ext_cap_target, 4);
        assert_eq!(m.busy_slots, 0);
        assert_eq!(m.svc_q_len, 0);
        for i in 0..CAP_SVC_SLOTS {
            assert_eq!(*s_cell(&pool.shared.slots, i).mu.lock(), None, "all completion cells empty after owner take");
        }
        assert_eq!(audit_violation_count(), 0, "F10 violations: {:?}", super::super::lock_audit::global_violation_pairs_for_test());

        // 外部容量下调恢复验证：target_cap 上限恢复。
        let pool2 = SvcPool::new(test_cfg(4, 500, 100)).unwrap();
        pool2.set_external_capacity(2);
        pool2.set_external_capacity(4);
        pool2.close_and_join();
        let m2 = pool2.metrics_snapshot();
        assert_eq!((m2.ext_cap_target, m2.ext_cap_in_use), (4, 0));

        // 参数校验失败路径：service_threads 越界、initial_target_cap 越界返回 Err 不 spawn 线程。
        assert!(SvcPool::new(SvcPoolConfig { service_threads: 0, ..test_cfg(4, 100, 100) }).is_err());
        assert!(SvcPool::new(SvcPoolConfig { service_threads: 33, ..test_cfg(4, 100, 100) }).is_err());
        assert!(SvcPool::new(SvcPoolConfig { initial_target_cap: 0, ..test_cfg(4, 100, 100) }).is_err());
    }
}
