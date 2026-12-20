//! #334 G39-D4 declared-kind hybrid 阈值实验——bench 本地三臂（零产品码）。
//! 语义锚：skeleton-infra/src/view/read.rs:473
//! `if kind != 0 && !decls.iter().any(|d| d.kind.0 == kind)`。
//! 隔离面声明见 prereg.md §1.1：只计 membership 判定；seen-dedup/几何/解码为
//! 臂不变成本，全部排除。

use std::collections::HashSet;
use std::env;
use std::hint::black_box;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use skeleton::view::{BindingDecl, PayloadTag};

// ---------- 计数分配器（probe 模式用；批内 reset→work→read，峰值 fetch_max） ----------

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static DEALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static INFLIGHT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

struct Counting;

unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        unsafe { count_alloc(l, std::alloc::System.alloc(l)) }
    }
    unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
        unsafe { count_alloc(l, std::alloc::System.alloc_zeroed(l)) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        DEALLOCS.fetch_add(1, Relaxed);
        INFLIGHT.fetch_sub(l.size(), Relaxed);
        unsafe { std::alloc::System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, ns: usize) -> *mut u8 {
        unsafe {
            let np = std::alloc::System.realloc(p, l, ns);
            if !np.is_null() {
                DEALLOCS.fetch_add(1, Relaxed);
                INFLIGHT.fetch_sub(l.size(), Relaxed);
                ALLOCS.fetch_add(1, Relaxed);
                BYTES.fetch_add(ns, Relaxed);
                let n = INFLIGHT.fetch_add(ns, Relaxed) + ns;
                PEAK.fetch_max(n, Relaxed);
            }
            np
        }
    }
}

/// 计数口径：成功分配 3 次 RMW（含 BYTES）+ 峰值 fetch_max（prereg 已知代价面）。
unsafe fn count_alloc(l: std::alloc::Layout, p: *mut u8) -> *mut u8 {
    if !p.is_null() {
        ALLOCS.fetch_add(1, Relaxed);
        BYTES.fetch_add(l.size(), Relaxed);
        let n = INFLIGHT.fetch_add(l.size(), Relaxed) + l.size();
        PEAK.fetch_max(n, Relaxed);
    }
    p
}

#[global_allocator]
static GLOBAL: Counting = Counting;

// ---------- 工作负载（prereg §4 冻结） ----------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Workload {
    Dense,
    First,
    Tail,
    Miss,
    Sparse,
    Hostile,
    Dup1,
}

/// 顺序即 prereg §4 的 workload_index（种子公式入参），禁重排。
const WORKLOADS: [(Workload, &str); 7] = [
    (Workload::Dense, "dense"),
    (Workload::First, "first"),
    (Workload::Tail, "tail"),
    (Workload::Miss, "miss"),
    (Workload::Sparse, "sparse"),
    (Workload::Hostile, "hostile"),
    (Workload::Dup1, "dup1"),
];

const NS: [(&str, usize); 7] = [
    ("n1", 1),
    ("n16", 16),
    ("n256", 256),
    ("n1k", 1000),
    ("n10k", 10000),
    ("n50k", 50000),
    ("n65536", 65536),
];

const DS: [(&str, usize); 10] = [
    ("d1", 1),
    ("d2", 2),
    ("d4", 4),
    ("d8", 8),
    ("d16", 16),
    ("d32", 32),
    ("d64", 64),
    ("d256", 256),
    ("d1k", 1000),
    ("d4096", 4096),
];

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 种子公式 prereg §4 冻结：0x9E37... ^ (N*1000003 + D*1000037 + workload_index*7919)。
fn seed(n: usize, d: usize, workload_index: usize) -> u64 {
    0x9E37_79B9_7F4A_7C15
        ^ (n as u64)
            .wrapping_mul(1_000_003)
            .wrapping_add((d as u64).wrapping_mul(1_000_037))
            .wrapping_add((workload_index as u64).wrapping_mul(7_919))
}

/// path 内容不参与 membership（锚表达式从不解引用 path），置 ""；stride 与产品一致。
fn gen_workload(
    n: usize,
    d: usize,
    w: Workload,
    workload_index: usize,
) -> (Vec<BindingDecl>, Vec<u16>) {
    let decls: Vec<BindingDecl> = if w == Workload::Dup1 {
        vec![
            BindingDecl {
                path: "",
                kind: PayloadTag(1),
            };
            d
        ]
    } else {
        (0..d)
            .map(|j| BindingDecl {
                path: "",
                kind: PayloadTag((j + 1) as u16),
            })
            .collect()
    };
    let mut state = seed(n, d, workload_index);
    let mut kinds = Vec::with_capacity(n);
    for _ in 0..n {
        let k = match w {
            Workload::Dense => decls[(splitmix64(&mut state) % d as u64) as usize].kind.0,
            Workload::First => decls[0].kind.0,
            Workload::Tail => decls[d - 1].kind.0,
            Workload::Miss => (splitmix64(&mut state) % 5000) as u16 + 10_000,
            Workload::Sparse => {
                if splitmix64(&mut state) % 10 == 0 {
                    decls[(splitmix64(&mut state) % d as u64) as usize].kind.0
                } else {
                    (splitmix64(&mut state) % 5000) as u16 + 10_000
                }
            }
            Workload::Hostile => {
                if splitmix64(&mut state) % 2 == 0 {
                    (splitmix64(&mut state) % 5000) as u16 + 10_000
                } else {
                    decls[d - 1].kind.0
                }
            }
            Workload::Dup1 => 1,
        };
        kinds.push(k);
    }
    (decls, kinds)
}

// ---------- 三臂（membership 本体；同 crate 内联形态对齐锚） ----------

/// linear 基线：锚表达式逐字复制。
fn scan_linear(kinds: &[u16], decls: &[BindingDecl]) -> (u64, bool, u64) {
    let mut unknown = 0u64;
    let mut resync = false;
    let mut accepted = 0u64;
    for &kind in kinds {
        if kind == 0 {
            continue;
        }
        if !decls.iter().any(|d| d.kind.0 == kind) {
            unknown += 1;
            resync = true;
        } else {
            accepted += 1;
        }
    }
    (unknown, resync, accepted)
}

fn build_set(decls: &[BindingDecl]) -> HashSet<u16> {
    let mut set = HashSet::with_capacity(decls.len());
    for d in decls {
        set.insert(d.kind.0);
    }
    set
}

/// set 对照臂：#315 撤回形态复刻（建表含在臂内，与产品候选一致）。
fn scan_set(kinds: &[u16], decls: &[BindingDecl]) -> (u64, bool, u64) {
    let set = build_set(decls);
    scan_set_inner(&set, kinds)
}

fn scan_set_inner(set: &HashSet<u16>, kinds: &[u16]) -> (u64, bool, u64) {
    let mut unknown = 0u64;
    let mut resync = false;
    let mut accepted = 0u64;
    for &kind in kinds {
        if kind == 0 {
            continue;
        }
        if !set.contains(&kind) {
            unknown += 1;
            resync = true;
        } else {
            accepted += 1;
        }
    }
    (unknown, resync, accepted)
}

/// hybrid 候选：路由谓词 P(N,D): N×D >= T；T 经环境变量 GH334_T 传入（数据非代码）。
fn scan_hybrid(kinds: &[u16], decls: &[BindingDecl], t: u64) -> (u64, bool, u64, bool) {
    let routed = (kinds.len() as u64) * (decls.len() as u64) >= t;
    if routed {
        let set = build_set(decls);
        let (unknown, resync, accepted) = scan_set_inner(&set, kinds);
        (unknown, resync, accepted, true)
    } else {
        let (unknown, resync, accepted) = scan_linear(kinds, decls);
        (unknown, resync, accepted, false)
    }
}

/// 正确性变体（只在 probe/未计时面跑）：决策位 FNV1a64，供逐臂全等比对。
fn scan_checked(
    kinds: &[u16],
    decls: &[BindingDecl],
    t: u64,
    arm: &str,
) -> (u64, bool, u64, u64, bool) {
    let routed = arm == "hybrid" && (kinds.len() as u64) * (decls.len() as u64) >= t;
    let set = if arm == "set" || routed {
        Some(build_set(decls))
    } else {
        None
    };
    let mut unknown = 0u64;
    let mut resync = false;
    let mut accepted = 0u64;
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &kind in kinds {
        let ok = if kind == 0 {
            true
        } else if let Some(s) = &set {
            s.contains(&kind)
        } else {
            decls.iter().any(|d| d.kind.0 == kind)
        };
        if ok {
            accepted += 1;
            h = (h ^ 1).wrapping_mul(0x1_0000_0001_b3);
        } else {
            unknown += 1;
            resync = true;
            h = h.wrapping_mul(0x1_0000_0001_b3);
        }
    }
    (unknown, resync, accepted, h, routed)
}

fn threshold() -> u64 {
    env::var("GH334_T")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(u64::MAX)
}

// ---------- criterion 模式 ----------

fn arg_val(args: &[String], key: &str) -> Option<String> {
    args.iter()
        .position(|a| a == key)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn run_criterion() {
    let args: Vec<String> = env::args().skip(1).collect();
    let filter = arg_val(&args, "--filter").unwrap_or_default();
    let sample: usize = arg_val(&args, "--sample-size")
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let meas_ms: u64 = arg_val(&args, "--measurement-time")
        .and_then(|v| v.parse().ok())
        .unwrap_or(1000);
    let warm_ms: u64 = arg_val(&args, "--warm-up-time")
        .and_then(|v| v.parse().ok())
        .unwrap_or(300);
    let t = threshold();

    let mut crit = criterion::Criterion::default()
        .without_plots()
        .sample_size(sample)
        .warm_up_time(Duration::from_millis(warm_ms))
        .measurement_time(Duration::from_millis(meas_ms));
    let mut g = crit.benchmark_group("gh334");
    let mut matched = 0usize;
    for (n_tok, n) in NS {
        for (d_tok, d) in DS {
            for (wi, (w, w_tok)) in WORKLOADS.iter().enumerate() {
                for arm in ["linear", "set", "hybrid"] {
                    let id = format!("{n_tok}_{d_tok}_{w_tok}_{arm}");
                    if !filter.is_empty() && !id.contains(&filter) {
                        continue;
                    }
                    matched += 1;
                    let (decls, kinds) = gen_workload(n, d, *w, wi);
                    // 生成在计时外；闭包只做 membership 扫描（prereg §5）。
                    match arm {
                        "linear" => g.bench_function(id, |b| {
                            b.iter(|| black_box(scan_linear(black_box(&kinds), black_box(&decls))))
                        }),
                        "set" => g.bench_function(id, |b| {
                            b.iter(|| black_box(scan_set(black_box(&kinds), black_box(&decls))))
                        }),
                        _ => g.bench_function(id, |b| {
                            b.iter(|| {
                                black_box(scan_hybrid(black_box(&kinds), black_box(&decls), t))
                            })
                        }),
                    };
                }
            }
        }
    }
    g.finish();
    if matched == 0 {
        eprintln!("gh334_bench crit: filter matched no bench: {filter:?}");
        std::process::exit(2);
    }
}

// ---------- probe 模式（alloc/bytes/peak + build/scan 分段 + 正确性） ----------

fn median(xs: &mut [u64]) -> u64 {
    xs.sort_unstable();
    xs[xs.len() / 2]
}

fn reset_counters() {
    ALLOCS.store(0, Relaxed);
    DEALLOCS.store(0, Relaxed);
    BYTES.store(0, Relaxed);
    INFLIGHT.store(0, Relaxed);
    PEAK.store(0, Relaxed);
}

fn read_counters() -> (u64, u64, u64, u64) {
    (
        ALLOCS.load(Relaxed) as u64,
        DEALLOCS.load(Relaxed) as u64,
        BYTES.load(Relaxed) as u64,
        PEAK.load(Relaxed) as u64,
    )
}

struct ProbeRow {
    allocs: u64,
    deallocs: u64,
    bytes: u64,
    peak: u64,
    t_build_ns: u64,
    t_scan_ns: u64,
}

fn run_probe(n: usize, d: usize, w_tok: &str, arm: &str, reps: usize, t: u64) {
    let wi = WORKLOADS
        .iter()
        .position(|(_, tok)| *tok == w_tok)
        .unwrap_or_else(|| panic!("unknown workload {w_tok}"));
    let w = WORKLOADS[wi].0;
    let (decls, kinds) = gen_workload(n, d, w, wi);

    // 正确性面（未计时）：三臂输出由调用方（probe_runner.py）逐臂比对。
    let (unknown, resync, accepted, fnv, routed) = scan_checked(&kinds, &decls, t, arm);

    // rep 0 = 暖机弃用；每 rep 窗口 reset→work→read（set 存活至读数后，drop 在窗外）。
    let mut rows: Vec<ProbeRow> = Vec::with_capacity(reps);
    for rep in 0..reps + 1 {
        reset_counters();
        let t0 = Instant::now();
        let (t_build, out, cap) = match arm {
            "linear" => {
                let out = scan_linear(&kinds, &decls);
                (0u64, out, None)
            }
            "set" => {
                let t1 = Instant::now();
                let set = build_set(&decls);
                let t2 = t1.elapsed();
                let out = scan_set_inner(&set, &kinds);
                (t2.as_nanos() as u64, out, Some(set.capacity() as u64))
            }
            _ => {
                let routed_p = (kinds.len() as u64) * (decls.len() as u64) >= t;
                let t1 = Instant::now();
                let set = if routed_p { Some(build_set(&decls)) } else { None };
                let t2 = t1.elapsed();
                let out = match &set {
                    Some(s) => scan_set_inner(s, &kinds),
                    None => scan_linear(&kinds, &decls),
                };
                (
                    t2.as_nanos() as u64,
                    out,
                    set.as_ref().map(|s| s.capacity() as u64),
                )
            }
        };
        let t_scan = t0.elapsed().as_nanos() as u64 - t_build;
        let (a, de, by, pk) = read_counters();
        if rep > 0 {
            rows.push(ProbeRow {
                allocs: a,
                deallocs: de,
                bytes: by,
                peak: pk,
                t_build_ns: t_build,
                t_scan_ns: t_scan,
            });
            black_box((out, cap));
        }
    }

    let mut allocs: Vec<u64> = rows.iter().map(|r| r.allocs).collect();
    let mut deallocs: Vec<u64> = rows.iter().map(|r| r.deallocs).collect();
    let mut bytes: Vec<u64> = rows.iter().map(|r| r.bytes).collect();
    let mut peak: Vec<u64> = rows.iter().map(|r| r.peak).collect();
    let mut tb: Vec<u64> = rows.iter().map(|r| r.t_build_ns).collect();
    let mut ts: Vec<u64> = rows.iter().map(|r| r.t_scan_ns).collect();
    println!(
        "{}",
        serde_json::json!({
            "arm": arm, "n": n, "d": d, "workload": w_tok,
            "allocs": median(&mut allocs), "deallocs": median(&mut deallocs),
            "bytes": median(&mut bytes), "peak": median(&mut peak),
            "t_build_ns": median(&mut tb), "t_scan_ns": median(&mut ts),
            "unknown_tags_skipped": unknown, "needs_resync": resync,
            "accepted": accepted, "decisions_fnv": format!("{fnv:016x}"),
            "routed": routed, "reps": reps,
        })
    );
}

fn parse_tok(table: &[(&str, usize)], tok: &str) -> usize {
    table
        .iter()
        .find(|(t, _)| *t == tok)
        .map(|(_, v)| *v)
        .unwrap_or_else(|| panic!("unknown token {tok}"))
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("crit") => run_criterion(),
        Some("probe") => {
            // probe <n_tok> <d_tok> <workload> <arm> [reps]
            let n = parse_tok(&NS, &args[1]);
            let d = parse_tok(&DS, &args[2]);
            let reps: usize = args.get(5).and_then(|v| v.parse().ok()).unwrap_or(9);
            run_probe(n, d, &args[3], &args[4], reps, threshold());
        }
        other => {
            eprintln!(
                "usage: gh334_bench crit --filter <id-substr> [--sample-size N --measurement-time MS --warm-up-time MS] | probe <n_tok> <d_tok> <workload> <arm> [reps]  (got {other:?})"
            );
            std::process::exit(2);
        }
    }
}
