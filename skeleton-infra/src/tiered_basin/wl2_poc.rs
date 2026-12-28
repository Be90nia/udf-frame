//! WLocal-2 消融观测状态（仅 `wl2-poc` feature 编译，永不进默认构建）。
//!
//! 热路径只写 `Wl2WorkerLocal` 栈局部字段；发布槽预分配为每 worker 独占 64B 缓存行。

use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const WL2_MODE_PUBLISH: u8 = 2;
pub(crate) const WL2_NORMAL_EXIT: u64 = 1;
pub(crate) const WL2_ABNORMAL_EXIT: u64 = 1 << 1;

#[repr(C, align(64))]
pub(crate) struct WorkerPubSlot {
    pub pops_total: AtomicU64,
    pub state_flags: AtomicU64,
}

pub(crate) struct Wl2Core {
    pub(crate) mode: u8,
    pub(crate) batch_b: u64,
    pub(crate) slots: Vec<WorkerPubSlot>,
}

impl Wl2Core {
    pub(crate) fn new(mode: u8, batch_b: u64, workers: usize) -> Self {
        let slots = (0..workers)
            .map(|_| WorkerPubSlot {
                pops_total: AtomicU64::new(0),
                state_flags: AtomicU64::new(0),
            })
            .collect();
        Self {
            mode: mode.min(WL2_MODE_PUBLISH),
            batch_b: batch_b.max(1),
            slots,
        }
    }

    pub(crate) fn worker_local(&self, w: usize) -> Wl2WorkerLocal<'_> {
        let pub_slot = if self.mode == WL2_MODE_PUBLISH {
            Some(&self.slots[w])
        } else {
            None
        };
        Wl2WorkerLocal {
            obs_local_pops: 0,
            until_pub: self.batch_b,
            batch_b: self.batch_b,
            pub_slot,
        }
    }

    pub(crate) fn mark_abnormal_exit(&self, w: usize) {
        if self.mode == WL2_MODE_PUBLISH {
            self.slots[w]
                .state_flags
                .fetch_or(WL2_ABNORMAL_EXIT, Ordering::Relaxed);
        }
    }
}

pub(crate) struct Wl2WorkerLocal<'a> {
    obs_local_pops: u64,
    until_pub: u64,
    batch_b: u64,
    pub_slot: Option<&'a WorkerPubSlot>,
}

impl Wl2WorkerLocal<'_> {
    #[inline]
    pub(crate) fn on_pop(&mut self) {
        self.obs_local_pops += 1;
        // C 模式 pub_slot 恒为 None：只做栈局部自增，零共享写、零原子、零时钟。
        if let Some(slot) = self.pub_slot {
            self.until_pub -= 1;
            if self.until_pub == 0 {
                self.until_pub = self.batch_b;
                slot.pops_total
                    .store(self.obs_local_pops, Ordering::Relaxed);
            }
        }
    }

    pub(crate) fn flush_normal_exit(&self) {
        if let Some(slot) = self.pub_slot {
            slot.pops_total
                .store(self.obs_local_pops, Ordering::Relaxed);
            slot.state_flags.store(WL2_NORMAL_EXIT, Ordering::Relaxed);
        }
    }
}
