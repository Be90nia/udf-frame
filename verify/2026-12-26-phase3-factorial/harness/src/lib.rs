//! Phase 3 `C×P×B` 2³ 全因子采数 harness（base-src @ 69927f9）。
//!
//! 三因子八臂：C（ThreadPool 默认 / tiered_basin U2 同参）、P（单共享池 / K 本类池）、
//! B（共享 ByteBudget 先到先得 / TieredByteBudget 保底+elastic）。负载 L1..L5 ×
//! W∈{16,4}；每臂独立子进程，轮内 8 臂预生成平衡随机序。统计口径/裁决门以
//! ../PREREG.md（sha256 固化）为准，本 crate 只实现采数与守护断言。
pub mod metrics;
pub mod plan;
pub mod procmon;
pub mod runner;

use std::collections::BTreeMap;
use std::fs;

/// 8 臂全组合，位序 [C, P, B]。
pub const ALL_ARMS: [Arm; 8] = [
    Arm::C0P0B0,
    Arm::C0P0B1,
    Arm::C0P1B0,
    Arm::C0P1B1,
    Arm::C1P0B0,
    Arm::C1P0B1,
    Arm::C1P1B0,
    Arm::C1P1B1,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Arm {
    pub c: u8,
    pub p: u8,
    pub b: u8,
}

impl Arm {
    pub const C0P0B0: Arm = Arm { c: 0, p: 0, b: 0 };
    pub const C0P0B1: Arm = Arm { c: 0, p: 0, b: 1 };
    pub const C0P1B0: Arm = Arm { c: 0, p: 1, b: 0 };
    pub const C0P1B1: Arm = Arm { c: 0, p: 1, b: 1 };
    pub const C1P0B0: Arm = Arm { c: 1, p: 0, b: 0 };
    pub const C1P0B1: Arm = Arm { c: 1, p: 0, b: 1 };
    pub const C1P1B0: Arm = Arm { c: 1, p: 1, b: 0 };
    pub const C1P1B1: Arm = Arm { c: 1, p: 1, b: 1 };

    pub fn as_str(self) -> &'static str {
        match self {
            Self::C0P0B0 => "C0P0B0",
            Self::C0P0B1 => "C0P0B1",
            Self::C0P1B0 => "C0P1B0",
            Self::C0P1B1 => "C0P1B1",
            Self::C1P0B0 => "C1P0B0",
            Self::C1P0B1 => "C1P0B1",
            Self::C1P1B0 => "C1P1B0",
            Self::C1P1B1 => "C1P1B1",
            _ => "?",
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

pub fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arm_parse_roundtrip() {
        for a in ALL_ARMS {
            assert_eq!(Arm::parse(a.as_str()), a);
        }
        assert_eq!(ALL_ARMS.len(), 8);
    }

    #[test]
    fn read_params_skips_comments() {
        let dir = std::env::temp_dir().join("p3harness_params_test");
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("p.txt");
        fs::write(&p, "# c\na=1\n\nb = 2\n").unwrap();
        let m = read_params(p.to_str().unwrap());
        assert_eq!(m["a"], 1);
        assert_eq!(m["b"], 2);
    }
}
