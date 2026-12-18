//! G31-D4：`embed_event!` 宏镜像 parity guard（测试形态的 CI guard——CI 跑测
//! 即闸）。std-ext 与 skeleton-infra 各持一份 crate-local 宏（不导出、无共享
//! macro crate），文本副本逐字镜像（含两侧 cfg 臂）；本测试抽取两个
//! `lib.rs` 的 `macro_rules! embed_event` 块（feature-on 三臂 + feature-off
//! 空展开臂）逐字比较——任一侧漂移即红，逼同批镜像。
//!
//! 规范化点：两侧 helper 名当前同名（`emit_embedded_event`）、cfg 臂文本同构
//! ⇒ 直接逐字比较；若未来出现 crate 前缀差异，在此处做名称规范化后再比。

use std::fs;
use std::path::Path;

/// 抽取 `macro_rules! embed_event` 块（花括号配平）；每个块 = 行向量。
fn extract_macro(rel: &str) -> Vec<Vec<String>> {
    let text = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(rel))
        .unwrap_or_else(|e| panic!("读取 {rel} 失败：{e}"));
    let mut blocks = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut idx = 0;
    while idx < lines.len() {
        if lines[idx].contains("macro_rules! embed_event") {
            let mut depth = 0usize;
            let mut block = Vec::new();
            for line in &lines[idx..] {
                for ch in line.chars() {
                    if ch == '{' {
                        depth += 1;
                    } else if ch == '}' {
                        depth -= 1;
                    }
                }
                block.push(line.to_string());
                if depth == 0 {
                    break;
                }
            }
            assert!(depth == 0, "{rel} 的 embed_event 宏块括号不配平");
            blocks.push(block);
        }
        idx += 1;
    }
    assert_eq!(
        blocks.len(),
        2,
        "{rel} 应恰有两个 macro_rules! embed_event 块（feature-on 三臂 + feature-off 空展开），实测 {} 个",
        blocks.len()
    );
    blocks
}

#[test]
fn g31_embed_event_macro_bodies_mirror_across_crates() {
    let std_ext = extract_macro("../std-ext/src/lib.rs");
    let infra = extract_macro("src/lib.rs");

    for (i, (se, in_)) in std_ext.iter().zip(infra.iter()).enumerate() {
        let side = if i == 0 {
            "feature-on 臂"
        } else {
            "feature-off 臂"
        };
        assert_eq!(
            se,
            in_,
            "embed_event! {side} 在两 crate 间漂移（G31-D4：修改任一副本必须同批镜像另一份）\n\
             std-ext:\n{}\n---\ninfra:\n{}",
            se.join("\n"),
            in_.join("\n")
        );
    }
}
