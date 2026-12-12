//! #252 D-252-6：disabled/enabled 两路的分配计数与延迟面。
//!
//! 判据（确定性断言，非性能阈值——阈值判红必随机红，延迟只打印）：
//! - **disabled 路径零分配**：级别过滤（低于通道槽位级）与未注册通道在
//!   registry 即拦截——事件根本不到 sink，全程零堆分配（含零 `String` 合成、
//!   零 `Vec` 收集）；
//! - **enabled 路径**：空掩码表=扇出零分配（既有契约）；配置掩码=每事件
//!   恰一次输出分配（既有 #176 契约），两态都随迭代次数线性、不随消息
//!   长度额外增长。
//!
//! 本文件只有一个测试：计数分配器是进程级全局量，同二进制并行测试会污染
//! 读数（log_redaction_alloc.rs 同款纪律）。

#![cfg(all(feature = "log", feature = "memgov"))]

use std::sync::Arc;
use std::time::Instant;

use skeleton_infra::logx::{Channel, ChannelRegistry, ChannelSink};
use skeleton_infra::memgov::CountingAllocator;

#[global_allocator]
static ALLOC: CountingAllocator = CountingAllocator;

/// 只计数的 sink：测量只覆盖「扇出 + 过滤」，不含落盘 IO。
struct NullSink(Channel);

impl ChannelSink for NullSink {
    fn channel(&self) -> Channel {
        self.0
    }

    fn level(&self) -> log::LevelFilter {
        log::LevelFilter::Info
    }

    fn write(&self, _level: log::Level, _target: &str, _message: &str) {}

    fn dropped_lines(&self) -> u64 {
        0
    }
}

const ITERATIONS: usize = 1_000;

fn allocs_for(
    registry: &ChannelRegistry,
    channel: Channel,
    level: log::Level,
    message: &str,
) -> usize {
    let before = CountingAllocator::total_allocs();
    for _ in 0..ITERATIONS {
        registry.emit(channel, level, "app::t", message);
    }
    CountingAllocator::total_allocs() - before
}

fn percentile_latency_ns(
    registry: &ChannelRegistry,
    channel: Channel,
    level: log::Level,
    message: &str,
) -> u64 {
    let mut samples = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS {
        let start = Instant::now();
        registry.emit(channel, level, "app::t", message);
        samples.push(start.elapsed().as_nanos() as u64);
    }
    samples.sort_unstable();
    samples[(samples.len() * 50 / 100).min(samples.len() - 1)]
}

#[test]
fn disabled_path_is_zero_alloc_and_enabled_path_is_pinned() {
    let message = "structured payload without secrets".repeat(4);

    // ── disabled 路径 ①：级别过滤（Debug < 通道槽位级 Info）⇒ 零分配 ──
    let registry = ChannelRegistry::new();
    registry
        .register(Arc::new(NullSink(Channel::General)))
        .expect("首注恒 Ok");
    assert_eq!(
        allocs_for(&registry, Channel::General, log::Level::Debug, &message),
        0,
        "级别过滤在 registry 拦截：disabled 路径每事件零分配"
    );

    // ── disabled 路径 ②：未注册通道静默 ⇒ 零分配 ──
    assert_eq!(
        allocs_for(&registry, Channel::Dns, log::Level::Error, &message),
        0,
        "未注册通道静默面零分配"
    );

    // ── enabled 路径（空掩码表）：扇出零分配（既有零分配契约）──
    assert_eq!(
        allocs_for(&registry, Channel::General, log::Level::Info, &message),
        0,
        "空掩码表 enabled 路径每事件零分配"
    );

    // ── enabled 路径（1 条掩码规则）：每事件恰一次输出分配 ──
    let masked = ChannelRegistry::new();
    masked
        .register(Arc::new(NullSink(Channel::General)))
        .expect("首注恒 Ok");
    masked.set_secrets(vec!["sk-0000-secret".to_string()]);
    let hit_message = format!("token=sk-0000-secret {message}");
    let allocs = allocs_for(&masked, Channel::General, log::Level::Info, &hit_message);
    assert_eq!(
        allocs, ITERATIONS,
        "掩码 enabled 路径每事件恰一次输出分配（实测 {allocs} / {ITERATIONS}）"
    );

    // ── 延迟面（只打印不做阈值）：disabled vs enabled 对照 ──
    println!("== #252 disabled/enabled emit latency (iterations={ITERATIONS}) ==");
    println!(
        "disabled (level-filtered): p50={}ns",
        percentile_latency_ns(&registry, Channel::General, log::Level::Debug, &message)
    );
    println!(
        "disabled (unregistered):   p50={}ns",
        percentile_latency_ns(&registry, Channel::Dns, log::Level::Error, &message)
    );
    println!(
        "enabled (empty mask):      p50={}ns",
        percentile_latency_ns(&registry, Channel::General, log::Level::Info, &message)
    );
    println!(
        "enabled (1 secret, hit):   p50={}ns",
        percentile_latency_ns(&masked, Channel::General, log::Level::Info, &hit_message)
    );
}
