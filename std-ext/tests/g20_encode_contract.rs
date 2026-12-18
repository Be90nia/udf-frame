//! G20 #296 整改增量契约测试（public API 面；inline ①-㉒ 之外）：
//!
//! - UTF-32LE/BE BOM 由 checked detector 显式 Unsupported（禁再误报 UTF-16），
//!   legacy `detect_unicode_scheme` 兼容行为钉死（含已知误报，作对照锚）；
//! - UTF-16 错误 offset 统一为原始输入字节偏移（含已剥 BOM 的 2 字节）；
//! - 错误优先序：BOM 矛盾 → 奇数长度 → 孤立代理项（decoder 侧）；
//! - BOM×endian×odd×double-BOM×UTF-32 前缀组合矩阵；
//! - 固定 seed Unicode scalar 往返 property（LE/BE，排除文档化的 U+FEFF
//!   开头不对称）与标量边界（D7FF/E000/FFFF/10000/10FFFF/组合字符）；
//! - hex/base64 病态输入矩阵：错误位置首/中/末、错误优先序、URL-safe
//!   canonical 尾位、长度 0/1/2/3/4/16/1KiB/64KiB/1MiB 往返；
//! - UTF-16 encode/decode 分配锚（decode 按 code-unit 预留的实测行为，与
//!   rustdoc「分配面」声明共同钉死；encode 恒定容）。
//!
//! 吞吐/配对基准（criterion + ≥10 组 OLD/NEW 配对）属预注册批次口径，不在
//! 本测试文件（见回执）。
//!
//! 口径：本文件自带**事件计数**分配器（形态照 `tests/encode_alloc.rs`）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::hint::black_box;
use std::sync::{Mutex, MutexGuard, PoisonError};

use std_ext::encode::{
    Base64Alphabet, Base64Error, HexCase, HexError, UnicodeScheme, UnicodeSchemeCheck,
    Utf16Endianness, Utf16Error, Utf32Endianness, base64_decode, base64_encode, decode_utf16_bytes,
    detect_unicode_scheme, detect_unicode_scheme_checked, encode_utf16_bytes, hex_decode,
    hex_encode,
};

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

struct EventCounting;

thread_local! {
    static WINDOW: Cell<(bool, usize)> = const { Cell::new((false, 0)) };
}

fn note_event() {
    let _ = WINDOW.try_with(|c| {
        let (open, n) = c.get();
        if open {
            c.set((true, n + 1));
        }
    });
}

// SAFETY: 纯转发 System，仅在窗内转发前累加事件计数；null 原样透传（alloc 契约）。
unsafe impl GlobalAlloc for EventCounting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note_event();
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note_event();
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note_event();
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: EventCounting = EventCounting;

/// op 执行期的分配事件数（瞬时生灭也计入；只计本线程）。
fn allocs<T>(op: impl FnOnce() -> T) -> usize {
    WINDOW.with(|c| c.set((true, 0)));
    let out = op();
    black_box(&out);
    let events = WINDOW.with(|c| c.get().1);
    WINDOW.with(|c| c.set((false, 0)));
    events
}

/// 仪器自检：窗内分配必须可见（防假绿）。
#[test]
fn alloc_counter_sees_allocations_in_window() {
    let _serial = serial();
    assert_eq!(allocs(|| Vec::<u8>::with_capacity(32)), 1);
}

/// std `encode_utf16` 显式构造 UTF-16 字节流（独立于产品 encode 函数，供
/// decode 分配锚喂真实形态输入；decode 契约吃 UTF-16 码元字节流而非文本
/// 字节）。
fn utf16_bytes(s: &str, e: Utf16Endianness) -> Vec<u8> {
    let mut out = Vec::new();
    for unit in s.encode_utf16() {
        out.extend_from_slice(&match e {
            Utf16Endianness::Le => unit.to_le_bytes(),
            Utf16Endianness::Be => unit.to_be_bytes(),
        });
    }
    out
}
/// 确定性 LCG（Numerical Recipes 常数）。
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
}

// —— G20-D1：checked detector（UTF-32 BOM fail-visible）——

#[test]
fn checked_detector_flags_both_utf32_boms_as_unsupported() {
    assert_eq!(
        detect_unicode_scheme_checked(b"\xFF\xFE\x00\x00"),
        UnicodeSchemeCheck::UnsupportedUtf32(Utf32Endianness::Le)
    );
    assert_eq!(
        detect_unicode_scheme_checked(b"\x00\x00\xFE\xFF"),
        UnicodeSchemeCheck::UnsupportedUtf32(Utf32Endianness::Be)
    );
    // 非 UTF-32 的 FF FE 00 xx（4 字节前缀不匹配）：仍按 UTF-16LE 支持。
    assert_eq!(
        detect_unicode_scheme_checked(b"\xFF\xFE\x00\x01"),
        UnicodeSchemeCheck::Supported(UnicodeScheme::Utf16Le)
    );
    // 前缀不足 4 字节：回落 UTF-16/无 BOM 语义。
    assert_eq!(
        detect_unicode_scheme_checked(b"\xFF\xFE\x00"),
        UnicodeSchemeCheck::Supported(UnicodeScheme::Utf16Le)
    );
    assert_eq!(
        detect_unicode_scheme_checked(b"\x00\x00\xFE"),
        UnicodeSchemeCheck::None
    );
    assert_eq!(
        detect_unicode_scheme_checked(b"\xEF\xBB\xBFx"),
        UnicodeSchemeCheck::Supported(UnicodeScheme::Utf8)
    );
    assert_eq!(
        detect_unicode_scheme_checked(b"\xFE\xFF"),
        UnicodeSchemeCheck::Supported(UnicodeScheme::Utf16Be)
    );
    assert_eq!(
        detect_unicode_scheme_checked(b"plain"),
        UnicodeSchemeCheck::None
    );
    assert_eq!(detect_unicode_scheme_checked(b""), UnicodeSchemeCheck::None);
}

/// legacy detector 兼容行为钉死（含已知 UTF-32LE 正向误报与 UTF-32BE None
/// 不对称——正是 checked API 的存在理由；改动即破坏兼容契约）。
#[test]
fn legacy_detector_compat_behavior_pinned_for_context() {
    assert_eq!(
        detect_unicode_scheme(b"\xFF\xFE\x00\x00"),
        UnicodeScheme::Utf16Le
    );
    assert_eq!(
        detect_unicode_scheme(b"\x00\x00\xFE\xFF"),
        UnicodeScheme::None
    );
}

// —— G20-D2：surrogate offset 统一为原始输入字节偏移 ——

#[test]
fn surrogate_error_offsets_are_original_input_byte_offsets() {
    // BOM + 孤立 high（U+D800 LE = 00 D8）后跟非 low：码元起于原始偏移 2。
    assert_eq!(
        decode_utf16_bytes(&[0xFF, 0xFE, 0x00, 0xD8, 0x61, 0x00], Utf16Endianness::Le),
        Err(Utf16Error::UnpairedSurrogate { at: 2 })
    );
    // BOM + 孤立 low（U+DC00 LE = 00 DC）在 body 偏移 2 → 原始 4。
    assert_eq!(
        decode_utf16_bytes(&[0xFF, 0xFE, 0x61, 0x00, 0x00, 0xDC], Utf16Endianness::Le),
        Err(Utf16Error::UnpairedSurrogate { at: 4 })
    );
    // BOM + 结尾悬置 high（U+D83D LE = 3D D8）→ 原始 4。
    assert_eq!(
        decode_utf16_bytes(&[0xFF, 0xFE, 0x61, 0x00, 0x3D, 0xD8], Utf16Endianness::Le),
        Err(Utf16Error::UnpairedSurrogate { at: 4 })
    );
    // BE BOM 同构（孤立 low：U+DC00 BE = DC 00）→ 原始 4。
    assert_eq!(
        decode_utf16_bytes(&[0xFE, 0xFF, 0x00, 0x61, 0xDC, 0x00], Utf16Endianness::Be),
        Err(Utf16Error::UnpairedSurrogate { at: 4 })
    );
    // BE BOM + high 后跟非 low → 原始 2。
    assert_eq!(
        decode_utf16_bytes(&[0xFE, 0xFF, 0xD8, 0x00, 0x00, 0x61], Utf16Endianness::Be),
        Err(Utf16Error::UnpairedSurrogate { at: 2 })
    );
    // 无 BOM 对照：offset 不含 BOM 基数（inline ㉑ 同坐标）。
    assert_eq!(
        decode_utf16_bytes(&[0x00, 0xD8, 0x61, 0x00], Utf16Endianness::Le),
        Err(Utf16Error::UnpairedSurrogate { at: 0 })
    );
    assert_eq!(
        decode_utf16_bytes(&[0x61, 0x00, 0x00, 0xDC], Utf16Endianness::Le),
        Err(Utf16Error::UnpairedSurrogate { at: 2 })
    );
}

#[test]
fn odd_length_reports_original_input_length() {
    // BOM 匹配剥 2 字节后 body 奇数：len 报原始输入长度（含 BOM）。
    assert_eq!(
        decode_utf16_bytes(&[0xFF, 0xFE, 0x61], Utf16Endianness::Le),
        Err(Utf16Error::OddLength { len: 3 })
    );
    assert_eq!(
        decode_utf16_bytes(&[0xFE, 0xFF, 0x61, 0x00, 0x61], Utf16Endianness::Be),
        Err(Utf16Error::OddLength { len: 5 })
    );
    assert_eq!(
        decode_utf16_bytes(&[0x61], Utf16Endianness::Le),
        Err(Utf16Error::OddLength { len: 1 })
    );
}

/// decoder 错误优先序（G20-D5 钉序）：BOM 矛盾先于奇数长度（奇数长度又先于
/// surrogate 扫描——inline ㉑/㉚ 已钉后者两级的相对位置）。
#[test]
fn utf16_error_priority_bom_mismatch_before_odd_length() {
    // BOM 矛盾 × 奇数长度并存：BomMismatch 赢。
    assert_eq!(
        decode_utf16_bytes(&[0xFF, 0xFE, 0x61], Utf16Endianness::Be),
        Err(Utf16Error::BomMismatch {
            found: Utf16Endianness::Le
        })
    );
    assert_eq!(
        decode_utf16_bytes(&[0xFE, 0xFF, 0x61], Utf16Endianness::Le),
        Err(Utf16Error::BomMismatch {
            found: Utf16Endianness::Be
        })
    );
}

// —— G20-D5：BOM×endian×double-BOM×UTF-32 前缀矩阵 ——

#[test]
fn double_bom_and_bom_only_matrix() {
    // 双 BOM 只剥首层，第二层是正文 U+FEFF（禁循环剥）。
    assert_eq!(
        decode_utf16_bytes(&[0xFF, 0xFE, 0xFF, 0xFE, 0x61, 0x00], Utf16Endianness::Le).unwrap(),
        "\u{FEFF}a"
    );
    assert_eq!(
        decode_utf16_bytes(&[0xFE, 0xFF, 0xFE, 0xFF, 0x00, 0x61], Utf16Endianness::Be).unwrap(),
        "\u{FEFF}a"
    );
    // 仅 BOM 无正文：合法空串。
    assert_eq!(
        decode_utf16_bytes(&[0xFF, 0xFE], Utf16Endianness::Le).unwrap(),
        ""
    );
    assert_eq!(
        decode_utf16_bytes(&[0xFE, 0xFF], Utf16Endianness::Be).unwrap(),
        ""
    );
    // UTF-8 BOM 前缀对 UTF-16 decoder 无端序声明语义：3 字节 → 奇数长度
    // （len = 原始输入）。
    assert_eq!(
        decode_utf16_bytes(&[0xEF, 0xBB, 0xBF], Utf16Endianness::Le),
        Err(Utf16Error::OddLength { len: 3 })
    );
}

#[test]
fn utf32_bom_bytes_through_utf16_decoder_are_content() {
    // UTF-32 的拒绝面是 detector（checked API）；decoder 契约是纯 UTF-16，
    // 对这些字节按内容解码不猜测（文档化行为，非 bug）。
    // LE：FF FE 剥为 BOM 后 00 00 → NUL、41 00 → 'A'。
    assert_eq!(
        decode_utf16_bytes(&[0xFF, 0xFE, 0x00, 0x00, 0x41, 0x00], Utf16Endianness::Le).unwrap(),
        "\u{0}A"
    );
    // BE：FE FF 剥为 BOM 后 00 00 41 00 → NUL、U+4100（'䄀'）。
    assert_eq!(
        decode_utf16_bytes(&[0xFE, 0xFF, 0x00, 0x00, 0x41, 0x00], Utf16Endianness::Be).unwrap(),
        "\u{0}\u{4100}"
    );
}

// —— G20-D4：encode 不吞正文 U+FEFF + 标量边界 + 随机 property ——

#[test]
fn encode_writes_leading_feff_as_content_not_bom() {
    // 编码器恒输出正文 U+FEFF（是否前置 BOM 是调用方协议决策，不代劳）。
    assert_eq!(
        encode_utf16_bytes("\u{FEFF}a", Utf16Endianness::Le),
        vec![0xFF, 0xFE, 0x61, 0x00]
    );
    assert_eq!(
        encode_utf16_bytes("\u{FEFF}a", Utf16Endianness::Be),
        vec![0xFE, 0xFF, 0x00, 0x61]
    );
    // 文档化不对称：BOM 语义归 decoder，正文开头 U+FEFF 的输出被当 BOM 剥除
    // （roundtrip ≠ 恒等，random property 据此排除该开头）。
    assert_eq!(
        decode_utf16_bytes(
            &encode_utf16_bytes("\u{FEFF}a", Utf16Endianness::Le),
            Utf16Endianness::Le
        )
        .unwrap(),
        "a"
    );
}

#[test]
fn boundary_scalars_roundtrip_both_endians() {
    // 代理区间两侧 / BMP 末 / 补充平面两端 / 组合字符。（单 U+FEFF 开头被
    // decoder 剥除，归 asymmetry 专测。）
    for s in [
        "\u{D7FF}",
        "\u{E000}",
        "\u{FFFF}",
        "\u{10000}",
        "\u{10FFFF}",
        "a\u{0301}",
        "\u{10FFFF}\u{D7FF}\u{E000}",
    ] {
        for e in [Utf16Endianness::Le, Utf16Endianness::Be] {
            assert_eq!(
                decode_utf16_bytes(&encode_utf16_bytes(s, e), e).unwrap(),
                s,
                "scalar roundtrip failed: {s:?} endianness={e:?}"
            );
        }
    }
}

/// 固定 seed Unicode scalar 随机串 LE/BE 双向往返（G20-D4 property 矩阵）。
/// 生成器天然排除 Rust char 非法的代理区；开头 U+FEFF 串被排除（decoder
/// BOM 剥除的文档化不对称，见 `encode_writes_leading_feff_as_content_not_bom`）。
#[test]
fn random_scalar_strings_roundtrip_both_endians() {
    let mut rng = Lcg(0x2026_1217_2960_0001);
    for case in 0..512u32 {
        let mut s = String::new();
        while s.chars().count() < 1 + (rng.next() % 8) as usize {
            let v = (rng.next() % 0x11_0000) as u32;
            if (0xD800..=0xDFFF).contains(&v) {
                continue;
            }
            s.push(char::from_u32(v).unwrap());
        }
        if s.starts_with('\u{FEFF}') {
            continue;
        }
        for e in [Utf16Endianness::Le, Utf16Endianness::Be] {
            assert_eq!(
                decode_utf16_bytes(&encode_utf16_bytes(&s, e), e).unwrap(),
                s,
                "case {case} len {} endianness={e:?}",
                s.len()
            );
        }
    }
}

// —— G20-D6：hex/base64 病态输入矩阵（错误位置/优先序/canonical 尾位/规模）——

#[test]
fn hex_error_positions_first_middle_last_and_odd_priority() {
    // 非法 nibble：首/中/末精确 offset（大小写不敏感解码面上同样按字节报）。
    assert_eq!(hex_decode("g6"), Err(HexError::InvalidDigit { at: 0 }));
    assert_eq!(hex_decode("6g6F"), Err(HexError::InvalidDigit { at: 1 }));
    assert_eq!(hex_decode("abcx"), Err(HexError::InvalidDigit { at: 3 }));
    assert_eq!(
        hex_decode("abcdef01x2"),
        Err(HexError::InvalidDigit { at: 8 })
    );
    // 优先序：奇数长度先于扫描（含非法字符的奇长输入报 OddLength）。
    assert_eq!(hex_decode("g"), Err(HexError::OddLength { len: 1 }));
    assert_eq!(hex_decode("ggg"), Err(HexError::OddLength { len: 3 }));
}

#[test]
fn base64_error_positions_and_error_priority() {
    // InvalidByte 首/中/末（Std）。
    assert_eq!(
        base64_decode("!!!!", Base64Alphabet::Std),
        Err(Base64Error::InvalidByte { at: 0, byte: b'!' })
    );
    assert_eq!(
        base64_decode("Zm!v", Base64Alphabet::Std),
        Err(Base64Error::InvalidByte { at: 2, byte: b'!' })
    );
    assert_eq!(
        base64_decode("Zm9!", Base64Alphabet::Std),
        Err(Base64Error::InvalidByte { at: 3, byte: b'!' })
    );
    // URL-safe 同构（中段非法）。
    assert_eq!(
        base64_decode("Zm!v", Base64Alphabet::UrlSafe),
        Err(Base64Error::InvalidByte { at: 2, byte: b'!' })
    );
    // 优先序①：len%4==1 先于非法字符（InvalidLength > InvalidByte）。
    assert_eq!(
        base64_decode("!!!!!", Base64Alphabet::Std),
        Err(Base64Error::InvalidLength { len: 5 })
    );
    // 优先序②：pad 形态错先于非法字符（InvalidPadding > InvalidByte）。
    assert_eq!(
        base64_decode("!!!!==", Base64Alphabet::Std),
        Err(Base64Error::InvalidPadding { at: 4 })
    );
}

#[test]
fn base64_url_safe_canonical_tail_bits() {
    // URL-safe 2 字符尾组：低 4 位零合法（"_"=63、"A"=0 → 0xFC）。
    assert_eq!(
        base64_decode("_A", Base64Alphabet::UrlSafe).unwrap(),
        vec![0xFCu8]
    );
    // 低 4 位非零 → NonCanonicalTail。
    assert_eq!(
        base64_decode("_B", Base64Alphabet::UrlSafe),
        Err(Base64Error::NonCanonicalTail)
    );
    // 3 字符尾组：低 2 位非零 → NonCanonicalTail。
    assert_eq!(
        base64_decode("__C", Base64Alphabet::UrlSafe),
        Err(Base64Error::NonCanonicalTail)
    );
}

/// 确定性长度扫掠往返（G20-D6 规模矩阵：0/1/2/3/4/16/1KiB/64KiB/1MiB）。
/// hex 双大小写；base64 双字母表 × pad/no-pad。判据=往返恒等（大向量用布尔
/// 比较，避免断言失败时整 MiB 转储）。
#[test]
fn hex_base64_length_sweep_roundtrip() {
    for &n in &[0usize, 1, 2, 3, 4, 16, 1024, 65536, 1_048_576] {
        let bytes: Vec<u8> = (0..n).map(|i| ((i * 31 + 7) % 251) as u8).collect();
        for case in [HexCase::Lower, HexCase::Upper] {
            let enc = hex_encode(&bytes, case);
            assert_eq!(enc.len(), n * 2, "hex n={n}");
            assert!(hex_decode(&enc).unwrap() == bytes, "hex roundtrip n={n}");
        }
        for alphabet in [Base64Alphabet::Std, Base64Alphabet::UrlSafe] {
            for padding in [true, false] {
                let enc = base64_encode(&bytes, alphabet, padding);
                assert!(
                    base64_decode(&enc, alphabet).unwrap() == bytes,
                    "base64 n={n} alphabet={alphabet:?} padding={padding}"
                );
            }
        }
    }
}

// —— G20-D3：UTF-16 分配锚（与 decode rustdoc「分配面」共同钉死）——

/// decode 分配实测：容量按 code-unit 数（body/2）预留——ASCII 恰 1；含
/// ≥2 字节 UTF-8 标量即超预留增长（次数随 std 2× 增长策略钉值；容量公式或
/// 增长策略变更时须与 rustdoc 分配面段一起复核）。空输出零分配。
#[test]
fn utf16_decode_alloc_anchors() {
    let _serial = serial();
    let ascii = utf16_bytes("abcdefgh", Utf16Endianness::Le);
    let two_byte = utf16_bytes("éééé", Utf16Endianness::Le);
    let three_byte = utf16_bytes("中中中中", Utf16Endianness::Le);
    let astral = utf16_bytes("\u{1F600}", Utf16Endianness::Le);
    let mixed = utf16_bytes("a中\u{1F600}é", Utf16Endianness::Le);
    let many_cjk = utf16_bytes(&"中".repeat(16), Utf16Endianness::Le);
    let three_byte_be = utf16_bytes("中中中中", Utf16Endianness::Be);
    let bommed = [0xFFu8, 0xFE, 0x61, 0x00, 0x2D, 0x4E];

    // 空 body（空输入/仅 BOM）：with_capacity(0) 不分配。
    assert_eq!(
        allocs(|| decode_utf16_bytes(b"", Utf16Endianness::Le).unwrap()),
        0
    );
    assert_eq!(
        allocs(|| decode_utf16_bytes(&[0xFF, 0xFE], Utf16Endianness::Le).unwrap()),
        0
    );
    // ASCII（16B → 8 码元，预留 8 ≥ 输出 8）→ 恰 1 次（含初始分配，无增长）。
    assert_eq!(
        allocs(|| decode_utf16_bytes(&ascii, Utf16Endianness::Le).unwrap()),
        1
    );
    // 2 字节标量 ×4（8B → 4 码元，预留 4 < 输出 8）→ 1 次增长 = 2。
    assert_eq!(
        allocs(|| decode_utf16_bytes(&two_byte, Utf16Endianness::Le).unwrap()),
        2
    );
    // 3 字节 BMP ×4（8B → 4 码元，预留 4 < 输出 12）→ 2 次增长 = 3。
    assert_eq!(
        allocs(|| decode_utf16_bytes(&three_byte, Utf16Endianness::Le).unwrap()),
        3
    );
    // 代理项对（4B → 2 码元，预留 2 < 输出 4）→ 1 次增长 = 2。
    assert_eq!(
        allocs(|| decode_utf16_bytes(&astral, Utf16Endianness::Le).unwrap()),
        2
    );
    // 混合（10B → 5 码元，预留 5 < 输出 10）→ 1 次增长 = 2。
    assert_eq!(
        allocs(|| decode_utf16_bytes(&mixed, Utf16Endianness::Le).unwrap()),
        2
    );
    // BOM 剥除零额外分配（body 与无 BOM 同形 → 同次数）。
    assert_eq!(
        allocs(|| decode_utf16_bytes(&bommed, Utf16Endianness::Le).unwrap()),
        2
    );
    // BE 端序同预算（端序不影响分配面）。
    assert_eq!(
        allocs(|| decode_utf16_bytes(&three_byte_be, Utf16Endianness::Be).unwrap()),
        3
    );
    // 大批次 3 字节（32B → 16 码元，预留 16 < 输出 48）→ 2 次增长 = 3（结构
    // 闸：病态 +1 增长策略会在此现形）。
    assert_eq!(
        allocs(|| decode_utf16_bytes(&many_cjk, Utf16Endianness::Le).unwrap()),
        3
    );
}

/// encode 恒定容（s.len()*2 ≥ 输出）：非空恰 1 次、空 0 次；双端序一致。
#[test]
fn utf16_encode_alloc_exact() {
    let _serial = serial();
    let empty = String::new();
    let shapes = [
        "abcdefgh".to_string(),
        "éééé".to_string(),
        "中中中中".to_string(),
        "\u{1F600}".to_string(),
        "a中\u{1F600}é".to_string(),
    ];
    assert_eq!(
        allocs(|| encode_utf16_bytes(&empty, Utf16Endianness::Le)),
        0
    );
    for s in &shapes {
        assert_eq!(
            allocs(|| encode_utf16_bytes(s, Utf16Endianness::Le)),
            1,
            "s={s:?}"
        );
        assert_eq!(
            allocs(|| encode_utf16_bytes(s, Utf16Endianness::Be)),
            1,
            "s={s:?}"
        );
    }
}

/// 前缀嗅探/strip 面零分配（checked 与 legacy detector 同）。
#[test]
fn bom_sniffing_is_zero_alloc() {
    let _serial = serial();
    let utf32 = [0xFFu8, 0xFE, 0x00, 0x00];
    assert_eq!(allocs(|| detect_unicode_scheme_checked(&utf32)), 0);
    assert_eq!(allocs(|| detect_unicode_scheme(&utf32)), 0);
}
