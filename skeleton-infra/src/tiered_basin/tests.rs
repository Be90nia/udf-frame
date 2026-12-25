//! `tiered_basin` 单元测试共享夹具（`it_a`/`it_b`/`it_c`/`tests_extra` 共用）。

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::thread;

use super::core::{self, ParkGate, SharedCore, WorkerLocal};
use super::*;

pub(crate) const RECV_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) fn recv3<T>(rx: &Receiver<T>) -> T {
    rx.recv_timeout(RECV_TIMEOUT)
        .expect("bounded handshake timeout (3s)")
}

pub(crate) fn base_builder(k: u32, w: u8, workers: usize) -> ExecutorBuilder {
    Executor::builder(k, w)
        .sticky_mode(StickyMode::StickyFIFO)
        .fairness_dispatch_cap(None)
        .close_pool_policy(ClosePoolPolicy::RetainIdle)
        .worker_count(workers)
}

pub(crate) fn set_hook<F>(ex: &Executor, f: F)
where
    F: FnOnce(&mut core::TestHooks),
{
    let mut hooks = core::lock(&ex.core.test_hooks);
    f(&mut hooks);
}

pub(crate) fn park_gate_ex(builder: ExecutorBuilder) -> (Executor, Arc<ParkGate>) {
    let gate = Arc::new(ParkGate::new_closed());
    let ex = builder
        .test_worker_start_gate(Arc::clone(&gate))
        .build()
        .expect("valid parked config");
    (ex, gate)
}

pub(crate) fn assert_masks_zero_and_queues_empty(core: &Arc<SharedCore>) {
    // 终态可见 ≠ 调度账本已结算：任务先写终态再回到 sched_mu 扣 running_total。
    // 用 cv_sched 有界等待 quiescent（超时即红），既不睡固定时长又对账本真泄漏保持判别力。
    let mut g = core::lock(&core.sched_mu);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !core::quiescent_locked(&g) {
        let now = std::time::Instant::now();
        assert!(
            now < deadline,
            "scheduler did not reach quiescence in 5s: pending={}, running={}",
            g.pending_total,
            g.running_total
        );
        let (next, _) = core
            .cv_sched
            .wait_timeout(g, deadline - now)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        g = next;
    }
    let s = g;
    assert_eq!(s.tier_mask, 0, "tier_mask must be 0 after drain");
    assert!(
        s.tag_mask[..s.w].iter().all(|&m| m == 0),
        "tag_mask must all be 0 after drain"
    );
    for t in 0..s.w {
        for c in 0..s.k {
            assert_eq!(s.tag_len[t][c], 0);
            assert_eq!(s.tag_len[t][c] as usize, s.queues[t][c].len());
        }
    }
    assert_eq!(s.pending_total, 0);
    assert_eq!(s.running_total, 0);
}

pub(crate) fn unit_claim_and_dispose(
    core: &Arc<SharedCore>,
    local: &mut WorkerLocal,
) -> Option<u64> {
    let claimed = {
        let mut s = core::lock(&core.sched_mu);
        core::claim_locked(core, &mut s, 0, local)
    };
    claimed.map(|mut env| {
        let id = env.task_id;
        if let Some(run) = env.run.take() {
            drop(run);
        }
        core::write_terminal_once(&env.slot, TaskOutcome::CancelledBeforeStart, None);
        let done_rec = {
            let mut s = core::lock(&core.sched_mu);
            let taken = s.inflight[0].0.take();
            if let Some(rec) = taken.as_ref() {
                core::note_floor_release_locked(&mut s, rec.floor_group);
            }
            s.running_total = s.running_total.saturating_sub(1);
            taken
        };
        drop(done_rec);
        drop(env);
        id
    })
}

pub(crate) struct ManualClock {
    now: std::sync::Mutex<Instant>,
}

impl ManualClock {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            now: std::sync::Mutex::new(Instant::now()),
        })
    }

    pub(crate) fn advance(&self, d: Duration) {
        let mut g = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        *g += d;
    }

    pub(crate) fn current(&self) -> Instant {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl BasinClock for ManualClock {
    fn now(&self) -> Instant {
        self.current()
    }
}

pub(crate) fn opts(weight_tier: u8, class_id: ClassId, cancellable: bool) -> SubmitOptions {
    SubmitOptions {
        weight_tier,
        class_id,
        cancellable,
    }
}

pub(crate) fn poll_outcome<F>(outcome_fn: F, timeout: Duration) -> Option<TaskOutcome>
where
    F: Fn() -> Option<TaskOutcome>,
{
    let start = Instant::now();
    while start.elapsed() < timeout {
        if let Some(o) = outcome_fn() {
            return Some(o);
        }
        thread::sleep(Duration::from_millis(1));
    }
    outcome_fn()
}

pub(crate) struct DropCounter {
    pub(crate) count: Arc<AtomicUsize>,
}

impl Drop for DropCounter {
    fn drop(&mut self) {
        self.count.fetch_add(1, Ordering::Relaxed);
    }
}

pub(crate) fn charge_of<F>(_job: &F) -> usize {
    core::live_charge::<F>()
}
