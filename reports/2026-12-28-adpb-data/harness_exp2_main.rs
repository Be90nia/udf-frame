//! 实验 2：真实 L1 工作集局部性 × 单变量 `q_limit` 对照（t_limit 固定 50ms 几乎不触发）。
//! 每 worker 每类一块独立 32KB（4096 u64）工作集：4 类合计 128KB 超出 48KB L1d，
//! 同类连续执行命中 L1d；频繁换类把其它类工作集逐出 L1d 产生真实缓存未命中代价。
//! 用法：`exp2_bench run <arm> <cell> <w> <seed>`

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use udf_skeleton_infra::tiered_basin::{
    AdaptiveQControlConfig, BatchItem, CancelToken, CloseMode, ClosePoolPolicy, Executor, StickyMode,
    SubmitItem, SubmitOptions, TaskExit, WaitOutcome,
};

thread_local! {
    static CLASS_SETS: RefCell<[Vec<u64>; 4]> = RefCell::new([
        vec![11u64; 4096],
        vec![23u64; 4096],
        vec![37u64; 4096],
        vec![51u64; 4096],
    ]);
}

#[derive(Clone, Copy, Debug)]
struct CellSpec {
    kind: u8, // 0=uniform mix, 1=skew 70%, 2=pulse
    w: usize,
    n_tasks: usize,
}

fn cell_spec(name: &str) -> CellSpec {
    match name {
        "ws_c0_w16" => CellSpec { kind: 0, w: 16, n_tasks: 300_000 },
        "ws_skew_w16" => CellSpec { kind: 1, w: 16, n_tasks: 300_000 },
        "ws_pulse_w16" => CellSpec { kind: 2, w: 16, n_tasks: 300_000 },
        "ws_c0_w4" => CellSpec { kind: 0, w: 4, n_tasks: 100_000 },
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
            .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 4, max_slice_t: Duration::from_millis(50) })
            .build()
            .expect("build Q4"),
        "Q16" => base
            .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 16, max_slice_t: Duration::from_millis(50) })
            .build()
            .expect("build Q16"),
        "Q64" => base
            .sticky_mode(StickyMode::BoundedStickyImmersion { max_batch_q: 64, max_slice_t: Duration::from_millis(50) })
            .build()
            .expect("build Q64"),
        "SFIFO" => base.sticky_mode(StickyMode::StickyFIFO).build().expect("build SFIFO"),
        "ADPB" => {
            let ladder = vec![4, 8, 16, 32, 64, 128];
            base.sticky_mode(StickyMode::BoundedStickyImmersion {
                max_batch_q: ladder[0],
                max_slice_t: Duration::from_millis(50),
            })
            .adaptive_q_control(AdaptiveQControlConfig::new(ladder))
            .build()
            .expect("build ADPB")
        }
        _ => panic!("unknown arm {arm}"),
    }
}

#[inline(always)]
fn work_on_class_set(c: usize, seed_step: u64) {
    CLASS_SETS.with(|sets| {
        let mut sets = sets.borrow_mut();
        let arr = &mut sets[c];
        let mut x = seed_step.wrapping_mul(0x9E3779B97F4A7C15) ^ (c as u64 + 1);
        for i in 0..2048u64 {
            x ^= x >> 12;
            x ^= x << 25;
            x = x.wrapping_add(0x517CC1B727220A95);
            let idx = (x as usize >> 3) & (arr.len() - 1);
            arr[idx] = arr[idx].wrapping_add(x ^ i).wrapping_mul(3);
        }
        std::hint::black_box(arr[0]);
    });
}

struct AtomicBucket {
    len: AtomicUsize,
    slots: Vec<AtomicU64>,
}

impl AtomicBucket {
    fn new(cap: usize) -> Self {
        Self { len: AtomicUsize::new(0), slots: (0..cap).map(|_| AtomicU64::new(0)).collect() }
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
                    if (state & 0xFF) < 180 {
                        0
                    } else {
                        1 + ((state >> 12) % 3) as usize
                    }
                }
                _ => {
                    let seg = (spec.n_tasks / 4).max(1);
                    let phase = idx / seg;
                    if (idx % seg) < seg * 80 / 100 {
                        (phase % 4) as usize
                    } else {
                        ((state >> 8) % 4) as usize
                    }
                }
            };
            let step = state ^ (idx as u64);
            let bucket = Arc::clone(&lat_arcs[c]);
            let nd = Arc::clone(&n_done);
            batch.push(SubmitItem {
                options: SubmitOptions { weight_tier: 0, class_id: classes[c], cancellable: false },
                handle: (bucket, nd, t0),
                job: move |_: CancelToken, h: (Arc<AtomicBucket>, Arc<AtomicUsize>, Instant)| {
                    work_on_class_set(c, step);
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
            std::thread::sleep(Duration::from_millis(30));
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
