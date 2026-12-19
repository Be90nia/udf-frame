#![cfg(feature = "view")]
//! G38/G39 A.3 跨语言 canonical 面收口（issue#335）——只补既有证据的真缺口，
//! 不重建：canonical 码可达性矩阵（g39_region_reader_refine）、golden 字节差分
//! （view_region_scan）、backing conformance（g38_view_bridge_refine）、SAB
//! seqlock 交错（view_region_wire）。
//!
//! 本文件钉的 canonical vector（与 docs/view-region-reader.test.ts §⑤ 同行同
//! 字节；夹具构造器与 TS 镜像逐行同构，构造器字节等价性由 TS 侧
//! GOLDEN_REGION_HEX 钉）：
//! - V-LEN0：`len == 0` 条目 = 未发布（缺席而非删除标记），且零长判定先于
//!   kind 判定——未知 kind 的零长条目也不计数、不置 resync。
//! - V-RESYNC-E2E：消费者读到 `needs_resync = true` ⇒ values 只是部分结果
//!   （禁当完整状态替换 UI）⇒ 必须拉 snapshot 完整状态；桥侧 snapshot_doc
//!   可用且完整（D5 验收行的端到端 resync 流）。
//!
//! 两侧成对行为矩阵见 verify/2026-12-19-gaps/g3839-canonical/。

use std::sync::Arc;

use serde_json::{Value, json};
use skeleton::view::region_layout::{
    ENTRY_LEN, HEADER_LEN, INDEX_OFFSET_V1, OFFSET_BINDING_COUNT, OFFSET_FLAGS,
    OFFSET_INDEX_OFFSET, OFFSET_MAGIC, OFFSET_PROTOCOL, OFFSET_PUBLISH_SEQ, OFFSET_REGION_ID,
    SEG_ALIGN, TAG_U64, TLV_HEADER_LEN,
};
use skeleton::view::{BindingDecl, IntentMap, PayloadTag, ViewMap};
use skeleton::{EffectWriter, Infallible, NoFx, Reducer};
use skeleton_infra::runtime::SyncStore;
use skeleton_infra::view::read::RegionReader;
use skeleton_infra::view::{
    Coverage, Encoders, IntentError, JsonEncoder, RegionBacking, RegionEncoder, RegionWriter,
    VecBacking, ViewBridge,
};

// ── 夹具（与 g39_region_reader_refine.rs 同构；byte 位经冻结常量落位）──

fn entry_bytes(id: u32, kind: u16, off: u64, len: u32) -> [u8; ENTRY_LEN] {
    let mut b = [0u8; ENTRY_LEN];
    b[0..4].copy_from_slice(&id.to_le_bytes());
    b[4..6].copy_from_slice(&kind.to_le_bytes());
    b[8..16].copy_from_slice(&off.to_le_bytes());
    b[16..20].copy_from_slice(&len.to_le_bytes());
    b
}

fn tlv_u64(v: u64) -> Vec<u8> {
    let mut t = Vec::with_capacity(TLV_HEADER_LEN + 8);
    t.push(TAG_U64);
    t.extend_from_slice(&8u32.to_le_bytes());
    t.extend_from_slice(&v.to_le_bytes());
    t
}

fn pad_to_8(n: usize) -> usize {
    (n + SEG_ALIGN - 1) & !(SEG_ALIGN - 1)
}

/// 原始装配（offset/len 由调用方给，含敌意值）。
fn region_raw(
    sequence: u64,
    region_id: u32,
    entries: &[(u32, u16, u64, u32)],
    arena: &[u8],
) -> Vec<u8> {
    let mut out = vec![0u8; HEADER_LEN + entries.len() * ENTRY_LEN];
    out[OFFSET_MAGIC..OFFSET_PROTOCOL].copy_from_slice(b"UVBR");
    out[OFFSET_PROTOCOL..OFFSET_FLAGS].copy_from_slice(&1u16.to_le_bytes());
    out[OFFSET_PUBLISH_SEQ..OFFSET_REGION_ID].copy_from_slice(&sequence.to_le_bytes());
    out[OFFSET_REGION_ID..OFFSET_BINDING_COUNT].copy_from_slice(&region_id.to_le_bytes());
    out[OFFSET_BINDING_COUNT..OFFSET_INDEX_OFFSET]
        .copy_from_slice(&(entries.len() as u32).to_le_bytes());
    out[OFFSET_INDEX_OFFSET..HEADER_LEN].copy_from_slice(&INDEX_OFFSET_V1.to_le_bytes());
    for (i, (id, kind, off, len)) in entries.iter().enumerate() {
        let at = HEADER_LEN + i * ENTRY_LEN;
        out[at..at + ENTRY_LEN].copy_from_slice(&entry_bytes(*id, *kind, *off, *len));
    }
    out.extend_from_slice(arena);
    out
}

fn decls(kinds: &[u16]) -> Vec<BindingDecl> {
    kinds
        .iter()
        .map(|k| BindingDecl {
            path: "",
            kind: PayloadTag(*k),
        })
        .collect()
}

// ── V-LEN0：零长条目 = 未发布，先于 kind 判定 ──

/// `len == 0` 条目 = 未发布过：缺席而非错误，空输出**不是**删除标记；且零长
/// 判定先于 kind 词表判定——未知 kind 的零长条目不计数、不置 resync。
#[test]
fn zero_len_entry_is_unpublished_not_deletion() {
    let index_end = HEADER_LEN + 3 * ENTRY_LEN;
    let s1 = tlv_u64(1);
    let s3 = tlv_u64(3);
    // 条目序：id1 正常段 / id2 零长 + 未知 kind / id3 正常段（零长夹在中间）。
    let entries = [
        (1u32, 1u16, index_end as u64, s1.len() as u32),
        // 零长条目的 offset 永不被解释（先于几何校验短路）。
        (2, 9, (index_end + pad_to_8(s1.len())) as u64, 0),
        (
            3,
            1,
            (index_end + pad_to_8(s1.len()) + 16) as u64,
            s3.len() as u32,
        ),
    ];
    let mut arena = s1.clone();
    arena.resize(pad_to_8(s1.len()) + 16, 0); // 零长槽位字节不解释
    arena.extend_from_slice(&s3);
    let bytes = region_raw(2, 7, &entries, &arena);
    let r = RegionReader::read_snapshot(&bytes, &decls(&[1])).expect("零长条目不整区失败");
    let got: Vec<u32> = r.values.iter().map(|(id, _)| id.0).collect();
    assert_eq!(got, vec![1, 3], "零长条目缺席；有值条目照常");
    assert_eq!(r.unknown_tags_skipped, 0, "零长先于 kind 判定：不计数");
    assert!(
        !r.needs_resync,
        "未发布不是降级：不置 resync（空输出不是删除标记）"
    );
    assert_eq!(r.region_id, 7);
    assert_eq!(r.sequence, 2);
}

// ── V-RESYNC-E2E：needsResync 部分结果 ⇒ 消费者拉 snapshot 完整状态 ──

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

struct OkJson;

impl JsonEncoder for OkJson {
    type View = u32;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn to_json(&self, v: &u32) -> Value {
        json!(v)
    }
}

struct OkEnc;

impl RegionEncoder for OkEnc {
    type View = u32;
    fn covers(&self) -> Coverage {
        Coverage::All
    }
    fn encode(&self, v: &u32, w: &mut RegionWriter) {
        w.u64(u64::from(*v));
    }
}

/// `needs_resync = true` 的端到端 resync 流（D5 验收行）：消费侧词表为空 ⇒
/// 区域全部 kind≠0 条目逐条跳过 ⇒ 部分结果 + resync 提示；部分 values 禁当
/// 完整状态，完整状态必须走 snapshot 通道拉全量（结构有效 + 身份一致）。
#[test]
fn needs_resync_partial_result_consumer_resyncs_via_snapshot() {
    let backing: Arc<dyn RegionBacking> = Arc::new(VecBacking::new(4096));
    let bridge = ViewBridge::mount(
        SyncStore::new(AppReducer, NoFx),
        Map2,
        Intent,
        Encoders {
            json: Some(OkJson),
            region: Some((OkEnc, Arc::clone(&backing))),
        },
    )
    .expect("static declarations are well-formed");
    for path in ["/count", "/echo"] {
        bridge.bind(path).expect("declared + covered");
    }
    bridge.seal().expect("seal before dispatch");
    bridge.send_intent(json!(5)).expect("dispatch");

    // 消费侧词表为空：区域结构本身有效，但词表外条目整条缺席 ⇒ 部分结果。
    let rd = RegionReader::read_lock_free(backing.as_ref(), &[], 8).expect("区域结构有效");
    assert!(
        rd.needs_resync,
        "词表外条目 ⇒ 部分结果必须提示重同步（禁当完整状态替换 UI）"
    );
    assert!(rd.values.is_empty(), "词表外条目缺席（部分集合）");
    assert_eq!(
        rd.region_id,
        bridge.region_id(),
        "区域身份仍在（resync 判据）"
    );

    // 完整状态走 snapshot 通道：两个绑定全量在册（partial values 的正确补救）。
    let snap = bridge.snapshot_doc().expect("完整状态经 snapshot 通道可用");
    assert_eq!(snap.doc.get("count").and_then(Value::as_u64), Some(5_000));
    assert_eq!(snap.doc.get("echo").and_then(Value::as_u64), Some(5_001));
}
