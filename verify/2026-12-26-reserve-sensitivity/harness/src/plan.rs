//! 负载定义（L3/L4）、单元格列表、类别/工作档分配（Bresenham 精确配额）与
//! 预生成平衡随机序。负载定义逐行照抄 verify/2026-12-26-phase3-factorial/
//! harness/src/plan.rs（改轴不改负载；只保留本次 cell 集用到的 L3/L4）。
//! PREREG §2 冻结参数在 verify_frozen_params 与 prereg_params.txt 双向核对。

use crate::metrics::XorShift64;

pub const K: usize = 3;
pub const KIB: usize = 1024;
pub const MIB: usize = 1024 * KIB;
pub const SIZES: [usize; K] = [16 * KIB, 64 * KIB, 256 * KIB];
/// TIERED 臂 reserve_pct 档位（[TIERED-0, TIERED-20, TIERED-50]，与 lib::TIERED_PCTS 同表）；
/// FLAT 臂无分层账本不取档。Phase 3 的 [25,15,10] 多层分配不在本实验轴（P0 单参与者）。
pub const RESERVE_PCTS: [usize; 3] = crate::TIERED_PCTS;
/// spin 校准目标（µs）：轻 20 / 中 80 / 重 300（Phase 3 冻结档照抄；本消融只用轻/中）。
pub const SPIN_US: [u64; 3] = [20, 80, 300];
/// selftest 小 N（守恒/成立探针；L3 压力在此规模仍确定性饱和 8MiB 预算）。
pub const LOAD_N_SELFTEST: usize = 600;
/// held_read 观测：静息后 `budget.held()` 读循环次数（PREREG §3 冻结）。
pub const HELD_READ_ITERS: u64 = 100_000;
/// 子进程 RSS 采样轮询间隔（PREREG §3 冻结；峰值 working set 只报不设门）。
pub const RSS_POLL_MS: u64 = 10;

/// 工作档槽位：0=轻 1=中 2=重 3=重×doses（本消融 L3/L4 只用 0/1，档表照抄 Phase 3）。
pub const SLOT_LIGHT: u8 = 0;
pub const SLOT_MID: u8 = 1;
pub const SLOT_HEAVY: u8 = 2;
pub const SLOT_HEAVY_DOSES: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    L3,
    L4,
}

pub const ALL_LOADS: [Load; 2] = [Load::L3, Load::L4];

impl Load {
    pub fn id(self) -> &'static str {
        match self {
            Load::L3 => "L3",
            Load::L4 => "L4",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "L3" => Load::L3,
            "L4" => Load::L4,
            other => panic!("unknown load {other}"),
        }
    }

    pub fn n(self) -> usize {
        match self {
            Load::L3 => 18_000,
            Load::L4 => 12_000,
        }
    }

    pub fn budget_mib(self) -> usize {
        match self {
            Load::L3 | Load::L4 => 8,
        }
    }

    /// 类占比（千分比，Σ==1000）。
    pub fn class_permille(self) -> [u64; K] {
        match self {
            Load::L3 => [700, 200, 100],
            Load::L4 => [600, 300, 100],
        }
    }

    /// 按类定档（L3 全中档 80µs；L4 全轻档 20µs）。
    pub fn slot_by_class(self) -> Option<[u8; K]> {
        match self {
            Load::L3 => Some([SLOT_MID, SLOT_MID, SLOT_MID]),
            Load::L4 => Some([SLOT_LIGHT, SLOT_LIGHT, SLOT_LIGHT]),
        }
    }

    /// L3 持续超额申领的字节目标/类（任务借满本类字节量、持有至任务末归还）。
    /// 9MiB > 8MiB 总预算 ⇒ **单任务自身归还波**（预算空时）也必然越过总账上限
    /// （P0：36×256KiB）⇒ dropped_overflow 确定性触发，不依赖多 worker 归还
    /// 重叠的调度时机。
    pub const L3_BORROW_BYTES: [usize; K] = [9 * MIB, 9 * MIB, 9 * MIB];

    /// 每任务借出**字节目标**/类（L3 = L3_BORROW_BYTES，其余负载 1 件）。
    pub fn batch_bytes(self) -> [usize; K] {
        match self {
            Load::L3 => Self::L3_BORROW_BYTES,
            Load::L4 => [0; K],
        }
    }

    /// 每件触摸字节：L3/L4 统一 1KiB 轻触摸（L3 的压力来自在借字节量，不来自触摸）。
    pub fn touch_bytes(self) -> TouchSpec {
        match self {
            Load::L3 | Load::L4 => TouchSpec::Uniform(KIB),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub enum TouchSpec {
    PerClass([usize; K]),
    Uniform(usize),
}

/// cell = load × W。cell 名如 `L3_W16`。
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
    let slots: Vec<u8> = match load.slot_by_class() {
        Some(by_class) => classes.iter().map(|&c| by_class[c as usize]).collect(),
        None => panic!("load must define slot rule"),
    };
    classes.into_iter().zip(slots).collect()
}

/// 预生成平衡随机序：每轮 3 臂各恰一次的随机排列（种子化 Fisher-Yates）。
pub fn balanced_orders(seed: u64, rounds: usize) -> Vec<Vec<u8>> {
    let arms = crate::ALL_ARMS.len();
    let mut rng = XorShift64::new(seed);
    let mut out = Vec::with_capacity(rounds);
    for _ in 0..rounds {
        let mut perm: Vec<u8> = (0..arms as u8).collect();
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
        (((us as f64 * 1000.0) / best_ns_per_iter) as u32)
            .next_multiple_of(8)
            .max(8)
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
    for (i, &sz) in SIZES.iter().enumerate() {
        eq(&format!("size{i}_kib"), (sz / KIB) as u64);
    }
    eq("arms", crate::ALL_ARMS.len() as u64);
    // 预注册镜像键按臂名冻结（FLAT 无键；TIERED-x 键值即 pct），防键名/键值漂移。
    eq("reserve_pct_tiered0", 0);
    eq("reserve_pct_tiered20", 20);
    eq("reserve_pct_tiered50", 50);
    eq("rss_poll_ms", RSS_POLL_MS);
    eq("spin_light_us", SPIN_US[0]);
    eq("spin_mid_us", SPIN_US[1]);
    eq("spin_heavy_us", SPIN_US[2]);
    eq("l3_budget_mib", Load::L3.budget_mib() as u64);
    eq("l4_budget_mib", Load::L4.budget_mib() as u64);
    for &load in ALL_LOADS.iter() {
        // prereg_params.txt 的负载键为小写（phase3 模板同款）：n_l3 / l3_class_pct0 …
        let id = load.id().to_lowercase();
        eq(&format!("n_{id}"), load.n() as u64);
        let pm = load.class_permille();
        for (c, &v) in pm.iter().enumerate() {
            eq(&format!("{id}_class_pct{c}"), v);
        }
        match load.touch_bytes() {
            TouchSpec::Uniform(t) => eq(&format!("{id}_touch_bytes"), t as u64),
            _ => panic!("{id} must be uniform touch"),
        }
        // batch_bytes 仅 L3 在 params 冻结（phase3 模板同款：L4 字节目标为编译期
        // 常量，不在磁盘参数镜像内）——键存在才校验，缺失不视为漂移。
        let bb = load.batch_bytes();
        if p.contains_key(&format!("{id}_batch_bytes0")) {
            for (c, &v) in bb.iter().enumerate() {
                eq(&format!("{id}_batch_bytes{c}"), v as u64);
            }
        }
    }
    eq("workers_a", 16);
    eq("workers_b", 4);
    eq("rounds", 16);
    eq("l3_min_valid", 16);
    eq("l3_max_rounds", 24);
    eq("max_attempts_nonl3", 32);
    eq("bootstrap_iters", 2000);
    eq("ci_faster_high_pm", 970);
    eq("ci_slower_low_pm", 1030);
    eq("held_read_iters", HELD_READ_ITERS);
    eq("producers", 2);
    eq("submit_batch", 256);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bresenham_exact_counts() {
        let seq = bresenham_seq(18_000, Load::L3.class_permille());
        let mut cnt = [0usize; 3];
        for &c in &seq {
            cnt[c as usize] += 1;
        }
        assert_eq!(cnt, [12_600, 3_600, 1_800]);
    }

    #[test]
    fn assignment_shapes() {
        let a = assign_tasks(1000, Load::L3);
        assert_eq!(a.len(), 1000);
        assert!(a.iter().all(|&(_, s)| s == SLOT_MID));
        let b = assign_tasks(999, Load::L4);
        assert!(b.iter().all(|&(_, s)| s == SLOT_LIGHT));
    }

    #[test]
    fn orders_are_permutations() {
        let orders = balanced_orders(20261226, 16);
        assert_eq!(orders.len(), 16);
        for o in &orders {
            let mut v = o.clone();
            v.sort_unstable();
            assert_eq!(v, (0..4).collect::<Vec<_>>());
        }
        let orders2 = balanced_orders(20261226, 16);
        assert_eq!(orders, orders2);
    }

    #[test]
    fn tiered_pct_table_matches_params() {
        assert_eq!(RESERVE_PCTS, [0, 20, 50]);
    }

    #[test]
    fn cell_roundtrip() {
        let cells = formal_cells();
        for c in &cells {
            assert_eq!(Cell::parse(&c.name()), *c);
        }
        assert_eq!(
            cells.iter().map(|c| c.name()).collect::<Vec<_>>(),
            vec!["L3_W16", "L3_W4", "L4_W16", "L4_W4"]
        );
    }
}
