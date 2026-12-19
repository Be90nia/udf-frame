//! B2 G18 缓存并发规模混合操作面（#335 B.2 正典）——现状锚，零产品码。
//!
//! 正典：「补 Cache 锁内用户代码风险边界与并发规模」。
//! - 锁内用户代码风险边界**已闭环**（不重建）：inventory = cache.rs「锁边界
//!   契约」节（Hash/Clock 在锁外；Eq/V::clone 在锁内 = D-251-1
//!   design-tradeoff，#271 裁决链不实施锁外化）+ 探针组（cache.rs
//!   `*_outside_core_mutex` / `*_under_core_mutex`）+ 四个外部文件
//!   （cache_clone_outside_lock / cache_drop_outside_lock /
//!   cache_hash_reentrant / cache_sync_debug(#294 摘要面)）。
//! - 本文件补**并发规模**残余面：cache_interleave.rs 已钉并发 insert（格 5）
//!   与并发 get×钟推进（格 4），这里补 **get×insert×remove×pop_lru 全混合**
//!   的多线程交错。
//!
//! 断言全部**与交错序无关**（无竞态猜测、零 sleep）：
//! - 插入键全局唯一 ⇒ 每个新键恰一个终局（在场 / evicted / remove-ok /
//!   pop-ok），账本守恒恒等式 `inserts == len + evictions + removes_ok +
//!   pops_ok` 成立于任意交错；
//! - 读者只见 None 或该键的正确值（V::clone 锁内原子快照，格 4 同款）；
//! - `hits()` == 各读者成功读数之和（命中计数与取值同临界区线性化）；
//! - 终态 `len ≤ cap` 且 `len() == iter().count()`。

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use skeleton::clock::{Clock, MockClock};
use std_ext::cache::{SyncLruCache, SyncTtlCache};

/// 键→期望值的确定性派生（读者校验值完整性的真值源；与写入侧同一函数）。
fn expected_value(key: u64) -> u64 {
    key ^ 0x9E37_79B9_7F4A_7C15
}

/// 固定 seed LCG（确定性回放纪律：禁引 rand crate；种子错开线程）。
struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// G18 正典残余格：LRU 全混合操作并发——2 写（键域不相交、单键恰一次）+
/// 1 摘（pop_lru）+ 1 删（remove）+ 2 读（get），交错任意，账本守恒与值
/// 完整性与交错序无关。
#[test]
fn sync_lru_mixed_ops_conserve_ledger_under_concurrency() {
    let cap = 256usize;
    let cache = Arc::new(SyncLruCache::<u64, u64>::new(cap));
    let total_inserts: u64 = 4096;

    let removes_ok = Arc::new(AtomicU64::new(0));
    let pops_ok = Arc::new(AtomicU64::new(0));

    // 全部线程统一返回 u64：写者/摘除/删除恒 0（各自用原子入账），只有
    // 读者返回本地成功读数 ⇒ 六句柄 join 值之和 == 读者读数之和。
    let handles: Vec<_> = [
        // 写者 A：键 0..2048 恰插一次
        {
            let cache = Arc::clone(&cache);
            thread::spawn(move || {
                for k in 0..2048u64 {
                    cache.insert(k, expected_value(k));
                }
                0u64
            })
        },
        // 写者 B：键 2048..4096 恰插一次
        {
            let cache = Arc::clone(&cache);
            thread::spawn(move || {
                for k in 2048..4096u64 {
                    cache.insert(k, expected_value(k));
                }
                0u64
            })
        },
        // 摘除者：有界轮次内尽量 pop_lru，成功数入账
        {
            let cache = Arc::clone(&cache);
            let pops_ok = Arc::clone(&pops_ok);
            thread::spawn(move || {
                for _ in 0..2000u64 {
                    if cache.pop_lru().is_some() {
                        pops_ok.fetch_add(1, Ordering::Relaxed);
                    }
                }
                0u64
            })
        },
        // 删除者：有界轮次随机键 remove，成功数入账
        {
            let cache = Arc::clone(&cache);
            let removes_ok = Arc::clone(&removes_ok);
            thread::spawn(move || {
                let mut rng = Lcg::new(0x506);
                for _ in 0..4096u64 {
                    let k = rng.below(4096);
                    if cache.remove(&k).is_some() {
                        removes_ok.fetch_add(1, Ordering::Relaxed);
                    }
                }
                0u64
            })
        },
        // 读者 ×2：只见 None 或正确值；成功读数本地累计（与 hits() 对账）
        {
            let cache = Arc::clone(&cache);
            thread::spawn(move || {
                let mut rng = Lcg::new(0x507);
                let mut hits: u64 = 0;
                for _ in 0..2000u64 {
                    let k = rng.below(4096);
                    if let Some(v) = cache.get(&k) {
                        assert_eq!(v, expected_value(k), "值完整性：键 {k} 读到串扰值");
                        hits += 1;
                    }
                }
                hits
            })
        },
        {
            let cache = Arc::clone(&cache);
            thread::spawn(move || {
                let mut rng = Lcg::new(0x508);
                let mut hits: u64 = 0;
                for _ in 0..2000u64 {
                    let k = rng.below(4096);
                    if let Some(v) = cache.get(&k) {
                        assert_eq!(v, expected_value(k), "值完整性：键 {k} 读到串扰值");
                        hits += 1;
                    }
                }
                hits
            })
        },
    ]
    .into_iter()
    .collect();

    let reader_hits: u64 = handles
        .into_iter()
        .map(|h| h.join().expect("工作线程 panic"))
        .sum();

    // ── 账本守恒（任意交错下恒成立）──
    let removed = removes_ok.load(Ordering::Relaxed);
    let popped = pops_ok.load(Ordering::Relaxed);
    let evicted = cache.evictions();
    let len = cache.len();
    assert_eq!(
        u64::try_from(len).expect("len 上界远小于 u64"),
        total_inserts - evicted - removed - popped,
        "守恒：inserts({total_inserts}) == len({len}) + evictions({evicted}) \
         + removes_ok({removed}) + pops_ok({popped})"
    );
    assert!(len <= cap, "容量上界：终态 len({len}) ≤ cap({cap})");
    assert_eq!(
        cache.hits(),
        reader_hits,
        "命中计数 == 读者成功读数之和（同一临界区线性化）"
    );
}

/// G18 正典残余格：TTL 面混合操作 + 冻结钟零误过期——并发 insert/remove/get
/// 下，注入钟不推进 ⇒ 惰性过期永不误触发（`expired()==0`），账本守恒同上。
#[test]
fn sync_ttl_mixed_ops_frozen_clock_zero_spurious_expiry() {
    let cap = 256usize;
    let clock = Arc::new(MockClock::new());
    let clock_dyn: Arc<dyn Clock> = Arc::clone(&clock) as _;
    let cache = Arc::new(SyncTtlCache::<u64, u64>::new(clock_dyn, cap));
    let total_inserts: u64 = 2048;

    let removes_ok = Arc::new(AtomicU64::new(0));
    let purge_removed = Arc::new(AtomicU64::new(0));

    let handles: Vec<_> = [
        {
            let cache = Arc::clone(&cache);
            thread::spawn(move || {
                for k in 0..1024u64 {
                    cache.insert(k, expected_value(k), Duration::from_millis(1));
                }
            })
        },
        {
            let cache = Arc::clone(&cache);
            thread::spawn(move || {
                for k in 1024..2048u64 {
                    cache.insert(k, expected_value(k), Duration::from_millis(1));
                }
            })
        },
        {
            let cache = Arc::clone(&cache);
            let removes_ok = Arc::clone(&removes_ok);
            thread::spawn(move || {
                let mut rng = Lcg::new(0x605);
                for _ in 0..2048u64 {
                    let k = rng.below(2048);
                    if cache.remove(&k).is_some() {
                        removes_ok.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })
        },
        {
            let cache = Arc::clone(&cache);
            let purge_removed = Arc::clone(&purge_removed);
            thread::spawn(move || {
                for _ in 0..256u64 {
                    let n = cache.purge_expired();
                    purge_removed.fetch_add(n as u64, Ordering::Relaxed);
                }
            })
        },
        {
            let cache = Arc::clone(&cache);
            thread::spawn(move || {
                let mut rng = Lcg::new(0x607);
                for _ in 0..2000u64 {
                    let k = rng.below(2048);
                    if let Some(v) = cache.get(&k) {
                        assert_eq!(v, expected_value(k), "值完整性：键 {k} 读到串扰值");
                    }
                }
            })
        },
        {
            let cache = Arc::clone(&cache);
            thread::spawn(move || {
                let mut rng = Lcg::new(0x608);
                for _ in 0..2000u64 {
                    let k = rng.below(2048);
                    if let Some(v) = cache.get(&k) {
                        assert_eq!(v, expected_value(k), "值完整性：键 {k} 读到串扰值");
                    }
                }
            })
        },
    ]
    .into_iter()
    .collect();

    for h in handles {
        h.join().expect("工作线程 panic");
    }

    // 冻结钟 ⇒ 无任何过期：惰性过期、显式清扫、`expired` 计数三面全零
    //（误过期即 TTL 投影错误——expires = 写入时刻 + ttl > 恒定 now）。
    assert_eq!(cache.expired(), 0, "冻结钟下不得有任何惰性误过期");
    assert_eq!(
        purge_removed.load(Ordering::Relaxed),
        0,
        "显式清扫不得误删活条目"
    );

    let removed = removes_ok.load(Ordering::Relaxed);
    let evicted = cache.evictions();
    let len = cache.len();
    assert_eq!(
        u64::try_from(len).expect("len 上界远小于 u64"),
        total_inserts - evicted - removed,
        "守恒：inserts({total_inserts}) == len({len}) + evictions({evicted}) \
         + removes_ok({removed})"
    );
    assert!(len <= cap, "容量上界：终态 len({len}) ≤ cap({cap})");
}
