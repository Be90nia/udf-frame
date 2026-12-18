#![cfg(feature = "compose")]
//! 原地 reduce（mut）等义钉——从 `compose_matrix_equivalence.rs` 拆出的独立测试二进制。
//! 拆分理由：macOS 的 Apple ld 对单二进制符号名长度有断言缺陷（`makeSymbolStringInPlace`，
//! `SymbolString.cpp:74`），深嵌套泛型实例化会把它打崩。
//!
//! 夹具 `src/test_support/compose_matrix_fixture.rs`（经 `#[path]` 引入，不编进 lib）。
//! 13 筛选配置 × {First, Last}：legacy 与 mut 的 K 拍轨迹（效果序列、终态叶子计数、
//! 根尺寸）逐条相等。legacy 本身与解析期望一致（效果序列、叶子计数、deep_size 闭式）
//! 由主二进制 `compose_matrix_equivalence.rs` 钉住。单线程、零 sleep、确定性。
//!
//! 两个路径各用 `with_root_<path>!` 只展开自己那条 ⇒ compat/fused 的实例化不出现在
//! 本二进制里。

#[path = "../src/test_support/compose_matrix_fixture.rs"]
mod fx;

use fx::*;
use skeleton::{EffectBuf, EffectId, EffectWriter, Reducer};
use std::mem::size_of_val;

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

/// 每路径一份轨迹收集器：`with_root_<path>!` 只展开该路径的根类型，未用路径不产生单态化。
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
    trace_mut => with_root_mut => "Mut",
}

fn assert_mut_equivalent(cfg: Config, target: Target, name: &str) {
    assert_eq!(cfg.name(), name, "SCREENING 表序与用例名不一致");
    let legacy = trace_legacy(cfg, target);
    let mut_path = trace_mut(cfg, target);
    assert_eq!(
        legacy, mut_path,
        "{name} {target:?}: legacy ≠ mut（原地 reduce 等义）"
    );
}

macro_rules! mut_equivalence_tests {
    ($($name:ident => $index:literal),* $(,)?) => {
        $(
            mod $name {
                use super::*;
                const CFG: Config = Config::SCREENING[$index];

                #[test]
                fn first() {
                    on_large_stack(|| assert_mut_equivalent(CFG, Target::First, stringify!($name)));
                }

                #[test]
                fn last() {
                    on_large_stack(|| assert_mut_equivalent(CFG, Target::Last, stringify!($name)));
                }
            }
        )*
    };
}

mut_equivalence_tests! {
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
