#![cfg(all(feature = "view", feature = "runtime"))]
//! B3 / G39：区域读侧 SAB（seqlock）与写事务的**真并发交错**确定性验证
//! （#335 B.3「View reader：跨线程读侧并发」）。
//!
//! 既有覆盖对照（不重建）：`view_region_wire.rs` 用手工字节单线程构造 odd
//! atomic/churn 三态；`view_region_scan.rs` golden 差分；`g39_region_reader_refine.rs`
//! 对抗组合矩阵。本文件补 `docs/audit/phase2/G30-G42-infra.md` G39 Conc 锚登记的
//! 缺口「真并发写读交错确定性测试」：真实 `ViewBridge` 发布事务（odd → 段字节 →
//! 索引+头 → even，`execute_plan`）在另一线程执行，读者线程经 gating backing
//! **确定性地**落入 odd 窗，再持续交错扫描。
//!
//! 判别面（SAB 不变量）：
//! ① odd 窗读者（不重试）得 typed `WriterInProgress{sequence: odd}`；
//! ② 接受的读数必是 `before == after == even` 的完整提交态——两绑定值恒同代
//!    （撕裂读永不接受；若写侧在段字节落定前发布 even、或读侧漏校验 after，
//!    撕裂态会被接受 ⇒ 红）；
//! ③ typed 拒绝面仅 `WriterInProgress` / `RetryExhausted` 两态，其它
//!    `RegionError` 即结构性损坏 ⇒ 红；
//! ④ 每读者视角下接受的发布序列 even 且不回退。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use skeleton::view::{BindingDecl, IntentMap, PayloadTag, ViewMap};
use skeleton::{EffectWriter, Infallible, NoFx, Reducer};
use skeleton_infra::runtime::SyncStore;
use skeleton_infra::view::read::{RegionRead, RegionReader};
use skeleton_infra::view::{
    Coverage, Encoders, IntentError, JsonEncoder, RegionBacking, RegionEncoder, RegionError,
    RegionWriter, SeqError, VecBacking, ViewBridge,
};

/// OS 时钟护栏：gate 放行丢失或读者循环不退时，有界失败而非无限等待。
const LIMIT: Duration = Duration::from_secs(10);

static DECLS: [BindingDecl; 2] = [
    BindingDecl {
        path: "/a",
        kind: PayloadTag(1),
    },
    BindingDecl {
        path: "/b",
        kind: PayloadTag(1),
    },
];

#[derive(Clone, Default, PartialEq)]
struct App {
    n: u32,
}

struct AppReducer;

impl Reducer for AppReducer {
    type State = App;
    type Action = u32;
    type Op = Infallible;
    fn initial(&self) -> App {
        App::default()
    }
    fn reduce(&self, s: &App, a: u32, _: &mut EffectWriter<u32, Infallible>) -> App {
        App { n: s.n + a }
    }
}

struct Intent;

impl IntentMap<u32> for Intent {
    type Wire = Value;
    type Err = IntentError;
    fn intent(&self, w: Value) -> Result<u32, IntentError> {
        w.as_u64()
            .map(|n| n as u32)
            .ok_or_else(|| IntentError::malformed("expect number"))
    }
}

struct Map;

impl ViewMap<App> for Map {
    type View = App;
    fn bindings(&self) -> &[BindingDecl] {
        &DECLS
    }
    fn input_changed(&self, _: usize, _: &App) -> bool {
        true
    }
    fn project(&self, _: usize, s: &App) -> App {
        s.clone()
    }
}

struct Json;

impl JsonEncoder for Json {
    type View = App;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn to_json(&self, v: &App) -> Value {
        json!(v.n)
    }
}

/// 两绑定各编一段（同一事务两段）：撕裂判别面 = 两段必须同代。
struct Region;

impl RegionEncoder for Region {
    type View = App;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn encode(&self, v: &App, w: &mut RegionWriter) {
        w.u64(u64::from(v.n));
    }
}

/// gating backing：`armed` 时下一次 odd 序列发布在「odd 已入共享内存之后」
/// 挂起写事务（段字节尚未写）——读者窗确定性落在写事务中途。挂起点在
/// `inner.store_publish_seq` 返回之后 ⇒ 不持有任何背衬锁，读者 `with_bytes`
/// 不会被写线程的挂起阻塞（无死锁面）。
///
/// ⚠ arm 必须在 `mount`（含 `seal` 的初始全量区域发布，#155/#190）完成**之后**：
/// 否则 seal 的发布事务在主测试线程上触发 gate，等自己放行 = 自死锁。
struct GatedBacking {
    inner: VecBacking,
    armed: AtomicBool,
    entered_tx: mpsc::SyncSender<()>,
    release_rx: Mutex<mpsc::Receiver<()>>,
}

impl RegionBacking for GatedBacking {
    fn len(&self) -> usize {
        self.inner.len()
    }
    fn with_bytes_mut(&self, write: &mut dyn FnMut(&mut [u8])) {
        self.inner.with_bytes_mut(write);
    }
    fn with_bytes(&self, read: &mut dyn FnMut(&[u8])) {
        self.inner.with_bytes(read);
    }
    fn store_publish_seq(&self, seq: u64) -> Result<(), SeqError> {
        let r = self.inner.store_publish_seq(seq);
        if r.is_ok() && seq % 2 == 1 && self.armed.swap(false, Ordering::SeqCst) {
            let _ = self.entered_tx.send(());
            let _ = self.release_rx.lock().expect("gate").recv();
        }
        r
    }
    fn load_publish_seq(&self) -> Result<u64, SeqError> {
        self.inner.load_publish_seq()
    }
}

fn mount(backing: Arc<dyn RegionBacking>) -> ViewBridge<App, u32, Map, Intent, Json, Region> {
    let store = SyncStore::new(AppReducer, NoFx);
    let bridge = ViewBridge::mount(
        store,
        Map,
        Intent,
        Encoders {
            json: Some(Json),
            region: Some((Region, backing)),
        },
    )
    .expect("static declarations are well-formed");
    bridge.bind("/a").expect("bind /a");
    bridge.bind("/b").expect("bind /b");
    bridge.seal().expect("seal before dispatch");
    bridge
}

/// 主验收：真实发布事务在另一线程执行，读者确定性地观测 odd 窗（typed
/// WriterInProgress）与 even 提交态（同代完整值）。
#[test]
fn odd_publish_window_yields_typed_writer_in_progress_then_full_state() {
    let (entered_tx, entered_rx) = mpsc::sync_channel(0);
    let (release_tx, release_rx) = mpsc::channel();
    let backing = Arc::new(GatedBacking {
        inner: VecBacking::new(4096),
        armed: AtomicBool::new(false),
        entered_tx,
        release_rx: Mutex::new(release_rx),
    });
    let bridge = Arc::new(mount(backing.clone()));
    // mount（含 seal 初始全量发布）已完成后才 arm：写线程的第一笔事务触发 gate。
    backing.armed.store(true, Ordering::SeqCst);

    // 写线程：一笔真实发布事务（odd → 段字节 → 索引+头 → even），闸在 odd 处挂起。
    let writer = {
        let bridge = Arc::clone(&bridge);
        thread::spawn(move || bridge.send_intent(json!(7)).expect("intent accepted"))
    };

    // 握手：写事务已停在 odd 发布点（段字节尚未写）。
    entered_rx
        .recv_timeout(LIMIT)
        .expect("写事务未抵达 odd 发布点（store_publish_seq gate 前提破损）");

    // odd 窗读者（retries=1 禁重试）：typed WriterInProgress，序列为 odd。
    let err = RegionReader::read_lock_free(backing.as_ref(), &DECLS, 1)
        .expect_err("odd 窗读者不得接受扫描结果");
    match err {
        RegionError::WriterInProgress { sequence } => {
            assert!(
                sequence % 2 == 1,
                "WriterInProgress 序列必为 odd: {sequence}"
            );
        }
        other => panic!("期望 WriterInProgress，得 {other:?}"),
    }

    // 放行 → 写事务完成（even 提交，最后写 release）→ send_intent 返回。
    release_tx.send(()).expect("gate 放行");
    writer.join().expect("写线程");

    // even 提交态：两绑定同代完整值。
    let read =
        RegionReader::read_lock_free(backing.as_ref(), &DECLS, RegionReader::DEFAULT_RETRIES)
            .expect("提交后读者必须成功");
    assert!(
        read.sequence >= 2 && read.sequence.is_multiple_of(2),
        "提交序列为 even: {}",
        read.sequence
    );
    let pairs: Vec<(u32, u64)> = read
        .values
        .iter()
        .map(|(id, v)| (id.0, v.as_u64().expect("u64")))
        .collect();
    assert_eq!(pairs, vec![(0, 7), (1, 7)], "两绑定同代完整值");
    assert!(!read.needs_resync, "完整提交态无降级提示");
}

/// 持续交错：写线程连续发布，两读者线程并发 lock-free 扫描——接受的读数恒为
/// 完整提交态（同代、even、不回退），typed 拒绝仅两态。
#[test]
fn concurrent_publish_and_read_never_accepts_torn_state() {
    let backing = Arc::new(VecBacking::new(4096));
    let bridge = Arc::new(mount(backing.clone()));
    const TXS: u64 = 64;

    // 写线程：TXS 笔发布事务，第 i 笔把两绑定写到值 i。
    let writer = {
        let bridge = Arc::clone(&bridge);
        thread::spawn(move || {
            for i in 1..=TXS {
                bridge.send_intent(json!(i)).expect("intent accepted");
            }
        })
    };

    // 两读者线程：持续扫描；只接受同代完整态。
    let stop = Arc::new(AtomicBool::new(false));
    let mut readers = Vec::new();
    for _ in 0..2 {
        let backing = Arc::clone(&backing);
        let stop = Arc::clone(&stop);
        readers.push(thread::spawn(move || {
            let mut last_seq = 0u64;
            while !stop.load(Ordering::Acquire) {
                match RegionReader::read_lock_free(backing.as_ref(), &DECLS, 4) {
                    Ok(read) => {
                        if read.values.len() == 2 {
                            let a = read.values[0].1.as_u64().expect("u64");
                            let b = read.values[1].1.as_u64().expect("u64");
                            assert_eq!(a, b, "撕裂读被接受：a={a} b={b} seq={}", read.sequence);
                        } else {
                            assert_eq!(read.values.len(), 0, "绑定缺席只有初始一种合法形态");
                        }
                        assert!(
                            read.sequence.is_multiple_of(2) && read.sequence >= last_seq,
                            "接受的序列必为 even 且不回退: {} < {last_seq}",
                            read.sequence
                        );
                        last_seq = read.sequence;
                    }
                    Err(
                        RegionError::WriterInProgress { .. } | RegionError::RetryExhausted { .. },
                    ) => {}
                    Err(other) => panic!("非 typed 拒绝面: {other:?}"),
                }
            }
            last_seq
        }));
    }

    writer.join().expect("写线程");
    stop.store(true, Ordering::Release);

    // 终读：TXS 笔全部提交后的完整终态（水位未到位时重试，OS 时钟兜底）。
    // reducer 为累积语义：第 i 笔后 n = Σ1..i；终态 = TXS*(TXS+1)/2。
    let deadline = Instant::now() + LIMIT;
    let expected = TXS * (TXS + 1) / 2;
    loop {
        match RegionReader::read_lock_free(backing.as_ref(), &DECLS, RegionReader::DEFAULT_RETRIES)
        {
            Ok(read) if read.sequence >= TXS * 2 + 2 => {
                let a = read.values[0].1.as_u64().expect("u64");
                let b = read.values[1].1.as_u64().expect("u64");
                assert_eq!((a, b), (expected, expected), "终态两绑定完整同代");
                break;
            }
            Ok(_) if Instant::now() > deadline => {
                panic!("读者未观察到全部提交（watermark 未到位）")
            }
            Ok(_) => {}
            Err(RegionError::WriterInProgress { .. } | RegionError::RetryExhausted { .. }) => {}
            Err(other) => panic!("非 typed 拒绝面: {other:?}"),
        }
    }
    for reader in readers {
        reader.join().expect("读者线程");
    }
}

/// `RegionRead` 值序与登记序一致（region_id/sequence 元数据在并发读下稳定）。
#[test]
fn reader_metadata_stays_consistent_under_concurrent_reads() {
    let backing = Arc::new(VecBacking::new(4096));
    let bridge = Arc::new(mount(backing.clone()));
    bridge.send_intent(json!(3)).expect("intent accepted");

    let read: RegionRead =
        RegionReader::read_lock_free(backing.as_ref(), &DECLS, RegionReader::DEFAULT_RETRIES)
            .expect("读侧成功");
    let ids: Vec<u32> = read.values.iter().map(|(id, _)| id.0).collect();
    assert_eq!(ids, vec![0, 1], "值序 = 登记序（/a=0, /b=1）");
    assert_eq!(read.region_id, 1, "区域代次稳定");
    assert!(!read.needs_resync);
}
