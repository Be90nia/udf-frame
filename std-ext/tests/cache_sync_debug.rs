//! cache 域集成测试：共享面 `Debug` = **结构摘要面**（GitHub issue#294）。
//!
//! gh-294 裁决的真实缺口：共享面（`SyncLruCache` derive 经 `Mutex::fmt` 未
//! 争用臂 / `SyncTtlCache` 手写条目收集）的格式化路径会在**锁内**执行用户
//! `K::Debug`/`V::Debug`——未争用时用户 Debug panic 即投毒锁。整改为结构
//! 摘要面后的行为证据：
//!
//! - **零用户 Debug**：K/V Debug 探针计次恒 0（摘要面不格式化条目）；
//! - **摘要内容**：len/capacity/计数器在场，条目 K/V 的 Debug 文本缺席；
//! - **争用不阻塞**：临界区内重入 `format!("{cache:?}")`（键 `Eq` 探针——
//!   契约禁止真实键此类行为，此处仅作确定性探针）打 `<locked>`，`get` 正常
//!   完成——对齐 derive 时代 `Mutex::fmt` 的 try_lock 语义（裁决确认：共享
//!   面 Debug 不构成死锁路径，整改不得引入阻塞取锁）；
//! - **poison 不 panic**：键 `Eq` panic 投毒后 Debug 仍可用（打
//!   `<poisoned>`，不把毒锁静默当争用）。
//!
//! 探针纪律同 cache_hash_reentrant.rs 头注：实现边界移动 ⇒ 同步复核契约与
//! 文档。禁 sleep，全部确定性（通道上限等待 + 单线程重入窗口）。

use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::Duration;

use skeleton::clock::MockClock;
use std_ext::cache::{SyncLruCache, SyncTtlCache};

/// 握手/等待上限（通道等待，非 sleep）。
const WAIT_LIMIT: Duration = Duration::from_secs(5);

/// Debug 计次探针键：`Debug::fmt` 被调用即计数（issue#294 契约：共享面
/// Debug 恒 0）。文本带 `PROBE_KEY_` 前缀供「条目不在摘要输出」断言。
#[derive(Clone)]
struct DebugCountKey {
    id: u32,
    calls: Arc<AtomicUsize>,
}

impl DebugCountKey {
    /// 构造（返回共享计次句柄供断言）。
    fn new(id: u32) -> (Self, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (
            Self {
                id,
                calls: calls.clone(),
            },
            calls,
        )
    }
}

impl std::fmt::Debug for DebugCountKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.calls.fetch_add(1, Ordering::SeqCst);
        write!(f, "PROBE_KEY_{}", self.id)
    }
}

impl PartialEq for DebugCountKey {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Eq for DebugCountKey {}

impl Hash for DebugCountKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

/// Debug 计次探针值：同 [`DebugCountKey`] 判据（`PROBE_VAL_` 前缀）。
#[derive(Clone)]
struct DebugCountVal {
    id: u32,
    calls: Arc<AtomicUsize>,
}

impl DebugCountVal {
    /// 构造（返回共享计次句柄供断言）。
    fn new(id: u32) -> (Self, Arc<AtomicUsize>) {
        let calls = Arc::new(AtomicUsize::new(0));
        (
            Self {
                id,
                calls: calls.clone(),
            },
            calls,
        )
    }
}

impl std::fmt::Debug for DebugCountVal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.calls.fetch_add(1, Ordering::SeqCst);
        write!(f, "PROBE_VAL_{}", self.id)
    }
}

/// `Eq` 探针共享统计：eq 计次 + 重入 `format!` 的捕获串。
#[derive(Default)]
struct EqStats {
    eq_calls: AtomicUsize,
    captured: Mutex<String>,
}

/// `Eq` 探针行为模式。
#[derive(Clone, Copy)]
enum EqMode {
    /// eq 执行瞬间重入 `format!("{cache:?}")` 并捕获输出（争用窗口取证）。
    Reformat,
    /// eq 执行瞬间 panic（锁内投毒探针）。
    Panic,
}

/// `Eq` 探针键：双缓存的 `Weak` 回引并存于同一结构（泛型参数版会陷入类型级
/// 循环推断；concrete 双字段与 cache_hash_reentrant 的 Weak 回引同款手法）。
/// `id` 参与 Hash/Eq；行为挂在 `eq`（#82：键 `Eq` 在锁内执行）。
#[derive(Clone)]
struct EqProbeKey {
    id: u32,
    mode: EqMode,
    stats: Arc<EqStats>,
    lru: Option<Weak<SyncLruCache<EqProbeKey, i32>>>,
    ttl: Option<Weak<SyncTtlCache<EqProbeKey, i32>>>,
}

impl EqProbeKey {
    /// 构造（默认无回引；需要重入取证时对目标面单独挂 `Weak`）。
    fn new(id: u32, mode: EqMode, stats: Arc<EqStats>) -> Self {
        Self {
            id,
            mode,
            stats,
            lru: None,
            ttl: None,
        }
    }
}

impl PartialEq for EqProbeKey {
    fn eq(&self, other: &Self) -> bool {
        self.stats.eq_calls.fetch_add(1, Ordering::SeqCst);
        match self.mode {
            EqMode::Reformat => {
                let out = self
                    .lru
                    .as_ref()
                    .and_then(Weak::upgrade)
                    .map(|c| format!("{c:?}"))
                    .or_else(|| {
                        self.ttl
                            .as_ref()
                            .and_then(Weak::upgrade)
                            .map(|c| format!("{c:?}"))
                    });
                if let Some(out) = out {
                    *self.stats.captured.lock().unwrap() = out;
                }
            }
            // panic 信息固定可识别：若经锁内路径触发即投毒（fail-fast 带因）。
            EqMode::Panic => panic!("gh-294 poison probe: K::eq panic"),
        }
        self.id == other.id
    }
}

impl Eq for EqProbeKey {}

impl Hash for EqProbeKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
    }
}

/// LRU 共享面：Debug 摘要零用户 K/V::Debug，条目文本不出现在输出。
#[test]
fn lru_debug_summary_runs_no_user_code() {
    let cache = SyncLruCache::new(8);
    let (k1, k_calls) = DebugCountKey::new(1);
    let (k2, _) = DebugCountKey::new(2);
    let (v1, v_calls) = DebugCountVal::new(1);
    let (v2, _) = DebugCountVal::new(2);
    cache.insert(k1, v1);
    cache.insert(k2, v2);

    let out = format!("{cache:?}");

    assert_eq!(
        k_calls.load(Ordering::SeqCst),
        0,
        "K::Debug 不得在 Debug 路径执行（含锁内未争用臂）"
    );
    assert_eq!(
        v_calls.load(Ordering::SeqCst),
        0,
        "V::Debug 不得在 Debug 路径执行（含锁内未争用臂）"
    );
    assert!(out.contains("SyncLruCache"), "缺类型名: {out}");
    assert!(out.contains("len: 2"), "缺长度: {out}");
    assert!(out.contains("capacity: 8"), "缺容量: {out}");
    assert!(
        out.contains("hits: 0") && out.contains("evictions: 0"),
        "缺计数器: {out}"
    );
    assert!(
        !out.contains("PROBE_KEY_"),
        "条目键文本不得出现在摘要: {out}"
    );
    assert!(
        !out.contains("PROBE_VAL_"),
        "条目值文本不得出现在摘要: {out}"
    );
}

/// TTL 共享面：同 LRU 判据（含 `expired` 计数披露）。
#[test]
fn ttl_debug_summary_runs_no_user_code() {
    let clock = Arc::new(MockClock::new());
    let cache = SyncTtlCache::new(clock, 8);
    let (k1, k_calls) = DebugCountKey::new(1);
    let (v1, v_calls) = DebugCountVal::new(1);
    cache.insert(k1, v1, Duration::from_secs(60));

    let out = format!("{cache:?}");

    assert_eq!(
        k_calls.load(Ordering::SeqCst),
        0,
        "K::Debug 不得在 Debug 路径执行"
    );
    assert_eq!(
        v_calls.load(Ordering::SeqCst),
        0,
        "V::Debug 不得在 Debug 路径执行"
    );
    assert!(out.contains("SyncTtlCache"), "缺类型名: {out}");
    assert!(out.contains("len: 1"), "缺长度: {out}");
    assert!(out.contains("capacity: 8"), "缺容量: {out}");
    assert!(out.contains("expired: 0"), "缺过期计数: {out}");
    assert!(
        !out.contains("PROBE_KEY_"),
        "条目键文本不得出现在摘要: {out}"
    );
    assert!(
        !out.contains("PROBE_VAL_"),
        "条目值文本不得出现在摘要: {out}"
    );
}

/// LRU：临界区内重入 Debug 打 `<locked>`、不阻塞（get 经上限等待正常完成）。
#[test]
fn lru_debug_while_locked_reports_locked_without_blocking() {
    let cache = Arc::new(SyncLruCache::new(8));
    let stats = Arc::new(EqStats::default());
    let mut stored = EqProbeKey::new(7, EqMode::Reformat, stats.clone());
    stored.lru = Some(Arc::downgrade(&cache));
    cache.insert(stored.clone(), 1);

    let c2 = cache.clone();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let got = c2.get(&stored);
        let _ = tx.send(got);
    });

    let got = rx
        .recv_timeout(WAIT_LIMIT)
        .expect("get 不得死锁（Debug 阻塞取锁即超时红）");
    assert_eq!(got, Some(1), "eq 判等成立后 get 正常返回");
    assert!(
        stats.eq_calls.load(Ordering::SeqCst) >= 1,
        "探针 eq 必须真的执行过（否则本用例无鉴别力）"
    );
    let captured = stats.captured.lock().unwrap();
    assert!(
        captured.contains("<locked>"),
        "持锁窗口重入 Debug 应打 <locked>，实为: {captured}"
    );
}

/// TTL：同 LRU 争用判据（独立 impl 副本，分别钉住）。
#[test]
fn ttl_debug_while_locked_reports_locked_without_blocking() {
    let clock = Arc::new(MockClock::new());
    let cache = Arc::new(SyncTtlCache::new(clock, 8));
    let stats = Arc::new(EqStats::default());
    let mut stored = EqProbeKey::new(7, EqMode::Reformat, stats.clone());
    stored.ttl = Some(Arc::downgrade(&cache));
    cache.insert(stored.clone(), 1, Duration::from_secs(60));

    let c2 = cache.clone();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let got = c2.get(&stored);
        let _ = tx.send(got);
    });

    let got = rx
        .recv_timeout(WAIT_LIMIT)
        .expect("get 不得死锁（Debug 阻塞取锁即超时红）");
    assert_eq!(got, Some(1), "eq 判等成立后 get 正常返回");
    assert!(
        stats.eq_calls.load(Ordering::SeqCst) >= 1,
        "探针 eq 必须真的执行过（否则本用例无鉴别力）"
    );
    let captured = stats.captured.lock().unwrap();
    assert!(
        captured.contains("<locked>"),
        "持锁窗口重入 Debug 应打 <locked>，实为: {captured}"
    );
}

/// LRU：键 `Eq` panic 投毒后 Debug 仍可用——打 `<poisoned>` 不 panic、不静默。
#[test]
fn lru_debug_on_poisoned_core_reports_poisoned_without_panicking() {
    let cache = Arc::new(SyncLruCache::new(8));
    let stats = Arc::new(EqStats::default());
    let stored = EqProbeKey::new(9, EqMode::Panic, stats.clone());
    cache.insert(stored.clone(), 1);

    let c2 = cache.clone();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let got = c2.get(&stored);
        let _ = tx.send(got);
    });
    match rx.recv_timeout(WAIT_LIMIT) {
        // 通道断开 = get 所在线程 panic（探针经锁内路径投毒，预期）。
        Err(mpsc::RecvTimeoutError::Disconnected) => {}
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("get 不得挂死"),
        Ok(_) => panic!("Panic 探针未触发——K::eq panic 必须发生在锁内投毒路径"),
    }
    assert_eq!(
        stats.eq_calls.load(Ordering::SeqCst),
        1,
        "panic 前探针 eq 恰执行一次"
    );

    let out = format!("{cache:?}");
    assert!(
        out.contains("<poisoned>"),
        "poison 后 Debug 应如实披露，不静默当争用，实为: {out}"
    );
    assert!(
        out.contains("hits"),
        "poison 不影响计数器披露（原子读不取锁）: {out}"
    );
}

/// TTL：同 LRU poison 判据（独立 impl 副本，分别钉住）。
#[test]
fn ttl_debug_on_poisoned_core_reports_poisoned_without_panicking() {
    let clock = Arc::new(MockClock::new());
    let cache = Arc::new(SyncTtlCache::new(clock, 8));
    let stats = Arc::new(EqStats::default());
    let stored = EqProbeKey::new(11, EqMode::Panic, stats.clone());
    cache.insert(stored.clone(), 1, Duration::from_secs(60));

    let c2 = cache.clone();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let got = c2.get(&stored);
        let _ = tx.send(got);
    });
    match rx.recv_timeout(WAIT_LIMIT) {
        Err(mpsc::RecvTimeoutError::Disconnected) => {}
        Err(mpsc::RecvTimeoutError::Timeout) => panic!("get 不得挂死"),
        Ok(_) => panic!("Panic 探针未触发——K::eq panic 必须发生在锁内投毒路径"),
    }

    let out = format!("{cache:?}");
    assert!(
        out.contains("<poisoned>"),
        "poison 后 Debug 应如实披露，实为: {out}"
    );
    assert!(
        out.contains("expired: 0"),
        "TTL 计数器披露不受 poison 影响: {out}"
    );
}
