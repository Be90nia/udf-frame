//! G16 双 tag 空间 golden（gh-292 P1 / DAR G16-D3 常量面）：PayloadTag(u16)
//! schema 空间与 `region_layout` TLV value tag(u8) 空间分段钉死 + 跨语言
//! 生成物（TS/Python/C）常量对表。
//!
//! 分工：payload 级逐字节跨语言 golden（Rust writer/reader × TS reader 的
//! unknown skip/resync 行为）归 G39 面（`skeleton-infra/tests/
//! view_region_wire.rs`，本波不拥有该文件）；本文件锁「命名空间不漂移」层：
//! 分段边界、TLV 表值、生成物常量三方一致。
//!
//! golden 值随真源变更须同步更新：`skeleton/src/view.rs` 文档与
//! `docs/view-bridge-constants/manifest.toml` 是唯一真源。

use skeleton::view::{PayloadTag, region_layout};

/// PayloadTag 分段（`skeleton/src/view.rs` 文档 = 唯一真源）：`0` = 未声明
/// /自描述；`0x0001..=0x7FFF` = 采用方扩展；`0x8000..=0xFFFF` = 框架保留。
fn payload_namespace(tag: u16) -> &'static str {
    match tag {
        0 => "self-describing",
        0x0001..=0x7fff => "adopter",
        _ => "framework-reserved",
    }
}

/// 边界五点 golden：0 / 1 / 0x7fff / 0x8000 / 0xffff（票面验收原值）。
#[test]
fn payload_tag_namespace_boundaries_match_spec_golden() {
    let cases = [
        (0u16, "self-describing"),
        (1, "adopter"),
        (0x7fff, "adopter"),
        (0x8000, "framework-reserved"),
        (0xffff, "framework-reserved"),
    ];
    for (tag, space) in cases {
        // PayloadTag(pub u16) 可任意构造——这正是装配期校验存在的理由；
        // 此处证明边界值可构造且语义分段与规范一致。
        let payload = PayloadTag(tag);
        assert_eq!(payload_namespace(payload.0), space, "tag={tag:#06x}");
    }
}

/// TLV value tag(u8) 表值 golden（字节怎么读）——与 PayloadTag（形状变没变）
/// 是两张不同的空间，判读通道互不引用。
#[test]
fn tlv_value_tag_table_matches_spec_golden() {
    assert_eq!(region_layout::TAG_U64, 0);
    assert_eq!(region_layout::TAG_I64, 1);
    assert_eq!(region_layout::TAG_F64, 2);
    assert_eq!(region_layout::TAG_UTF8, 3);
    assert_eq!(region_layout::TAG_BYTES, 4);
    assert_eq!(region_layout::TAG_JSON, 5);
    assert_eq!(region_layout::TAG_NULL, 6);
}

/// 跨语言常量面 golden：TS/Python/C 生成物与 Rust `region_layout` 同值
///（manifest 是唯一真源；生成物禁手改，漂移由 view_constants_gen --check
/// 与本测试双闸拦）。
#[test]
fn generated_constants_across_languages_match_rust_layout() {
    let ts = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/view-bridge-constants/view_bridge_constants.ts"
    ));
    let py = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/view-bridge-constants/view_bridge_constants.py"
    ));
    let c = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../docs/view-bridge-constants/view_bridge_constants.h"
    ));

    // 布局常量：Rust 侧取值 → 三语言生成物逐行对表。
    let layout: [(&str, u64); 8] = [
        ("HEADER_LEN", region_layout::HEADER_LEN as u64),
        ("ENTRY_LEN", region_layout::ENTRY_LEN as u64),
        ("SEG_ALIGN", region_layout::SEG_ALIGN as u64),
        ("TLV_HEADER_LEN", region_layout::TLV_HEADER_LEN as u64),
        ("INITIAL_SEQ", region_layout::INITIAL_SEQ),
        ("SEQ_STEP", region_layout::SEQ_STEP),
        ("INDEX_OFFSET_V1", region_layout::INDEX_OFFSET_V1),
        (
            "PROTOCOL_VERSION",
            u64::from(skeleton::view::PROTOCOL_VERSION),
        ),
    ];
    for (key, value) in layout {
        let ts_line = format!("export const {key} = {value} as const;");
        assert!(ts.contains(&ts_line), "TS 生成物漂移：缺 {ts_line}");
        let py_line = format!("\n{key} = {value}\n");
        assert!(
            py.contains(&py_line),
            "Python 生成物漂移：缺 {}",
            py_line.trim()
        );
        let c_line = format!("#define UVBR_{key} {value}");
        assert!(c.contains(&c_line), "C 生成物漂移：缺 {c_line}");
    }

    // 绑定身份 golden（manifest 现值）：kind(u16 schema 空间) 与路径三语言
    // 同值；manifest 变更时本表随真源同步更新。
    let bindings: [(&str, &str, u16); 2] = [
        ("COUNT", "/count", 1),
        ("DERIVED_REMAINING", "/derived/remaining", 2),
    ];
    for (tail, path, kind) in bindings {
        assert_eq!(payload_namespace(kind), "adopter", "kind {kind} 越权段");
        let ts_path = format!("export const PATH_{tail} = {path:?} as const;");
        assert!(ts.contains(&ts_path), "TS 生成物漂移：缺 {ts_path}");
        let ts_kind = format!("export const KIND_{tail} = {kind} as const;");
        assert!(ts.contains(&ts_kind), "TS 生成物漂移：缺 {ts_kind}");
        let py_kind = format!("\nKIND_{tail} = {kind}\n");
        assert!(
            py.contains(&py_kind),
            "Python 生成物漂移：缺 {}",
            py_kind.trim()
        );
        let c_kind = format!("#define UVBR_KIND_{tail} {kind}");
        assert!(c.contains(&c_kind), "C 生成物漂移：缺 {c_kind}");
    }
}
