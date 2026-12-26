//! Wave 1 账本形态消融（T0/T1/T2）采数 harness（基线 verify/2026-12-26-wavelab/wt
//! @ a77f76d3794ab6fbb16509c9e84f345f8435b130，branch feature/tiered-ledger-modes）。
//!
//! 三臂：M0 = [`LedgerMode::GlobalCap`]（T0，Phase 3 产品形态 C0P0B1 默认）/
//! M1 = [`LedgerMode::CounterOnly`]（T1 诊断对照）/ M2 = [`LedgerMode::Aggregated`]
//! （T2 目标候选）。冻结配置 = Phase 3 产品形态 C0P0B1 口径：C0 产品默认
//! ThreadPool、P0 单共享池（单 participant）、reserve = RESERVE_PCT[0]、elastic
//! 开；负载 L3/L4 与 pool_caps/batch 折算逐行照抄 phase3 模板（改轴不改负载）。
//! 每臂独立子进程，轮内 3 臂预生成平衡随机序。统计口径/裁决门以 ../PREREG.md
//! （sha256 固化）为准，本 crate 只实现采数与守护断言。
pub mod metrics;
pub mod plan;
pub mod procmon;
pub mod runner;

use std::collections::BTreeMap;
use std::fs;

/// 3 臂：全局账本维护形态（唯一实验轴）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Arm {
    /// T0：源账本 CAS + 全局 `held<=total` 过滤 CAS（双 CAS，产品默认）。
    M0,
    /// T1：源账本 CAS 即准入，`held` 仅观测计数（无条件 fetch_add）。
    M1,
    /// T2：热路径零全局 RMW，`held()` 为 Σ源账本聚合读数。
    M2,
}

pub const ALL_ARMS: [Arm; 3] = [Arm::M0, Arm::M1, Arm::M2];

impl Arm {
    pub fn as_str(self) -> &'static str {
        match self {
            Arm::M0 => "M0",
            Arm::M1 => "M1",
            Arm::M2 => "M2",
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
        assert_eq!(ALL_ARMS.len(), 3);
    }

    #[test]
    fn params_roundtrip() {
        let manifest = env!("CARGO_MANIFEST_DIR");
        let p = read_params(&format!("{manifest}/prereg_params.txt"));
        assert_eq!(p["l3_min_valid"], 16);
        assert_eq!(p["held_read_iters"], 100_000);
    }
}
