//! G17 `backoff_delay` 最小可复现基准（gh-293 P2 / DAR G17-D5）。
//!
//! 承载面说明：票面 canonical 载体是新 `[[bench]]` target，但 Cargo.toml 归
//! 波次外禁改文件——本组以 **example 面**承载（autoexamples 自动发现，零
//! manifest 改动）；`std_ext` bench 注册进 manifest 或声明非对账面，待 PM
//! 拍板（票面两选一的后项，声明随 gh-293 reference-section 落账）。
//!
//! 运行（release 必须，debug 计时无意义）：
//!
//! ```text
//! cargo +1.96.0 run -p udf-std-ext --release --example backoff_bench -- [filter]
//! ```
//!
//! 矩阵 = attempt 1/2/4/16/u32::MAX × base 小(1µs)/大(100ms) × cap
//! 未截平/恰好命中/Duration::MAX（票面三分；`hit` 臂 = max=base×attempt，
//! attempt=1 时即 max=base 的恰好档）。输入输出双 black_box 防常量折叠；
//! 吞吐 = Elements(1)/op。
//!
//! alloc/op=0：纯算术按值计算（Duration 全按值，零堆路径），由代码形状与
//! `tests/alloc_anchors.rs` 同族零分配证据钉死（issue#202 纯度门）——本
//! example 不引第二套计数分配器机制。

use criterion::{Criterion, Throughput, black_box, criterion_group, criterion_main};
use std::time::Duration;
use std_ext::backoff::backoff_delay;

const ATTEMPTS: [(&str, u32); 5] = [
    ("1", 1),
    ("2", 2),
    ("4", 4),
    ("16", 16),
    ("u32max", u32::MAX),
];
const BASES: [(&str, Duration); 2] = [
    ("1us", Duration::from_micros(1)),
    ("100ms", Duration::from_millis(100)),
];
const CAPS: [&str; 3] = ["none", "hit", "dmax"];

/// cap 三分：`none` = 不截平（base×attempt×2；超大 attempt 饱和时自然并入
/// `dmax` 臂语义）、`hit` = 恰好 base×attempt、`dmax` = Duration::MAX。
fn cap_for(mode: &str, base: Duration, attempt: u32) -> Duration {
    match mode {
        "none" => base.saturating_mul(attempt).saturating_mul(2),
        "hit" => base.saturating_mul(attempt),
        _ => Duration::MAX,
    }
}

fn bench_backoff_delay(c: &mut Criterion) {
    let mut group = c.benchmark_group("backoff_delay_matrix");
    // 快证档：30 臂 × 10 样本（对账用固定窗口，非破纪录档）。
    group.sample_size(10);
    group.warm_up_time(Duration::from_millis(500));
    group.measurement_time(Duration::from_secs(1));
    group.throughput(Throughput::Elements(1));
    for (a_name, attempt) in ATTEMPTS {
        for (b_name, base) in BASES {
            for cap in CAPS {
                let max = cap_for(cap, base, attempt);
                let id = format!("backoff_delay/a={a_name},base={b_name},cap={cap}");
                group.bench_function(id, |b| {
                    b.iter(|| {
                        black_box(backoff_delay(
                            black_box(attempt),
                            black_box(base),
                            black_box(max),
                        ))
                    })
                });
            }
        }
    }
    group.finish();
}

criterion_group!(benches, bench_backoff_delay);
criterion_main!(benches);
