//! infra_allocs bench：分配计量 fixture（issue#276 P0-B 第 1/2 条）。
//!
//! 独立 [[bench]] target，**本二进制全局分配器 = CountingAllocator**（计量
//! 口径）。与纯计时面（infra_config / infra_observability：系统全局分配器）
//! 物理分离，两类数据互不污染：
//!   * `*_alloc_accounting` 组：allocs/op（iter_custom 整批差分计数，println
//!     进 run log）+ 窗口 peak bytes——G40/G41（logx 面）与 G09/G54
//!     （config 面）的分配维证据；延迟结论禁引用本 target 任何读数。
//!   * `*_alloc_timing` 组（wall clock，**含计量噪声**）：同 workload 同形
//!     对照臂——与纯计时面同形臂数值对照 = CountingAllocator「每分配 4 次
//!     Relaxed 原子 RMW + 每释放 3 次」（2026-12-14 实测口径；5 轮交替配对
//!     区间见报告）的可重复偏差区间证据（P0-B 第 1 条）。timing 组非
//!     评分正典（manifest 注记声明），只作分离对照。
//!
//! **为什么 iter_custom 而非自定义 Measurement**：criterion 0.5.1 的统计管
//! 线不容忍全零样本（0-alloc 臂如 emit_noop_sink——门面分发零分配恰是 G41
//! 的关键事实——会让分析器 NaN panic），allocs 计数只能作副产物落 stdout。
//!
//! required-features = ["runtime","log-fs","log","tracing","config-json",
//! "config-toml","memgov","journal"]：logx FileSink 走 log-fs、ChannelRegistry
//! 走 log、CountingAllocator 居 memgov、config 面 JSON/TOML 双门；journal 面
//! （G06/G37 计量，2026-12-15 预注册）走 JsonlJournal。
//!
//! 跑法：
//! cargo +1.96.0 bench -p udf-skeleton-infra --no-default-features \
//!   --features runtime,log-fs,log,tracing,config-json,config-toml,memgov,journal \
//!   --bench infra_allocs

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::{Criterion, Throughput, black_box, criterion_group, criterion_main};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use skeleton_infra::logx::{Channel, ChannelRegistry, ChannelSink, FileSink, mask_secrets};
use skeleton_infra::memgov::CountingAllocator;
use skeleton_infra::{ConfigFile, Journal, JsonlJournal, load_toml, save_toml};

/// 临时件目录（journal/config bench 同款纪律：crate 构建隔离目录，禁系统
/// TEMP；与 infra_observability/infra_config 的目录互不相交，防并发互踩）。
const LOGX_DIR: &str = "../../target-iso/bench-logx-allocs-276";
const CONFIG_DIR: &str = "../../target-iso/bench-config-allocs-276";
// journal 计量临时件目录（同款纪律：crate 构建隔离目录、与 logx/config 互不
// 相交防并发互踩；fixtures/ 子目录跨 invocation 缓存复用，组末不清）。
const JOURNAL_DIR: &str = "../../target-iso/bench-journal-allocs-276";

/// 计量口径小窗（机械盘纪律：FileSink/save 臂把写盘总量钉在 MB 量级）。
const SAMPLE_SIZE: usize = 10;
const WARM_UP: Duration = Duration::from_millis(100);
const MEASURE: Duration = Duration::from_millis(300);

// 计量前提：CountingAllocator 必须是本二进制的全局分配器（缺失则 allocs/op
// 恒 0——由下方前提闸在运行时钉住）。
#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator;

/// 计量前提闸（infra.rs 同款）：一次真实分配必须被记到——**不是阈值**，是
/// 「表在不在」的开关。
fn assert_allocator_instrumented() {
    let before = CountingAllocator::total_allocs();
    let probe = Arc::new(vec![0u8; 4096]);
    black_box(&probe);
    assert!(
        CountingAllocator::total_allocs() > before,
        "CountingAllocator 未装配为全局分配器：分配计量恒 0，本 fixture 读数全部失真"
    );
}

fn wall_group<'a>(
    c: &'a mut Criterion,
    name: &'a str,
) -> criterion::BenchmarkGroup<'a, criterion::measurement::WallTime> {
    let mut group = c.benchmark_group(name);
    group.sample_size(SAMPLE_SIZE);
    group.warm_up_time(WARM_UP);
    group.measurement_time(MEASURE);
    group
}

/// allocs/op 与批内 peak 的落点：批内「reset → work → 差分/峰值」紧邻隔离
/// （peak 只含 work 分配，不混 criterion 驱动面——否则被其样本/分析存储
/// 淹没），println 进 run log（对账表引用行）。批峰值取各批最大值。
macro_rules! accounting_bench {
    ($group:expr, $gname:expr, $bench:expr, $body:block) => {
        $group.bench_function($bench, |b| {
            let mut peak_max = 0usize;
            b.iter_custom(|iters| {
                let a0 = CountingAllocator::total_allocs();
                CountingAllocator::reset_peak();
                let t0 = Instant::now();
                for _ in 0..iters {
                    $body
                }
                let dt = t0.elapsed();
                let allocs = CountingAllocator::total_allocs() - a0;
                peak_max = peak_max.max(CountingAllocator::peak_bytes());
                println!(
                    "[infra_allocs] allocs group={} bench={} iters={} allocs={} allocs_per_op={:.3}",
                    $gname,
                    $bench,
                    iters,
                    allocs,
                    allocs as f64 / iters as f64
                );
                dt
            });
            println!(
                "[infra_allocs] peak_bytes group={} bench={} peak={}",
                $gname, $bench, peak_max
            );
        });
    };
}

// ---- logx 面（G40/G41）同形 workload ----------------------------------------

/// no-op sink（写出路径零 IO——隔离 registry 分发与 sink 本体；infra_observability
/// 同款夹具，两 target 的同形臂构成「纯计时 ↔ 含计量」对照对）。
struct NoopSink(Channel);

impl ChannelSink for NoopSink {
    fn channel(&self) -> Channel {
        self.0
    }
    fn level(&self) -> log::LevelFilter {
        log::LevelFilter::Trace
    }
    fn write(&self, _level: log::Level, _target: &str, _message: &str) {}
    fn dropped_lines(&self) -> u64 {
        0
    }
}

/// logx 夹具：注册 no-op sink 的 registry + 128B 行 + 脱敏输入。
struct LogxFixture {
    registry: ChannelRegistry,
    line: String,
    with_secret: String,
    secret_refs: Vec<&'static str>,
}

fn logx_fixture() -> LogxFixture {
    let registry = ChannelRegistry::new();
    registry
        .register(Arc::new(NoopSink(Channel::General)))
        .expect("首注恒 Ok");
    registry.set_level(Channel::General, log::LevelFilter::Info);
    let secrets: [&str; 8] = [
        "sec0", "sec1", "sec2", "sec3", "sec4", "sec5", "sec6", "sec7",
    ];
    let with_secret = format!("payload {} tail", secrets[3]);
    LogxFixture {
        registry,
        line: "x".repeat(128),
        with_secret,
        secret_refs: secrets.to_vec(),
    }
}

/// workload 单一事实源：emit 门面分发 / 脱敏命中（FileSink 臂持状态，两组
/// 各自内联同一 write_all 体）。
fn emit_once(fx: &LogxFixture) {
    fx.registry.emit(
        Channel::General,
        log::Level::Info,
        "bench",
        black_box(fx.line.as_str()),
    );
}

fn mask_once(fx: &LogxFixture) {
    black_box(mask_secrets(
        black_box(fx.with_secret.as_str()),
        &fx.secret_refs,
    ));
}

fn seed_filesink() -> FileSink {
    // 根由 FileSink::new 自建（0700）——禁 create_dir_all 预建 0755（unix CI 必红）。
    FileSink::new(LOGX_DIR).expect("filesink root")
}

fn logx_alloc_accounting(c: &mut Criterion) {
    assert_allocator_instrumented();
    let mut group = wall_group(c, "log_alloc_accounting");
    let fx = logx_fixture();

    group.throughput(Throughput::Elements(1));
    accounting_bench!(group, "log_alloc_accounting", "emit_noop_sink", {
        emit_once(&fx)
    });

    // disabled 面（G41④）：未注册通道 emit——门面静默零分配形态（纯计时臂
    // 在 infra_observability 的 emit_unregistered_channel，两 face 同形）。
    let unregistered = ChannelRegistry::new();
    accounting_bench!(
        group,
        "log_alloc_accounting",
        "emit_unregistered_channel",
        {
            unregistered.emit(
                Channel::Dns,
                log::Level::Error,
                "bench",
                black_box(fx.line.as_str()),
            )
        }
    );

    let mut sink = seed_filesink();
    accounting_bench!(group, "log_alloc_accounting", "filesink_write_line_128b", {
        std::io::Write::write_all(&mut sink, black_box(fx.line.as_bytes()))
            .expect("filesink write ok");
    });
    drop(sink);

    group.throughput(Throughput::Bytes(fx.with_secret.len() as u64));
    accounting_bench!(
        group,
        "log_alloc_accounting",
        "mask_secrets_8_rules_hit_128b",
        { mask_once(&fx) }
    );

    group.finish();
    let _ = std::fs::remove_dir_all(LOGX_DIR);
}

fn logx_alloc_timing(c: &mut Criterion) {
    let mut group = wall_group(c, "log_alloc_timing");
    let fx = logx_fixture();

    group.throughput(Throughput::Elements(1));
    group.bench_function("emit_noop_sink", |b| b.iter(|| emit_once(&fx)));

    let mut sink = seed_filesink();
    group.bench_function("filesink_write_line_128b", |b| {
        b.iter(|| {
            std::io::Write::write_all(&mut sink, black_box(fx.line.as_bytes()))
                .expect("filesink write ok");
        })
    });
    drop(sink);

    group.throughput(Throughput::Bytes(fx.with_secret.len() as u64));
    group.bench_function("mask_secrets_8_rules_hit_128b", |b| {
        b.iter(|| mask_once(&fx))
    });

    group.finish();
    let _ = std::fs::remove_dir_all(LOGX_DIR);
}

// ---- config 面（G09/G54）同形 workload --------------------------------------

/// n 键平面对象（infra_config 同款夹具）。
fn flat_object(n: usize) -> Value {
    let map: serde_json::Map<String, Value> = (0..n)
        .map(|i| (format!("key_{i}"), json!(i as u64)))
        .collect();
    Value::Object(map)
}

/// depth 层线性链嵌套（infra_config 同款：禁指数扇出）。
fn deep_object(depth: usize) -> Value {
    let mut cur = json!({"leaf": 1u64});
    for _ in 0..depth {
        cur = json!({"a": cur, "b": 1u64});
    }
    cur
}

/// config 臂种子文件在计时区段外写好（热读路径——OS 文件缓存口径）。
fn seed_config_files() -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
    std::fs::create_dir_all(CONFIG_DIR).expect("mkdir bench-config-allocs-276");
    let small_path = Path::new(CONFIG_DIR).join("load-small.json");
    let large_path = Path::new(CONFIG_DIR).join("load-large.json");
    let toml_path = Path::new(CONFIG_DIR).join("load-small.toml");
    ConfigFile::save(&flat_object(512), &small_path).expect("seed small");
    ConfigFile::save(&flat_object(2048), &large_path).expect("seed large");
    save_toml(&flat_object(512), &toml_path).expect("seed toml");
    (small_path, large_path, toml_path)
}

fn merge_deep_once(deep_base: &Value, deep_over: &Value) {
    black_box(
        ConfigFile::<Value>::new()
            .layer(black_box(deep_base.clone()))
            .layer(black_box(deep_over.clone()))
            .load()
            .expect("deep merge ok"),
    );
}

fn load_json_once(path: &Path) {
    black_box(
        ConfigFile::<Value>::new()
            .file_layer(black_box(path))
            .expect("file read ok")
            .load()
            .expect("load ok"),
    );
}

fn load_toml_once(path: &Path) {
    black_box(load_toml::<Value>(black_box(path)).expect("toml load ok"));
}

fn save_json_once(path: &Path) {
    ConfigFile::save(black_box(&flat_object(2048)), path).expect("save ok");
}

fn config_alloc_accounting(c: &mut Criterion) {
    let mut group = wall_group(c, "config_alloc_accounting");
    let (small_path, large_path, toml_path) = seed_config_files();
    let deep_base = deep_object(64);
    let deep_over = deep_object(64);
    let save_path = Path::new(CONFIG_DIR).join("save-large.json");

    group.throughput(Throughput::Elements(2048));
    accounting_bench!(group, "config_alloc_accounting", "merge_deep_8layer_x2", {
        merge_deep_once(&deep_base, &deep_over)
    });
    accounting_bench!(group, "config_alloc_accounting", "load_json_2048keys", {
        load_json_once(&large_path)
    });
    group.throughput(Throughput::Elements(512));
    accounting_bench!(group, "config_alloc_accounting", "load_toml_512keys", {
        load_toml_once(&toml_path)
    });
    accounting_bench!(
        group,
        "config_alloc_accounting",
        "save_json_atomic_2048keys",
        { save_json_once(&save_path) }
    );
    let _ = std::fs::remove_file(&save_path);

    group.finish();
    let _ = std::fs::remove_file(&small_path);
    let _ = std::fs::remove_file(&large_path);
    let _ = std::fs::remove_file(&toml_path);
    let _ = std::fs::remove_dir_all(CONFIG_DIR);
}

fn config_alloc_timing(c: &mut Criterion) {
    let mut group = wall_group(c, "config_alloc_timing");
    let (small_path, large_path, toml_path) = seed_config_files();
    let deep_base = deep_object(64);
    let deep_over = deep_object(64);
    let save_path = Path::new(CONFIG_DIR).join("save-large.json");

    group.throughput(Throughput::Elements(2048));
    group.bench_function("merge_deep_8layer_x2", |b| {
        b.iter(|| merge_deep_once(&deep_base, &deep_over))
    });
    group.bench_function("load_json_2048keys", |b| {
        b.iter(|| load_json_once(&large_path))
    });
    group.throughput(Throughput::Elements(512));
    group.bench_function("load_toml_512keys", |b| {
        b.iter(|| load_toml_once(&toml_path))
    });
    group.bench_function("save_json_atomic_2048keys", |b| {
        b.iter(|| save_json_once(&save_path))
    });
    let _ = std::fs::remove_file(&save_path);

    group.finish();
    let _ = std::fs::remove_file(&small_path);
    let _ = std::fs::remove_file(&large_path);
    let _ = std::fs::remove_file(&toml_path);
    let _ = std::fs::remove_dir_all(CONFIG_DIR);
}

// ---- journal 面（G06/G37，C4 计量）同形 workload ------------------------------

#[derive(Debug, Serialize, Deserialize)]
struct BenchAction {
    id: u64,
    label: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct BenchState {
    seen: u64,
}

/// 夹具行数校验（P-10 行数纪律）：返回 (ok 行数, 错误行数)；文件不可读 =
/// None（视作无效，走重建——夹具可再生成，损坏不 panic）。
fn replay_counts(path: &Path) -> Option<(u64, u64)> {
    let j = JsonlJournal::<BenchAction, BenchState>::open(path, 1).ok()?;
    let replay = j.replay().ok()?;
    let mut ok = 0u64;
    let mut err = 0u64;
    for item in replay {
        if item.is_ok() {
            ok += 1;
        } else {
            err += 1;
        }
    }
    Some((ok, err))
}

/// replay 夹具 seed-if-missing + 行数校验（infra.rs journal 组同款口径：行数
/// 恰符且零错误行才复用，否则重建）。
fn seed_replay_fixture(path: &Path, count: u64, action: &BenchAction) {
    if replay_counts(path) == Some((count, 0)) {
        return;
    }
    let _ = std::fs::remove_file(path);
    let mut j = JsonlJournal::<BenchAction, BenchState>::create(path).expect("seed journal");
    for _ in 0..count {
        j.append_action(action).expect("seed append");
    }
    j.flush().expect("seed flush");
    drop(j);
    assert_eq!(
        replay_counts(path),
        Some((count, 0)),
        "replay fixture 行数校验"
    );
}

fn journal_alloc_accounting(c: &mut Criterion) {
    assert_allocator_instrumented();
    let mut group = wall_group(c, "journal_alloc_accounting");
    std::fs::create_dir_all(JOURNAL_DIR).expect("mkdir bench-journal-allocs-276");
    let small = BenchAction {
        id: 1,
        label: "bench".to_string(),
    };
    let medium = BenchAction {
        id: 3,
        label: "m".repeat(64),
    };
    let large = BenchAction {
        id: 2,
        label: "x".repeat(512),
    };

    // append 计量臂（C4）：同 infra.rs 计时臂 workload 形状（hot 单文件 iter，
    // flush 开关 = 唯一差异变量），allocs/op 批内差分；println 附臂毕文件
    // 字节数（bytes/op = 文件增量 / 总 iters，分析侧换算）。
    for (name, action, flush) in [
        ("append_flush_small_hot", &small, true),
        ("append_flush_medium_hot", &medium, true),
        ("append_flush_large_hot", &large, true),
        ("append_noflush_small_hot", &small, false),
        ("append_noflush_medium_hot", &medium, false),
        ("append_noflush_large_hot", &large, false),
    ] {
        let path = Path::new(JOURNAL_DIR).join(format!("{name}.jsonl"));
        let _ = std::fs::remove_file(&path);
        let mut j = JsonlJournal::<BenchAction, BenchState>::create(&path).expect("create journal");
        group.throughput(Throughput::Elements(1));
        accounting_bench!(group, "journal_alloc_accounting", name, {
            j.append_action(black_box(action)).expect("append ok");
            if flush {
                j.flush().expect("flush ok");
            }
        });
        j.flush().expect("final flush");
        drop(j);
        // bytes/op 的数据源，读不到即失败（0 会让分析侧得出假 bytes/op）。
        let file_bytes = std::fs::metadata(&path)
            .map(|m| m.len())
            .expect("journal file metadata after flush");
        println!("[infra_allocs] journal bytes bench={name} file_bytes={file_bytes}");
        let _ = std::fs::remove_file(&path);
    }

    // replay 计量臂（C4）：peak retained = 批内 allocator 峰值（open+replay
    // 全量消费的驻留峰值）；夹具独立 fixtures/ 子目录缓存复用。
    let fixture_dir = Path::new(JOURNAL_DIR).join("fixtures");
    std::fs::create_dir_all(&fixture_dir).expect("mkdir journal allocs fixtures");
    for count in [1_000u64, 10_000, 100_000] {
        let path = fixture_dir.join(format!("replay-{count}-small.jsonl"));
        seed_replay_fixture(&path, count, &small);
        let arm = format!("replay_{count}_small_records");
        group.throughput(Throughput::Elements(count));
        accounting_bench!(group, "journal_alloc_accounting", arm.as_str(), {
            let j =
                JsonlJournal::<BenchAction, BenchState>::open(black_box(&path), 1).expect("open");
            let replay = j.replay().expect("replay open");
            let mut n = 0u64;
            for item in replay {
                assert!(item.is_ok(), "有效日志不得报错");
                n += 1;
            }
            assert_eq!(n, count);
        });
    }

    // transient 件 per-arm 已清；fixtures/ 缓存保留（跨 invocation 复用）。
    group.finish();
}

criterion_group!(
    benches,
    logx_alloc_accounting,
    logx_alloc_timing,
    config_alloc_accounting,
    config_alloc_timing,
    journal_alloc_accounting,
);
criterion_main!(benches);
