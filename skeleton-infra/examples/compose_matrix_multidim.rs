//! 组合矩阵多维采集器（issue#238 P0「可归因基线」）：三路径 × 筛选配置 × 两观察层的
//! 配对交错计时/尾延迟、clone 计数、分配计量。
//!
//! 跑法（udf-frame 根；本仓 default→pool→memgov 连带，纯计时/克隆必须显式关默认）：
//! ```text
//! cargo run --release -p udf-skeleton-infra --example compose_matrix_multidim \
//!     --no-default-features --features compose -- timing \
//!     [--configs all|grid|grid_s65536|<name>[,<name>...]] [--target first|last|both] \
//!     [--rounds 30] [--samples 25] [--batch 64]
//! cargo run --release -p udf-skeleton-infra --example compose_matrix_multidim \
//!     --no-default-features --features compose -- clones ...
//! cargo run --release -p udf-skeleton-infra --example compose_matrix_multidim \
//!     --no-default-features --features compose,memgov -- alloc ...
//! ```
//!
//! `--configs` 的选择集：`all` = 13 筛选配置（`SCREENING`，语义不变）、`grid` = 135 全格
//! （`d{1,2,4}×w{1,4,16}×o{1,16,64,256,1024}×f{0,1,3}`，s=8）、`grid_s65536` = 27 格
//! 64 KiB 档。超 16 MiB 深尺寸闸的格（`grid_s65536` 的 3 个 `d4_w16_*`）开跑前跳过。
//!
//! timing/clones 的每行带三列 staging 观测（`peak_live` / `reserve` / `bytes`，口径见
//! 夹具 `staging` 模块）；本构建未开 `testing` 时三列印 `n/a`。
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

const PATHS: [Path; 4] = [Path::Legacy, Path::Compat, Path::Fused, Path::Mut];
const LAYERS: [Layer; 2] = [Layer::ReduceOnly, Layer::Dispatch];

const USAGE: &str = "用法: compose_matrix_multidim <timing|clones|alloc> \
[--configs all|grid|grid_s65536|<name>[,<name>...]] [--target first|last|both] \
[--rounds N] [--samples S] [--batch B]";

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

fn parse_configs(spec: &str) -> Vec<Config> {
    match spec {
        "all" => return Config::SCREENING.to_vec(),
        "grid" => return Config::GRID.to_vec(),
        "grid_s65536" => return Config::GRID_S65536.to_vec(),
        _ => {}
    }
    // 名字查找跨三张表（SCREENING ∪ GRID ∪ GRID_S65536，按名去重）。
    let mut pool: Vec<Config> = Config::SCREENING.to_vec();
    for table in [&Config::GRID[..], &Config::GRID_S65536[..]] {
        for cfg in table {
            if !pool.contains(cfg) {
                pool.push(*cfg);
            }
        }
    }
    spec.split(',')
        .map(|name| {
            pool.iter()
                .copied()
                .find(|cfg| cfg.name() == name)
                .unwrap_or_else(|| {
                    panic!("{USAGE}\n未知配置: {name:?}（可选 all=13 / grid=135 / grid_s65536=27 / 配置名）")
                })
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

fn run(mut opts: Opts) {
    let oversize: Vec<String> = opts
        .configs
        .iter()
        .filter(|cfg| !cfg.fits())
        .map(|cfg| cfg.name())
        .collect();
    if !oversize.is_empty() {
        println!(
            "跳过 {} 格（深尺寸超 {} MiB 闸，夹具 initial 会挡）：{}",
            oversize.len(),
            MAX_DEEP_SIZE >> 20,
            oversize.join(",")
        );
        opts.configs.retain(|cfg| cfg.fits());
    }
    if opts.configs.is_empty() {
        println!("无可测配置（全部超配）。");
        return;
    }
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
        Path::Mut => "mut",
    }
}

fn target_name(target: Target) -> &'static str {
    match target {
        Target::First => "first",
        Target::Last => "last",
    }
}

// ---- staging 三计数器（timing/clones 表的 peak_live / reserve / bytes 列）----

/// 三列单元格：单拍 staging 观测（reduce 层）。
/// `n/a` = 本构建未开 `testing`（计数器只存在于测试采集面）。
#[cfg(feature = "testing")]
fn staging_cells(cfg: Config, path: Path, target: Target) -> String {
    let staging = staging::staging_profile(cfg, path, target);
    format!(
        "{} | {} | {}",
        staging.peak_live, staging.reserve_events, staging.bytes
    )
}

#[cfg(not(feature = "testing"))]
fn staging_cells(_: Config, _: Path, _: Target) -> String {
    "n/a | n/a | n/a".to_string()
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
                let (pooled, compat_ratio, fused_ratio, mut_ratio) =
                    timing_samples(*cfg, target, layer, opts.rounds, opts.samples, opts.batch);
                print_tail_table(*cfg, target, layer, pooled);
                print_paired_table(layer, &compat_ratio, &fused_ratio, &mut_ratio);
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
) -> ([Vec<f64>; 4], Vec<f64>, Vec<f64>, Vec<f64>) {
    let mut pooled: [Vec<f64>; 4] = Default::default();
    for v in pooled.iter_mut() {
        v.reserve(rounds * samples);
    }
    let mut compat_ratio = Vec::with_capacity(rounds);
    let mut fused_ratio = Vec::with_capacity(rounds);
    let mut mut_ratio = Vec::with_capacity(rounds);
    let n = PATHS.len();
    for round in 0..rounds {
        let start = round % n;
        let mut this_round: [Vec<f64>; 4] = Default::default();
        for step in 0..n {
            let idx = (start + step) % n;
            this_round[idx] = access_samples(cfg, PATHS[idx], target, layer, samples, batch);
        }
        let legacy_median = median(&this_round[0]);
        compat_ratio.push(median(&this_round[1]) / legacy_median);
        fused_ratio.push(median(&this_round[2]) / legacy_median);
        mut_ratio.push(median(&this_round[3]) / legacy_median);
        for (dst, src) in pooled.iter_mut().zip(&this_round) {
            dst.extend_from_slice(src);
        }
    }
    (pooled, compat_ratio, fused_ratio, mut_ratio)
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

fn print_tail_table(cfg: Config, target: Target, layer: Layer, mut pooled: [Vec<f64>; 4]) {
    println!("\n#### {} · 尾延迟（ns/拍，最近秩；n = R·S）", layer.name());
    println!("| 路径 | n | p50 | p99 | p999 | peak_live | reserve | bytes |");
    println!("|---|---|---|---|---|---|---|---|");
    for (i, path) in PATHS.iter().enumerate() {
        let v = &mut pooled[i];
        v.sort_by(f64::total_cmp);
        println!(
            "| {} | {} | {:.2} | {:.2} | {:.2} | {} |",
            path_name(*path),
            v.len(),
            quantile_sorted(v, 500),
            quantile_sorted(v, 990),
            quantile_sorted(v, 999),
            staging_cells(cfg, *path, target)
        );
    }
    println!(
        "（peak_live/reserve/bytes = reduce 层单拍 staging 观测：根缓冲在途条数峰值 / 额度借出触发次数（仅 combine 非零）/ 暂存载荷字节）"
    );
}

fn print_paired_table(layer: Layer, compat_ratio: &[f64], fused_ratio: &[f64], mut_ratio: &[f64]) {
    println!(
        "\n#### {} · 配对（逐轮 S 样本中位数之比；方向无关判据）",
        layer.name()
    );
    println!("| 配对 | 中位 | p25 | p75 | 同号轮/总 | 判定 |");
    println!("|---|---|---|---|---|---|");
    print_pair_row("compat/legacy", compat_ratio);
    print_pair_row("fused/legacy", fused_ratio);
    print_pair_row("mut/legacy", mut_ratio);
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
    println!("| 配置 | 路径 | First | Last | miss=Last−First | peak_live | reserve | bytes |");
    println!("|---|---|---|---|---|---|---|---|");
    let mut rows = Vec::with_capacity(opts.configs.len() * PATHS.len());
    for cfg in &opts.configs {
        for path in PATHS {
            let first = clones_per_beat(*cfg, path, Target::First);
            let last = clones_per_beat(*cfg, path, Target::Last);
            println!(
                "| {} | {} | {first:.2} | {last:.2} | {:+.2} | {} |",
                cfg.name(),
                path_name(path),
                last - first,
                staging_cells(*cfg, path, Target::First)
            );
            rows.push((*cfg, path, first, last));
        }
    }
    println!(
        "\n期望对照（代码形状）：S(d,w) = Σ_{{k=0..d-1}} Σ_{{j=0..d-1-k}} w^j 为命中链各层子树 Node 数之和；legacy 两列 = S，compat/fused First = S、Last = S×w（即 Last/First = w）；mut 两列 = T(d,w) = Σ_{{j=0..d-1}} w^j（每拍一次根快照 = 整树 Node 数，与 target 无关——嵌套层原地更新不 clone）。三列 staging 为 First 单拍读数（口径见 timing 表脚注）。"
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
    if path == Path::Mut {
        return whole_tree_nodes(cfg);
    }
    let base = subtree_clone_sum(cfg);
    // 手写路由只在命中层 clone，miss 不 clone ⇒ 与 target 无关；
    // compat/fused 每层 miss 也要 clone 原样返回一份 ⇒ Last = base×w。
    if path == Path::Legacy || target == Target::First {
        return base;
    }
    base * cfg.w as f64
}

/// 整棵树的 `Node` 数 `T(d,w) = Σ_{j=0..d-1} w^j`：原地路径每拍只做这一次根快照。
fn whole_tree_nodes(cfg: Config) -> f64 {
    let mut total = 0.0;
    let mut width = 1.0;
    for _ in 0..cfg.d {
        total += width;
        width *= cfg.w as f64;
    }
    total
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
                for path in PATHS {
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
