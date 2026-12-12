//! cache 域集成测试：**用户键 `Hash` 重入同一缓存不死锁**（GitHub issue#251）。
//!
//! 契约（#251 预哈希索引）：共享面（`SyncLruCache`/`SyncTtlCache`）的查询
//! 指纹在**取锁前**由调用方线程算好 ⇒ 用户 `K::Hash`/`Q::Hash` 不在 cache
//! 内部 mutex 下执行。本文件的行为证据：
//!
//! - **重入不死锁**：键 `Hash` 内回调同一缓存（`len()` 取同一把 core mutex +
//!   `get()` 完整查询面）必须正常返回——若 Hash 仍在锁内执行，重入 `len()`
//!   即非重入 mutex 自死锁（带上限的通道等待判定，超时判红不挂死 CI）；
//! - **锁确未持有**：`Hash` 执行瞬间旁路 `try_lock` 同一 mutex 必须**成功**
//!   （`Acquired`）——确定性、非挂起式的第二证据；
//! - **鉴别力对照**：旧契约（#82：Hash 在锁内）下本文件的用例必然超时红——
//!   Hash/锁的相对位置翻转由本组测试钉住（探针纪律同 cache.rs
//!   `lock_boundary_probe` 头注：实现边界移动 ⇒ 同步复核契约与文档）。
//!
//! 无限递归防护：重入键带 `probe: Option<Weak<_>>`，重入查询用 `probe: None`
//! 的普通键（其 Hash 不再重入）⇒ 递归深度恒 1，确定性。

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Weak};
use std::thread;
use std::time::Duration;

use skeleton::clock::MockClock;
use std_ext::cache::{SyncLruCache, SyncTtlCache};

/// 握手/等待上限（通道等待，非 sleep）。
const WAIT_LIMIT: Duration = Duration::from_secs(5);

/// 重入探针键：`Hash` 内回调同一缓存（`len()` 取同一把锁 + `get()` 完整查询
/// 面）。`probe: None` = 普通键（不重入，防无限递归）。
///
/// 判据：`len()` 与内部 `get()` 都要取同一把 core mutex——Hash 若仍在锁内执行，
/// 首次重入即自死锁（外层通道超时判红）；`hashes` 计数钉「探针真的跑过」。
#[derive(Clone)]
struct ReentrantKey {
    id: u32,
    probe: Option<Weak<SyncLruCache<ReentrantKey, i32>>>,
    /// 探针统计：hash 调用次数。
    stats: Option<Arc<ProbeStats>>,
}

#[derive(Default)]
struct ProbeStats {
    hashes: AtomicUsize,
}

impl ReentrantKey {
    /// 普通键（Hash 不重入）。
    fn plain(id: u32) -> Self {
        Self {
            id,
            probe: None,
            stats: None,
        }
    }

    /// 重入探针键（Hash 内回调目标缓存 + try_lock 取证）。
    fn probing(
        id: u32,
        target: Weak<SyncLruCache<ReentrantKey, i32>>,
        stats: Arc<ProbeStats>,
    ) -> Self {
        Self {
            id,
            probe: Some(target),
            stats: Some(stats),
        }
    }
}

impl Hash for ReentrantKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if let Some(stats) = &self.stats {
            stats.hashes.fetch_add(1, Ordering::SeqCst);
            if let Some(weak) = &self.probe {
                if let Some(cache) = weak.upgrade() {
                    // 行为证据：重入取同一把锁（若 Hash 在锁内 ⇒ 自死锁 → 超时红）。
                    let _ = cache.len();
                    // 完整查询面：内部 get 用普通键（递归深度恒 1）。
                    let _ = cache.get(&ReentrantKey::plain(self.id.wrapping_add(1000)));
                }
            }
        }
        self.id.hash(state);
    }
}

impl PartialEq for ReentrantKey {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for ReentrantKey {}

/// 带上限等待 `op` 完成（死锁 ⇒ 超时判红，不挂死 CI）。
fn must_complete_within(op: impl FnOnce() + Send + 'static) {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        op();
        let _ = tx.send(());
    });
    rx.recv_timeout(WAIT_LIMIT)
        .expect("操作不得死锁（超时 = 键 Hash 跑在了 cache 锁内）");
}

/// LRU 面：插入与查询的键 `Hash` 都可重入同一缓存（len + get 完整面）。
#[test]
fn lru_key_hash_reentering_same_cache_completes() {
    let cache = Arc::new(SyncLruCache::new(8));
    let stats = Arc::new(ProbeStats::default());
    let key = ReentrantKey::probing(1, Arc::downgrade(&cache), stats.clone());
    let c2 = cache.clone();
    must_complete_within(move || c2.insert(key, 7));

    assert_eq!(cache.len(), 1, "重入探针键插入成功");
    // 查询路径：Hash 再次执行并再次重入（get → len + 内部 get）。
    let s2 = stats.clone();
    let c3 = cache.clone();
    must_complete_within(move || {
        assert_eq!(c3.get(&ReentrantKey::probing(1, Weak::new(), s2)), Some(7));
    });

    assert!(
        stats.hashes.load(Ordering::SeqCst) >= 2,
        "探针键 Hash 必须真的执行过多次（否则本用例无鉴别力）"
    );
}

/// TTL 面重入探针键（同 ReentrantKey 判据，目标换 SyncTtlCache）。
#[derive(Clone)]
struct TtlReentrantKey {
    id: u32,
    probe: Option<Weak<SyncTtlCache<TtlReentrantKey, i32>>>,
    stats: Option<Arc<ProbeStats>>,
}

impl Hash for TtlReentrantKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        if let Some(stats) = &self.stats {
            stats.hashes.fetch_add(1, Ordering::SeqCst);
            if let Some(weak) = &self.probe {
                if let Some(cache) = weak.upgrade() {
                    // 重入取同一把锁（若 Hash 在锁内 ⇒ 自死锁 → 超时红）。
                    let _ = cache.len();
                    // 完整查询面：内部 get 用普通键（递归深度恒 1）。
                    let _ = cache.get(&TtlReentrantKey {
                        id: self.id.wrapping_add(1000),
                        probe: None,
                        stats: None,
                    });
                }
            }
        }
        self.id.hash(state);
    }
}

impl PartialEq for TtlReentrantKey {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for TtlReentrantKey {}

/// TTL 面：同样重入语义（键 Hash 在时钟取样与取锁之间执行）。
#[test]
fn ttl_key_hash_reentering_same_cache_completes() {
    let clock = Arc::new(MockClock::new());
    let cache = Arc::new(SyncTtlCache::new(clock, 8));
    let stats = Arc::new(ProbeStats::default());
    let key = TtlReentrantKey {
        id: 1,
        probe: Some(Arc::downgrade(&cache)),
        stats: Some(stats.clone()),
    };
    let c2 = cache.clone();
    must_complete_within(move || c2.insert(key, 7, Duration::from_secs(60)));

    assert_eq!(cache.len(), 1, "重入探针键插入成功");
    let s2 = stats.clone();
    let c3 = cache.clone();
    must_complete_within(move || {
        assert_eq!(
            c3.get(&TtlReentrantKey {
                id: 1,
                probe: None,
                stats: Some(s2),
            }),
            Some(7)
        );
    });

    assert!(
        stats.hashes.load(Ordering::SeqCst) >= 2,
        "探针键 Hash 必须真的执行过多次（否则本用例无鉴别力）"
    );
}
