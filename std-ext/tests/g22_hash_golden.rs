//! G22 #298 整改增量契约测试：HASH_VERSION=1 独立跨 release golden fixture。
//!
//! 缺口（G22-D2）：官方向量此前内联在实现同文件/同提交，实现与预期可被同
//! 一笔改动一起改掉。本测试消费独立 fixture
//! （`tests/fixtures/hash-v1-golden.tsv`，由独立第二实现按 RFC 9923 / XXH64
//! spec 重写生成，产出前先锚定双方官方发布值），
//! 覆盖 stable64/xxh64 的 空/短/二进制/含 00/ff/32 字节边界/stripe/tail。
//!
//! 每行 schema：`algorithm \t version \t input_hex \t digest_hex`（algorithm
//! ∈ {stable64, xxh64}）——算法身份与版本分列，正是模块 doc「版本与算法身
//! 份」契约的机器可读形态。fixture 只随显式新版本增补，不与实现同改预期：
//! 版本漂移（HASH_VERSION 递增而 fixture 未增补）在本文件红。
//!
//! fixture 行解析自带独立 hex 解码（不复用 `encode::hex_decode`——golden 面
//! 与被测实现零耦合）。
//!
//! BE 执行门（G22-D3，s390x + qemu 实际运行本测试）归 CI 域，见回执。

use std::fs;
use std::io::Cursor;
use std::path::PathBuf;

use std_ext::hash::{HASH_VERSION, stable64, stable64_io, xxh64};

const FIXTURE_HEADER: &str = "algorithm\tversion\tinput_hex\tdigest_hex";

struct Row {
    algorithm: Algorithm,
    input: Vec<u8>,
    digest: u64,
}

#[derive(Debug, PartialEq, Eq)]
enum Algorithm {
    Stable64,
    Xxh64,
}

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hash-v1-golden.tsv")
}

/// 独立 fixture hex 解码（与被测实现零耦合；失败即 panic 带行号）。
fn decode_fixture_hex(s: &str, line_no: usize) -> Vec<u8> {
    assert!(
        s.len().is_multiple_of(2),
        "第 {line_no} 行 input_hex 长度为奇数"
    );
    (0..s.len())
        .step_by(2)
        .map(|i| {
            u8::from_str_radix(&s[i..i + 2], 16)
                .unwrap_or_else(|e| panic!("第 {line_no} 行 input_hex 非法：{e}"))
        })
        .collect()
}

fn load_rows() -> Vec<Row> {
    let raw = fs::read_to_string(fixture_path()).expect("golden fixture 可读");
    let mut lines = raw.lines();
    assert_eq!(
        lines.next(),
        Some(FIXTURE_HEADER),
        "fixture 表头 schema 钉死（4 列 TSV）"
    );
    let mut rows = Vec::new();
    for (idx, line) in lines.enumerate() {
        let line_no = idx + 2;
        assert!(!line.is_empty(), "第 {line_no} 行为空（fixture 禁空行）");
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols.len(), 4, "第 {line_no} 行须为 4 列：{line:?}");
        let algorithm = match cols[0] {
            "stable64" => Algorithm::Stable64,
            "xxh64" => Algorithm::Xxh64,
            other => panic!("第 {line_no} 行算法 ID 只许 stable64/xxh64：{other}"),
        };
        // 版本漂移哨兵：HASH_VERSION 递增而 fixture 未随新版本增补 → 此处红。
        let version: u32 = cols[1]
            .parse()
            .unwrap_or_else(|e| panic!("第 {line_no} 行 version 非法：{e}"));
        assert_eq!(
            version, HASH_VERSION,
            "第 {line_no} 行 version 与 HASH_VERSION 漂移（fixture 只随显式新版本增补）"
        );
        let input = decode_fixture_hex(cols[2], line_no);
        let digest = u64::from_str_radix(cols[3], 16)
            .unwrap_or_else(|e| panic!("第 {line_no} 行 digest_hex 非法：{e}"));
        rows.push(Row {
            algorithm,
            input,
            digest,
        });
    }
    rows
}

/// 全表逐行钉死 v1 输出：算法身份由行 ID 显式区分（裸 u64 digest 不可互换）。
#[test]
fn golden_fixture_pins_hash_v1_outputs() {
    let rows = load_rows();
    assert!(
        rows.len() >= 24,
        "fixture 行数下限（两算法各 ≥12 覆盖边界/尾路径），实得 {}",
        rows.len()
    );
    for (idx, row) in rows.iter().enumerate() {
        let line_no = idx + 2;
        match row.algorithm {
            Algorithm::Stable64 => {
                assert_eq!(stable64(&row.input), row.digest, "stable64 第 {line_no} 行")
            }
            Algorithm::Xxh64 => assert_eq!(xxh64(&row.input), row.digest, "xxh64 第 {line_no} 行"),
        }
    }
}

/// 流式面与 golden 同锚：stable64_io 任意分块结果与行内 digest/字节数一致
///（fixture 是流式等价的又一独立证据源）。
#[test]
fn golden_fixture_streaming_equivalence() {
    for (idx, row) in load_rows().iter().enumerate() {
        if row.algorithm == Algorithm::Stable64 {
            let (hash, len) = stable64_io(Cursor::new(&row.input))
                .unwrap_or_else(|e| panic!("第 {} 行 stable64_io：{e}", idx + 2));
            assert_eq!(hash, row.digest, "stable64_io 第 {} 行", idx + 2);
            assert_eq!(
                len,
                row.input.len() as u64,
                "stable64_io 字节数 第 {} 行",
                idx + 2
            );
        }
    }
}

/// 两算法同一输入的 digest 恒异（fixture 行成对存在时的算法身份区分性副证；
/// 单靠 {version, digest} 无法区分算法的契约由本断言提示差异面）。
#[test]
fn algorithms_agree_on_inputs_but_differ_on_digests() {
    let rows = load_rows();
    let stable: Vec<&Row> = rows
        .iter()
        .filter(|r| r.algorithm == Algorithm::Stable64)
        .collect();
    let xxh: Vec<&Row> = rows
        .iter()
        .filter(|r| r.algorithm == Algorithm::Xxh64)
        .collect();
    assert_eq!(stable.len(), xxh.len(), "两算法行数对称");
    for (s, x) in stable.iter().zip(xxh.iter()) {
        assert_eq!(s.input, x.input, "行序错位：stable64/xxh64 输入应成对");
        assert_ne!(s.digest, x.digest, "两算法对同输入摘要不应相同");
    }
}
