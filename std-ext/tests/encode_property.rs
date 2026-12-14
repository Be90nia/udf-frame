//! G20 编码 Corr⑥ 随机往返 property（GH #267 批次 G）。
//!
//! 缺口（seven-dim-gap-index G20 Corr ⑧→⑥）：官方向量+病态输入已有定向
//! 单测，缺「随机输入往返 property」常驻化。本文件用**确定性伪随机**（固定
//! seed LCG，零三方依赖）把三条性质钉进测试面：
//!
//! 1. **往返恒等**：`decode(encode(x)) == x` 对 hex（双大小写）与 base64
//!    （双字母表 × pad/no-pad 四组合）在全字节域、全长度余数（len % 3/1 尾组
//!    形态）上成立；
//! 2. **no-pad 兼容往返**：no-pad 编码也能被 decode 收下（RFC §4 双形态）；
//! 3. **hex 大小写不敏感解码**：Lower 编码 Upper 解码（及反向）恒等。
//!
//! 判别力：任何编码表换位/位错位/尾组零填充丢失都会让某个随机向量红；
//! 固定 seed 保证失败可复现（红时打印首红向量的 len 与前 16 字节）。

use std_ext::encode::{
    Base64Alphabet, HexCase, base64_decode, base64_encode, hex_decode, hex_encode,
};

/// 确定性 LCG（Numerical Recipes 常数；u64 溢出回绕即周期 2^64 全域）。
struct Lcg(u64);

impl Lcg {
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }

    /// 全字节域随机向量（长度均匀 0..=max_len）。
    fn bytes(&mut self, max_len: usize) -> Vec<u8> {
        let len = (self.next_u64() as usize) % (max_len + 1);
        (0..len).map(|_| (self.next_u64() >> 32) as u8).collect()
    }
}

/// hex 往返恒等 × 双大小写 × 512 个随机向量（覆盖奇偶长度、全字节域）。
#[test]
fn hex_roundtrip_identity_on_random_inputs() {
    let mut rng = Lcg(0x2026_1214_00A1_1CE0);
    for case in [HexCase::Lower, HexCase::Upper] {
        for i in 0..512 {
            let bytes = rng.bytes(96);
            let text = hex_encode(&bytes, case);
            assert_eq!(text.len(), bytes.len() * 2, "iter {i}: 定长承诺");
            match hex_decode(&text) {
                Ok(back) => assert_eq!(back, bytes, "iter {i}: hex 往返必须恒等"),
                Err(err) => panic!("iter {i}: decode(encode(x)) 必须成功: {err:?}"),
            }
        }
    }
}

/// hex 大小写不敏感交叉解码：Lower↔Upper 编码互相可解（RFC §8）。
#[test]
fn hex_decode_is_case_insensitive_cross_case() {
    let mut rng = Lcg(0xBEEF_CAFE_1234);
    for _ in 0..128 {
        // 长度 1..=64（非空——空向量两表同为 "" 无差异可言）。
        let bytes = rng.bytes(64);
        let bytes = if bytes.is_empty() {
            vec![0x9Au8]
        } else {
            bytes
        };
        let lower = hex_encode(&bytes, HexCase::Lower);
        let upper = hex_encode(&bytes, HexCase::Upper);
        // 注：全数字 nibble 向量两表编码文本相同（无字母位），非不变量。
        assert_eq!(hex_decode(&upper).unwrap(), bytes);
        assert_eq!(hex_decode(&lower).unwrap(), bytes);
    }
}

/// base64 往返恒等 × 双字母表 × pad/no-pad × 512 个随机向量
/// （长度 0..=97 覆盖尾组形态 len%3 ∈ {0,1,2} 与 pad 形态全集）。
#[test]
fn base64_roundtrip_identity_on_random_inputs() {
    let mut rng = Lcg(0x5017_5EED_2026_1214);
    for alphabet in [Base64Alphabet::Std, Base64Alphabet::UrlSafe] {
        for padding in [true, false] {
            for i in 0..512 {
                let bytes = rng.bytes(97);
                let text = base64_encode(&bytes, alphabet, padding);
                // 定长承诺：⌈len/3⌉×4，no-pad 按 (len+2)/3×4 - pad 补偿。
                let expected = if padding {
                    bytes.len().div_ceil(3) * 4
                } else {
                    bytes.len().div_ceil(3) * 4
                        - match bytes.len() % 3 {
                            0 => 0,
                            1 => 2,
                            _ => 1,
                        }
                };
                assert_eq!(text.len(), expected, "iter {i}: 输出定长承诺");
                match base64_decode(&text, alphabet) {
                    Ok(back) => assert_eq!(back, bytes, "iter {i}: base64 往返必须恒等"),
                    Err(err) => panic!("iter {i}: decode(encode(x)) 必须成功: {err:?}"),
                }
            }
        }
    }
}

/// no-pad 编码双形态兼容：pad 编码与 no-pad 编码解码结果恒等（RFC §4 双形态）。
#[test]
fn base64_padded_and_unpadded_decode_identically() {
    let mut rng = Lcg(0xFACE_B00C_2026);
    for alphabet in [Base64Alphabet::Std, Base64Alphabet::UrlSafe] {
        for _ in 0..256 {
            let bytes = rng.bytes(64);
            let padded = base64_encode(&bytes, alphabet, true);
            let unpadded = base64_encode(&bytes, alphabet, false);
            assert_eq!(
                base64_decode(&padded, alphabet).unwrap(),
                base64_decode(&unpadded, alphabet).unwrap(),
                "pad/no-pad 双形态必须解码到同一字节面"
            );
        }
    }
}

/// 全字节域覆盖副证：单字节 0..=256 全域各自往返（穷举面，锁死表反查无洞）。
#[test]
fn single_byte_exhaustive_roundtrip() {
    for b in 0u8..=255 {
        let bytes = [b];
        for alphabet in [Base64Alphabet::Std, Base64Alphabet::UrlSafe] {
            let text = base64_encode(&bytes, alphabet, true);
            assert_eq!(base64_decode(&text, alphabet).unwrap(), bytes);
        }
        let text = hex_encode(&bytes, HexCase::Lower);
        assert_eq!(hex_decode(&text).unwrap(), bytes);
    }
}
