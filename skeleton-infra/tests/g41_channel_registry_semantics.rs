#![cfg(feature = "log")]
//! G41 ChannelRegistry 整改测试：注册配置线性化、sink 回调锁边界与并发快照
//! 语义（#317）。
//!
//! 票面钉牢的判据：
//! - **register→set_level 装配序**：register 以 `sink.level()` 初始化槽位级
//!   （register 之前的 set_level 会被覆盖）；register 之后的 set_level 胜；
//!   重复注册在触碰槽位级之前 fail-visible（原 sink 与原级别都不动）。
//! - **sink 用户回调始终槽位锁外**：`channel()`/`level()`/`write()`/
//!   `dropped_lines()` 里重入 registry（同槽注册/改级/读计数/异槽扇出）都
//!   必须能完成——旧「锁内调 trait 方法」实现会自死锁，测试在带超时的独立
//!   线程里跑，红得干净而不挂死。
//! - **secrets 快照原子性**：并发 `set_secrets` 与 emit 期间，单事件使用完
//!   整旧表或完整新表（Arc 快照隔离），不混合表项；不要求逐事件线性一致。
//! - **丢弃记账**：sink 写失败自计数；并发读数不超发出失败数，静止后精确；
//!   级别过滤与未注册静默不入账。
//! - OLD↔NEW fanout t1/t4/t16 配对基准与 allocs/op 原始 artifact 按
//!   预注册纪律归基准波次采集（benches/ 本单禁区），本文件不涉及。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use skeleton_infra::logx::{Channel, ChannelError, ChannelRegistry, ChannelSink};

/// 超时守卫（形态同 tests/log_channel_locking.rs）：动作在独立线程跑，超时
/// 即判「trait 方法在槽位锁内被调用 / 递归失控」——红得干净，不挂死 CI。
fn within<T: Send + 'static>(what: &str, action: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(action());
    });
    rx.recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|_| panic!("超时：{what}"))
}

/// 捕获 sink：行记录进内存，级别初值恒 Trace（只做路由/记账观察，不滤）。
struct CaptureSink {
    ch: Channel,
    lines: Mutex<Vec<String>>,
}

impl CaptureSink {
    fn new(ch: Channel) -> Arc<Self> {
        Arc::new(Self {
            ch,
            lines: Mutex::new(Vec::new()),
        })
    }

    fn snapshot(&self) -> Vec<String> {
        self.lines.lock().expect("capture 锁不毒").clone()
    }
}

impl ChannelSink for CaptureSink {
    fn channel(&self) -> Channel {
        self.ch
    }
    fn level(&self) -> log::LevelFilter {
        log::LevelFilter::Trace
    }
    fn write(&self, _level: log::Level, _target: &str, message: &str) {
        self.lines
            .lock()
            .expect("capture 锁不毒")
            .push(message.to_string());
    }
    fn dropped_lines(&self) -> u64 {
        0
    }
}

// ---- 装配序矩阵（票面第 1 条）----

/// register 以 `sink.level()` 初始化槽位级（之前的 set_level 被覆盖）；
/// register 之后的 set_level 胜过 sink 初值。
#[test]
fn register_initializes_level_from_sink_and_later_set_level_wins() {
    let reg = ChannelRegistry::new();
    let sink = CaptureSink::new(Channel::General);

    reg.set_level(Channel::General, log::LevelFilter::Off);
    reg.register(sink.clone()).expect("首注恒 Ok");
    reg.emit(Channel::General, log::Level::Debug, "t", "pre");
    assert_eq!(
        sink.snapshot(),
        vec!["pre".to_string()],
        "Debug 送达 ⇒ register 以 sink 初值（Trace）覆盖了装配前的 Off 预设"
    );
    reg.emit(Channel::General, log::Level::Info, "t", "ok");
    assert_eq!(sink.snapshot(), vec!["pre".to_string(), "ok".to_string()]);

    reg.set_level(Channel::General, log::LevelFilter::Off);
    reg.emit(Channel::General, log::Level::Error, "t", "filtered");
    assert_eq!(
        sink.snapshot().len(),
        2,
        "register 后的 set_level(Off) 胜 ⇒ 连 Error 都滤（计数不动）"
    );
}

/// 重复注册 fail-visible：Err 先于 level store——原 sink 收事件、原槽位级
/// 保持、被拒 sink 的初值与路由都不生效。
#[test]
fn duplicate_register_leaves_original_sink_and_level_untouched() {
    let reg = ChannelRegistry::new();
    let first = CaptureSink::new(Channel::Access);
    reg.register(first.clone()).expect("首注 Ok");
    reg.set_level(Channel::Access, log::LevelFilter::Warn);

    let second = CaptureSink::new(Channel::Access);
    match reg.register(second.clone()) {
        Err(ChannelError::AlreadyRegistered { channel }) => {
            assert_eq!(channel, Channel::Access)
        }
        other => panic!("重复注册必须 Err（fail-visible），实际 {other:?}"),
    }

    reg.emit(Channel::Access, log::Level::Warn, "t", "to-first");
    assert_eq!(first.snapshot(), vec!["to-first".to_string()]);
    assert!(second.snapshot().is_empty(), "被拒 sink 不得收到事件");
    reg.emit(Channel::Access, log::Level::Info, "t", "below-warn");
    assert_eq!(
        first.snapshot().len(),
        1,
        "槽位级保持 Warn ⇒ 被拒 sink 的初值不得覆盖"
    );
}

/// 并发首注竞争：恰好一臂 Ok 一臂 Err，槽内恒恰一 sink 且事件只走胜者。
#[test]
fn concurrent_duplicate_register_exactly_one_winner() {
    let reg = Arc::new(ChannelRegistry::new());
    let a = CaptureSink::new(Channel::Dns);
    let b = CaptureSink::new(Channel::Dns);

    let (ta, tb) = (a.clone(), b.clone());
    let ra = reg.clone();
    let rb = reg.clone();
    let ha = std::thread::spawn(move || ra.register(ta));
    let hb = std::thread::spawn(move || rb.register(tb));
    let ok_a = ha.join().expect("注册臂无 panic").is_ok();
    let ok_b = hb.join().expect("注册臂无 panic").is_ok();
    assert!(ok_a ^ ok_b, "并发重复注册恰一胜（a={ok_a}, b={ok_b}）");

    let (winner, loser) = if ok_a { (&a, &b) } else { (&b, &a) };
    for _ in 0..32 {
        reg.emit(Channel::Dns, log::Level::Error, "t", "race");
    }
    assert_eq!(winner.snapshot().len(), 32, "胜者独占槽位");
    assert!(loser.snapshot().is_empty());
}

/// 并发 register/set_level/emit storm：emit 只可能按完整级别值判定（单值
/// 原子写，无撕裂态可观察面）；静止后 registry 健康。不要求精确静止点。
#[test]
fn concurrent_config_writes_and_emits_stay_well_formed() {
    let reg = Arc::new(ChannelRegistry::new());
    let sink = CaptureSink::new(Channel::General);
    reg.register(sink.clone()).expect("首注 Ok");

    let mut handles = Vec::new();
    let t_reg = reg.clone();
    handles.push(std::thread::spawn(move || {
        for i in 0..4_000u32 {
            t_reg.set_level(
                Channel::General,
                if i % 2 == 0 {
                    log::LevelFilter::Off
                } else {
                    log::LevelFilter::Trace
                },
            );
            if i % 128 == 0 {
                std::thread::yield_now();
            }
        }
    }));
    for e in 0..2u32 {
        let e_reg = reg.clone();
        handles.push(std::thread::spawn(move || {
            for i in 0..500u32 {
                e_reg.emit(
                    Channel::General,
                    log::Level::Warn,
                    "e",
                    &format!("e{e}-{i}"),
                );
            }
        }));
    }
    for h in handles {
        h.join().expect("并发配置/发射均不得 panic");
    }

    let got = sink.snapshot();
    assert!(
        got.len() <= 1_000,
        "采样上界：收到不得超过发出（got={})",
        got.len()
    );
    for line in &got {
        assert!(
            line.starts_with("e0-") || line.starts_with("e1-"),
            "行必须完形（完整级别值判定的产物）：{line}"
        );
    }

    reg.set_level(Channel::General, log::LevelFilter::Trace);
    reg.emit(Channel::General, log::Level::Warn, "q", "settle");
    assert_eq!(
        sink.snapshot().last().map(String::as_str),
        Some("settle"),
        "静止后 registry 健康"
    );
}

// ---- sink 回调锁边界（票面第 2 条）----

/// 占位 sink（重复注册重入用）。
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

/// write() 里全矩阵重入：改级、读单槽/总丢弃、同槽重复注册（Err）、异槽
/// 注册（Ok）、异槽 emit（有界扇出）都必须能完成——任何一步撞上槽位锁即
/// 自死锁，within 超时红得干净。
#[test]
fn write_callback_reenters_registry_across_full_matrix_without_deadlock() {
    let reg = Arc::new(ChannelRegistry::new());
    let other = CaptureSink::new(Channel::Access); // 未预注册：由 write() 重入注册

    struct MatrixSink {
        ch: Channel,
        reg: Arc<ChannelRegistry>,
        other: Arc<CaptureSink>,
        flags: Mutex<Vec<&'static str>>,
    }
    impl ChannelSink for MatrixSink {
        fn channel(&self) -> Channel {
            self.ch
        }
        fn level(&self) -> log::LevelFilter {
            log::LevelFilter::Info
        }
        fn write(&self, _level: log::Level, _target: &str, _message: &str) {
            let mut flags = self.flags.lock().expect("flags 锁不毒");
            let reg = &*self.reg;
            reg.set_level(self.ch, log::LevelFilter::Off);
            flags.push("set_level");
            assert_eq!(
                reg.dropped(self.ch),
                Some(0),
                "dropped_lines() 锁外重入可完成"
            );
            flags.push("dropped");
            let _ = reg.dropped_total();
            flags.push("dropped_total");
            let dup: Arc<dyn ChannelSink> = Arc::new(NullSink(self.ch));
            assert!(reg.register(dup).is_err(), "同槽重复注册重入 ⇒ Err");
            flags.push("dup-register-err");
            let other_dyn: Arc<dyn ChannelSink> = self.other.clone();
            reg.register(other_dyn).expect("异槽注册重入必须 Ok");
            flags.push("other-register-ok");
            reg.emit(Channel::Access, log::Level::Info, "m", "from-matrix");
            flags.push("emit-other");
        }
        fn dropped_lines(&self) -> u64 {
            0
        }
    }

    let matrix = Arc::new(MatrixSink {
        ch: Channel::General,
        reg: reg.clone(),
        other: other.clone(),
        flags: Mutex::new(Vec::new()),
    });
    reg.register(matrix.clone()).expect("首注 Ok");

    let emit_reg = reg.clone();
    within("write 全矩阵重入", move || {
        emit_reg.emit(Channel::General, log::Level::Info, "t", "trigger");
    });

    assert_eq!(
        *matrix.flags.lock().expect("flags 锁不毒"),
        vec![
            "set_level",
            "dropped",
            "dropped_total",
            "dup-register-err",
            "other-register-ok",
            "emit-other",
        ],
        "全矩阵重入按序完成"
    );
    assert_eq!(other.snapshot(), vec!["from-matrix".to_string()]);

    // registry 事后仍健康（槽位锁未毒）：走矩阵期注册的异槽 sink 验证路由
    //（不再 emit General——那会二次触发矩阵 write 的非幂等重入注册）。
    reg.emit(Channel::Access, log::Level::Info, "t", "after");
    assert_eq!(
        other.snapshot(),
        vec!["from-matrix".to_string(), "after".to_string()],
        "矩阵期注册的异槽 sink 事后照常路由 ⇒ 槽位锁未毒"
    );
}

/// channel() 在槽位写锁**之前**求值：其重入同槽首注能完成并进槽，外层随后
/// fail-visible；旧「锁内求值 channel()」实现会在同一把写锁上自死锁。
#[test]
fn channel_callback_evaluated_outside_the_slot_lock() {
    let reg = Arc::new(ChannelRegistry::new());
    let inner = CaptureSink::new(Channel::General);

    struct PreLockChannelSink {
        ch: Channel,
        reg: Arc<ChannelRegistry>,
        inner: Arc<CaptureSink>,
    }
    impl ChannelSink for PreLockChannelSink {
        fn channel(&self) -> Channel {
            let dyn_inner: Arc<dyn ChannelSink> = self.inner.clone();
            // 重入同槽首注：仅当 channel() 在槽位写锁之前求值时才能成功。
            self.reg
                .register(dyn_inner)
                .expect("channel() 重入首注必须 Ok（槽位写锁之前求值）");
            self.ch
        }
        fn level(&self) -> log::LevelFilter {
            log::LevelFilter::Info
        }
        fn write(&self, _level: log::Level, _target: &str, _message: &str) {}
        fn dropped_lines(&self) -> u64 {
            0
        }
    }

    let outer = Arc::new(PreLockChannelSink {
        ch: Channel::General,
        reg: reg.clone(),
        inner: inner.clone(),
    });
    let reg_for_register = reg.clone();
    let outcome = within("channel() 锁外求值", move || {
        reg_for_register.register(outer)
    });
    assert!(outcome.is_err(), "重入已占槽 ⇒ 外层 fail-visible");

    for _ in 0..8 {
        reg.emit(Channel::General, log::Level::Error, "t", "via-inner");
    }
    assert_eq!(inner.snapshot().len(), 8, "槽内是重入进来的 inner");
}

// ---- secrets 快照原子性（票面第 4/5 条）----

/// 并发 set_secrets 与 emit：两表密钥不相交 ⇒ 每条掩码行恰含一个原始密钥；
/// 两个密钥同时被掩 = 表项混合 = 违例。旧表在起跑前就位，掩码全程非空。
#[test]
fn secrets_snapshot_is_all_old_or_all_new_under_concurrent_emit() {
    const ALPHA: &str = "ALPHA_SECRET_TOKEN";
    const BRAVO: &str = "BRAVO_SECRET_TOKEN";
    let reg = Arc::new(ChannelRegistry::new());
    let sink = CaptureSink::new(Channel::General);
    reg.register(sink.clone()).expect("首注 Ok");
    reg.set_secrets(vec![ALPHA.to_string()]); // 旧表先就位

    let mut handles = Vec::new();
    let t_reg = reg.clone();
    handles.push(std::thread::spawn(move || {
        for i in 0..800u32 {
            let table = if i % 2 == 0 { BRAVO } else { ALPHA };
            t_reg.set_secrets(vec![table.to_string()]);
            if i % 64 == 0 {
                std::thread::yield_now();
            }
        }
    }));
    for e in 0..2u32 {
        let e_reg = reg.clone();
        handles.push(std::thread::spawn(move || {
            let message = format!("u={ALPHA} p={BRAVO} e{e}");
            for _ in 0..500u32 {
                e_reg.emit(Channel::General, log::Level::Warn, "e", &message);
            }
        }));
    }
    for h in handles {
        h.join().expect("并发掩码/发射均不得 panic");
    }

    let lines = sink.snapshot();
    assert_eq!(lines.len(), 1_000, "门全程 Trace ⇒ 1000 条全过");
    for (i, line) in lines.iter().enumerate() {
        let raw_a = line.contains(ALPHA);
        let raw_b = line.contains(BRAVO);
        assert!(
            raw_a ^ raw_b,
            "第 {i} 行必须完整旧表或完整新表掩码（raw_a={raw_a}, raw_b={raw_b}）: {line}"
        );
    }

    // 收口：空表 ⇒ 透传零掩码。
    reg.set_secrets(Vec::new());
    reg.emit(Channel::General, log::Level::Warn, "q", "clear");
    assert_eq!(sink.snapshot().last().map(String::as_str), Some("clear"));
}

// ---- 丢弃记账并发面（票面第 3/5 条）----

/// 写恒失败的自计数 sink（失败记账在 sink 内的契约面）。
struct FailSink {
    ch: Channel,
    dropped: AtomicU64,
}

impl ChannelSink for FailSink {
    fn channel(&self) -> Channel {
        self.ch
    }
    fn level(&self) -> log::LevelFilter {
        log::LevelFilter::Warn
    }
    fn write(&self, _level: log::Level, _target: &str, _message: &str) {
        self.dropped.fetch_add(1, Ordering::Relaxed);
    }
    fn dropped_lines(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

/// 并发失败计数：读数不得超过发出失败数（采样上界）；静止后精确；级别
/// 过滤与未注册静默不入账。
#[test]
fn concurrent_failures_are_bounded_and_exact_after_quiesce() {
    let reg = Arc::new(ChannelRegistry::new());
    let fail = Arc::new(FailSink {
        ch: Channel::Access,
        dropped: AtomicU64::new(0),
    });
    reg.register(fail.clone()).expect("首注 Ok");

    const EMITTERS: usize = 3;
    const ITERS: u64 = 700;
    const TOTAL: u64 = EMITTERS as u64 * ITERS; // 2100

    let mut handles = Vec::new();
    for _ in 0..EMITTERS {
        let e_reg = reg.clone();
        handles.push(std::thread::spawn(move || {
            for _ in 0..ITERS {
                e_reg.emit(Channel::Access, log::Level::Warn, "e", "lost");
            }
        }));
    }
    for _ in 0..2 {
        let r_reg = reg.clone();
        handles.push(std::thread::spawn(move || {
            for i in 0..1_000u32 {
                let d = r_reg.dropped(Channel::Access).expect("已注册 ⇒ Some");
                assert!(d <= TOTAL, "并发读数不得超过发出失败数（d={d}）");
                let t = r_reg.dropped_total();
                assert!(t <= TOTAL, "总和读数同上界（t={t}）");
                if i % 100 == 0 {
                    std::thread::yield_now();
                }
            }
        }));
    }
    for h in handles {
        h.join().expect("并发失败/读数均不得 panic");
    }

    assert_eq!(reg.dropped(Channel::Access), Some(TOTAL), "静止后精确");
    assert_eq!(reg.dropped_total(), TOTAL);

    // 级别过滤不入账：Off 闸连 Error 都滤，不产生 dropped。
    reg.set_level(Channel::Access, log::LevelFilter::Off);
    reg.emit(Channel::Access, log::Level::Error, "t", "filtered-out");
    assert_eq!(reg.dropped(Channel::Access), Some(TOTAL), "过滤不计丢弃");

    // 未注册静默不入账。
    reg.emit(Channel::Dns, log::Level::Error, "t", "unregistered");
    assert_eq!(reg.dropped_total(), TOTAL, "未注册不计丢弃");
}
