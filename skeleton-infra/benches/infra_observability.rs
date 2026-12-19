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
//! - issue#335 A.4 P2 补形臂（同组）：行大小梯度 512B/1KiB/8KiB 档（G40-3
//!   台账缺口）、fan-out 1/2 档与 t16 锁竞争档（G41-4/G41-6 梯度补全）。仅补
//!   测量形态零新语义；OLD↔NEW 配对口径见
//!   verify/2026-12-19-gaps/g40g41-bench/pairing-prereg.md。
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

use skeleton::{Effect, EffectWriter, Infallible, Reducer, Store as _};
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

    fn reduce(&self, s: &u64, _a: u64, _out: &mut EffectWriter<u64>) -> u64 {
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

/// 持久 worker 发射池（infra.rs cache_contention_persistent 的 pool_run_4_tasks
/// 同构，裸线程——logx 面不依赖 ThreadPool）：N 常驻 worker × start/done 双
/// barrier 逐轮同步，spawn 成本在计时区段外；Drop 放行收尾 join（不悬线程）。
/// t4 臂传 4（G40③ 落盘面 / G41② t4 档）、t16 臂传 16（G41② t16 档，本单
/// 补形）；t1 对照 = emit_noop_sink 单线程臂。
struct WorkerRounds {
    start: Arc<Barrier>,
    done: Arc<Barrier>,
    stop: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
}

impl WorkerRounds {
    fn new(workers: usize, body: Arc<dyn Fn(usize) + Send + Sync>) -> Self {
        let start = Arc::new(Barrier::new(workers + 1));
        let done = Arc::new(Barrier::new(workers + 1));
        let stop = Arc::new(AtomicBool::new(false));
        let handles = (0..workers)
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

    /// 一轮：每个 worker 各执行一次 body（主线程同撞双 barrier 对齐轮边界）。
    fn round(&self) {
        self.start.wait();
        self.done.wait();
    }
}

impl Drop for WorkerRounds {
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
    let rounds_file = WorkerRounds::new(
        4,
        Arc::new({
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
        }),
    );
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
    let rounds_emit = WorkerRounds::new(
        4,
        Arc::new({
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
        }),
    );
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
    // 过滤运行跳过体时不核对告警计数（同 G33 装置闸纪律）。
    let soft_body_ran = std::sync::atomic::AtomicBool::new(false);
    group.bench_function("filesink_soft_fail_steady_128b", |b| {
        soft_body_ran.store(true, std::sync::atomic::Ordering::SeqCst);
        b.iter(|| {
            std::io::Write::write_all(&mut failing, black_box(line128.as_bytes()))
                .expect("软失败面恒 Ok");
        })
    });
    drop(failing);
    let soft_expected = if soft_body_ran.load(std::sync::atomic::Ordering::SeqCst) {
        1
    } else {
        0
    };
    assert_eq!(
        reports.load(Ordering::Relaxed),
        soft_expected,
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

    // ⑧ 行大小梯度补档（G40-3 台账缺口：512B/1KiB 中间档 + 8KiB 端档）：与
    //    filesink_write_line_128b/4kib 同体，仅行大小不同——Bytes 口径直接给
    //    B/s 换算。OLD↔NEW 配对口径见
    //    verify/2026-12-19-gaps/g40g41-bench/pairing-prereg.md（#335 A.4 P2）。
    for (name, row_bytes) in [
        ("filesink_write_line_512b", 512usize),
        ("filesink_write_line_1kib", 1024),
        ("filesink_write_line_8kib", 8192),
    ] {
        let line = "x".repeat(row_bytes);
        let _ = std::fs::remove_dir_all(DIR);
        let mut sink = FileSink::new(DIR).expect("filesink root");
        group.throughput(Throughput::Bytes(line.len() as u64));
        group.bench_function(name, |b| {
            b.iter(|| {
                std::io::Write::write_all(&mut sink, black_box(line.as_bytes()))
                    .expect("filesink write ok");
            })
        });
        drop(sink);
        let _ = std::fs::remove_dir_all(DIR);
    }

    // ⑨ fan-out 梯度 1/2 档（G41① 扇出梯度 1/2/3 的 1/2 档；3 档 = ④）：
    //    槽位填充数 = 每轮 emit 通道数，同形逐通道 emit——Elements 口径 =
    //    每轮 emit 数。
    let fanout_1 = ChannelRegistry::new();
    fanout_1
        .register(Arc::new(NoopSink(Channel::General)))
        .expect("首注恒 Ok");
    group.throughput(Throughput::Elements(1));
    group.bench_function("emit_fanout_1sink", |b| {
        b.iter(|| {
            fanout_1.emit(
                Channel::General,
                log::Level::Info,
                "bench",
                black_box(line128.as_str()),
            );
        })
    });
    let fanout_2 = ChannelRegistry::new();
    for channel in [Channel::General, Channel::Access] {
        fanout_2
            .register(Arc::new(NoopSink(channel)))
            .expect("首注恒 Ok");
    }
    group.throughput(Throughput::Elements(2));
    group.bench_function("emit_fanout_2sink", |b| {
        b.iter(|| {
            for channel in [Channel::General, Channel::Access] {
                fanout_2.emit(
                    channel,
                    log::Level::Info,
                    "bench",
                    black_box(line128.as_str()),
                );
            }
        })
    });

    // ⑩ t16 锁竞争 emit（G41② 线程梯度 t1/t4/t16 的 16 档；t1 对照 =
    //    emit_noop_sink、t4 = ⑤）：16 常驻线程 × 每轮 64 事件 = Elements(1024)。
    //    本机 8C16T——16 worker 即全逻辑核饱和竞争形态（over-subscription 属
    //    竞争臂语义本身）。
    let registry_t16 = Arc::new(ChannelRegistry::new());
    registry_t16
        .register(Arc::new(NoopSink(Channel::General)))
        .expect("首注恒 Ok");
    let rounds_emit16 = WorkerRounds::new(
        16,
        Arc::new({
            let registry = Arc::clone(&registry_t16);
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
        }),
    );
    group.throughput(Throughput::Elements(1024));
    group.bench_function("emit_noop_sink_t16", |b| b.iter(|| rounds_emit16.round()));
    drop(rounds_emit16);

    group.finish();
}

/// G33-D5/D9 补臂（issue#309）：订阅竞争 / 待投递溢出 / 重入 ring-only / 换代次
/// 的订阅态成本，emit 内部成本与 callback user time 分账（blocked 臂量 pending
/// 入队路径，fast 臂量 emit 全周期）。组内配对：pending_window_64 ↔ pending_
/// overflow_1025（有界窗 vs 溢出路径）、reentrant_ring_only ↔ 现有
/// audit_on_one_subscriber（+一次重入抑制）、replace_generation ↔ unsubscribed
/// 装槽成本、parallel_emit ↔ audit_on_one_subscriber（并发串行化成本）。
/// 至少 10 组配对：与 observability_audit 既有四臂合并计数。
fn observability_audit_g33(c: &mut Criterion) {
    let mut group = c.benchmark_group("observability_audit_g33");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));
    group.throughput(Throughput::Elements(1));

    // ① 回调在途窗口：64 件并发 emit 全部进待投递 FIFO（无溢出路径；callback
    //    user time 被阻塞在窗口线程外，此处量 sender 纯准入 + pending 入队）。
    // ② 同窗 1025 件：第 1025 件起走溢出丢最旧（drop+计数路径）。
    for (name, n) in [
        ("g33_pending_window_64", 64usize),
        ("g33_pending_overflow_1025", 1025),
    ] {
        let store = std::sync::Arc::new(SyncStore::new(Hit, NullFx));
        warm(&store);
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let window_open = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let window_open_cb = std::sync::Arc::clone(&window_open);
        let _ticket = store.subscribe_events(1024, move |_| {
            entered_tx.send(()).expect("entered channel");
            if window_open_cb.swap(false, Ordering::SeqCst) {
                release_rx.recv().expect("window released");
            }
        });
        let window_store = std::sync::Arc::clone(&store);
        let window = std::thread::spawn(move || window_store.dispatch(0u64));
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("callback entered (window open)");
        let sender = store.sender();
        let drops_before = store.audit_delivery_drops();
        // 过滤运行（cargo bench -- <filter>）会跳过 bench 体，闸只在体真跑过时核对 n。
        let g33_body_ran = std::sync::atomic::AtomicBool::new(false);
        group.bench_function(name, |b| {
            g33_body_ran.store(true, std::sync::atomic::Ordering::SeqCst);
            b.iter(|| {
                for _ in 0..n {
                    assert!(sender.dispatch(black_box(0)), "windowed admission ok");
                }
            })
        });
        release_tx.send(()).expect("release window");
        window.join().expect("window emitter joined");
        let drained =
            (store.take_events().len() as u64) + store.audit_delivery_drops() - drops_before;
        drop(_ticket);
        let expected = if g33_body_ran.load(std::sync::atomic::Ordering::SeqCst) {
            n as u64
        } else {
            0
        };
        assert!(
            drained >= expected,
            "装置闸：{n} 件要么补投要么计丢弃（实测 {drained}）"
        );
        store.close();
    }

    // ③ 重入 ring-only：回调闭包经 Weak 升级后 sender 重入一件（只录环不递归）
    //    ——与既有 audit_on_one_subscriber（同拍 2 事件 2 回调）对照，差值 =
    //    重入抑制 + 额外录环成本。装置形态同 tests/audit_dispatch_delivery.rs。
    let reent = std::sync::Arc::new(SyncStore::new(Hit, NullFx));
    warm(&reent);
    let weak = std::sync::Arc::downgrade(&reent);
    let once = std::sync::atomic::AtomicBool::new(false);
    let _ticket4 = reent.subscribe_events(1024, move |_e| {
        if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
            if let Some(st) = weak.upgrade() {
                let _ = st.sender().dispatch(1u64);
            }
        }
    });
    group.bench_function("g33_reentrant_ring_only", |b| {
        b.iter(|| reent.dispatch(black_box(0)))
    });
    drop(_ticket4);
    reent.close();

    // ④ 换代次：每 iter 一次订阅替换（装槽 + 派发状态换代 + 旧整槽锁外析构）。
    let replace = SyncStore::new(Hit, NullFx);
    warm(&replace);
    group.bench_function("g33_replace_generation", |b| {
        b.iter(|| {
            let _t = replace.subscribe_events(64, |_| {});
        })
    });
    replace.close();

    // ⑤ 并行 emit（4 线程订阅态并发）：barrier 逐轮同步（cache_contention
    //    persistent 同形——裸线程，spawn 成本在计时区段外）。
    let par = std::sync::Arc::new(SyncStore::new(Hit, NullFx));
    warm(&par);
    let seen = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let counter = std::sync::Arc::clone(&seen);
    let _ticket5 = par.subscribe_events(4096, move |_| {
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    });
    const PAR_N: usize = 4;
    const PAR_ROUNDS: u64 = 64;
    group.throughput(Throughput::Elements(PAR_ROUNDS));
    group.bench_function("g33_parallel_emit_4t", |b| {
        b.iter(|| {
            let start = std::sync::Arc::new(std::sync::Barrier::new(PAR_N + 1));
            let done = std::sync::Arc::new(std::sync::Barrier::new(PAR_N + 1));
            let mut handles = Vec::with_capacity(PAR_N);
            for _ in 0..PAR_N {
                let st = std::sync::Arc::clone(&par);
                let start = std::sync::Arc::clone(&start);
                let done = std::sync::Arc::clone(&done);
                handles.push(std::thread::spawn(move || {
                    start.wait();
                    for _ in 0..PAR_ROUNDS {
                        st.dispatch(0u64);
                    }
                    done.wait();
                }));
            }
            start.wait();
            done.wait();
            for h in handles {
                h.join().expect("parallel emitter joined");
            }
        })
    });
    drop(_ticket5);
    par.close();

    group.finish();
}
/// G42 各臂复用的 sink fmt 层（宏内联展开保具体类型——`impl Trait` 返回会丢
/// 失泛型 `Layer<S>` impl，二次 `.with` 堆叠炸 E0277）：io::sink 丢弃写（隔离
/// 格式化成本与真实 IO，同 observability_tracing ② 口径）、ANSI 关、显式级别
/// 滤波（INFO=全收 / WARN=全滤；LevelFilter 自身实现 Filter，走 Layer trait 的
/// with_filter——fmt::Layer 无 with_max_level，那在 SubscriberBuilder 上）。
macro_rules! g42_sink_fmt_layer {
    ($max:expr) => {
        tracing_subscriber::fmt::layer()
            .with_writer(std::io::sink)
            .with_ansi(false)
            .with_filter($max)
    };
}

/// G42 subscriber 成本隔离补臂（issue#318）：bridge 事件经 tracing 订阅者侧的
/// 成本梯度。桥事件恒 target `skeleton::audit` / INFO 级（tracingx::emit），
/// 层级「部分滤」对该均匀事件流不可表达 ⇒ 部分滤臂用宿主侧 filter_fn 半采样
/// （#318 验收「filter/sampling 属宿主责任」）；全滤臂用 WARN 级闸（INFO 全拒，
/// 拒绝点在订阅者滤波边界）。组内配对 ≥10 组：与 observability_tracing 既有
/// 两臂及 observability_audit 四臂合并计数——①bridge_no_subscriber↔
/// g42_filter_all_rejected（滤波短路 vs 兴趣缓存早退）②g42_filter_all_rejected↔
/// g42_fmt_subscribers_1（格式化启用全成本）③sub_1↔sub_2 ④sub_2↔sub_4（订阅者
/// 倍增线性度）⑤sub_1↔bridge_sink_subscriber（with_default 线程局部 vs 全局装订
/// 同构交叉验证）⑥sub_1↔audit_on_one_subscriber（tracing 订阅者 vs 原生回调
/// 订阅者）⑦sub_4↔g42_filter_sample_half（全收 vs 半收）⑧g42_filter_sample_half↔
/// sub_1 ⑨g42_filter_all_rejected↔audit_off_dispatch ⑩bridge_no_subscriber↔
/// bridge_sink_subscriber（既有两臂首尾对）。
/// 装订口径：每臂 with_default 线程局部装订——subscriber 栈在 bench_function
/// 闭包内构建（b.iter 计时区段外），闭包体 FnMut 兼容（栈按值进 with_default，
/// 不跨调用捕获）；全局装订已被 observability_tracing ② 占用（set_global_default
/// 每进程一次）；采样半滤计数器跨迭代累计属采样语义本身（有状态采样）。
fn observability_tracing_g42(c: &mut Criterion) {
    use tracing_subscriber::prelude::*;

    let mut group = c.benchmark_group("observability_tracing_g42");
    group.sample_size(20);
    group.warm_up_time(Duration::from_millis(300));
    group.measurement_time(Duration::from_secs(1));
    group.throughput(Throughput::Elements(1));

    let info = tracing_subscriber::filter::LevelFilter::INFO;

    // ① 1 fmt 订阅者（全收 INFO）：格式化 + sink 写出各一次。
    let s1 = SyncStore::new(Hit, NullFx);
    warm(&s1);
    let _b1 = tracingx::bridge_events_to_tracing(&s1, 1024);
    group.bench_function("g42_fmt_subscribers_1", |b| {
        let stack = tracing_subscriber::Registry::default().with(g42_sink_fmt_layer!(info));
        tracing::subscriber::with_default(stack, || b.iter(|| s1.dispatch(black_box(0))))
    });
    drop(_b1);
    s1.close();

    // ② 2 fmt 订阅者：同一事件格式化两次（订阅者倍增成本）。
    let s2 = SyncStore::new(Hit, NullFx);
    warm(&s2);
    let _b2 = tracingx::bridge_events_to_tracing(&s2, 1024);
    group.bench_function("g42_fmt_subscribers_2", |b| {
        let stack = tracing_subscriber::Registry::default()
            .with(g42_sink_fmt_layer!(info))
            .with(g42_sink_fmt_layer!(info));
        tracing::subscriber::with_default(stack, || b.iter(|| s2.dispatch(black_box(0))))
    });
    drop(_b2);
    s2.close();

    // ③ 4 fmt 订阅者：格式化四次（梯度第三档）。
    let s4 = SyncStore::new(Hit, NullFx);
    warm(&s4);
    let _b4 = tracingx::bridge_events_to_tracing(&s4, 1024);
    group.bench_function("g42_fmt_subscribers_4", |b| {
        let stack = tracing_subscriber::Registry::default()
            .with(g42_sink_fmt_layer!(info))
            .with(g42_sink_fmt_layer!(info))
            .with(g42_sink_fmt_layer!(info))
            .with(g42_sink_fmt_layer!(info));
        tracing::subscriber::with_default(stack, || b.iter(|| s4.dispatch(black_box(0))))
    });
    drop(_b4);
    s4.close();

    // ④ 全滤：fmt 层级别上限 WARN（桥事件恒 INFO ⇒ 100% 在格式化前被宿主滤波
    //    拒绝）。与 ① 对照 = 格式化启用全成本；与 bridge_no_subscriber 对照 =
    //    滤波短路 vs 兴趣缓存早退。
    let sf = SyncStore::new(Hit, NullFx);
    warm(&sf);
    let _bf = tracingx::bridge_events_to_tracing(&sf, 1024);
    group.bench_function("g42_filter_all_rejected", |b| {
        let stack = tracing_subscriber::Registry::default().with(g42_sink_fmt_layer!(
            tracing_subscriber::filter::LevelFilter::WARN
        ));
        tracing::subscriber::with_default(stack, || b.iter(|| sf.dispatch(black_box(0))))
    });
    drop(_bf);
    sf.close();

    // ⑤ 部分滤（半采样）：宿主 filter_fn 每 enabled() 计数、偶数放行——每
    //    dispatch 2 事件（Enqueued+Reduced）恰 1 事件格式化。与 ① 对照 =
    //    格式化只付被放行事件（滤波先于格式化的部分收口径）。计数器在闭包内
    //    构建（每臂从零计数）。
    let sp = SyncStore::new(Hit, NullFx);
    warm(&sp);
    let _bp = tracingx::bridge_events_to_tracing(&sp, 1024);
    group.bench_function("g42_filter_sample_half", |b| {
        let half = Arc::new(AtomicU64::new(0));
        let half_state = Arc::clone(&half);
        let sample = tracing_subscriber::filter::filter_fn(move |_meta| {
            half_state.fetch_add(1, Ordering::Relaxed).is_multiple_of(2)
        });
        let stack = tracing_subscriber::Registry::default()
            .with(g42_sink_fmt_layer!(info).with_filter(sample));
        tracing::subscriber::with_default(stack, || b.iter(|| sp.dispatch(black_box(0))))
    });
    drop(_bp);
    sp.close();

    group.finish();
}

criterion_group!(
    benches,
    observability_audit,
    observability_audit_g33,
    observability_tracing,
    observability_tracing_g42,
    observability_log,
    observability_log_g40_g41,
);
criterion_main!(benches);
