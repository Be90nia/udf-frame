//! G18 缓存 Res 锚（GH #267 批次 A）：`SyncLruCache` 现状内存上界实测。
//!
//! 契约依据（不改 cache.rs，只实测现状）：
//! - cache.rs 模块头/`LruCore::with_seed` 注：「`cap` 是**淘汰上界**，不是
//!   预分配额度」+ 惰性增长「满载后仍收敛到同一上界」；构造期 `assert`
//!   钉 cap ∈ (0, u32::MAX-1]。
//! - D-251-1（defects.md:19）：读路径 `Eq`/`V::clone` 锁内 = 已裁决
//!   design-tradeoff（否决记录见 cache.rs「锁边界契约」节）。
//! - **#271 裁决链**（docs/audit/cache-lockout-design.md）：锁外化「契约层
//!   完全可行、性能层全臂负收益（19 臂 NEW 全慢）——不实施」，D-251-1 现状
//!   契约维持；重开触发条件见其 §8（不属本票）。本锚=现状契约的内存面实测。
//!
//! 口径：文件自带 live/peak 计数分配器（TLS 窗，形态照 `tests/alloc_anchors.rs`
//! ——同一测量纪律：只计窗内本线程，libtest 并发线程免疫污染）。锚=峰值
//! live 字节随（容量×值尺寸）梯度收敛于线性上界 `cap × (val + 160) + 64`，
//! 回收路径=排空释放 payload、整体 drop 归零。
//!
//! 结构开销界 160 B/条 的推导（cache.rs 私有 `Slot<K,V>` 的 u64/Vec<u8> 实例，
//! 64 位 target）：slot = Option<u64>(16) + Option<Vec<u8>>(24) + 3×u32 + u64
//! = 64 B；slots Vec 几何扩容 realloc 瞬时 ≤2× ⇒ 128 B；桶表
//! next_pow2(2×live)×u32 ≤ 16 B；free 列表 ≤8 B ⇒ 160 B/条 + 常数项。
//! 实现膨胀越界必红（回归锚），实现收紧仍绿（上界锚）。

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std_ext::cache::SyncLruCache;

thread_local! {
    // (窗开, live, peak)：const 初始化 TLS 无惰性分配、无析构注册，
    // 分配器内读取不递归进分配（alloc_anchors 同款）。
    static WINDOW: Cell<(bool, usize, usize)> = const { Cell::new((false, 0, 0)) };
}

fn note(grow: usize, shrink: usize) {
    WINDOW.with(|w| {
        let (on, live, peak) = w.get();
        if on {
            let live = live + grow - shrink;
            w.set((true, live, peak.max(live)));
        }
    })
}

struct LivePeak;

// SAFETY: 纯转发 System；窗内本线程记账 live/peak，窗外零状态。
unsafe impl GlobalAlloc for LivePeak {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = System.alloc(l);
        if !p.is_null() {
            note(l.size(), 0);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note(0, l.size());
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = System.realloc(p, l, n);
        if !q.is_null() {
            note(n, l.size());
        }
        q
    }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        let p = System.alloc_zeroed(l);
        if !p.is_null() {
            note(l.size(), 0);
        }
        p
    }
}

#[global_allocator]
static LIVE_PEAK: LivePeak = LivePeak;

/// 当前窗内 live 字节（窗未开=0）。
fn live_now() -> usize {
    WINDOW.with(|w| w.get().1)
}

/// 开窗执行 op，返回 (峰值, 关窗时 live)。窗内只计本线程。
fn with_window<T>(op: impl FnOnce() -> T) -> (usize, usize) {
    WINDOW.with(|w| w.set((true, 0, 0)));
    let out = op();
    let (live, peak) = WINDOW.with(|w| {
        let (_, live, peak) = w.get();
        w.set((false, live, peak));
        (live, peak)
    });
    let _ = &out;
    (peak, live)
}

/// 结构开销界（B/条）：见文件头推导；常数项 64 B 覆盖桶表/自由列小容量残差。
const PER_ENTRY_STRUCT_BOUND: usize = 160;
const STRUCT_CONST_BOUND: usize = 64;

/// 仪器自检：窗必须看见 alloc/alloc_zeroed/realloc 增量与 dealloc 回落——
/// 防「分配器没挂上/窗没开」的假绿（其余断言全是上界，仪器坏即盲）。
#[test]
fn allocator_window_tracks_live_and_peak() {
    let (peak, live_end) = with_window(|| {
        assert_eq!(live_now(), 0);
        let v = vec![7u8; 1000];
        assert!(live_now() >= 1000, "alloc 增量必须可见");
        let z = vec![0u8; 500];
        let mut g = v;
        g.reserve_exact(2000); // realloc 增量
        assert!(
            live_now() >= 1000 + 500,
            "realloc/alloc_zeroed 增量必须可见"
        );
        drop(z);
        drop(g);
    });
    assert!(peak >= 3500, "峰值须覆盖三路径增量，得 {peak}");
    assert_eq!(live_end, 0, "窗内生灭必须全额回落");
}

/// 梯度锚：峰值 live 随（cap×值尺寸）收敛于线性上界，且随 cap 单调。
/// 表打印（--nocapture）随回执存档。
#[test]
fn retained_peak_follows_capacity_value_gradient() {
    println!("== SyncLruCache 峰值 retained 梯度（fill=cap+64 churn，含淘汰在测）==");
    println!(" cap | val(B) | peak(B) | bound(B) | peak/bound | payload(B)");
    let mut prev_peak_4k = 0usize;
    for cap in [64usize, 256, 1024] {
        for val in [64usize, 4096] {
            let cache = SyncLruCache::<u64, Vec<u8>>::new(cap);
            let (peak, _) = with_window(|| {
                for i in 0..(cap as u64 + 64) {
                    cache.insert(i, vec![0u8; val]);
                }
                assert!(
                    cache.len() <= cache.capacity(),
                    "淘汰上界：len {} > cap {}",
                    cache.len(),
                    cache.capacity()
                );
            });
            let bound = cap * (val + PER_ENTRY_STRUCT_BOUND) + STRUCT_CONST_BOUND;
            assert!(
                peak <= bound,
                "峰值 {peak} 越契约上界 {bound}（cap={cap} val={val}）——结构开销回归"
            );
            println!(
                "{cap:>5} | {val:>6} | {peak:>7} | {bound:>8} | {:>9.2} | {}",
                peak as f64 / bound as f64,
                cap * val
            );
            if val == 4096 {
                assert!(peak > prev_peak_4k, "同值尺寸下峰值须随 cap 单调");
                prev_peak_4k = peak;
            }
        }
    }
}

/// 回收路径锚：满载→排空（payload 全额释放，结构驻留 ≤ 结构界）→drop 归零。
#[test]
fn recycle_path_releases_payload_then_whole_structure() {
    const CAP: usize = 1024;
    const VAL: usize = 512;
    let payload = CAP * VAL;

    let (peak, live_end) = with_window(|| {
        let cache = SyncLruCache::<u64, Vec<u8>>::new(CAP);
        for i in 0..CAP as u64 {
            cache.insert(i, vec![0u8; VAL]);
        }
        let after_fill = live_now();
        assert!(
            after_fill > payload,
            "满载 live 须含全部 payload，得 {after_fill}"
        );

        while cache.pop_lru().is_some() {}
        assert_eq!(cache.len(), 0);
        let after_drain = live_now();

        assert!(
            after_drain <= CAP * PER_ENTRY_STRUCT_BOUND + STRUCT_CONST_BOUND,
            "排空后结构驻留 {after_drain} 越界 {}（free/槽位/桶表收敛面）",
            CAP * PER_ENTRY_STRUCT_BOUND + STRUCT_CONST_BOUND
        );
        assert!(
            after_fill - after_drain >= payload * 4 / 5,
            "payload 释放不足：释放 {} < 0.8×{payload}",
            after_fill - after_drain
        );

        drop(cache);
        assert_eq!(live_now(), 0, "整体 drop 后窗内必须归零");
    });
    assert_eq!(live_end, 0);
    let _ = peak;
}
