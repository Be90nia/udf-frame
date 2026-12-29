use super::lock_audit::{AuditMutex, LockId};
use super::topology_g::build_group_shard_data;
use super::types::{GroupShardData, TopologyQueues};

pub(crate) struct SQueues {
    pub shards: Vec<AuditMutex<GroupShardData>>, // 长度 P_s = N（`shard_mu[p]`）
    pub p_s: usize,
    pub k: usize,
    pub w: usize,
}

impl SQueues {
    /// S：P_s = n_workers，`shard_of(t,c) = (t*k + c) % P_s`；每桶全局恰存一份。
    pub(crate) fn new_s(n_workers: usize, w: usize, k: usize, initial_bucket_cap: usize) -> Self {
        assert!(n_workers >= 1, "S shard count P_s must be >= 1");
        let mut shards = Vec::with_capacity(n_workers);
        for p in 0..n_workers {
            let data = build_group_shard_data(w, k, initial_bucket_cap, |t, c| Self::shard_of(t, c, k, n_workers) == p);
            shards.push(AuditMutex::new(data, LockId::ShardSMu(p)));
        }
        Self { shards, p_s: n_workers, k, w }
    }

    pub(crate) fn shard_of(t: usize, c: usize, k: usize, p_s: usize) -> usize { (t * k + c) % p_s }

    pub(crate) fn group_of(&self, t: usize, c: usize) -> usize { Self::shard_of(t, c, self.k, self.p_s) }

    pub(crate) fn into_topology_queues(self) -> TopologyQueues { TopologyQueues::S(self) }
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
    fn t_s_shard_of_bijection_one_bucket_copy() {
        for (n_workers, w, k) in [(16usize, 4usize, 8usize), (5, 4, 3), (32, 4, 4), (1, 4, 8)] {
            let s = SQueues::new_s(n_workers, w, k, 8);
            assert_eq!(s.p_s, n_workers);
            assert_eq!(s.w, w);
            assert_eq!(s.k, k);
            assert_eq!(s.shards.len(), n_workers);

            let mut global_hits = vec![0usize; w * k];
            let mut total_buckets = 0usize;
            for p in 0..n_workers {
                let g = &s.shards[p];
                assert_eq!(g.id, LockId::ShardSMu(p));
                let d = g.lock();
                assert_eq!(d.pos_of.len(), w * k);
                assert_eq!(d.pending_in_group, 0);
                assert_eq!(d.non_empty_hint, 0);
                let mut member_pos = Vec::new();
                for t in 0..w {
                    for c in 0..k {
                        let gidx = t * k + c;
                        let shard = SQueues::shard_of(t, c, k, n_workers);
                        assert_eq!(shard, gidx % n_workers);
                        let pos = d.pos_of[gidx];
                        if shard == p {
                            assert_ne!(pos, u32::MAX, "shard {p} 缺少归属桶 ({t},{c})");
                            let pi = pos as usize;
                            assert!(pi < d.buckets.len());
                            assert_eq!((d.buckets[pi].t as usize, d.buckets[pi].c as usize), (t, c));
                            assert_eq!(d.buckets[pi].tag_len, 0);
                            assert!(d.buckets[pi].q.is_empty());
                            member_pos.push(pi);
                            global_hits[gidx] += 1;
                        } else {
                            assert_eq!(pos, u32::MAX, "shard {p} 越界持有非本组桶 ({t},{c})");
                        }
                    }
                }
                member_pos.sort_unstable();
                assert_eq!(member_pos, (0..d.buckets.len()).collect::<Vec<_>>(), "本分片 pos_of 局部下标必须恰为 0..len 双射");
                total_buckets += d.buckets.len();
            }
            assert_eq!(total_buckets, w * k, "全局每桶恰好存 1 份");
            assert!(global_hits.iter().all(|&n| n == 1), "每个逻辑桶在全局分片中恰好命中一次");

            let tq = s.into_topology_queues();
            assert!(matches!(tq, TopologyQueues::S(_)));
            assert_eq!(tq.group_count(), n_workers);
            assert_eq!(tq.bucket_w(), w);
            assert_eq!(tq.bucket_k(), k);

            let mut seq = 0u64;
            let mut pushed = 0usize;
            for t in 0..w {
                for c in 0..k {
                    let g = tq.group_of(t, c);
                    assert_eq!(g, SQueues::shard_of(t, c, k, n_workers));
                    tq.with_group(g, |d| {
                        let pos = d.pos_of[t * k + c] as usize;
                        assert_eq!((d.buckets[pos].t as usize, d.buckets[pos].c as usize), (t, c));
                        for _ in 0..2 {
                            d.buckets[pos].q.push_back(make_env(seq + 10_000, seq));
                            d.buckets[pos].tag_len += 1;
                            d.pending_in_group += 1;
                            seq += 1;
                            pushed += 1;
                        }
                    });
                }
            }
            assert_eq!(seq as usize, pushed);
            assert_eq!(tq.total_pending_items(), w * k * 2);
            for p in 0..n_workers {
                let expected_in_p: usize = (0..w)
                    .flat_map(|t| (0..k).map(move |c| (t, c)))
                    .filter(|&(t, c)| SQueues::shard_of(t, c, k, n_workers) == p)
                    .count()
                    * 2;
                assert_eq!(tq.with_group(p, |d| d.pending_in_group as usize), expected_in_p);
            }
            assert!(tq.capacity_bytes_used() > 0);
        }
    }
}
