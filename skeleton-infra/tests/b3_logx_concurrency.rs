#![cfg(feature = "log")]
//! B3 / G40+G41：日志门面绑定与落盘面的真并发交错（#335 B.3「Log/Tracing 桥
//! 真实并发」的 Log 侧）。
//!
//! 既有覆盖对照（不重建）：`logx_channels.rs` 的动态改级（**单线程**）、
//! `log_channel_locking.rs` 的槽位锁外纪律、`log_event_framing.rs` 的单 sink
//! 多线程记录完整性、`log_retention.rs` 的单线程 prune。本文件补
//! `docs/audit/phase2/G30-G42-infra.md` 登记缺口：G41「跨线程动态级可见性」、
//! G40「并发 prune×write 竞窗」，以及正典点名的「多 subscriber 多线程 emit
//! 交错」。
//!
//! 判别面：
//! ① 多线程多通道 emit 交错下，各 sink 收到的行**集合精确**（不串道、不丢、
//!    不重；级别过滤不计丢弃）；
//! ② `set_level` 原子改写对**其它线程**的 emit 立即可见（barrier 建立
//!    happens-before：改级后发射的每一条都按新级别判定——若 emit 侧存在
//!    线程本地级缓存或竞窗旧值，阶段 2 会有行被接受 ⇒ 红）；
//! ③ 并发 prune×prune：每个历史文件恰删一次（`prune_gate` 防重复删除，
//!    Windows 双删实测坑的回归锚）；并发 prune×write：写入不丢行、不破坏
//!    当日文件，prune 不触当日。

use std::io::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use skeleton_infra::logx::{
    Channel, ChannelRegistry, ChannelSink, FileSink, FileSinkWriter, RetentionPolicy,
};
use std_ext::fsx::{TempDir, temp_dir_in};

/// 工作区内临时根（禁系统 TEMP 红线；TempDir RAII 自清）。
fn guard(tag: &str) -> TempDir {
    temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("b3-logx-{tag}-"))
        .expect("temp root under CARGO_TARGET_TMPDIR")
}

/// 捕获 sink：行记录进内存（logx_channels 同形；并发 emit 用 Mutex 聚合）。
struct CaptureSink {
    channel: Channel,
    level: log::LevelFilter,
    lines: std::sync::Mutex<Vec<String>>,
    dropped: AtomicU64,
}

impl CaptureSink {
    fn new(channel: Channel, level: log::LevelFilter) -> Self {
        Self {
            channel,
            level,
            lines: std::sync::Mutex::new(Vec::new()),
            dropped: AtomicU64::new(0),
        }
    }

    fn lines(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

impl ChannelSink for CaptureSink {
    fn channel(&self) -> Channel {
        self.channel
    }
    fn level(&self) -> log::LevelFilter {
        self.level
    }
    fn write(&self, level: log::Level, target: &str, message: &str) {
        self.lines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(format!("{level} {target} {message}"));
    }
    fn dropped_lines(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

const CHANNELS: [Channel; 3] = [Channel::General, Channel::Access, Channel::Dns];

/// 正典「多 subscriber 多线程 emit 交错」：8 线程 × 150 条轮转三通道并发 emit，
/// 各 sink 收到的行集合精确（并发下不串道不丢）。
#[test]
fn concurrent_multi_thread_emits_route_exactly_per_channel() {
    let registry = Arc::new(ChannelRegistry::new());
    let sinks: Vec<Arc<CaptureSink>> = CHANNELS
        .iter()
        .map(|ch| Arc::new(CaptureSink::new(*ch, log::LevelFilter::Trace)))
        .collect();
    for (i, sink) in sinks.iter().enumerate() {
        registry
            .register(Arc::clone(sink) as Arc<dyn ChannelSink>)
            .unwrap_or_else(|e| panic!("通道 {i} 首注失败: {e:?}"));
    }

    const THREADS: usize = 8;
    const PER_THREAD: usize = 150;
    let start = Arc::new(Barrier::new(THREADS));
    let mut handles = Vec::new();
    for t in 0..THREADS {
        let registry = Arc::clone(&registry);
        let start = Arc::clone(&start);
        handles.push(thread::spawn(move || {
            start.wait();
            for j in 0..PER_THREAD {
                let ch = CHANNELS[(t + j) % 3];
                registry.emit(ch, log::Level::Info, "b3", &format!("t{t}-m{j}"));
            }
        }));
    }
    for handle in handles {
        handle.join().expect("emit thread");
    }

    // 每 sink 行集合精确：行内容唯一（线程 id + 序号），集合比对 = 不串道、
    // 不丢、不重。
    for (i, sink) in sinks.iter().enumerate() {
        let mut got = sink.lines();
        got.sort();
        let mut want = Vec::new();
        for t in 0..THREADS {
            for j in 0..PER_THREAD {
                if (t + j) % 3 == i {
                    want.push(format!("INFO b3 t{t}-m{j}"));
                }
            }
        }
        want.sort();
        assert_eq!(got, want, "通道 {} 行集精确", CHANNELS[i].as_str());
    }
    assert_eq!(registry.dropped_total(), 0, "Trace 级全放行无丢弃");
}

/// G41「跨线程动态级可见性」：emit 线程在其它线程改级后，**下一条起**按新
/// 级别判定。屏障步进建立 happens-before：阶段 2 的每条 emit 都发生在
/// `set_level` 之后（无时序运气）。
#[test]
fn set_level_gate_is_obeyed_by_emit_threads_immediately() {
    let registry = Arc::new(ChannelRegistry::new());
    let access = Arc::new(CaptureSink::new(Channel::Access, log::LevelFilter::Info));
    registry
        .register(Arc::clone(&access) as Arc<dyn ChannelSink>)
        .expect("access 首注");

    const THREADS: usize = 4;
    const PER_PHASE: usize = 100;
    // 两个屏障步进：emit 线程阶段 1 → [main set_level] → 阶段 2（全部 Info）。
    let step1 = Arc::new(Barrier::new(THREADS + 1));
    let step2 = Arc::new(Barrier::new(THREADS + 1));
    let mut handles = Vec::new();
    for t in 0..THREADS {
        let registry = Arc::clone(&registry);
        let s1 = Arc::clone(&step1);
        let s2 = Arc::clone(&step2);
        handles.push(thread::spawn(move || {
            for j in 0..PER_PHASE {
                registry.emit(
                    Channel::Access,
                    log::Level::Info,
                    "b3",
                    &format!("p1-t{t}-m{j}"),
                );
            }
            s1.wait();
            s2.wait();
            for j in 0..PER_PHASE {
                registry.emit(
                    Channel::Access,
                    log::Level::Info,
                    "b3",
                    &format!("p2-t{t}-m{j}"),
                );
            }
        }));
    }
    step1.wait(); // 阶段 1 已全部发完
    registry.set_level(Channel::Access, log::LevelFilter::Warn);
    step2.wait(); // 放行阶段 2：每条 emit 都 happens-after set_level

    for handle in handles {
        handle.join().expect("emit thread");
    }

    let lines = access.lines();
    assert_eq!(
        lines.len(),
        THREADS * PER_PHASE,
        "阶段 2 的 Info 全部被新级别滤除（跨线程立即可见）"
    );
    assert!(
        lines.iter().all(|l| l.contains("p1-")),
        "在册行必须全部来自阶段 1"
    );
    assert_eq!(registry.dropped_total(), 0, "级别过滤不计丢弃");
}

/// G40「并发 prune×write 竞窗」：2 prune 线程 × 2 write 线程真并发。
/// 判别面：每个历史文件恰删一次（prune_gate 防重复删除——Windows 双删实测坑
/// 的回归锚）；写入不丢行；当日文件行数精确（prune 不触当日）。
#[test]
fn concurrent_prunes_and_writes_stay_accounted_and_complete() {
    let scratch = guard("prune-write");
    let root = scratch.path().join("logs");
    let sink = Arc::new(
        FileSink::new(&root)
            .expect("root creatable")
            .with_retention(RetentionPolicy::new().max_age(std::time::Duration::ZERO)),
    );

    // 预置 4 个历史日文件 + 当日文件落盘（先建当日，防 prune 首轮把空目录扫成
    // 无文件可删的对账歧义）。
    let old: Vec<_> = (1..=4)
        .map(|d| root.join(format!("log-2019-01-0{d}.log")))
        .collect();
    for path in &old {
        std::fs::write(path, b"seeded\n").expect("seed old file");
    }
    {
        let mut writer = FileSinkWriter::new(Arc::clone(&sink));
        writer.write_all(b"today-seed\n").expect("soft path");
    } // drop = 最终化：当日文件已建

    const PRUNERS: usize = 2;
    const WRITERS: usize = 2;
    const LINES: usize = 50;
    let start = Arc::new(Barrier::new(PRUNERS + WRITERS));
    let mut handles = Vec::new();
    for _ in 0..PRUNERS {
        let sink = Arc::clone(&sink);
        let start = Arc::clone(&start);
        handles.push(thread::spawn(move || {
            start.wait();
            for _ in 0..8 {
                sink.prune();
            }
        }));
    }
    for t in 0..WRITERS {
        let sink = Arc::clone(&sink);
        let start = Arc::clone(&start);
        handles.push(thread::spawn(move || {
            start.wait();
            let mut writer = FileSinkWriter::new(sink);
            for j in 0..LINES {
                writer
                    .write_all(format!("w{t}-m{j}\n").as_bytes())
                    .expect("soft path");
            }
            // drop = 最终化：本线程全部记录一次提交。
        }));
    }
    for handle in handles {
        handle.join().expect("worker thread");
    }

    assert_eq!(
        sink.pruned_files(),
        old.len() as u64,
        "每个历史文件恰删一次（并发 prune 不得重复删除/计数虚高）"
    );
    for path in &old {
        assert!(!path.exists(), "历史文件应已删除: {}", path.display());
    }
    assert_eq!(sink.dropped_lines(), 0, "并发 prune 不得导致写丢行");

    // 目录里恰剩当日主文件；行数精确（2 写线程 × 50 行 + 种子行）。
    let entries: Vec<_> = std::fs::read_dir(&root)
        .expect("log root readable")
        .map(|e| e.expect("entry").path())
        .collect();
    assert_eq!(entries.len(), 1, "目录应恰剩当日主文件: {entries:?}");
    let content = std::fs::read_to_string(&entries[0]).expect("today file readable");
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(
        lines.len(),
        WRITERS * LINES + 1,
        "当日文件行数精确（prune 不触当日、写入无丢行）"
    );
}
