//! 每轮执行器：按臂构建 Reg（池 + 预算 + 工作集表）、RunCtx 计时矩阵。
//! 执行器恒为 C0 产品默认 ThreadPool（Phase 3 C0P0B1 口径冻结）；臂轴 =
//! 预算形态一处接线：FLAT = `ByteBudget` 先到先得（Phase 3 B0 分支
//! `with_shared_byte_quota`）；TIERED-x = `TieredByteBudget::with_ledger_mode`
//! （账本模式冻结 `LedgerMode::GlobalCap`，Wave 1 裁决 KEEP_T0），三档仅
//! reserve_pct ∈ {0,20,50} 分叉、共用同一构造代码。负载/job 体逐行照抄
//! phase3 模板（改轴不改负载）。PREREG 硬断言：完成守恒、`held<=total`
//! 零违反、静息 `held == Σ idle×size`、TIERED 臂 reserve 零隔离违反。
//!
//! RSS 列（PREREG §3，只报不设门）：仅子进程轮采样——父进程对子进程 PID 按
//! `rss_poll_ms` 轮询峰值 working set（KB）；进程内轮恒 0（0 = 未捕获哨兵）。
use std::hint::black_box;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use skeleton_infra::objpool::{ByteBudget, ObjectPool};
use skeleton_infra::pool::{ThreadPool, ThreadPoolTuning};
use skeleton_infra::tiered_budget::{LedgerMode, TierSpec, TieredByteBudget};

use crate::Arm;
use crate::metrics::{max_unserved_streak, percentile_sorted};
use crate::plan::{Cell, K, Load, MIB, SIZES, assign_tasks, calibrate_spin_iters};

/// 臂无关的预算句柄：FLAT = 共享先到先得账本；TIERED-x = 分层保底账本。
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
}

/// 每轮独立构建：池 + 预算 + 分配表 + 触摸表（Phase 3 C0P0B1 形态：P0 单池
/// 单 participant、elastic 开；FLAT 臂无分层账本，TIERED 臂 reserve 按档位）。
pub struct Reg {
    pub pools: Vec<ObjectPool<Vec<u8>>>,
    /// 每池对象尺寸（单池 = 256KiB）。
    pub pool_sizes: Vec<usize>,
    pub pool_of_class: [usize; K],
    pub touch: [usize; K],
    pub spin_iters: [u32; 4],
    /// 每类借出件数（L3 按字节目标折算；其余负载恒 1）。
    pub batch: [usize; K],
    pub total_bytes: usize,
    pub budget: Budget,
    pub peak_held: AtomicUsize,
    /// 每任务 (class, slot) 分配表。
    pub tasks: Vec<(u8, u8)>,
}

/// 池布局：idle_cap = total/size（字节预算先于件数上限卡住），max = idle_cap +
/// workers×batch_pool+16（鸽笼上界，结构上 degraded==0）。（照抄 phase3。）
pub fn pool_caps(total: usize, size: usize, workers: usize, batch: usize) -> (usize, usize) {
    let idle_cap = (total / size).max(1);
    let max = idle_cap + workers * batch + 16;
    (idle_cap, max)
}

/// 保底布局：floor(total*pct/size)*size，单 participant 单层（P0 无 [25,15,10]
/// 多层分配问题；与 Phase 3 runner 同一函数）。（照抄 phase3。）
pub fn reserve_bytes_for(total: usize, size: usize, pct: usize) -> usize {
    let req = total * pct / 100;
    (req / size) * size
}

pub fn build_reg(arm: Arm, load: Load, workers: usize, n: usize, spin_iters: [u32; 4]) -> Reg {
    let total = load.budget_mib() * MIB;
    // L3 按类字节目标折算件数（P0 单池按 256KiB 折算 → 36 件，与 Phase 3 P0 等价）。
    let batch: [usize; K] = if load == Load::L3 {
        let bb = load.batch_bytes();
        let mut b = [1usize; K];
        for c in 0..K {
            b[c] = (bb[c] / SIZES[2]).max(1);
        }
        b
    } else {
        [1; K]
    };
    let per_pool_size: Vec<usize> = vec![SIZES[2]];
    let touch = match load.touch_bytes() {
        crate::plan::TouchSpec::PerClass(t) => t,
        crate::plan::TouchSpec::Uniform(t) => [t; K],
    };
    for (c, &t) in touch.iter().enumerate() {
        assert!(t % 8 == 0, "touch bytes must be word-aligned (class {c})");
        assert!(t <= per_pool_size[0], "touch exceeds pool object capacity");
    }
    // 鸽笼上界：每池 max 覆盖「全部 worker 同时持本池单任务最大件数」。
    let pool_batch: Vec<usize> = vec![*batch.iter().max().expect("non-empty")];
    // 本 harness 唯一实验轴的接线点：FLAT 走 B0 先到先得；TIERED-x 三臂共用
    // 同一构造代码、仅 reserve_pct 档位分叉（账本模式冻结 GlobalCap）。
    let budget = match arm.reserve_pct() {
        None => Budget::Shared(Arc::new(ByteBudget::new(total))),
        Some(pct) => {
            let rb = reserve_bytes_for(total, per_pool_size[0], pct);
            // pct=0 档合法产生 reserved_bytes=0（全 elastic）；非零档须成整件。
            assert!(
                rb == 0 || rb >= per_pool_size[0],
                "reserve rounded to 0 objects (size {})",
                per_pool_size[0]
            );
            assert!(rb < total, "reserve must leave elastic room");
            let specs = [TierSpec {
                reserved_bytes: rb,
                elastic_enabled: true,
            }];
            Budget::Tiered(TieredByteBudget::with_ledger_mode(
                total,
                &specs,
                LedgerMode::GlobalCap,
            ))
        }
    };
    let mut pools = Vec::with_capacity(per_pool_size.len());
    for (p, &sz) in per_pool_size.iter().enumerate() {
        let (idle_cap, max) = pool_caps(total, sz, workers, pool_batch[p]);
        let cap = sz;
        match &budget {
            Budget::Shared(b) => {
                let quota = Arc::clone(b);
                pools.push(ObjectPool::with_shared_byte_quota(
                    max,
                    idle_cap,
                    move || vec![0u8; cap],
                    quota,
                    |v: &Vec<u8>| v.capacity(),
                ));
            }
            Budget::Tiered(tb) => {
                pools.push(ObjectPool::with_tiered_byte_quota(
                    max,
                    idle_cap,
                    move || vec![0u8; cap],
                    Arc::clone(tb),
                    p,
                    |v: &Vec<u8>| v.capacity(),
                ));
            }
        }
    }
    let pool_of_class = [0, 0, 0];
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

/// 生产者侧任务载荷（C0 闭包执行路径直接按 id 调 job_body）。
pub struct Job {
    pub id: u32,
    pub ctx: Arc<RunCtx>,
}

/// 任务体（Phase 3 同口径）：submit→start ready 自记 + 本类对象真实读写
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
            out ^= touch_object(&mut h[..], touch, id);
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
    out ^= spin(reg.spin_iters[slot as usize], id as u64);
    black_box(out);
    let t1 = ctx.origin.elapsed().as_nanos() as u64;
    ctx.finish_ns[id].store(t1, Ordering::Relaxed);
    ctx.completed_by_class[cls as usize].fetch_add(1, Ordering::Relaxed);
    ctx.checksum.fetch_xor(out, Ordering::Relaxed);
    out
}

/// 真实读写：word 级覆写（状态无关）+ checksum 读折（值流出 black_box 防死码消除）。
fn touch_object(h: &mut [u8], t: usize, id: usize) -> u64 {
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
    /// 静息后 `held()` 单次读均摊 ns/op（PREREG §3：只报点估计+CI，不设门）。
    pub held_read_ns_per_op: u64,
    /// 子进程运行期峰值 working set（KB；父进程轮询采样，PREREG §3 只报不设门）。
    /// 0 = 未捕获（进程内轮、首采样前退出、非 Windows）；不冒充测量值。
    pub rss_peak_kb: u64,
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
    "held_read_ns_per_op",
    "rss_peak_kb",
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
            self.held_read_ns_per_op.to_string(),
            self.rss_peak_kb.to_string(),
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
        let class_wait_ns = std::array::from_fn(|k: usize| {
            [
                num(&format!("c{k}_p50_ns")),
                num(&format!("c{k}_p95_ns")),
                num(&format!("c{k}_p99_ns")),
                num(&format!("c{k}_max_ns")),
            ]
        });
        RoundOut {
            n: num("n"),
            submitted_ok: num("submitted_ok"),
            completed: num("completed"),
            completed_by_class: [
                num("completed_c0"),
                num("completed_c1"),
                num("completed_c2"),
            ],
            duplicates: num("duplicates"),
            panicked: num("panicked"),
            cancelled: num("cancelled"),
            in_flight_after: num("in_flight_after"),
            makespan_ns: num("makespan_ns"),
            tp: f("tp"),
            close_join_ns: num("close_join_ns"),
            class_wait_ns,
            oldest_ready_ns: num("oldest_ready_ns"),
            streak_max: num("streak_max"),
            reused: num("reused"),
            constructed: num("constructed"),
            dropped_overflow: num("dropped_overflow"),
            degraded: num("degraded"),
            cache_hit_rate: f("cache_hit_rate"),
            peak_held_bytes: num("peak_held_bytes"),
            total_bytes: num("total_bytes"),
            idle_bytes_end: num("idle_bytes_end"),
            held_end: num("held_end"),
            checksum: num("checksum"),
            held_read_ns_per_op: num("held_read_ns_per_op"),
            rss_peak_kb: num("rss_peak_kb"),
        }
    }
}

struct Extras {
    submitted_ok: u64,
    panicked: u64,
    cancelled: u64,
    in_flight_after: u64,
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
        let want = reg
            .tasks
            .iter()
            .filter(|&&(cl, _)| cl as usize == c)
            .count() as u64;
        assert_eq!(got, want, "per-class conservation class {c}");
    }
    for cw in &mut by_class {
        cw.sort_unstable();
    }
    waits.sort_unstable();
    pairs.sort_unstable();
    let seq: Vec<usize> = pairs
        .iter()
        .map(|&(_, i)| reg.tasks[i].0 as usize)
        .collect();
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
    // TIERED 臂硬护栏：reserve 零隔离违反、elastic/参与者子账各受顶（全轮全臂）。
    // FLAT 无分层账本，无此断言面（B0 形态本就没有 reserve 语义）。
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
    // held_read 观测（PREREG §3）：静息后 100k 次读均摊 ns/op；累加值喂
    // black_box 防优化。只报点估计+CI，不设裁决门。
    let held_read_ns_per_op = {
        let t = Instant::now();
        let mut acc = 0usize;
        for _ in 0..crate::plan::HELD_READ_ITERS {
            acc = acc.wrapping_add(reg.budget.held());
        }
        black_box(acc);
        (t.elapsed().as_nanos() / crate::plan::HELD_READ_ITERS as u128) as u64
    };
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
        held_read_ns_per_op,
        // 进程内轮不采 RSS（只子进程轮采样）；0 = 未捕获哨兵。
        rss_peak_kb: 0,
    }
}

/// 正式单轮（进程内，C0 产品 ThreadPool）：自建 Reg → 生产者提交 → 收敛/join
/// → 硬断言 → RoundOut。core=max=W、queue_cap = n+1024（结构上零拒绝）。
pub fn run_round(spec: RoundSpec, arm: Arm, spin_iters: [u32; 4]) -> RoundOut {
    let reg = Arc::new(build_reg(arm, spec.load, spec.workers, spec.n, spin_iters));
    let ctx = Arc::new(RunCtx::new(reg));
    let n = spec.n;
    let tp = ThreadPool::new(ThreadPoolTuning::new(spec.workers, spec.workers, n + 1024));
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
    assert_eq!(m.completed, n as u64, "c0 completed counter mismatch");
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
            close_join_ns,
        },
    )
}

/// spin 档 iters 校准（进程内一次；目标档取 Phase 3 冻结常量；重档本实验不用）。
pub fn calibrate() -> [u32; 4] {
    calibrate_spin_iters(crate::plan::SPIN_US, 1)
}

/// 子进程入口：`--child --load L3|L4 --w W --arm FLAT|TIERED-0|TIERED-20|TIERED-50
/// [--n N] [--warmup R]`。进程内先跑 R 轮预热（不采数）再跑 1 轮采数，stdout
/// 输出单行 JSON（rss_peak_kb 由父进程采样回填，子进程恒 0）。
pub fn child_main(args: &[String]) -> i32 {
    let mut load = Load::L4;
    let mut workers = 16usize;
    let mut arm = Arm::Flat;
    let mut n: Option<usize> = None;
    let mut warmup = 1usize;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--load" => load = Load::parse(it.next().expect("--load value")),
            "--w" => workers = it.next().expect("--w value").parse().expect("workers"),
            "--arm" => arm = Arm::parse(it.next().expect("--arm value")),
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

/// 父进程侧：spawn 当前 exe 子进程跑一轮（stdout/stderr 管道），对子进程 PID
/// 按 `rss_poll_ms` 轮询峰值 working set，解析 JSON 后回填 rss_peak_kb。
pub fn run_child_round(exe: &std::path::Path, spec: &RoundSpec, arm: Arm) -> (RoundOut, u128) {
    use std::process::{Command, Stdio};

    let t0 = Instant::now();
    let child = Command::new(exe)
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
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn child");
    let pid = child.id();
    let sampler = crate::procmon::RssSampler::spawn(pid, crate::plan::RSS_POLL_MS);
    let out = child.wait_with_output().expect("child wait_with_output");
    let rss_peak_kb = sampler.finish();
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
    let mut parsed = RoundOut::from_json(line);
    parsed.rss_peak_kb = rss_peak_kb;
    (parsed, wall)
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
    fn round_conserves_all_arms() {
        for &arm in crate::ALL_ARMS.iter() {
            let out = run_round(tiny(), arm, [8; 4]);
            assert_eq!(out.completed, 64);
            assert_eq!(out.duplicates, 0);
            assert_eq!(out.degraded, 0);
            assert_eq!(out.dropped_overflow, 0);
            assert!(out.held_end <= out.total_bytes);
            assert!(out.held_read_ns_per_op > 0, "held_read observed");
            assert_eq!(out.rss_peak_kb, 0, "in-proc rounds carry no rss sample");
        }
    }

    #[test]
    fn checksum_identical_across_arms() {
        // 任务输出只依赖 id（写满才读、状态无关）⇒ 四臂 checksum 必须一致
        //（预算形态/reserve 档位不改变任务可见行为）。
        let mut prev: Option<u64> = None;
        for &arm in crate::ALL_ARMS.iter() {
            let out = run_round(tiny(), arm, [8; 4]);
            match prev {
                None => prev = Some(out.checksum),
                Some(p) => assert_eq!(out.checksum, p, "checksum across arms {}", arm.as_str()),
            }
        }
    }

    #[test]
    fn json_roundtrip() {
        let out = run_round(tiny(), Arm::Flat, [8; 4]);
        let text = out.to_json();
        let back = RoundOut::from_json(&text);
        assert_eq!(back.completed, out.completed);
        assert_eq!(back.checksum, out.checksum);
        assert_eq!(back.class_wait_ns, out.class_wait_ns);
        assert_eq!(back.held_read_ns_per_op, out.held_read_ns_per_op);
        assert_eq!(back.rss_peak_kb, out.rss_peak_kb);
    }

    #[test]
    fn pool_caps_and_reserves() {
        let total = 8 * MIB;
        // P0 单池：L3 批 9MiB/256KiB = 36 件 ⇒ max = 32 + 16×36 + 16。
        let (idle, max) = pool_caps(total, SIZES[2], 16, 36);
        assert_eq!(idle, 32);
        assert_eq!(max, 32 + 576 + 16);
        assert_eq!(reserve_bytes_for(total, SIZES[2], 0), 0);
        assert_eq!(reserve_bytes_for(total, SIZES[2], 20), 6 * 256 * 1024);
        assert_eq!(reserve_bytes_for(total, SIZES[2], 50), 4 * MIB);
    }

    #[test]
    fn build_reg_all_arms_invariants() {
        for &arm in crate::ALL_ARMS.iter() {
            let reg = build_reg(arm, Load::L4, 4, 64, [8; 4]);
            assert_eq!(reg.pools.len(), 1);
            assert_eq!(reg.pool_of_class, [0, 0, 0]);
            assert!(reg.budget.held() <= reg.total_bytes);
        }
    }
}
