#![cfg(feature = "view")]
//! G39 整改公共面验收（issue#315）：对抗组合矩阵（D5）、needsResync 部分结果
//! 消费者契约（D5）、资源预算 wrapper 拒绝面（D4）、canonical error code 矩阵
//! Rust 侧钉子（D3）、declaredKinds 判定集语义等价面（D4 Set 化的行为钉子）。
//! 已有单行证据（dup/overflow/overlap/unknown-tag 单例、golden 差分、seqlock
//! 交错）在 `view_region_scan.rs` / `view_region_wire.rs` 不重建。

use skeleton::view::region_layout::{
    ENTRY_LEN, HEADER_LEN, INDEX_OFFSET_V1, OFFSET_BINDING_COUNT, OFFSET_FLAGS,
    OFFSET_INDEX_OFFSET, OFFSET_MAGIC, OFFSET_PROTOCOL, OFFSET_PUBLISH_SEQ, OFFSET_REGION_ID,
    SEG_ALIGN, TAG_U64, TLV_HEADER_LEN,
};
use skeleton::view::{BindingDecl, PayloadTag};
use skeleton_infra::view::read::{RawValue, RegionRead, RegionReader};
use skeleton_infra::view::{RegionBacking, RegionError, SeqError, VecBacking};

// ── 夹具（与 view_region_wire.rs 的 region_raw 同构；byte 位经冻结常量落位）──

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

/// arena 紧随索引区的常规夹具：`entries` 给 (id, kind)，off/len 自动排布。
fn region_auto(sequence: u64, kinds: &[(u32, u16)], seg_of: &dyn Fn(u32) -> Vec<u8>) -> Vec<u8> {
    let index_end = HEADER_LEN + kinds.len() * ENTRY_LEN;
    let mut entries = Vec::with_capacity(kinds.len());
    let mut arena = Vec::new();
    for &(id, kind) in kinds {
        let seg = seg_of(id);
        let off = index_end + arena.len();
        entries.push((id, kind, off as u64, seg.len() as u32));
        arena.extend_from_slice(&seg);
        arena.resize(
            index_end + arena.len() + (pad_to_8(seg.len()) - seg.len()),
            0,
        );
    }
    region_raw(sequence, 0, &entries, &arena)
}

fn decls(kinds: &[u16]) -> Vec<BindingDecl> {
    kinds
        .iter()
        .map(|k| BindingDecl {
            path: "/x",
            kind: PayloadTag(*k),
        })
        .collect()
}

// ── D5：对抗组合矩阵 ──

/// 未知 kind + 恶意 off/len：kind 判定先于几何校验 ⇒ 该条目跳过 + 计数 + resync，
/// **不**触发整区 Malformed（越界 offset 永不被解释）。多 kind 组合验证独立条目
/// 保留。
#[test]
fn unknown_kind_with_hostile_offset_is_skipped_not_rejected() {
    // entry 1：未知 kind=9，off=1（非对齐）+ len=u32::MAX（越界）——恶意组合。
    // entry 2：kind=0（自描述）合法 u64；entry 3：已知 kind=1 合法。
    let index_end = HEADER_LEN + 3 * ENTRY_LEN;
    let seg2 = tlv_u64(22);
    let seg3 = tlv_u64(33);
    let entries = [
        (1u32, 9u16, 1u64, u32::MAX), // 敌意：非对齐 + 越界
        (2, 0, index_end as u64, seg2.len() as u32),
        (
            3,
            1,
            (index_end + pad_to_8(seg2.len())) as u64,
            seg3.len() as u32,
        ),
    ];
    let mut arena = seg2.clone();
    arena.resize(pad_to_8(seg2.len()), 0);
    arena.extend_from_slice(&seg3);
    let bytes = region_raw(2, 0, &entries, &arena);
    let d = decls(&[1]);
    let r = RegionReader::read_snapshot(&bytes, &d).expect("未知 kind 条目不整区失败");
    assert_eq!(r.values.len(), 2, "合法条目保留");
    assert_eq!(r.unknown_tags_skipped, 1, "敌意未知 kind 条目计一次");
    assert!(r.needs_resync, "部分结果必须提示重同步");
    assert_eq!(r.values[0].0.0, 2, "kind=0 自描述条目照常解码");
    assert_eq!(r.values[1].0.0, 3);
}

/// 已知 kind 段内多 TLV 半坏：合法 TLV + 未知 tag TLV 同段 ⇒ **整段失效**
/// （禁把半解数组当完整值），计数 + resync；其余条目保留。
#[test]
fn multi_tlv_segment_with_one_unknown_tag_fails_whole_segment() {
    let index_end = HEADER_LEN + 2 * ENTRY_LEN;
    // 段 A：合法 u64 TLV + 未知 tag 0x7F TLV（半坏）。
    let mut seg_a = tlv_u64(11);
    seg_a.push(0x7F);
    seg_a.extend_from_slice(&4u32.to_le_bytes());
    seg_a.extend_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
    let seg_b = tlv_u64(22);
    let entries = [
        (1u32, 1u16, index_end as u64, seg_a.len() as u32),
        (
            2,
            1,
            (index_end + pad_to_8(seg_a.len())) as u64,
            seg_b.len() as u32,
        ),
    ];
    let mut arena = seg_a.clone();
    arena.resize(pad_to_8(seg_a.len()), 0);
    arena.extend_from_slice(&seg_b);
    let bytes = region_raw(2, 0, &entries, &arena);
    let d = decls(&[1]);
    let r = RegionReader::read_snapshot(&bytes, &d).expect("段级失效不整区失败");
    assert_eq!(r.values.len(), 1, "半坏段整段失效，好段保留");
    assert_eq!(r.values[0].0.0, 2);
    assert_eq!(r.unknown_tags_skipped, 1);
    assert!(r.needs_resync);
}

/// kind=0（自描述）+ 恶意载荷：段级解码失败 ⇒ 跳过 + 计数 + resync（不整区
/// 失败、不 panic）。
#[test]
fn self_describing_kind_zero_with_garbage_payload_degrades_per_entry() {
    let index_end = HEADER_LEN + 2 * ENTRY_LEN;
    let garbage: Vec<u8> = vec![0x7F, 0xFF, 0xFF, 0xFF, 0x7F]; // 未知 tag + 截断
    let good = tlv_u64(7);
    let entries = [
        (1u32, 0u16, index_end as u64, garbage.len() as u32),
        (
            2,
            0,
            (index_end + pad_to_8(garbage.len())) as u64,
            good.len() as u32,
        ),
    ];
    let mut arena = garbage.clone();
    arena.resize(pad_to_8(garbage.len()), 0);
    arena.extend_from_slice(&good);
    let bytes = region_raw(2, 0, &entries, &arena);
    let r = RegionReader::read_snapshot(&bytes, &[]).expect("不整区失败");
    assert_eq!(r.values.len(), 1);
    assert_eq!(r.values[0].0.0, 2);
    assert_eq!(r.unknown_tags_skipped, 1);
    assert!(r.needs_resync);
}

// ── D5：needsResync 部分结果消费者契约 ──

/// `needs_resync=true` ⇒ values 只是部分结果：禁用于完整 UI 替换，必须拉
/// snapshot/完整 JSON。断言钉住观察面：部分集合 + 计数 + 区域身份仍在
/// （消费者可据 regionId/sequence 判断是否同区）。
#[test]
fn needs_resync_marks_values_partial_for_consumer() {
    let index_end = HEADER_LEN + 3 * ENTRY_LEN;
    let s1 = tlv_u64(1);
    let s3 = tlv_u64(3);
    let entries = [
        (1u32, 1u16, index_end as u64, s1.len() as u32),
        (2, 9, (index_end + pad_to_8(s1.len())) as u64, 8), // 未知 kind：缺席
        (
            3,
            1,
            (index_end + pad_to_8(s1.len()) + pad_to_8(8)) as u64,
            s3.len() as u32,
        ),
    ];
    let mut arena = s1.clone();
    arena.resize(pad_to_8(s1.len()), 0);
    arena.resize(pad_to_8(s1.len()) + pad_to_8(8), 0); // 未知 kind 的段字节不解释
    arena.extend_from_slice(&s3);
    let bytes = region_raw(42, 7, &entries, &arena);
    let d = decls(&[1]);
    let r = RegionReader::read_snapshot(&bytes, &d).expect("valid scan");
    assert_eq!(r.values.len(), 2, "部分结果");
    assert!(r.needs_resync, "消费者契约：true ⇒ 禁当完整状态替换 UI");
    assert_eq!(r.unknown_tags_skipped, 1);
    assert_eq!(r.region_id, 7);
    assert_eq!(r.sequence, 42, "区域身份仍在（重同步判据）");
}

// ── D4：资源预算 wrapper（调用方拒绝面）──

/// 调用方资源预算失败的 typed 形态（reader 本体不擅自限容量——wire v1 禁静默
/// 截断/跳过；预算在 wrapper 显形）。
#[derive(Debug)]
enum ReadFailure {
    Protocol(RegionError),
    Budget {
        resource: &'static str,
        limit: usize,
        actual: usize,
    },
}

/// G39-D4 wrapper 模式：区域 bytes / binding count 上限，超限 typed reject
/// （调用方再决定 resync）；预算内照常走 reader。
fn read_with_budget(
    bytes: &[u8],
    d: &[BindingDecl],
    max_bytes: usize,
    max_bindings: u32,
) -> Result<RegionRead, ReadFailure> {
    if bytes.len() > max_bytes {
        return Err(ReadFailure::Budget {
            resource: "region_bytes",
            limit: max_bytes,
            actual: bytes.len(),
        });
    }
    if bytes.len() < HEADER_LEN {
        return Err(ReadFailure::Protocol(RegionError::Truncated {
            need: HEADER_LEN,
            got: bytes.len(),
        }));
    }
    let count = u32::from_le_bytes(
        bytes[OFFSET_BINDING_COUNT..OFFSET_INDEX_OFFSET]
            .try_into()
            .expect("4 bytes"),
    );
    if count > max_bindings {
        return Err(ReadFailure::Budget {
            resource: "bindings",
            limit: max_bindings as usize,
            actual: count as usize,
        });
    }
    RegionReader::read_snapshot(bytes, d).map_err(ReadFailure::Protocol)
}

#[test]
fn resource_budget_wrapper_rejects_typed_and_still_scans_within_budget() {
    let bytes = region_auto(2, &[(1, 1), (2, 1), (3, 1), (4, 1)], &|id| {
        tlv_u64(u64::from(id))
    });
    let d = decls(&[1]);
    // 预算内：正常扫描。
    let r = read_with_budget(&bytes, &d, bytes.len(), 4).expect("within budget");
    assert_eq!(r.values.len(), 4);
    // 协议错误透传 typed（不吞进 Budget）：预算内坏 magic ⇒ Protocol 携带原错误。
    let mut bad = bytes.clone();
    bad[OFFSET_MAGIC] = b'X';
    match read_with_budget(&bad, &d, usize::MAX, u32::MAX) {
        Err(ReadFailure::Protocol(e)) => assert_eq!(canonical_code(&e), "badMagic"),
        other => panic!("expect Protocol pass-through, got {other:?}"),
    }
    // binding count 超限：typed Budget 拒绝（不扫描、不截断）。
    match read_with_budget(&bytes, &d, usize::MAX, 2) {
        Err(ReadFailure::Budget {
            resource,
            limit,
            actual,
        }) => {
            assert_eq!(resource, "bindings");
            assert_eq!((limit, actual), (2, 4));
        }
        other => panic!("expect Budget rejection, got {other:?}"),
    }
    // region bytes 超限：typed Budget 拒绝。
    match read_with_budget(&bytes, &d, 16, u32::MAX) {
        Err(ReadFailure::Budget {
            resource, actual, ..
        }) => {
            assert_eq!(resource, "region_bytes");
            assert_eq!(actual, bytes.len());
        }
        other => panic!("expect Budget rejection, got {other:?}"),
    }
}

// ── D3：canonical error code 矩阵（Rust 侧钉子；TS 侧同码见
// docs/view-region-reader.test.ts，两侧 golden 码必须一致）──

fn canonical_code(e: &RegionError) -> &'static str {
    match e {
        RegionError::BadMagic => "badMagic",
        RegionError::UnsupportedVersion { .. } => "unsupportedVersion",
        RegionError::Truncated { .. } => "truncated",
        RegionError::Malformed { .. } => "malformed",
        RegionError::WriterInProgress { .. } => "writerInProgress",
        RegionError::RetryExhausted { .. } => "retryExhausted",
        RegionError::SequenceUnavailable => "sequenceUnavailable",
        RegionError::BackingPanicked { .. } => "backingPanicked",
        // #[non_exhaustive] 兜底：新增变体必须扩本矩阵（golden 码两侧一致），
        // 静默归入既有码 = 变异幸存 ⇒ 显式炸红。
        _ => panic!("unmapped RegionError variant must extend canonical_code matrix"),
    }
}

/// 矩阵每一行都可从真实输入触发（禁凭空构造枚举当证据）。
#[test]
fn canonical_error_codes_are_all_reachable() {
    let d = decls(&[1]);
    let bytes = region_auto(2, &[(1, 1)], &|id| tlv_u64(u64::from(id)));
    // badMagic
    let mut bad = bytes.clone();
    bad[OFFSET_MAGIC] = b'X';
    assert_eq!(
        canonical_code(&RegionReader::read_snapshot(&bad, &d).unwrap_err()),
        "badMagic"
    );
    // unsupportedVersion
    let mut major = bytes.clone();
    major[OFFSET_PROTOCOL..OFFSET_PROTOCOL + 2].copy_from_slice(&9u16.to_le_bytes());
    assert_eq!(
        canonical_code(&RegionReader::read_snapshot(&major, &d).unwrap_err()),
        "unsupportedVersion"
    );
    // truncated
    assert_eq!(
        canonical_code(&RegionReader::read_snapshot(&bytes[..16], &d).unwrap_err()),
        "truncated"
    );
    // malformed（flags 非 0 = v1 布局不再是 v1）
    let mut flags = bytes.clone();
    flags[OFFSET_FLAGS..OFFSET_FLAGS + 2].copy_from_slice(&1u16.to_le_bytes());
    assert_eq!(
        canonical_code(&RegionReader::read_snapshot(&flags, &d).unwrap_err()),
        "malformed"
    );
    // writerInProgress（快照入口读到 odd）
    let odd = region_auto(3, &[(1, 1)], &|id| tlv_u64(u64::from(id)));
    assert_eq!(
        canonical_code(&RegionReader::read_snapshot(&odd, &d).unwrap_err()),
        "writerInProgress"
    );
    // sequenceUnavailable（backing 无原子序列能力）
    struct NoSeq {
        buf: Vec<u8>,
    }
    impl RegionBacking for NoSeq {
        fn len(&self) -> usize {
            self.buf.len()
        }
        fn with_bytes_mut(&self, _write: &mut dyn FnMut(&mut [u8])) {}
        fn with_bytes(&self, _read: &mut dyn FnMut(&[u8])) {}
    }
    let b = NoSeq { buf: bytes.clone() };
    assert_eq!(
        canonical_code(&RegionReader::read_lock_free(&b, &d, 1).unwrap_err()),
        "sequenceUnavailable"
    );
    // backingPanicked
    struct PanicRead {
        inner: VecBacking,
    }
    impl RegionBacking for PanicRead {
        fn len(&self) -> usize {
            self.inner.len()
        }
        fn with_bytes_mut(&self, write: &mut dyn FnMut(&mut [u8])) {
            self.inner.with_bytes_mut(write);
        }
        fn with_bytes(&self, _read: &mut dyn FnMut(&[u8])) {
            panic!("injected");
        }
        fn store_publish_seq(&self, seq: u64) -> Result<(), SeqError> {
            self.inner.store_publish_seq(seq)
        }
        fn load_publish_seq(&self) -> Result<u64, SeqError> {
            self.inner.load_publish_seq()
        }
    }
    let p = PanicRead {
        inner: VecBacking::new(256),
    };
    assert_eq!(
        canonical_code(&RegionReader::read_lock_free(&p, &d, 1).unwrap_err()),
        "backingPanicked"
    );
    // retryExhausted（序列在两个 even 间持续变化）
    struct Churn;
    impl RegionBacking for Churn {
        fn len(&self) -> usize {
            256
        }
        fn with_bytes_mut(&self, _write: &mut dyn FnMut(&mut [u8])) {}
        fn with_bytes(&self, read: &mut dyn FnMut(&[u8])) {
            read(&vec![0u8; 256]);
        }
        fn store_publish_seq(&self, _seq: u64) -> Result<(), SeqError> {
            Ok(())
        }
        fn load_publish_seq(&self) -> Result<u64, SeqError> {
            // 每次 load 都前进（even→even）：前后不相等 ⇒ 重试耗尽。
            static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = N.fetch_add(2, std::sync::atomic::Ordering::SeqCst);
            Ok(n + 2)
        }
    }
    assert_eq!(
        canonical_code(&RegionReader::read_lock_free(&Churn, &d, 2).unwrap_err()),
        "retryExhausted"
    );
}

// ── D4：declaredKinds 判定集语义等价（Set 化行为钉子）──

/// Set 化后判定语义与词表逐一比对一致：已声明 kind 解码、未声明跳过计数、
/// kind=0 自描述不受词表约束（任何变异——反转 contains、丢 kind=0 规则——都红）。
#[test]
fn declared_kind_vocabulary_semantics_are_exact() {
    // kinds 1..=8；词表只声明 {2, 4, 6}。
    let kinds: Vec<(u32, u16)> = (1u32..=8).map(|id| (id, id as u16)).collect();
    let bytes = region_auto(2, &kinds, &|id| tlv_u64(u64::from(id) * 10));
    let d = decls(&[2, 4, 6]);
    let r = RegionReader::read_snapshot(&bytes, &d).expect("valid scan");
    let got: Vec<u32> = r.values.iter().map(|(id, _)| id.0).collect();
    assert_eq!(got, vec![2, 4, 6], "已声明解码、未声明缺席");
    assert_eq!(r.unknown_tags_skipped, 5, "1/3/5/7/8 各计一次");
    assert!(r.needs_resync);
    // kind=0 自描述：词表为空也照常解码。
    let bytes0 = region_auto(2, &[(1, 0)], &|id| tlv_u64(u64::from(id)));
    let r0 = RegionReader::read_snapshot(&bytes0, &[]).expect("kind=0 无词表");
    assert_eq!(r0.values.len(), 1);
    assert!(!r0.needs_resync);
    assert_eq!(r0.values[0].1, serde_json::Value::from(1u64));
}

/// RawValue 旁路与默认值面在 kind 词表语义上逐字节等价（Set 化两入口共享）。
#[test]
fn raw_bypass_matches_value_sink_on_kind_vocabulary() {
    let kinds: Vec<(u32, u16)> = (1u32..=4).map(|id| (id, id as u16)).collect();
    let bytes = region_auto(2, &kinds, &|id| tlv_u64(u64::from(id)));
    let d = decls(&[2, 4]);
    let v = RegionReader::read_snapshot(&bytes, &d).expect("value sink");
    let raw = RegionReader::read_snapshot_raw(&bytes, &d).expect("raw sink");
    assert_eq!(v.values.len(), raw.values.len());
    for ((vid, vv), (rid, rv)) in v.values.iter().zip(raw.values.iter()) {
        assert_eq!(vid, rid);
        assert_eq!(
            RawValue::into_value(rv.clone()),
            vv.clone(),
            "两值面逐字节等价"
        );
    }
    assert_eq!(v.unknown_tags_skipped, raw.unknown_tags_skipped);
    assert_eq!(v.needs_resync, raw.needs_resync);
}
