//! Wave 2 reserve 比例敏感性（FLAT / TIERED-0 / TIERED-20 / TIERED-50）采数
//! harness（基线 verify/2026-12-26-wavelab/wt @ a77f76d3794ab6fbb16509c9e84f345f8435b130，
//! branch feature/tiered-ledger-modes）。
//!
//! 四臂（臂轴 = 预算形态 × reserve 比例）：FLAT = [`skeleton_infra::objpool::ByteBudget`]
//! 先到先得（Phase 3 B0 形态）；TIERED-x = [`skeleton_infra::tiered_budget::TieredByteBudget`]
//! （账本模式冻结 [`skeleton_infra::tiered_budget::LedgerMode::GlobalCap`]，Wave 1 裁决
//! KEEP_T0），仅 reserve_pct ∈ {0, 20, 50} 分叉（三 TIERED 臂共用同一构造代码）。
//! 冻结配置 = Phase 3 产品形态 C0P0B1 口径：C0 产品默认 ThreadPool、P0 单共享池
//! （单 participant）、elastic 开；负载 L3/L4 与 pool_caps/batch 折算逐行照抄
//! phase3 模板（改轴不改负载）。每臂独立子进程，轮内 4 臂预生成平衡随机序。
//! 统计口径/裁决门以 ../PREREG.md（sha256 固化）为准，本 crate 只实现采数与守护断言。
pub mod metrics;
pub mod plan;
pub mod procmon;
pub mod runner;

use std::collections::BTreeMap;
use std::fs;

/// 4 臂：FLAT（B0 先到先得）与三档 reserve 比例的 Tiered 账本。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Arm {
    /// B0：共享 `ByteBudget` 先到先得（无分层账本；Phase 3 B0 形态）。
    Flat,
    /// TIERED-0：分层账本 reserve_pct=0（全 elastic；分层账本固定开销对照）。
    Tiered0,
    /// TIERED-20：reserve_pct=20（20% 总预算保底给该 participant）。
    Tiered20,
    /// TIERED-50：reserve_pct=50（设计 §D 产品形态原值）。
    Tiered50,
}

pub const ALL_ARMS: [Arm; 4] = [Arm::Flat, Arm::Tiered0, Arm::Tiered20, Arm::Tiered50];

/// TIERED 臂序对应的 reserve_pct 档位（与 prereg_params.txt 三键逐项核对）。
pub const TIERED_PCTS: [usize; 3] = [0, 20, 50];

impl Arm {
    pub fn as_str(self) -> &'static str {
        match self {
            Arm::Flat => "FLAT",
            Arm::Tiered0 => "TIERED-0",
            Arm::Tiered20 => "TIERED-20",
            Arm::Tiered50 => "TIERED-50",
        }
    }

    pub fn parse(s: &str) -> Self {
        for a in ALL_ARMS {
            if a.as_str() == s {
                return a;
            }
        }
        panic!("unknown arm {s}");
    }

    /// 臂 → reserve_pct（FLAT 无分层账本 = None；TIERED-x 按档位）。
    pub fn reserve_pct(self) -> Option<usize> {
        match self {
            Arm::Flat => None,
            Arm::Tiered0 => Some(TIERED_PCTS[0]),
            Arm::Tiered20 => Some(TIERED_PCTS[1]),
            Arm::Tiered50 => Some(TIERED_PCTS[2]),
        }
    }
}

pub fn read_params(path: &str) -> BTreeMap<String, u64> {
    let text = fs::read_to_string(path).expect("read params file");
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let val: u64 = v.trim().parse().expect("param value must be u64");
            map.insert(k.trim().to_string(), val);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arm_parse_roundtrip() {
        for a in ALL_ARMS {
            assert_eq!(Arm::parse(a.as_str()), a);
        }
        assert_eq!(ALL_ARMS.len(), 4);
    }

    #[test]
    fn arm_pct_mapping() {
        assert_eq!(Arm::Flat.reserve_pct(), None);
        assert_eq!(Arm::Tiered0.reserve_pct(), Some(0));
        assert_eq!(Arm::Tiered20.reserve_pct(), Some(20));
        assert_eq!(Arm::Tiered50.reserve_pct(), Some(50));
    }

    #[test]
    fn params_roundtrip() {
        let manifest = env!("CARGO_MANIFEST_DIR");
        let p = read_params(&format!("{manifest}/prereg_params.txt"));
        assert_eq!(p["arms"], 4);
        assert_eq!(p["reserve_pct_tiered0"], 0);
        assert_eq!(p["reserve_pct_tiered20"], 20);
        assert_eq!(p["reserve_pct_tiered50"], 50);
        assert_eq!(p["l3_min_valid"], 16);
        assert_eq!(p["held_read_iters"], 100_000);
    }
}
