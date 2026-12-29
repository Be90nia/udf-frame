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
    pub(crate) fn new(initial_target_cap: u32) -> Arc<Self> {
        Arc::new(Self {
            mu: AuditMutex::new(
                ExtCapState { target_cap: initial_target_cap, in_use: 0, closed: false },
                LockId::SvcCapMu,
            ),
            cv: Condvar::new(),
        })
    }

    pub(crate) fn acquire(self: &Arc<Self>) -> Option<ExtCapPermit> {
        let mut g = self.mu.lock();
        loop {
            if g.closed {
                return None;
            }
            if g.in_use < g.target_cap {
                g.in_use += 1;
                drop(g);
                return Some(ExtCapPermit { pool: Arc::clone(self), armed: true });
            }
            g = g.cv_wait(&self.cv);
        }
    }

    pub(crate) fn set_target_cap(&self, cap: u32) {
        let mut g = self.mu.lock();
        let old = g.target_cap;
        g.target_cap = cap;
        if cap > old {
            self.cv.notify_all();
        }
    }

    pub(crate) fn close(&self) {
        let mut g = self.mu.lock();
        g.closed = true;
        self.cv.notify_all();
    }

    pub(crate) fn snapshot(&self) -> ExtCapState {
        *self.mu.lock()
    }

    fn release_one(&self) {
        let mut g = self.mu.lock();
        // Drop 路径绝不 panic：armed 保证一 permit 只减一次；防御性检查避免异常下溢。
        if g.in_use > 0 {
            g.in_use -= 1;
            if g.in_use < g.target_cap {
                self.cv.notify_one();
            }
        }
    }
}

pub(crate) struct ExtCapPermit {
    pub(crate) pool: Arc<ExtCapPool>,
    pub(crate) armed: bool,
}

impl ExtCapPermit {
    pub(crate) fn release_now(mut self) {
        if self.armed {
            self.armed = false;
            self.pool.release_one();
        }
    }
}

impl Drop for ExtCapPermit {
    fn drop(&mut self) {
        if self.armed {
            self.armed = false;
            self.pool.release_one();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiered_basin::experiment::lock_audit::{audit_violation_count, reset_audit_for_thread};
    use std::sync::mpsc::channel;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn t_ext_cap_permit_acquire_cap_close_and_drop_notify() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        reset_audit_for_thread();
        let pool = ExtCapPool::new(2);
        let p1 = pool.acquire().expect("first permit");
        let p2 = pool.acquire().expect("second permit");
        assert_eq!(pool.snapshot(), ExtCapState { target_cap: 2, in_use: 2, closed: false });

        // 容量满时 acquire 阻塞，drop 释放后 notify_one 唤醒。
        let (tx, rx) = channel();
        let pool_w = Arc::clone(&pool);
        let h = thread::spawn(move || {
            let p = pool_w.acquire();
            let _ = tx.send(p.is_some());
            drop(p);
        });
        thread::sleep(Duration::from_millis(20));
        assert!(rx.try_recv().is_err(), "acquire must block while target_cap full");
        drop(p1);
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).expect("woken by permit drop"), true);
        h.join().expect("join waiter");

        // release_now 幂等（释放一次后 Drop 不再重复减计数），手动再调 disarm/armed=false 无副作用。
        let p3 = pool.acquire().expect("permit after release");
        assert_eq!(pool.snapshot().in_use, 2);
        p3.release_now();
        assert_eq!(pool.snapshot().in_use, 1, "release_now returns permit immediately");
        drop(p2);
        assert_eq!(pool.snapshot().in_use, 0);

        // armed=false 句柄 Drop 不二次归还（幂等释放只生效一次）。
        let manual = ExtCapPermit { pool: Arc::clone(&pool), armed: false };
        drop(manual);
        assert_eq!(pool.snapshot().in_use, 0);

        // set_target_cap 上调 notify_all 唤醒所有等待者，in_use <= target_cap 稳态成立；下调不强杀存量。
        let pool2 = ExtCapPool::new(1);
        let hold = pool2.acquire().unwrap();
        assert_eq!(pool2.snapshot().in_use, 1);
        let mut waiters = Vec::new();
        for _ in 0..4 {
            let (wtx, wrx) = channel();
            let p = Arc::clone(&pool2);
            waiters.push((wrx, thread::spawn(move || {
                let permit = p.acquire().unwrap();
                assert_eq!(permit.pool.snapshot().target_cap, 4);
                wtx.send(()).unwrap();
                thread::sleep(Duration::from_millis(10));
            })));
        }
        pool2.set_target_cap(1); // 非上调不广播唤醒（也不会发许可）
        thread::sleep(Duration::from_millis(15));
        assert_eq!(pool2.snapshot().in_use, 1);
        pool2.set_target_cap(4); // 上调到 4，加上手中 1 张共 5 容量，4 个等待者全部可拿到
        for (rx, _) in &waiters {
            rx.recv_timeout(Duration::from_secs(10)).expect("woken by target_cap increase");
        }
        // 下调到 2 不强杀已持有 permit，新 acquire 阻塞直到回落 < 2
        pool2.set_target_cap(2);
        drop(hold);
        for (_, h) in waiters {
            h.join().unwrap();
        }
        // 全部临时 permit drop 完后 in_use 归零
        assert_eq!(pool2.snapshot().in_use, 0);

        // closed 唤醒阻塞等待者并返回 None；close 后新 acquire 也立即返回 None；close 幂等。
        let pool3 = ExtCapPool::new(1);
        let _busy = pool3.acquire().unwrap();
        let (ctx, crx) = channel();
        let pool3_w = Arc::clone(&pool3);
        let hc = thread::spawn(move || {
            let got = pool3_w.acquire();
            ctx.send(got.is_none()).unwrap();
        });
        thread::sleep(Duration::from_millis(20));
        pool3.close();
        pool3.close(); // idempotent
        assert!(crx.recv_timeout(Duration::from_secs(10)).expect("close wakes blocked acquire"));
        hc.join().unwrap();
        assert!(pool3.acquire().is_none(), "closed pool rejects new acquire");
        assert!(pool3.snapshot().closed);
        assert_eq!(audit_violation_count(), 0, "svc_cap_mu must be a pure leaf lock with zero violations");
    }

    #[test]
    fn t_ext_cap_concurrent_max_never_exceeds_target_and_drop_unwind_safe() {
        let pool = ExtCapPool::new(3);
        let peak = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let (tx, rx) = channel();
        let mut hs = Vec::new();
        for _ in 0..8 {
            let p = Arc::clone(&pool);
            let pk = Arc::clone(&peak);
            let tx = tx.clone();
            hs.push(thread::spawn(move || {
                for _ in 0..50 {
                    let permit = p.acquire().unwrap();
                    let cur = p.snapshot().in_use;
                    assert!(cur <= p.snapshot().target_cap);
                    pk.fetch_max(cur, std::sync::atomic::Ordering::Relaxed);
                    drop(permit);
                }
                tx.send(()).unwrap();
            }));
        }
        drop(tx);
        for _ in 0..8 {
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        for h in hs {
            h.join().unwrap();
        }
        assert!(peak.load(std::sync::atomic::Ordering::Relaxed) <= 3);
        assert_eq!(pool.snapshot().in_use, 0);

        // panic unwind 时 ExtCapPermit Drop 归还容量且不双减。
        let pool_u = ExtCapPool::new(1);
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _p = pool_u.acquire().unwrap();
            assert_eq!(pool_u.snapshot().in_use, 1);
            panic!("boom");
        }));
        assert!(r.is_err());
        assert_eq!(pool_u.snapshot().in_use, 0, "unwind Drop must return external permit");
    }
}
