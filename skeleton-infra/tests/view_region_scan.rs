#![cfg(feature = "view")]
//! 区域读侧扫描验收（issue#247 / D-247-1/3 + 越界矩阵；分配面在
//! `tests/view_region_alloc.rs` 独立进程计量）：
//!
//! ① **O(N) 去重证明面**：重复 BindingId 在首/中/尾三处均 typed `Malformed`
//!    （行为不变），hostile 分布（位反转 ID）唯一时正常解出；线性斜率的
//!    计时证据走 `view_region_scan` 基准（OLD↔NEW 配对，见 verify 回执）。
//! ② **跨语言 golden 差分**：`docs/view-golden/*.bin` + `*.expected.json`
//!    共享字节夹具——断言「夹具字节 == 共享构造器重建字节」（wire 不变的
//!    钉子）+「默认读器输出 == 期望快照」（行为不变的钉子）+「旁路值面
//!    `into_value()` == 默认值面输出」（schema 平价的钉子）。TS 镜像测试
//!    （docs/view-region-reader.test.ts）读同一目录。
//! ③ **越界矩阵**：offset/len 溢出、截断、重叠条目、未知 tag、奇偶 seq、
//!    wraparound（u64::MAX 邻域 even 照读 / odd 拒收）。
//!
//! golden 期望快照为**手工推导**（fixture 构造语义即规格 §5.3/§7 口径），
//! 非读器输出快照——推导与实现同源会掩盖读器 bug。重生成走
//! `regenerate_golden_fixtures`（#[ignore]，覆盖写 docs/view-golden/）。

use serde_json::{Value, json};
use skeleton::view::region_layout::{
    ENTRY_LEN, HEADER_LEN, TAG_BYTES, TAG_JSON, TAG_NULL, TAG_U64, TAG_UTF8, TLV_HEADER_LEN,
};
use skeleton::view::{BindingDecl, PayloadTag};
use skeleton_infra::view::read::{RawValue, RegionRead, RegionReadRaw, RegionReader};
use skeleton_infra::view::{BindingId, RegionError};

#[path = "../src/test_support/view_region_fixture.rs"]
mod view_region_fixture;

use view_region_fixture::{DECLS_KIND1, Dist, assemble_region, region_scan_fixture};

const GOLDEN_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/view-golden");

// ── 夹具构造（段级助手；区域骨架走共享 view_region_fixture）──

fn tlv(tag: u8, payload: &[u8]) -> Vec<u8> {
    let mut t = Vec::with_capacity(TLV_HEADER_LEN + payload.len());
    t.push(tag);
    t.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    t.extend_from_slice(payload);
    t
}

/// 自动布局：条目 (id, kind, seg) 列表，段 8 对齐、紧随索引区。
fn region_auto(sequence: u64, segs: &[(u32, u16, Vec<u8>)]) -> Vec<u8> {
    let index_end = HEADER_LEN + segs.len() * ENTRY_LEN;
    let mut entries = Vec::with_capacity(segs.len());
    let mut arena = Vec::new();
    for (id, kind, seg) in segs {
        let pad = (8 - seg.len() % 8) % 8;
        let off = index_end + arena.len();
        entries.push((*id, *kind, off as u64, seg.len() as u32));
        arena.extend_from_slice(seg);
        arena.extend(std::iter::repeat_n(0u8, pad));
    }
    assemble_region(sequence, 0, &entries, &arena)
}

fn padded(v: u64) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

fn pad8(mut seg: Vec<u8>) -> Vec<u8> {
    while !seg.len().is_multiple_of(8) {
        seg.push(0);
    }
    seg
}

// ── golden 单源（构造器 + 期望快照；regenerate 与测试共用）──

/// golden 夹具字节（跨语言共享 .bin 的唯一来源）。
fn golden_region(name: &str) -> Vec<u8> {
    let seg1 = tlv(TAG_U64, &padded(1));
    match name {
        "basic" => region_auto(
            2,
            &[
                (0, 1, tlv(TAG_U64, &padded(42))),
                (1, 1, tlv(TAG_UTF8, b"hello")),
                (2, 1, tlv(TAG_BYTES, &(0u8..16).collect::<Vec<_>>())),
                (3, 1, tlv(TAG_JSON, br#"{"a":[1,2]}"#)),
                (4, 0, tlv(TAG_U64, &padded(9))),
            ],
        ),
        // (7, kind 9) 不在声明词表 ⇒ 整条跳过；(3) 段内未知 tag ⇒ 整段失效；
        // 其余照常解出。跳过计数 2、resync。
        "skip_unknown" => {
            let bad = pad8(tlv(0x20, &[1, 2, 3, 4]));
            region_auto(
                2,
                &[
                    (0, 1, seg1),
                    (7, 9, tlv(TAG_U64, &padded(4))),
                    (3, 1, bad),
                    (4, 1, tlv(TAG_U64, &padded(5))),
                ],
            )
        }
        "odd_seq" => region_auto(3, &[(0, 1, seg1)]),
        // 段声称 25 字节（TLV 头 5 + TAG_BYTES 载荷 20），arena 只放 16 ⇒ 段
        // 切片越出区域（区域级 Truncated 结构损坏，非段内失效）。
        "truncated_arena" => {
            let mut t = tlv(TAG_BYTES, &(0u8..8).collect::<Vec<_>>());
            t[1..5].copy_from_slice(&20u32.to_le_bytes());
            let arena = pad8(t); // 16 字节
            let off = (HEADER_LEN + ENTRY_LEN) as u64;
            assemble_region(2, 0, &[(0, 1, off, (TLV_HEADER_LEN + 20) as u32)], &arena)
        }
        "overlap_segments" => {
            let index_end = HEADER_LEN + 2 * ENTRY_LEN;
            let mut arena = tlv(TAG_U64, &padded(42));
            // 第二条从 off+8 起、自身是合法 TLV ⇒ arena：seg(13) + 填充 5 + seg(13)。
            arena.extend_from_slice(&[0u8; 5]);
            arena.extend_from_slice(&tlv(TAG_U64, &padded(42)));
            assemble_region(
                2,
                0,
                &[
                    (0, 1, index_end as u64, 13),
                    (1, 1, (index_end + 8) as u64, 13),
                ],
                &arena,
            )
        }
        // offset 8 对齐的 usize::MAX-7 + len 8 ⇒ 段 end 溢出（#165 checked）。
        "end_overflow" => assemble_region(2, 0, &[(0, 1, (usize::MAX - 7) as u64, 8)], &padded(9)),
        // wraparound 邻域：u64::MAX-1 是 even ⇒ 照常解出、序列如实上报。
        "wraparound_seq" => region_auto(u64::MAX - 1, &[(0, 1, seg1)]),
        "duplicate_first" => region_auto(
            2,
            &[(5, 1, seg1.clone()), (5, 1, seg1.clone()), (6, 1, seg1)],
        ),
        "duplicate_middle" => region_auto(
            2,
            &[(4, 1, seg1.clone()), (5, 1, seg1.clone()), (5, 1, seg1)],
        ),
        "duplicate_last" => region_auto(
            2,
            &[(6, 1, seg1.clone()), (5, 1, seg1.clone()), (5, 1, seg1)],
        ),
        other => panic!("unknown golden name {other}"),
    }
}

/// golden 期望快照（手工推导；与 TS 镜像同一 canonical 形状）。
fn golden_expected(name: &str) -> Value {
    match name {
        "basic" => json!({
            "sequence": 2, "region_id": 0,
            "unknown_tags_skipped": 0, "needs_resync": false,
            "values": [[0, 42], [1, "hello"], [2, [0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15]], [3, {"a": [1, 2]}], [4, 9]],
        }),
        "skip_unknown" => json!({
            "sequence": 2, "region_id": 0,
            "unknown_tags_skipped": 2, "needs_resync": true,
            "values": [[0, 1], [4, 5]],
        }),
        "odd_seq" => json!({"error": {"kind": "writerInProgress", "sequence": 3}}),
        "truncated_arena" => {
            let total = HEADER_LEN + ENTRY_LEN + 16; // 32+24+pad8(13)=72
            let need = HEADER_LEN + ENTRY_LEN + 20 + 5; // off+end = 56+25
            let _ = total;
            json!({"error": {"kind": "truncated", "need": need, "got": HEADER_LEN + ENTRY_LEN + 16}})
        }
        // 第二条从 off+8 起落在第一条 TLV 载荷内：段头读出保留 tag ⇒ 第二段
        // 整段失效（计数 + resync），第一条照常解出，不 panic 不整区失败。
        "overlap_segments" => json!({
            "sequence": 2, "region_id": 0,
            "unknown_tags_skipped": 1, "needs_resync": true,
            "values": [[0, 42]],
        }),
        "end_overflow" => {
            json!({"error": {"kind": "malformed", "detail": "segment end overflows"}})
        }
        "wraparound_seq" => json!({
            "sequence": u64::MAX.wrapping_sub(1).to_string(), "region_id": 0,
            "unknown_tags_skipped": 0, "needs_resync": false,
            "values": [[0, 1]],
        }),
        "duplicate_first" | "duplicate_middle" | "duplicate_last" => {
            json!({"error": {"kind": "malformed", "detail": "duplicate BindingId in index"}})
        }
        other => panic!("unknown golden name {other}"),
    }
}

/// golden 差分主闸：字节恒等 + 默认值面 == 期望 + 旁路值面平价。
#[test]
fn golden_fixtures_differential() {
    for name in [
        "basic",
        "skip_unknown",
        "odd_seq",
        "truncated_arena",
        "overlap_segments",
        "end_overflow",
        "wraparound_seq",
        "duplicate_first",
        "duplicate_middle",
        "duplicate_last",
    ] {
        let committed =
            std::fs::read(format!("{GOLDEN_DIR}/{name}.bin")).expect("golden .bin present");
        assert_eq!(
            committed,
            golden_region(name),
            "golden {name}.bin drifted from shared builder"
        );
        let expected: Value = serde_json::from_str(
            &std::fs::read_to_string(format!("{GOLDEN_DIR}/{name}.expected.json"))
                .expect("golden expected present"),
        )
        .expect("expected json parses");
        assert_eq!(
            expected,
            golden_expected(name),
            "golden {name} expected.json drifted from single source"
        );

        let got = match RegionReader::read_snapshot(&committed, &DECLS_KIND1) {
            Ok(r) => canonical_ok(&r),
            Err(e) => canonical_err(&e),
        };
        assert_eq!(got, expected, "golden {name}: default sink diverged");
        let got_raw = match RegionReader::read_snapshot_raw(&committed, &DECLS_KIND1) {
            Ok(r) => canonical_raw(&r),
            Err(e) => canonical_err(&e),
        };
        assert_eq!(got_raw, expected, "golden {name}: raw sink diverged");
    }
}

/// RegionRead → canonical JSON（values 按 id 排序；>2^53 的 sequence 折字符串，
/// 防 JSON 双侧精度差）。
fn canonical_ok(r: &RegionRead) -> Value {
    canonical_core(
        r.sequence,
        r.region_id,
        r.unknown_tags_skipped,
        r.needs_resync,
        &r.values,
    )
}

/// RegionReadRaw → 默认值面同形状 canonical（`into_value` 平价转换）。
fn canonical_raw(r: &RegionReadRaw<'_>) -> Value {
    let values: Vec<(BindingId, Value)> = r
        .values
        .iter()
        .map(|(i, v)| (*i, v.clone().into_value()))
        .collect();
    canonical_core(
        r.sequence,
        r.region_id,
        r.unknown_tags_skipped,
        r.needs_resync,
        &values,
    )
}

fn canonical_core(
    sequence: u64,
    region_id: u32,
    unknown_tags_skipped: u64,
    needs_resync: bool,
    values: &[(BindingId, Value)],
) -> Value {
    let mut values: Vec<(u32, &Value)> = values.iter().map(|(i, v)| (i.0, v)).collect();
    values.sort_by_key(|(i, _)| *i);
    json!({
        "sequence": if sequence <= 1 << 53 { json!(sequence) } else { json!(sequence.to_string()) },
        "region_id": region_id,
        "unknown_tags_skipped": unknown_tags_skipped,
        "needs_resync": needs_resync,
        "values": values.into_iter().map(|(i, v)| json!([i, v])).collect::<Vec<_>>(),
    })
}

fn canonical_err(e: &RegionError) -> Value {
    match e {
        RegionError::BadMagic => json!({"error": {"kind": "badMagic"}}),
        RegionError::UnsupportedVersion { major } => {
            json!({"error": {"kind": "unsupportedVersion", "major": major}})
        }
        RegionError::Truncated { need, got } => {
            json!({"error": {"kind": "truncated", "need": need, "got": got}})
        }
        RegionError::Malformed { detail } => {
            json!({"error": {"kind": "malformed", "detail": detail}})
        }
        RegionError::WriterInProgress { sequence } => {
            json!({"error": {"kind": "writerInProgress", "sequence": sequence}})
        }
        RegionError::RetryExhausted { attempts } => {
            json!({"error": {"kind": "retryExhausted", "attempts": attempts}})
        }
        e => panic!("unexpected region error variant: {e:?}"),
    }
}

/// 重生成 docs/view-golden/（覆盖写；重跑需要时显式：
/// `cargo +1.96.0 test -p udf-skeleton-infra --all-features --test view_region_scan -- --ignored regenerate`）。
#[test]
#[ignore = "generator: overwrites docs/view-golden/; run explicitly"]
fn regenerate_golden_fixtures() {
    std::fs::create_dir_all(GOLDEN_DIR).expect("mkdir docs/view-golden");
    for name in [
        "basic",
        "skip_unknown",
        "odd_seq",
        "truncated_arena",
        "overlap_segments",
        "end_overflow",
        "wraparound_seq",
        "duplicate_first",
        "duplicate_middle",
        "duplicate_last",
    ] {
        std::fs::write(format!("{GOLDEN_DIR}/{name}.bin"), golden_region(name)).expect("write bin");
        std::fs::write(
            format!("{GOLDEN_DIR}/{name}.expected.json"),
            format!(
                "{}\n",
                serde_json::to_string_pretty(&golden_expected(name)).expect("json")
            ),
        )
        .expect("write expected");
    }
    // JSON 通道 golden（decode_batch 版本闸）。
    std::fs::write(
        format!("{GOLDEN_DIR}/batch_basic.json"),
        r#"{"protocol_version":1,"patches":[{"kind":1,"path":"/x","value":42},{"kind":9,"path":"/x","value":1},{"path":"/y","value":null}]}"#,
    )
    .expect("write batch");
    std::fs::write(
        format!("{GOLDEN_DIR}/batch_basic.expected.json"),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&json!({
                "patches": [["/x", 1, 42]],
                "unknown_tags_skipped": 2,
                "needs_resync": true,
                "unsupported_version": false,
            }))
            .expect("json")
        ),
    )
    .expect("write batch expected");
    std::fs::write(
        format!("{GOLDEN_DIR}/batch_unsupported.json"),
        r#"{"protocol_version":99,"patches":[{"kind":1,"path":"/x","value":42}]}"#,
    )
    .expect("write batch");
    std::fs::write(
        format!("{GOLDEN_DIR}/batch_unsupported.expected.json"),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&json!({
                "patches": [],
                "unknown_tags_skipped": 0,
                "needs_resync": true,
                "unsupported_version": true,
            }))
            .expect("json")
        ),
    )
    .expect("write batch expected");
}

fn canonical_batch(
    patches: &[(String, u16, Value)],
    unknown: u64,
    resync: bool,
    unsupported: bool,
) -> Value {
    json!({
        "patches": patches.iter().map(|(p, k, v)| json!([p, k, v])).collect::<Vec<_>>(),
        "unknown_tags_skipped": unknown,
        "needs_resync": resync,
        "unsupported_version": unsupported,
    })
}

/// JSON 通道 golden：decode_batch 对共享夹具的输出 == 期望快照。
#[test]
fn golden_batch_differential() {
    use skeleton_infra::view::read::decode_batch;
    let decls = [BindingDecl {
        path: "/x",
        kind: PayloadTag(1),
    }];
    for name in ["batch_basic", "batch_unsupported"] {
        let batch: Value = serde_json::from_str(
            &std::fs::read_to_string(format!("{GOLDEN_DIR}/{name}.json")).expect("batch fixture"),
        )
        .expect("batch parses");
        let expected: Value = serde_json::from_str(
            &std::fs::read_to_string(format!("{GOLDEN_DIR}/{name}.expected.json"))
                .expect("batch expected"),
        )
        .expect("expected parses");
        let out = decode_batch(&batch, &decls);
        let got = canonical_batch(
            &out.patches
                .iter()
                .map(|p| (p.path.to_string(), p.kind.0, p.value.clone()))
                .collect::<Vec<_>>(),
            out.unknown_tags_skipped,
            out.needs_resync,
            out.unsupported_version,
        );
        assert_eq!(got, expected, "golden {name}: decode_batch diverged");
    }
}

// ── ① 重复检测矩阵（行为不变：重复恒 Malformed；hostile 唯一恒 Ok）──

fn scan_once(bytes: &[u8]) -> RegionRead {
    RegionReader::read_snapshot(bytes, &DECLS_KIND1).expect("valid region")
}

/// 重复对落位 (p, p+1)（first/middle/last = 对的起点位置）。
fn region_with_dup_pair(p: usize, n: usize) -> Vec<u8> {
    let id = |i: u32| i.wrapping_mul(4_099).wrapping_add(1);
    let seg = tlv(TAG_U64, &padded(7));
    let mut segs: Vec<(u32, u16, Vec<u8>)> =
        (0..n as u32).map(|i| (id(i), 1u16, seg.clone())).collect();
    segs[p + 1].0 = segs[p].0;
    region_auto(2, &segs)
}

#[test]
fn duplicate_binding_id_rejected_first_middle_last() {
    for (name, p) in [("first", 0usize), ("middle", 2), ("last", 3)] {
        let bytes = region_with_dup_pair(p, 5);
        match RegionReader::read_snapshot(&bytes, &DECLS_KIND1) {
            Err(RegionError::Malformed { detail }) => {
                assert_eq!(detail, "duplicate BindingId in index", "{name}");
            }
            other => panic!("{name}: expected malformed, got {other:?}"),
        }
        // 旁路值面同判定（同一扫描）。
        assert!(matches!(
            RegionReader::read_snapshot_raw(&bytes, &DECLS_KIND1),
            Err(RegionError::Malformed { .. })
        ));
    }
}

/// 位反转敌意分布（u32 双射 ⇒ 恒唯一）：50k 条目照常解出（O(N) 判定的正确性
/// 面；计时面走 view_region_scan 基准）。
#[test]
fn hostile_unique_ids_decode() {
    let bytes = region_scan_fixture(50_000, Dist::Hostile);
    let r = scan_once(&bytes);
    assert_eq!(r.values.len(), 50_000);
    assert!(!r.needs_resync);
    assert_eq!(r.unknown_tags_skipped, 0);
}

// ── ④ 越界矩阵 ──

#[test]
fn offset_and_length_overflow_are_typed() {
    let decls = &DECLS_KIND1[..];
    // offset 溢出：8 对齐的 usize::MAX-7 + len 8 ⇒ end 溢出（#165 checked_add）。
    let huge = (usize::MAX - 7) as u64;
    let bytes = assemble_region(2, 0, &[(0, 1, huge, 8)], &padded(9));
    assert!(matches!(
        RegionReader::read_snapshot(&bytes, decls),
        Err(RegionError::Malformed {
            detail: "segment end overflows"
        })
    ));
    // 同族敌意：offset 未 8 对齐（usize::MAX-7-1）⇒ 对齐闸。
    let bytes = assemble_region(2, 0, &[(0, 1, huge - 1, 8)], &padded(9));
    assert!(matches!(
        RegionReader::read_snapshot(&bytes, decls),
        Err(RegionError::Malformed {
            detail: "segment offset is not 8-byte aligned"
        })
    ));
    // len 溢出（u32::MAX）+ 小区域 ⇒ Truncated（end 未溢出但越界）。
    let bytes = assemble_region(
        2,
        0,
        &[(0, 1, (HEADER_LEN + ENTRY_LEN) as u64, u32::MAX)],
        &[],
    );
    match RegionReader::read_snapshot(&bytes, decls) {
        Err(RegionError::Truncated { .. }) => {}
        other => panic!("expected truncated, got {other:?}"),
    }
    // 截断索引：header 声称 count=3、索引只放 2 条 ⇒ Truncated{need=32+3*24}。
    let arena = pad8(tlv(TAG_U64, &padded(1)));
    let ie = (HEADER_LEN + 3 * ENTRY_LEN) as u64;
    let full = assemble_region(
        2,
        0,
        &[(0, 1, ie, 13), (1, 1, ie, 13), (2, 1, ie, 13)],
        &arena,
    );
    let mut t = Vec::new();
    t.extend_from_slice(&full[..HEADER_LEN + 2 * ENTRY_LEN]);
    t.extend_from_slice(&arena);
    match RegionReader::read_snapshot(&t, decls) {
        Err(RegionError::Truncated { need, .. }) => {
            assert_eq!(need, HEADER_LEN + 3 * ENTRY_LEN)
        }
        other => panic!("expected truncated index, got {other:?}"),
    }
}

#[test]
fn overlapping_entries_degrade_per_entry() {
    // 两段重叠（off 差 8）：第二条的段头落在第一条 TLV 载荷内 ⇒ 敌意写入按
    // **段内不可解**降级（计数 + resync、第一条照常解出），不 panic、不整区
    // 失败。**pin 行为**：v1 读侧按独立段解码（规格 §7.5 结构损坏清单不含段
    // 间重叠；写侧 append-only arena 不可能产出此形态——出现即写侧越权，但
    // 逐段独立解码仍安全，不引入需要排序的整区重叠检查）。
    let index_end = HEADER_LEN + 2 * ENTRY_LEN;
    let mut arena = tlv(TAG_U64, &padded(42));
    arena.extend_from_slice(&[0u8; 5]); // 第二条 off+8 起、自身是合法 TLV
    arena.extend_from_slice(&tlv(TAG_U64, &padded(42)));
    let bytes = assemble_region(
        2,
        0,
        &[
            (0, 1, index_end as u64, 13),
            (1, 1, (index_end + 8) as u64, 13),
        ],
        &arena,
    );
    let r = scan_once(&bytes);
    assert_eq!(r.values, vec![(BindingId(0), json!(42))]);
    assert_eq!(r.unknown_tags_skipped, 1);
    assert!(r.needs_resync);
}

#[test]
fn unknown_tag_and_truncated_header_fall_out_per_entry() {
    let decls = &DECLS_KIND1[..];
    // 未知 TLV tag（0x20 框架保留段）：整段失效 + 计数 + resync，其余保留。
    let bad = pad8(tlv(0x20, &[1, 2, 3, 4]));
    let good = tlv(TAG_U64, &padded(5));
    let bytes = region_auto(2, &[(0, 1, bad), (1, 1, good.clone())]);
    let r = scan_once(&bytes);
    assert_eq!(r.unknown_tags_skipped, 1);
    assert!(r.needs_resync);
    assert_eq!(r.values, vec![(BindingId(1), json!(5))]);
    // 截断的 TLV 头（段只有 3 字节）：同款整段失效。
    let stub = pad8(vec![TAG_NULL, 0, 0, 0]);
    let bytes = region_auto(2, &[(0, 1, stub), (1, 1, good)]);
    let r = RegionReader::read_snapshot(&bytes, decls).expect("region ok");
    assert_eq!(r.unknown_tags_skipped, 1);
    assert!(r.needs_resync);
}

#[test]
fn odd_even_and_wraparound_sequences() {
    let decls = &DECLS_KIND1[..];
    let seg = tlv(TAG_U64, &padded(1));
    let bytes = region_auto(3, &[(0, 1, seg.clone())]); // odd
    match RegionReader::read_snapshot(&bytes, decls) {
        Err(RegionError::WriterInProgress { sequence }) => assert_eq!(sequence, 3),
        other => panic!("expected writerInProgress, got {other:?}"),
    }
    // wraparound 邻域：u64::MAX-1 为 even ⇒ 照常解出并如实上报序列。
    let bytes = region_auto(u64::MAX - 1, &[(0, 1, seg.clone())]);
    let r = RegionReader::read_snapshot(&bytes, decls).expect("even near max is valid");
    assert_eq!(r.sequence, u64::MAX - 1);
    assert_eq!(r.values[0].1, json!(1));
    // u64::MAX 为 odd ⇒ 拒收。
    let bytes = region_auto(u64::MAX, &[(0, 1, seg)]);
    assert!(matches!(
        RegionReader::read_snapshot(&bytes, decls),
        Err(RegionError::WriterInProgress { .. })
    ));
}

/// 多 TLV 段：默认值面折 `Value::Array`，旁路折 `RawValue::List`，平价成立。
#[test]
fn multi_tlv_segment_combines_in_both_sinks() {
    // len 记未填充长度：段本体 20B（region_auto 自行补齐 arena 槽位）。
    let mut seg = tlv(TAG_U64, &padded(1));
    seg.extend_from_slice(&tlv(TAG_UTF8, b"hi"));
    let bytes = region_auto(2, &[(0, 1, seg)]);
    let r = scan_once(&bytes);
    assert_eq!(r.values[0].1, json!([1, "hi"]));
    let rr = RegionReader::read_snapshot_raw(&bytes, &DECLS_KIND1).expect("ok");
    assert_eq!(
        rr.values[0].1,
        RawValue::List(vec![RawValue::U64(1), RawValue::Utf8("hi")])
    );
    assert_eq!(rr.values[0].1.clone().into_value(), r.values[0].1);
}

/// 标量/UTF8/JSON/null 的旁路平价（Bytes 之外的已知 tag 逐一对表）。
#[test]
fn raw_sink_scalar_parity() {
    let json_seg = pad8(tlv(TAG_JSON, br#"{"a":[1,2],"b":"x"}"#));
    let bytes = region_auto(
        2,
        &[
            (0, 1, tlv(TAG_U64, &1234u64.to_le_bytes())),
            (1, 1, tlv(TAG_UTF8, "héllo".as_bytes())),
            (2, 1, tlv(TAG_NULL, &[])),
            (3, 1, json_seg),
        ],
    );
    let rv = scan_once(&bytes);
    let rr = RegionReader::read_snapshot_raw(&bytes, &DECLS_KIND1).expect("ok");
    assert_eq!(rr.values[0].1, RawValue::U64(1234));
    assert_eq!(rr.values[1].1, RawValue::Utf8("héllo"));
    assert_eq!(rr.values[2].1, RawValue::Null);
    assert_eq!(
        rr.values[3].1,
        RawValue::Json(json!({"a": [1, 2], "b": "x"}))
    );
    for ((_, a), (_, b)) in rv.values.iter().zip(rr.values.iter()) {
        assert_eq!(a, &b.clone().into_value());
    }
}
