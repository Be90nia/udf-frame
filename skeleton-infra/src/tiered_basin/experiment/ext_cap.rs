use std::sync::{Arc, Condvar};

use super::lock_audit::{AuditMutex, LockId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExtCapState {
    pub target_cap: u32,
    pub in_use: u32,
    pub closed: bool,
}

pub(crate) struct ExtCapPool {
    pub(crate) mu: AuditMutex<ExtCapState>,
    pub(crate) cv: Condvar, // svc_cap_cv
}

impl ExtCapPool {
    pub(crate) fn new(initial_target_cap: u32) -> Arc<Self> { todo!() }
    pub(crate) fn acquire(self: &Arc<Self>) -> Option<ExtCapPermit> { todo!() } // 锁内 closed→None；in_use<target_cap→in_use+=1 放锁返回 permit；否则 guard.cv_wait(&self.cv) 循环
    pub(crate) fn set_target_cap(&self, cap: u32) { todo!() } // 锁内改 target_cap，若 cap 比旧值大则锁内 cv.notify_all()；放锁返回
    pub(crate) fn close(&self) { todo!() }                     // 锁内 closed=true + 锁内 cv.notify_all()；放锁返回
    pub(crate) fn snapshot(&self) -> ExtCapState { todo!() }
}

pub(crate) struct ExtCapPermit {
    pub(crate) pool: Arc<ExtCapPool>,
    pub(crate) armed: bool,
}

impl ExtCapPermit {
    pub(crate) fn release_now(mut self) { todo!() } // 先归还后让 Drop 不再重复归还（内部 self.armed=false + 释放一次计数）
}

impl Drop for ExtCapPermit {
    fn drop(&mut self) { let _ = self.armed; } // W0 non-panicking safe Drop; W1-D fills ExtCap release when helpers are implemented. // if self.armed { 单独锁 svc_cap_mu: in_use-=1; 若 in_use < target_cap { cv.notify_one() }（锁内 notify）；释放锁 }
}
