#![cfg(feature = "runtime")]
//! G32 P0（issue#308 裁决条款②）：`DrainExclusive::with_mut` 生产调用点的
//! **机器可核对安全清单**。裁决口径：清单 = **6 个调用点**（不是 DAR 原文的
//! 4 点）——`runtime.rs` 的 reducer 段 / 转发环（`effect_buf`）、快照冷重建 /
//! 快照消费（`notify_cache`）、静止窗（`effect_buf`，`with_quiescent_effect_bufs`）
//! 五处 + `runtime/notify.rs` 的 `notify_async`（`notify_sink_buf`）一处。
//!
//! 每个调用点必须带逐点 SAFETY 注释（持排空权 / 静止窗 queue 锁复核）；
//! 类型级安全纪要必须维持 6 点口径。新增访问点必须同步扩纪要清单与本测试
//! （漏扩即红 = 出生即假覆盖的防线）。
//!
//! 扫描按内容不按行号（对行号漂移稳定）：切掉 `#[cfg(test)]` 之后段落、排除
//! 注释行 / `fn with_mut` 定义行 / `ExclusiveCell` 分发臂，只数**生产调用**。

use std::fs;
use std::path::Path;

const RUNTIME_RS: &str = "src/runtime.rs";
const NOTIFY_RS: &str = "src/runtime/notify.rs";

/// 生产段抽取：切到「`#[cfg(test)]` + 紧随 `mod tests`」组合（本 crate 白盒
/// 单测区的固定尾部形态）——inline `#[cfg(test)]` 属性（函数内停靠点等）
/// 不切；找不到组合时返回全文。
fn production_source(rel: &str) -> String {
    let manifest = env!("CARGO_MANIFEST_DIR");
    let text = fs::read_to_string(Path::new(manifest).join(rel))
        .unwrap_or_else(|e| panic!("读取 {rel} 失败：{e}"));
    let needle = "#[cfg(test)]";
    let mut from = 0;
    while let Some(idx) = text[from..].find(needle) {
        let abs = from + idx;
        let after = &text[abs + needle.len()..];
        let next_line = after.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        if next_line.trim_start().starts_with("mod ") {
            return text[..abs].to_string();
        }
        from = abs + needle.len();
    }
    text
}

/// 生产 `with_mut` 调用点：行含 `.with_mut(`，排除 doc/普通注释行、`fn with_mut`
/// 定义行（签名）与 `ExclusiveCell`/`DrainExclusive` 分发臂（`cell.with_mut(f)`）。
fn production_with_mut_callsites(rel: &str) -> Vec<(usize, String)> {
    let src = production_source(rel);
    src.lines()
        .enumerate()
        .filter(|(_, line)| {
            let t = line.trim_start();
            let is_comment = t.starts_with("//");
            let is_def = line.contains("fn with_mut");
            let is_dispatch = line.contains("cell.with_mut(f)");
            line.contains(".with_mut(") && !is_comment && !is_def && !is_dispatch
        })
        .map(|(idx, line)| (idx + 1, line.trim().to_string()))
        .collect()
}

/// 调用点上方窗口内必须出现逐点 SAFETY 注释（窗口覆盖 doc 注释形态的最长
/// 间距：`with_quiescent_effect_bufs` 的 SAFETY 在 fn doc 内，距调用行 13 行）。
const SAFETY_WINDOW_LINES: usize = 16;

fn assert_safety_annotation(rel: &str, callsites: &[(usize, String)]) {
    let src = production_source(rel);
    let lines: Vec<&str> = src.lines().collect();
    for (lineno, call) in callsites {
        let start = lineno.saturating_sub(SAFETY_WINDOW_LINES);
        let window = lines[start..lineno.saturating_sub(1)].join("\n");
        assert!(
            window.contains("SAFETY"),
            "{rel}:{lineno} 的 with_mut 调用点缺逐点 SAFETY 注释（窗口 {start}..{lineno}）：\n  {call}\n\
             G32 P0：每个生产调用点必须写明「持排空权（DrainGuard armed）」或\
             「静止窗：持 queue 锁且已复核无租约/活跃队列空」，&mut 不得逃逸同步区间。"
        );
    }
}

#[test]
fn g32_unsafe_callsite_inventory_is_exactly_six_with_safety_annotations() {
    let runtime_callsites = production_with_mut_callsites(RUNTIME_RS);
    let notify_callsites = production_with_mut_callsites(NOTIFY_RS);

    assert_eq!(
        runtime_callsites.len(),
        5,
        "runtime.rs 生产 with_mut 调用点应恰 5 处（reducer 段/转发环 effect_buf + \
         冷重建/快照消费 notify_cache + 静止窗 effect_buf），实测：\n{runtime_callsites:#?}"
    );
    assert_eq!(
        notify_callsites.len(),
        1,
        "notify.rs 生产 with_mut 调用点应恰 1 处（notify_async 的 notify_sink_buf），\
         实测：\n{notify_callsites:#?}"
    );

    // 类型级安全纪要必须维持 6 点口径（裁决条款②：不是 4 点）。
    let runtime_src = production_source(RUNTIME_RS);
    assert!(
        runtime_src.contains("共 **6 个 `with_mut` 调用点**")
            || runtime_src.contains("共 **6 处**"),
        "runtime.rs 的 DrainExclusive 安全纪要未声明 6 点清单口径（G32 裁决条款②）"
    );

    assert_safety_annotation(RUNTIME_RS, &runtime_callsites);
    assert_safety_annotation(NOTIFY_RS, &notify_callsites);
}
