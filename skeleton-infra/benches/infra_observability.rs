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
//!
//! 口径：系统全局分配器（纯计时；与 infra 目标的含计量口径分离）。
//! FileSink 臂刻意小窗（warm 100ms / measure 300ms，128B 行）——机械盘纪律：
//! 把写盘总量钉在 MB 量级。
//!
//! 跑法：`cargo +1.96.0 bench -p udf-skeleton-infra --no-default-features \
//!   --features runtime,log-fs,log,tracing --bench infra_observability`

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use criterion::{Criterion, Throughput, black_box, criterion_group, criterion_main};

use skeleton::{Effect, EffectBuf, Infallible, Reducer, Store as _};
use skeleton_infra::logx::{Channel, ChannelRegistry, ChannelSink, FileSink, mask_secrets};
use skeleton_infra::runtime::SyncStore;
use skeleton_infra::tracingx;

/// 临时件目录（journal bench 同款纪律：crate 构建隔离目录，禁系统 TEMP）。
const DIR: &str = "../../target-iso/bench-logx-256";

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
    std::fs::create_dir_all(DIR).expect("mkdir bench-logx-256");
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

criterion_group!(
    benches,
    observability_audit,
    observability_tracing,
    observability_log,
);
criterion_main!(benches);
