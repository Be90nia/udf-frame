//! B2 G23 稳定向量与病态输入矩阵（#335 B.2 正典）——现状锚，零产品码。
//!
//! 正典：「ID 的病态输入和稳定向量」。既有 `tests/id.rs` 全部为「生成后
//! 自检」（IdGen 时间线/RFC 布局位面/注册表），**无冻结向量**；解析面病态
//! 仅 2 例 Shape。本文件补：
//!
//! 1. **冻结稳定向量**：手算 128 位三元组（连字 hex ↔ `u128` ↔ RFC 9562
//!    §5.7 字段位面 ts_ms/ver/rand_a/var/rand_b），独立于任何生成时间线；
//!    含全零/全 `f` 透明载体向量（`from_u128` 形状不校验契约的解析面对偶）；
//! 2. **解析病态矩阵**：Shape 优先于 Hex（实现先查形状后查数字，id.rs
//!    parse 路径 :225→:230）、非 ASCII 仿数字、段数/段长族、错误 Display
//!    文案逐字（「错误契约文案逐字」纪律）。

use std_ext::id::{Id, IdParseError};

/// 冻结向量：ts_ms=1_700_000_000_000，ver=7，rand_a=0xABC，var=0b10，
/// rand_b=0x0123_4567_89AB_CDEF（62 位域内）。
const VECTOR: u128 = (1_700_000_000_000u128 << 80)
    | (7u128 << 76)
    | (0xABCu128 << 64)
    | (0b10u128 << 62)
    | 0x0123_4567_89AB_CDEFu128;

const VECTOR_HYPHEN: &str = "018bcfe5-6800-7abc-8123-456789abcdef";

/// 冻结稳定向量：hex 串 ↔ u128 ↔ RFC 9562 §5.7 字段位面三元组逐项对表。
#[test]
fn frozen_vector_u128_fields_display_triple() {
    let id = Id::from_u128(VECTOR);
    assert_eq!(id.as_u128(), VECTOR);
    assert_eq!(
        id.to_string(),
        VECTOR_HYPHEN,
        "Display = 标准连字形（小写）"
    );

    let parsed: Id = VECTOR_HYPHEN.parse().expect("冻结向量必可解析");
    assert_eq!(parsed, id, "FromStr ↔ Display 双向闭环");

    // RFC 9562 §5.7 位面：ts_ms[127:80] / ver[79:76] / rand_a[75:64] /
    // var[63:62] / rand_b[61:0]——期望值全部手算冻结，非生成后自检。
    let bits = parsed.as_u128();
    assert_eq!((bits >> 80) as u64, 1_700_000_000_000, "ts_ms 位面");
    assert_eq!((bits >> 76) & 0xF, 7, "version nibble");
    assert_eq!((bits >> 64) & 0xFFF, 0xABC, "rand_a（同毫秒计数器）位面");
    assert_eq!((bits >> 62) & 0b11, 0b10, "variant 位面（RFC `10x`）");
    assert_eq!(
        bits & ((1u128 << 62) - 1),
        0x0123_4567_89AB_CDEF,
        "rand_b 位面"
    );

    // 大写 hex 输入接受（RFC 解析器惯例），Display 恒小写出
    let upper: Id = VECTOR_HYPHEN.to_ascii_uppercase().parse().unwrap();
    assert_eq!(upper, id);
    assert_eq!(upper.to_string(), VECTOR_HYPHEN);

    // 透明载体两端：全零 / 全 f（ver=nibble f、var=11b 均不校验——数值面
    // 是透明载体，位语义归消费方，from_u128 doc 契约的解析面对偶）
    let zero: Id = "00000000-0000-0000-0000-000000000000".parse().unwrap();
    assert_eq!(zero.as_u128(), 0);
    assert_eq!(zero.to_string(), "00000000-0000-0000-0000-000000000000");
    let max: Id = "ffffffff-ffff-ffff-ffff-ffffffffffff".parse().unwrap();
    assert_eq!(max.as_u128(), u128::MAX);
    assert_eq!(max.to_string(), "ffffffff-ffff-ffff-ffff-ffffffffffff");
}

/// 解析病态矩阵：Shape/Hex 分型、Shape 优先于 Hex、非 ASCII 仿数字、
/// 段数/段长族、错误 Display 文案逐字。
#[test]
fn parse_pathological_matrix_shape_priority_and_display() {
    // ── 分型：形状合法但数字非法 ⇒ Hex ──
    // 末位 'g' 非 hex（形状 8-4-4-4-12 完全合法）
    assert_eq!(
        "018bcfe5-6800-7abc-8123-456789abcdeg".parse::<Id>(),
        Err(IdParseError::Hex)
    );
    // 非 ASCII 仿数字（U+FF41 全角 a）不得被静默收下。语义实测：段长按
    // **字节**计（`str::len`），全角 a = 3 字节 ⇒ 段字节长 14 ≠ 12 ⇒ Shape
    //——非 ASCII 仿数字恒以 Shape 拒（Hex 类只能由 ASCII 非 hex 字符造出）。
    assert_eq!(
        "018bcfe5-6800-7abc-8123-456789abcdeａ".parse::<Id>(),
        Err(IdParseError::Shape)
    );
    // 段内空串（连续连字）= 段长不符 ⇒ Shape
    assert_eq!(
        "018bcfe5--7abc-8123-456789abcdef".parse::<Id>(),
        Err(IdParseError::Shape)
    );
    // ASCII 非法字符 + 非法段长混合但段长先坏 ⇒ Shape（优先序旁证，与
    // 'g' 例互为两端：形状好 ⇒ Hex；形状坏 ⇒ Shape 压过 Hex）
    assert_eq!(
        "018bcfe5-g800-7abc-8123-456789abcdef!".parse::<Id>(),
        Err(IdParseError::Shape)
    );

    // ── 优先序：形状与数字双坏 ⇒ Shape（先查形状后查数字）──
    assert_eq!("zz".parse::<Id>(), Err(IdParseError::Shape));
    // 首段 9 位（其余段全合法 hex）
    assert_eq!(
        "123456789-6800-7abc-8123-456789abcdef".parse::<Id>(),
        Err(IdParseError::Shape)
    );
    // 段数 6（多一段）
    assert_eq!(
        "018bcfe5-6800-7abc-8123-4567-89abcdef".parse::<Id>(),
        Err(IdParseError::Shape)
    );
    // 段数 4（少一段）
    assert_eq!(
        "018bcfe5-68007abc-81234567-89abcdef".parse::<Id>(),
        Err(IdParseError::Shape)
    );
    // 连字位置漂移（8-4-5-4-11）
    assert_eq!(
        "018bcfe5-6800-7abc8-123-456789abcde".parse::<Id>(),
        Err(IdParseError::Shape)
    );
    // 35/37 字符
    assert_eq!(
        "018bcfe5-6800-7abc-8123-456789abcde".parse::<Id>(),
        Err(IdParseError::Shape)
    );
    assert_eq!(
        "018bcfe5-6800-7abc-8123-456789abcdeff".parse::<Id>(),
        Err(IdParseError::Shape)
    );
    // 空串 / 单字符 / 纯连字
    assert_eq!("".parse::<Id>(), Err(IdParseError::Shape));
    assert_eq!("z".parse::<Id>(), Err(IdParseError::Shape));
    assert_eq!(
        "--------------------".parse::<Id>(),
        Err(IdParseError::Shape)
    );

    // ── 错误 Display 文案逐字（公开错误契约）──
    assert_eq!(
        IdParseError::Shape.to_string(),
        "expected 8-4-4-4-12 hyphenated hex id"
    );
    assert_eq!(IdParseError::Hex.to_string(), "invalid hex digit in id");
}
