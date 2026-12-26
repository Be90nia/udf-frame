//! 每轮执行器：按臂构建 Reg（池 + 预算 + 工作集表）、RunCtx 计时矩阵、
//! C0 = 产品默认 ThreadPool（闭包执行）、C1 = tiered_basin Executor
//! （`StaticWeightTier` + `BoundedStickyImmersion { max_batch_q: 32, max_slice_t: 1ms }`，
//! 与 Track R v2 冻结 U2 臂逐字同参）。任务体双执行器统一口径（闭包内自记
//! submit→start ready 等待）。PREREG 硬断言：完成守恒、`held<=total` 零违反、
//! 静息 `held == Σ idle×size`。
use std::hint::black_box;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use skeleton_infra::objpool::{ByteBudget, ObjectPool};
use skeleton_infra::pool::{ThreadPool, ThreadPoolTuning};
use skeleton_infra::tiered_budget::{TierSpec, TieredByteBudget};
use skeleton_infra::tiered_basin::{
    BatchItem, CancelToken, ClassId, CloseMode, ClosePoolPolicy, Executor, ExecutorMode,
    StickyMode, SubmitItem, SubmitOptions, TaskExit,
};

use crate::plan::{assign_tasks, calibrate_spin_iters, Cell, K, Load, MIB, RESERVE_PCT, SIZES};
use crate::metrics::{max_unserved_streak, percentile_sorted};
use crate::Arm;

/// U2 冻结参数（PREREG §1：与 Track R v2 冻结的 U2 臂逐字同参）。
pub const U2_MAX_BATCH_Q: u32 = 32;
pub const U2_MAX_SLICE_MS: u64 = 1;
pub const QUIESCE_TIMEOUT_SECS: u64 = 60;

#[derive(Clone)]
pub enum Budget {
    Shared(Arc<ByteBudget>),
    Tiered(Arc<TieredByteBudget>),
}

impl Budget {
    pub fn held(&self) -> usize {
        match self {
            Budget::Shared(b) => b.held(),
            Budget::Tiered(b) => b.held(),
        }
    }

    pub fn total(&self) -> usize {
        match self {
            Budget::Shared(b) => b.total(),
            Budget::Tiered(b) => b.total(),
        }
    }
}

/// 每轮独立构建：池 + 预算 + 分配表 + 触摸表。关闭态纯净度：P0 单池、B0 无
/// Tiered 账本、C1 臂才建 Executor；L5 独有共享只读缓冲。
pub struct Reg {
    pub pools: Vec<ObjectPool<Vec<u8>>>,
    /// 每池对象尺寸（P0 单池 = 256KiB；P1 = 三档）。
    pub pool_sizes: Vec<usize>,
    pub pool_of_class: [usize; K],
    pub touch: [usize; K],
    pub spin_iters: [u32; 4],
    /// 每类借出件数（L3 按字节目标折算；其余负载恒 1）。
    pub batch: [usize; K],
    pub total_bytes: usize,
    pub budget: Budget,
    pub peak_held: AtomicUsize,
    pub shared_buf: Option<Arc<[u8]>>,
    /// 每任务 (class, slot) 分配表。
    pub tasks: Vec<(u8, u8)>,
}

/// 池布局：idle_cap = total/size（字节预算先于件数上限卡住），max = idle_cap +
/// workers×batch_pool+16（鸽笼上界，结构上 degraded==0）。
pub fn pool_caps(total: usize, size: usize, workers: usize, batch: usize) -> (usize, usize) {
    let idle_cap = (total / size).max(1);
    let max = idle_cap + workers * batch + 16;
    (idle_cap, max)
}

/// B1 保底布局：floor(total*pct/size)*size，pct=[25,15,10] 按 K=3 类映射；
/// P0 单池退化为单参与者取 pct[0]（无类可映射，机械继承首类份额）。
pub fn reserve_bytes_for(total: usize, size: usize, pct: usize) -> usize {
    let req = total * pct / 100;
    (req / size) * size
}

pub fn build_reg(arm: Arm, load: Load, workers: usize, n: usize, spin_iters: [u32; 4]) -> Reg {
    let total = load.budget_mib() * MIB;
    // L3 按类字节目标折算件数（P0 单池按 256KiB 折算 → 在借字节与 P1 等价）。
    let batch: [usize; K] = if load == Load::L3 {
        let bb = load.batch_bytes();
        let mut b = [1usize; K];
        for c in 0..K {
            let size = if arm.p == 1 { SIZES[c] } else { SIZES[2] };
            b[c] = (bb[c] / size).max(1);
        }
        b
    } else {
        [1; K]
    };
    let per_pool_size: Vec<usize> = if arm.p == 1 {
        SIZES.to_vec()
    } else {
        vec![SIZES[2]]
    };
    let touch = match load.touch_bytes() {
        crate::plan::TouchSpec::PerClass(t) => t,
        crate::plan::TouchSpec::Uniform(t) => [t; K],
    };
    for (c, &t) in touch.iter().enumerate() {
        assert!(t % 8 == 0, "touch bytes must be word-aligned (class {c})");
        assert!(
            t <= per_pool_size[if arm.p == 1 { c } else { 0 }],
            "touch exceeds pool object capacity"
        );
    }
    // 鸽笼上界：每池 max 覆盖「全部 worker 同时持本池单任务最大件数」。
    let pool_batch: Vec<usize> = if arm.p == 1 {
        (0..K).map(|c| batch[c]).collect()
    } else {
        vec![*batch.iter().max().expect("non-empty")]
    };
    let mut pools = Vec::with_capacity(per_pool_size.len());
    let budget = match arm.b {
        0 => {
            let b = Arc::new(ByteBudget::new(total));
            for (p, &sz) in per_pool_size.iter().enumerate() {
                let (idle_cap, max) = pool_caps(total, sz, workers, pool_batch[p]);
                let cap = sz;
                pools.push(ObjectPool::with_shared_byte_quota(
                    max,
                    idle_cap,
                    move || {
                        let mut v = Vec::<u8>::with_capacity(cap);
                        v.resize(cap, 0);
                        v
                    },
                    Arc::clone(&b),
                    |v: &Vec<u8>| v.capacity(),
                ));
            }
            Budget::Shared(b)
        }
        _ => {
            let pcts: Vec<usize> = if arm.p == 1 {
                RESERVE_PCT.to_vec()
            } else {
                vec![RESERVE_PCT[0]]
            };
            let specs: Vec<TierSpec> = per_pool_size
                .iter()
                .zip(&pcts)
                .map(|(&sz, &pct)| {
                    let rb = reserve_bytes_for(total, sz, pct);
                    assert!(rb >= sz, "reserve rounded to 0 objects (size {sz})");
                    assert!(rb < total, "reserve must leave elastic room");
                    TierSpec {
                        reserved_bytes: rb,
                        elastic_enabled: true,
                    }
                })
                .collect();
            let tb = TieredByteBudget::new(total, &specs);
            for (p, &sz) in per_pool_size.iter().enumerate() {
                let (idle_cap, max) = pool_caps(total, sz, workers, pool_batch[p]);
                let cap = sz;
                pools.push(ObjectPool::with_tiered_byte_quota(
                    max,
                    idle_cap,
                    move || {
                        let mut v = Vec::<u8>::with_capacity(cap);
                        v.resize(cap, 0);
                        v
                    },
                    Arc::clone(&tb),
                    p,
                    |v: &Vec<u8>| v.capacity(),
                ));
            }
            Budget::Tiered(tb)
        }
    };
    let pool_of_class = if arm.p == 1 {
        [0, 1, 2]
    } else {
        [0, 0, 0]
    };
    let shared_buf = if load.shared_buf() {
        let mut buf = vec![0u8; 256 * 1024];
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (i as u32).wrapping_mul(2654435761).to_le_bytes()[i % 4];
        }
        Some(Arc::from(buf.into_boxed_slice()))
    } else {
        None
    };
    Reg {
        pools,
        pool_sizes: per_pool_size,
        pool_of_class,
        touch,
        spin_iters,
        batch,
        total_bytes: total,
        budget,
        peak_held: AtomicUsize::new(0),
        shared_buf,
        tasks: assign_tasks(n, load),
    }
}

pub struct RunCtx {
    pub origin: Instant,
    pub enq_ns: Vec<AtomicU64>,
    pub start_ns: Vec<AtomicU64>,
    pub finish_ns: Vec<AtomicU64>,
    pub once: Vec<AtomicBool>,
    pub completed_by_class: Vec<AtomicU64>,
    pub duplicates: AtomicU64,
    pub checksum: AtomicU64,
    pub reg: Arc<Reg>,
}

impl RunCtx {
    pub fn new(reg: Arc<Reg>) -> Self {
        let n = reg.tasks.len();
        Self {
            origin: Instant::now(),
            enq_ns: (0..n).map(|_| AtomicU64::new(0)).collect(),
            start_ns: (0..n).map(|_| AtomicU64::new(0)).collect(),
            finish_ns: (0..n).map(|_| AtomicU64::new(0)).collect(),
            once: (0..n).map(|_| AtomicBool::new(false)).collect(),
            completed_by_class: (0..K).map(|_| AtomicU64::new(0)).collect(),
            duplicates: AtomicU64::new(0),
            checksum: AtomicU64::new(0),
            reg,
        }
    }
}

pub struct Job {
    pub id: u32,
    pub ctx: Arc<RunCtx>,
}

impl Job {
    fn run(self) -> u64 {
        job_body(&self.ctx, self.id as usize)
    }
}

/// 任务体（两执行器统一口径）：submit→start ready 自记 + 本类对象真实读写
/// （word 级 copy+checksum，写满后才读 → 状态无关确定性）+ spin 校准工作量 +
/// 每次归还采样 `held<=total` 硬断言与峰值驻留。
fn job_body(ctx: &RunCtx, id: usize) -> u64 {
    let t0 = ctx.origin.elapsed().as_nanos() as u64;
    ctx.start_ns[id].store(t0, Ordering::Relaxed);
    if ctx.once[id].swap(true, Ordering::AcqRel) {
        ctx.duplicates.fetch_add(1, Ordering::Relaxed);
    }
    let reg = &*ctx.reg;
    let (cls, slot) = reg.tasks[id];
    let mut out = (id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03;
    let touch = reg.touch[cls as usize];
    let pool = &reg.pools[reg.pool_of_class[cls as usize]];
    let batch = reg.batch[cls as usize];
    // 批量借出并**持有至任务末**（small-mem 批语义）：L3 的在借字节压真实驻留，
    // 归还波次在批末一次性涌入预算 ⇒ 持续超额申领可观测。
    let holds: Vec<_> = (0..batch)
        .map(|_| {
            let mut h = pool.acquire();
            out ^= touch_object(&mut h, touch, id);
            h
        })
        .collect();
    for h in holds {
        drop(h);
        let held = reg.budget.held();
        assert!(
            held <= reg.total_bytes,
            "HARD CAP VIOLATION held {held} > total {}",
            reg.total_bytes
        );
        reg.peak_held.fetch_max(held, Ordering::Relaxed);
    }
    if let Some(buf) = &reg.shared_buf {
        out ^= touch_shared(buf, id);
    }
    out ^= spin(reg.spin_iters[slot as usize], id as u64);
    black_box(out);
    let t1 = ctx.origin.elapsed().as_nanos() as u64;
    ctx.finish_ns[id].store(t1, Ordering::Relaxed);
    ctx.completed_by_class[cls as usize].fetch_add(1, Ordering::Relaxed);
    ctx.checksum.fetch_xor(out, Ordering::Relaxed);
    out
}

/// 真实读写：word 级覆写（状态无关）+ checksum 读折（值流出 black_box 防死码消除）。
fn touch_object(h: &mut Vec<u8>, t: usize, id: usize) -> u64 {
    let buf = &mut h[..t];
    for (w, chunk) in buf.chunks_exact_mut(8).enumerate() {
        let v = (id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (w as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
        chunk.copy_from_slice(&v.to_le_bytes());
    }
    let mut s = 0x517C_C1B7_2722_0A95u64;
    for (w, chunk) in buf.chunks_exact(8).enumerate() {
        let mut b = [0u8; 8];
        b.copy_from_slice(chunk);
        s = s
            .wrapping_mul(0x100_0000_01B3)
            .wrapping_add(u64::from_le_bytes(b) ^ w as u64);
    }
    black_box(s);
    s
}

/// S5 统一轻触摸：全类共享只读 256KiB 缓冲上的定步长读折。
fn touch_shared(buf: &[u8], id: usize) -> u64 {
    let len = buf.len();
    let mut s = 0u64;
    let mut pos = (id * 4096) % len;
    for k in 0..64u64 {
        s = s.wrapping_mul(31).wrapping_add(buf[pos] as u64 ^ k);
        pos = (pos + 4096) % len;
    }
    black_box(s);
    s
}

fn spin(iters: u32, seed: u64) -> u64 {
    let mut x = seed ^ 0xD1B5_4A32_D192_ED03;
    black_box(x);
    for _ in 0..iters {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        x = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
    }
    black_box(x);
    x
}

type JobFn = fn(CancelToken, Job) -> TaskExit<u64>;

fn job_entry(_: CancelToken, job: Job) -> TaskExit<u64> {
    TaskExit::Completed(job.run())
}

const SUBMIT_BATCH: usize = 256;
const PRODUCERS: usize = 2;

fn run_producers<F: Fn(Vec<Job>) + Sync>(submit: &F, n: usize, ctx: &Arc<RunCtx>) {
    let ctx = Arc::clone(ctx);
    let chunk = n.div_ceil(PRODUCERS);
    thread::scope(|s| {
        for p in 0..PRODUCERS {
            let ctx = &ctx;
            let submit = &submit;
            let lo = p * chunk;
            let hi = ((p + 1) * chunk).min(n);
            if lo >= hi {
                continue;
            }
            s.spawn(move || {
                let mut id = lo;
                while id < hi {
                    let end = (id + SUBMIT_BATCH).min(hi);
                    let mut jobs = Vec::with_capacity(end - id);
                    for i in id..end {
                        let enq = ctx.origin.elapsed().as_nanos() as u64;
                        ctx.enq_ns[i].store(enq, Ordering::Relaxed);
                        jobs.push(Job {
                            id: i as u32,
                            ctx: Arc::clone(ctx),
                        });
                    }
                    submit(jobs);
                    id = end;
                }
            });
        }
    });
}

/// 每轮采数规格（child/selftest 可覆盖 n 与 workers）。
#[derive(Clone, Copy, Debug)]
pub struct RoundSpec {
    pub load: Load,
    pub workers: usize,
    pub n: usize,
}

impl RoundSpec {
    pub fn from_cell(cell: Cell) -> Self {
        Self {
            load: cell.load,
            workers: cell.workers,
            n: cell.load.n(),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct RoundOut {
    pub n: u64,
    pub submitted_ok: u64,
    pub completed: u64,
    pub completed_by_class: [u64; K],
    pub duplicates: u64,
    pub panicked: u64,
    pub cancelled: u64,
    pub in_flight_after: u64,
    pub crashed_workers: u64,
    pub basin_switches: u64,
    pub makespan_ns: u64,
    pub tp: f64,
    pub close_join_ns: u64,
    pub class_wait_ns: [[u64; 4]; K], // p50/p95/p99/max per class
    pub oldest_ready_ns: u64,
    pub streak_max: u64,
    pub reused: u64,
    pub constructed: u64,
    pub dropped_overflow: u64,
    pub degraded: u64,
    pub cache_hit_rate: f64,
    pub peak_held_bytes: u64,
    pub total_bytes: u64,
    pub idle_bytes_end: u64,
    pub held_end: u64,
    pub checksum: u64,
    pub timestamps_violations: u64,
}

pub const OUT_FIELDS: [&str; 39] = [
    "n",
    "submitted_ok",
    "completed",
    "completed_c0",
    "completed_c1",
    "completed_c2",
    "duplicates",
    "panicked",
    "cancelled",
    "in_flight_after",
    "crashed_workers",
    "basin_switches",
    "makespan_ns",
    "tp",
    "close_join_ns",
    "c0_p50_ns",
    "c0_p95_ns",
    "c0_p99_ns",
    "c0_max_ns",
    "c1_p50_ns",
    "c1_p95_ns",
    "c1_p99_ns",
    "c1_max_ns",
    "c2_p50_ns",
    "c2_p95_ns",
    "c2_p99_ns",
    "c2_max_ns",
    "oldest_ready_ns",
    "streak_max",
    "cache_hit_rate",
    "reused",
    "constructed",
    "dropped_overflow",
    "degraded",
    "peak_held_bytes",
    "total_bytes",
    "idle_bytes_end",
    "held_end",
    "checksum",
];

impl RoundOut {
    pub fn to_json(&self) -> String {
        let wait = |k: usize, i: usize| self.class_wait_ns[k][i];
        let vals: Vec<String> = vec![
            self.n.to_string(),
            self.submitted_ok.to_string(),
            self.completed.to_string(),
            self.completed_by_class[0].to_string(),
            self.completed_by_class[1].to_string(),
            self.completed_by_class[2].to_string(),
            self.duplicates.to_string(),
            self.panicked.to_string(),
            self.cancelled.to_string(),
            self.in_flight_after.to_string(),
            self.crashed_workers.to_string(),
            self.basin_switches.to_string(),
            self.makespan_ns.to_string(),
            format!("{:.3}", self.tp),
            self.close_join_ns.to_string(),
            wait(0, 0).to_string(),
            wait(0, 1).to_string(),
            wait(0, 2).to_string(),
            wait(0, 3).to_string(),
            wait(1, 0).to_string(),
            wait(1, 1).to_string(),
            wait(1, 2).to_string(),
            wait(1, 3).to_string(),
            wait(2, 0).to_string(),
            wait(2, 1).to_string(),
            wait(2, 2).to_string(),
            wait(2, 3).to_string(),
            self.oldest_ready_ns.to_string(),
            self.streak_max.to_string(),
            format!("{:.6}", self.cache_hit_rate),
            self.reused.to_string(),
            self.constructed.to_string(),
            self.dropped_overflow.to_string(),
            self.degraded.to_string(),
            self.peak_held_bytes.to_string(),
            self.total_bytes.to_string(),
            self.idle_bytes_end.to_string(),
            self.held_end.to_string(),
            self.checksum.to_string(),
        ];
        assert_eq!(vals.len(), OUT_FIELDS.len());
        OUT_FIELDS
            .iter()
            .zip(vals)
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";")
    }

    pub fn from_json(line: &str) -> Self {
        let get = |k: &str| -> String {
            for part in line.split(';') {
                if let Some((key, v)) = part.split_once('=') {
                    if key == k {
                        return v.to_string();
                    }
                }
            }
            panic!("missing field {k} in child json");
        };
        let num = |k: &str| -> u64 { get(k).parse().expect("u64 field") };
        let f = |k: &str| -> f64 { get(k).parse().expect("f64 field") };
        let mut o = RoundOut::default();
        o.n = num("n");
        o.submitted_ok = num("submitted_ok");
        o.completed = num("completed");
        o.completed_by_class = [
            num("completed_c0"),
            num("completed_c1"),
            num("completed_c2"),
        ];
        o.duplicates = num("duplicates");
        o.panicked = num("panicked");
        o.cancelled = num("cancelled");
        o.in_flight_after = num("in_flight_after");
        o.crashed_workers = num("crashed_workers");
        o.basin_switches = num("basin_switches");
        o.makespan_ns = num("makespan_ns");
        o.tp = f("tp");
        o.close_join_ns = num("close_join_ns");
        for k in 0..K {
            o.class_wait_ns[k] = [
                num(&format!("c{k}_p50_ns")),
                num(&format!("c{k}_p95_ns")),
                num(&format!("c{k}_p99_ns")),
                num(&format!("c{k}_max_ns")),
            ];
        }
        o.oldest_ready_ns = num("oldest_ready_ns");
        o.streak_max = num("streak_max");
        o.cache_hit_rate = f("cache_hit_rate");
        o.reused = num("reused");
        o.constructed = num("constructed");
        o.dropped_overflow = num("dropped_overflow");
        o.degraded = num("degraded");
        o.peak_held_bytes = num("peak_held_bytes");
        o.total_bytes = num("total_bytes");
        o.idle_bytes_end = num("idle_bytes_end");
        o.held_end = num("held_end");
        o.checksum = num("checksum");
        o
    }
}

struct Extras {
    submitted_ok: u64,
    panicked: u64,
    cancelled: u64,
    in_flight_after: u64,
    crashed_workers: u64,
    basin_switches: u64,
    close_join_ns: u64,
}

fn compute_round_out(ctx: &RunCtx, ex: Extras) -> RoundOut {
    let reg = &*ctx.reg;
    let n = ctx.enq_ns.len();
    let mut completed_by_class = [0u64; K];
    for (c, a) in ctx.completed_by_class.iter().enumerate() {
        completed_by_class[c] = a.load(Ordering::Relaxed);
    }
    let completed: u64 = completed_by_class.iter().sum();
    let mut waits = Vec::with_capacity(n);
    let mut by_class: Vec<Vec<u64>> = vec![Vec::new(); K];
    let mut pairs: Vec<(u64, usize)> = Vec::with_capacity(n);
    let mut violations = 0u64;
    for i in 0..n {
        let enq = ctx.enq_ns[i].load(Ordering::Relaxed);
        let st = ctx.start_ns[i].load(Ordering::Relaxed);
        let fin = ctx.finish_ns[i].load(Ordering::Relaxed);
        if enq == 0 || st < enq || fin < st {
            violations += 1;
        }
        let w = st.saturating_sub(enq);
        waits.push(w);
        let cls = reg.tasks[i].0 as usize;
        by_class[cls].push(w);
        pairs.push((st, i));
    }
    assert_eq!(violations, 0, "timestamp ordering violations");
    assert_eq!(
        completed, n as u64,
        "conservation: completed {completed} != n {n}"
    );
    assert_eq!(
        ctx.duplicates.load(Ordering::Relaxed),
        0,
        "conservation: duplicate executions"
    );
    for (c, &got) in completed_by_class.iter().enumerate() {
        let want = reg.tasks.iter().filter(|&&(cl, _)| cl as usize == c).count() as u64;
        assert_eq!(got, want, "per-class conservation class {c}");
    }
    for cw in &mut by_class {
        cw.sort_unstable();
    }
    waits.sort_unstable();
    pairs.sort_unstable();
    let seq: Vec<usize> = pairs.iter().map(|&(_, i)| reg.tasks[i].0 as usize).collect();
    let mut streak_max = 0u64;
    for c in 0..K {
        streak_max = streak_max.max(max_unserved_streak(&seq, c) as u64);
    }
    let oldest_ready = waits.last().copied().unwrap_or(0);
    let makespan = ctx
        .finish_ns
        .iter()
        .map(|f| f.load(Ordering::Relaxed))
        .max()
        .unwrap_or(0);
    let mut reused = 0u64;
    let mut constructed = 0u64;
    let mut dropped = 0u64;
    let mut degraded = 0u64;
    let mut idle_bytes = 0u64;
    for (p, pool) in reg.pools.iter().enumerate() {
        let m = pool.metrics();
        assert_eq!(m.degraded, 0, "degraded borrow in pool {p} (layout bug)");
        assert_eq!(m.reset_panicked, 0, "reset panicked in pool {p}");
        assert_eq!(m.panic_dropped, 0, "panic dropped in pool {p}");
        reused += m.reused;
        constructed += m.constructed;
        dropped += m.core.dropped_overflow;
        degraded += m.degraded;
        idle_bytes += m.core.idle as u64 * reg.pool_sizes[p] as u64;
    }
    let held_end = reg.budget.held();
    assert!(
        held_end <= reg.total_bytes,
        "held_end {held_end} > total {}",
        reg.total_bytes
    );
    // B1 硬护栏：reserve 零隔离违反、elastic/参与者子账各受顶（全轮全臂）。
    if let Budget::Tiered(tb) = &reg.budget {
        assert_eq!(
            tb.reserve_isolation_violation(),
            0,
            "reserve isolation violated"
        );
        assert!(
            tb.elastic_held() <= tb.elastic_capacity(),
            "elastic_held over capacity"
        );
        for p in 0..reg.pools.len() {
            assert!(
                tb.reserved_held(p) <= tb.reserved_bytes(p),
                "reserved_held[{p}] over reserve"
            );
        }
    }
    // 静息精确守恒（所有句柄已归还）：预算账 == 池内 idle 驻留字节。
    assert_eq!(
        held_end as u64, idle_bytes,
        "quiescent held {held_end} != idle bytes {idle_bytes}"
    );
    let borrows = reused + constructed;
    let cache_hit_rate = if borrows > 0 {
        reused as f64 / borrows as f64
    } else {
        0.0
    };
    RoundOut {
        n: n as u64,
        submitted_ok: ex.submitted_ok,
        completed,
        completed_by_class,
        duplicates: 0,
        panicked: ex.panicked,
        cancelled: ex.cancelled,
        in_flight_after: ex.in_flight_after,
        crashed_workers: ex.crashed_workers,
        basin_switches: ex.basin_switches,
        makespan_ns: makespan,
        tp: if makespan > 0 {
            n as f64 / (makespan as f64 * 1e-9)
        } else {
            0.0
        },
        close_join_ns: ex.close_join_ns,
        class_wait_ns: [
            [
                percentile_sorted(&by_class[0], 50.0),
                percentile_sorted(&by_class[0], 95.0),
                percentile_sorted(&by_class[0], 99.0),
                by_class[0].last().copied().unwrap_or(0),
            ],
            [
                percentile_sorted(&by_class[1], 50.0),
                percentile_sorted(&by_class[1], 95.0),
                percentile_sorted(&by_class[1], 99.0),
                by_class[1].last().copied().unwrap_or(0),
            ],
            [
                percentile_sorted(&by_class[2], 50.0),
                percentile_sorted(&by_class[2], 95.0),
                percentile_sorted(&by_class[2], 99.0),
                by_class[2].last().copied().unwrap_or(0),
            ],
        ],
        oldest_ready_ns: oldest_ready,
        streak_max,
        reused,
        constructed,
        dropped_overflow: dropped,
        degraded,
        cache_hit_rate,
        peak_held_bytes: reg.peak_held.load(Ordering::Relaxed) as u64,
        total_bytes: reg.total_bytes as u64,
        idle_bytes_end: idle_bytes,
        held_end: held_end as u64,
        checksum: ctx.checksum.load(Ordering::Relaxed),
        timestamps_violations: violations,
    }
}

/// 正式单轮（进程内）：自建 Reg → 生产者提交 → 收敛/join → 硬断言 → RoundOut。
pub fn run_round(spec: RoundSpec, arm: Arm, spin_iters: [u32; 4]) -> RoundOut {
    let reg = Arc::new(build_reg(arm, spec.load, spec.workers, spec.n, spin_iters));
    let ctx = Arc::new(RunCtx::new(reg));
    match arm.c {
        0 => run_c0(spec, ctx),
        _ => run_c1(spec, ctx),
    }
}

/// C0 臂：产品默认 `ThreadPool`（闭包执行，主线基线成分）。core=max=W、
/// queue_cap = n+1024（结构上零拒绝）。
fn run_c0(spec: RoundSpec, ctx: Arc<RunCtx>) -> RoundOut {
    let n = spec.n;
    let tp = ThreadPool::new(ThreadPoolTuning::new(
        spec.workers,
        spec.workers,
        n + 1024,
    ));
    let ctx_ref = &ctx;
    let tp_ref = &tp;
    run_producers(
        &move |jobs: Vec<Job>| {
            for j in jobs {
                let r = Arc::clone(ctx_ref);
                tp_ref
                    .execute(move || {
                        job_body(&r, j.id as usize);
                    })
                    .expect("c0 submit rejected");
            }
        },
        n,
        &ctx,
    );
    let t_close = Instant::now();
    tp.shutdown();
    tp.join();
    let close_join_ns = t_close.elapsed().as_nanos() as u64;
    let m = tp.metrics();
    assert_eq!(m.completed as u64, n as u64, "c0 completed counter mismatch");
    assert_eq!(m.rejected, 0, "c0 rejected tasks (queue cap bug)");
    assert_eq!(m.discarded, 0, "c0 discarded tasks");
    assert_eq!(m.task_panics, 0, "c0 task panics");
    let in_flight = (m.busy + m.queue_len) as u64;
    let ctx_owned = Arc::try_unwrap(ctx)
        .unwrap_or_else(|a| panic!("ctx still shared: {}", Arc::strong_count(&a)));
    compute_round_out(
        &ctx_owned,
        Extras {
            submitted_ok: n as u64,
            panicked: 0,
            cancelled: 0,
            in_flight_after: in_flight,
            crashed_workers: 0,
            basin_switches: 0,
            close_join_ns,
        },
    )
}

/// C1 臂：tiered_basin Executor（U2 同参：StaticWeightTier + BoundedStickyImmersion
/// { max_batch_q:32, max_slice_t:1ms }，单权重层）。
fn run_c1(spec: RoundSpec, ctx: Arc<RunCtx>) -> RoundOut {
    let n = spec.n;
    let ex = Executor::builder(K as u32, 1)
        .mode(ExecutorMode::StaticWeightTier)
        .sticky_mode(StickyMode::BoundedStickyImmersion {
            max_batch_q: U2_MAX_BATCH_Q,
            max_slice_t: Duration::from_millis(U2_MAX_SLICE_MS),
        })
        .fairness_dispatch_cap(None)
        .close_pool_policy(ClosePoolPolicy::DropOnReturn)
        .worker_count(spec.workers)
        .max_pending_tasks(n.saturating_add(65536))
        .metadata_budget(1usize << 30)
        .initial_queue_capacity_per_bucket(512)
        .build()
        .expect("tiered_basin build");
    let class_ids: Vec<ClassId> = (0..K)
        .map(|c| ex.class_id(c as u32).expect("class_id"))
        .collect();
    let submitted_ok = Arc::new(AtomicU64::new(0));
    {
        let submitted = Arc::clone(&submitted_ok);
        let reg = Arc::clone(&ctx.reg);
        let ex_ref = &ex;
        run_producers(
            &move |jobs: Vec<Job>| {
                let mut items: Vec<BatchItem<Job, JobFn>> = Vec::with_capacity(jobs.len());
                for j in jobs {
                    items.push(SubmitItem {
                        options: SubmitOptions {
                            weight_tier: 0,
                            class_id: class_ids[reg.tasks[j.id as usize].0 as usize],
                            cancellable: false,
                        },
                        handle: j,
                        job: job_entry as JobFn,
                    });
                }
                match ex_ref.submit_batch(items) {
                    Ok(receipt) => {
                        submitted.fetch_add(
                            receipt.handles.len() as u64,
                            Ordering::Relaxed,
                        );
                        drop(receipt.handles);
                    }
                    Err(err) => panic!("c1 submit_batch rejected: {:?}", err.kind()),
                }
            },
            n,
            &ctx,
        );
    }
    let t_close = Instant::now();
    assert!(ex.close(CloseMode::Drain), "c1 close first call must succeed");
    let deadline = Instant::now() + Duration::from_secs(QUIESCE_TIMEOUT_SECS);
    let m = loop {
        let m = ex.metrics_snapshot();
        if m.workers_alive == 0 && m.pending_total == 0 && m.running_total == 0 {
            break m;
        }
        assert!(
            Instant::now() < deadline,
            "tiered_basin failed to converge within {}s",
            QUIESCE_TIMEOUT_SECS
        );
        thread::sleep(Duration::from_millis(2));
    };
    let basin_switches = m.basin_switches;
    let crashed_workers = m.crashed_workers;
    let in_flight = (m.pending_total + m.running_total) as u64;
    let jr = ex.join();
    let close_join_ns = t_close.elapsed().as_nanos() as u64;
    assert_eq!(jr.workers_joined, spec.workers, "all workers joined");
    assert_eq!(jr.panicked_total, 0, "c1 task panics");
    assert_eq!(jr.worker_exit_total, 0, "c1 worker exits");
    let cancelled =
        jr.cancelled_before_start_total + jr.cancelled_coop_total;
    assert_eq!(cancelled, 0, "c1 cancelled tasks (Drain must complete all)");
    let submitted = submitted_ok.load(Ordering::Relaxed);
    let ctx_owned = Arc::try_unwrap(ctx)
        .unwrap_or_else(|a| panic!("ctx still shared: {}", Arc::strong_count(&a)));
    let out = compute_round_out(
        &ctx_owned,
        Extras {
            submitted_ok: submitted,
            panicked: jr.panicked_total,
            cancelled,
            in_flight_after: in_flight,
            crashed_workers,
            basin_switches,
            close_join_ns,
        },
    );
    assert_eq!(
        jr.completed_total, out.completed,
        "join completed matches ctx"
    );
    out
}

/// spin 档 iters 校准（进程内一次；目标档与 L2 剂量取冻结常量）。
pub fn calibrate() -> [u32; 4] {
    calibrate_spin_iters(crate::plan::SPIN_US, crate::plan::L2_DOSES)
}

/// 子进程入口：`--child --load L? --w W --arm C?P?B? [--n N] [--warmup R]`。
/// 进程内先跑 R 轮预热（不采数）再跑 1 轮采数，stdout 输出单行 JSON。
pub fn child_main(args: &[String]) -> i32 {
    let mut load = Load::L1;
    let mut workers = 16usize;
    let mut arm = Arm::C0P0B0;
    let mut n: Option<usize> = None;
    let mut warmup = 1usize;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--load" => load = Load::parse(&it.next().expect("--load value")),
            "--w" => workers = it.next().expect("--w value").parse().expect("workers"),
            "--arm" => arm = Arm::parse(&it.next().expect("--arm value")),
            "--n" => n = Some(it.next().expect("--n value").parse().expect("n")),
            "--warmup" => warmup = it.next().expect("--warmup value").parse().expect("warmup"),
            other => panic!("unknown child arg {other}"),
        }
    }
    let spin = calibrate();
    let spec = RoundSpec {
        load,
        workers,
        n: n.unwrap_or_else(|| load.n()),
    };
    for _ in 0..warmup {
        let _ = run_round(spec, arm, spin);
    }
    let out = run_round(spec, arm, spin);
    println!("{}", out.to_json());
    0
}

/// 父进程侧：spawn 当前 exe 子进程跑一轮，解析 JSON。
pub fn run_child_round(
    exe: &std::path::Path,
    spec: &RoundSpec,
    arm: Arm,
) -> (RoundOut, u128) {
    let t0 = Instant::now();
    let out = std::process::Command::new(exe)
        .args([
            "--child".to_string(),
            "--load".to_string(),
            spec.load.id().to_string(),
            "--w".to_string(),
            spec.workers.to_string(),
            "--arm".to_string(),
            arm.as_str().to_string(),
            "--n".to_string(),
            spec.n.to_string(),
        ])
        .output()
        .expect("spawn child");
    let wall = t0.elapsed().as_millis();
    assert!(
        out.status.success(),
        "child failed (arm {} load {}): {}",
        arm.as_str(),
        spec.load.id(),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .last()
        .unwrap_or_else(|| panic!("child produced no output: {stdout}"));
    (RoundOut::from_json(line), wall)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny() -> RoundSpec {
        RoundSpec {
            load: Load::L4,
            workers: 2,
            n: 64,
        }
    }

    #[test]
    fn c0_round_conserves() {
        let out = run_round(tiny(), Arm::C0P0B0, [8; 4]);
        assert_eq!(out.completed, 64);
        assert_eq!(out.duplicates, 0);
        assert_eq!(out.degraded, 0);
        assert_eq!(out.dropped_overflow, 0);
        assert!(out.held_end <= out.total_bytes);
    }

    #[test]
    fn c1_round_conserves_and_checksum_matches_c0() {
        let out = run_round(tiny(), Arm::C1P1B1, [8; 4]);
        assert_eq!(out.completed, 64);
        assert_eq!(out.duplicates, 0);
        assert_eq!(out.degraded, 0);
        // basin_switches 是护栏观测（换盆次数），多类混合负载下 >0 属正常机制行为。
        assert!(out.basin_switches > 0, "mixed-class load must exercise basin switching");
        let c0 = run_round(tiny(), Arm::C0P1B1, [8; 4]);
        assert_eq!(
            out.checksum, c0.checksum,
            "same P/B config must produce identical task outputs across executors"
        );
    }

    #[test]
    fn json_roundtrip() {
        let out = run_round(tiny(), Arm::C0P0B0, [8; 4]);
        let text = out.to_json();
        let back = RoundOut::from_json(&text);
        assert_eq!(back.completed, out.completed);
        assert_eq!(back.checksum, out.checksum);
        assert_eq!(back.class_wait_ns, out.class_wait_ns);
    }

    #[test]
    fn pool_caps_and_reserves() {
        let total = 8 * MIB;
        // P0 池：L3 类0 批 3MiB/256KiB = 12 件 ⇒ max = 32 + 16×12 + 16。
        let (idle, max) = pool_caps(total, SIZES[2], 16, 12);
        assert_eq!(idle, 32);
        assert_eq!(max, 32 + 192 + 16);
        // P1 池0：批 3MiB/16KiB = 192 件。
        let (idle1, max1) = pool_caps(total, SIZES[0], 16, 192);
        assert_eq!(idle1, 512);
        assert_eq!(max1, 512 + 3072 + 16);
        assert_eq!(reserve_bytes_for(total, SIZES[0], 25), 2 * MIB);
        // floor(8MiB*15%/64KiB) = floor(19.2) = 19 件。
        assert_eq!(reserve_bytes_for(total, SIZES[1], 15), 19 * 64 * 1024);
        // floor(8MiB*10%/256KiB) = floor(3.2) = 3 件。
        assert_eq!(reserve_bytes_for(total, SIZES[2], 10), 3 * 256 * 1024);
    }
}
