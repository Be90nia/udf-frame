#![cfg(feature = "compose")]
//! 组合矩阵三路径等义钉（夹具 `src/test_support/compose_matrix_fixture.rs`，经 `#[path]`
//! 引入，不编进 lib）。13 筛选配置 × {First, Last}：legacy / compat / fused 的 K 拍效果
//! 序列逐条相等、终态叶子计数相等，且与解析期望一致（每拍 o·f^d 条、id 1..=o、
//! op = n；仅目标叶子计数 = K）；根 `deep_size` ≤ 16 MiB 且等于闭式。
//! 单线程、零 sleep、确定性。
//!
//! 原地 reduce（mut）的等义检查在独立二进制 `compose_matrix_mut_equivalence.rs`：
//! 4 路径的深嵌套泛型实例化会触发 macOS 的 Apple ld 符号名长度断言
//! （`makeSymbolStringInPlace`，`SymbolString.cpp:74`）而链接失败，拆开后每个二进制的
//! 符号体量约为原来一半。

#[path = "../src/test_support/compose_matrix_fixture.rs"]
mod fx;

use fx::*;
use skeleton::{EffectBuf, EffectId, EffectWriter, Reducer};
use std::iter::repeat_n;
use std::mem::{size_of, size_of_val};

/// 每个配置跑的动作数（`a.n` 取 `0..K`）。
const K: u64 = 20;

/// 测试线程栈：大 payload 根状态按值穿过 `Reducer::reduce` 的多层帧，debug 构建
/// （无拷贝消除）下 s=65536 的 miss 路径约需 1.1 MiB，超过 Windows 上 std 线程默认
/// 栈（1 MiB）⇒ 每个用例在专用大栈线程上跑（仍单线程：调用方 join 等待）。
const LARGE_STACK: usize = 8 << 20;

/// 在 `LARGE_STACK` 线程上跑 `f`，panic 载荷原样上抛（断言消息不丢）。
fn on_large_stack(f: impl FnOnce() + Send + 'static) {
    let handle = std::thread::Builder::new()
        .stack_size(LARGE_STACK)
        .spawn(f)
        .expect("spawn 大栈测试线程失败");
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}

/// 一条路径跑完 K 拍的轨迹。
#[derive(Debug, PartialEq, Eq)]
struct Trace {
    /// 效果序列（产出序）：`(id, op)`。
    effects: Vec<(EffectId, Op)>,
    /// 终态叶子计数（DFS 序）。
    leaf_counts: Vec<u64>,
    /// `size_of::<根状态>()`。
    size_of_state: usize,
    /// 根状态深尺寸（含堆上子树）。
    deep_size: usize,
}

/// 每路径一份轨迹收集器：`with_root_<path>!` 只展开该路径的根类型——未被本文件用到的
/// 路径不产生单态化（macOS 的 Apple ld 对符号名长度有断言，未用路径的深嵌套泛型实例
/// 会把链接打崩）。
macro_rules! trace_fns {
    ($($name:ident => $with_root:ident => $label:literal),* $(,)?) => {$(
        fn $name(cfg: Config, target: Target) -> Trace {
            $with_root!(cfg, |root, initial| {
                let size_of_state = size_of_val(&initial);
                let deep_size = initial.deep_size();
                let mut state = initial;
                let mut out: EffectBuf<Act, Op> = EffectBuf::new();
                let mut effects = Vec::new();
                for n in 0..K {
                    let act = Act {
                        n,
                        ..Act::leaf(cfg, target)
                    };
                    out.clear();
                    state = Reducer::reduce(&root, &state, act, &mut EffectWriter::from(&mut out));
                    assert!(
                        !out.overflowed(),
                        "{} {} {target:?}: 第 {n} 拍根缓冲溢出",
                        cfg.name(),
                        $label
                    );
                    effects.extend(drain(&mut out));
                }
                Trace {
                    effects,
                    leaf_counts: state.leaf_counts(),
                    size_of_state,
                    deep_size,
                }
            })
        }
    )*};
}

trace_fns! {
    trace_legacy => with_root_legacy => "Legacy",
    trace_compat => with_root_compat => "Compat",
    trace_fused => with_root_fused => "Fused",
}

/// 深尺寸闭式：Σ_{L<d} w^L · size_of::<Node<_, P>>() + w^d · size_of::<Leaf>()。
/// P ∈ {8, 4096, 65536} 均为 `Vec` 对齐的倍数 ⇒ `Node` 无填充，size = P + `Vec` 头。
fn expected_deep_size(cfg: Config) -> usize {
    let node = cfg.s + size_of::<Vec<Leaf>>();
    (0..cfg.d)
        .map(|level| cfg.w.pow(level as u32) * node)
        .sum::<usize>()
        + cfg.w.pow(cfg.d as u32) * size_of::<Leaf>()
}

fn assert_equivalent(cfg: Config, target: Target, name: &str) {
    assert_eq!(cfg.name(), name, "SCREENING 表序与用例名不一致");
    let legacy = trace_legacy(cfg, target);
    let compat = trace_compat(cfg, target);
    let fused = trace_fused(cfg, target);
    assert_eq!(legacy, compat, "{name} {target:?}: legacy ≠ compat");
    assert_eq!(legacy, fused, "{name} {target:?}: legacy ≠ fused");

    let fan_out = cfg.f.pow(cfg.d as u32);
    let expected: Vec<(EffectId, Op)> = (0..K)
        .flat_map(|n| {
            (1..=cfg.o).flat_map(move |i| repeat_n((EffectId::new(i as u64), Op(n)), fan_out))
        })
        .collect();
    assert_eq!(
        legacy.effects, expected,
        "{name} {target:?}: 效果序列 ≠ 解析期望"
    );

    // 只有目标叶子计数前进 K（其余叶子恒 0）⇒ 四路径命中的是同一片叶子。
    let leaves = cfg.w.pow(cfg.d as u32);
    let mut expected_counts = vec![0; leaves];
    let target_leaf = match target {
        Target::First => 0,
        Target::Last => leaves - 1,
    };
    expected_counts[target_leaf] = K;
    assert_eq!(
        legacy.leaf_counts, expected_counts,
        "{name} {target:?}: 叶子计数 ≠ 期望"
    );

    assert!(
        legacy.deep_size <= MAX_DEEP_SIZE,
        "{name}: deep_size {} > 16 MiB",
        legacy.deep_size
    );
    assert_eq!(
        legacy.deep_size,
        expected_deep_size(cfg),
        "{name}: deep_size ≠ 闭式"
    );
}

macro_rules! equivalence_tests {
    ($($name:ident => $index:literal),* $(,)?) => {
        $(
            mod $name {
                use super::*;
                const CFG: Config = Config::SCREENING[$index];

                #[test]
                fn first() {
                    on_large_stack(|| assert_equivalent(CFG, Target::First, stringify!($name)));
                }

                #[test]
                fn last() {
                    on_large_stack(|| assert_equivalent(CFG, Target::Last, stringify!($name)));
                }
            }
        )*
    };
}

equivalence_tests! {
    d2_w4_o16_f1_s8 => 0,
    d1_w4_o16_f1_s8 => 1,
    d4_w4_o16_f1_s8 => 2,
    d2_w1_o16_f1_s8 => 3,
    d2_w16_o16_f1_s8 => 4,
    d2_w4_o1_f1_s8 => 5,
    d2_w4_o64_f1_s8 => 6,
    d2_w4_o256_f1_s8 => 7,
    d2_w4_o1024_f1_s8 => 8,
    d2_w4_o16_f0_s8 => 9,
    d2_w4_o16_f3_s8 => 10,
    d2_w4_o16_f1_s4096 => 11,
    d2_w4_o16_f1_s65536 => 12,
}
