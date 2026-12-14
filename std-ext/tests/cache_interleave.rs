//! G18 缓存交错矩阵（GH #267 批次 B）：TTL expire-vs-get/evict、并发 insert
//! ——**现状锚**：只钉当前行为，不改产品码。TTL 边界与满插双界交互用
//! [`MockClock`] 显式推进（零 sleep、逐毫秒确定性）；并发面用固定工作量线程
//! + 计数 Integrity 断言（值完整性/账本守恒与交错序无关，无竞态猜测）。
//!
//! 五格：
//! 1. TTL 到期边界（expires <= now 含等号）：get 触碰即回收 + `expired` 计数
//!    fail-visible；
//! 2. 覆盖重置计时（expire-after-write 逐键投影）；
//! 3. 满插双界交互两臂：先清过期腾位（活条目不被僵尸挤出）／清不动再逐 LRU 尾；
//! 4. 共享 TTL 面并发 get × 时钟推进竞窗：读者只见完整值，终态后全 None；
//! 5. 共享 LRU 面并发 insert：容量上界精确、淘汰账本守恒、同键覆盖不淘汰
//!    且终值必属写入集（线性化最后写者胜）。

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use skeleton::clock::MockClock;
use std_ext::cache::{SyncLruCache, SyncTtlCache, TtlCache};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// 格 1：TTL 到期边界——`expires <= now` 含等号；get 触碰即回收并计入
/// `expired`（过期不是静默 None，fail-visible）。
#[test]
fn ttl_expiry_boundary_get_reclaims_and_counts() {
    let clock = Arc::new(MockClock::new());
    let mut cache = TtlCache::new(clock.clone(), 4);
    let k = "k".to_string();
    cache.insert(k.clone(), 41u64, ms(100));

    clock.advance(ms(99));
    assert_eq!(cache.get(&k), Some(&41), "deadline 前一刻仍活");
    assert_eq!(cache.len(), 1);

    clock.advance(ms(1)); // now == expires：含等号到期
    assert_eq!(cache.get(&k), None, "expires <= now 即到期（含等号边界）");
    assert_eq!(cache.expired(), 1, "惰性回收显式计数");
    assert!(!cache.contains(&k), "触碰即回收（物理面同步回收）");
    assert!(cache.is_empty());
    assert_eq!(cache.len(), 0);
}

/// 格 2：覆盖同键 = 更新值 + 重置计时（expire-after-write 逐键投影）。
#[test]
fn ttl_overwrite_resets_countdown() {
    let clock = Arc::new(MockClock::new());
    let mut cache = TtlCache::new(clock.clone(), 4);
    let k = "k".to_string();
    cache.insert(k.clone(), 1u64, ms(100));

    clock.advance(ms(60));
    cache.insert(k.clone(), 2u64, ms(100)); // 从此刻重新计 100ms
    clock.advance(ms(60)); // 原条目此刻已过期（100ms 早已越过）
    assert_eq!(
        cache.get(&k),
        Some(&2),
        "覆盖重置计时：原 deadline 不再约束新条目"
    );
    clock.advance(ms(45)); // 新 deadline（160ms）已越过
    assert_eq!(cache.get(&k), None);
    assert_eq!(cache.expired(), 1, "只有重置后的那次到期被回收计数");
}

/// 格 3：满插双界交互两臂——先清过期腾位（活条目不被僵尸挤出）；清不动
/// 再逐 LRU 尾。
#[test]
fn full_insert_prefers_expired_purge_over_lru_tail() {
    // 臂 A：满插时存在过期条目 ⇒ 先清它，活条目不被挤出（Guava maintenance
    // 语义的确定性化；若实现退化为只逐 LRU 尾，臂 A 的 A 存活断言即红）。
    let clock = Arc::new(MockClock::new());
    let mut cache = TtlCache::new(clock.clone(), 2);
    cache.insert("a".to_string(), 1u64, Duration::from_secs(10_000));
    cache.insert("b".to_string(), 2u64, ms(100));
    clock.advance(ms(200)); // b 已成僵尸（惰性：仍占容）
    assert_eq!(cache.len(), 2, "惰性语义：僵尸占容至回收点");

    cache.insert("c".to_string(), 3u64, Duration::from_secs(10_000));
    assert_eq!(cache.expired(), 1, "满插先清过期（b 被清扫计数）");
    assert_eq!(cache.len(), 2);
    let a = "a".to_string();
    let c = "c".to_string();
    assert_eq!(cache.get(&a), Some(&1), "活条目不被僵尸挤出（purge-first）");
    assert_eq!(cache.get(&c), Some(&3));
    assert!(!cache.contains(&"b".to_string()));

    // 臂 B：清不动（无过期）⇒ 逐 LRU 尾；get 触碰刷新 recency。
    let clock = Arc::new(MockClock::new());
    let mut cache = TtlCache::new(clock.clone(), 2);
    cache.insert("a".to_string(), 1u64, Duration::from_secs(10_000));
    cache.insert("b".to_string(), 2u64, Duration::from_secs(10_000));
    assert_eq!(cache.get(&a), Some(&1), "touch a ⇒ 尾变 b");
    cache.insert("c".to_string(), 3u64, Duration::from_secs(10_000));
    assert_eq!(cache.expired(), 0, "无过期可清：零僵尸清扫");
    assert_eq!(cache.get(&c), Some(&3));
    assert!(!cache.contains(&"b".to_string()), "LRU 尾被逐出");
}

/// 格 4：共享 TTL 面并发 get × 时钟推进竞窗（现状锚）——读者只见完整值
/// （`V::clone` 锁内原子快照）；deadline 越过后一切新鲜取样全 None，
/// 惰性回收计数 ≥ 1。断言与交错序无关（无竞态猜测）。
#[test]
fn sync_ttl_concurrent_get_racing_clock_advance_sees_whole_values() {
    let clock = Arc::new(MockClock::new());
    let cache = Arc::new(SyncTtlCache::new(clock.clone(), 8));
    let k = "k".to_string();
    cache.insert(k.clone(), (42u64, 42u64), ms(200));

    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let torn = Arc::new(AtomicU64::new(0));
    let reads = Arc::new(AtomicU64::new(0));
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let cache = Arc::clone(&cache);
            let k = k.clone();
            let stop = Arc::clone(&stop);
            let torn = Arc::clone(&torn);
            let reads = Arc::clone(&reads);
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    // 现状锚：Some 必是完整值（元组两半一致 = 锁内 clone 原子性）；
                    // None 在任何时刻都合法（时钟推进后/惰性回收竞窗）。
                    if let Some(v) = cache.get(&k) {
                        if v.0 != v.1 || v.0 != 42 {
                            torn.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    reads.fetch_add(1, Ordering::SeqCst);
                    if reads.load(Ordering::SeqCst) >= 200_000 {
                        break; // 防失控上限
                    }
                }
            })
        })
        .collect();

    // 会合：读者已进入读循环后再推进时钟（确定性起点），越界即停。
    let start = Instant::now();
    while reads.load(Ordering::SeqCst) == 0 {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "readers never ran"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    clock.advance(ms(400));
    stop.store(true, Ordering::SeqCst);
    for r in readers {
        r.join().expect("reader must not panic");
    }
    assert_eq!(torn.load(Ordering::SeqCst), 0, "并发读只见完整值（无撕裂）");

    // 终态锚：deadline 已过 ⇒ 一切新鲜取样全 None；惰性回收显式计数。
    for _ in 0..4 {
        assert_eq!(cache.get(&k), None, "过期后 get 恒 None");
    }
    assert!(
        cache.expired() >= 1,
        "过期回收 fail-visible（≥1 次显式计数）"
    );
    assert_eq!(cache.len(), 0);
}

/// 格 5：共享 LRU 面并发 insert（现状锚）——容量上界精确、淘汰账本守恒
/// （evictions == 总插入 − 终态条数）、键值无串扰；同键并发覆盖不淘汰，
/// 终值必属写入集（线性化最后写者胜）。
#[test]
fn sync_lru_concurrent_insert_respects_capacity_and_overwrite_wins() {
    // 臂 A：4 线程 × 250 个互异键，cap 300 ⇒ 恰剩 300、淘汰恰 700。
    let cache = Arc::new(SyncLruCache::<u64, u64>::new(300));
    const THREADS: u64 = 4;
    const PER: u64 = 250;
    let writers: Vec<_> = (0..THREADS)
        .map(|t| {
            let cache = Arc::clone(&cache);
            std::thread::spawn(move || {
                for j in 0..PER {
                    let key = t * 10_000 + j;
                    cache.insert(key, key * 3);
                }
            })
        })
        .collect();
    for w in writers {
        w.join().expect("writer must not panic");
    }
    let total = THREADS * PER;
    assert_eq!(cache.len(), 300, "容量上界精确（互异键 + 上界 < 总插入）");
    assert_eq!(
        cache.evictions(),
        total - 300,
        "淘汰账本守恒：逐尾次数 = 总插入 − 终态条数"
    );
    for t in 0..THREADS {
        for j in 0..PER {
            let key = t * 10_000 + j;
            if let Some(v) = cache.get(&key) {
                assert_eq!(v, key * 3, "键值无串扰（存活键必持自有值）");
            }
        }
    }

    // 臂 B：同键覆盖风暴——len 恒 1、零容量淘汰、终值 ∈ 写入集。
    let cache = Arc::new(SyncLruCache::<u64, u64>::new(4));
    let written: Arc<std::sync::Mutex<HashSet<u64>>> =
        Arc::new(std::sync::Mutex::new(HashSet::new()));
    let writers: Vec<_> = (0..THREADS)
        .map(|t| {
            let cache = Arc::clone(&cache);
            let written = Arc::clone(&written);
            std::thread::spawn(move || {
                for j in 0..200 {
                    let v = t * 1_000 + j;
                    cache.insert(7, v);
                    written.lock().unwrap().insert(v);
                }
            })
        })
        .collect();
    for w in writers {
        w.join().expect("writer must not panic");
    }
    assert_eq!(cache.len(), 1, "覆盖风暴后单键单槽");
    assert_eq!(cache.evictions(), 0, "覆盖路径不触发容量淘汰");
    let final_v = cache.get(&7).expect("终值必在");
    assert!(
        written.lock().unwrap().contains(&final_v),
        "终值必属写入集（线性化最后写者胜，无凭空值）"
    );
    assert!(cache.hits() >= 1, "get 命中计数");
}
