//! G31（issue#307 裁决条款①）：event schema inventory 的**机器对账**。
//!
//! 基数口径（裁决条款①）：票面原文 49 → 审计方核对 **44**（fsx 5 / iter 1 /
//! scheduler 11 三个分组由审计方实测修正；`std-ext/src/lib.rs:34` 注释自身
//! 写错，其修正归审计方正文待同步清单）。
//!
//! **机器实测（HEAD 全量 grep，同口径排除注释/cfg(test) 段）**：
//! fsx 5 / iter 1 / scheduler 11 / ratelimit 4 / **retry 14** / cache 11 =
//! **46**。retry 与审计方沿用的旧注释值 12 差 2：Wave1 收口提交 `701ae30`
//! （gh-304 Retry 醒后 deadline gate）在 retry 域新增 2 个调用点，晚于审计方
//! 核对时点 ⇒ 裁决的 44 是**旧树事实**；本 inventory 以机器实测为准、断言
//! 分组加总一致（防漏防增），44/46 的统一归「审计方正文待同步清单」申报复核。
//! infra 侧 shutdown 6 + fx 1 = 7。
//!
//! 同时充当 **D9/D1 动态字段 guard** 的测试形态：`embed_event!` 调用参数出现
//! `= %` / `= ?`（Display/Debug 动态值）即违规。当前违规为**冻结基线**
//! （fsx 2 个调用点 3 处字段 + infra shutdown 的 `%name`/`%reason`）——基线
//! 只许收敛不许增长；fsx 整改落地后应把基线改成空集（清零）。
//!
//! 计数口径（同 crate 注释约定）：`embed_event!` 宏调用点，排除宏定义/文档
//! 注释/`#[cfg(test)]` 之后内容。

use std::fs;
use std::path::Path;

fn read_ws(rel: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(rel);
    fs::read_to_string(&p).unwrap_or_else(|e| panic!("读取 {} 失败：{e}", p.display()))
}

/// 生产段：切到「`#[cfg(test)]` + 紧随 `mod tests`」组合（本仓白盒单测区的
/// 固定尾部形态）——inline `#[cfg(test)]` 属性（函数内停靠点等）不切；
/// 找不到组合 = 全文皆生产段。逐行去掉注释行。
fn production_lines(rel: &str) -> Vec<String> {
    let text = read_ws(rel);
    let mut prod_end = text.len();
    let needle = "#[cfg(test)]";
    let mut from = 0;
    while let Some(idx) = text[from..].find(needle) {
        let abs = from + idx;
        let after = &text[abs + needle.len()..];
        let next_line = after.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
        if next_line.trim_start().starts_with("mod ") {
            prod_end = abs;
            break;
        }
        from = abs + needle.len();
    }
    text[..prod_end]
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .map(|l| l.to_string())
        .collect()
}

/// embed_event! 调用点数（行计数——调用头都在单行 `embed_event!(` 上）。
fn count_callsites(rel: &str) -> usize {
    production_lines(rel)
        .iter()
        .filter(|l| l.contains("embed_event!("))
        .count()
}

/// 展平一个调用（从 `embed_event!(` 起到括号配平）的参数文本（字符级计数）。
fn call_body(lines: &[String], start: usize) -> String {
    let mut depth = 0usize;
    let mut body = String::new();
    for line in &lines[start..] {
        for ch in line.chars() {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' {
                depth -= 1;
            }
        }
        body.push_str(line);
        body.push('\n');
        if depth == 0 {
            break;
        }
    }
    body
}

/// 动态字段（`= %` / `= ?`）违规调用点计数。
fn dynamic_field_callsites(rel: &str) -> Vec<String> {
    let lines = production_lines(rel);
    let mut flagged = Vec::new();
    for (idx, line) in lines.iter().enumerate() {
        if !line.contains("embed_event!(") {
            continue;
        }
        let body = call_body(&lines, idx);
        if body.contains("= %")
            || body.contains("= ?")
            || body.contains("=%")
            || body.contains("=?")
        {
            flagged.push(format!("{rel}:{}（{}）", idx + 1, line.trim()));
        }
    }
    flagged
}

#[test]
fn g31_std_ext_callsite_inventory_matches_head_facts_by_domain() {
    let fsx = count_callsites("../std-ext/src/fsx.rs");
    let iter = count_callsites("../std-ext/src/iter.rs");
    let scheduler = count_callsites("../std-ext/src/scheduler.rs");
    let ratelimit = count_callsites("../std-ext/src/ratelimit.rs");
    let retry = count_callsites("../std-ext/src/retry.rs");
    let cache = count_callsites("../std-ext/src/cache.rs");

    assert_eq!(fsx, 5, "fsx 域调用点（裁决分组，与审计方修正一致）");
    assert_eq!(iter, 1, "iter 域调用点（裁决分组，与审计方修正一致）");
    assert_eq!(
        scheduler, 11,
        "scheduler 域调用点（裁决分组，与审计方修正一致）"
    );
    assert_eq!(
        ratelimit, 4,
        "ratelimit 域调用点（裁决沿用旧注释值，实测一致）"
    );
    assert_eq!(
        retry, 14,
        "retry 域调用点：701ae30（gh-304）新增 2 点后的事实值；\
         审计方沿用旧注释 12，偏差归待同步清单复核"
    );
    assert_eq!(cache, 11, "cache 域调用点（裁决沿用旧注释值，实测一致）");

    // 总数断言（防漏防增；当前事实 46，裁决 44 的时点差见模块注释）。
    let total = fsx + iter + scheduler + ratelimit + retry + cache;
    assert_eq!(
        total, 46,
        "HEAD 机器实测总数（44/46 统一见模块注释与回执申报）"
    );
}

#[test]
fn g31_infra_callsite_inventory_equals_seven() {
    let shutdown = count_callsites("src/shutdown.rs");
    let fx = count_callsites("src/fx.rs");
    assert_eq!(shutdown, 6, "infra shutdown 域调用点");
    assert_eq!(fx, 1, "infra fx 域调用点");
    assert_eq!(shutdown + fx, 7, "infra 侧调用点基数（lib.rs:32 口径）");
}

#[test]
fn g31_dynamic_field_baseline_is_frozen_not_growing() {
    // std-ext 基线：fsx 2 个调用点（`sort = ?sort` 与 `path = %path.display(),
    // error = %err`）——G31-D1 点名的整改对象，落 std-ext 域；本基线只防增长。
    let std_ext_flagged: Vec<String> = ["fsx", "iter", "scheduler", "ratelimit", "retry", "cache"]
        .into_iter()
        .flat_map(|dom| dynamic_field_callsites(&format!("../std-ext/src/{dom}.rs")))
        .collect();
    assert_eq!(
        std_ext_flagged.len(),
        2,
        "std-ext 动态字段违规调用点必须冻结在 fsx 基线 2 处（G31-D1 整改后应清零），\
         实测：\n{std_ext_flagged:#?}"
    );
    assert!(
        std_ext_flagged.iter().all(|f| f.contains("fsx")),
        "动态字段违规只允许出现在 fsx 基线（其余域新增即红）：\n{std_ext_flagged:#?}"
    );

    // infra 基线：shutdown 的 %name/%reason 既有形态（组件名是宿主自供标识，
    // 整改归 telemetry 字段策略波次）；fx 的 `msg.as_str()` 直传形态不在
    // %/? 正则面内，回执另记。本基线只防增长。
    let infra_flagged: Vec<String> = ["src/shutdown.rs", "src/fx.rs"]
        .into_iter()
        .flat_map(dynamic_field_callsites)
        .collect();
    assert_eq!(
        infra_flagged.len(),
        5,
        "infra 动态字段违规调用点必须冻结在 shutdown 基线 5 处，实测：\n{infra_flagged:#?}"
    );
}
