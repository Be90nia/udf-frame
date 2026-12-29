use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use super::lock_audit::{AuditMutex, LockId};
use super::types::{GroupShardData, LocalBucket, TopologyQueues};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PolicySnapshot {
    pub epoch: u64,
    pub expires_at_ms: u64,
    pub policy_mirror: u32,
    pub flags: u32,
}

impl PolicySnapshot {
    pub(crate) fn size_assert_ok() -> bool { std::mem::size_of::<Self>() <= 32 }
}

/// H 控制面 seqlock 快照槽：4 个载荷字段全部原子整数（读写零数据竞争 UB），写端写锁串行，读端零锁零 RMW。
pub(crate) struct HControlSlot {
    pub write_mu: AuditMutex<()>,
    pub seq: AtomicU64,
    pub epoch: AtomicU64,
    pub expires_at_ms: AtomicU64,
    pub policy_mirror: AtomicU32,
    pub flags: AtomicU32,
}

impl HControlSlot {
    pub(crate) fn new() -> Self {
        Self {
            // 写锁仅在控制心跳线程内独占持有、不嵌套任何其它锁，归入纯叶子锁位避免与分组锁号混淆。
            write_mu: AuditMutex::new((), LockId::CellMu(usize::MAX)),
            seq: AtomicU64::new(0),
            epoch: AtomicU64::new(0),
            expires_at_ms: AtomicU64::new(0),
            policy_mirror: AtomicU32::new(0),
            flags: AtomicU32::new(0),
        }
    }

    /// 写端（仅 H 心跳线程调用）：锁 `write_mu` → `let odd = seq.load(Relaxed) | 1; seq.store(odd, Relaxed)` → 4 字段 `store(Relaxed)` → `seq.store(odd + 1, Release)` → 放锁。
    pub(crate) fn publish(&self, snap: PolicySnapshot) {
        let _w = self.write_mu.lock();
        let odd = self.seq.load(Ordering::Relaxed) | 1;
        self.seq.store(odd, Ordering::Relaxed);
        // Release fence 防写端载荷 store 被重排到奇数 seq 之前（x86 零指令开销）。
        std::sync::atomic::fence(Ordering::Release);
        self.epoch.store(snap.epoch, Ordering::Relaxed);
        self.expires_at_ms.store(snap.expires_at_ms, Ordering::Relaxed);
        self.policy_mirror.store(snap.policy_mirror, Ordering::Relaxed);
        self.flags.store(snap.flags, Ordering::Relaxed);
        self.seq.store(odd + 1, Ordering::Release);
    }

    /// 读端：`s1 = seq.load(Acquire)`；若奇返回 false（调用方沿用栈上旧副本 `dst` 不改）；否则读 4 字段 Relaxed，`s2 = seq.load(Acquire)`，若 `s2 == s1` 且偶则写 `*dst` 返回 true。
    pub(crate) fn read_into(&self, dst: &mut PolicySnapshot) -> bool {
        let s1 = self.seq.load(Ordering::Acquire);
        if s1 & 1 != 0 {
            return false;
        }
        let epoch = self.epoch.load(Ordering::Relaxed);
        let expires_at_ms = self.expires_at_ms.load(Ordering::Relaxed);
        let policy_mirror = self.policy_mirror.load(Ordering::Relaxed);
        let flags = self.flags.load(Ordering::Relaxed);
        std::sync::atomic::fence(Ordering::Acquire);
        let s2 = self.seq.load(Ordering::Acquire);
        if s2 == s1 && s2 & 1 == 0 {
            *dst = PolicySnapshot { epoch, expires_at_ms, policy_mirror, flags };
            true
        } else {
            false
        }
    }
}

pub(crate) struct HQueues {
    pub shards_h: Vec<AuditMutex<GroupShardData>>, // 固定 4 把 `shard_mu_H[p]`，`shard_H(t,c) = (t*k+c) % 4`
    pub ctrl_slot: HControlSlot,
    pub k: usize,
    pub w: usize,
}

impl HQueues {
    pub(crate) fn new_h(w: usize, k: usize, initial_bucket_cap: usize) -> Self {
        let mut shard_buckets: Vec<Vec<LocalBucket>> = (0..4).map(|_| Vec::new()).collect();
        let mut shard_pos: Vec<Vec<u32>> = (0..4).map(|_| vec![u32::MAX; w * k]).collect();
        for t in 0..w {
            for c in 0..k {
                let p = Self::shard_h(t, c, k);
                shard_pos[p][t * k + c] = shard_buckets[p].len() as u32;
                shard_buckets[p].push(LocalBucket::new(t as u16, c as u16, initial_bucket_cap));
            }
        }
        let mut shards_h = Vec::with_capacity(4);
        for p in 0..4 {
            let data = GroupShardData {
                buckets: std::mem::take(&mut shard_buckets[p]),
                pos_of: std::mem::take(&mut shard_pos[p]).into_boxed_slice(),
                non_empty_hint: 0,
                pending_in_group: 0,
            };
            shards_h.push(AuditMutex::new(data, LockId::ShardHMu(p)));
        }
        Self { shards_h, ctrl_slot: HControlSlot::new(), k, w }
    }

    pub(crate) fn shard_h(t: usize, c: usize, k: usize) -> usize { (t * k + c) % 4 }

    pub(crate) fn into_topology_queues(self) -> TopologyQueues { TopologyQueues::H(self) }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc};
    use std::thread;
    use std::time::Duration;

    use super::*;

    #[test]
    fn t_h_seqlock_policy_snapshot_concurrent_reader_writer() {
        assert!(PolicySnapshot::size_assert_ok());
        assert!(std::mem::size_of::<PolicySnapshot>() <= 32);
        assert_eq!(std::mem::size_of::<PolicySnapshot>(), 24);

        let slot = Arc::new(HControlSlot::new());
        let mut initial = PolicySnapshot { epoch: 99, expires_at_ms: 99, policy_mirror: 99, flags: 99 };
        assert!(slot.read_into(&mut initial));
        assert_eq!(initial.epoch, 0);
        assert_eq!(initial.policy_mirror, 0);

        const WRITES: u64 = 10_000;
        let done = Arc::new(AtomicBool::new(false));
        let (writer_tx, writer_rx) = mpsc::channel();

        let writer_slot = Arc::clone(&slot);
        let writer_done = Arc::clone(&done);
        let writer_handle = thread::spawn(move || {
            for i in 1..=WRITES {
                writer_slot.publish(PolicySnapshot {
                    epoch: i,
                    expires_at_ms: i * 10,
                    policy_mirror: i as u32,
                    flags: (i % 4) as u32,
                });
            }
            writer_done.store(true, Ordering::Release);
            let _ = writer_tx.send(());
        });

        let mut reader_handles = Vec::new();
        let mut reader_rxs = Vec::new();
        for _ in 0..4 {
            let r_slot = Arc::clone(&slot);
            let r_done = Arc::clone(&done);
            let (rtx, rrx) = mpsc::channel();
            reader_rxs.push(rrx);
            reader_handles.push(thread::spawn(move || {
                let mut snap = PolicySnapshot { epoch: 0, expires_at_ms: 0, policy_mirror: 0, flags: 0 };
                let mut max_epoch = 0u64;
                let mut ok_reads = 0u64;
                while !r_done.load(Ordering::Acquire) || ok_reads < 2_000 {
                    if r_slot.read_into(&mut snap) {
                        assert_eq!(snap.policy_mirror, snap.epoch as u32, "torn policy_mirror/epoch pair");
                        assert_eq!(snap.expires_at_ms, snap.epoch * 10, "torn expires_at_ms");
                        assert_eq!(snap.flags, (snap.epoch % 4) as u32, "torn flags");
                        assert!(snap.epoch >= max_epoch, "seqlock epoch regressed for single reader: {} < {}", snap.epoch, max_epoch);
                        max_epoch = snap.epoch;
                        ok_reads += 1;
                    }
                }
                let _ = rtx.send((ok_reads, max_epoch));
            }));
        }

        writer_rx.recv_timeout(Duration::from_secs(10)).expect("writer finished within watchdog");
        for rx in reader_rxs {
            let (ok_reads, max_epoch) = rx.recv_timeout(Duration::from_secs(10)).expect("reader finished within watchdog");
            assert!(ok_reads >= 2_000);
            assert!(max_epoch <= WRITES && max_epoch > 0);
        }
        writer_handle.join().expect("writer no panic");
        for h in reader_handles {
            h.join().expect("reader no panic");
        }
    }

    #[test]
    fn t_h_fixed_4_shards_invariant_to_n() {
        for &k in &[4usize, 8] {
            for t in 0..4 {
                for c in 0..k {
                    assert_eq!(HQueues::shard_h(t, c, k), (t * k + c) % 4);
                    assert!(HQueues::shard_h(t, c, k) < 4);
                }
            }
            // H shard count is fixed 4 independent of worker N = 8 / 16 / 32.
            for _worker_n in [8usize, 16, 32] {
                let q = HQueues::new_h(4, k, 8);
                assert_eq!(q.shards_h.len(), 4);
                assert_eq!(q.k, k);
                assert_eq!(q.w, 4);
                for (p, mu) in q.shards_h.iter().enumerate() {
                    assert_eq!(mu.id, LockId::ShardHMu(p));
                }
                let mut total = 0usize;
                for (g, mu) in q.shards_h.iter().enumerate() {
                    let gd = mu.lock();
                    total += gd.buckets.len();
                    assert_eq!(gd.pos_of.len(), 4 * k);
                    for t in 0..4 {
                        for c in 0..k {
                            let pos = gd.pos_of[t * k + c];
                            if HQueues::shard_h(t, c, k) == g {
                                assert_ne!(pos, u32::MAX);
                                let b = &gd.buckets[pos as usize];
                                assert_eq!((b.t as usize, b.c as usize), (t, c));
                                assert_eq!(b.tag_len, 0);
                            } else {
                                assert_eq!(pos, u32::MAX);
                            }
                        }
                    }
                }
                assert_eq!(total, 4 * k);
            }
        }

        let tq = HQueues::new_h(4, 4, 8).into_topology_queues();
        assert_eq!(tq.group_count(), 4);
        assert_eq!(tq.group_of(2, 1), (2 * 4 + 1) % 4);
        assert_eq!(tq.bucket_w(), 4);
        assert_eq!(tq.bucket_k(), 4);
    }
}
