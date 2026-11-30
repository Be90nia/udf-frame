//! 组合矩阵多维采集器（issue#238 P0「可归因基线」）：三路径 × 筛选配置 × 两观察层的
//! 配对交错计时/尾延迟、clone 计数、分配计量。
//!
//! 跑法（udf-frame 根；本仓 default→pool→memgov 连带，纯计时/克隆必须显式关默认）：
//! ```text
//! cargo run --release -p udf-skeleton-infra --example compose_matrix_multidim \
//!     --no-default-features --features compose -- timing \
//!     [--configs all|<name>[,<name>...]] [--target first|last|both] \
//!     [--rounds 30] [--samples 25] [--batch 64]
//! cargo run --release -p udf-skeleton-infra --example compose_matrix_multidim \
//!     --no-default-features --features compose -- clones ...
//! cargo run --release -p udf-skeleton-infra --example compose_matrix_multidim \
//!     --no-default-features --features compose,memgov -- alloc ...
//! ```
//!
//! 口径注：
//! ① 纯计时无分配器：default = ["runtime","pool"] 且 pool 连带 memgov，故 timing/clones
//!    一律 `--no-default-features`；计数分配器（每分配 2 次 Relaxed 原子加）只进 alloc
//!    阶段——两次构建、分开跑。
//! ② 批次墙钟：每样本 = B 拍一个批次，`Instant::now()` 只在批次首尾各一次（禁逐拍
//!    计时），样本值 = 批次 ns / B；尾分位走最近秩。
//! ③ 每访问重建夹具 + 预热：一次（配置, 层, 路径, target）访问 = 新 root（dispatch 层
//!    再新 store），预热 1000 拍后才取样本。
//! ④ 粗测（std Instant）非 criterion——数字供判级，不供微优化基线。
//! ⑤ `--configs all` = 筛选矩阵（13）+ Hoisted 定向复测（与筛选矩阵逐字段重复者按
//!    首次出现去重）；省略 `--configs` 仍是纯筛选矩阵（13）。
//!
//! 配对判据（方向无关）：`max(#{r>1}, #{r<1}) ≥ ceil(2R/3)` 且
//! `|中位−1| > (p75−p25)/2` ⇒ 显著，否则噪声内。

#[cfg(feature = "compose")]
#[path = "../src/test_support/compose_matrix_fixture.rs"]
mod compose_matrix_fixture;

use compose_matrix_fixture::*;

use std::hint::black_box;
use std::time::Instant;

use skeleton::{ActionSender, Effect, EffectBuf, EffectRuntime, Reducer, Store as _};
use skeleton_infra::runtime::SyncStore;

#[cfg(feature = "memgov")]
#[global_allocator]
static ALLOC: skeleton_infra::memgov::CountingAllocator = skeleton_infra::memgov::CountingAllocator;

/// 每次访问的预热拍数（不计入样本）。
const WARM: u64 = 1000;
/// clones / alloc 阶段的稳态拍数。
const STEADY: u64 = 100;

const BASE_PATHS: [Path; 3] = [Path::Legacy, Path::Compat, Path::Fused];
const HOISTED_PATHS: [Path; 5] = [
    Path::Legacy,
    Path::Compat,
    Path::Fused,
    Path::CompatHoisted,
    Path::FusedHoisted,
];

/// Only the three H2-affected configurations get the hoisted arms. The normal
/// screening matrix remains the original three-arm baseline; depth 4 also stays
/// on the original arms to avoid unrelated monomorphization and measurement drift.
fn paths_for(cfg: Config) -> &'static [Path] {
    if Config::HOISTED_RECHECK.contains(&cfg) {
        &HOISTED_PATHS
    } else {
        &BASE_PATHS
    }
}
const LAYERS: [Layer; 2] = [Layer::ReduceOnly, Layer::Dispatch];

const USAGE: &str = "用法: compose_matrix_multidim <timing|clones|alloc> \
[--configs all|<name>[,<name>...]] [--target first|last|both] [--rounds N] [--samples S] [--batch B]";

// ---- 帧内共享件（夹具调用的解析目标）----

/// 观察层：裸 `Reducer::reduce` vs `SyncStore::dispatch` 端到端。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    ReduceOnly,
    Dispatch,
}

impl Layer {
    fn name(self) -> &'static str {
        match self {
            Self::ReduceOnly => "reduce_only",
            Self::Dispatch => "dispatch",
        }
    }
}

/// 夹具效果一律丢弃的空效果运行时（NoFx 只接 `Op = Infallible`，夹具 `Op` 是具名词表）。
struct NoopFx;

impl EffectRuntime<Act, Op> for NoopFx {
    fn run(&mut self, _: Effect<Act, Op>, _: &ActionSender<Act>) {}
}

// ---- CLI ----

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Timing,
    Clones,
    Alloc,
}

impl Stage {
    fn name(self) -> &'static str {
        match self {
            Self::Timing => "timing",
            Self::Clones => "clones",
            Self::Alloc => "alloc",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TargetSel {
    First,
    Last,
    Both,
}

impl TargetSel {
    fn label(self) -> &'static str {
        match self {
            Self::First => "first",
            Self::Last => "last",
            Self::Both => "both",
        }
    }

    fn targets(self) -> Vec<Target> {
        match self {
            Self::First => vec![Target::First],
            Self::Last => vec![Target::Last],
            Self::Both => vec![Target::First, Target::Last],
        }
    }
}

struct Opts {
    stage: Stage,
    configs: Vec<Config>,
    target: TargetSel,
    rounds: usize,
    samples: usize,
    batch: u64,
}

fn parse_args(args: Vec<String>) -> Opts {
    let mut it = args.into_iter();
    let stage = match it.next().as_deref() {
        Some("timing") => Stage::Timing,
        Some("clones") => Stage::Clones,
        Some("alloc") => Stage::Alloc,
        other => panic!("{USAGE}\n非法阶段: {other:?}"),
    };
    let mut configs = None;
    let mut target = None;
    let mut rounds = None;
    let mut samples = None;
    let mut batch = None;
    while let Some(flag) = it.next() {
        let (key, inline) = match flag.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (flag.clone(), None),
        };
        let mut value = || {
            inline
                .clone()
                .unwrap_or_else(|| it.next().unwrap_or_else(|| panic!("{USAGE}\n{key} 缺值")))
        };
        match key.as_str() {
            "--configs" => configs = Some(parse_configs(&value())),
            "--target" => target = Some(parse_target(&value())),
            "--rounds" => rounds = Some(parse_count(&value(), "--rounds")),
            "--samples" => samples = Some(parse_count(&value(), "--samples")),
            "--batch" => batch = Some(parse_count(&value(), "--batch") as u64),
            _ => panic!("{USAGE}\n非法参数: {flag}"),
        }
    }
    Opts {
        stage,
        configs: configs.unwrap_or_else(|| Config::SCREENING.to_vec()),
        target: target.unwrap_or(if stage == Stage::Clones {
            TargetSel::Both
        } else {
            TargetSel::First
        }),
        rounds: rounds.unwrap_or(30),
        samples: samples.unwrap_or(25),
        batch: batch.unwrap_or(64),
    }
}

/// `all` 口径：筛选矩阵 + Hoisted 定向复测（BASELINE 两边都有，按首次出现去重）。
fn matrix_configs() -> Vec<Config> {
    let mut matrix = Vec::new();
    for cfg in Config::SCREENING
        .iter()
        .chain(Config::HOISTED_RECHECK.iter())
        .copied()
    {
        if !matrix.contains(&cfg) {
            matrix.push(cfg);
        }
    }
    matrix
}

fn parse_configs(spec: &str) -> Vec<Config> {
    let matrix = matrix_configs();
    if spec == "all" {
        return matrix;
    }
    // 名字查找面 = 矩阵（screening + recheck）。
    let available = matrix;
    let all: Vec<String> = available.iter().map(|c| c.name()).collect();
    spec.split(',')
        .map(|name| {
            available
                .iter()
                .copied()
                .find(|c| c.name() == name)
                .unwrap_or_else(|| panic!("{USAGE}\n未知配置: {name:?}（可选 {}）", all.join(",")))
        })
        .collect()
}

fn parse_target(s: &str) -> TargetSel {
    match s {
        "first" => TargetSel::First,
        "last" => TargetSel::Last,
        "both" => TargetSel::Both,
        _ => panic!("{USAGE}\n非法 target: {s:?}"),
    }
}

fn parse_count(s: &str, flag: &str) -> usize {
    match s.parse::<usize>() {
        Ok(n) if n > 0 => n,
        _ => panic!("{USAGE}\n{flag} 须为正整数，得 {s:?}"),
    }
}

fn main() {
    let opts = parse_args(std::env::args().skip(1).collect());
    let handle = std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || run(opts))
        .expect("测量线程启动失败");
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}

fn run(opts: Opts) {
    let names: Vec<String> = opts.configs.iter().map(|c| c.name()).collect();
    println!(
        "阶段={} 配置={} target={} rounds={} samples={} batch={}",
        opts.stage.name(),
        names.join(","),
        opts.target.label(),
        opts.rounds,
        opts.samples,
        opts.batch
    );
    if opts.stage == Stage::Clones && opts.target != TargetSel::Both {
        println!("注：clones 恒测 First/Last（miss 列需两值）；--target 只作用于 timing/alloc。");
    }
    warn_memgov_timing(opts.stage);
    match opts.stage {
        Stage::Timing => run_timing(&opts),
        Stage::Clones => run_clones(&opts),
        Stage::Alloc => run_alloc(&opts),
    }
}

// ---- 统计助手（最近秩，千分位）----

fn quantile_sorted(sorted: &[f64], permille: usize) -> f64 {
    sorted[(sorted.len() * permille / 1000).min(sorted.len() - 1)]
}

fn median(values: &[f64]) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    quantile_sorted(&v, 500)
}

fn path_name(path: Path) -> &'static str {
    match path {
        Path::Legacy => "legacy",
        Path::Compat => "compat",
        Path::Fused => "fused",
        Path::CompatHoisted => "compat_hoisted",
        Path::FusedHoisted => "fused_hoisted",
    }
}

fn target_name(target: Target) -> &'static str {
    match target {
        Target::First => "first",
        Target::Last => "last",
    }
}

// ---- timing ----

/// 默认 feature 的 `pool` 连带 memgov：此时计时含分配器原子加，须声明不采信。
#[cfg(feature = "memgov")]
fn warn_memgov_timing(stage: Stage) {
    if stage == Stage::Timing {
        println!(
            "注：本构建开了 memgov（default 的 pool 连带），计时含每分配 2 次 Relaxed 原子加，不采信；纯计时请 --no-default-features --features compose。"
        );
    }
}

#[cfg(not(feature = "memgov"))]
fn warn_memgov_timing(_stage: Stage) {}

fn run_timing(opts: &Opts) {
    for target in opts.target.targets() {
        println!("\n## target={}", target_name(target));
        for cfg in &opts.configs {
            println!("\n### config={}", cfg.name());
            for layer in LAYERS {
                verify_fixture_equivalence(*cfg, target);
                let (pooled, ratios) =
                    timing_samples(*cfg, target, layer, opts.rounds, opts.samples, opts.batch);
                let paths = paths_for(*cfg);
                print_tail_table(layer, pooled, paths);
                print_paired_table(layer, &ratios, paths);
            }
        }
    }
}

/// 每配置 × 层：R 轮轮换路径顺序，得逐轮 S 样本与各路径合并样本。
fn timing_samples(
    cfg: Config,
    target: Target,
    layer: Layer,
    rounds: usize,
    samples: usize,
    batch: u64,
) -> (Vec<Vec<f64>>, Vec<Vec<f64>>) {
    let paths = paths_for(cfg);
    let mut pooled: Vec<Vec<f64>> = (0..paths.len())
        .map(|_| Vec::with_capacity(rounds * samples))
        .collect();
    let mut ratios: Vec<Vec<f64>> = (1..paths.len())
        .map(|_| Vec::with_capacity(rounds))
        .collect();
    for round in 0..rounds {
        let start = round % paths.len();
        let mut this_round: Vec<Vec<f64>> = (0..paths.len()).map(|_| Vec::new()).collect();
        for step in 0..paths.len() {
            let idx = (start + step) % paths.len();
            this_round[idx] = access_samples(cfg, paths[idx], target, layer, samples, batch);
        }
        let legacy_median = median(&this_round[0]);
        for idx in 1..paths.len() {
            ratios[idx - 1].push(median(&this_round[idx]) / legacy_median);
        }
        for (dst, src) in pooled.iter_mut().zip(&this_round) {
            dst.extend_from_slice(src);
        }
    }
    (pooled, ratios)
}

/// 对每个目标验证五臂的状态结构与效果序列完全一致；该检查在计时区间外执行。
fn equivalence_sample(
    cfg: Config,
    path: Path,
    target: Target,
) -> (Vec<u64>, Vec<(skeleton::EffectId, Op)>, usize) {
    with_root!(cfg, path, target, |root, initial| {
        let mut out = EffectBuf::<Act, Op>::new();
        let next = Reducer::reduce(&root, &initial, Act::leaf(cfg, target), &mut out);
        let effects = drain(&mut out);
        (next.leaf_counts(), effects, next.deep_size())
    })
}

fn verify_fixture_equivalence(cfg: Config, target: Target) {
    let baseline = equivalence_sample(cfg, Path::Legacy, target);
    for path in paths_for(cfg).iter().copied().skip(1) {
        let candidate = equivalence_sample(cfg, path, target);
        assert_eq!(
            candidate.0,
            baseline.0,
            "{} state leaves differ from legacy",
            path_name(path)
        );
        assert_eq!(
            candidate.1,
            baseline.1,
            "{} effect sequence differs from legacy",
            path_name(path)
        );
        assert_eq!(
            candidate.2,
            baseline.2,
            "{} deep state size differs from legacy",
            path_name(path)
        );
    }
}

/// 一次访问：新建 root（dispatch 层再新建 store），预热后取 S 个批次样本（ns/拍）。
fn access_samples(
    cfg: Config,
    path: Path,
    target: Target,
    layer: Layer,
    sample_count: usize,
    batch: u64,
) -> Vec<f64> {
    with_root!(cfg, path, target, |root, initial| {
        let mut action = Act::leaf(cfg, target);
        match layer {
            Layer::ReduceOnly => {
                let mut state = initial;
                let mut out: EffectBuf<Act, Op> = EffectBuf::new();
                for i in 0..WARM {
                    action.n = i;
                    state = Reducer::reduce(
                        black_box(&root),
                        black_box(&state),
                        black_box(action),
                        &mut out,
                    );
                    out.clear();
                }
                let mut samples = Vec::with_capacity(sample_count);
                for _ in 0..sample_count {
                    let t = Instant::now();
                    for _ in 0..batch {
                        action.n = action.n.wrapping_add(1);
                        state = Reducer::reduce(
                            black_box(&root),
                            black_box(&state),
                            black_box(action),
                            &mut out,
                        );
                        out.clear();
                    }
                    samples.push(t.elapsed().as_nanos() as f64 / batch as f64);
                }
                samples
            }
            Layer::Dispatch => {
                let store = SyncStore::new(root, NoopFx);
                for i in 0..WARM {
                    action.n = i;
                    store.dispatch(action);
                }
                let mut samples = Vec::with_capacity(sample_count);
                for _ in 0..sample_count {
                    let t = Instant::now();
                    for _ in 0..batch {
                        action.n = action.n.wrapping_add(1);
                        store.dispatch(black_box(action));
                    }
                    samples.push(t.elapsed().as_nanos() as f64 / batch as f64);
                }
                store.close();
                samples
            }
        }
    })
}

fn print_tail_table(layer: Layer, mut pooled: Vec<Vec<f64>>, paths: &[Path]) {
    println!("\n#### {} · 尾延迟（ns/拍，最近秩；n = R·S）", layer.name());
    println!("| 路径 | n | p50 | p99 | p999 |");
    println!("|---|---|---|---|---|");
    for (i, path) in paths.iter().enumerate() {
        let v = &mut pooled[i];
        v.sort_by(f64::total_cmp);
        println!(
            "| {} | {} | {:.2} | {:.2} | {:.2} |",
            path_name(*path),
            v.len(),
            quantile_sorted(v, 500),
            quantile_sorted(v, 990),
            quantile_sorted(v, 999)
        );
    }
}

fn print_paired_table(layer: Layer, ratios: &[Vec<f64>], paths: &[Path]) {
    println!(
        "\n#### {} · 配对（逐轮 S 样本中位数之比；方向无关判据）",
        layer.name()
    );
    println!("| 配对 | 中位 | p25 | p75 | 同号轮/总 | 判定 |");
    println!("|---|---|---|---|---|---|");
    for (idx, path) in paths.iter().enumerate().skip(1) {
        print_pair_row(&format!("{}/legacy", path_name(*path)), &ratios[idx - 1]);
    }
}

fn print_pair_row(name: &str, ratios: &[f64]) {
    let mut sorted = ratios.to_vec();
    sorted.sort_by(f64::total_cmp);
    let med = quantile_sorted(&sorted, 500);
    let p25 = quantile_sorted(&sorted, 250);
    let p75 = quantile_sorted(&sorted, 750);
    let up = ratios.iter().filter(|r| **r > 1.0).count();
    let down = ratios.iter().filter(|r| **r < 1.0).count();
    let dominant = up.max(down);
    let need = (2 * ratios.len()).div_ceil(3);
    let significant = dominant >= need && (med - 1.0).abs() > (p75 - p25) / 2.0;
    println!(
        "| {name} | {med:.3} | {p25:.3} | {p75:.3} | {dominant}/{} | {} |",
        ratios.len(),
        if significant { "显著" } else { "噪声内" }
    );
}

// ---- clones ----

fn run_clones(opts: &Opts) {
    println!("\n## clones（reduce_only，预热 10 拍后 K={STEADY} 拍均值；克隆计数为线程局部）");
    println!("| 配置 | 路径 | First | Last | miss=Last−First |");
    println!("|---|---|---|---|---|");
    let mut rows = Vec::new();
    for cfg in &opts.configs {
        for path in paths_for(*cfg).iter().copied() {
            let first = clones_per_beat(*cfg, path, Target::First);
            let last = clones_per_beat(*cfg, path, Target::Last);
            println!(
                "| {} | {} | {first:.2} | {last:.2} | {:+.2} |",
                cfg.name(),
                path_name(path),
                last - first
            );
            rows.push((*cfg, path, first, last));
        }
    }
    println!(
        "\n期望对照（代码形状）：S(d,w) = Σ_{{k=0..d-1}} Σ_{{j=0..d-1-k}} w^j 为命中链各层子树 Node 数之和；legacy 两列 = S，compat/fused First = S、Last = S×w（即 Last/First = w）。"
    );
    let mut mismatches = Vec::new();
    for (cfg, path, first, last) in &rows {
        let expect_first = expected_clones(*cfg, *path, Target::First);
        let expect_last = expected_clones(*cfg, *path, Target::Last);
        if (first - expect_first).abs() > 1e-6 || (last - expect_last).abs() > 1e-6 {
            mismatches.push(format!(
                "{} {}: First={first:.2}（期望 {expect_first:.2}）Last={last:.2}（期望 {expect_last:.2}）",
                cfg.name(),
                path_name(*path)
            ));
        }
    }
    if mismatches.is_empty() {
        println!("实测全部符合期望。");
    } else {
        println!("**不符期望（须在回执显著标出）**：");
        for m in &mismatches {
            println!("- {m}");
        }
        println!(
            "注：期望按递归 clone 计数（命中链各层子树 Node 数之和 S(d,w)）；若此处出现不符，先查夹具 `Node::clone` 计数语义或 `with_root!` 链形状。"
        );
    }
}

/// 每拍 Node 克隆次数：`Node::clone` 递归克隆子树、每个 `Node` 克隆各计 1，故命中链
/// 各层子树 Node 数之和 `S(d,w) = Σ_{k=0..d-1} Σ_{j=0..d-1-k} w^j`。
fn subtree_clone_sum(cfg: Config) -> f64 {
    let mut total = 0.0;
    for level in 0..cfg.d {
        let mut width = 1.0;
        for _ in level..cfg.d {
            total += width;
            width *= cfg.w as f64;
        }
    }
    total
}

fn expected_clones(cfg: Config, path: Path, target: Target) -> f64 {
    let base = subtree_clone_sum(cfg);
    match (path, target) {
        (Path::Legacy, _) | (_, Target::First) => base,
        (_, Target::Last) => base * cfg.w as f64,
    }
}

fn clones_per_beat(cfg: Config, path: Path, target: Target) -> f64 {
    with_root!(cfg, path, target, |root, initial| {
        let mut action = Act::leaf(cfg, target);
        let mut state = initial;
        let mut out: EffectBuf<Act, Op> = EffectBuf::new();
        for i in 0..10 {
            action.n = i;
            state = Reducer::reduce(
                black_box(&root),
                black_box(&state),
                black_box(action),
                &mut out,
            );
            out.clear();
        }
        reset_clone_count();
        for i in 0..STEADY {
            action.n = 10 + i;
            state = Reducer::reduce(
                black_box(&root),
                black_box(&state),
                black_box(action),
                &mut out,
            );
            out.clear();
        }
        clone_count() as f64 / STEADY as f64
    })
}

// ---- alloc ----

#[cfg(feature = "memgov")]
fn run_alloc(opts: &Opts) {
    println!(
        "\n## alloc（CountingAllocator；峰值 live staging 以堆字节代理，`EffectBuf` 无 len/capacity 公开面，条数级峰值不在本表）"
    );
    for target in opts.target.targets() {
        println!("\n### target={}", target_name(target));
        println!("| 配置 | 层 | 路径 | allocs/拍(均值) | 窗内峰值额外字节(最大) | 净 live(末值) |");
        println!("|---|---|---|---|---|---|");
        for cfg in &opts.configs {
            for layer in LAYERS {
                for path in paths_for(*cfg).iter().copied() {
                    let (allocs, peak, net) = alloc_windows(*cfg, path, target, layer);
                    println!(
                        "| {} | {} | {} | {allocs:.2} | {peak} | {net:+} |",
                        cfg.name(),
                        layer.name(),
                        path_name(path)
                    );
                }
            }
        }
    }
}

#[cfg(not(feature = "memgov"))]
fn run_alloc(_opts: &Opts) {
    eprintln!(
        "alloc 阶段需要 CountingAllocator：请用 --no-default-features --features compose,memgov 构建（当前构建未开 memgov）。"
    );
    std::process::exit(2);
}

#[cfg(feature = "memgov")]
fn alloc_windows(cfg: Config, path: Path, target: Target, layer: Layer) -> (f64, usize, isize) {
    use skeleton_infra::memgov::CountingAllocator as Alloc;

    with_root!(cfg, path, target, |root, initial| {
        let mut action = Act::leaf(cfg, target);
        match layer {
            Layer::ReduceOnly => {
                let mut state = initial;
                let mut out: EffectBuf<Act, Op> = EffectBuf::new();
                for i in 0..WARM {
                    action.n = i;
                    state = Reducer::reduce(
                        black_box(&root),
                        black_box(&state),
                        black_box(action),
                        &mut out,
                    );
                    out.clear();
                }
                let mut allocs = Vec::with_capacity(STEADY as usize);
                let mut peaks = Vec::with_capacity(STEADY as usize);
                let mut nets = Vec::with_capacity(STEADY as usize);
                for _ in 0..STEADY {
                    let base_allocs = Alloc::total_allocs();
                    let base_live = Alloc::live_bytes();
                    Alloc::reset_peak();
                    action.n = action.n.wrapping_add(1);
                    state = Reducer::reduce(
                        black_box(&root),
                        black_box(&state),
                        black_box(action),
                        &mut out,
                    );
                    out.clear();
                    allocs.push(Alloc::total_allocs() - base_allocs);
                    peaks.push(Alloc::peak_bytes().saturating_sub(base_live));
                    nets.push(Alloc::live_bytes() as isize - base_live as isize);
                }
                summarize_windows(&allocs, &peaks, &nets)
            }
            Layer::Dispatch => {
                let store = SyncStore::new(root, NoopFx);
                for i in 0..WARM {
                    action.n = i;
                    store.dispatch(action);
                }
                let mut allocs = Vec::with_capacity(STEADY as usize);
                let mut peaks = Vec::with_capacity(STEADY as usize);
                let mut nets = Vec::with_capacity(STEADY as usize);
                for _ in 0..STEADY {
                    let base_allocs = Alloc::total_allocs();
                    let base_live = Alloc::live_bytes();
                    Alloc::reset_peak();
                    action.n = action.n.wrapping_add(1);
                    store.dispatch(black_box(action));
                    allocs.push(Alloc::total_allocs() - base_allocs);
                    peaks.push(Alloc::peak_bytes().saturating_sub(base_live));
                    nets.push(Alloc::live_bytes() as isize - base_live as isize);
                }
                store.close();
                summarize_windows(&allocs, &peaks, &nets)
            }
        }
    })
}

#[cfg(feature = "memgov")]
fn summarize_windows(allocs: &[usize], peaks: &[usize], nets: &[isize]) -> (f64, usize, isize) {
    let mean = allocs.iter().sum::<usize>() as f64 / allocs.len() as f64;
    let peak = peaks.iter().copied().max().unwrap_or(0);
    let net = nets.last().copied().unwrap_or(0);
    (mean, peak, net)
}

#[cfg(test)]
mod config_selection {
    use super::*;

    #[test]
    fn all_includes_hoisted_recheck() {
        let all = parse_configs("all");
        for cfg in Config::HOISTED_RECHECK {
            assert!(
                all.contains(&cfg),
                "--configs all 缺 recheck 配置 {}",
                cfg.name()
            );
        }
        let unique: std::collections::BTreeSet<String> = all.iter().map(|c| c.name()).collect();
        assert_eq!(unique.len(), all.len(), "--configs all 不得有重复配置");
    }

    #[test]
    fn name_lookup_reaches_recheck() {
        let cfg = parse_configs("d1_w4_o16_f1_s65536");
        assert_eq!(cfg, vec![Config::HOISTED_RECHECK[0]]);
    }
}
