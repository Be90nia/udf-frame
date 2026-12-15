//! infra_observability bench：Audit / Tracing / Logging 面（issue#256）。
//!
//! 独立 [[bench]] target——log-fs/log/tracing 不在 infra 目标的
//! required-features 并集内，单开目标避免扩大既有七 feature 正典面。
//! required-features = ["runtime", "log-fs", "log", "tracing"]（Cargo.toml
//! [[bench]] 段声明）。
//!
//! 覆盖（issue#256 observability 域缺口）：
//! - Audit：关/开（事件订阅回调）、历史环 take 排空、环饱和（cap < 事件数）。
//! - Tracing：桥接（无订阅者 = 兴趣缓存早退）vs 有订阅者（fmt 格式化 +
//!   sink 写出，writer = io::sink 丢弃——隔离格式化成本与真实 IO）。
//! - Logging：未注册通道静默 / 级别过滤 / no-op sink 写出 / 饱和丢弃 sink /
//!   FileSink 真实文件行（128B，小窗口限 IO 总量）/ mask_secrets 透传与命中。
//! - issue#276 P0-A G40/G41 补臂（observability_log_g40_g41 组）：4KiB 行档 /
//!   持续满载吞吐 / 128B t4 emit 落盘面 / 3-sink 满扇出（registry 恒 3 槽，
//!   4-sink 已裁 N/A）/ t4 锁竞争 emit / 递归失败屏障稳态 / 换日保留清理。
//!   N/A 如实报：flush/sync 轴（logx 无 sync 维，PM 裁决，同形已由 G06 journal
//!   承载）；结构化脱敏嵌套字段/错误链（mask_secrets 仅平线 API，无结构化层）。
//!
//! 口径：系统全局分配器（纯计时；与 infra 目标的含计量口径分离）。
//! FileSink 臂刻意小窗（warm 100ms / measure 300ms，128B 行）——机械盘纪律：
//! 把写盘总量钉在 MB 量级。
//!
//! 跑法：`cargo +1.96.0 bench -p udf-skeleton-infra --no-default-features \
//!   --features runtime,log-fs,log,tracing --bench infra_observability`

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::time::{Duration, Instant};

use criterion::{Criterion, Throughput, black_box, criterion_group, criterion_main};

use skeleton::{Effect, EffectBuf, Infallible, Reducer, Store as _};
use skeleton_infra::logx::{
    Channel, ChannelRegistry, ChannelSink, FileSink, FileSinkWriter, RetentionPolicy,
    SoftFailureReporter, mask_secrets,
};
use skeleton_infra::runtime::SyncStore;
use skeleton_infra::tracingx;

/// 临时件目录（journal bench 同款纪律：crate 构建隔离目录，禁系统 TEMP）。
const DIR: &str = "../../target-iso/bench-logx-256";
/// issue#276 新增臂的隔离目录（互不相交，防并行 filtered run 互踩）。
const ROT_DIR: &str = "../../target-iso/bench-logx-276-rotation";
const SOFT_DIR: &str = "../../target-iso/bench-logx-276-softfail";
const T4_DIR: &str = "../../target-iso/bench-logx-276-t4";
/// rotation 臂种子过期每日文件数（换日保留清理的扫描/删除负载档）。
const ROTATION_STALE: u64 = 64;

// ---- 最小 store 装置（u64 命中域，零效果）----------------------------------

struct Hit;

impl Reducer for Hit {
    type State = u64;
    type Action = u64;
    type Op = Infallible;

    fn initial(&self) -> u64 {
        0
    }

    fn reduce(&self, s: &u64, _a: u64, _out: &mut EffectBuf<u64>) -> u64 {
        s + 1
    }
}

struct NullFx;

impl skeleton::EffectRuntime<u64, Infallible> for NullFx {
    fn run(&mut self, _effect: Effect<u64, Infallible>, _back: &skeleton::ActionSender<u64>) {}
}

fn warm(store: &SyncStore<u64, u64>) {
    for _ in 0..1_000u64 {
        store.dispatch(0);
        if store.pending_actions() == 0 {
            break;
        }
    }
}

// ---- Audit 面 ---------------------------------------------------------------

fn observability_audit(c: &mut Criterion) {
    let mut group = c.benchmark_group("observability_audit");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));
    group.throughput(Throughput::Elements(1));

    // ① 关闭基线：无事件订阅 ⇒ 每 emit 点一次 gate load 即返（零开销形态）。
    let off = SyncStore::new(Hit, NullFx);
    warm(&off);
    group.bench_function("audit_off_dispatch", |b| {
        b.iter(|| off.dispatch(black_box(0)))
    });
    off.close();

    // ② 开（1 订阅回调）：串行派发回调逐事件到达（计数的消费方形态）。
    let on = SyncStore::new(Hit, NullFx);
    warm(&on);
    let seen = Arc::new(AtomicU64::new(0));
    let counter = Arc::clone(&seen);
    let _ticket = on.subscribe_events(1024, move |_event| {
        counter.fetch_add(1, Ordering::Relaxed);
    });
    group.bench_function("audit_on_one_subscriber", |b| {
        b.iter(|| on.dispatch(black_box(0)))
    });
    drop(_ticket);
    on.close();

    // ③ 历史环排空：256 拍全部入环后 take_events 一次取走（取证读侧形态）。
    //    零效果拍恒 2 事件/拍（Enqueued+Reduced；Notified 需快照订阅者，本
    //    装置无）——cap 4096 远大于事件总量，全量保留。
    let take = SyncStore::new(Hit, NullFx);
    warm(&take);
    let noop_seen = Arc::new(AtomicU64::new(0));
    let noop = Arc::clone(&noop_seen);
    let _ticket2 = take.subscribe_events(4096, move |_e| {
        noop.fetch_add(1, Ordering::Relaxed);
    });
    group.throughput(Throughput::Elements(256));
    group.bench_function("audit_take_history_256", |b| {
        b.iter(|| {
            for _ in 0..256u64 {
                take.dispatch(0);
            }
            let drained = take.take_events().len();
            assert_eq!(
                drained, 512,
                "环容量 ≥ 事件数 ⇒ 全量取走（装置闸：2 事件/拍）"
            );
        })
    });
    drop(_ticket2);
    take.close();

    // ④ 环饱和：cap 64 < 每轮 256 拍 ⇒ 环只留最新 64 条（取证侧丢弃形态；
    //    回调仍逐事件串行到达，丢弃只发生在历史环）。
    let sat = SyncStore::new(Hit, NullFx);
    warm(&sat);
    let sat_seen = Arc::new(AtomicU64::new(0));
    let sat_counter = Arc::clone(&sat_seen);
    let _ticket3 = sat.subscribe_events(64, move |_e| {
        sat_counter.fetch_add(1, Ordering::Relaxed);
    });
    group.throughput(Throughput::Elements(256));
    group.bench_function("audit_ring_saturated_take_64", |b| {
        b.iter(|| {
            for _ in 0..256u64 {
                sat.dispatch(0);
            }
            let drained = sat.take_events().len();
            assert_eq!(drained, 64, "环饱和 ⇒ 只留最新 cap 条（装置闸）");
        })
    });
    drop(_ticket3);
    sat.close();

    group.finish();
}

// ---- Tracing 面 -------------------------------------------------------------

fn observability_tracing(c: &mut Criterion) {
    let mut group = c.benchmark_group("observability_tracing");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));
    group.throughput(Throughput::Elements(1));

    // ① 桥接 + 无全局订阅者：tracing::event! 经兴趣缓存早退（禁用形态）。
    let bridge_off = SyncStore::new(Hit, NullFx);
    warm(&bridge_off);
    let _ticket = tracingx::bridge_events_to_tracing(&bridge_off, 1024);
    group.bench_function("bridge_no_subscriber", |b| {
        b.iter(|| bridge_off.dispatch(black_box(0)))
    });
    drop(_ticket);
    bridge_off.close();

    // ② 桥接 + fmt 订阅者（writer = io::sink）：格式化+分发成本进读数，
    //    真实 IO 不进（with_default 线程局部装订，每迭代含装订切换成本）。
    let bridge_on = SyncStore::new(Hit, NullFx);
    warm(&bridge_on);
    let _ticket2 = tracingx::bridge_events_to_tracing(&bridge_on, 1024);
    let subscriber = tracing_subscriber::fmt()
        .with_writer(std::io::sink)
        .finish();
    // 全局装订一次性完成（本组最后一臂，不再影响前臂读数——arm 依序完整跑完）。
    tracing::subscriber::set_global_default(subscriber).expect("set subscriber");
    group.bench_function("bridge_sink_subscriber", |b| {
        b.iter(|| bridge_on.dispatch(black_box(0)))
    });
    drop(_ticket2);
    bridge_on.close();

    group.finish();
}

// ---- Logging 面 -------------------------------------------------------------

/// no-op sink（写出路径零 IO——隔离 registry 分发与 sink 本体）。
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

/// 饱和 sink：恒「队列满」丢弃形态（write 只计数不写——过载丢弃路径）。
struct OverloadedSink(Channel, AtomicU64);

impl ChannelSink for OverloadedSink {
    fn channel(&self) -> Channel {
        self.0
    }
    fn level(&self) -> log::LevelFilter {
        log::LevelFilter::Trace
    }
    fn write(&self, _level: log::Level, _target: &str, _message: &str) {
        self.1.fetch_add(1, Ordering::Relaxed);
    }
    fn dropped_lines(&self) -> u64 {
        self.1.load(Ordering::Relaxed)
    }
}

fn observability_log(c: &mut Criterion) {
    let mut group = c.benchmark_group("observability_log");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(100));
    group.measurement_time(Duration::from_millis(300));
    let line = "x".repeat(128);

    // ① 未注册通道：emit 槽位 None 即静默（默认态）。
    let registry = ChannelRegistry::new();
    group.throughput(Throughput::Elements(1));
    group.bench_function("emit_unregistered_channel", |b| {
        b.iter(|| {
            registry.emit(
                Channel::Dns,
                log::Level::Error,
                "bench",
                black_box(line.as_str()),
            )
        })
    });

    // ② 级别过滤：通道槽位级别 Info，事件 Debug ⇒ registry 原子比较即滤。
    let filtered = ChannelRegistry::new();
    filtered
        .register(Arc::new(NoopSink(Channel::General)))
        .expect("首注恒 Ok");
    filtered.set_level(Channel::General, log::LevelFilter::Info);
    group.bench_function("emit_filtered_debug", |b| {
        b.iter(|| {
            filtered.emit(
                Channel::General,
                log::Level::Debug,
                "bench",
                black_box(line.as_str()),
            )
        })
    });

    // ③ no-op sink 写出：过滤放行 + 掩码表克隆 + sink write（零 IO 本体）。
    group.bench_function("emit_noop_sink", |b| {
        b.iter(|| {
            filtered.emit(
                Channel::General,
                log::Level::Info,
                "bench",
                black_box(line.as_str()),
            )
        })
    });

    // ④ 饱和 sink：sink 自行丢弃（过载形态；registry 面④同③、丢弃在 sink）。
    let saturated = ChannelRegistry::new();
    saturated
        .register(Arc::new(OverloadedSink(Channel::Access, AtomicU64::new(0))))
        .expect("首注恒 Ok");
    group.bench_function("emit_sink_overloaded", |b| {
        b.iter(|| {
            saturated.emit(
                Channel::Access,
                log::Level::Info,
                "bench",
                black_box(line.as_str()),
            )
        })
    });

    // ⑤ mask_secrets：空表透传（零分配预编译表路径）vs 8 密钥命中替换。
    group.throughput(Throughput::Bytes(line.len() as u64));
    group.bench_function("mask_secrets_passthrough_128b", |b| {
        b.iter(|| mask_secrets(black_box(line.as_str()), &[]))
    });
    let secrets: Vec<String> = (0..8).map(|i| format!("sec{i}")).collect();
    let secret_refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
    let with_secret = format!("payload {} tail", secrets[3]);
    group.bench_function("mask_secrets_8_rules_hit_128b", |b| {
        b.iter(|| mask_secrets(black_box(with_secret.as_str()), &secret_refs))
    });

    // ⑥ FileSink 真实文件行（128B）：write_all 即写即 flush（行提交口径）。
    //    小窗纪律：warm 100ms + measure 300ms × 128B ≈ MB 级写盘总量封顶。
    //    根由 FileSink::new 自建（0700）——禁 create_dir_all 预建 0755（unix CI 必红）。
    let mut sink = FileSink::new(DIR).expect("filesink root");
    group.throughput(Throughput::Elements(1));
    group.bench_function("filesink_write_line_128b", |b| {
        b.iter(|| {
            std::io::Write::write_all(&mut sink, black_box(line.as_bytes()))
                .expect("filesink write ok");
        })
    });
    drop(sink);
    let _ = std::fs::remove_dir_all(DIR);

    group.finish();
}

// ---- Logging 面（issue#276 P0-A G40/G41 补臂）--------------------------------

/// 计数 reporter（SoftFailureReporter 注入面）：只计数、不输出（契约：no-panic/
/// 不阻塞）。供软失败稳态臂钉「告警恰一次」。
#[derive(Debug)]
struct CountingReporter(Arc<AtomicU64>);

impl SoftFailureReporter for CountingReporter {
    fn report(&self, _message: &str) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// 持久 t4 发射池（infra.rs cache_contention_persistent 的 pool_run_4_tasks
/// 同构，裸线程——logx 面不依赖 ThreadPool）：4 常驻 worker × start/done 双
/// barrier 逐轮同步，spawn 成本在计时区段外；Drop 放行收尾 join（不悬线程）。
struct T4Rounds {
    start: Arc<Barrier>,
    done: Arc<Barrier>,
    stop: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
}

impl T4Rounds {
    fn new(body: Arc<dyn Fn(usize) + Send + Sync>) -> Self {
        let start = Arc::new(Barrier::new(5));
        let done = Arc::new(Barrier::new(5));
        let stop = Arc::new(AtomicBool::new(false));
        let handles = (0..4)
            .map(|t| {
                let (start, done, stop, body) = (
                    Arc::clone(&start),
                    Arc::clone(&done),
                    Arc::clone(&stop),
                    Arc::clone(&body),
                );
                std::thread::spawn(move || {
                    loop {
                        start.wait();
                        if stop.load(Ordering::Acquire) {
                            done.wait();
                            break;
                        }
                        body(t);
                        done.wait();
                    }
                })
            })
            .collect();
        Self {
            start,
            done,
            stop,
            handles,
        }
    }

    /// 一轮：4 worker 各执行一次 body（主线程同撞双 barrier 对齐轮边界）。
    fn round(&self) {
        self.start.wait();
        self.done.wait();
    }
}

impl Drop for T4Rounds {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.start.wait();
        self.done.wait();
        for handle in self.handles.drain(..) {
            handle.join().expect("t4 worker join");
        }
    }
}

/// rotation 种子根：显式 0700（unix）——FileSink::new 对既有根拒绝 group/other
/// 位（#180），禁走 create_dir_all 默认 0755（CI unix 上必红）。
fn seed_rotation_root(root: &std::path::Path, stale: u64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(root)
            .expect("mkdir rotation root");
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(root).expect("mkdir rotation root");
    }
    for i in 0..stale {
        // 日期段取远早于任何运行日的定宽日期——log_file_date 只验形状。
        std::fs::write(
            root.join(format!("log-2020-01-{i:02}.log")),
            b"stale line\n",
        )
        .expect("seed stale daily file");
    }
}

fn observability_log_g40_g41(c: &mut Criterion) {
    let mut group = c.benchmark_group("observability_log");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(100));
    group.measurement_time(Duration::from_millis(300));
    let line128 = "x".repeat(128);
    let line4k = "x".repeat(4096);

    // ① 4KiB 行档（G40 行大小轴另一端；与 filesink_write_line_128b 同体，仅行
    //    大小不同——Bytes 口径直接给 B/s 换算）。FileSink::new 自建根（0700）。
    let _ = std::fs::remove_dir_all(DIR);
    let mut sink4k = FileSink::new(DIR).expect("filesink root");
    group.throughput(Throughput::Bytes(line4k.len() as u64));
    group.bench_function("filesink_write_line_4kib", |b| {
        b.iter(|| {
            std::io::Write::write_all(&mut sink4k, black_box(line4k.as_bytes()))
                .expect("filesink write ok");
        })
    });
    drop(sink4k);
    let _ = std::fs::remove_dir_all(DIR);

    // ② 持续满载吞吐（G40②）：满载窗内持续 emit——每轮 64 行全走 sink 自弃
    //    路径（相对 emit_sink_overloaded 的单点形态），Bytes 口径给饱和吞吐。
    let saturated = ChannelRegistry::new();
    saturated
        .register(Arc::new(OverloadedSink(Channel::Access, AtomicU64::new(0))))
        .expect("首注恒 Ok");
    group.throughput(Throughput::Bytes(64 * line128.len() as u64));
    group.bench_function("emit_sink_overloaded_sustained_8k", |b| {
        b.iter(|| {
            for _ in 0..64 {
                saturated.emit(
                    Channel::Access,
                    log::Level::Info,
                    "bench",
                    black_box(line128.as_str()),
                );
            }
        })
    });

    // ③ t4 emit 落盘面（G40③）：4 常驻线程 × 每轮各 64 个 128B 事件，经
    //    FileSinkWriter 事件壳并行提交（产品并发路径：同一 sink 内部锁串行；
    //    逐行 write_all + flush 是文档合法用法）。
    let sink_t4 = Arc::new(FileSink::new(T4_DIR).expect("filesink t4 root"));
    let rounds_file = T4Rounds::new(Arc::new({
        let sink = Arc::clone(&sink_t4);
        let line = line128.clone();
        move |_t| {
            for _ in 0..64 {
                let mut writer = FileSinkWriter::new(Arc::clone(&sink));
                std::io::Write::write_all(&mut writer, black_box(line.as_bytes()))
                    .expect("filesink writer write ok");
                std::io::Write::flush(&mut writer).expect("filesink writer flush ok");
            }
        }
    }));
    group.throughput(Throughput::Elements(256));
    group.bench_function("filesink_write_line_128b_t4", |b| {
        b.iter(|| rounds_file.round())
    });
    drop(rounds_file);
    drop(sink_t4);
    let _ = std::fs::remove_dir_all(T4_DIR);

    // ④ 3-sink 满扇出近似（G41①；PM 裁决：4-sink N/A——registry 恒 3 槽）：
    //    三通道各挂 sink（槽位全满），每轮逐通道 emit = 全扇出稳态面。
    let full = ChannelRegistry::new();
    for channel in [Channel::General, Channel::Access, Channel::Dns] {
        full.register(Arc::new(NoopSink(channel)))
            .expect("首注恒 Ok");
    }
    group.throughput(Throughput::Elements(3));
    group.bench_function("emit_full_fanout_3sinks", |b| {
        b.iter(|| {
            for channel in [Channel::General, Channel::Access, Channel::Dns] {
                full.emit(
                    channel,
                    log::Level::Info,
                    "bench",
                    black_box(line128.as_str()),
                );
            }
        })
    });

    // ⑤ t4 锁竞争 emit（G41②）：4 常驻线程同通道 emit——slot 读锁 + 掩码表
    //    Arc 克隆 + 原子级别比较的并发面（t1 对照 = emit_noop_sink）。
    let registry_t4 = Arc::new(ChannelRegistry::new());
    registry_t4
        .register(Arc::new(NoopSink(Channel::General)))
        .expect("首注恒 Ok");
    let rounds_emit = T4Rounds::new(Arc::new({
        let registry = Arc::clone(&registry_t4);
        let line = line128.clone();
        move |_t| {
            for _ in 0..64 {
                registry.emit(
                    Channel::General,
                    log::Level::Info,
                    "bench",
                    black_box(line.as_str()),
                );
            }
        }
    }));
    group.throughput(Throughput::Elements(256));
    group.bench_function("emit_noop_sink_t4", |b| b.iter(|| rounds_emit.round()));
    drop(rounds_emit);

    // ⑥ 递归失败屏障稳态（G41③）：当日落点被同名目录顶替 ⇒ 打开恒失败；
    //    软失败契约逐行计数、reporter 至多一次告警（#252 递归屏障闸）。稳态
    //    成本 = 状态锁 + 打开重试失败 + 丢弃计数，不再触 reporter（装置闸断言
    //    告警恰一次）。
    let reports = Arc::new(AtomicU64::new(0));
    let mut probe = FileSink::new(SOFT_DIR).expect("filesink softfail probe root");
    std::io::Write::write_all(&mut probe, b"probe\n").expect("probe write");
    drop(probe);
    // 用探针行换当日每日文件名（时钟缝未开放，禁自行拼日期）。
    let soft_root = std::path::Path::new(SOFT_DIR);
    let today_name = {
        let mut found = None;
        for entry in std::fs::read_dir(soft_root).expect("read softfail root") {
            let Ok(entry) = entry else { continue };
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if name.starts_with("log-") && name.ends_with(".log") && !name.contains("recovery") {
                found = Some(name.to_string());
                break;
            }
        }
        found.expect("probe 行应产出当日每日文件")
    };
    std::fs::remove_file(soft_root.join(&today_name)).expect("remove probe daily file");
    std::fs::create_dir(soft_root.join(&today_name)).expect("shadow daily file as dir");
    let mut failing =
        FileSink::with_reporter(SOFT_DIR, Arc::new(CountingReporter(Arc::clone(&reports))))
            .expect("filesink softfail root");
    group.throughput(Throughput::Elements(1));
    group.bench_function("filesink_soft_fail_steady_128b", |b| {
        b.iter(|| {
            std::io::Write::write_all(&mut failing, black_box(line128.as_bytes()))
                .expect("软失败面恒 Ok");
        })
    });
    drop(failing);
    assert_eq!(
        reports.load(Ordering::Relaxed),
        1,
        "软失败告警闸应恰好触发一次（#252 递归屏障）"
    );
    let _ = std::fs::remove_dir_all(SOFT_DIR);

    // ⑦ rotation/retention（G40⑤）：换日打开新文件触发保留清理（含进程首次
    //    落盘，同一路径）——每轮先 untimed 重种 64 个过期每日文件，计时区段 =
    //    打开 + 保留清理 + 写一行。时钟缝未开放（换日判定源 SystemTime::now，
    //    无注入点，src/ 本单禁触；换日比较本身是锁内一次 i64 比较），臂测
    //    打开+清理主导成本。逐轮重种使「有可删文件」恒为真。
    let rotation_root = std::path::Path::new(ROT_DIR);
    group.bench_function("filesink_rotation_retention_64stale", |b| {
        b.iter_custom(|iters| {
            let mut total = Duration::ZERO;
            for _ in 0..iters {
                let _ = std::fs::remove_dir_all(rotation_root);
                seed_rotation_root(rotation_root, ROTATION_STALE);
                let mut sink = FileSink::new(rotation_root)
                    .expect("filesink rotation root")
                    .with_retention(RetentionPolicy::new().max_age(Duration::from_secs(86_400)));
                let t0 = Instant::now();
                std::io::Write::write_all(&mut sink, black_box(line128.as_bytes()))
                    .expect("rotation write ok");
                total += t0.elapsed();
                assert_eq!(
                    sink.pruned_files(),
                    ROTATION_STALE,
                    "装置闸：64 个过期每日文件应被换日保留清理全删"
                );
            }
            total
        })
    });
    let _ = std::fs::remove_dir_all(ROT_DIR);

    group.finish();
}

criterion_group!(
    benches,
    observability_audit,
    observability_tracing,
    observability_log,
    observability_log_g40_g41,
);
criterion_main!(benches);
