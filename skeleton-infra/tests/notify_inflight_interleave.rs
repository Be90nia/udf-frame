#![cfg(feature = "runtime")]
//! G13（gh-289）真实 `SyncStore` 侧缺口补测：in-flight 退订、析构资源边界、
//! N 梯度证据。契约层 ToyBus 的同型 WIP 测试在 `skeleton/tests/
//! notify_interleave.rs`（不在此重建——双层测试映射见各测注释与本文件回执）。
//!
//! 编排纪律（Wave4 血泪条款）：零 sleep；投递窗的「进行中」用会合通道
//! `sync_channel(0)` 造出并钉住；**每个等待点一律 5 秒有界超时**（`WAIT`）
//! ——挂死即红灯，禁止无限等待。Receiver/SyncSender 非 Sync，各以 Mutex
//! 包裹满足 `NotifySink: Sync`。

use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use skeleton::notify::{Notify, NotifySink};
use skeleton::{Effect, EffectRuntime, EffectWriter, Reducer, Store as _, Subscription};
use skeleton_infra::runtime::SyncStore as Store;

/// 所有等待点的统一上界：超时即测试红灯（挂死自证违约）。
const WAIT: Duration = Duration::from_secs(5);

// ── 固定装置：计数器 reducer + 空解释器 ─────────────────────────────────────

struct Counter;

impl Reducer for Counter {
    type State = u64;
    type Action = u64;
    type Op = Infallible;
    fn initial(&self) -> u64 {
        0
    }
    fn reduce(&self, s: &u64, a: u64, _out: &mut EffectWriter<u64, Infallible>) -> u64 {
        s + a
    }
}

struct NoFx;

impl EffectRuntime<u64, Infallible> for NoFx {
    fn run(&mut self, _: Effect<u64, Infallible>, _: &skeleton::ActionSender<u64>) {}
}

/// 收集型投递口：记录收到的版本号序列（再登记观察面）。
struct RecordingSink(Arc<Mutex<Vec<u64>>>);

impl NotifySink for RecordingSink {
    fn publish(&self, version: u64) {
        self.0.lock().unwrap().push(version);
    }
}

/// 带析构探针的计数投递口：捕获图是否释放的外部观察面。
struct DropFlagSink {
    calls: Arc<AtomicU64>,
    dropped: Arc<AtomicBool>,
}

impl NotifySink for DropFlagSink {
    fn publish(&self, _version: u64) {
        self.calls.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for DropFlagSink {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

/// 会合式在途投递口：publish 在投递环内与测试主线两次会合（进入/放行），
/// 并带析构探针与「放行等待超时」自报——所有阻塞均有界，挂死转红灯。
struct GatedDropFlagSink {
    entered: Mutex<mpsc::SyncSender<()>>,
    release: Mutex<mpsc::Receiver<()>>,
    calls: Arc<AtomicU64>,
    dropped: Arc<AtomicBool>,
    /// 放行等待超时：true = 在途调用没能按期收到放行（编排失效即红灯证据）。
    gave_up: Arc<AtomicBool>,
}

impl NotifySink for GatedDropFlagSink {
    fn publish(&self, _version: u64) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        self.entered
            .lock()
            .unwrap()
            .send(())
            .expect("test main alive");
        if self.release.lock().unwrap().recv_timeout(WAIT).is_err() {
            self.gave_up.store(true, Ordering::SeqCst);
        }
    }
}

impl Drop for GatedDropFlagSink {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

/// 析构重入投递口（票据 Drop 路径）：Drop 在注册表锁外重入登记——若析构
/// 被关进表锁，重入登记即死锁，测试在 `WAIT` 处红灯。
struct ReentrantOkSink {
    store: Arc<Store<u64, u64>>,
    dropped: Arc<AtomicBool>,
    re_registered: Arc<Mutex<Option<Subscription<u64>>>>,
    seen: Arc<Mutex<Vec<u64>>>,
}

impl NotifySink for ReentrantOkSink {
    fn publish(&self, version: u64) {
        self.seen.lock().unwrap().push(version);
    }
}

impl Drop for ReentrantOkSink {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
        let t = self
            .store
            .subscribe_notify(RecordingSink(Arc::clone(&self.seen)));
        *self.re_registered.lock().unwrap() = Some(t);
    }
}

/// 析构重入投递口（panic 摘除 + 票据 Drop 双重摘除路径）：publish 即 panic
/// （fail-closed 摘除先跑一次），票据 Drop 再走一次摘除——alive 一次性闸
/// 恰回落一次；最后强引用随票据闭包释放，析构在锁外重入登记。
struct ReentrantPanicSink {
    store: Arc<Store<u64, u64>>,
    calls: Arc<AtomicU64>,
    dropped: Arc<AtomicBool>,
    re_registered: Arc<Mutex<Option<Subscription<u64>>>>,
    seen: Arc<Mutex<Vec<u64>>>,
}

impl NotifySink for ReentrantPanicSink {
    fn publish(&self, _version: u64) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        panic!("boom: reentrant panic sink");
    }
}

impl Drop for ReentrantPanicSink {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
        let t = self
            .store
            .subscribe_notify(RecordingSink(Arc::clone(&self.seen)));
        *self.re_registered.lock().unwrap() = Some(t);
    }
}

/// 零成本投递口（ZST）：churn 计量只测注册表生命周期，不含捕获分配。
struct NullSink;

impl NotifySink for NullSink {
    fn publish(&self, _version: u64) {}
}

/// N 梯度投递口：每口独立原子（无跨口争用），publish 成本 = 一次加法。
struct GradientSink(Arc<AtomicU64>);

impl NotifySink for GradientSink {
    fn publish(&self, _version: u64) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// 具名投递口：向共享序环写 (名字, 版本)——跨口投递序的外部观察面。
struct NamedSink(&'static str, Arc<Mutex<Vec<(&'static str, u64)>>>);

impl NotifySink for NamedSink {
    fn publish(&self, version: u64) {
        self.1.lock().unwrap().push((self.0, version));
    }
}
/// 延迟测量（dispatch_profile.rs 同款口径：batch mean + black_box，三批中位）。
fn median3<T>(mut op: impl FnMut() -> T, n: u64) -> f64 {
    let mut xs = [0.0f64; 3];
    for x in &mut xs {
        let t = Instant::now();
        for _ in 0..n {
            std::hint::black_box(op());
        }
        *x = t.elapsed().as_nanos() as f64 / n as f64;
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
    xs[1]
}

// ── P1-D2：in-flight Drop 不等待，后续拍不再开始，捕获图轮末释放 ────────────
//
// 真实 SyncStore 编排（ToyBus 同名 WIP 测试只证契约模型，此处证实现）：
// ① worker 内 dispatch(1)，A 的 publish 进入投递窗并会合钉住；
// ② 主线在 A 仍阻塞时注销票据——Drop 返回点先于放行，可证「Drop 不等待
//    在途调用」；票据 Drop 后捕获图未释放（投递缓冲仍持强引用）；
// ③ 放行 → 本拍完成 → 轮末 clear 释放捕获图（探针翻转）；
// ④ 下一拍 A 不再被调用，B 自版本 2 连续衔接。
#[test]
fn in_flight_drop_returns_before_completion_next_beat_skips_capture_released() {
    let store = Arc::new(Store::new(Counter, NoFx));
    let (entered_tx, entered_rx) = mpsc::sync_channel::<()>(0);
    let (release_tx, release_rx) = mpsc::sync_channel::<()>(0);
    let calls_a = Arc::new(AtomicU64::new(0));
    let dropped_a = Arc::new(AtomicBool::new(false));
    let gave_up = Arc::new(AtomicBool::new(false));
    let ta = store.subscribe_notify(GatedDropFlagSink {
        entered: Mutex::new(entered_tx),
        release: Mutex::new(release_rx),
        calls: Arc::clone(&calls_a),
        dropped: Arc::clone(&dropped_a),
        gave_up: Arc::clone(&gave_up),
    });
    let worker_store = Arc::clone(&store);
    let (done_tx, done_rx) = mpsc::sync_channel::<()>(0);
    let worker = std::thread::spawn(move || {
        worker_store.dispatch(1);
        done_tx.send(()).expect("test main alive");
    });
    entered_rx
        .recv_timeout(WAIT)
        .expect("A 未进入投递窗：投递未发生或实现死锁");
    // Drop 在独立线程执行并以会合通道报「已返回」：A 仍阻塞时 Drop 已返回
    // ⇒ 非等待式退订实证（若 Drop 等待在途调用，此处 5s 红灯）。
    let (drop_done_tx, drop_done_rx) = mpsc::sync_channel::<()>(0);
    let dropper = std::thread::spawn(move || {
        drop(ta);
        drop_done_tx.send(()).expect("test main alive");
    });
    drop_done_rx
        .recv_timeout(WAIT)
        .expect("票据 Drop 未在在途调用阻塞期间返回：Drop 退化为等待式");
    assert!(
        !dropped_a.load(Ordering::SeqCst),
        "在途期间捕获图不得释放：投递缓冲仍持强引用（非同步析构）"
    );
    release_tx.send(()).expect("在途调用未按期收到放行");
    done_rx
        .recv_timeout(WAIT)
        .expect("dispatch 未在放行后完成：投递环被退订污染");
    dropper.join().unwrap();
    worker.join().unwrap();
    assert!(
        !gave_up.load(Ordering::SeqCst),
        "在途调用未等到放行即放弃：编排失效"
    );
    assert!(
        dropped_a.load(Ordering::SeqCst),
        "轮末 clear 未释放捕获图：已退订 sink 滞留到下一拍（长闲 store 无限期滞留）"
    );
    // 后续拍：A 不再启动新调用；B（窗后登记）自下一拍连续。
    let seen_b = Arc::new(Mutex::new(Vec::new()));
    let _tb = store.subscribe_notify(RecordingSink(Arc::clone(&seen_b)));
    store.dispatch(2);
    assert_eq!(
        calls_a.load(Ordering::Relaxed),
        1,
        "in-flight 完成后不得再启动新投递（退订定点生效）"
    );
    assert_eq!(
        *seen_b.lock().unwrap(),
        vec![2],
        "下一拍版本衔接无跳号：退订不腐化注册表与水位"
    );
    assert_eq!(store.notify_published(), 2, "A×1（拍 1）+ B×1（拍 2）");
}

// ── P1-D3：析构在注册表锁外（票据 Drop 路径重入实证）────────────────────────
//
// 无在途调用时票据注销：remove_sink 先放表锁再 drop 最后强引用——析构里的
// 重入登记若被关进表锁即死锁（Mutex 非重入），bounded 会合点 5s 红灯。
#[test]
fn sink_destructor_reentrant_register_outside_table_lock_no_deadlock() {
    let store = Arc::new(Store::new(Counter, NoFx));
    let dropped = Arc::new(AtomicBool::new(false));
    let re_registered = Arc::new(Mutex::new(None));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let t = store.subscribe_notify(ReentrantOkSink {
        store: Arc::clone(&store),
        dropped: Arc::clone(&dropped),
        re_registered: Arc::clone(&re_registered),
        seen: Arc::clone(&seen),
    });
    store.dispatch(1);
    assert_eq!(*seen.lock().unwrap(), vec![1], "退订前在册逐拍必达");
    // 有界退订：析构重入登记若死锁，会合点 5s 红灯（挂死转红灯）。
    let (done_tx, done_rx) = mpsc::sync_channel::<()>(0);
    let dropper = std::thread::spawn(move || {
        drop(t);
        done_tx.send(()).expect("test main alive");
    });
    done_rx
        .recv_timeout(WAIT)
        .expect("票据 Drop 死锁：析构被关进注册表锁内");
    dropper.join().unwrap();
    assert!(
        dropped.load(Ordering::SeqCst),
        "票据 Drop 后析构未运行（捕获图滞留）"
    );
    assert!(
        re_registered.lock().unwrap().is_some(),
        "析构内重入登记未生效：重入路径损坏"
    );
    store.dispatch(2);
    assert_eq!(
        *seen.lock().unwrap(),
        vec![1, 2],
        "析构重入登记的 sink 自下一拍连续投递（版本衔接无跳号）"
    );
}

// ── P1-D2/D3：panic 摘除 + 票据 Drop 双重摘除，闸恰回落一次；析构锁外重入 ──
//
// panic fail-closed 摘除先跑一次（alive true→false、闸回落、表 retain）；
// 票据仍持槽位强引用——捕获图不随摘除提前释放（所有权语义：票据是最后
// 所有者）。票据 Drop 第二次走 remove_sink：alive 已 false，闸不得二次回落
// （下溢变异在此红灯）；析构此刻锁外重入登记（死锁变异在会合点 5s 红灯）。
// 轮末 clear 释放「票据已先亡」的滞留强引用由 in-flight 测试证同一路径。
#[test]
fn panicked_sink_double_removal_gate_exactly_once_destructor_reentrant() {
    let store = Arc::new(Store::new(Counter, NoFx));
    let calls = Arc::new(AtomicU64::new(0));
    let dropped = Arc::new(AtomicBool::new(false));
    let re_registered = Arc::new(Mutex::new(None));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let _t = store.subscribe_notify(ReentrantPanicSink {
        store: Arc::clone(&store),
        calls: Arc::clone(&calls),
        dropped: Arc::clone(&dropped),
        re_registered: Arc::clone(&re_registered),
        seen: Arc::clone(&seen),
    });
    // 有界 dispatch：析构若死锁，本拍永不返回——会合点 5s 红灯。
    let (done_tx, done_rx) = mpsc::sync_channel::<()>(0);
    let worker_store = Arc::clone(&store);
    let worker = std::thread::spawn(move || {
        worker_store.dispatch(1);
        done_tx.send(()).expect("test main alive");
    });
    done_rx
        .recv_timeout(WAIT)
        .expect("dispatch 未返回：投递环被 panic 摘除污染");
    worker.join().unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1, "毒口只被调用一次即摘除");
    assert_eq!(store.subscriber_panics(), 1, "panic 计数留痕");
    assert_eq!(store.notify_published(), 0, "panic 的投递不计入成本读侧");
    assert!(
        !dropped.load(Ordering::SeqCst),
        "票据仍持槽位强引用：摘除不得提前析构捕获图（所有权语义）"
    );
    assert!(
        re_registered.lock().unwrap().is_none(),
        "析构不得先于票据 Drop 运行"
    );
    // 票据 Drop：第二次 remove_sink（alive 已 false——闸不得二次回落），随后
    // 析构锁外重入登记。死锁/下溢变异在会合点 5s 红灯。
    let (done2_tx, done2_rx) = mpsc::sync_channel::<()>(0);
    let dropper = std::thread::spawn(move || {
        drop(_t);
        done2_tx.send(()).expect("test main alive");
    });
    done2_rx
        .recv_timeout(WAIT)
        .expect("票据 Drop 死锁：摘除路径把析构关进注册表锁内");
    dropper.join().unwrap();
    assert!(
        dropped.load(Ordering::SeqCst),
        "票据 Drop 后捕获图未释放（滞留变异）"
    );
    assert!(
        re_registered.lock().unwrap().is_some(),
        "析构内重入登记未生效：锁外重入路径损坏"
    );
    store.dispatch(2);
    assert_eq!(
        *seen.lock().unwrap(),
        vec![2],
        "析构重入登记的 sink 自下一拍连续投递（不补发本拍，闸未下溢）"
    );
    assert_eq!(store.notify_published(), 1, "仅拍 2 的成功投递计成本");
}

// ── 所有权释放边界：Store Drop 后注册表按所有权释放，票据可外存活 ───────────
//
// 票据仅持槽位/表/闸的 Arc（不回指 StoreInner）：store 先亡票据后亡是合法
// 持有序；捕获图只在最后一位所有者离场时释放。
#[test]
fn store_drop_releases_capture_graph_by_ownership() {
    let dropped = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicU64::new(0));
    let ticket;
    {
        let store = Store::new(Counter, NoFx);
        ticket = store.subscribe_notify(DropFlagSink {
            calls: Arc::clone(&calls),
            dropped: Arc::clone(&dropped),
        });
        store.dispatch(1);
    }
    // store 已 Drop：注册表/StoreInner（含收集缓冲）按所有权释放；票据仍持
    // 槽位强引用——sink 不得先行析构。
    assert_eq!(calls.load(Ordering::Relaxed), 1, "store 存活期间逐拍必达");
    assert!(
        !dropped.load(Ordering::SeqCst),
        "store Drop 后票据仍持强引用：捕获图不得提前释放"
    );
    drop(ticket);
    assert!(
        dropped.load(Ordering::SeqCst),
        "最后一位所有者离场后捕获图未释放"
    );
}

// ── N 梯度证据：dispatch 延迟随订阅数线性（票面性能验收的 tests 内计口径）──
//
// 票面 `observability/notify_dispatch` 的 Criterion 基准（OLD/NEW 配对、
// 预注册 MDE）归基准波次；本测按 dispatch_profile 同款口径给 N=0/1/8/64/256
// 的 dispatch 延迟读数与结构性闸门（拦 O(N²)/表锁进热路径类回归，不设绝对
// 性能断言——CI 噪声下绝对值断言恒抖）。
#[test]
fn dispatch_latency_n_gradient_0_1_8_64_256() {
    let store = Arc::new(Store::new(Counter, NoFx));
    let mut tickets: Vec<Subscription<u64>> = Vec::new();
    let mut counters: Vec<Arc<AtomicU64>> = Vec::new();
    let n_iters = 50_000u64;
    let mut prev_ns = 0.0;
    for n in [0usize, 1, 8, 64, 256] {
        while counters.len() < n {
            let c = Arc::new(AtomicU64::new(0));
            counters.push(Arc::clone(&c));
            tickets.push(store.subscribe_notify(GradientSink(c)));
        }
        let baseline: Vec<u64> = counters.iter().map(|c| c.load(Ordering::Relaxed)).collect();
        for _ in 0..5_000 {
            store.dispatch(1);
        }
        let beats = 5_000u64 + 3 * n_iters;
        let ns = median3(|| store.dispatch(1), n_iters);
        println!("notify_dispatch N={n}: {ns:.1} ns/dispatch");
        // 全口接线自证：每个投递口都收到本档全部拍（基线差值口径——sink 跨档
        // 常驻，计数累积）。
        for (i, c) in counters.iter().enumerate() {
            assert_eq!(
                c.load(Ordering::Relaxed) - baseline[i],
                beats,
                "N={n} 档投递口 #{i} 漏拍：梯度读数失效"
            );
        }
        if n > 0 {
            let marginal = (ns - prev_ns) / n as f64;
            println!("notify_dispatch N={n}: 边际 {marginal:.1} ns/sink");
            // 宽松结构闸（同 async_notify::zero_subscriber_dispatch_not_regressed
            // 口径：绝对锚归 dispatch_profile/基准波次，CI 噪声下绝对值断言恒抖
            // ——默认面含 pool/memgov 常量开销，实测每口边际可达数百 ns）。
            // 本闸只拦病态形态（O(N²) 扫描/每拍重收集）：那会把边际顶到 µs
            // 量级，与 1µs 闸仍隔一个数量级以上。
            assert!(
                marginal < 1_000.0,
                "N={n} 每口边际 {marginal}ns：投递窗出现超线性/锁内回归"
            );
        } else {
            assert!(
                ns < 5_000.0,
                "零订阅 dispatch 结构性回退：{ns}ns（门控快路径）"
            );
        }
        prev_ns = ns;
    }
}

// ── N 梯度证据：subscribe/drop 生命周期 churn（票据验收「连续 churn」行）────
//
// 每档 N 个常驻 NullSink（ZST，零捕获分配）+ 度量「再订阅即注销」单周期
// 成本：登记入表 + 闸自增 + 退订 retain O(表长)。结构闸只拦病态回归
// （表锁外的每周期分配风暴/全局扫描），不设绝对性能断言。
#[test]
fn subscribe_drop_churn_gradient_1_8_64_256() {
    let store = Arc::new(Store::new(Counter, NoFx));
    let n_iters = 20_000u64;
    for n in [1usize, 8, 64, 256] {
        let mut resident: Vec<Subscription<u64>> = Vec::with_capacity(n);
        for _ in 0..n {
            resident.push(store.subscribe_notify(NullSink));
        }
        for _ in 0..2_000 {
            drop(store.subscribe_notify(NullSink));
        }
        let ns = median3(
            || {
                drop(store.subscribe_notify(NullSink));
            },
            n_iters,
        );
        println!("subscribe_drop_churn N={n}: {ns:.1} ns/cycle");
        // 结构闸：登记+退订是 O(表长) 内存扫描 + 两次表锁 + 闸自增减，N=256
        // 预期 ~µs 量级；20µs 闸与病态回归（每周期分配风暴/全表重排）隔一个
        // 数量级。
        assert!(
            ns < 20_000.0,
            "N={n} churn 周期 {ns}ns：注册表生命周期出现结构性回归"
        );
    }
}
// ── 交错证据：多 sink 同拍同版本、跨口登记序（真实注册表侧）────────────────
//
// ToyBus 同名契约测只证模型（G13-D6 双层映射）；此处证真实 SyncStore 的投递
// 段逐口顺序遍历登记表：同拍同版本、跨口不乱序、逐拍版本严格递增。
#[test]
fn multi_sink_same_beat_same_version_delivered_in_registration_order() {
    let store = Store::new(Counter, NoFx);
    let ring: Arc<Mutex<Vec<(&'static str, u64)>>> = Arc::new(Mutex::new(Vec::new()));
    let _t1 = store.subscribe_notify(NamedSink("first", Arc::clone(&ring)));
    let _t2 = store.subscribe_notify(NamedSink("second", Arc::clone(&ring)));
    let _t3 = store.subscribe_notify(NamedSink("third", Arc::clone(&ring)));
    store.dispatch(1);
    store.dispatch(2);
    assert_eq!(
        *ring.lock().unwrap(),
        vec![
            ("first", 1),
            ("second", 1),
            ("third", 1),
            ("first", 2),
            ("second", 2),
            ("third", 2),
        ],
        "同拍同版本且跨口按登记序；逐拍版本严格递增（并发 dispatch 版本面另测）"
    );
    assert_eq!(store.notify_published(), 6, "3 sink × 2 拍全成功计成本");
}
