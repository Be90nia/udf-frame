use std::sync::Arc;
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

pub(crate) struct WindowGate {
    pub(crate) mu: AuditMutex<WindowGateState>,
    pub(crate) d_lease_avail: AlignedAtomicBool,
    pub(crate) park_hub: Arc<ParkHub>,
}

impl WindowGate {
    pub(crate) fn new(n_static: u64, park_hub: Arc<ParkHub>) -> Arc<Self> { todo!() }
    pub(crate) fn lease_ok_snapshot(&self) -> bool { todo!() } // 短锁 mu 读 active_inflight < cap_n_k 放锁返回（GCST 步骤 2①）
    pub(crate) fn try_acquire(self: &Arc<Self>, cached_mono_ms: u64) -> Option<LeasePermit> { todo!() }
    pub(crate) fn set_cap_internal(&self, new_cap: u64, now_mono_ms: u64) -> u64 { todo!() } // 返回 free_now；内部放 lease_mu 后再调 park_hub.notify_window_increase(free_now)（仅当 free_now > 0）
    pub(crate) fn controller_heartbeat(&self, now_mono_ms: u64) { todo!() }
    pub(crate) fn snapshot_inflight_cap(&self) -> (u64, u64, Instant) { todo!() } // 锁内成对读两值，栈上取 Instant 后放锁
    pub(crate) fn current_cap(&self) -> u64 { todo!() }
    pub(crate) fn stats(&self) -> GateStats { todo!() }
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
    fn drop(&mut self) { let _ = (self.armed, self.on_time); } // W0 non-panicking safe Drop; W1-D fills WindowGate release.
    // 顺序：锁 lease_mu { active_inflight -= 1（checked/断言防下溢）；若 on_time { comp_total += 1 }；
    // d_lease_avail.store(active_inflight < cap_n_k, Release) } → 释放 lease_mu guard → park_hub.notify_lease_released()。
}
