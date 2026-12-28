//! ADP-B 配对 A/B 基准（单二进制、运行期切臂，排除跨编译 codegen 差异）。
//! 稳态有界积压模型：块式 `submit_batch` + Condvar 等待最老句柄空位（主线程等待时完全不占 CPU/锁），
//! 让 worker 在持续深队列中执行，调度策略决定切盆与吞吐，而不是提交锁争抢。
//! 用法：`adpb_bench run <arm> <cell> <w> <seed>` → 单行 JSON 到 stdout。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use udf_skeleton_infra::tiered_basin::{
    AdaptiveQControlConfig, BatchItem, CancelToken, CloseMode, ClosePoolPolicy, Executor, StickyMode,
    SubmitItem,
    SubmitOptions, TaskExit, WaitOutcome,
};

thread_local! {
    static LOCAL_CTX_TAG: RefCell<usize> = const { RefCell::new(usize::MAX) };
    static LOCAL_SCRATCH: RefCell<Vec<u64>> = RefCell::new(vec![0u64; 4096]);
}

#[derive(Clone, Copy, Debug)]
struct CellSpec {
    kind: u8, // 0=ctx mix, 1=flood skew, 2=pulse
    ctx_cost_iters: u32,
    w: usize,
    n_tasks: usize,
}

fn cell_spec(name: &str) -> CellSpec {
    match name {
        "ctx_c0_w16" => CellSpec { kind: 0, ctx_cost_iters: 0, w: 16, n_tasks: 1_500_000 },
        "ctx_c2_w16" => CellSpec { kind: 0, ctx_cost_iters: 600, w: 16, n_tasks: 1_500_000 },
        "ctx_c10_w16" => CellSpec { kind: 0, ctx_cost_iters: 3000, w: 16, n_tasks: 900_000 },
        "ctx_c2_w4" => CellSpec { kind: 0, ctx_cost_iters: 600, w: 4, n_tasks: 1_000_000 },
        "flood_c0_w16" => CellSpec { kind: 1, ctx_cost_iters: 0, w: 16, n_tasks: 1_200_000 },
        "flood_c2_w16" => CellSpec { kind: 1, ctx_cost_iters: 600, w: 16, n_tasks: 1_200_000 },
        "flood_c2_w4" => CellSpec { kind: 1, ctx_cost_iters: 600, w: 4, n_tasks: 600_000 },
        "pulse_c2_w16" => CellSpec { kind: 2, ctx_cost_iters: 600, w: 16, n_tasks: 1_200_000 },
        _ => panic!("unknown cell {name}"),
    }
}

fn arm_builder(arm: &str, w: u8, max_pending: usize) -> Executor {
    let base = Executor::builder(4, 1)
        .worker_count(w as usize)
        .max_pending_tasks(max_pending)
        .initial_queue_capacity_per_bucket(256)
        .fairness_dispatch_cap(Some(64))
        .close_pool_policy(ClosePoolPolicy::DropOnReturn);
    match arm {
        "Q4" => base
            .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 4, max_slice_t: Duration::from_millis(1) })
            .build()
            .expect("build Q4"),
        "Q32" => base
            .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 32, max_slice_t: Duration::from_millis(5) })
            .build()
            .expect("build Q32"),
        "Q128" => base
            .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 128, max_slice_t: Duration::from_millis(20) })
            .build()
            .expect("build Q128"),
        "SFIFO" => base.sticky_mode(StickyMode::StickyFIFO).build().expect("build SFIFO"),
        "ADPB" => {
            let ladder = vec![4, 8, 16, 32, 64, 128];
            base.sticky_mode(StickyMode::BoundedStickyImmersion {
                max_batch_q: ladder[0],
                max_slice_t: Duration::from_millis(1),
            })
            .adaptive_q_control(AdaptiveQControlConfig::new(ladder))
            .build()
            .expect("build ADPB")
        }
        _ => panic!("unknown arm {arm}"),
    }
}

fn run_job_body(tag: usize, ctx_cost_iters: u32, work_iters: u32) {
    LOCAL_SCRATCH.with(|s| {
        let mut scratch = s.borrow_mut();
        LOCAL_CTX_TAG.with(|t| {
            let prev = *t.borrow();
            if prev != tag {
                let mut x = tag as u64 + 1;
                for i in 0..ctx_cost_iters {
                    let idx = (x as usize ^ (i as usize * 131)) & (scratch.len() - 1);
                    scratch[idx] = scratch[idx].wrapping_add(x ^ (i as u64));
                    x = scratch[idx].wrapping_mul(0x9E37).wrapping_add(i as u64);
                }
                *t.borrow_mut() = tag;
            }
        });
        let mut acc = tag as u64 + 7;
        for i in 0..work_iters {
            acc = acc.wrapping_mul(6364136223846793005).wrapping_add(i as u64 + 1);
            let idx = (acc >> 32) as usize & (scratch.len() - 1);
            scratch[idx] = scratch[idx].wrapping_add(acc);
            acc ^= scratch[idx];
        }
        std::hint::black_box(acc);
    });
}

struct AtomicBucket {
    len: AtomicUsize,
    slots: Vec<AtomicU64>,
}

impl AtomicBucket {
    fn new(cap: usize) -> Self {
        Self {
            len: AtomicUsize::new(0),
            slots: (0..cap).map(|_| AtomicU64::new(0)).collect(),
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    assert_eq!(args.get(1).map(String::as_str), Some("run"));
    let arm = &args[2];
    let cell_name = &args[3];
    let w_arg: usize = args[4].parse().unwrap();
    let seed: u64 = args[5].parse().unwrap();
    let spec = cell_spec(cell_name);
    assert_eq!(w_arg, spec.w);

    const CHUNK: usize = 128;
    let backlog_cap = (spec.w * 64).max(512);
    let ex = arm_builder(arm, spec.w as u8, backlog_cap * 4);
    let classes: Vec<_> = (0..4).map(|c| ex.class_id(c).unwrap()).collect();

    let lat_arcs: Vec<Arc<AtomicBucket>> = (0..4).map(|_| Arc::new(AtomicBucket::new(spec.n_tasks))).collect();
    let n_done = Arc::new(AtomicUsize::new(0));
    let mut outstanding: VecDeque<udf_skeleton_infra::tiered_basin::TaskHandle<()>> = VecDeque::new();
    let mut state = seed.wrapping_add(0x12345678);
    let t0 = Instant::now();

    let mut submitted = 0usize;
    while submitted < spec.n_tasks {
        // 有界背压：等待最老句柄完成腾出空位（Condvar 阻塞，不占 CPU 不持 sched_mu）
        while outstanding.len() >= backlog_cap - CHUNK {
            if let Some(h) = outstanding.pop_front() {
                match h.wait() {
                    WaitOutcome::Completed(_) => {}
                    other => panic!("unexpected outcome: {other:?}"),
                }
            }
        }
        let n = CHUNK.min(spec.n_tasks - submitted);
        let mut batch: Vec<BatchItem<(Arc<AtomicBucket>, Arc<AtomicUsize>, Instant), _>> = Vec::with_capacity(n);
        for j in 0..n {
            let idx = submitted + j;
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let c = match spec.kind {
                0 => ((state >> 8) % 4) as usize,
                1 => {
                    if idx % 12 < 9 {
                        0
                    } else {
                        1 + (idx % 3)
                    }
                }
                _ => {
                    let seg = (spec.n_tasks / 4).max(1);
                    let phase = idx / seg;
                    if (idx % seg) < seg * 75 / 100 {
                        (phase % 4) as usize
                    } else {
                        ((state >> 8) % 4) as usize
                    }
                }
            };
            let work_iters = if spec.kind == 1 && c == 0 { 240u32 } else { 160u32 };
            let iters_c = spec.ctx_cost_iters;
            batch.push(SubmitItem {
                    options: SubmitOptions { weight_tier: 0, class_id: classes[c], cancellable: false },
                    handle: (Arc::clone(&lat_arcs[c]), Arc::clone(&n_done), t0),
                    job: move |_: CancelToken, h: (Arc<AtomicBucket>, Arc<AtomicUsize>, Instant)| {
                        run_job_body(c, iters_c, work_iters);
                        let (bucket, nd_ref, start) = h;
                        let dt = start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                        let pos = bucket.len.fetch_add(1, Ordering::Relaxed);
                        if (pos as usize) < bucket.slots.len() {
                            bucket.slots[pos as usize].store(dt, Ordering::Relaxed);
                        }
                        nd_ref.fetch_add(1, Ordering::Relaxed);
                        TaskExit::Completed(())
                    },
            });
        }
        let receipt = ex.submit_batch(batch).expect("submit_batch ok");
        for h in receipt.handles {
            outstanding.push_back(h);
        }
        submitted += n;
        if spec.kind == 2 && (submitted % (spec.n_tasks / 4).max(1)) < CHUNK {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    for h in outstanding {
        match h.wait() {
            WaitOutcome::Completed(_) => {}
            other => panic!("unexpected outcome: {other:?}"),
        }
    }
    let wall_ns = t0.elapsed().as_nanos() as u64;
    let m = ex.metrics_snapshot();
    let switches = m.basin_switches;
    let completed = m.completed_total;
    assert_eq!(completed as usize, spec.n_tasks, "completed conservation");
    assert_eq!(m.panicked_total, 0, "no panicked tasks");
    assert_eq!(n_done.load(Ordering::Relaxed), spec.n_tasks, "closure count conservation");

    let adp_extra = if arm == "ADPB" {
        let st = ex.adaptive_q_control_stats();
        format!(
            "\"q_limit_end\":{},\"cur_idx\":{},\"q_windows\":{},\"probe_started\":{},\"probe_committed\":{},\"probe_rolled_back\":{},\"pressure_downs\":{},\"redline_drops\":{},\"q_fallbacks\":{},",
            st.q_limit, st.cur_idx, st.windows_total, st.probe_started, st.probe_committed,
            st.probe_rolled_back, st.pressure_downs, st.redline_drops, st.fallbacks
        )
    } else {
        String::new()
    };
    ex.close(CloseMode::Drain);
    let j = ex.join();
    assert_eq!(j.panicked_total, 0);

    let mut parts = Vec::with_capacity(4);
    for (i, b) in lat_arcs.iter().enumerate() {
        let len = b.len.load(Ordering::Relaxed) as usize;
        let mut vals: Vec<u64> = b.slots[..len.min(b.slots.len())].iter().map(|a| a.load(Ordering::Relaxed)).collect();
        vals.sort_unstable();
        let p50 = vals[vals.len() / 2];
        let p95 = vals[((vals.len() as f64) * 0.95) as usize - 1];
        let max = *vals.last().unwrap();
        parts.push(format!("\"c{i}_p50\":{p50},\"c{i}_p95\":{p95},\"c{i}_max\":{max}"));
    }
    println!(
        "{{\"arm\":\"{arm}\",\"cell\":\"{cell_name}\",\"w\":{},\"n\":{},\"wall_ns\":{wall_ns},\"tp\":{:.3},\"basin_switches\":{switches},\"sw_per_1k_pop\":{:.3},{adp_extra}{rest}}}",
        spec.w,
        spec.n_tasks,
        (spec.n_tasks as f64) / (wall_ns as f64 / 1e9),
        (switches as f64 * 1000.0) / (spec.n_tasks as f64),
        rest = parts.join(",")
    );
}
