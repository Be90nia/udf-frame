//! cache 域集成测试：**任何路径不调用户 `K::clone`**（GitHub issue#251）。
//!
//! 契约演变（#251 维护者拍板）：共享面（`SyncLruCache`/`SyncTtlCache`）的
//! 索引自 #251 起为预哈希指纹索引（2 的幂桶表 + 槽内 `h64`/桶链），map
//! 不再存键副本 ⇒ arena 槽持有唯一键所有权，**插入/覆盖/删除任何路径都不调
//! `K::clone`**。这是 issue#80「`K::clone` 在锁外」目标的更强形式：不存在
//! 可重入/可 panic 的克隆路径（此前 #80 只把它移出锁；#82/#83 探针钉住键
//! `Hash`/`Eq`/值 `Clone` 的锁边界）。`K: Clone` bound 保留（移除属 API 放宽，
//! 留待破坏性窗口，rustdoc 已如实声明）。
//!
//! 断言口径（禁 sleep，全部确定性）：
//! - **零克隆**：新键插入与已有键覆盖的 `K::clone` 计数恒 0（克隆计数器钉死）；
//! - **插入语义不变**：覆盖更新值 + touch 不新增条目；新键插入可读；
//! - **并发首插同键**：两线程并发首次插入同一键 ⇒ 只剩一条记录，未被采用的
//!   候选键**锁外**析构（析构回调重入 cache ⇒ 锁内析构即死锁；析构边界归
//!   issue#71，本文件只核计数与线性化结果自洽）。
//!
//! 历史注（issue#80 → #251）：本文件前身钉住「clone 在锁外发生一次」的两阶段
//! 插入行为；#251 索引化后 clone 路径消失，旧断言（clone 恰好一次/克隆内重入/
//! 克隆 panic 序）随实现边界退役——探针纪律同 cache.rs `lock_boundary_probe`
//! 头注：实现边界移动 ⇒ 同步复核契约与文档。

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

/// 探针计数（克隆次数 / 析构次数）。
#[derive(Default)]
struct ProbeState {
    clones: AtomicUsize,
    drops: AtomicUsize,
}

/// 克隆探针键：`Clone` 手动实现（计次——#251 契约：恒 0），`id` 参与 Eq/Hash
///（身份）。`on_drop` 在析构时执行（锁外析构探针，并发首插用）。
struct CloneProbe {
    id: u32,
    state: Arc<ProbeState>,
    on_drop: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl CloneProbe {
    /// 与外部共享计数状态的探针（测试侧据此读克隆/析构次数）。
    fn with_state(id: u32, state: Arc<ProbeState>) -> Self {
        Self {
            id,
            state,
            on_drop: None,
        }
    }

    /// 挂析构回调（锁外析构探针）。
    fn with_on_drop(mut self, f: impl Fn() + Send + Sync + 'static) -> Self {
        self.on_drop = Some(Arc::new(f));
        self
    }
}

impl Clone for CloneProbe {
    fn clone(&self) -> Self {
        self.state.clones.fetch_add(1, Ordering::SeqCst);
        Self {
            id: self.id,
            state: self.state.clone(),
            on_drop: self.on_drop.clone(),
        }
    }
}

impl Drop for CloneProbe {
    fn drop(&mut self) {
        self.state.drops.fetch_add(1, Ordering::SeqCst);
        if let Some(cb) = &self.on_drop {
            cb();
        }
    }
}

impl PartialEq for CloneProbe {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for CloneProbe {}

impl Hash for CloneProbe {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

// ═══ 零克隆：任何插入路径不调 `K::clone` ═══

/// 新键插入与已有键覆盖都不调 `K::clone`（#251：克隆路径结构性消失）。
#[test]
fn lru_insert_never_clones_key() {
    let cache = SyncLruCache::new(4);
    let state = Arc::new(ProbeState::default());
    cache.insert(CloneProbe::with_state(1, state.clone()), 1);
    assert_eq!(
        state.clones.load(Ordering::SeqCst),
        0,
        "新键插入不得调 K::clone（#251：map 无键副本，arena 持唯一所有权）"
    );
    cache.insert(CloneProbe::with_state(1, state.clone()), 2);
    assert_eq!(
        state.clones.load(Ordering::SeqCst),
        0,
        "覆盖已有键不得调 K::clone"
    );
    assert_eq!(cache.len(), 1, "覆盖不新增条目");
    assert_eq!(
        cache.get(&CloneProbe::with_state(1, state.clone())),
        Some(2),
        "覆盖后值更新"
    );
    assert_eq!(
        state.clones.load(Ordering::SeqCst),
        0,
        "get（指纹查询）也不得调 K::clone"
    );
}

/// TTL 面同样零克隆（新键 + 覆盖重置计时）。
#[test]
fn ttl_insert_never_clones_key() {
    let clock = Arc::new(MockClock::new());
    let cache = SyncTtlCache::new(clock, 4);
    let state = Arc::new(ProbeState::default());
    cache.insert(
        CloneProbe::with_state(1, state.clone()),
        1,
        Duration::from_secs(60),
    );
    assert_eq!(
        state.clones.load(Ordering::SeqCst),
        0,
        "新键插入不得调 K::clone（#251）"
    );
    cache.insert(
        CloneProbe::with_state(1, state.clone()),
        2,
        Duration::from_secs(60),
    );
    assert_eq!(
        state.clones.load(Ordering::SeqCst),
        0,
        "覆盖已有键不得调 K::clone"
    );
    assert_eq!(cache.len(), 1, "覆盖不新增条目");
    assert_eq!(
        cache.get(&CloneProbe::with_state(1, state.clone())),
        Some(2),
        "覆盖后值更新"
    );
}

// ═══ 并发首插同键：一条记录 + 未采用的候选键锁外析构 ═══

/// 两线程并发首次插入同一键 ⇒ 只剩一条记录；未被采用的候选键在**锁外**析构
///（析构回调重入 cache ⇒ 锁内析构即自死锁）。#251 后无克隆会合点，线性化
/// 结果按「值必为两者之一」自洽断言。
#[test]
fn concurrent_first_inserts_of_same_key_leave_one_entry() {
    let cache = Arc::new(SyncLruCache::new(4));
    let weak: Weak<SyncLruCache<CloneProbe, i32>> = Arc::downgrade(&cache);
    let drops = Arc::new(AtomicUsize::new(0));
    let probes = Arc::new(ProbeState::default());

    let spawn = |value: i32| {
        let cache = cache.clone();
        let weak = weak.clone();
        let drops = drops.clone();
        let probes = probes.clone();
        thread::spawn(move || {
            let key = CloneProbe::with_state(1, probes).with_on_drop(move || {
                drops.fetch_add(1, Ordering::SeqCst);
                if let Some(c) = weak.upgrade() {
                    let _ = c.len();
                }
            });
            cache.insert(key, value);
        })
    };

    let t_a = spawn(1);
    let t_b = spawn(2);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send((
            t_a.join().expect("线程 A 不得 panic"),
            t_b.join().expect("线程 B 不得 panic"),
        ));
    });
    rx.recv_timeout(WAIT_LIMIT)
        .expect("并发插入不得死锁（超时 = 锁边界回归）");

    assert_eq!(
        probes.clones.load(Ordering::SeqCst),
        0,
        "插入路径零克隆（#251 契约）"
    );
    assert_eq!(cache.len(), 1, "并发首插同键 ⇒ 只剩一条记录");
    assert_eq!(
        drops.load(Ordering::SeqCst),
        1,
        "未被采用的候选键恰一条（arena 唯一所有权）在锁外析构一次"
    );
    let value = cache.get(&CloneProbe::with_state(1, Arc::new(ProbeState::default())));
    assert!(
        matches!(value, Some(1) | Some(2)),
        "值必须是两者之一（线性化结果自洽）：{value:?}"
    );
    assert_eq!(cache.capacity(), 4, "容量语义不变");
}
