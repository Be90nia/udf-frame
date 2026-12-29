use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use super::lock_audit::{AuditMutex, LockId};
use super::park_hub::ParkHub;
use super::types::AlignedAtomicBool;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GateStats {
    pub active_inflight: u64,
    pub cap_n_k: u64,
    pub n_static: u64,
    pub comp_total_on_time: u64,
    pub issued_total: u64,
    pub fallback_active: u64,
    pub lease_epoch: u64,
}

pub(crate) struct WindowGateState {
    pub active_inflight: u64,
    pub cap_n_k: u64,
    pub n_static: u64,
    pub comp_total: u64,
    pub issued_total: u64,
    pub lease_epoch: u64,
    pub last_ctrl_mono_ms: u64,
    pub try_calls: u64,
    pub fallback_active: u64,
}

pub(crate) const TTL_CTRL_MS: u64 = 150;

static MONO_ORIGIN: LazyLock<Instant> = LazyLock::new(Instant::now);

/// 进程级共享单调时钟（毫秒）：控制线程心跳与 worker `cached_mono_ms` 共用同一 epoch。
pub(crate) fn mono_now_ms() -> u64 {
    MONO_ORIGIN.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}

/// 进程级共享单调时钟（纳秒）：与 `mono_now_ms` 同源。
pub(crate) fn mono_now_ns() -> u64 {
    MONO_ORIGIN.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
}

/// 将 `Instant` 换算到与 `mono_now_ns()` 同一 epoch 的纳秒坐标。
pub(crate) fn mono_instant_ns(t: Instant) -> u64 {
    t.saturating_duration_since(*MONO_ORIGIN).as_nanos().min(u128::from(u64::MAX)) as u64
}

pub(crate) struct WindowGate {
    pub(crate) mu: AuditMutex<WindowGateState>,
    pub(crate) d_lease_avail: AlignedAtomicBool,
    pub(crate) park_hub: Arc<ParkHub>,
}

impl WindowGate {
    pub(crate) fn new(n_static: u64, park_hub: Arc<ParkHub>) -> Arc<Self> {
        Arc::new(Self {
            mu: AuditMutex::new(
                WindowGateState {
                    active_inflight: 0,
                    cap_n_k: n_static,
                    n_static,
                    comp_total: 0,
                    issued_total: 0,
                    lease_epoch: 0,
                    last_ctrl_mono_ms: mono_now_ms(),
                    try_calls: 0,
                    fallback_active: 0,
                },
                LockId::LeaseMu,
            ),
            d_lease_avail: AlignedAtomicBool::new(n_static > 0),
            park_hub,
        })
    }

    pub(crate) fn lease_ok_snapshot(&self) -> bool {
        let g = self.mu.lock();
        g.active_inflight < g.cap_n_k
    }

    pub(crate) fn try_acquire(self: &Arc<Self>, cached_mono_ms: u64) -> Option<LeasePermit> {
        let mut g = self.mu.lock();
        g.try_calls = g.try_calls.saturating_add(1);
        if g.try_calls % 64 == 0
            && cached_mono_ms.saturating_sub(g.last_ctrl_mono_ms) > TTL_CTRL_MS
            && g.cap_n_k != g.n_static
        {
            g.cap_n_k = g.n_static;
            g.fallback_active = g.fallback_active.saturating_add(1);
        }
        let issued = if g.active_inflight < g.cap_n_k {
            g.active_inflight += 1;
            g.issued_total += 1;
            true
        } else {
            false
        };
        self.d_lease_avail.0.store(g.active_inflight < g.cap_n_k, Ordering::Release);
        drop(g);
        if issued {
            Some(LeasePermit { gate: Arc::clone(self), armed: true, on_time: false })
        } else {
            None
        }
    }

    pub(crate) fn set_cap_internal(&self, new_cap: u64, now_mono_ms: u64) -> u64 {
        let free_now = {
            let mut g = self.mu.lock();
            g.cap_n_k = new_cap;
            g.last_ctrl_mono_ms = now_mono_ms;
            g.lease_epoch = g.lease_epoch.saturating_add(1);
            self.d_lease_avail.0.store(g.active_inflight < g.cap_n_k, Ordering::Release);
            g.cap_n_k.saturating_sub(g.active_inflight)
        };
        // 锁外通知 ParkHub：lease_mu 已释放，绝不嵌套 ParkMu。
        if free_now > 0 {
            self.park_hub.notify_window_increase(free_now);
        }
        free_now
    }

    pub(crate) fn controller_heartbeat(&self, now_mono_ms: u64) {
        let mut g = self.mu.lock();
        g.last_ctrl_mono_ms = now_mono_ms;
    }

    pub(crate) fn snapshot_inflight_cap(&self) -> (u64, u64, Instant) {
        let g = self.mu.lock();
        let active = g.active_inflight;
        let cap = g.cap_n_k;
        let t_lease = Instant::now();
        drop(g);
        (active, cap, t_lease)
    }

    pub(crate) fn current_cap(&self) -> u64 {
        self.mu.lock().cap_n_k
    }

    pub(crate) fn stats(&self) -> GateStats {
        let g = self.mu.lock();
        GateStats {
            active_inflight: g.active_inflight,
            cap_n_k: g.cap_n_k,
            n_static: g.n_static,
            comp_total_on_time: g.comp_total,
            issued_total: g.issued_total,
            fallback_active: g.fallback_active,
            lease_epoch: g.lease_epoch,
        }
    }
}

pub(crate) struct LeasePermit {
    pub(crate) gate: Arc<WindowGate>,
    pub(crate) armed: bool,
    pub(crate) on_time: bool,
}

impl LeasePermit {
    pub(crate) fn mark_on_time(&mut self) { self.on_time = true; }
}

impl Drop for LeasePermit {
    fn drop(&mut self) {
        if self.armed {
            self.armed = false;
            {
                let mut g = self.gate.mu.lock();
                if g.active_inflight > 0 {
                    g.active_inflight -= 1;
                }
                if self.on_time {
                    g.comp_total = g.comp_total.saturating_add(1);
                }
                self.gate.d_lease_avail.0.store(g.active_inflight < g.cap_n_k, Ordering::Release);
            }
            // 先释放 lease_mu 再通知 ParkHub（锁外通知，避免 LeaseMu -> ParkMu 禁止同持）。
            self.gate.park_hub.notify_lease_released();
        }
    }
}

#[cfg(test)]
pub(crate) fn test_park_hub() -> Arc<ParkHub> {
    use crate::tiered_basin::experiment::park_hub::{ParkLayout, PredDiagMode, PredGroupRef, StripePredInline, G_PRED_MAX};
        let layout = ParkLayout {
            n_workers: 8,
            g_cnt: 4,
            k: 2,
            p_park: 1,
            p_resp: 1,
            is_single_group: true,
            d_s: vec![vec![0]],
            s_d: vec![0],
            w_d: vec![0],
            help_targets: vec![vec![]],
            helper_source_set: vec![vec![]],
            helper_candidate_groups: vec![vec![]],
            c_cand: vec![0],
            c_cand_max: 1,
            l_pred_max: 1,
            d_s_max: 1,
            b_reads_max: 1,
            pred_inline: vec![StripePredInline {
                entries: [PredGroupRef::default(); G_PRED_MAX],
                count: 0,
                own_len: 0,
            }],
            pred_flat: Box::new([]),
            d_group_set: vec![],
            bucket_group_set: vec![],
        };
    ParkHub::new(layout, None, PredDiagMode::Clean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiered_basin::experiment::lock_audit::{
        audit_violation_count, reset_audit_for_thread, is_forbidden_pair,
    };
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::mpsc::channel;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn t_lease_cap_never_exceeded_and_raii_return() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        let ph = test_park_hub();
        let gate = WindowGate::new(4, Arc::clone(&ph));
        assert!(gate.lease_ok_snapshot());
        assert!(gate.d_lease_avail.load());

        // 顺序获取恰好 cap 个许可后满窗。
        let mut permits = Vec::new();
        for i in 0..4 {
            let p = gate.try_acquire(mono_now_ms()).expect("permit within cap");
            permits.push(p);
            assert_eq!(gate.stats().active_inflight, i + 1);
        }
        assert!(!gate.lease_ok_snapshot());
        assert!(!gate.d_lease_avail.load(), "d_lease_avail mirror must match full window");
        let issued_before = gate.stats().issued_total;
        assert!(gate.try_acquire(mono_now_ms()).is_none(), "over-cap try_acquire returns None");
        assert_eq!(gate.stats().active_inflight, 4);
        assert_eq!(gate.stats().issued_total, issued_before);

        // 下调 cap 低于当前存量：不强杀旧许可、停发新许可、free_now=0，自然回落到 < 新 cap 才恢复签发。
        let free_now = gate.set_cap_internal(2, mono_now_ms());
        assert_eq!(free_now, 0);
        assert_eq!(gate.current_cap(), 2);
        assert!(!gate.d_lease_avail.load());
        drop(permits.pop());
        drop(permits.pop()); // active = 2 == cap(2) 仍不可签发
        assert_eq!(gate.stats().active_inflight, 2);
        assert!(gate.try_acquire(mono_now_ms()).is_none(), "active == lowered cap still blocked");
        drop(permits.pop()); // active = 1 < 2
        assert!(gate.d_lease_avail.load());
        let mut p_new = gate.try_acquire(mono_now_ms()).expect("acquire after draining below cap");
        assert_eq!(gate.stats().active_inflight, 2);
        assert!(!gate.d_lease_avail.load());
        p_new.mark_on_time();
        drop(p_new); // on_time=true 计入 comp_total
        assert_eq!(gate.stats().comp_total_on_time, 1);

        // 上调 cap 释放更多余量（锁外 notify_window_increase）并核对 lease_epoch 递增。
        let epoch_before = gate.stats().lease_epoch;
        let free_up = gate.set_cap_internal(6, mono_now_ms());
        assert_eq!(free_up, 5, "cap 6 minus current active 1 = 5 free now");
        assert_eq!(gate.stats().lease_epoch, epoch_before + 1);
        assert!(gate.lease_ok_snapshot());

        // 并发压测：真实 RAII permit 持有 + on_time 标记，全程 active_inflight <= 当前有效 cap（无下调时）。
        let gate_c = WindowGate::new(5, test_park_hub());
        let stop = Arc::new(AtomicBool::new(false));
        let mon_gate = Arc::clone(&gate_c);
        let mon_stop = Arc::clone(&stop);
        let (mtx, mrx) = channel();
        let mon = thread::spawn(move || {
            while !mon_stop.load(Ordering::Relaxed) {
                let s = mon_gate.stats();
                if s.active_inflight > s.cap_n_k || s.active_inflight > 5 {
                    let _ = mtx.send(s.active_inflight);
                }
            }
            let _ = mtx.send(u64::MAX); // sentinel done
        });
        let (tx, rx) = channel();
        let on_time_cnt = Arc::new(AtomicU64::new(0));
        let mut hs = Vec::new();
        for _ in 0..8 {
            let g = Arc::clone(&gate_c);
            let tx = tx.clone();
            let ot = Arc::clone(&on_time_cnt);
            hs.push(thread::spawn(move || {
                for _ in 0..500u64 {
                    if let Some(mut p) = g.try_acquire(mono_now_ms()) {
                        p.mark_on_time();
                        ot.fetch_add(1, Ordering::Relaxed);
                    }
                    thread::yield_now();
                }
                tx.send(()).unwrap();
            }));
        }
        drop(tx);
        for _ in 0..8 {
            rx.recv_timeout(Duration::from_secs(10)).expect("worker watchdog");
        }
        for h in hs {
            h.join().unwrap();
        }
        stop.store(true, Ordering::Relaxed);
        assert_eq!(mrx.recv_timeout(Duration::from_secs(10)).unwrap(), u64::MAX, "no cap overshoot observed");
        mon.join().unwrap();
        assert_eq!(gate_c.stats().active_inflight, 0, "all permits RAII returned");
        assert!(gate_c.d_lease_avail.load());
        assert_eq!(gate_c.stats().comp_total_on_time, on_time_cnt.load(Ordering::Relaxed));

        // LeasePermit Drop 锁外通知 W_D 条纹：park_mu 的 wakeups 计数增加。
        let wake0 = ph.stripe_stats(0).wakeups_total;
        let p = gate.try_acquire(mono_now_ms()).unwrap();
        drop(p);
        assert_eq!(ph.stripe_stats(0).wakeups_total, wake0 + 1, "lease release notifies W_D stripe once");
        assert!(!is_forbidden_pair(LockId::LeaseMu, LockId::CommitMu), "sanity lock table");
        assert!(is_forbidden_pair(LockId::LeaseMu, LockId::ParkMu(0)));
        assert_eq!(audit_violation_count(), 0);
    }

    #[test]
    fn t_lease_ttl_150ms_amortized_64_and_fallback() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let gate = WindowGate::new(4, test_park_hub());
        let base = mono_now_ms();
        gate.set_cap_internal(16, base);

        // 前 63 次即使 cached_mono_ms 超 TTL 也不触发（摊销每 64 次才查一次）。
        for i in 0..63u64 {
            let p = gate.try_acquire(base + 10_000);
            assert!(p.is_some(), "call {i}: within cap");
            drop(p);
        }
        assert_eq!(gate.current_cap(), 16, "no TTL check before 64th try_acquire");
        assert_eq!(gate.stats().fallback_active, 0);

        // 第 64 次检查：cached_mono_ms - last_ctrl = 10000 > 150 → 切回 n_static=4 并累加 fallback_active。
        let p64 = gate.try_acquire(base + 10_000).expect("acquire on 64th call under fallback cap");
        assert_eq!(gate.current_cap(), 4);
        assert_eq!(gate.stats().fallback_active, 1);
        assert!(gate.d_lease_avail.load(), "d_lease_avail synced on TTL switch");
        drop(p64);

        // 恰 150ms 边界不触发（严格 > 150ms）。
        let gate2 = WindowGate::new(4, test_park_hub());
        gate2.set_cap_internal(12, 1_000);
        for _ in 0..64 {
            let _ = gate2.try_acquire(1_150);
        }
        // 上面第 64 次在 1_150 时恰 150ms 不切回，但 active_inflight 未持有因此 cap 仍 12。
        assert_eq!(gate2.current_cap(), 12, "exact 150ms TTL boundary must not fall back");
        assert_eq!(gate2.stats().fallback_active, 0);
        // 第 128 次传 1_151（距 last_ctrl=1_000 为 151ms > 150ms）触发回退。
        for _ in 0..63 {
            let _ = gate2.try_acquire(1_151);
        }
        assert_eq!(gate2.current_cap(), 12, "intermediate non-64th calls still amortized");
        let _p = gate2.try_acquire(1_151);
        assert_eq!(gate2.current_cap(), 4, "151ms > 150ms triggers fallback on 128th call");
        assert_eq!(gate2.stats().fallback_active, 1);

        // 控制器恢复心跳后不再回退；重新 set_cap_internal 更新 last_ctrl_mono_ms。
        gate2.controller_heartbeat(5_000);
        assert_eq!(gate2.mu.lock().last_ctrl_mono_ms, 5_000);
        for _ in 0..64 {
            let _ = gate2.try_acquire(5_100);
        }
        assert_eq!(gate2.stats().fallback_active, 1, "heartbeat prevents TTL fallback");
        let epoch = gate2.stats().lease_epoch;
        gate2.set_cap_internal(10, 5_200);
        assert_eq!(gate2.current_cap(), 10);
        assert_eq!(gate2.stats().lease_epoch, epoch + 1);

        // 锁审计：LeaseMu 只单独持有（或与允许的 CommitMu/SchedMu 组合，本模块从不持有其它锁调用 ParkHub）。
        let gate_a = WindowGate::new(2, test_park_hub());
        let counter = Arc::new(AtomicU64::new(0));
        let mut hs = Vec::new();
        for _ in 0..4 {
            let g = Arc::clone(&gate_a);
            let c = Arc::clone(&counter);
            hs.push(thread::spawn(move || {
                for _ in 0..500 {
                    if let Some(mut p) = g.try_acquire(mono_now_ms()) {
                        c.fetch_add(1, Ordering::Relaxed);
                        p.mark_on_time();
                    }
                    thread::yield_now();
                }
            }));
        }
        for h in hs {
            h.join().unwrap();
        }
        let st = gate_a.stats();
        assert_eq!(st.active_inflight, 0);
        assert_eq!(st.comp_total_on_time, counter.load(Ordering::Relaxed));
        assert_eq!(st.issued_total, st.comp_total_on_time);
    }
}
