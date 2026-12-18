//! G30 整改（GH #306）：UTF-8 错误区间全矩阵 property（G30-D5）。
//! 固定 seed 生成四档编码长度的合法 scalar，在每个字节 offset 注入非法引导
//! 字节 / 裸 continuation / 截断尾部；断言 Strict 与 `std::str::from_utf8`
//! 错误偏移逐字段一致、Lossy 与 `String::from_utf8_lossy` 字节输出一致，
//! 以及 `bad_start`/`bad_end`/`error_len` 半开区间关系。

use std_ext::text::{DecodeStrategy, decode_bytes};

// ── 固定 seed 随机源（零依赖 property harness）──

struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next_u64() % n }
    }
}

/// 随机合法 scalar：1/2/3/4 字节编码均匀采样（3 字节跳过代理区）。
fn rand_char(rng: &mut Lcg) -> char {
    loop {
        let cp = match rng.below(4) {
            0 => 0x20 + rng.below(0x5F),
            1 => 0x80 + rng.below(0x800 - 0x80),
            2 => {
                let c = 0x800 + rng.below(0x10000 - 0x800);
                if (0xD800..0xE000).contains(&c) {
                    continue;
                }
                c
            }
            _ => 0x10000 + rng.below(0x110000 - 0x10000),
        };
        if let Some(c) = char::from_u32(cp as u32) {
            return c;
        }
    }
}

/// 与 std 逐字段对照：错误/成功判定、valid_up_to、bad_end 半开关系、Lossy。
fn check_against_std(bytes: &[u8], kind: &str, at: usize) {
    let std_err = std::str::from_utf8(bytes).err();
    let ours = decode_bytes(bytes, DecodeStrategy::Strict);
    match (&std_err, &ours) {
        (None, Ok(_)) => {}
        (Some(e), Ok(_)) => panic!("{kind}@{at}: std 报错 {e:?} 而本件 Ok"),
        (None, Err(e)) => panic!("{kind}@{at}: std Ok 而本件报错 {e:?}"),
        (Some(e), Err(got)) => {
            assert_eq!(
                got.bad_start,
                e.valid_up_to(),
                "{kind}@{at} valid_up_to 不一致"
            );
            let expect_end = match e.error_len() {
                Some(n) => {
                    assert!(n > 0, "{kind}@{at} error_len 必须为正");
                    e.valid_up_to() + n
                }
                None => bytes.len(),
            };
            assert_eq!(got.bad_end, expect_end, "{kind}@{at} bad_end 不一致");
            assert!(got.bad_start <= bytes.len());
            assert!(got.bad_end <= bytes.len());
            assert!(got.bad_start < got.bad_end, "{kind}@{at} 半开区间非空");
            assert_eq!(got.strategy, DecodeStrategy::Strict);
        }
    }
    let std_lossy = String::from_utf8_lossy(bytes);
    assert_eq!(
        decode_bytes(bytes, DecodeStrategy::Lossy),
        Ok(std_lossy.into_owned()),
        "{kind}@{at} lossy 与标准库不一致"
    );
}

#[test]
fn utf8_error_offsets_match_std_across_injections() {
    let mut rng = Lcg::new(0x5EED_1234);
    let mut seen_enc_lens = [false; 5];
    for _ in 0..96 {
        let n = 1 + rng.below(10) as usize;
        let s: String = (0..n).map(|_| rand_char(&mut rng)).collect();
        for c in s.chars() {
            seen_enc_lens[c.len_utf8()] = true;
        }
        let bytes = s.as_bytes().to_vec();

        // 合法基线：Strict 恒等 + Lossy 恒等（std 同判）
        assert_eq!(std::str::from_utf8(&bytes), Ok(s.as_str()));
        assert_eq!(decode_bytes(&bytes, DecodeStrategy::Strict), Ok(s.clone()));
        assert_eq!(decode_bytes(&bytes, DecodeStrategy::Lossy), Ok(s.clone()));

        let len = bytes.len();
        for i in 0..len {
            // 注入 A：非法引导字节 0xFF
            let mut m = bytes.clone();
            m[i] = 0xFF;
            check_against_std(&m, "invalid-leading", i);
            // 注入 B：裸 continuation 0x80（可能仍合法——等价性判 std）
            let mut m = bytes.clone();
            m[i] = 0x80;
            check_against_std(&m, "bare-continuation", i);
        }
        // 注入 C：截断尾部（每个切点 → error_len=None 路径）
        for cut in 1..len {
            check_against_std(&bytes[..cut], "truncated-tail", cut);
        }
    }
    assert!(
        seen_enc_lens[1] && seen_enc_lens[2] && seen_enc_lens[3] && seen_enc_lens[4],
        "四档 scalar 编码长度必须全部被 property 覆盖（实测 {seen_enc_lens:?}）"
    );
}
