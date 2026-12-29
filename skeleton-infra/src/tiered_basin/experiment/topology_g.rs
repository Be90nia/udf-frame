use super::lock_audit::{AuditMutex, LockId};
use super::types::{GroupShardData, LocalBucket, TopologyQueues};

pub(crate) fn build_group_shard_data(
    w: usize,
    k: usize,
    initial_bucket_cap: usize,
    belongs: impl Fn(usize, usize) -> bool,
) -> GroupShardData {
    let mut pos_of = vec![u32::MAX; w * k].into_boxed_slice();
    let mut buckets = Vec::new();
    for t in 0..w {
        for c in 0..k {
            if belongs(t, c) {
                pos_of[t * k + c] = buckets.len() as u32;
                buckets.push(LocalBucket::new(t as u16, c as u16, initial_bucket_cap));
            }
        }
    }
    GroupShardData {
        buckets,
        pos_of,
        non_empty_hint: 0,
        pending_in_group: 0,
    }
}

pub(crate) struct GQueues {
    pub sched_mu: AuditMutex<GroupShardData>,
    pub k: usize,
    pub w: usize,
}

impl GQueues {
    /// G_PoC 与 G-win 共用：单全局桶矩阵 `W*k` 桶放在 `buckets`（下标 `t*k+c`），`sched_mu` 保护。
    pub(crate) fn new_g(w: usize, k: usize, initial_bucket_cap: usize) -> Self {
        let data = build_group_shard_data(w, k, initial_bucket_cap, |_, _| true);
        Self {
            sched_mu: AuditMutex::new(data, LockId::SchedMu),
            k,
            w,
        }
    }

    pub(crate) fn group_of(&self, _t: usize, _c: usize) -> usize { 0 }

    pub(crate) fn into_topology_queues(self) -> TopologyQueues { TopologyQueues::G(self) }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiered_basin::core::Envelope;
    use crate::tiered_basin::experiment::types::make_slot_for_experiment;
    use crate::tiered_basin::CancelToken;

    fn make_env(task_id: u64, seq: u64) -> Envelope {
        let ct = CancelToken::new();
        let slot = make_slot_for_experiment(128, ct.clone());
        Envelope {
            task_id,
            enqueue_seq: seq,
            cancellable: true,
            cancel_token: ct,
            slot,
            run: None,
        }
    }

    #[test]
    fn t_g_queues_layout_and_bucket_coords() {
        for (w, k) in [(4usize, 8usize), (3, 5)] {
            let g = GQueues::new_g(w, k, 16);
            assert_eq!(g.w, w);
            assert_eq!(g.k, k);
            assert_eq!(g.sched_mu.id, LockId::SchedMu);
            assert_eq!(g.group_of(0, 0), 0);
            assert_eq!(g.group_of(w - 1, k - 1), 0);
            {
                let d = g.sched_mu.lock();
                assert_eq!(d.buckets.len(), w * k);
                assert_eq!(d.pos_of.len(), w * k);
                assert_eq!(d.non_empty_hint, 0);
                assert_eq!(d.pending_in_group, 0);
                for t in 0..w {
                    for c in 0..k {
                        let idx = t * k + c;
                        assert_eq!(d.pos_of[idx], idx as u32);
                        let b = &d.buckets[idx];
                        assert_eq!((b.t as usize, b.c as usize), (t, c));
                        assert_eq!(b.tag_len, 0);
                        assert!(b.q.is_empty());
                        assert!(b.q.capacity() >= 16);
                    }
                }
            }

            let tq = g.into_topology_queues();
            assert!(matches!(tq, TopologyQueues::G(_)));
            assert_eq!(tq.group_count(), 1);
            assert_eq!(tq.bucket_w(), w);
            assert_eq!(tq.bucket_k(), k);
            for t in 0..w {
                for c in 0..k {
                    assert_eq!(tq.group_of(t, c), 0);
                }
            }

            // 通过 with_group 单次锁推入若干 Envelope 验证桶坐标、FIFO 与全局计数对账。
            let mut expected_per_bucket = vec![0usize; w * k];
            let mut pushed = 0u64;
            tq.with_group(0, |d| {
                for t in 0..w {
                    for c in 0..k {
                        let reps = (t + c) % 3;
                        for r in 0..reps {
                            let seq = pushed;
                            let env = make_env(1000 * t as u64 + 10 * c as u64 + r as u64, seq);
                            let pos = d.pos_of[t * k + c] as usize;
                            d.buckets[pos].q.push_back(env);
                            d.buckets[pos].tag_len += 1;
                            d.pending_in_group += 1;
                            d.non_empty_hint |= 1u64 << (t * k + c);
                            expected_per_bucket[pos] += 1;
                            pushed += 1;
                        }
                    }
                }
            });
            assert_eq!(tq.total_pending_items() as u64, pushed);
            tq.with_group(0, |d| {
                assert_eq!(d.pending_in_group, pushed);
                for idx in 0..w * k {
                    assert_eq!(d.buckets[idx].q.len(), expected_per_bucket[idx]);
                    assert_eq!(d.buckets[idx].tag_len, expected_per_bucket[idx]);
                }
                assert_eq!(d.buckets[0].t, 0);
            });
            let expected_cap: usize = tq.with_group(0, |d| d.buckets.iter().map(|b| b.q.capacity() * std::mem::size_of::<Envelope>()).sum());
            assert_eq!(tq.capacity_bytes_used(), expected_cap);

            // 同桶严格按 enqueue_seq FIFO 出队，pop 后账同步递减。
            let target = (w - 1) * k + (k - 1);
            let popped: Vec<u64> = tq.with_group(0, |d| {
                let b = &mut d.buckets[target];
                let mut out = Vec::new();
                while let Some(env) = b.q.pop_front() {
                    out.push(env.enqueue_seq);
                    b.tag_len -= 1;
                    d.pending_in_group -= 1;
                }
                if b.tag_len == 0 {
                    d.non_empty_hint &= !(1u64 << target);
                }
                out
            });
            assert_eq!(popped.len(), expected_per_bucket[target]);
            assert!(popped.windows(2).all(|win| win[0] < win[1]));
            assert_eq!(tq.total_pending_items(), (pushed as usize) - expected_per_bucket[target]);
        }
    }
}
