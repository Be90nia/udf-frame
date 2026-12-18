//! G30 整改（GH #306）Unicode 边界向量：非 ASCII word-char 契约（G30-D1）、
//! scalar vs grapheme 截断（G30-D2）、byte 距离与 NFC/NFD 不归一化（G30-D3）。
//! 票面纪律「禁凭记忆」：全部向量为实字符字面量，期望值按 ASCII 子集契约
//! 逐字推导（非 ASCII = word char；ASCII 折叠 1↔1）。

use std_ext::text::{
    edit_distance, edit_distance_normalized, to_camel_case, to_kebab_case, to_pascal_case,
    to_screaming_snake_case, to_snake_case, truncate_chars,
};

// ── G30-D1：Unicode 空白/标点/emoji 均为 word char，不当分隔符 ──

#[test]
fn unicode_whitespace_and_punctuation_are_word_chars() {
    // 全角空格 U+3000 / NBSP U+00A0 / 全角逗号 U+FF0C / 顿号 U+3001 /
    // 破折号 U+2014 / emoji U+1F600——全部非 ASCII → 词内原样保留（Lower 形恒等）。
    for src in [
        "hello\u{00A0}world",
        "hello\u{3000}world",
        "hello，world",
        "hello、world",
        "hello—world",
        "hello😀world",
    ] {
        assert_eq!(to_snake_case(src), src, "snake {src:?}");
        assert_eq!(to_kebab_case(src), src, "kebab {src:?}");
        assert_eq!(to_camel_case(src), src, "camel {src:?}");
    }
    // Upper/Capitalized 形只折叠 ASCII 字母，非 ASCII 原样（破折号样本钉死）。
    assert_eq!(to_pascal_case("hello—world"), "Hello—world");
    assert_eq!(to_screaming_snake_case("hello—world"), "HELLO—WORLD");
    // 组合附加符号在词内不触发边界、原样保留（case 面同样不归一化）。
    assert_eq!(to_snake_case("e\u{0301}x"), "e\u{0301}x");
    // NFD 输入 → NFD 输出（组合符非 ASCII 原样保留，不预组合、不归一化）
    assert_eq!(to_snake_case("cafe\u{0301}Latte"), "cafe\u{0301}_latte");
}

// ── G30-D2：truncate 是 Unicode scalar 截断，不是 grapheme/显示宽 ──

#[test]
fn truncate_chars_is_scalar_not_grapheme() {
    // combining sequence：2 scalar → max=1 只留 'e'（grapheme 视角是 1 字符）
    assert_eq!(truncate_chars("e\u{0301}", 1), "e");
    // ZWJ family emoji：5 scalar → 只留首 scalar
    assert_eq!(
        truncate_chars("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", 1),
        "\u{1F468}"
    );
    // 国旗 regional indicator 对：max=1 留单 RI（仍是合法 UTF-8，不 panic）
    assert_eq!(truncate_chars("\u{1F1FA}\u{1F1F8}", 1), "\u{1F1FA}");
    // variation selector：base + VS16 → 只留 base
    assert_eq!(truncate_chars("\u{2764}\u{FE0F}", 1), "\u{2764}");
    // skin tone modifier：👋 + 浅肤 → 只留 👋
    assert_eq!(truncate_chars("\u{1F44B}\u{1F3FB}", 1), "\u{1F44B}");
}

#[test]
fn truncate_chars_bounds_0_1_half_full() {
    assert_eq!(truncate_chars("中文", 0), "");
    assert_eq!(truncate_chars("中文", 1), "中");
    assert_eq!(
        truncate_chars("中文中文", 2),
        "中文",
        "半程按 scalar 计非显示宽"
    );
    assert_eq!(truncate_chars("中文", 2), "中文");
    assert_eq!(truncate_chars("中文", 99), "中文", "越界原样");
    assert_eq!(truncate_chars("", 3), "");
}

// ── G30-D3：edit_distance 是字节面，不做 NFC/NFD ──

#[test]
fn edit_distance_is_byte_level_multibyte_vectors() {
    assert_eq!(
        edit_distance("中文", "中文字"),
        3,
        "1 个 CJK 字符 = 3 字节编辑"
    );
    assert_eq!(edit_distance("😀", "😃"), 1, "4 字节 emoji 末字节差 = 1");
    assert_eq!(
        edit_distance("\u{1F1FA}\u{1F1F8}", "\u{1F1FA}"),
        4,
        "删 1 个 4 字节 RI = 4（code point 视角是 1）"
    );
    // NFC vs NFD：C3 A9 与 65 CC 81 全异 → 字节距离 3（非字符级 1）
    assert_eq!(edit_distance("é", "e\u{0301}"), 3);
}

#[test]
fn normalized_uses_max_byte_length_and_no_normalization() {
    // NFC vs NFD：距离 3 / max 字节长 3 → 相似度 0.0（不归一化的强钉）
    assert_eq!(edit_distance_normalized("é", "e\u{0301}"), 0.0);
    // 分母 = 最大字节长：("a", "中") 字节距 3，max=3 → 0.0
    assert_eq!(edit_distance_normalized("a", "中"), 0.0);
    assert_eq!(edit_distance_normalized("中文", "中文"), 1.0);
}
