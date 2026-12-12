//! #252 D-252-5：失败上报的递归屏障与 sink panic 面。
//!
//! ① 递归屏障：`SoftFailureReporter` 把诊断**写回同一失败 sink**（失败上报
//!    递归触发同一失败 sink 的病理形态）——一次性告警闸（`warned` 单向）使
//!    递归深度有界：首次失败告警一次，后续失败只计数不再告警，无死锁、无
//!    无限递归（10s 超时守卫红 = 自死锁/递归失控）；
//! ② sink panic 面：`ChannelSink::write` panic（消费方代码违约）从 `emit`
//!    传播出来、槽位锁不毒（#129 锁外纪律），registry 随后仍可用。
//!
//! `log-fs` 面即可跑（FileSink/SoftFailureReporter 不依赖 `log` 门面）；
//! ② 需 `log`（ChannelRegistry）。

#![cfg(feature = "log-fs")]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use skeleton_infra::logx::{FileSink, SoftFailureReporter};
use std_ext::fsx::{TempDir, temp_dir_in};

/// 超时守卫：动作在独立线程跑，超时即判「递归失控/自死锁」。
fn within<T: Send + 'static>(what: &str, action: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(action());
    });
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(value) => value,
        Err(_) => panic!("{what}：10s 内未完成——失败上报路径存在死锁/无限递归（#252）"),
    }
}

/// 回写型 reporter：把诊断再写回它持有的同一个 sink（病理形态本体）。
/// 用 `try_lock` 而非 `lock`：写路径（调用方持自身锁面）期间到达的告警
/// 立即放弃——这正是契约要求的「单次尝试、不重试、不等待」。
#[derive(Debug, Default)]
struct LoopbackReporter {
    slot: Mutex<Option<Arc<Mutex<FileSink>>>>,
    reports: std::sync::atomic::AtomicUsize,
}

impl LoopbackReporter {
    fn reports(&self) -> usize {
        self.reports.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl SoftFailureReporter for LoopbackReporter {
    fn report(&self, _message: &str) {
        self.reports
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // 把诊断写回同一 sink（递归触发同一失败 sink 的报告面）。
        if let Some(sink) = self
            .slot
            .try_lock()
            .ok()
            .and_then(|guard| guard.as_ref().cloned())
        {
            // sink 的自身锁此刻被外层写路径持有 ⇒ try_lock 立即放弃（不等待，
            // 不递归重入）。若未来锁面重构使此路径可写入，告警闸（warned）
            // 仍保证递归深度有界。
            let mut guard = match sink.try_lock() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            let _ = guard.write_all(b"recursive-diag\n");
        }
    }
}

/// 工作区内临时根（禁系统 TEMP 红线；TempDir RAII 自清）。
fn guard(tag: &str) -> TempDir {
    temp_dir_in(env!("CARGO_TARGET_TMPDIR"), &format!("logrec-{tag}-"))
        .expect("temp root under CARGO_TARGET_TMPDIR")
}

/// 根下唯一文件（探针行落盘后枚举取得；文件名规则私有，不在此复制）。
fn only_file(root: &Path) -> PathBuf {
    let mut files: Vec<PathBuf> = std::fs::read_dir(root)
        .expect("log root readable")
        .map(|entry| entry.expect("dir entry").path())
        .collect();
    assert_eq!(files.len(), 1, "按日滚动：单日恰一个文件");
    files.remove(0)
}

// ① 递归屏障：同一失败 sink 被 reporter 回写——告警恰好一次，丢弃逐行计数，
//    无死锁（within 超时即红）。
#[test]
fn failure_reporting_back_into_same_failing_sink_bounded_by_one_shot_gate() {
    let scratch = guard("loop");
    let root = scratch.path().join("logs");
    let reporter = Arc::new(LoopbackReporter::default());

    // 先探针取得当日文件名，再把当日落点用目录占住（此后每次写=打开失败）。
    let day_file = {
        let mut probe = FileSink::with_reporter(&root, reporter.clone()).expect("root creatable");
        probe.write_all(b"probe\n").expect("soft path never errs");
        only_file(&root)
    };
    std::fs::remove_file(&day_file).expect("remove probe file");
    std::fs::create_dir(&day_file).expect("block day file with a directory");

    let sink = Arc::new(Mutex::new(
        FileSink::with_reporter(&root, reporter.clone()).expect("root creatable"),
    ));
    *reporter.slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::clone(&sink));

    let sink_for_thread = Arc::clone(&sink);
    within("failure-report recursion guard", move || {
        for _ in 0..50 {
            let mut guard = sink_for_thread.lock().unwrap_or_else(|p| p.into_inner());
            guard.write_all(b"lost\n").expect("soft path never errs");
        }
    });

    assert_eq!(
        reporter.reports(),
        1,
        "一次性告警闸=递归屏障：50 次失败只报一次（后续失败只计数）"
    );
    let dropped = {
        let guard = sink.lock().unwrap_or_else(|p| p.into_inner());
        guard.dropped_lines()
    };
    assert_eq!(dropped, 50, "每次失败逐行计数（计数权威面不依赖告警）");
    assert_eq!(
        std::fs::read(&day_file).unwrap_or_default(),
        b"",
        "被占落点零字节落盘（递归回写不得绕过失败面）"
    );
}

/// ② 用的违约 sink：write 即 panic。
#[cfg(feature = "log")]
mod channel_panic {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::time::Duration;

    use skeleton_infra::logx::{Channel, ChannelRegistry, ChannelSink};

    struct PanicSink(Channel);

    impl ChannelSink for PanicSink {
        fn channel(&self) -> Channel {
            self.0
        }
        fn level(&self) -> log::LevelFilter {
            log::LevelFilter::Trace
        }
        fn write(&self, _level: log::Level, _target: &str, _message: &str) {
            panic!("injected sink panic");
        }
        fn dropped_lines(&self) -> u64 {
            0
        }
    }

    /// #129 锁外纪律的病对面：sink panic 不得把槽位锁打毒、不得让 registry
    /// 失能——panic 照常传播（观测面禁改变被观测者），registry 随后仍可查。
    #[test]
    fn sink_panic_propagates_and_registry_stays_usable() {
        let registry = Arc::new(ChannelRegistry::new());
        registry
            .register(Arc::new(PanicSink(Channel::General)))
            .expect("首注恒 Ok");

        let registry_for_thread = Arc::clone(&registry);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                registry_for_thread.emit(Channel::General, log::Level::Info, "app", "boom");
            }));
            let _ = tx.send(outcome.is_err());
        });
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(true) => {}
            Ok(false) => panic!("sink panic 必须照常传播（不得被吞）"),
            Err(_) => panic!("emit panic 路径 10s 未返回——槽位锁被打毒/自死锁"),
        }

        // registry 仍可用：dropped 读数可达、重复注册仍 fail-visible。
        assert_eq!(registry.dropped(Channel::General), Some(0));
        assert!(matches!(
            registry.register(Arc::new(PanicSink(Channel::General))),
            Err(skeleton_infra::logx::ChannelError::AlreadyRegistered { .. })
        ));
    }
}
