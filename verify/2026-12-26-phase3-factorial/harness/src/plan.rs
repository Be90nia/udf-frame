//! 负载定义（L1..L5）、单元格列表、类别/工作档分配（Bresenham 精确配额）与
//! 预生成平衡随机序。PREREG §2 冻结参数在 runner::verify_frozen_params 与
//! prereg_params.txt 双向核对。

use crate::metrics::XorShift64;

pub const K: usize = 3;
pub const KIB: usize = 1024;
pub const MIB: usize = 1024 * KIB;
pub const SIZES: [usize; K] = [16 * KIB, 64 * KIB, 256 * KIB];
/// B1 参与者保底百分比（small-mem PoC 规则；P0 单池取 pct[0]）。
pub const RESERVE_PCT: [usize; K] = [25, 15, 10];
/// spin 校准目标（µs）：轻 20 / 中 80 / 重 300（PREREG §2 冻结档）。
pub const SPIN_US: [u64; 3] = [20, 80, 300];
/// L2 重类剂量数：重档 300µs × 6 ≈ 5:1 总工作重轻比（0.05×1800 : 0.95×20 ≈ 4.74）。
pub const L2_DOSES: u64 = 6;
/// selftest 小 N（守恒/成立探针；L3 压力在此规模仍确定性饱和 8MiB 预算）。
pub const LOAD_N_SELFTEST: usize = 600;

/// 工作档槽位：0=轻 1=中 2=重 3=重×doses（L2 专用）；目标 µs 见 SPIN_US。
pub const SLOT_LIGHT: u8 = 0;
pub const SLOT_MID: u8 = 1;
pub const SLOT_HEAVY: u8 = 2;
pub const SLOT_HEAVY_DOSES: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    L1,
    L2,
    L3,
    L4,
    L5,
}

pub const ALL_LOADS: [Load; 5] = [Load::L1, Load::L2, Load::L3, Load::L4, Load::L5];

impl Load {
    pub fn id(self) -> &'static str {
        match self {
            Load::L1 => "L1",
            Load::L2 => "L2",
            Load::L3 => "L3",
            Load::L4 => "L4",
            Load::L5 => "L5",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "L1" => Load::L1,
            "L2" => Load::L2,
            "L3" => Load::L3,
            "L4" => Load::L4,
            "L5" => Load::L5,
            other => panic!("unknown load {other}"),
        }
    }

    pub fn n(self) -> usize {
        match self {
            Load::L1 | Load::L2 | Load::L5 => 36_000,
            Load::L3 => 18_000,
            Load::L4 => 12_000,
        }
    }

    pub fn budget_mib(self) -> usize {
        match self {
            Load::L1 | Load::L2 | Load::L5 => 64,
            Load::L3 | Load::L4 => 8,
        }
    }

    /// 类占比（千分比，Σ==1000）。
    pub fn class_permille(self) -> [u64; K] {
        match self {
            Load::L1 => [400, 350, 250],
            Load::L2 => [600, 350, 50],
            Load::L3 => [700, 200, 100],
            Load::L4 => [600, 300, 100],
            Load::L5 => [334, 333, 333],
        }
    }

    /// 工作档占比（千分比）；None = 全任务同一档或按类定档。
    pub fn tier_permille(self) -> Option<[u64; 3]> {
        match self {
            Load::L1 => Some([500, 350, 150]),
            _ => None,
        }
    }

    /// 按类定档（L2 悬殊轻重：重类=类2 用 SLOT_HEAVY_DOSES，其余轻档）。
    pub fn slot_by_class(self) -> Option<[u8; K]> {
        match self {
            Load::L2 => Some([SLOT_LIGHT, SLOT_LIGHT, SLOT_HEAVY_DOSES]),
            Load::L3 => Some([SLOT_MID, SLOT_MID, SLOT_MID]),
            Load::L4 | Load::L5 => Some([SLOT_LIGHT, SLOT_LIGHT, SLOT_LIGHT]),
            Load::L1 => None,
        }
    }

    /// L3 持续超额申领的字节目标/类（任务借满本类字节量、持有至任务末归还）。
    /// 9MiB > 8MiB 总预算 ⇒ **单任务自身归还波**（预算空时）也必然越过总账上限
    /// （P0：36×256KiB；P1：576×16KiB / 144×64KiB / 36×256KiB）⇒ dropped_overflow
    /// 确定性触发，不依赖多 worker 归还重叠的调度时机。
    pub const L3_BORROW_BYTES: [usize; K] = [9 * MIB, 9 * MIB, 9 * MIB];

    /// 每任务借出**字节目标**/类（L3 = L3_BORROW_BYTES，其余负载 1 件）。
    pub fn batch_bytes(self) -> [usize; K] {
        match self {
            Load::L3 => Self::L3_BORROW_BYTES,
            _ => [0; K],
        }
    }

    /// 每件触摸字节：Some(per-class 表) = 按类工作集；Some(统一) = 统一轻触摸。
    pub fn touch_bytes(self) -> TouchSpec {
        match self {
            // L1/L2 真实读写工作集 = 本类对象容量的一半（copy+checksum，无人工轻 touch）。
            Load::L1 | Load::L2 => TouchSpec::PerClass([
                SIZES[0] / 2,
                SIZES[1] / 2,
                SIZES[2] / 2,
            ]),
            // L3/L4 统一 1KiB 轻触摸（L3 的压力来自在借字节量，不来自触摸）。
            Load::L3 | Load::L4 => TouchSpec::Uniform(KIB),
            // S5 负对照：统一 1KiB 轻触摸 + 共享只读缓冲（消除类间工作集差异）。
            Load::L5 => TouchSpec::Uniform(KIB),
        }
    }

    /// L5 独有：全类共享只读缓冲 + 统一轻 touch。
    pub fn shared_buf(self) -> bool {
        self == Load::L5
    }
}

#[derive(Clone, Copy, Debug)]
pub enum TouchSpec {
    PerClass([usize; K]),
    Uniform(usize),
}

/// cell = load × W。cell 名如 `L1_W16`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub load: Load,
    pub workers: usize,
}

pub fn formal_cells() -> Vec<Cell> {
    let mut out = Vec::new();
    for &load in &ALL_LOADS {
        for &w in &[16usize, 4usize] {
            out.push(Cell { load, workers: w });
        }
    }
    out
}

impl Cell {
    pub fn name(self) -> String {
        format!("{}_W{}", self.load.id(), self.workers)
    }

    pub fn parse(s: &str) -> Self {
        let (l, w) = s
            .split_once("_W")
            .unwrap_or_else(|| panic!("cell must be <load>_W<workers>: {s}"));
        Self {
            load: Load::parse(l),
            workers: w.parse().expect("workers"),
        }
    }
}

/// Bresenham 精确配额序列：permille[p] 加总 == 1000，输出长度 n 的类别号序列，
/// 各类件数 = round(n*p/1000)（最大余数法精确到 ±1 并按序补偿）。
pub fn bresenham_seq(n: usize, permille: [u64; K]) -> Vec<u8> {
    let total: u64 = permille.iter().sum();
    assert_eq!(total, 1000, "permille must sum to 1000");
    let mut seq = Vec::with_capacity(n);
    // 逐位发射：第 i 位取 (i+1)*p/1000 - 已发射数 最大者的类别（平局取小号）。
    let mut emitted = [0u64; K];
    for i in 1..=n as u64 {
        let mut best = 0usize;
        let mut best_err = f64::MIN;
        for (c, &p) in permille.iter().enumerate() {
            let err = (i * p) as f64 / 1000.0 - emitted[c] as f64;
            if err > best_err {
                best_err = err;
                best = c;
            }
        }
        emitted[best] += 1;
        seq.push(best as u8);
    }
    seq
}

/// 每任务 (class, slot) 分配表（确定性，无 RNG）。
pub fn assign_tasks(n: usize, load: Load) -> Vec<(u8, u8)> {
    let classes = bresenham_seq(n, load.class_permille());
    let slots: Vec<u8> = match (load.slot_by_class(), load.tier_permille()) {
        (Some(by_class), _) => classes.iter().map(|&c| by_class[c as usize]).collect(),
        // 档号 0/1/2 恰为类别号序列值（SLOT_LIGHT/MID/HEAVY == 0/1/2）。
        (None, Some(tiers)) => bresenham_seq(n, tiers),
        (None, None) => panic!("load must define slot rule"),
    };
    classes.into_iter().zip(slots).collect()
}

/// 预生成平衡随机序：每轮 8 臂各恰一次的随机排列（种子化 Fisher-Yates）。
pub fn balanced_orders(seed: u64, rounds: usize) -> Vec<Vec<u8>> {
    let mut rng = XorShift64::new(seed);
    let mut out = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        let mut perm: Vec<u8> = (0..8).collect();
        for i in (1..perm.len()).rev() {
            let j = rng.gen_index(i + 1);
            perm.swap(i, j);
        }
        out.push(perm);
    }
    out
}

/// spin 校准：ns/iter 下界估计（多次取最快），换算各档 iters（8 对齐保 word 步进稳定）。
pub fn calibrate_spin_iters(spin_us: [u64; 3], doses: u64) -> [u32; 4] {
    const PROBE_ITERS: u64 = 200_000;
    let mut best_ns_per_iter = f64::MAX;
    for _ in 0..7 {
        let t = std::time::Instant::now();
        let mut x = 0x1234_5678_9ABC_DEF0u64;
        for _ in 0..PROBE_ITERS {
            x ^= x >> 12;
            x ^= x << 25;
            x ^= x >> 27;
            x = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        }
        std::hint::black_box(x);
        let ns = t.elapsed().as_nanos() as f64 / PROBE_ITERS as f64;
        best_ns_per_iter = best_ns_per_iter.min(ns);
    }
    let one = |us: u64| -> u32 {
        (((us as f64 * 1000.0) / best_ns_per_iter) as u32).next_multiple_of(8).max(8)
    };
    [
        one(spin_us[0]),
        one(spin_us[1]),
        one(spin_us[2]),
        one(spin_us[2]).saturating_mul(doses as u32),
    ]
}

/// 冻结参数核对：bench 正式模式启动时逐项比对 prereg_params.txt 与编译期
/// 常量；任何漂移拒绝采数（fail-fast，不静默采用磁盘值）。
pub fn verify_frozen_params(p: &std::collections::BTreeMap<String, u64>) {
    let get = |k: &str| -> u64 {
        *p.get(k)
            .unwrap_or_else(|| panic!("frozen param missing: {k}"))
    };
    let eq = |k: &str, want: u64| {
        assert_eq!(get(k), want, "frozen param drift: {k}");
    };
    eq("classes_k", K as u64);
    for i in 0..K {
        eq(&format!("size{i}_kib"), (SIZES[i] / KIB) as u64);
        eq(&format!("reserve_pct{i}"), RESERVE_PCT[i] as u64);
    }
    eq("spin_light_us", SPIN_US[0]);
    eq("spin_mid_us", SPIN_US[1]);
    eq("spin_heavy_us", SPIN_US[2]);
    eq("l2_heavy_doses", L2_DOSES);
    for (key, load) in [
        ("l12_budget_mib", None),
        ("l3_budget_mib", Some(Load::L3)),
        ("l4_budget_mib", Some(Load::L4)),
    ] {
        if let Some(l) = load {
            eq(key, l.budget_mib() as u64);
        } else {
            let v = get(key);
            assert!(
                v == Load::L1.budget_mib() as u64
                    && v == Load::L2.budget_mib() as u64
                    && v == Load::L5.budget_mib() as u64,
                "l12_budget_mib drift"
            );
        }
    }
    for (i, &load) in ALL_LOADS.iter().enumerate() {
        eq(&format!("n_l{}", i + 1), load.n() as u64);
        let pm = load.class_permille();
        for (c, &v) in pm.iter().enumerate() {
            eq(&format!("l{}_class_pct{}", i + 1, c), v);
        }
        if let Some(t) = load.tier_permille() {
            for (s, &v) in t.iter().enumerate() {
                eq(&format!("l{}_tier_pct{}", i + 1, s), v);
            }
        }
    }
    match Load::L1.touch_bytes() {
        TouchSpec::PerClass(t) => {
            eq("l1_touch_divisor", (SIZES[0] / t[0]) as u64);
            assert_eq!(t[1], SIZES[1] / (SIZES[1] / t[1]));
        }
        _ => panic!("L1 must be per-class touch"),
    }
    match Load::L2.touch_bytes() {
        TouchSpec::PerClass(t) => eq("l2_touch_divisor", (SIZES[0] / t[0]) as u64),
        _ => panic!("L2 must be per-class touch"),
    }
    match Load::L3.touch_bytes() {
        TouchSpec::Uniform(t) => eq("l3_touch_bytes", t as u64),
        _ => panic!(),
    }
    let l3bb = Load::L3.batch_bytes();
    for (c, &v) in l3bb.iter().enumerate() {
        eq(&format!("l3_batch_bytes{c}"), v as u64);
    }
    match Load::L4.touch_bytes() {
        TouchSpec::Uniform(t) => eq("l4_touch_bytes", t as u64),
        _ => panic!(),
    }
    match Load::L5.touch_bytes() {
        TouchSpec::Uniform(t) => eq("l5_object_touch_bytes", t as u64),
        _ => panic!(),
    }
    eq("l5_shared_buf_kib", 256);
    eq("workers_a", 16);
    eq("workers_b", 4);
    eq("rounds", 16);
    eq("l3_min_valid", 12);
    eq("l3_max_rounds", 24);
    eq("max_attempts_nonl3", 32);
    eq("bootstrap_iters", 2000);
    eq("ci_faster_high_pm", 970);
    eq("ci_slower_low_pm", 1030);
    eq("s5_regress_low_pm", 1020);
    eq("producers", 2);
    eq("submit_batch", 256);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Arm, ALL_ARMS};

    #[test]
    fn bresenham_exact_counts() {
        let seq = bresenham_seq(36_000, [400, 350, 250]);
        let mut cnt = [0usize; 3];
        for &c in &seq {
            cnt[c as usize] += 1;
        }
        assert_eq!(cnt, [14_400, 12_600, 9_000]);
    }

    #[test]
    fn bresenham_l5_near_uniform() {
        let seq = bresenham_seq(36_000, [334, 333, 333]);
        let mut cnt = [0usize; 3];
        for &c in &seq {
            cnt[c as usize] += 1;
        }
        // 千分比配额 = n*p/1000 精确取整。
        assert_eq!(cnt, [12_024, 11_988, 11_988]);
    }

    #[test]
    fn assignment_shapes() {
        let a = assign_tasks(1000, Load::L1);
        assert_eq!(a.len(), 1000);
        let mut tier_cnt = [0usize; 3];
        for &(_, s) in &a {
            tier_cnt[s as usize] += 1;
        }
        assert_eq!(tier_cnt, [500, 350, 150]);
        let b = assign_tasks(1000, Load::L2);
        for &(c, s) in &b {
            assert_eq!(s, if c == 2 { SLOT_HEAVY_DOSES } else { SLOT_LIGHT });
        }
        let e = assign_tasks(999, Load::L5);
        assert!(e.iter().all(|&(_, s)| s == SLOT_LIGHT));
    }

    #[test]
    fn orders_are_permutations() {
        let orders = balanced_orders(20261226, 16);
        assert_eq!(orders.len(), 16);
        for o in &orders {
            let mut v = o.clone();
            v.sort_unstable();
            assert_eq!(v, (0..8).collect::<Vec<_>>());
        }
        let orders2 = balanced_orders(20261226, 16);
        assert_eq!(orders, orders2);
    }

    #[test]
    fn cell_roundtrip() {
        for c in formal_cells() {
            assert_eq!(Cell::parse(&c.name()), c);
        }
        assert_eq!(formal_cells().len(), 10);
    }

    #[test]
    fn arm_partition_by_factor() {
        for f in 0..3 {
            let ones: Vec<Arm> = ALL_ARMS
                .iter()
                .copied()
                .filter(|a| [a.c, a.p, a.b][f] == 1)
                .collect();
            let zeros: Vec<Arm> = ALL_ARMS
                .iter()
                .copied()
                .filter(|a| [a.c, a.p, a.b][f] == 0)
                .collect();
            assert_eq!(ones.len(), 4);
            assert_eq!(zeros.len(), 4);
        }
    }
}
