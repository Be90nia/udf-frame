use super::lock_audit::{AuditMutex, LockId};
use super::types::{GroupShardData, LocalBucket, TopologyQueues};

pub(crate) struct OQueues {
    pub owners: Vec<AuditMutex<GroupShardData>>, // 长度 N（`owner_mu[w]`）；`k < N` 时仅前 `min(N,k)` 组持桶，其余空桶表
    pub n_owners: usize,
    pub k: usize,
    pub w: usize,
}

impl OQueues {
    /// O：N 个 owner 组，类 `c` 归 `owner_of(c) = c % N`；同 `(t,c)` 的所有 tier 桶存 owner `c % N` 内，全局每桶 1 份。
    pub(crate) fn new_o(n_workers: usize, w: usize, k: usize, initial_bucket_cap: usize) -> Self {
        let mut owners = Vec::with_capacity(n_workers);
        for g in 0..n_workers {
            let mut buckets = Vec::new();
            let mut pos_of = vec![u32::MAX; w * k];
            for t in 0..w {
                for c in 0..k {
                    if Self::owner_of(c, n_workers) == g {
                        pos_of[t * k + c] = buckets.len() as u32;
                        buckets.push(LocalBucket::new(t as u16, c as u16, initial_bucket_cap));
                    }
                }
            }
            let data = GroupShardData {
                buckets,
                pos_of: pos_of.into_boxed_slice(),
                non_empty_hint: 0,
                pending_in_group: 0,
            };
            owners.push(AuditMutex::new(data, LockId::OwnerMu(g)));
        }
        Self { owners, n_owners: n_workers, k, w }
    }

    pub(crate) fn owner_of(c: usize, n_owners: usize) -> usize { c % n_owners }

    pub(crate) fn into_topology_queues(self) -> TopologyQueues { TopologyQueues::O(self) }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;

    use crate::tiered_basin::core::Envelope;
    use crate::tiered_basin::CancelToken;

    use super::super::types::make_slot_for_experiment;
    use super::*;

    fn make_env(seq: u64) -> Envelope {
        let ct = CancelToken { flag: Arc::new(AtomicBool::new(false)) };
        Envelope {
            task_id: seq,
            enqueue_seq: seq,
            cancellable: true,
            cancel_token: CancelToken { flag: Arc::new(AtomicBool::new(false)) },
            slot: make_slot_for_experiment(64, ct),
            run: None,
        }
    }

    #[test]
    fn t_o_owner_of_mapping_and_sparse_owner_disclosure() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        for (n, w, k) in [(8usize, 4usize, 4usize), (4, 4, 8), (8, 4, 3), (16, 4, 8)] {
            let q = OQueues::new_o(n, w, k, 16);
            assert_eq!(q.owners.len(), n);
            assert_eq!(q.n_owners, n);
            assert_eq!(q.w, w);
            assert_eq!(q.k, k);
            for c in 0..(k * 3) {
                assert_eq!(OQueues::owner_of(c, n), c % n);
            }
            let active_owners = n.min(k);
            let mut total_buckets = 0usize;
            for (g, mu) in q.owners.iter().enumerate() {
                assert_eq!(mu.id, LockId::OwnerMu(g));
                let gd = mu.lock();
                assert_eq!(gd.pos_of.len(), w * k);
                assert_eq!(gd.non_empty_hint, 0);
                assert_eq!(gd.pending_in_group, 0);
                total_buckets += gd.buckets.len();
                if g >= active_owners {
                    assert!(gd.buckets.is_empty(), "sparse owner {g} must hold 0 buckets when k={k} < n={n}");
                    assert!(gd.pos_of.iter().all(|&p| p == u32::MAX));
                    continue;
                }
                for b in &gd.buckets {
                    assert!(OQueues::owner_of(b.c as usize, n) == g);
                    assert!((b.t as usize) < w && (b.c as usize) < k);
                    assert_eq!(b.tag_len, 0);
                    assert!(b.q.is_empty());
                    assert!(b.q.capacity() >= 16);
                    let global_idx = b.t as usize * k + b.c as usize;
                    let local = gd.pos_of[global_idx] as usize;
                    assert_eq!((gd.buckets[local].t, gd.buckets[local].c), (b.t, b.c));
                    assert_eq!(gd.buckets.iter().position(|x| x.t == b.t && x.c == b.c), Some(local));
                }
                // Exact pos_of membership & all W tiers of class c co-located in owner c%N.
                for c in 0..k {
                    for t in 0..w {
                        let idx = t * k + c;
                        if c % n == g {
                            let local = gd.pos_of[idx];
                            assert_ne!(local, u32::MAX, "owner {g} missing ({t},{c})");
                            let b = &gd.buckets[local as usize];
                            assert_eq!((b.t as usize, b.c as usize), (t, c));
                        } else {
                            assert_eq!(gd.pos_of[idx], u32::MAX);
                        }
                    }
                }
            }
            assert_eq!(total_buckets, w * k, "global bucket count must equal W*k");

            // Every class c has all W tier buckets in owner c % N and nowhere else.
            // 每次只持 1 把 OwnerMu 短锁（独立作用域立即放锁后再读下一组），零多锁嵌套。
            for c in 0..k {
                {
                    let owner_c = q.owners[c % n].lock();
                    let count_for_c = owner_c.buckets.iter().filter(|b| b.c as usize == c).count();
                    assert_eq!(count_for_c, w);
                }
                for (g, mu) in q.owners.iter().enumerate() {
                    if g != c % n {
                        let gd = mu.lock();
                        for t in 0..w {
                            assert_eq!(gd.pos_of[t * k + c], u32::MAX);
                        }
                    }
                }
            }
        }

        let tq = OQueues::new_o(8, 4, 4, 4).into_topology_queues();
        assert_eq!(tq.group_count(), 8);
        assert_eq!(tq.bucket_w(), 4);
        assert_eq!(tq.bucket_k(), 4);
        assert_eq!(tq.group_of(3, 2), 2 % 8);
        assert_eq!(tq.total_pending_items(), 0);
    }

    #[test]
    fn t_o_bucket_fifo_seq_order_in_group() {
        let _serial = crate::tiered_basin::experiment::serial_test_guard();
        let q = OQueues::new_o(4, 4, 4, 4);
        // Push interleaved sequences across buckets; per-bucket FIFO must be exact.
        let mut next_seq = 1u64;
        let mut pushed_per_bucket: Vec<Vec<u64>> = Vec::new();
        for mu in &q.owners {
            let mut gd = mu.lock();
            for bi in 0..gd.buckets.len() {
                let mut seqs = Vec::new();
                for _ in 0..5 {
                    let e = make_env(next_seq);
                    gd.buckets[bi].q.push_back(e);
                    gd.buckets[bi].tag_len += 1;
                    gd.pending_in_group += 1;
                    seqs.push(next_seq);
                    next_seq += 1;
                }
                pushed_per_bucket.push(seqs);
            }
        }
        let pending_sum: u64 = q.owners.iter().map(|m| m.lock().pending_in_group).sum();
        assert_eq!(pending_sum, 80);

        // Global sequence increasing per bucket and FIFO pop returns exact pushed sequence.
        let mut seqs_cursor = 0usize;
        for mu in &q.owners {
            let mut gd = mu.lock();
            for bi in 0..gd.buckets.len() {
                let mut popped = Vec::new();
                for _ in 0..5 {
                    let e = gd.buckets[bi].q.pop_front().expect("bucket non-empty");
                    popped.push(e.enqueue_seq);
                    gd.buckets[bi].tag_len -= 1;
                    gd.pending_in_group -= 1;
                }
                assert!(popped.windows(2).all(|w| w[0] < w[1]), "FIFO seq strictly increasing within bucket");
                assert!(gd.buckets[bi].q.is_empty());
                assert_eq!(gd.buckets[bi].tag_len, 0);
                assert_eq!(popped, pushed_per_bucket[seqs_cursor]);
                seqs_cursor += 1;
            }
            assert_eq!(gd.pending_in_group, 0);
        }
    }
}
