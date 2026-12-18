#![cfg(feature = "view")]
//! G38 整改公共面验收（issue#314）：RegionBacking conformance suite（D1）、
//! 双通道失败矩阵（D2）、Coverage 契约（D4）、region rollover 消费者契约（D5）、
//! reader 对 backing panic 的 contain（D1 last-known-good 面）。
//! 耗尽注入（cell generation / region_id / 桥水位）需私有态，在 src 同模块单测：
//! `view::g38_exhaustion_fail_closed`。既有单行证据（encoder panic contained、
//! capacity exhausted keeps last-known-good、backing without atomic rejected）在
//! `view_region_wire.rs` 不重建；本文件把它们组合成交互矩阵行并补缺口。

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use skeleton::view::region_layout::{
    ENTRY_LEN, ENTRY_OFFSET_OFFSET, HEADER_LEN, INDEX_OFFSET_V1, OFFSET_BINDING_COUNT,
    OFFSET_INDEX_OFFSET, OFFSET_PUBLISH_SEQ, OFFSET_REGION_ID,
};
use skeleton::view::{BindingDecl, IntentMap, PayloadTag, ViewMap};
use skeleton::{EffectWriter, Infallible, NoFx, Reducer};
use skeleton_infra::runtime::SyncStore;
use skeleton_infra::view::read::{RawValue, RegionRead, RegionReader};
use skeleton_infra::view::{
    Coverage, Encoders, IntentError, JsonEncoder, RegionBacking, RegionEncoder, RegionError,
    RegionFailure, RegionWriter, SealError, SeqError, VecBacking, ViewBridge,
};

// ── 夹具 ──

#[derive(Clone, Default)]
struct App {
    count: u32,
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
        App { count: s.count + a }
    }
}

/// 双绑定宽面：/count 与 /echo，每拍全变（矩阵行聚焦通道行为而非变更过滤）。
struct Map2;

impl ViewMap<App> for Map2 {
    type View = u32;
    fn bindings(&self) -> &[BindingDecl] {
        const DECLS: &[BindingDecl] = &[
            BindingDecl {
                path: "/count",
                kind: PayloadTag(1),
            },
            BindingDecl {
                path: "/echo",
                kind: PayloadTag(1),
            },
        ];
        DECLS
    }
    fn project(&self, index: usize, s: &App) -> u32 {
        s.count.wrapping_mul(1_000).wrapping_add(index as u32)
    }
    fn input_changed(&self, _index: usize, _s: &App) -> bool {
        true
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

/// JSON 编码器模式注入（seal 不跑 to_json；take_patches/snapshot_doc 跑）。
#[derive(Clone, Copy, PartialEq)]
enum JMode {
    Ok,
    Panic,
}

struct SwitchJson {
    mode: Mutex<JMode>,
}

impl JsonEncoder for SwitchJson {
    type View = u32;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn to_json(&self, v: &u32) -> Value {
        assert!(
            *self.mode.lock().expect("jmode poisoned") == JMode::Ok,
            "injected json encoder panic"
        );
        json!(v)
    }
}

/// region 编码器模式注入（Ok/Panic/Empty 三态，矩阵行运行期切换）。
#[derive(Clone, Copy, PartialEq)]
enum RMode {
    Ok,
    Panic,
    Empty,
}

struct SwitchEnc {
    mode: Mutex<RMode>,
}

impl RegionEncoder for SwitchEnc {
    type View = u32;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn encode(&self, v: &u32, w: &mut RegionWriter) {
        match *self.mode.lock().expect("rmode poisoned") {
            RMode::Ok => w.u64(u64::from(*v)),
            RMode::Panic => panic!("injected region encoder panic"),
            RMode::Empty => {} // 零输出 = 编码器故障（NotSingleTlv）
        }
    }
}

/// 只覆盖 /count（Coverage::Only 形态；/echo 由 region 侧覆盖的合法组合）。
struct JsonOnlyCount;

impl JsonEncoder for JsonOnlyCount {
    type View = u32;
    fn covers(&self) -> Coverage {
        Coverage::Only(&["/count"])
    }
    fn to_json(&self, v: &u32) -> Value {
        json!(v)
    }
}

fn build<J, R>(
    json: Option<J>,
    region: Option<(R, Arc<dyn RegionBacking>)>,
) -> ViewBridge<App, u32, Map2, Intent, J, R>
where
    J: JsonEncoder<View = u32> + Send + Sync + 'static,
    R: RegionEncoder<View = u32> + Send + Sync + 'static,
{
    let bridge = ViewBridge::mount(
        SyncStore::new(AppReducer, NoFx),
        Map2,
        Intent,
        Encoders { json, region },
    )
    .expect("static declarations are well-formed");
    for path in ["/count", "/echo"] {
        bridge.bind(path).expect("declared + covered");
    }
    bridge
}

fn sealed<J, R>(
    json: Option<J>,
    region: Option<(R, Arc<dyn RegionBacking>)>,
) -> ViewBridge<App, u32, Map2, Intent, J, R>
where
    J: JsonEncoder<View = u32> + Send + Sync + 'static,
    R: RegionEncoder<View = u32> + Send + Sync + 'static,
{
    let bridge = build(json, region);
    bridge.seal().expect("seal before dispatch");
    bridge
}

fn decls2() -> Vec<BindingDecl> {
    vec![
        BindingDecl {
            path: "/count",
            kind: PayloadTag(1),
        },
        BindingDecl {
            path: "/echo",
            kind: PayloadTag(1),
        },
    ]
}

fn read_region(backing: &dyn RegionBacking) -> RegionRead {
    let d = decls2();
    RegionReader::read_lock_free(backing, &d, 8).expect("valid region")
}

/// 消费侧索引 offsets 直读（换区失效证据：旧 offsets 缓存必须丢弃）。
fn index_offsets(backing: &dyn RegionBacking) -> Vec<u64> {
    let mut buf = Vec::new();
    backing.with_bytes(&mut |bytes| buf = bytes.to_vec());
    let count = u32::from_le_bytes(
        buf[OFFSET_BINDING_COUNT..OFFSET_INDEX_OFFSET]
            .try_into()
            .expect("4 bytes"),
    ) as usize;
    (0..count)
        .map(|i| {
            let at = INDEX_OFFSET_V1 as usize + ENTRY_LEN * i;
            u64::from_le_bytes(
                buf[at + ENTRY_OFFSET_OFFSET..at + ENTRY_OFFSET_OFFSET + 8]
                    .try_into()
                    .expect("8 bytes"),
            )
        })
        .collect()
}

// ── D1：RegionBacking conformance suite ──

/// conformance 主体：任何打算启用 lock-free region 的 backing 必须全过
/// （固定容量、字节视图一致、序列同址/对齐、Release/Acquire、odd/even 可见性、
/// 顺序写不丢失）。第三方 backing 未通过本套件不得启用 lock-free（G38-D1）。
fn assert_backing_conformance(b: &dyn RegionBacking) {
    // 固定容量（地址稳定的硬前提）。
    let len0 = b.len();
    assert!(len0 >= HEADER_LEN + ENTRY_LEN, "至少容得下 header+单条目");
    assert_eq!(b.len(), len0, "固定容量：len 恒定");
    assert!(!b.is_empty());
    // 字节视图一致：with_bytes_mut 写入 → with_bytes 读出同值（同一数据源）。
    b.with_bytes_mut(&mut |buf| buf[0] = 0xAB);
    let mut seen = 0u8;
    b.with_bytes(&mut |bytes| seen = bytes[0]);
    assert_eq!(seen, 0xAB, "读视图与写视图同一内存");
    // 序列同址/对齐：原子 store → header 字节 8..16 出现同值（拷贝形 backing 以
    // 同临界区镜像兑现同址承诺）；load 与 store 同源。
    b.store_publish_seq(0x1234_5678_9ABC_DEF0)
        .expect("atomic seq");
    let mut hdr = [0u8; 8];
    b.with_bytes(&mut |bytes| hdr.copy_from_slice(&bytes[OFFSET_PUBLISH_SEQ..OFFSET_REGION_ID]));
    assert_eq!(
        u64::from_le_bytes(hdr),
        0x1234_5678_9ABC_DEF0,
        "序列字与 header 字节 8..16 是同一共享位置"
    );
    assert_eq!(
        b.load_publish_seq().expect("load seq"),
        0x1234_5678_9ABC_DEF0
    );
    // odd/even 可见性：seqlock 两相读者都能看到。
    b.store_publish_seq(7).expect("odd");
    assert_eq!(b.load_publish_seq().expect("load") % 2, 1);
    b.store_publish_seq(8).expect("even");
    assert_eq!(b.load_publish_seq().expect("load") % 2, 0);
    // 两次 with_bytes_mut 调用都持久（调用之间不是事务边界——事务边界是
    // publish-sequence 的 odd→even；conformance 钉「顺序写不丢失」）。
    b.with_bytes_mut(&mut |buf| buf[1] = 0x11);
    b.with_bytes_mut(&mut |buf| buf[2] = 0x22);
    let mut pair = [0u8; 2];
    b.with_bytes(&mut |bytes| {
        pair.copy_from_slice(&bytes[1..3]);
    });
    assert_eq!(pair, [0x11, 0x22]);
}

/// 宿主自持原子 + 字节镜像的自定义 backing 形态（独立于 VecBacking 的第二实现，
/// 证明 conformance 套件对任意合规实现成立）。
struct MirrorBacking {
    buf: Mutex<Vec<u8>>,
    seq: AtomicU64,
}

impl RegionBacking for MirrorBacking {
    fn len(&self) -> usize {
        self.buf.lock().expect("mirror poisoned").len()
    }
    fn with_bytes_mut(&self, write: &mut dyn FnMut(&mut [u8])) {
        write(&mut self.buf.lock().expect("mirror poisoned"));
    }
    fn with_bytes(&self, read: &mut dyn FnMut(&[u8])) {
        read(&self.buf.lock().expect("mirror poisoned"));
    }
    fn store_publish_seq(&self, seq: u64) -> Result<(), SeqError> {
        let mut buf = self.buf.lock().expect("mirror poisoned");
        if buf.len() < OFFSET_REGION_ID {
            return Err(SeqError::Failed);
        }
        buf[OFFSET_PUBLISH_SEQ..OFFSET_REGION_ID].copy_from_slice(&seq.to_le_bytes());
        self.seq.store(seq, Ordering::Release);
        Ok(())
    }
    fn load_publish_seq(&self) -> Result<u64, SeqError> {
        Ok(self.seq.load(Ordering::Acquire))
    }
}

#[test]
fn backing_conformance_passes_on_default_and_custom_backings() {
    let vec_backing = VecBacking::new(256);
    assert_backing_conformance(&vec_backing);
    let mirror = MirrorBacking {
        buf: Mutex::new(vec![0u8; 256]),
        seq: AtomicU64::new(0),
    };
    assert_backing_conformance(&mirror);
}

/// 默认 trait 实现（Unsupported）= 不合格 lock-free backing 的判据：conformance
/// 在序列能力探测上拒绝启用（G38-D1：未通过不得启用 lock-free region）。
#[test]
fn backing_without_atomic_sequence_is_ineligible_for_lock_free() {
    struct NoSeq {
        buf: Mutex<Vec<u8>>,
    }
    impl RegionBacking for NoSeq {
        fn len(&self) -> usize {
            self.buf.lock().expect("noseq poisoned").len()
        }
        fn with_bytes_mut(&self, write: &mut dyn FnMut(&mut [u8])) {
            write(&mut self.buf.lock().expect("noseq poisoned"));
        }
        fn with_bytes(&self, read: &mut dyn FnMut(&[u8])) {
            read(&self.buf.lock().expect("noseq poisoned"));
        }
        // store/load_publish_seq 用默认实现 = Unsupported。
    }
    let b = NoSeq {
        buf: Mutex::new(vec![0u8; 256]),
    };
    assert!(
        b.load_publish_seq().is_err(),
        "无原子序列能力 = lock-free 不合格"
    );
}

/// 跨线程 Release/Acquire：写线程 store，读线程经信号同步后必可见（bounded
/// 等待，禁无限等）。
#[test]
fn backing_sequence_release_acquire_across_threads() {
    let backing = Arc::new(VecBacking::new(256));
    let (tx, rx) = mpsc::channel();
    let (tx2, rx2) = mpsc::channel();
    let w = Arc::clone(&backing);
    thread::spawn(move || {
        rx.recv().expect("start signal");
        w.store_publish_seq(101).expect("store odd");
        tx2.send(()).expect("odd published");
        rx.recv().expect("continue signal");
        w.store_publish_seq(102).expect("store even");
        tx2.send(()).expect("even published");
    });
    tx.send(()).expect("start");
    rx2.recv_timeout(Duration::from_secs(5))
        .expect("odd signal");
    let deadline = Instant::now() + Duration::from_secs(5);
    while backing.load_publish_seq().expect("load") != 101 {
        assert!(Instant::now() < deadline, "Release store 不可见（5s 界）");
        thread::yield_now();
    }
    tx.send(()).expect("continue");
    rx2.recv_timeout(Duration::from_secs(5))
        .expect("even signal");
    while backing.load_publish_seq().expect("load") != 102 {
        assert!(
            Instant::now() < deadline,
            "第二次 Release store 不可见（5s 界）"
        );
        thread::yield_now();
    }
}

/// backing 回调 panic 的 reader contain（last-known-good 面）：panic 不穿出
/// `read_lock_free`，折成 typed `BackingPanicked`（op 可归因）。
#[test]
fn reader_contains_backing_panics_as_typed_failures() {
    struct PanicOnRead {
        inner: VecBacking,
        arm: AtomicBool,
    }
    impl RegionBacking for PanicOnRead {
        fn len(&self) -> usize {
            self.inner.len()
        }
        fn with_bytes_mut(&self, write: &mut dyn FnMut(&mut [u8])) {
            self.inner.with_bytes_mut(write);
        }
        fn with_bytes(&self, read: &mut dyn FnMut(&[u8])) {
            assert!(!self.arm.load(Ordering::SeqCst), "injected read panic");
            self.inner.with_bytes(read);
        }
        fn store_publish_seq(&self, seq: u64) -> Result<(), SeqError> {
            self.inner.store_publish_seq(seq)
        }
        fn load_publish_seq(&self) -> Result<u64, SeqError> {
            self.inner.load_publish_seq()
        }
    }
    let b = Arc::new(PanicOnRead {
        inner: VecBacking::new(256),
        arm: AtomicBool::new(true),
    });
    let d = decls2();
    let err = RegionReader::read_lock_free(b.as_ref(), &d, 2).expect_err("panic contained");
    assert!(
        matches!(err, RegionError::BackingPanicked { op: "with_bytes" }),
        "panic 必须 contain 成 typed BackingPanicked{{op}}"
    );
}

// ── D2：双通道失败矩阵 ──

/// 行① 双通道健康：JSON patch 交付、region version 推进、coverage 完整（resync
/// 假）、last-known-good 即最新值、region_id 稳定。
#[test]
fn matrix_row_healthy_dual_channel() {
    let backing: Arc<dyn RegionBacking> = Arc::new(VecBacking::new(4096));
    let bridge = sealed(
        Some(SwitchJson {
            mode: Mutex::new(JMode::Ok),
        }),
        Some((
            SwitchEnc {
                mode: Mutex::new(RMode::Ok),
            },
            Arc::clone(&backing),
        )),
    );
    let v0 = bridge.region_version();
    bridge.send_intent(json!(5)).expect("dispatch");
    let batch = bridge.take_patches();
    assert_eq!(batch.patches.len(), 2, "双绑定全交付");
    assert!(!batch.resync, "完整 coverage ⇒ 无 resync 提示");
    assert!(batch.to_version > batch.from_version, "水位推进");
    assert!(bridge.region_version() > v0, "region even 推进");
    assert_eq!(bridge.region_failure(), None);
    let rd = read_region(backing.as_ref());
    assert_eq!(rd.values.len(), 2);
    assert_eq!(bridge.region_id(), 1);
}

/// 行② JSON 编码 panic：整批原子失败（不交付半成品、交付游标不推进）；region
/// 通道独立推进；毒化经 resync/snapshot 修复路径显形且可恢复（切回 Ok 编码器）。
#[test]
fn matrix_row_json_encoder_panic() {
    let backing: Arc<dyn RegionBacking> = Arc::new(VecBacking::new(4096));
    let jmode = Arc::new(Mutex::new(JMode::Panic));
    let bridge = sealed(
        Some(SwitchJsonHandle(Arc::clone(&jmode))),
        Some((
            SwitchEnc {
                mode: Mutex::new(RMode::Ok),
            },
            Arc::clone(&backing),
        )),
    );
    let region_v_at_seal = bridge.region_version();
    bridge.send_intent(json!(5)).expect("dispatch");
    let batch = bridge.take_patches();
    assert!(batch.patches.is_empty(), "禁半成品交付");
    assert!(batch.resync, "毒化可见");
    assert_eq!(batch.to_version, batch.from_version, "交付游标不推进");
    // region 通道不受 JSON panic 影响（独立编码路径；seal 已提交初始全量）。
    assert!(bridge.region_version() >= region_v_at_seal);
    assert_eq!(bridge.region_failure(), None);
    // 消费者决策：resync ⇒ 拉 snapshot；切回正常编码器后修复路径把毒化复位。
    *jmode.lock().expect("jmode") = JMode::Ok;
    let snap = bridge.snapshot_doc().expect("repair completes");
    assert_eq!(
        snap.doc.get("count").and_then(|v| v.as_u64()),
        Some(5_000),
        "视图值 = count*1000 + index（count=5, /count 的 index=0）"
    );
    // 再次 panic ⇒ 仍然 resync 显形（桥可用，交付面不假装完整）。
    *jmode.lock().expect("jmode") = JMode::Panic;
    bridge.send_intent(json!(6)).expect("dispatch");
    let batch = bridge.take_patches();
    assert!(batch.resync);
    assert!(batch.patches.is_empty());
}

/// 共享模式句柄的 JSON 编码器（测试持句柄运行期切换）。
struct SwitchJsonHandle(Arc<Mutex<JMode>>);

impl JsonEncoder for SwitchJsonHandle {
    type View = u32;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn to_json(&self, v: &u32) -> Value {
        assert!(
            *self.0.lock().expect("jmode poisoned") == JMode::Ok,
            "injected json encoder panic"
        );
        json!(v)
    }
}

/// 行③ region 编码器 panic：region failure typed、even 水位不推进（失败不得
/// 推进水位/伪造新版本）、JSON patch 照常交付、last-known-good 保持。
#[test]
fn matrix_row_region_encoder_panic() {
    let backing: Arc<dyn RegionBacking> = Arc::new(VecBacking::new(4096));
    let rmode = Arc::new(Mutex::new(RMode::Ok));
    let bridge = sealed(
        Some(SwitchJson {
            mode: Mutex::new(JMode::Ok),
        }),
        Some((SwitchEncHandle(Arc::clone(&rmode)), Arc::clone(&backing))),
    );
    let seal_version = bridge.region_version();
    let good_before = read_region(backing.as_ref());
    *rmode.lock().expect("rmode") = RMode::Panic;
    bridge.send_intent(json!(5)).expect("dispatch");
    let batch = bridge.take_patches();
    assert_eq!(batch.patches.len(), 2, "JSON 通道不受 region 编码失败影响");
    assert!(!batch.resync, "region 编码失败不毒化 JSON 完整性");
    assert_eq!(
        bridge.region_failure(),
        Some(RegionFailure::EncoderPanicked { path: "/count" }),
        "首绑定编码 panic typed 显形"
    );
    assert_eq!(
        bridge.region_version(),
        seal_version,
        "失败不得推进 even 水位"
    );
    let good_after = read_region(backing.as_ref());
    assert_eq!(
        good_after.sequence, good_before.sequence,
        "last-known-good 保持"
    );
    assert!(bridge.region_failures() >= 1);
}

/// 共享模式句柄的 region 编码器。
struct SwitchEncHandle(Arc<Mutex<RMode>>);

impl RegionEncoder for SwitchEncHandle {
    type View = u32;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn encode(&self, v: &u32, w: &mut RegionWriter) {
        match *self.0.lock().expect("rmode poisoned") {
            RMode::Ok => w.u64(u64::from(*v)),
            RMode::Panic => panic!("injected region encoder panic"),
            RMode::Empty => {}
        }
    }
}

/// 行④ 编码器输出非法（零输出 = NotSingleTlv）：typed `EncoderOutput`，其余同行③。
#[test]
fn matrix_row_region_encoder_output_fault() {
    let backing: Arc<dyn RegionBacking> = Arc::new(VecBacking::new(4096));
    let rmode = Arc::new(Mutex::new(RMode::Ok));
    let bridge = sealed(
        Some(SwitchJson {
            mode: Mutex::new(JMode::Ok),
        }),
        Some((SwitchEncHandle(Arc::clone(&rmode)), Arc::clone(&backing))),
    );
    let seal_version = bridge.region_version();
    *rmode.lock().expect("rmode") = RMode::Empty;
    bridge.send_intent(json!(5)).expect("dispatch");
    assert_eq!(bridge.take_patches().patches.len(), 2);
    match bridge.region_failure() {
        Some(RegionFailure::EncoderOutput { path, fault }) => {
            assert_eq!(path, "/count");
            assert!(
                format!("{fault}").contains("TLV"),
                "fault 文案可归因（NotSingleTlv）"
            );
        }
        other => panic!("expect EncoderOutput, got {other:?}"),
    }
    assert_eq!(bridge.region_version(), seal_version, "水位不推进");
}

/// 行⑤ 写事务期 backing panic：通道转 unavailable（必须显式 reseed 恢复）；
/// 恢复成功前 last-known-good 保持；解除武装后 reseed 成功、failure 清空、水位推进。
#[test]
fn matrix_row_backing_write_panic_then_reseed_recovery() {
    let inner = Arc::new(PanicAfterSeal {
        buf: Mutex::new(vec![0u8; 4096]),
        seq: AtomicU64::new(0),
        armed: AtomicBool::new(false),
    });
    let backing: Arc<dyn RegionBacking> = Arc::clone(&inner) as Arc<dyn RegionBacking>;
    let bridge = sealed(
        Some(SwitchJson {
            mode: Mutex::new(JMode::Ok),
        }),
        Some((
            SwitchEnc {
                mode: Mutex::new(RMode::Ok),
            },
            Arc::clone(&backing),
        )),
    );
    let seal_version = bridge.region_version();
    inner.armed.store(true, Ordering::SeqCst);
    bridge.send_intent(json!(5)).expect("dispatch");
    assert_eq!(bridge.take_patches().patches.len(), 2, "JSON 照常");
    assert_eq!(
        bridge.region_failure(),
        Some(RegionFailure::BackingPanicked {
            op: "with_bytes_mut"
        }),
    );
    assert_eq!(bridge.region_version(), seal_version, "失败不推进 even");
    // 事务留在 odd 窗口（store_seq(odd) 已成、字节写 panic）⇒ 读者拒收在途态：
    // 撕裂快照永不可接受，WriterInProgress 可见（这比「可读到旧值」更强的证据）。
    let d = decls2();
    let err = RegionReader::read_lock_free(backing.as_ref(), &d, 4).expect_err("odd window");
    assert!(
        matches!(err, RegionError::WriterInProgress { .. }),
        "mid-transaction panic 后读者必拒收 odd 窗口"
    );
    // 解除武装 → 显式恢复口成功 → failure 清空、水位推进。
    inner.armed.store(false, Ordering::SeqCst);
    bridge.reseed_region().expect("reseed recovers");
    assert_eq!(bridge.region_failure(), None);
    assert!(bridge.region_version() > seal_version, "恢复后 even 推进");
}

struct PanicAfterSeal {
    buf: Mutex<Vec<u8>>,
    seq: AtomicU64,
    armed: AtomicBool,
}

impl RegionBacking for PanicAfterSeal {
    fn len(&self) -> usize {
        self.buf.lock().expect("poisoned").len()
    }
    fn with_bytes_mut(&self, write: &mut dyn FnMut(&mut [u8])) {
        assert!(
            !self.armed.load(Ordering::SeqCst),
            "injected backing write panic"
        );
        write(&mut self.buf.lock().expect("poisoned"));
    }
    fn with_bytes(&self, read: &mut dyn FnMut(&[u8])) {
        read(&self.buf.lock().expect("poisoned"));
    }
    fn store_publish_seq(&self, seq: u64) -> Result<(), SeqError> {
        self.seq.store(seq, Ordering::Release);
        Ok(())
    }
    fn load_publish_seq(&self) -> Result<u64, SeqError> {
        Ok(self.seq.load(Ordering::Acquire))
    }
}

/// 行⑥ backing 原子序列 store 失败（SeqError::Failed）：封板 typed 失败但桥仍
/// 封板、JSON 通道与 snapshot 独立可用（fail-visible，不伪装成功）。
#[test]
fn matrix_row_sequence_store_failure_at_seal() {
    let inner = Arc::new(SeqFailStore {
        buf: Mutex::new(vec![0u8; 4096]),
        seq: AtomicU64::new(0),
        calls: AtomicUsize::new(0),
        fail_from: 0,
    });
    let backing: Arc<dyn RegionBacking> = Arc::clone(&inner) as Arc<dyn RegionBacking>;
    let bridge = build(
        Some(SwitchJson {
            mode: Mutex::new(JMode::Ok),
        }),
        Some((
            SwitchEnc {
                mode: Mutex::new(RMode::Ok),
            },
            Arc::clone(&backing),
        )),
    );
    let err = bridge.seal().expect_err("store 失败 ⇒ 封板区域事务失败");
    match err {
        SealError::Region(RegionFailure::Sequence { fault }) => {
            assert!(matches!(fault, SeqError::Failed));
        }
        other => panic!("expect SealError::Region(Sequence), got {other:?}"),
    }
    assert_eq!(
        bridge.region_failure(),
        Some(RegionFailure::Sequence {
            fault: SeqError::Failed
        }),
    );
    assert_eq!(bridge.region_version(), 0, "从未提交 ⇒ 水位 0");
    // JSON 通道独立可用。
    bridge.send_intent(json!(5)).expect("dispatch");
    assert_eq!(bridge.take_patches().patches.len(), 2);
    assert!(bridge.snapshot_doc().is_ok(), "JSON 面完整");
}

struct SeqFailStore {
    buf: Mutex<Vec<u8>>,
    seq: AtomicU64,
    calls: AtomicUsize,
    fail_from: usize,
}

impl RegionBacking for SeqFailStore {
    fn len(&self) -> usize {
        self.buf.lock().expect("poisoned").len()
    }
    fn with_bytes_mut(&self, write: &mut dyn FnMut(&mut [u8])) {
        write(&mut self.buf.lock().expect("poisoned"));
    }
    fn with_bytes(&self, read: &mut dyn FnMut(&[u8])) {
        read(&self.buf.lock().expect("poisoned"));
    }
    fn store_publish_seq(&self, seq: u64) -> Result<(), SeqError> {
        if self.calls.fetch_add(1, Ordering::SeqCst) >= self.fail_from {
            return Err(SeqError::Failed);
        }
        self.seq.store(seq, Ordering::Release);
        Ok(())
    }
    fn load_publish_seq(&self) -> Result<u64, SeqError> {
        Ok(self.seq.load(Ordering::Acquire))
    }
}

/// 行⑦ 序列不可用（默认 Unsupported）：装配期即拒绝 lock-free 区域通道，
/// region_version 恒 0，JSON 通道独立全功能（JSON-only 降级形态）。
#[test]
fn matrix_row_sequence_unavailable_json_only() {
    struct NoSeq {
        buf: Mutex<Vec<u8>>,
    }
    impl RegionBacking for NoSeq {
        fn len(&self) -> usize {
            self.buf.lock().expect("poisoned").len()
        }
        fn with_bytes_mut(&self, write: &mut dyn FnMut(&mut [u8])) {
            write(&mut self.buf.lock().expect("poisoned"));
        }
        fn with_bytes(&self, read: &mut dyn FnMut(&[u8])) {
            read(&self.buf.lock().expect("poisoned"));
        }
    }
    let backing: Arc<dyn RegionBacking> = Arc::new(NoSeq {
        buf: Mutex::new(vec![0u8; 4096]),
    });
    let bridge = build(
        Some(SwitchJson {
            mode: Mutex::new(JMode::Ok),
        }),
        Some((
            SwitchEnc {
                mode: Mutex::new(RMode::Ok),
            },
            Arc::clone(&backing),
        )),
    );
    // 装配期即拒绝 lock-free；封板事务同样 typed 失败（桥仍封板、JSON 可用）。
    match bridge.seal() {
        Err(SealError::Region(RegionFailure::BackingUnsupported)) => {}
        other => panic!("expect SealError::Region(BackingUnsupported), got {other:?}"),
    }
    assert_eq!(
        bridge.region_failure(),
        Some(RegionFailure::BackingUnsupported),
    );
    bridge.send_intent(json!(5)).expect("dispatch");
    assert_eq!(bridge.take_patches().patches.len(), 2, "JSON 全功能");
    assert_eq!(bridge.region_version(), 0, "lock-free 被拒 ⇒ 恒 0");
    assert!(bridge.snapshot_doc().is_ok());
}

// ── D4：Coverage 契约 ──

/// Coverage::Only：patch 只含被覆盖路径；未列项缺席**不可**解释为 unchanged
/// （只有 Complete 才可以）——消费者契约由本断言钉住观察面（absence ≠ unchanged
/// 的判定权在部署配置，不在批内）。
#[test]
fn coverage_only_patch_is_partial_by_contract() {
    let json = JsonOnlyCount;
    let region = RegionOkForEcho;
    let bridge = ViewBridge::mount(
        SyncStore::new(AppReducer, NoFx),
        Map2,
        Intent,
        Encoders {
            json: Some(json),
            region: Some((
                region,
                Arc::new(VecBacking::new(4096)) as Arc<dyn RegionBacking>,
            )),
        },
    )
    .expect("static declarations are well-formed");
    for path in ["/count", "/echo"] {
        bridge
            .bind(path)
            .expect("declared + covered（echo 由 region 覆盖）");
    }
    bridge.seal().expect("seal before dispatch");
    bridge.send_intent(json!(5)).expect("dispatch");
    let batch = bridge.take_patches();
    // /echo 有 region 覆盖无 JSON 覆盖 ⇒ JSON patch 只有 /count。
    assert_eq!(batch.patches.len(), 1);
    assert_eq!(batch.patches[0].path, "/count");
    assert!(!batch.resync);
    // 契约措辞（D4）：Coverage::Only 部署下，patch/snapshot 缺 /echo 都不构成
    // 「echo 未变」——JSON 面按 coverage 交付（assemble_doc 只组 json_cover 叶），
    // echo 的现值住在 region 通道；消费者须按部署配置判定 coverage 完整性，
    // 禁把「缺席」当「未变」或「不存在」。
    let snap = bridge.snapshot_doc().expect("snapshot scoped by coverage");
    assert!(snap.doc.get("count").is_some(), "json_cover 叶进 snapshot");
    assert!(
        snap.doc.get("echo").is_none(),
        "region-only 叶不在 JSON snapshot（缺席 ≠ 未变/不存在——coverage 由部署配置判定）"
    );
}

struct RegionOkForEcho;

impl RegionEncoder for RegionOkForEcho {
    type View = u32;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn encode(&self, v: &u32, w: &mut RegionWriter) {
        w.u64(u64::from(*v));
    }
}

// ── D5：region rollover 消费者契约 ──

/// 换区（region_id+1）后：旧 offsets/index 全部失效（条目从 arena 起点重排），
/// 水位延续单调；消费者必须丢弃旧 offsets 全量重读。
#[test]
fn region_rollover_invalidates_old_offsets_and_keeps_watermark() {
    // 容量 616：header+index 80 + 一次全量 32B；每拍增量 2 段 32B ⇒ ~17 拍内必
    // arena 耗尽 → 全量重编换区。
    let backing: Arc<dyn RegionBacking> = Arc::new(VecBacking::new(616));
    let bridge = sealed(
        Some(SwitchJson {
            mode: Mutex::new(JMode::Ok),
        }),
        Some((
            SwitchEnc {
                mode: Mutex::new(RMode::Ok),
            },
            Arc::clone(&backing),
        )),
    );
    let first = read_region(backing.as_ref());
    assert_eq!(first.region_id, 1);
    let old_offsets = index_offsets(backing.as_ref());
    for _ in 0..24 {
        bridge.send_intent(json!(5)).expect("dispatch");
    }
    let second = read_region(backing.as_ref());
    assert_eq!(second.region_id, 2, "换区 = UI 重映射握手");
    assert!(second.sequence > first.sequence, "水位延续单调");
    assert_eq!(second.values.len(), 2, "全量重编内容完整");
    let new_offsets = index_offsets(backing.as_ref());
    assert_ne!(
        old_offsets, new_offsets,
        "旧 offsets 全失效（arena 起点重排）"
    );
    // 新 offsets 仍指向有效段：raw 读器借新 offsets 解出当前值（count ≥ 5×24）。
    let mut buf = Vec::new();
    backing.with_bytes(&mut |bytes| buf = bytes.to_vec());
    let raw = RegionReader::read_snapshot_raw(&buf, &decls2()).expect("raw read");
    for (_, v) in &raw.values {
        assert!(
            matches!(v, RawValue::U64(n) if *n >= 5_000),
            "新值已发布（v = count*1000 + index）"
        );
    }
    assert_eq!(bridge.region_failure(), None);
}
