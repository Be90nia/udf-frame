//! G10（#286）整改钉子：`SensitiveStr` Debug 脱敏、普通 `Str` 语义不变、Float 非有限值
//! 保留与 PartialEq 语义、无隐式截断（G10 不是内存预算器）。

use skeleton::fields::{FieldBag, FieldValue};

/// 唯一可识别秘密标记：任何打印面泄露都会被断言文本直接暴露。
const SECRET: &str = "Bearer SECRET-MARKER-K4R2";

/// 票面 G10-D1：`SensitiveStr` Debug 固定 redacted 标记；bag Debug 经 FieldValue 继承
/// 脱敏；显式 match 仍可取回原值（导出方按自身权限/脱敏策略消费）。
#[test]
fn sensitive_str_debug_is_redacted_in_value_and_bag() {
    let value = FieldValue::SensitiveStr(String::from(SECRET));
    let debug = format!("{value:?}");
    assert!(!debug.contains(SECRET), "Debug 泄露敏感值: {debug}");
    assert_eq!(debug, "SensitiveStr(<redacted>)", "固定 redacted 标记");

    let mut bag = FieldBag::new();
    bag.insert("auth.token", FieldValue::SensitiveStr(String::from(SECRET)));
    bag.insert("peer", FieldValue::Str(String::from("edge-7")));
    let bag_debug = format!("{bag:?}");
    assert!(
        !bag_debug.contains(SECRET),
        "bag Debug 泄露敏感值: {bag_debug}"
    );
    assert!(
        bag_debug.contains("redacted"),
        "bag Debug 经 FieldValue 继承脱敏"
    );

    // 显式访问取回原值（变体形状不变，non_exhaustive 通配臂照常工作）
    match bag.get("auth.token") {
        Some(FieldValue::SensitiveStr(raw)) => assert_eq!(raw, SECRET),
        other => panic!("变体形状不得改变: {other:?}"),
    }
}

/// 票面 G10-D1 对照面：普通 `Str` 是「调用方承诺非敏感」，Debug 行为不变。
#[test]
fn plain_str_debug_unchanged_documents_non_sensitive_promise() {
    let value = FieldValue::Str(String::from("edge-7"));
    assert_eq!(
        format!("{value:?}"),
        "Str(\"edge-7\")",
        "普通 Str Debug 行为不变"
    );
}

/// 票面 G10-D3：非有限值合法存在——insert 不拒绝/归零/字符串化，get 原样取回；
/// PartialEq 保持 IEEE 语义（NaN ≠ NaN、+0 == -0），不作快照身份/缓存键。
#[test]
fn float_non_finite_values_preserved_with_ieee_partial_eq() {
    let mut bag = FieldBag::new();
    bag.insert("nan", FieldValue::Float(f64::NAN));
    bag.insert("pos_inf", FieldValue::Float(f64::INFINITY));
    bag.insert("neg_inf", FieldValue::Float(f64::NEG_INFINITY));
    bag.insert("pos_zero", FieldValue::Float(0.0));
    bag.insert("neg_zero", FieldValue::Float(-0.0));

    match bag.get("nan") {
        Some(FieldValue::Float(v)) => assert!(v.is_nan(), "NaN 原样保留"),
        other => panic!("{other:?}"),
    }
    assert_eq!(bag.get("pos_inf"), Some(&FieldValue::Float(f64::INFINITY)));
    assert_eq!(
        bag.get("neg_inf"),
        Some(&FieldValue::Float(f64::NEG_INFINITY))
    );
    assert_eq!(bag.get("pos_zero"), Some(&FieldValue::Float(0.0)));
    assert_eq!(bag.get("neg_zero"), Some(&FieldValue::Float(-0.0)));

    // PartialEq 钉死 IEEE 语义：NaN 自反破缺、无穷分号、±0 相等
    assert_ne!(FieldValue::Float(f64::NAN), FieldValue::Float(f64::NAN));
    assert_eq!(
        FieldValue::Float(f64::INFINITY),
        FieldValue::Float(f64::INFINITY)
    );
    assert_ne!(
        FieldValue::Float(f64::INFINITY),
        FieldValue::Float(f64::NEG_INFINITY)
    );
    assert_eq!(
        FieldValue::Float(0.0),
        FieldValue::Float(-0.0),
        "IEEE：+0 == -0"
    );

    // 位级不同的 NaN payload 互不等；需要位级身份时用 to_bits（非 PartialEq）
    let nan_a = FieldValue::Float(f64::from_bits(0x7ff8_0000_0000_0001));
    let nan_b = FieldValue::Float(f64::from_bits(0x7ff8_0000_0000_0002));
    assert_ne!(nan_a, nan_b, "不同 NaN payload 按 IEEE 不相等");
    match (bag.get("pos_zero"), bag.get("neg_zero")) {
        (Some(&FieldValue::Float(p)), Some(&FieldValue::Float(n))) => {
            assert_eq!(p, n, "PartialEq 视 ±0 相等");
            assert_ne!(p.to_bits(), n.to_bits(), "位级仍可区分 ±0");
        }
        other => panic!("{other:?}"),
    }
}

/// 票面 G10-D4：G10 无内存预算职责——不做隐式截断，大 payload 字节级无损往返；
/// 预算（event bytes/字段数/单值 bytes/批次 bytes）归调用方与导出方。
#[test]
fn no_implicit_truncation_large_payload_roundtrips_byte_exact() {
    let big = "x".repeat(1024 * 1024);
    let mut bag = FieldBag::new();
    bag.insert("big", FieldValue::Str(big.clone()));
    match bag.get("big") {
        Some(FieldValue::Str(v)) => {
            assert_eq!(v.len(), 1024 * 1024, "无隐式截断");
            assert_eq!(*v, big, "字节级无损");
        }
        other => panic!("{other:?}"),
    }
}
