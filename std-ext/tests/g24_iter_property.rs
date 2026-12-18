//! G24 整改（GH #300）：size_hint 全状态 property（固定 seed、任意消费前缀后
//! 夹逼）、minmax 比较数计数探针、mutation 判别语义测试与 panic 传播面。
//!
//! 契约依据：G24 DAR §3（D1 比较数契约 / D3 property / D5 panic 语义）与票面
//! 验收矩阵。property harness 用固定 seed LCG（零依赖纪律：不引 rand）。

use std::cmp::Ordering;
use std_ext::iter::{
    EitherOrBoth, MinMaxResult, dedup, dedup_by, interleave, minmax, process_results, zip_longest,
};

// ── 固定 seed 随机源（零依赖 property harness）──

struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next_u64() % n }
    }
}

/// 随机向量：长度/内容/重复密度受控（小字母表 + 密度控制制造相邻重复）。
fn gen_vec(rng: &mut Lcg, max_len: u64, density_permille: u64) -> Vec<i32> {
    let len = rng.below(max_len + 1) as usize;
    let mut v = Vec::with_capacity(len);
    for _ in 0..len {
        let x = if !v.is_empty() && rng.below(1000) < density_permille {
            *v.last().unwrap()
        } else {
            rng.below(8) as i32 - 2
        };
        v.push(x);
    }
    v
}

// ── 独立参考实现（mutation 判别的对照面）──

fn ref_zip_longest(a: &[i32], b: &[i32]) -> Vec<EitherOrBoth<i32, i32>> {
    let mut out = Vec::new();
    for i in 0..a.len().max(b.len()) {
        match (a.get(i), b.get(i)) {
            (Some(x), Some(y)) => out.push(EitherOrBoth::Both(*x, *y)),
            (Some(x), None) => out.push(EitherOrBoth::Left(*x)),
            (None, Some(y)) => out.push(EitherOrBoth::Right(*y)),
            (None, None) => unreachable!("循环上界保证"),
        }
    }
    out
}

fn ref_interleave(a: &[i32], b: &[i32]) -> Vec<i32> {
    let mut out = Vec::new();
    for i in 0..a.len().max(b.len()) {
        if i < a.len() {
            out.push(a[i]);
        }
        if i < b.len() {
            out.push(b[i]);
        }
    }
    out
}

fn ref_dedup(a: &[i32]) -> Vec<i32> {
    let mut out: Vec<i32> = Vec::new();
    for &x in a {
        if out.last() != Some(&x) {
            out.push(x);
        }
    }
    out
}

fn check_bound(adapter: &str, k: usize, lo: usize, hi: Option<usize>, remaining: usize) {
    assert!(
        lo <= remaining,
        "{adapter} k={k}: lower {lo} > 剩余 {remaining}（lower 撒谎）"
    );
    if let Some(u) = hi {
        assert!(
            remaining <= u,
            "{adapter} k={k}: 剩余 {remaining} > upper {u}（upper 撒谎）"
        );
    }
}

// ── size_hint property（G24-D3）──

#[test]
fn size_hint_property_random_prefix_sweep() {
    let mut rng = Lcg::new(0x2026_1217);
    for _ in 0..40 {
        let da = rng.below(1000);
        let a = gen_vec(&mut rng, 20, da);
        let db = rng.below(1000);
        let b = gen_vec(&mut rng, 20, db);
        let (la, lb) = (a.len(), b.len());

        // ── ZipLongest：夹逼 + 双 ExactSize len 精确 + 内容对照 + fold==next ──
        let total = la.max(lb);
        let reference = ref_zip_longest(&a, &b);
        assert_eq!(
            zip_longest(a.clone(), b.clone()).collect::<Vec<_>>(),
            reference
        );
        for k in [0, total / 2, total] {
            let mut it = zip_longest(a.clone(), b.clone());
            for _ in 0..k {
                it.next();
            }
            assert_eq!(it.len(), total - k, "ZipLongest len 剩余精确 k={k}");
            let (lo, hi) = it.size_hint();
            let remaining = it.collect::<Vec<_>>().len();
            assert_eq!(remaining, total - k);
            check_bound("zip_longest", k, lo, hi, remaining);
        }
        let via_fold = zip_longest(a.clone(), b.clone()).fold(Vec::new(), |mut acc, x| {
            acc.push(x);
            acc
        });
        assert_eq!(via_fold, reference, "zip_longest fold==next");

        // ── Interleave：长者尾部追加面 + 夹逼 ──
        let total = la + lb;
        let reference = ref_interleave(&a, &b);
        assert_eq!(
            interleave(a.clone(), b.clone()).collect::<Vec<_>>(),
            reference
        );
        for k in [0, total / 2, total] {
            let mut it = interleave(a.clone(), b.clone());
            for _ in 0..k {
                it.next();
            }
            let (lo, hi) = it.size_hint();
            let remaining = it.collect::<Vec<i32>>().len();
            assert_eq!(remaining, total - k);
            check_bound("interleave", k, lo, hi, remaining);
        }
        let via_fold = interleave(a.clone(), b.clone()).fold(Vec::new(), |mut acc, x| {
            acc.push(x);
            acc
        });
        assert_eq!(via_fold, reference, "interleave fold==next");

        // ── DedupBy：三态（未开始/held/fused）全前缀夹逼 ──
        let reference = ref_dedup(&a);
        let out_len = reference.len();
        assert_eq!(dedup(a.clone()).collect::<Vec<_>>(), reference);
        for k in [0, out_len / 2, out_len] {
            let mut it = dedup(a.clone());
            for _ in 0..k {
                it.next();
            }
            let (lo, hi) = it.size_hint();
            let remaining = it.collect::<Vec<i32>>().len();
            assert_eq!(remaining, out_len - k);
            check_bound("dedup", k, lo, hi, remaining);
        }
        let via_fold = dedup(a.clone()).fold(Vec::new(), |mut acc, x| {
            acc.push(x);
            acc
        });
        assert_eq!(via_fold, reference, "dedup fold==next");
    }
}

/// Interleave 上界 checked 加溢出必须归 None（hint_add 契约；饱和即撒谎）。
#[test]
fn interleave_size_hint_upper_overflow_is_none_not_saturated() {
    struct HugeHint;
    impl Iterator for HugeHint {
        type Item = i32;
        fn next(&mut self) -> Option<i32> {
            None
        }
        fn size_hint(&self) -> (usize, Option<usize>) {
            (usize::MAX, Some(usize::MAX))
        }
    }
    let it = interleave(HugeHint, HugeHint);
    let (lo, hi) = it.size_hint();
    assert_eq!(lo, usize::MAX, "lower saturating 加不 panic");
    assert_eq!(hi, None, "checked 加溢出必须归 None");
}

/// ZipLongest 上界取 max：一侧未知则整体未知；lower = max 两侧 lower。
#[test]
fn zip_longest_unknown_upper_propagates_and_max_lower() {
    struct UnknownUpper;
    impl Iterator for UnknownUpper {
        type Item = i32;
        fn next(&mut self) -> Option<i32> {
            None
        }
        fn size_hint(&self) -> (usize, Option<usize>) {
            (1, None)
        }
    }
    let zl = zip_longest(UnknownUpper, [1, 2, 3]);
    assert_eq!(
        zl.size_hint(),
        (3, None),
        "lower=max(1,3)=3；一侧未知整体未知"
    );
}

// ── ProcessResults：Err 终态 size_hint 精确归零（G24-D1）+ 位置 property ──

#[test]
fn process_results_hint_property_err_positions() {
    let mut rng = Lcg::new(0xE24_0001);
    for _ in 0..64 {
        let n_ok = rng.below(9) as usize;
        // Err 在第 e 个 Ok 之后（0..=n_ok）；约 1/5 全 Ok
        let has_err = rng.below(5) != 0;
        let e = rng.below(n_ok as u64 + 1) as usize;
        let mut data: Vec<Result<i32, &str>> = Vec::new();
        for i in 0..n_ok {
            data.push(Ok(i as i32));
            if has_err && i == e {
                data.push(Err("boom"));
            }
        }
        if has_err && e == n_ok {
            data.push(Err("boom"));
        }
        let src_len = data.len();

        // 全量面：collect/fold 同口径
        let expect_oks: Vec<i32> = (0..n_ok).map(|i| i as i32).collect();
        let via_collect: Result<Vec<i32>, &str> = process_results(data.clone(), |it| it.collect());
        let via_fold: Result<Vec<i32>, &str> = process_results(data.clone(), |it| {
            it.fold(Vec::new(), |mut acc, x| {
                acc.push(x);
                acc
            })
        });
        assert_eq!(via_collect, via_fold, "collect==fold");
        if has_err {
            assert_eq!(via_collect, Err("boom"));
        } else {
            assert_eq!(via_collect, Ok(expect_oks));
        }

        // 前缀面：撞 Err 前上界=底源剩余（Vec 精确）；撞后必须精确 (0, Some(0))。
        // Err 前的 Ok 数：内联位是 e+1（Err 紧跟 Ok(e)）；e==n_ok 时 Err 追加
        // 在全部 Ok 之后 = n_ok。
        let ok_before = if e == n_ok { n_ok } else { e + 1 };
        // 可达 Ok 总量 = Err 前的 Ok 数（首 Err 短路后，Err 之后的 Ok 永不可达）
        let collectable = if has_err { ok_before } else { n_ok };
        for k in 0..=src_len {
            let terminal = has_err && k > ok_before;
            let expect_remaining = collectable - k.min(collectable);
            let _ = process_results(data.clone(), |mut it| {
                for _ in 0..k {
                    it.next();
                }
                let hint = it.size_hint();
                let remaining = it.collect::<Vec<i32>>().len();
                if terminal {
                    assert_eq!(hint, (0, Some(0)), "Err 终态 k={k} 必须精确归零（G24-D1）");
                } else {
                    assert_eq!(hint, (0, Some(src_len - k)), "Err 前 upper=底源剩余 k={k}");
                }
                assert_eq!(remaining, expect_remaining, "k={k}");
                0usize
            });
        }
    }
}

// ── minmax 比较数计数探针（G24-D2）──

thread_local! {
    static CMP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Probe {
    v: i32,
    id: usize,
}

impl Probe {
    fn new(v: i32, id: usize) -> Self {
        Self { v, id }
    }
}

// `<`/`>=` 走 PartialOrd 默认转发 → 全部经由本 cmp 计数（std 推荐形状）。
impl Ord for Probe {
    fn cmp(&self, other: &Self) -> Ordering {
        CMP.with(|c| c.set(c.get() + 1));
        self.v.cmp(&other.v)
    }
}

impl PartialOrd for Probe {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn count_of<T>(op: impl FnOnce() -> T) -> usize {
    CMP.with(|c| c.set(0));
    let _ = op();
    CMP.with(|c| c.get())
}

#[test]
fn minmax_comparison_count_matches_contract() {
    // n=0/1：0 次
    assert_eq!(count_of(|| minmax(Vec::<Probe>::new())), 0);
    assert_eq!(count_of(|| minmax([Probe::new(7, 0)])), 0);
    // n=2：首对恰 1 次
    assert_eq!(
        count_of(|| minmax([Probe::new(2, 0), Probe::new(1, 1)])),
        1,
        "首对只互比 1 次（旧文档「2 元素 3 比较」错误）"
    );
    // n≥3：偶数恰 1+3·((n-2)/2)（完整 pair 内 3 次比较无条件求值）；奇数落在
    // 1+3·((n-3)/2)+1..=2（末尾落单先 min 后 max，胜 min 即止）
    for n in 3..=32usize {
        let data: Vec<Probe> = (0..n)
            .map(|i| Probe::new(((i * 7) % 23) as i32, i))
            .collect();
        let bound = if n % 2 == 0 {
            1 + 3 * ((n - 2) / 2)
        } else {
            1 + 3 * ((n - 3) / 2) + 2
        };
        let got = count_of(move || minmax(data));
        assert!(got <= bound, "n={n} 比较数 {got} 超契约上界 {bound}");
        if n % 2 == 0 {
            assert_eq!(got, 1 + 3 * ((n - 2) / 2), "n={n} 完整 pair 恰 3 次/对");
        } else {
            assert!(
                got > 3 * ((n - 3) / 2) + 1,
                "n={n} 落单元素至少 1 次挑战比较"
            );
        }
    }
}

#[test]
fn minmax_tie_min_first_max_last_with_duplicate_min_and_max() {
    // min=1 首现 id0（同值 id2 不得替换）；max=3 末现 id5（同值 id1/id4 不得保留）
    let data = [
        Probe::new(1, 0),
        Probe::new(3, 1),
        Probe::new(1, 2),
        Probe::new(2, 3),
        Probe::new(3, 4),
        Probe::new(3, 5),
    ];
    assert_eq!(
        minmax(data),
        MinMaxResult::MinMax(Probe::new(1, 0), Probe::new(3, 5))
    );
}

// ── mutation 判别补充：dedup 保首现（id 载体，值断言不可见的 mutant）──

#[test]
fn dedup_keeps_first_occurrence_not_last() {
    let data = [(1usize, 0usize), (1, 1), (2, 2), (1, 3)];
    let got: Vec<usize> = dedup_by(data, |p: &(usize, usize), c: &(usize, usize)| p.0 == c.0)
        .map(|(_, id)| id)
        .collect();
    assert_eq!(got, [0, 2, 3], "保首现（id0 非 id1）");
}

// ── panic 传播面（G24-D5：组合子不收容用户 Ord/predicate/processor panic）──

struct PanicOrd(i32);

impl Eq for PanicOrd {}

impl PartialEq for PanicOrd {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Ord for PanicOrd {
    fn cmp(&self, _other: &Self) -> Ordering {
        panic!("user ord panic")
    }
}

impl PartialOrd for PanicOrd {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[test]
#[should_panic(expected = "user ord panic")]
fn minmax_user_ord_panic_propagates() {
    let _ = minmax([PanicOrd(2), PanicOrd(1)]);
}

#[test]
#[should_panic(expected = "predicate panic")]
fn dedup_by_predicate_panic_propagates() {
    let got: Vec<i32> = dedup_by([1, 2], |_: &i32, _: &i32| panic!("predicate panic")).collect();
    let _ = got;
}

struct PanicSource;

impl Iterator for PanicSource {
    type Item = Result<i32, &'static str>;
    fn next(&mut self) -> Option<Self::Item> {
        panic!("source panic")
    }
}

#[test]
#[should_panic(expected = "source panic")]
fn process_results_source_panic_propagates() {
    let _ = process_results(PanicSource, |it| it.count());
}

#[test]
#[should_panic(expected = "processor panic")]
fn process_results_processor_panic_propagates() {
    let data = [Ok::<i32, &str>(1), Ok(2)];
    let _ = process_results(data, |_it| panic!("processor panic"));
}
